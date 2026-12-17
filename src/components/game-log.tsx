import React from 'react';
import { invoke } from '@tauri-apps/api/core';
import { ArrowDownToLine } from 'lucide-react';
import { Button } from './ui/button';

type LogChunk = { offset: number; reset: boolean; text: string };
const historyLimit = 512 * 1024;
const chunkLimit = 1000;

export function GameLog({ visible }: { visible: boolean }) {
  const output = React.useRef<HTMLPreElement>(null);
  const cursor = React.useRef<number | null>(null);
  const [following, setFollowing] = React.useState(true);
  const [chunks, setChunks] = React.useState<LogChunk[]>([]);
  const [error, setError] = React.useState('');
  const full = chunks.length >= chunkLimit || chunks.reduce((total, chunk) => total + chunk.text.length, 0) >= historyLimit;
  const polling = visible && (following || !full);

  React.useEffect(() => {
    if (!polling) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      try {
        const next = await invoke<LogChunk>('game_log', { after: cursor.current });
        if (disposed) return;
        cursor.current = next.offset;
        setError('');
        if (!next.reset && !next.text) return;
        const append = { ...next, text: next.text.replace(/\u001b\[[0-?]*[ -/]*[@-~]/g, '') };
        setChunks(previous => {
          if (next.reset) return next.text ? [append] : [];
          const entries = [...previous, append].slice(-chunkLimit);
          let length = 0;
          for (let index = entries.length - 1; index >= 0; index--) {
            length += entries[index].text.length;
            if (length >= historyLimit) return entries.slice(index);
          }
          return entries;
        });
      } catch (reason) {
        if (!disposed) setError(String(reason));
      } finally {
        if (!disposed) timer = setTimeout(poll, 350);
      }
    }
    void poll();
    return () => { disposed = true; clearTimeout(timer); };
  }, [polling]);

  React.useLayoutEffect(() => {
    const node = output.current;
    if (visible && following && node) node.scrollTop = node.scrollHeight;
  }, [chunks, visible, following]);

  React.useLayoutEffect(() => {
    const node = output.current;
    if (!visible || !following || !node) return;
    const observer = new ResizeObserver(() => { node.scrollTop = node.scrollHeight; });
    observer.observe(node);
    return () => observer.disconnect();
  }, [visible, following]);

  return <main className="game-log console-main" hidden={!visible}>
    <header>
      <h1>Live log</h1>
      <Button size="sm" variant={following ? 'secondary' : 'default'} onClick={() => setFollowing(true)}
        title={following ? 'Following new lines' : 'Jump to the bottom and follow new lines'}>
        <ArrowDownToLine/>Bottom
      </Button>
    </header>
    {error && <p role="alert">{error}</p>}
    <pre ref={output} className="game-log-output" role="log" aria-label="Game output" aria-live="off" tabIndex={0}
      onScroll={event => {
        const node = event.currentTarget;
        if (visible) setFollowing(node.scrollHeight - node.scrollTop - node.clientHeight <= 1);
      }}>{chunks.length ? chunks.map(chunk => <span key={chunk.offset}>{chunk.text}</span>) : 'Waiting for latest.log…'}</pre>
  </main>;
}
