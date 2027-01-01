// The open conversation. It lives outside the view, so a reply keeps arriving
// while you look at another tab.

import { local } from './zone.js';
import { api, request, session, status } from './api.svelte.js';

const remembered = () => localStorage.getItem('model') || '';

export const chat = $state({
  id: null,
  messages: [],
  model: remembered(), // "provider:model"
  // Remembered, so the picker does not flash while the server is asked.
  models: JSON.parse(localStorage.getItem('models') || '[]'),
  notes: [],
  hears: false, // whether a model can write down what you say
  chats: [],
  busy: false,
  note: '', // "Waking the PC…"
  asks: [], // tools waiting for a yes or no
  text: '', // in the box, not sent yet
  files: [],
  editing: null, // the message of yours being changed, by its place
  temporary: false, // kept nowhere, and without the memory
  settings: JSON.parse(localStorage.getItem('chat-settings') || '{}'), // by model
});

// Thinking level, internet, reading and writing, remembered for each model.
export const settings = () => ({ effort: '', internet: 'ask', data: 'deny', write: 'deny', ...chat.settings[chat.model] });

export function change(fields) {
  chat.settings[chat.model] = { ...settings(), ...fields };
  localStorage.setItem('chat-settings', JSON.stringify(chat.settings));
}

export async function approve(ask, allow, always = false) {
  chat.asks = chat.asks.filter((a) => a.id !== ask.id);
  await api('POST', 'ai/approve', { id: ask.id, allow, always }).catch(() => {});
}

const wire = ({ role, content, files }) => ({ role, content, files: files ?? [] });

let stop = null;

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
  const keys = found.models.map((m) => `${m.provider}:${m.model}`);
  // Keep a choice that is only missing because its machine is asleep.
  if (!chat.model && keys.length) chat.model = keys[0];
}

export const loadChats = async () => (chat.chats = await api('GET', 'chats'));

export function fresh(temporary = false) {
  stop?.abort();
  Object.assign(chat, { id: null, messages: [], busy: false, note: '', asks: [], editing: null, temporary });
}

// A chat that would be lost, or a reply on its way: no time to load the page anew.
export const inUse = () => chat.busy || !!chat.text || (chat.temporary && chat.messages.length > 0);

export async function open(id) {
  const saved = await api('GET', `chats/${id}`);
  fresh();
  Object.assign(chat, { id, messages: saved.messages });
  choose(saved.model);
}

export async function remove(id) {
  if (id === chat.id) fresh(chat.temporary);
  if (id !== null) await api('DELETE', `chats/${id}`);
  await loadChats();
}

// Takes one message out, for good. A chat with none left goes too.
export async function removeMessage(index) {
  chat.messages.splice(index, 1);
  if (chat.messages.some((m) => m.content || m.files?.length)) await save();
  else await remove(chat.id);
}

// What the model is sent. A deleted message can leave two from one side in a
// row, or a reply first, which some models refuse.
function turns(messages) {
  const list = [];
  for (const { role, content, files } of messages.map(wire)) {
    const last = list.at(-1);
    if (last?.role === role) {
      last.content = `${last.content}\n\n${content}`;
      last.files = [...last.files, ...files];
    } else if (last || role === 'user') list.push({ role, content, files });
  }
  return list;
}

async function save(model = chat.model) {
  if (chat.temporary) return;
  const body = {
    model,
    messages: chat.messages.filter((m) => m.content || m.files?.length).map(wire),
  };
  if (chat.id === null) chat.id = (await api('POST', 'chats', body)).id;
  else await api('PUT', `chats/${chat.id}`, body);
  await loadChats();
}

export async function* lines(body) {
  const reader = body.pipeThrough(new TextDecoderStream()).getReader();
  let pending = '';
  for (;;) {
    const { value, done } = await reader.read();
    if (done) return;
    const parts = (pending + value).split('\n');
    pending = parts.pop();
    for (const line of parts) if (line) yield JSON.parse(line);
  }
}

// Asks for a reply to the conversation as it stands. `over` picks another model
// and permissions, for the question box on the front page.
async function answer(over = {}) {
  const key = over.model || chat.model;
  const [provider, ...rest] = key.split(':');
  const history = turns(chat.messages);
  const { effort, internet, data, write } = { ...settings(), ...over };
  const found = chat.models.find((m) => `${m.provider}:${m.model}` === key);
  chat.messages.push({ role: 'assistant', content: '', tools: [] });
  const reply = chat.messages.at(-1);
  const controller = (stop = new AbortController());
  chat.busy = true;
  chat.note = '';
  try {
    const res = await request('POST', 'ai/chat', {
      provider,
      model: rest.join(':'),
      messages: history,
      effort: found?.efforts.includes(effort) ? effort : '',
      internet,
      data,
      write,
      unattended: !!over.unattended,
      temporary: chat.temporary,
      now: new Date().toLocaleString('en-GB', local({ weekday: 'long', year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit' })),
    }, controller.signal);
    let ended = false;
    for await (const event of lines(res.body)) {
      if (event.delta !== undefined) {
        reply.content += event.delta;
        chat.note = '';
      } else if (event.status) chat.note = event.status;
      else if (event.tool) reply.tools.push(event.tool);
      else if (event.ask) {
        // It is waiting for you now, not for the model.
        chat.note = '';
        chat.asks.push(event.ask);
      }
      else if (event.error) {
        reply.error = event.error;
        ended = true;
      } else if (event.done) ended = true;
    }
    if (!ended) reply.error = 'The connection was lost.';
  } catch (error) {
    if (error.name !== 'AbortError' && session.signedIn) reply.error = status.error || 'The connection was lost.';
  }
  // Another conversation was opened meanwhile: this one is over.
  if (stop !== controller) return;
  chat.busy = false;
  chat.note = '';
  chat.asks = [];
  await save(key).catch(() => {});
}

export async function send(text, files, over) {
  // Said differently: what came after it goes.
  if (chat.editing !== null) chat.messages.length = chat.editing;
  chat.editing = null;
  chat.messages = chat.messages.filter((m) => m.content || m.files?.length);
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

export const cancel = () => stop?.abort();
