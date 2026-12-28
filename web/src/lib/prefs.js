import { api } from './api.svelte.js';

// A section of the server's settings; `set` changes only the fields given.
export const load = (section) => api('GET', `prefs/${section}`);
export const set = (section, changes) => api('PATCH', `prefs/${section}`, changes);
