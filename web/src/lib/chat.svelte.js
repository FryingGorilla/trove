// The open conversation. It lives outside the view, so a reply keeps arriving
// while you look at another tab. The server writes replies whoever looks: this
// only follows one, and can lose the line, or close, and come back to it.

import { local } from './zone.js';
import { api, request, session } from './api.svelte.js';
import { loadAttention } from './cache.svelte.js';
import { forget, named, put, removeFile } from './workspace.js';

const remembered = () => localStorage.getItem('model') || '';

export const chat = $state({
  id: null,
  messages: [],
  model: remembered(), // "provider:model"
  // Remembered, so the picker does not flash while the server is asked.
  models: JSON.parse(localStorage.getItem('models') || '[]'),
  notes: [],
  hears: false, // whether a model can write down what you say
  works: localStorage.getItem('workspace') === 'yes', // whether there is a place to run scripts in
  folder: '', // this chat's own files there
  chats: [],
  at: 0, // when it last changed, as far as this page knows
  busy: false,
  shown: false, // whether you look at it
  note: '', // "Waking the PC…"
  asks: [], // tools waiting for a yes or no
  text: '', // in the box, not sent yet
  files: [],
  editing: null, // the message of yours being changed, by its place
  temporary: false, // kept nowhere, and without the memory
  settings: JSON.parse(localStorage.getItem('chat-settings') || '{}'), // by model
});

// Thinking level, internet, reading and writing, scripts, remembered for each model.
export const settings = () => ({ effort: '', internet: 'ask', data: 'deny', write: 'deny', scripts: true, ...chat.settings[chat.model] });

export function change(fields) {
  chat.settings[chat.model] = { ...settings(), ...fields };
  localStorage.setItem('chat-settings', JSON.stringify(chat.settings));
}

export async function approve(ask, allow, always = false) {
  chat.asks = chat.asks.filter((a) => a.id !== ask.id);
  await api('POST', 'ai/approve', { id: ask.id, allow, always }).catch(() => {});
}

const wire = ({ role, content, files, steps }) => ({
  role,
  content,
  files: (files ?? []).map(({ raw, ...file }) => file),
  steps: steps ?? [],
});
const empty = (m) => !m.content && !m.files?.length && !m.steps?.length;

// The reply being followed: { id, message, stop }.
let line = null;

export function choose(key) {
  chat.model = key;
  localStorage.setItem('model', key);
}

export async function loadModels() {
  const found = await api('GET', 'ai/models');
  chat.models = found.models;
  localStorage.setItem('models', JSON.stringify(found.models));
  chat.notes = found.notes;
  chat.hears = found.hears;
  chat.works = found.workspace;
  localStorage.setItem('workspace', found.workspace ? 'yes' : '');
  const keys = found.models.map((m) => `${m.provider}:${m.model}`);
  // Keep a choice that is only missing because its machine is asleep.
  if (!chat.model && keys.length) chat.model = keys[0];
}

export const loadChats = async () => (chat.chats = await api('GET', 'chats'));
const listed = () => chat.chats.find((c) => c.id === chat.id);

// Back on this page: the open chat may have gone on, on another device.
export async function catchUp() {
  await loadChats();
  const now = listed();
  if (!now || chat.busy || chat.editing !== null) return;
  if (now.writing || now.at > chat.at) await open(chat.id);
}

const end = (id) => fetch(`/api/ai/replies/${id}`, { method: 'DELETE', keepalive: true }).catch(() => null);

export function fresh(temporary = false) {
  // A kept chat's reply is still written. Nothing else knows of a temporary one.
  if (line && chat.temporary) end(line.id);
  line?.stop.abort();
  line = null;
  if (chat.folder && chat.id === null) forget(chat.folder);
  Object.assign(chat, { id: null, text: '', files: [], messages: [], at: 0, busy: false, note: '', asks: [], editing: null, temporary, folder: '' });
}
addEventListener('pagehide', (event) => {
  if (event.persisted || !chat.temporary) return;
  if (line) end(line.id);
  if (chat.folder) forget(chat.folder);
});

// A chat that would be lost, or a reply on its way: no time to load the page anew.
export const inUse = () => chat.busy || !!chat.text || (chat.temporary && chat.messages.length > 0);

export async function open(id) {
  const saved = await api('GET', `chats/${id}`);
  fresh();
  Object.assign(chat, { id, messages: saved.messages, folder: saved.workspace, at: listed()?.at ?? 0 });
  choose(saved.model);
  if (saved.reply) follow(saved.reply);
  else seen();
}

