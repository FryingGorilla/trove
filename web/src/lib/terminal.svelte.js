// The terminals, one for each tab. They outlive the page that shows them, so a
// running command survives a look elsewhere.
//
// They are drawn with page elements. WebGL would be a little faster, but browsers
// that resist fingerprinting (LibreWolf) misreport the size of a pixel, and it
// then draws the letters where nobody sees them.
import { FitAddon } from '@xterm/addon-fit';
import { Terminal } from '@xterm/xterm';
import '@xterm/xterm/css/xterm.css';
import { api } from './api.svelte.js';

const touch = matchMedia('(pointer: coarse)').matches;

export const term = $state({
  // { id, host, name, state, title }; the state is "connecting", "open", "lost"
  // (the connection broke) or "ended" (the shell did).
  sessions: [],
  active: 0,
  // Held for the next key, from the row of extra keys.
  ctrl: false,
  alt: false,
  hosts: [],
  key: null,
  size: Number(localStorage.getItem('terminal-size')) || (touch ? 12 : 14),
});

const live = new Map();
// Where the page shows them, while it is open.
let place = null;
let copyFailed;

const current = () => term.sessions.find((s) => s.id === term.active);
const send = ({ socket }, message) => socket?.readyState === WebSocket.OPEN && socket.send(JSON.stringify(message));
const showing = (session, it) => term.active === session.id && !!place && it.box.parentNode === place;
export const inUse = () => term.sessions.some((s) => s.state === 'connecting' || s.state === 'open');

function release() {
  term.ctrl = term.alt = false;
  live.get(term.active)?.stopSwipe?.();
}

const LOOK = {
  cursorBlink: true,
  scrollback: 3000,
  theme: {
    background: '#0f0f10', foreground: '#ededed', cursor: '#60a5fa', cursorAccent: '#0f0f10', selectionBackground: '#2b4a7a',
    black: '#2c2c30', red: '#f87171', green: '#4ade80', yellow: '#fbbf24', blue: '#60a5fa', magenta: '#c297ff', cyan: '#22d3ee', white: '#d4d4d8',
    brightBlack: '#8b8b94', brightRed: '#fca5a5', brightGreen: '#86efac', brightYellow: '#fde047', brightBlue: '#93c5fd', brightMagenta: '#d8b4fe', brightCyan: '#67e8f9', brightWhite: '#fafafa',
  },
};

// xterm measures a letter once, so the font has to be there first. The big one
// with the icons follows when it has arrived.
const LETTERS = '"Trove Mono", monospace';
const ICONS = '"Trove Mono", "Trove Symbols", monospace';
let family = LETTERS;
let fonts;
function loadFonts() {
  const load = (font, text) => document.fonts.load(font, text).catch(() => {});
  fonts ??= Promise.all([load('14px "Trove Mono"'), load('bold 14px "Trove Mono"')]).then(() => {
    load('14px "Trove Symbols"', '\uf015').then(() => {
      family = ICONS;
      for (const { screen } of live.values()) screen.options.fontFamily = family;
    });
  });
  return fonts;
}

export async function loadHosts() {
  const found = await api('GET', 'terminal/hosts');
  term.hosts = found.hosts;
  term.key = found.key;
}

// Opens a tab. `command` is typed in it but not run: you read it and press Enter.
let last = 0;
export async function open(host = 0, command = '') {
  const id = ++last;
  const name = term.hosts.find((h) => h.id === host)?.name ?? 'This server';
  const same = term.sessions.filter((s) => s.host === host).map((s) => s.number);
  const number = Math.max(0, ...same) + 1;
  term.sessions.push({ id, host, name, number, state: 'connecting', title: '' });
  select(id);
  await loadFonts();
  const session = term.sessions.find((s) => s.id === id);
  if (!session) return;

  const screen = new Terminal({ ...LOOK, fontFamily: family, fontSize: term.size });
  const box = document.createElement('div');
  const it = { screen, fit: new FitAddon(), box, socket: null, waiting: command };
  live.set(id, it);
  box.style.height = '100%';
  screen.loadAddon(it.fit);
  screen.onData((data) => typed(session, it, data));
  screen.onResize(({ cols, rows }) => send(it, { size: [cols, rows] }));
  screen.onTitleChange((title) => (session.title = title));
  screen.attachCustomKeyEventHandler((event) => copies(event, session, it));
  if (touch) it.stopSwipe = swipes(session, it);
  if (term.active === id) front();
  connect(id);
}

// Types a command another page wants run on this server.
export function run(command) {
  open(0, command);
  location.hash = 'terminal';
}

function hangUp(it) {
  clearTimeout(it.quiet);
  if (!it.socket) return;
  it.socket.onopen = it.socket.onmessage = it.socket.onclose = null;
  it.socket.close();
  it.socket = null;
}

// Leaves whatever a program had switched on when it was cut off: its own screen,
// the mouse, colours.
function tidy(screen) {
  // Once everything that came before is drawn.
  return new Promise((done) => screen.write('', () => {
    // Anywhere else this would move the cursor to where it once was.
    const own = screen.buffer.active.type === 'alternate' ? '\x1b[?1049l' : '';
    screen.write(`${own}\x1b[!p\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[0m\r\n`);
    done();
  }));
}

