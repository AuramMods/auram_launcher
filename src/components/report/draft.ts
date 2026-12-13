import { useCallback, useEffect, useRef, useState } from 'react';
import { clear, createStore, get, getMany, setMany } from 'idb-keyval';
import type { CustomImage } from './screenshots';

export type Draft = {
  id: string; kind: 'bug' | 'feature'; title: string; description: string;
  custom: CustomImage[]; selected: string[]; uploads: Record<string, string>; attempted: boolean;
};
export const blankDraft = (): Draft => ({ id: crypto.randomUUID(), kind: 'bug', title: '', description: '', custom: [], selected: [], uploads: {}, attempted: false });
export const hasContent = (draft: Draft) => Boolean(draft.title || draft.description || draft.custom.length || draft.selected.length);

type StoredImage = { id: string; name: string; type: string; modified: number };
type StoredDraft = Omit<Draft, 'custom'> & { custom: StoredImage[] };
const stores = {
  current: createStore('auram-issue-reports', 'draft'),
  game: createStore('auram-game-bugs', 'draft'),
};
const key = 'current';

// Store image bytes separately. WebKit cannot persist File objects in every
// IndexedDB environment, and editing text should not rewrite image data.
async function restore(store: ReturnType<typeof createStore>): Promise<Draft> {
  const saved = await get<StoredDraft>(key, store);
  if (!saved) return blankDraft();
  const bytes = await getMany<ArrayBuffer>(saved.custom.map(image => image.id), store);
  const custom = saved.custom.map(({ id, name, type, modified }, i) => {
    const buffer = bytes[i];
    if (!buffer) throw new Error('Missing saved attachment: ' + name);
    return { id, file: new File([buffer], name, { type, lastModified: modified }) };
  });
  return { ...saved, custom };
}

export function useDraft(slot: keyof typeof stores = 'current') {
  const store = stores[slot];
  const [draft, setDraft] = useState<Draft | null>(null);
  const [storageError, setStorageError] = useState('');
  const latest = useRef<Draft | null>(null);
  const savedIds = useRef(new Set<string>());
  const writes = useRef(Promise.resolve());
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const save = useCallback(() => {
    clearTimeout(timer.current);
    const value = latest.current;
    if (!value) return writes.current;
    writes.current = writes.current.then(async () => {
      if (!hasContent(value) && value.kind === 'bug') {
        await clear(store); savedIds.current.clear();
      } else {
        const newFiles = value.custom.filter(image => !savedIds.current.has(image.id));
        const entries = await Promise.all(newFiles.map(async ({ id, file }): Promise<[string, ArrayBuffer]> => [id, await file.arrayBuffer()]));
        const custom = value.custom.map(({ id, file }) => ({ id, name: file.name, type: file.type, modified: file.lastModified }));
        await setMany([...entries, [key, { ...value, custom } satisfies StoredDraft]], store);
        for (const image of newFiles) savedIds.current.add(image.id);
      }
      setStorageError('');
    }).catch(() => setStorageError('Draft available in this session only.'));
    return writes.current;
  }, [store]);
  const update = useCallback((value: Draft) => {
    latest.current = value; setDraft(value);
    clearTimeout(timer.current); timer.current = setTimeout(() => void save(), 500);
  }, [save]);
  useEffect(() => {
    let active = true;
    void restore(store).catch(() => blankDraft()).then(value => {
      if (!active) return;
      latest.current = value; savedIds.current = new Set(value.custom.map(image => image.id)); setDraft(value);
    });
    const flush = () => void save();
    window.addEventListener('pagehide', flush);
    return () => { active = false; window.removeEventListener('pagehide', flush); clearTimeout(timer.current); };
  }, [save, store]);
  return { draft, latest, update, save, storageError };
}