// What waited for you in the open chat does so no longer, if you look at it.
export async function seen() {
  if (chat.id === null || chat.busy) return;
  if (chat.shown && document.visibilityState === 'visible') await fetch(`/api/chats/${chat.id}/seen`, { method: 'POST' }).catch(() => {});
  await Promise.all([loadChats(), loadAttention()]).catch(() => {});
  chat.at = listed()?.at ?? 0;
}
document.addEventListener('visibilitychange', () => {
  if (document.visibilityState !== 'visible') return;
  line?.doubt();
  if (listed()?.unseen) seen();
});

export async function remove(id) {
  if (id === chat.id) fresh(chat.temporary);
  if (id !== null) await api('DELETE', `chats/${id}`);
  await loadChats();
}

// Takes one message out, for good. A chat with none left goes too.
export async function removeMessage(index) {
  chat.messages.splice(index, 1);
  if (!chat.messages.every(empty)) await save();
  else await remove(chat.id);
}

// A deleted file should not come back as a broken link when the chat reopens.
export async function removeAttachment(folder, path) {
  await removeFile(folder, path);
  if (folder !== chat.folder) return;
  chat.files = chat.files.filter((file) => file.path !== path);
  let changed = false;
  for (const message of chat.messages) {
    if (!message.files?.some((file) => file.path === path)) continue;
    message.files = message.files.filter((file) => file.path !== path);
    changed = true;
  }
  if (!changed) return;
  if (chat.messages.every(empty)) await remove(chat.id);
  else await save();
}

// What you attached goes to the chat's folder as it is, for scripts to work on.
async function place(messages, signal) {
  chat.folder ||= named();
  for (const file of messages.flatMap((m) => m.files ?? []).filter((f) => f.raw)) {
    const gone = (part) => (chat.note = `Sending ${file.raw.name} · ${Math.round(part * 100)} %`);
    gone(0);
    const { path, size } = await put(chat.folder, file.raw, gone, signal);
    Object.assign(file, { path, size, raw: null });
  }
  chat.note = '';
}

async function save() {
  // The server keeps a chat when it is asked something.
  if (chat.id === null) return;
  await api('PUT', `chats/${chat.id}`, {
    model: chat.model,
    messages: chat.messages.filter((m) => !empty(m)).map(wire),
    workspace: chat.folder,
  });
  await seen();
}

// The server says something at least every 15 seconds. Silence means that the
// line is dead, as after a sleep.
async function* lines(body, line) {
  const reader = body.pipeThrough(new TextDecoderStream()).getReader();
  let pending = '';
  try {
    for (;;) {
      const since = Date.now();
      let timer;
      const silence = new Promise((_, lost) => {
        const broken = () => lost(new Error('The connection was lost.'));
        timer = setTimeout(broken, 40_000);
        line.doubt = () => Date.now() - since > 16_000 && broken();
      });
      const { value, done } = await Promise.race([reader.read(), silence]).finally(() => clearTimeout(timer));
      if (done) return;
      const parts = (pending + value).split('\n');
      pending = parts.pop();
      for (const part of parts) if (part) yield JSON.parse(part);
    }
  } finally {
    reader.cancel().catch(() => {});
  }
}

// One thing that the server says of the reply; true once it is the last.
function hear(event, message) {
  if (event.so_far) {
    const { chat: kept, reply } = event.so_far;
    if (kept !== null) chat.id = kept;
    Object.assign(message, { files: [], steps: [], error: '' }, reply.message);
    chat.note = reply.note;
    chat.asks = reply.asks;
  } else if (event.delta !== undefined) {
    message.content += event.delta;
    chat.note = '';
  } else if (event.status) chat.note = event.status;
  else if (event.step) message.steps.push(event.step);
  else if (event.file) message.files = [...message.files.filter((f) => f.path !== event.file.path), event.file];
  else if (event.ask) {
    // It is waiting for you now, not for the model.
    chat.note = '';
    chat.asks.push(event.ask);
  } else if (event.answered) chat.asks = chat.asks.filter((a) => a.id !== event.answered);
  else if (event.error) message.error = event.error;
  return !!event.done;
}

const wait = (ms, signal) =>
  new Promise((done) => {
    const timer = setTimeout(done, ms);
    signal.addEventListener('abort', () => (clearTimeout(timer), done()));
  });

// A request that is answered within that time, or else ends. Browsers may use a
// line again that has died in a sleep, and would wait on it for minutes.
async function within(ms, signal, ask) {
  const attempt = new AbortController();
  const stop = () => attempt.abort();
  signal.addEventListener('abort', stop);
  const timer = setTimeout(stop, ms);
  return ask(attempt.signal).finally(() => clearTimeout(timer));
}