export async function connect(id = term.active) {
  const session = term.sessions.find((s) => s.id === id);
  const it = live.get(id);
  if (!session || !it || it.socket) return;
  const replacement = session.state === 'lost' || session.state === 'ended';
  if (!replacement && it.tidying) return;
  session.state = 'connecting';
  if (replacement) {
    if (term.active === id) release();
    session.title = '';
    await it.tidying;
    if (live.get(id) !== it) return;
    it.tidying = null;
    it.screen.write('\r\n--- Opening a new shell ---\r\n');
  }
  const scheme = location.protocol === 'https:' ? 'wss' : 'ws';
  const socket = new WebSocket(`${scheme}://${location.host}/api/terminal?host=${session.host}`);
  it.socket = socket;
  socket.binaryType = 'arraybuffer';
  socket.onopen = () => {
    send(it, { size: [it.screen.cols, it.screen.rows] });
  };
  socket.onmessage = (event) => {
    // The first bytes might be wake or SSH progress, as shown in the terminal.
    session.state = 'open';
    it.screen.write(new Uint8Array(event.data));
    if (!it.waiting) return;
    // Once the shell has said hello.
    clearTimeout(it.quiet);
    it.quiet = setTimeout(() => {
      send(it, { keys: it.waiting });
      it.waiting = '';
    }, 500);
  };
  socket.onclose = (event) => {
    // A suggested command belongs only to the shell that was requested.
    it.waiting = '';
    clearTimeout(it.quiet);
    it.socket = null;
    if (term.active === id) release();
    session.state = event.wasClean ? 'ended' : 'lost';
    it.tidying = tidy(it.screen);
  };
}

// Puts the active terminal into the page.
function front(withFocus = true) {
  if (!place) return;
  const it = live.get(term.active);
  if (!it) return place.replaceChildren();
  if (it.box.parentNode !== place) place.replaceChildren(it.box);
  if (!it.screen.element) it.screen.open(it.box);
  it.fit.fit();
  if (withFocus) focus();
}

// Not on a phone, where that would bring up its keyboard.
export function focus() {
  if (!touch) live.get(term.active)?.screen.focus();
}

export function select(id, withFocus = true) {
  if (term.active !== id) {
    live.get(term.active)?.screen.blur();
    release();
  }
  term.active = id;
  front(withFocus);
}

export function close(id) {
  const at = term.sessions.findIndex((s) => s.id === id);
  if (at < 0) return;
  const it = live.get(id);
  if (term.active === id) release();
  term.sessions.splice(at, 1);
  if (it) {
    it.stopSwipe?.();
    hangUp(it);
    it.screen.dispose();
    it.box.remove();
    live.delete(id);
  }
  if (term.active === id) select((term.sessions[at] ?? term.sessions.at(-1))?.id ?? 0);
}

// Shows the terminals in `box`. Returns how to take them out again.
export function show(box, onCopyFailed) {
  place = box;
  copyFailed = onCopyFailed;
  if (term.sessions.length) front();
  else open();
  // Also runs when the phone keyboard opens or the window changes.
  const watch = new ResizeObserver(() => live.get(term.active)?.fit.fit());
  watch.observe(box);
  return () => {
    watch.disconnect();
    live.get(term.active)?.screen.blur();
    release();
    box.replaceChildren();
    place = null;
    copyFailed = null;
  };
}

export function zoom(by) {
  term.size = Math.min(24, Math.max(9, term.size + by));
  localStorage.setItem('terminal-size', term.size);
  for (const { screen } of live.values()) screen.options.fontSize = term.size;
  live.get(term.active)?.fit.fit();
}

// A phone that slept comes back to a broken connection. Not for a computer that
// this would wake.
document.addEventListener('visibilitychange', () => {
  if (document.visibilityState !== 'visible') return release();
  const session = current();
  if (!place || session?.state !== 'lost') return;
  if (!term.hosts.find((h) => h.id === session.host)?.computer) connect();
});
window.addEventListener('blur', release);

/* Keys */

function typed(session, it, data) {
  // xterm also emits program replies here, including when its screen is detached.
  // Extra keys and clipboard input check their originating session before sending.
  if (!showing(session, it)) return send(it, { keys: data });
  if (session.state === 'lost' || session.state === 'ended') {
    if (data === '\r') connect(session.id);
    return;
  }
  if (data.length === 1 && (term.ctrl || term.alt)) {
    // A letter with Ctrl becomes its control code; Alt sends Escape before it.
    if (term.ctrl && /[ -~]/.test(data)) data = String.fromCharCode(data.toUpperCase().charCodeAt(0) & 31);
    if (term.alt) data = `\x1b${data}`;
    term.ctrl = term.alt = false;
  }
  send(it, { keys: data });
}

const MOVES = { up: 'A', down: 'B', right: 'C', left: 'D', home: 'H', end: 'F' };

