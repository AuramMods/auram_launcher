import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Check, Image as ImageIcon } from 'lucide-react';

export type CustomImage = { id: string; file: File };
type ImageSource = { kind: 'game'; name: string } | { kind: 'custom'; file: File };

// Keep decoding large game screenshots off the UI thread and limit concurrent
// decodes when a player scrolls quickly through a large collection.
const queue: Array<() => Promise<void>> = [];
let loading = 0;
function next() {
  const job = queue.shift();
  if (!job) return;
  loading++;
  void job().finally(() => { loading--; next(); });
}

export function ScreenshotTile({ source, selected, onClick }: { source: ImageSource; selected: boolean; onClick: () => void }) {
  const [url, setUrl] = useState('');
  const tile = useRef<HTMLButtonElement>(null);
  const file = source.kind === 'custom' ? source.file : null;
  const name = source.kind === 'custom' ? source.file.name : source.name;
  useEffect(() => {
    let active = true;
    let preview = '';
    const observer = new IntersectionObserver(entries => {
      if (!entries.some(e => e.isIntersecting)) return;
      observer.disconnect();
      queue.push(async () => {
        if (!active) return;
        try {
          const blob = file ?? new Blob([await invoke<ArrayBuffer>('report_thumbnail', { name })], { type: 'image/jpeg' });
          if (!active) return;
          preview = URL.createObjectURL(blob);
          setUrl(preview);
        } catch { /* Keep the filename visible if a screenshot has moved. */ }
      });
      if (loading < 3) next();
    }, { rootMargin: '120px' });
    if (tile.current) observer.observe(tile.current);
    return () => { active = false; observer.disconnect(); if (preview) URL.revokeObjectURL(preview); };
  }, [file, name]);
  return <button type="button" ref={tile} className="report-tile" aria-pressed={selected} aria-label={name} title={name} onClick={onClick}>
    {url ? <img src={url} alt="" draggable={false}/> : <ImageIcon size={22}/>}
    <span className="report-check">{selected && <Check size={13}/>}</span><span className="report-caption">{name}</span>
  </button>;
}

export function asBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(reader.error ?? new Error('Could not read the attached image'));
    reader.onload = () => typeof reader.result === 'string' ? resolve(reader.result.slice(reader.result.indexOf(',') + 1)) : reject(new Error('Invalid image data'));
    reader.readAsDataURL(file);
  });
}
