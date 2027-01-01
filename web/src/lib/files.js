// Turns a picked, pasted or dropped file into attachments for a model.
import { LARGEST } from './workspace.js';

const MAX_SIDE = 1600;
const MAX_TEXT = 200_000;
// More than this is better looked at in the workspace.
const MUCH_TEXT = 60_000;
const MAX_PICTURE = 3_700_000;
const MAX_PDF = 10 << 20;
// Claude opens no more than this; longer ones go as text.
const MAX_PAGES = 100;
const MAX_SCANS = 10;
const PICTURES = ['image/png', 'image/jpeg', 'image/webp', 'image/gif'];

export function base64(buffer) {
  const bytes = new Uint8Array(buffer);
  let binary = '';
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(binary);
}

function canvas(width, height) {
  return Object.assign(document.createElement('canvas'), { width: Math.round(width), height: Math.round(height) });
}

// LibreWolf and Tor hand a page scrambled pixels unless you allow it to read
// its own drawings. Then a picture made smaller here would be noise.
export function scrambled() {
  const context = canvas(4, 4).getContext('2d');
  context.fillStyle = '#123456';
  context.fillRect(0, 0, 4, 4);
  return context.getImageData(0, 0, 4, 4).data.some((v, i) => Math.abs(v - [0x12, 0x34, 0x56, 255][i % 4]) > 3);
}
export const ALLOW = 'This browser scrambles pictures that a page makes. Allow it for Trove: the picture icon left of the address';

export async function jpeg(from) {
  const blob = await new Promise((done) => from.toBlob(done, 'image/jpeg', 0.85));
  return { mime: 'image/jpeg', data: base64(await blob.arrayBuffer()) };
}

// The size to draw something at: models do not need more, and uploads stay small.
export function fitted(width, height) {
  const scale = Math.min(1, MAX_SIDE / Math.max(width, height));
  return canvas(width * scale, height * scale);
}

export async function picture(file) {
  const name = file.name || 'Picture';
  if (scrambled()) {
    if (file.size > MAX_PICTURE || !PICTURES.includes(file.type)) throw new Error(`${ALLOW}. Or pick a picture under 3.7 MB.`);
    return { name, mime: file.type, data: base64(await file.arrayBuffer()) };
  }
  const bitmap = await createImageBitmap(file);
  const small = fitted(bitmap.width, bitmap.height);
  const context = small.getContext('2d');
  context.fillStyle = 'white';
  context.fillRect(0, 0, small.width, small.height);
  context.drawImage(bitmap, 0, 0, small.width, small.height);
  return { name, ...(await jpeg(small)) };
}

// A page as it looks, for a scan that has no text in it.
async function scan(page) {
  const full = page.getViewport({ scale: 1 });
  const small = fitted(full.width * 4, full.height * 4);
  await page.render({ canvas: small, viewport: page.getViewport({ scale: small.width / full.width }) }).promise;
  return jpeg(small);
}

// Claude opens a PDF itself. The others get what it says, or pictures of it.
async function pdf(file, model) {
  if (file.size > MAX_PDF) throw new Error(`${file.name} is too large (10 MB at most for a PDF).`);
  const buffer = await file.arrayBuffer();
  const data = base64(buffer);
  const reader = await import('pdfjs-dist');
  reader.GlobalWorkerOptions.workerSrc = new URL('pdfjs-dist/build/pdf.worker.min.mjs', import.meta.url).href;
  const opened = await reader.getDocument({ data: new Uint8Array(buffer) }).promise.catch((error) => {
    throw new Error(error.name === 'PasswordException' ? `${file.name} is locked with a password.` : `${file.name} could not be opened.`);
  });
  const count = opened.numPages;
  let text = '';
  for (let n = 1; n <= count && text.length < 2 * MAX_TEXT; n++) {
    const { items } = await (await opened.getPage(n)).getTextContent();
    const says = items.map((i) => i.str + (i.hasEOL ? '\n' : '')).join('').trim();
    if (says) text += `[Page ${n} of ${count}]\n${says}\n\n`;
  }
  const opens = model?.provider === 'claude' && count <= MAX_PAGES;
  const empty = text.length < 40 * Math.min(count, 5);
  if (opens || !empty) return opens ? { name: file.name, mime: file.type, data, text } : { name: file.name, mime: 'text/plain', data: text };
  if (!model?.images || count > MAX_SCANS) throw new Error(`${file.name} is a scan without text. ${count > MAX_PAGES ? 'It has too many pages.' : 'Claude can read it.'}`);
  if (scrambled()) throw new Error(`${ALLOW}.`);
  const pages = [];
  for (let n = 1; n <= count; n++) pages.push({ name: `${file.name}, page ${n}`, ...(await scan(await opened.getPage(n))) });
  return pages;
}

async function words(file, works) {
  const only = `${file.name} is not a text file. Text, pictures and PDFs can be attached.`;
  const long = works && file.size > MUCH_TEXT;
  if (file.size > MAX_TEXT && !long) throw new Error(/^(text\/|$)|json|xml|script/.test(file.type) ? `${file.name} is too large (200 kB at most for text).` : only);
  const data = await (long ? file.slice(0, 3000) : file).text();
  if (data.includes('\0')) throw new Error(only);
  return { name: file.name, mime: 'text/plain', data: long ? `${data}\n…\n(This is only how it begins.)` : data };
}

// What a model is shown of a file itself.
async function shown(file, model, works) {
  if (file.type.startsWith('image/')) {
    if (!model?.images) throw new Error('This model cannot look at pictures.');
    return [await picture(file)];
  }
  if (file.type === 'application/pdf') return [await pdf(file, model)].flat();
  return [await words(file, works)];
}

// Always a list: a scan becomes one picture for each page. `works`: the model has
// a place to run scripts in, and the file goes there as well, whatever it is.
export async function attach(file, model, works) {
  if (!works) return shown(file, model);
  if (file.size > LARGEST) throw new Error(`${file.name} is too large (300 MB at most).`);
  const found = await shown(file, model, works).catch(() => []);
  if (found.length === 1) return [{ ...found[0], raw: file }];
  return [{ name: file.name || 'File', mime: 'application/octet-stream', data: '', raw: file }, ...found];
}