// Shows a reply until it is written. `ask` has one begun; without it, one that is
// on its way already is followed.
async function follow(id, ask) {
  chat.messages.push({ role: 'assistant', content: '', steps: [], files: [] });
  const message = chat.messages.at(-1);
  const mine = (line = { id, stop: new AbortController(), doubt: () => {} });
  const { signal } = mine.stop;
  Object.assign(chat, { busy: true, note: '', asks: [] });
  let sent = !ask; // the server may know of it
  let heard = !ask; // and does
  for (let tries = 0, over = false; !over; ) {
    try {
      const res = await (sent ? within(10_000, signal, (stop) => request('GET', `ai/replies/${id}`, undefined, stop)) : ask(signal));
      sent = true;
      for await (const event of lines(res.body, mine)) {
        if (signal.aborted) return;
        heard = true;
        tries = 0;
        if ((over = hear(event, message))) break;
      }
    } catch (error) {
      if (signal.aborted) return;
      if (!session.signedIn) over = true;
      else if (sent && error.status === 404) {
        // Written and kept meanwhile, or it never got there: then once more.
        if (heard) await settled(message);
        over = heard;
        sent = false;
      } else if (error.status && !heard) {
        over = true;
        message.error = error.message;
      } else sent = true;
      if (!over && !heard && tries > 10) {
        over = true;
        message.error = error.name === 'AbortError' ? 'Trove does not answer.' : error.message;
      }
    }
    if (over) break;
    // The line broke, but not the reply.
    chat.note = 'Connecting again…';
    await wait(Math.min(500 * 2 ** tries++, 8000), signal);
    if (signal.aborted) return;
  }
  if (line !== mine) return;
  line = null;
  Object.assign(chat, { busy: false, note: '', asks: [] });
  if (chat.temporary) end(id);
  else await seen();
}

// A reply that ended while nobody was on the line is in its chat.
async function settled(message) {
  const saved = chat.id !== null && (await api('GET', `chats/${chat.id}`).catch(() => null));
  const last = saved && saved.messages.at(-1);
  if (last?.role === 'assistant') Object.assign(message, { files: [], steps: [], error: '' }, last);
  else message.error ||= 'The connection was lost.';
}

// Asks for a reply to the conversation as it stands. `over` picks another model
// and permissions, for the question box on the front page.
async function answer(over = {}) {
  const key = over.model || chat.model;
  const [provider, ...rest] = key.split(':');
  const asked = [...chat.messages];
  const { effort, internet, data, write, scripts } = { ...settings(), ...over };
  const works = chat.works && scripts;
  const found = chat.models.find((m) => `${m.provider}:${m.model}` === key);
  const reply = named();
  await follow(reply, async (signal) => {
    if (works) await place(asked, signal);
    const size = asked.flatMap((m) => m.files ?? []).reduce((sum, f) => sum + f.data.length, 0);
    const body = {
      provider,
      model: rest.join(':'),
      reply,
      chat: chat.id,
      messages: asked.map(wire),
      effort: found?.efforts.includes(effort) ? effort : '',
      internet,
      data,
      write,
      unattended: !!over.unattended,
      temporary: chat.temporary,
      workspace: chat.folder,
      scripts: works,
      now: new Date().toLocaleString('en-GB', local({ weekday: 'long', year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit' })),
    };
    return within(15_000 + size / 50, signal, (stop) => request('POST', 'ai/chat', body, stop));
  });
}

export async function send(text, files, over) {
  // Said differently: what came after it goes.
  if (chat.editing !== null) chat.messages.length = chat.editing;
  chat.editing = null;
  chat.messages = chat.messages.filter((m) => !empty(m));
  chat.messages.push({ role: 'user', content: text, files });
  await answer(over);
}

export async function retry() {
  while (chat.messages.length && chat.messages.at(-1).role === 'assistant') chat.messages.pop();
  if (chat.messages.length) await answer();
}

// Puts one of your messages back in the box, to be said differently.
export function edit(index) {
  const { content, files } = chat.messages[index];
  Object.assign(chat, { text: content, files: [...(files ?? [])], editing: index });
}

// Starts a planning chat: the request is ready to send, and the model may ask
// to read and change your data.
export function plan(text, now = false) {
  fresh();
  change({ data: 'ask', write: 'ask' });
  // What you typed yourself is sent at once, if there is a model to send it to.
  if (now && chat.model) send(text, []);
  else chat.text = text;
  location.hash = 'chat';
}

// What there is of it stays. Before the server knows of it, there is nothing.
export async function cancel() {
  const mine = line;
  if (!mine || (await end(mine.id))?.ok || line !== mine) return;
  mine.stop.abort();
  line = null;
  Object.assign(chat, { busy: false, note: '', asks: [] });
}
