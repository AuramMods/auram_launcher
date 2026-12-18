import React from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Download, FolderOpen, Gauge, LoaderCircle } from 'lucide-react';
import { Button } from './ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from './ui/dialog';
import { formatBytes, type JobProgress } from '@/lib/job-progress';

type Scene = {
  title: string; native: number; p99: number | null; presented: number | null;
  generated: number | null; real: number | null; tick: number; tps: number;
};
type Result = {
  id: string; pack: string; width: number; height: number; hidden: boolean;
  display: { renderer: string; shader: string | null; shaderActive: boolean };
  scenes: Scene[];
};
type History = {latest: Result | null; previous: Result | null};
type Props = {
  disabled: boolean; signedIn: boolean; progress: JobProgress | null;
  onRunning: (value: boolean) => void; onSignIn: () => void;
};

function number(value: number | null) {
  return value == null ? '—' : value.toFixed(1);
}

function Results({result, previous}: {result: Result; previous: Result | null}) {
  return <div className="bench-results" data-bench-results={result.id}>
    <p>Auram {result.pack} · {result.display.renderer} · {result.width} × {result.height} · {result.display.shaderActive ? result.display.shader : 'Shaders off'}{result.hidden && ' · Hidden QA run'}</p>
    {result.scenes.map((scene, index) => {
      const prior = previous?.scenes[index];
      return <section key={index}>
        <div className="bench-line"><strong>{scene.title}</strong><strong>{number(scene.presented)} FPS</strong></div>
        <p>{number(scene.native)} rendered/s · {number(scene.real)} real + {number(scene.generated)} generated/s</p>
        <p>Frame p99 {number(scene.p99)} ms · Server {number(scene.tps)} TPS · Tick p95 {number(scene.tick)} ms</p>
        {prior && <p>Previous: {number(prior.native)} rendered/s · {number(prior.presented)} FPS</p>}
      </section>;
    })}
    <p>FPS counts real and generated presentations, not repeated frames. Rendered/s measures the game itself. A single run can vary.</p>
  </div>;
}

function Running({progress}: {progress: JobProgress | null}) {
  const phase = progress?.title === 'Auram benchmark' ? progress.phases[progress.activePhase] : null;
  const batch = phase?.batch;
  const measuring = phase?.id === 'bench' && phase.total > 0;
  return <div className="bench-results">
    <div className="bench-line" role="status"><LoaderCircle className="motion-safe:animate-spin" size={16}/>{phase?.detail || phase?.label || 'Preparing the benchmark'}</div>
    {measuring ? <>
      <progress aria-label="Measured seconds" value={phase.completed} max={phase.total}/>
      <p>{phase.completed} of {phase.total} seconds measured. Scene setup and warm-up don’t count.</p>
    </> : batch ? <>
      <progress aria-label="Preparing files" max={100} value={batch.percent}/>
      <p>{batch.label} · {batch.totalBytes ? `${formatBytes(batch.readyBytes)} of ${formatBytes(batch.totalBytes)}` : `${batch.completed} of ${batch.total} files`}</p>
    </> : <progress aria-label="Preparing benchmark"/>}
  </div>;
}

export function Benchmark({disabled, signedIn, progress, onRunning, onSignIn}: Props) {
  const trigger = React.useRef<HTMLButtonElement>(null);
  const [open, setOpen] = React.useState(false);
  const [state, setState] = React.useState<'opening'|'ready'|'running'|'stopping'|'failed'>('opening');
  const [history, setHistory] = React.useState<History>({latest:null,previous:null});
  const [error, setError] = React.useState('');
  const [saved, setSaved] = React.useState('');
  const running = state === 'running' || state === 'stopping';
  const { latest, previous } = history;

  React.useEffect(() => {
    if (!open) return;
    let closed = false;
    setState('opening'); setSaved(''); setError('');
    void invoke<History>('benchmark_history').then(data => {
      if (!closed) setHistory(data);
    }).catch(reason => { if (!closed) setError(String(reason)); })
      .finally(() => { if (!closed) setState('ready'); });
    return () => { closed = true; };
  }, [open]);

  async function start() {
    if (!signedIn) { setOpen(false); onSignIn(); return; }
    setState('running'); setSaved(''); setError(''); onRunning(true);
    try {
      setHistory(await invoke<History>('run_benchmark', {agree:true}));
      setState('ready');
    } catch (reason) {
      setError(String(reason)); setState('failed');
    } finally { onRunning(false); }
  }

  async function stop() {
    setState('stopping');
    try { await invoke('cancel_operation'); }
    catch (reason) { setError(String(reason)); setState('running'); }
  }

  async function files(save: boolean) {
    if (!latest) return;
    setError('');
    try {
      const name = await invoke<string>('benchmark_files', {id:latest.id, export:save});
      if (save) setSaved(name);
    } catch (reason) { setError(String(reason)); }
  }

  return <>
    <Button ref={trigger} variant="outline" size="lg" className="benchmark-trigger" aria-haspopup="dialog" disabled={disabled} onClick={() => setOpen(true)}><Gauge/>Benchmark</Button>
    <Dialog open={open} onOpenChange={value => { if (!running) setOpen(value); }}>
      <DialogContent className="bench-dialog sm:max-w-xl" returnFocusRef={trigger} showCloseButton={!running} dismissOnOutside={!running}>
        <DialogHeader>
          <DialogTitle>{running ? 'Running benchmark' : latest ? 'Benchmark results' : 'Benchmark Auram'}</DialogTitle>
          <DialogDescription>{running ? 'Keep the game in front. The game and local server close automatically.' : latest ? 'Latest completed run. Only matching settings and scenes are compared.' : 'Three measured minutes with your graphics settings. Fly over the world, orbit a working factory and test fast camera turns.'}</DialogDescription>
        </DialogHeader>
        {running ? <Running progress={progress}/> : state === 'opening' ? <p role="status">Reading results…</p> : <>
          {latest ? <Results result={latest} previous={previous}/> : <p>The first run may need extra downloads. Starting a private server, preparing terrain and warming up take additional time. Your saves and settings stay untouched.</p>}
          {latest && <p>Export saves a local QA ZIP with performance and hardware details, without logs, screenshots or account information. Nothing is uploaded.</p>}
          {saved && <p role="status" data-bench-saved>Saved {saved} in the results folder.</p>}
          {signedIn && <p>Starting a run accepts the <a href="https://aka.ms/MinecraftEULA" onClick={event => {event.preventDefault(); void invoke('open_minecraft_eula').catch(reason => setError(String(reason)));}}>Minecraft EULA</a> for this temporary server.</p>}
        </>}
        {error && <p role="alert" className="text-destructive">{error}</p>}
        <DialogFooter>
          {running ? <Button variant="outline" onClick={() => void stop()} disabled={state === 'stopping'}>{state === 'stopping' ? 'Stopping…' : 'Cancel benchmark'}</Button> : <>
            {latest && <><Button variant="ghost" onClick={() => void files(false)}><FolderOpen/>Open folder</Button><Button variant="outline" data-bench-export onClick={() => void files(true)}><Download/>Export QA</Button></>}
            <Button data-bench-start disabled={disabled || state === 'opening'} onClick={() => void start()}>{!signedIn ? 'Sign in' : state === 'failed' ? 'Retry' : latest ? 'Run again' : 'Start benchmark'}</Button>
          </>}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </>;
}