// One of the extra keys: a name from above, or what it types.
export function press(key, id = term.active) {
  if (id !== term.active) return;
  const session = current();
  const it = live.get(id);
  if (!it || !showing(session, it)) return;
  if (!MOVES[key]) return typed(session, it, key);
  const held = 1 + (term.alt ? 2 : 0) + (term.ctrl ? 4 : 0);
  term.ctrl = term.alt = false;
  // Full-screen programs ask for arrows of their own.
  const start = it.screen.modes.applicationCursorKeysMode ? '\x1bO' : '\x1b[';
  typed(session, it, (held > 1 ? `\x1b[1;${held}` : start) + MOVES[key]);
}

// Ctrl+C copies what is selected and otherwise interrupts, as usual. With Shift
// it only ever copies, and does not open the browser's own tools.
function copies(event, session, it) {
  if (event.type !== 'keydown' || !event.ctrlKey || event.altKey || event.key.toLowerCase() !== 'c') return true;
  const { screen } = it;
  const selected = screen.getSelection();
  if (!selected && !event.shiftKey) return true;
  event.preventDefault();
  if (selected) writeClipboard(selected).then((written) => {
    if (!showing(session, it)) return;
    if (!written) {
      if (!copyFailed) return;
      copyFailed(selected);
    }
    if (screen.getSelection() === selected) screen.clearSelection();
  });
  return false;
}

export async function writeClipboard(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

export async function paste() {
  const session = current();
  const it = live.get(session?.id);
  if (!it?.socket) return;
  const socket = it.socket;
  // The Android app and some browsers do not let a page read the clipboard.
  let text;
  try {
    text = await navigator.clipboard?.readText();
  } catch {
    // Let the user paste into a prompt instead.
  }
  if (!showing(session, it) || it.socket !== socket) return;
  const wanted = text ?? prompt('Paste here:');
  if (wanted) it.screen.paste(wanted);
}

// Everything the active terminal still has, as text.
export function text() {
  const buffer = live.get(term.active)?.screen.buffer.active;
  let all = '';
  for (let i = 0; i < (buffer?.length ?? 0); i++) {
    // A line too long for the window goes on in the next row.
    const goesOn = buffer.getLine(i + 1)?.isWrapped;
    all += buffer.getLine(i).translateToString(!goesOn) + (goesOn ? '' : '\n');
  }
  return all.trim();
}

/* Touch: xterm itself only knows the mouse wheel. */

function scroll(session, { screen }, lines, { clientX, clientY }) {
  const mouse = screen.modes.mouseTrackingMode !== 'none';
  if (!mouse && screen.buffer.active.type === 'normal') return screen.scrollLines(lines);
  // A full-screen program scrolls itself: with the wheel if it listens to the
  // mouse, else with the arrows.
  for (let i = 0; i < Math.abs(lines); i++) {
    if (!mouse) press(lines < 0 ? 'up' : 'down', session.id);
    else screen.element.querySelector('.xterm-screen')?.dispatchEvent(new WheelEvent('wheel', { deltaY: Math.sign(lines) * 100, clientX, clientY, bubbles: true, cancelable: true }));
  }
}

function swipes(session, it) {
  let at = null;
  let speed = 0;
  let rest = 0;
  let moved = false;
  let gliding;
  const stop = () => {
    cancelAnimationFrame(gliding);
    at = null;
  };

  const by = (pixels) => {
    const row = it.box.clientHeight / it.screen.rows;
    if (!at || !showing(session, it) || !Number.isFinite(row) || row < 1) return false;
    rest += pixels;
    const lines = Math.trunc(rest / row);
    rest -= lines * row;
    if (lines) scroll(session, it, lines, at);
    return true;
  };
  const glide = () => {
    speed *= 0.95;
    if (Math.abs(speed) < 0.05 || !by(speed * 16)) return stop();
    gliding = requestAnimationFrame(glide);
  };
  it.box.addEventListener('touchstart', (event) => {
    stop();
    if (!showing(session, it) || event.touches.length !== 1) return;
    const { clientX, clientY } = event.touches[0];
    at = { clientX, clientY, time: event.timeStamp, from: clientY };
    speed = rest = 0;
    moved = false;
  }, { passive: true });
  it.box.addEventListener('touchmove', (event) => {
    if (!at || event.touches.length !== 1) return;
    const { clientX, clientY } = event.touches[0];
    // A finger is never quite still.
    if (!moved && Math.abs(clientY - at.from) < 8) return;
    moved = true;
    const pixels = at.clientY - clientY;
    speed = 0.7 * (pixels / Math.max(1, event.timeStamp - at.time)) + 0.3 * speed;
    at = { ...at, clientX, clientY, time: event.timeStamp };
    if (!by(pixels)) stop();
  }, { passive: true });
  it.box.addEventListener('touchend', (event) => {
    if (!at || !showing(session, it)) return;
    if (moved) {
      if (event.timeStamp - at.time < 60) glide();
      else stop();
      return;
    }
    stop();
    // Brings the keyboard up, also when it was only hidden before.
    it.screen.blur();
    it.screen.focus();
  });
  it.box.addEventListener('touchcancel', stop);
  return stop;
}
