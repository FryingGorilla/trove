// A chat's own folder on the server, in a place closed off from everything else,
// where a model runs scripts and keeps files.
import { request } from './api.svelte.js';

export const LARGEST = 300 << 20;
const at = (folder, path) => `${folder}/file?path=${encodeURIComponent(path)}`;

// A name for a new one.
export const named = () => Array.from(crypto.getRandomValues(new Uint8Array(8)), (b) => b.toString(16).padStart(2, '0')).join('');

// Where the browser finds a file. The size tells a changed one from the old.
export const address = (folder, file) => `/api/workspace/${at(folder, file.path)}&v=${file.size ?? 0}`;

export const list = async (folder) => (await request('GET', `workspace/${folder}`)).json();
export const removeFile = (folder, path) => request('DELETE', `workspace/${folder}?path=${encodeURIComponent(path)}`);
// Copies one to your own files, where it stays when the chat is gone.
export const keep = async (folder, path) => (await request('POST', `workspace/${folder}/keep`, { path })).json();

// The whole folder. Nobody waits for it, and the server tidies up as well.
export const forget = (folder) => fetch(`/api/workspace/${folder}`, { method: 'DELETE', keepalive: true }).catch(() => {});

// Puts a file there; `progress` hears how much of it has gone, from 0 to 1.
export function put(folder, file, progress, signal) {
  return new Promise((done, failed) => {
    const sending = new XMLHttpRequest();
    const fail = (why) => failed(Object.assign(new Error(why), { status: sending.status || 400 }));
    sending.open('POST', `/api/workspace/${folder}?name=${encodeURIComponent(file.name || 'file')}`);
    sending.upload.onprogress = (e) => e.lengthComputable && progress(e.loaded / e.total);
    sending.onload = () => (sending.status === 200 ? done(JSON.parse(sending.responseText)) : fail(sending.responseText.trim() || sending.statusText));
    sending.onerror = sending.onabort = () => fail('The connection was lost.');
    signal.addEventListener('abort', () => sending.abort());
    sending.send(file);
  });
}
