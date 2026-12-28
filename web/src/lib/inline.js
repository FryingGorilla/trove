// What a note's text holds besides words. "[[file:12:60]]" puts file 12 there
// at 60 % of the width, "[[Title]]" links another note, "#word" is a tag.
export const FILE = /\[\[file:(\d+):(\d+)\]\]/g;
const LINK = /\[\[(?!file:)([^[\]\n]+)\]\]/g;
const TAG = /(?<=^|\s)#([\p{L}\p{N}_/-]*\p{L}[\p{L}\p{N}_/-]*)/gu;

export const tags = (body) => [...new Set([...body.matchAll(TAG)].map((m) => m[1].toLowerCase()))];
export const links = (body) => [...body.matchAll(LINK)].map((m) => m[1].trim().toLowerCase());
export const relink = (body, from, to) => body.replace(LINK, (all, title) => (title.trim().toLowerCase() === from.toLowerCase() ? `[[${to}]]` : all));
export const words = (body) => body.replace(FILE, '').trim();
export const without = (body, file) => body.replace(new RegExp(`\\n?\\[\\[file:${file}:\\d+\\]\\]`, 'g'), '');

// The first lines of a note for its card, without the Markdown marks.
export function preview(body, most = 8) {
  return words(body)
    .split('\n')
    .filter((l) => l.trim())
    .slice(0, most)
    .map((line) => {
      const check = line.match(/^\s*[-*+] \[([ xX])\] ?(.*)$/);
      const head = line.match(/^#{1,6} +(.*)$/);
      const text = (check?.[2] ?? head?.[1] ?? line.replace(/^\s*[-*+] /, '• ')).replace(/\[\[([^\]]+)\]\]/g, '$1').replace(/(\*\*|__|~~|`)/g, '');
      return { kind: check ? 'check' : head ? 'head' : 'text', done: !!check && check[1] !== ' ', text };
    });
}
