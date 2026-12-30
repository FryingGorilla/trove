// The one terminal. It outlives its tab, so a running command survives a look
// elsewhere.
import { FitAddon } from '@xterm/addon-fit';
import { Terminal } from '@xterm/xterm';
import '@xterm/xterm/css/xterm.css';
import { api } from './api.svelte.js';

export const term = $state({ closed: false, ctrl: false, host: 0, hosts: [], key: null });

let screen = null;
let fit;
let host;
let socket;

const send = (message) => socket?.readyState === WebSocket.OPEN && socket.send(JSON.stringify(message));

export function keys(data) {
  // The next letter after Ctrl becomes its control code.
  if (term.ctrl && data.length === 1) {
    data = String.fromCharCode(data.toUpperCase().charCodeAt(0) & 31);
    term.ctrl = false;
  }
  send({ keys: data });
  screen.focus();
}

// A command another page wants typed in this server's shell. It is not run:
// you read it and press Enter.
let waiting = '';
const type = () => {
  if (waiting && term.host === 0) send({ keys: waiting });
  waiting = '';
};

export function run(command) {
  waiting = command;
  location.hash = 'terminal';
  if (!screen) return;
  if (term.host !== 0) choose(0);
  else if (socket?.readyState === WebSocket.OPEN) type();
  else connect();
}

export async function loadHosts() {
  const found = await api('GET', 'terminal/hosts');
  term.hosts = found.hosts;
  term.key = found.key;
}

export function choose(id) {
  term.host = id;
  connect();
}

export function connect() {
  term.closed = false;
  if (socket) {
    socket.onclose = socket.onmessage = null;
    socket.close();
  }
  screen.reset();
  socket = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/api/terminal?host=${term.host}`);
  socket.binaryType = 'arraybuffer';
  socket.onopen = () => {
    send({ size: [screen.cols, screen.rows] });
    // Once the shell has had a moment to say hello.
    if (waiting) setTimeout(type, 1500);
  };
  socket.onmessage = (event) => screen.write(new Uint8Array(event.data));
  socket.onclose = () => {
    term.closed = true;
    screen.write('\r\n[disconnected]\r\n');
  };
}

// LibreWolf and others scramble what a page reads back from a canvas, which the
// WebGL renderer makes its letters from.
function readable() {
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = 4;
  const paint = canvas.getContext('2d', { willReadFrequently: true });
  paint.fillStyle = '#102030';
  paint.fillRect(0, 0, 4, 4);
  return paint.getImageData(0, 0, 4, 4).data.every((v, i) => v === [16, 32, 48, 255][i % 4]);
}

// The WebGL renderer draws the arrows and boxes of a prompt to the full height
// of a line. Without WebGL, xterm's own page elements do.
async function draw(screen) {
  try {
    if (!readable()) throw new Error('scrambled canvas');
    const { WebglAddon } = await import('@xterm/addon-webgl');
    const webgl = new WebglAddon();
    webgl.onContextLoss(() => webgl.dispose());
    screen.loadAddon(webgl);
  } catch {}
  // Fetched only now; what was drawn before it arrived is drawn again.
  await document.fonts.load('13px "Trove Symbols"', '\ue0b0').catch(() => {});
  screen.clearTextureAtlas();
  screen.refresh(0, screen.rows - 1);
}

// Puts the terminal into `box`. Returns how to take it out again.
export function show(box) {
  const first = !screen;
  if (first) {
    screen = new Terminal({
      cursorBlink: true,
      fontSize: 13,
      // Icons in shell prompts come from the last but one: browsers do not look
      // for them in the fonts you have installed.
      fontFamily: 'ui-monospace, "JetBrains Mono", "DejaVu Sans Mono", "Trove Symbols", monospace',
      theme: { background: '#111111', foreground: '#ededed' },
    });
    fit = new FitAddon();
    screen.loadAddon(fit);
    screen.onData(keys);
    screen.onResize(({ cols, rows }) => send({ size: [cols, rows] }));
    host = document.createElement('div');
    host.style.height = '100%';
  }
  box.append(host);
  if (first) {
    screen.open(host);
    draw(screen);
  }
  // Also runs when the phone keyboard opens or the window changes.
  const watch = new ResizeObserver(() => fit.fit());
  watch.observe(box);
  fit.fit();
  if (first) connect();
  screen.focus();
  return () => {
    watch.disconnect();
    host.remove();
  };
}
