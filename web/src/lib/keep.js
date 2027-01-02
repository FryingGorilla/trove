import { SvelteMap } from 'svelte/reactivity';
import { api } from './api.svelte.js';

// Share progress and the last destination across both views. Replies lack
// a revision, and even a known copy may since have been deleted in Files.
const saved = new SvelteMap();
export const keepingFiles = () => [...saved.values()].some((item) => item.pending);
const matches = (entry, file) =>
  entry.size === file.size && (entry.at == null || file.at == null || entry.at === file.at)
    && (entry.version == null || file.version == null || entry.version === file.version);

export const kept = {
  state(folder, file) {
    const entry = saved.get(folder + '/' + file.path);
    if (entry && (entry.pending || matches(entry, file))) return entry;
  },
  check(folder, files) {
    for (const file of files) {
      const key = folder + '/' + file.path;
      const entry = saved.get(key);
      if (entry && !entry.pending && !matches(entry, file)) saved.delete(key);
    }
  },
  async save(folder, file) {
    const key = folder + '/' + file.path;
    if (saved.get(key)?.pending) return;
    const revision = { size: file.size, at: file.at, version: file.version };
    saved.set(key, { ...revision, pending: true, label: 'Saving…' });
    try {
      const { path } = await api('POST', `workspace/${folder}/keep`, {
        path: file.path, size: revision.size, version: revision.version,
      });
      saved.set(key, { ...revision, label: 'Last copy to Files → ' + path.replaceAll('/', ' → ') });
    } catch (error) {
      saved.set(key, { ...revision, label: error.message });
    }
  },
};
