import { useEffect, useLayoutEffect, useRef, useState, type ClipboardEvent, type DragEvent, type RefObject } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { blankDraft, hasContent, useDraft, type Draft } from './draft';
import { Bug, Check, ExternalLink, Lightbulb, LoaderCircle, Plus } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { ReportEditor } from './editor';
import { ScreenshotTile, asBase64 } from './screenshots';
import './report.css';

const gameKey = (name: string) => 'game:' + name;
const customKey = (id: string) => 'custom:' + id;
const accept = 'image/png,image/jpeg,image/webp,image/gif';
const maxImage = 25 * 1024 * 1024;

type BugRequest = { kind: 'bug' };

export default function ReportDialog({ open, bugRequest, onOpenChange, trigger }: { open: boolean; bugRequest: BugRequest | null; onOpenChange: (open: boolean) => void; trigger: RefObject<HTMLButtonElement | null> }) {
  const primary = useDraft();
  const game = useDraft('game');
  const [separate, setSeparate] = useState(false);
  const handled = useRef<BugRequest | null>(null);
  const { draft, latest, update, save, storageError } = separate ? game : primary;
  const [games, setGames] = useState<string[]>([]);
  const [galleryStatus, setGalleryStatus] = useState('');
  const [error, setError] = useState('');
  const [phase, setPhase] = useState('');
  const [issue, setIssue] = useState<number | null>(null);
  const [dragging, setDragging] = useState(false);
  const depth = useRef(0);
  const submitting = useRef(false);
  const fileInput = useRef<HTMLInputElement>(null);
  const titleInput = useRef<HTMLInputElement>(null);
  useLayoutEffect(() => {
    if (!open || phase) return;
    if (!bugRequest) { setSeparate(false); return; }
    if (handled.current === bugRequest || !primary.draft || !game.draft) return;
    const useGame = primary.draft.kind === 'feature' || hasContent(game.draft);
    if (separate !== useGame) { setSeparate(useGame); return; }
    if (issue !== null) { setIssue(null); return; }
    if (!draft) return;
    if (draft.kind !== 'bug') update({ ...draft, kind: 'bug' });
    setError('');
    handled.current = bugRequest;
    titleInput.current?.focus();
  }, [open, bugRequest, phase, issue, primary.draft, game.draft, separate, draft, update]);
  const patch = (change: Partial<Draft>) => { if (latest.current) update({ ...latest.current, ...change }); };
  useEffect(() => {
    if (!open) return;
    let active = true;
    setGalleryStatus('Loading game screenshots…');
    void invoke<string[]>('report_screenshots').then(names => {
      if (active) { setGames(names); setGalleryStatus(''); }
    }).catch(e => { if (active) { setGames([]); setGalleryStatus(String(e)); } });
    return () => { active = false; };
  }, [open]);

  async function close(value: boolean) {
    if (submitting.current) { onOpenChange(value); return; }
    if (!value) {
      await save();
      setDragging(false); depth.current = 0; setIssue(null); setError('');
    }
    onOpenChange(value);
  }
  function attach(files: File[]) {
    const current = latest.current;
    if (!current || submitting.current || issue !== null) return;
    const custom = [...current.custom];
    const selected = new Set(current.selected);
    let problem = '';
    for (const file of files) {
      if (!accept.split(',').includes(file.type) && !(file.type === '' && /\.(png|jpe?g|webp|gif)$/i.test(file.name))) { problem = 'Choose PNG, JPEG, GIF or WebP images.'; continue; }
      if (file.size > maxImage) { problem = file.name + ' exceeds 25 MiB.'; continue; }
      const image = { id: crypto.randomUUID(), file };
      custom.push(image); selected.add(customKey(image.id));
    }
    patch({ custom, selected: [...selected] }); setError(problem);
  }
  function paste(event: ClipboardEvent) {
    const files = Array.from(event.clipboardData.files);
    if (!files.length) {
      for (const item of Array.from(event.clipboardData.items)) {
        const file = item.kind === 'file' && item.getAsFile();
        if (file) files.push(file);
      }
    }
    if (files.length) { event.preventDefault(); event.stopPropagation(); attach(files); }
  }
  function drop(event: DragEvent) {
    if (!event.dataTransfer.types.includes('Files')) return;
    event.preventDefault(); event.stopPropagation(); depth.current = 0; setDragging(false);
    attach(Array.from(event.dataTransfer.files));
  }
  function toggle(id: string) {
    if (!draft) return;
    patch({ selected: draft.selected.includes(id) ? draft.selected.filter(item => item !== id) : [...draft.selected, id] });
  }
  async function success(number: number) {
    setIssue(number); update(blankDraft()); await save();
  }
  async function submit() {
    const snapshot = latest.current;
    if (!snapshot || !snapshot.title.trim() || !snapshot.description.trim() || submitting.current) return;
    let current: Draft = snapshot;
    submitting.current = true; setPhase('Submitting…'); setError('');
    try {
      if (current.attempted) {
        const previous = await invoke<number | null>('recover_pack_issue', { reportId: current.id });
        if (previous !== null) { await success(previous); return; }
      }
      const missing = current.selected.filter(id => !current.uploads[id]);
      if (missing.length) {
        setPhase('Uploading screenshots…');
        const custom = new Map(current.custom.map(image => [customKey(image.id), image.file]));
        const selectedSize = missing.reduce((sum,id) => sum + (custom.get(id)?.size ?? 0), 0);
        if (selectedSize > maxImage * 4) throw new Error('Select up to 100 MiB of images per upload.');
        const attachments = await Promise.all(missing.map(async id => {
          const file = custom.get(id);
          if (file) return { kind: 'custom', data: await asBase64(file) };
          return { kind: 'game', name: id.slice('game:'.length) };
        }));
        const urls = await invoke<string[]>('upload_report_images', { attachments });
        const uploads = { ...current.uploads };
        missing.forEach((id, i) => { uploads[id] = urls[i]; });
        current = { ...current, uploads }; update(current);
      }
      setPhase('Creating issue…');
      const images = current.selected.map((id, i) => '![Screenshot ' + (i + 1) + '](' + current.uploads[id] + ')');
      const description = [current.description, ...images].join('\n\n');
      current = { ...current, attempted: true }; update(current); await save();
      const number = await invoke<number>('create_pack_issue', { kind: current.kind, title: current.title, description, reportId: current.id });
      await success(number);
    } catch (e) { setError(String(e)); }
    finally { submitting.current = false; setPhase(''); }
  }
  const selected = new Set(draft?.selected);
  const gameNames = new Set(games);
  for (const id of selected) if (id.startsWith('game:')) gameNames.add(id.slice(5));
  return <Dialog open={open} onOpenChange={close}>
    <DialogContent className="report-panel" aria-describedby={undefined} returnFocusRef={trigger} dismissOnOutside={false}
      onOpenAutoFocus={e => { if (titleInput.current) { e.preventDefault(); titleInput.current.focus(); } }}
      onPasteCapture={paste} onDropCapture={drop}
      onDragEnter={e => { if (e.dataTransfer.types.includes('Files')) { e.preventDefault(); depth.current++; setDragging(true); } }}
      onDragOverCapture={e => { if (e.dataTransfer.types.includes('Files')) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; } }}
      onDragLeave={e => { if (e.dataTransfer.types.includes('Files') && --depth.current <= 0) { depth.current = 0; setDragging(false); } }}>
      <header><DialogTitle>{issue === null ? 'Report an issue' : 'Issue submitted'}</DialogTitle></header>
      {issue !== null ? <div className="report-success">
        <span className="report-success-icon"><Check/></span><h2>Issue #{issue}</h2>
        <p>Your report is in the Auram pack tracker.</p>
        <Button onClick={() => void invoke('open_pack_issue', { number: issue }).catch(e => setError(String(e)))}>View on GitHub <ExternalLink/></Button>
        {error && <p role="alert">{error}</p>}
      </div> : draft && <>
        <div className="report-scroll" inert={!!phase}>
          <div className="report-fields">
            <div className="report-kinds" role="group" aria-label="Issue type">
              <button aria-pressed={draft.kind === 'bug'} onClick={() => patch({ kind: 'bug' })}><Bug size={16}/>Bug report</button>
              <button aria-pressed={draft.kind === 'feature'} onClick={() => patch({ kind: 'feature' })}><Lightbulb size={16}/>Feature request</button>
            </div>
            <div className="report-field"><label htmlFor="report-title">Title</label><Input id="report-title" ref={titleInput} value={draft.title}
              placeholder={draft.kind === 'bug' ? 'Summarize the problem' : 'Summarize your idea'} onChange={e => patch({ title: e.target.value })}/></div>
            <div className="report-field"><span id="report-description">Description</span>
              <ReportEditor key={draft.id} initial={draft.description} onChange={description => patch({ description })}/></div>
            <section className="report-field" aria-labelledby="report-screenshots">
              <div className="report-gallery-heading"><h3 id="report-screenshots">Screenshots {selected.size > 0 && <small>({selected.size} selected)</small>}</h3>
                <Button size="sm" variant="outline" onClick={() => fileInput.current?.click()}><Plus/>Attach</Button>
                <input ref={fileInput} type="file" hidden multiple accept={accept} onChange={e => { attach(Array.from(e.target.files ?? [])); e.target.value = ''; }}/>
              </div>
              <p className="report-hint">Select game screenshots, drop images here, or paste from your clipboard. Anyone with the issue link can view attached images.</p>
              {galleryStatus && <p role="status" className="report-hint">{galleryStatus}</p>}
              {!galleryStatus && gameNames.size === 0 && <p className="report-hint">No game screenshots yet. Press F2 in Minecraft to take one.</p>}
              <div className="report-grid">
                {draft.custom.map(({ id, file }) => <ScreenshotTile key={customKey(id)} source={{ kind: 'custom', file }} selected={selected.has(customKey(id))} onClick={() => toggle(customKey(id))}/>)}
                {Array.from(gameNames, name => <ScreenshotTile key={gameKey(name)} source={{ kind: 'game', name }} selected={selected.has(gameKey(name))} onClick={() => toggle(gameKey(name))}/>)}
              </div>
            </section>
          </div>
        </div>
        <footer className="report-footer">
          {error ? <p role="alert">{error}</p> : <span>{storageError || 'AuramMods/Auram'}</span>}
          <Button disabled={!!phase || !draft.title.trim() || !draft.description.trim()} onClick={() => void submit()}>{phase && <LoaderCircle className="animate-spin"/>}{phase || 'Submit Issue'}</Button>
        </footer>
      </>}
      {dragging && !phase && !issue && <div className="report-drop">Drop to attach screenshots</div>}
    </DialogContent>
  </Dialog>;
}
