import { wall } from './zone.js';
import { api, request } from './api.svelte.js';
import { addDays, iso } from './dates.js';
import { events as parse } from './ics.js';
import { follow } from './theme.svelte.js';

// What was last loaded, so that changing tabs shows it at once instead of an
// empty page. null means not loaded yet, which is not the same as empty.
export const cache = $state({ todos: null, habits: null, calendar: null, notes: null, status: null, accounts: null, errors: null, planner: null, memory: null, feeds: null, google: null, notify: null, subscription: null, weather: null, news: null, inbox: null, school: null, agenda: null, chats: null, files: {}, pending: null, pairing: null, brief: null, attention: {}, hosts: null, approvals: null, devices: null, version: null });

// Keep the right on/off button in view while the server is asked again.
export async function loadSubscription() {
  if (!navigator.serviceWorker || !window.PushManager) return;
  const registration = await navigator.serviceWorker.getRegistration();
  cache.subscription = await registration?.pushManager.getSubscription();
}

export async function loadGoogle() {
  await api('GET', 'google').then((g) => (cache.google = g), () => {});
}

// A background poll can finish after a new summary or a read receipt.
// Share the ordering with Home and the initial sign-in requests.
let inboxRead = 0;
let inboxApplied = 0;
export async function loadInbox() {
  const read = ++inboxRead;
  const found = await api('GET', 'inbox');
  if (read > inboxApplied) {
    inboxApplied = read;
    cache.inbox = found;
  }
}

// What the front page lists by time. Google and followed calendars take longer,
// so what they said last stays until they answer again.
export async function loadAgenda(today) {
  const until = addDays(today, 7);
  const [lessons, events, feeds] = await Promise.all([api('GET', `school/events?from=${today}&to=${until}`), api('GET', 'events'), api('GET', 'feeds')]);
  const own = events.filter((e) => e.day >= today && e.day <= until).map((e) => ({ ...e, kind: 'event' }));
  const before = cache.agenda?.far ?? [];
  cache.agenda = { lessons, own, far: before };
  const google = api('GET', `google/events?from=${today}&to=${until}`).then(
    (g) => g.events.map((e) => ({ ...e, kind: 'google' })),
    () => before.filter((e) => e.kind === 'google'),
  );
  const followed = feeds.map((feed) =>
    request('GET', `feeds/${feed.id}/ics`)
      .then((r) => r.text())
      .then((text) => parse(text, today, until).map((e) => ({ ...e, kind: 'feed' })))
      .catch(() => []),
  );
  const far = (await Promise.all([google, ...followed])).flat();
  cache.agenda = { ...cache.agenda, far };
}

export const loadBrief = () =>
  api('GET', 'brief').then(
    (found) => (cache.brief = found),
    () => {},
  );

export const loadPending = () =>
  Promise.all([api('GET', 'ai/pending'), api('GET', 'pair')]).then(
    ([changes, computers]) => ((cache.pending = changes), (cache.pairing = computers)),
    () => {},
  );

export const loadApprovals = async () => {
  const [rules, reviewer] = await Promise.all([api('GET', 'ai/rules'), api('GET', 'ai/reviewer')]);
  cache.approvals = { rules, reviewer };
};

// What waits for you, by page: the menu's dots.
let attentionRequest = 0;
export async function loadAttention() {
  const request = ++attentionRequest;
  try {
    const found = await api('GET', 'attention');
    if (request === attentionRequest) cache.attention = found;
  } catch {
    // Keep the last known reasons while the server is unreachable.
  }
}

// Asked for from several pages: what was asked for last is what stays, also
// when an older answer comes after it.
let news = 0;
export async function loadNews() {
  const mine = ++news;
  try {
    const found = await api('GET', 'news');
    if (mine === news) cache.news = found;
  } catch (error) {
    if (mine === news) throw error;
  }
}

// Every page's first contents are fetched before it is opened, so that it does
// not fill in while you look at it.
export function prefetch() {
  // Inside the Android app: its widgets can sign in now.
  window.TroveApp?.signedIn?.();
  const get = (key, path) => api('GET', path).then((v) => (cache[key] = v), () => {});
  Promise.all(['todos', 'events', 'habits', 'feeds', 'planner'].map((p) => api('GET', p))).then(
    ([todos, events, habits, feeds, planner]) => {
      cache.calendar ??= { google: [], connected: false, todos, events, habits, planner, feeds };
      cache.todos ??= todos;
      cache.habits ??= habits;
    },
    () => {},
  );
  loadAgenda(iso(wall())).catch(() => {});
  loadPending();
  loadBrief();
  get('notes', 'notes');
  loadNews().catch(() => {});
  loadInbox().catch(() => {});
  get('school', 'school');
  get('chats', 'bridges');
  api('GET', 'files?path=').then(
    (found) => (cache.files[''] ??= found.sort((a, b) => b.folder - a.folder || a.name.localeCompare(b.name, undefined, { numeric: true }))),
    () => {},
  );
  get('planner', 'planner');
  get('notify', 'notify');
  loadSubscription().catch(() => {});
  get('memory', 'memory');
  get('feeds', 'feeds');
  get('accounts', 'ai/accounts');
  get('errors', 'errors');
  get('devices', 'devices');
  get('hosts', 'ai/hosts');
  get('version', 'version');
  api('GET', 'status?hours=24').then((s) => (cache.status ??= { ...s, hours: 24 }), () => {});
  loadApprovals().catch(() => {});
  loadGoogle();
  api('GET', 'prefs/appearance').then((a) => follow(a.theme), () => {});
}
