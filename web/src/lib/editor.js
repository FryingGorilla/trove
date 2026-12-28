// The note editor: Markdown that shows its formatting while being typed. The
// text stays plain Markdown; the marks are only hidden away from the cursor.
import { autocompletion } from '@codemirror/autocomplete';
import { defaultKeymap, history, historyKeymap } from '@codemirror/commands';
import { markdown, markdownLanguage } from '@codemirror/lang-markdown';
import { HighlightStyle, syntaxHighlighting, syntaxTree } from '@codemirror/language';
import { EditorState, StateEffect, StateField } from '@codemirror/state';
import { Decoration, EditorView, WidgetType, keymap, placeholder } from '@codemirror/view';
import { tags as t } from '@lezer/highlight';
import { FILE, links, tags } from './inline.js';

const look = HighlightStyle.define([
  { tag: t.strong, fontWeight: '700' },
  { tag: t.emphasis, fontStyle: 'italic' },
  { tag: t.strikethrough, textDecoration: 'line-through' },
  { tag: t.monospace, fontFamily: 'ui-monospace, monospace' },
  { tag: [t.link, t.url], color: 'var(--accent)' },
  { tag: t.heading, fontWeight: '700' },
]);

const refresh = StateEffect.define();

class Box extends WidgetType {
  constructor(done) {
    super();
    this.done = done;
  }
  eq(other) {
    return other.done === this.done;
  }
  toDOM(view) {
    const box = Object.assign(document.createElement('input'), { type: 'checkbox', checked: this.done, className: 'cm-check' });
    box.setAttribute('aria-label', 'Done');
    box.onmousedown = (e) => e.preventDefault();
    box.onclick = (e) => {
      e.preventDefault();
      const at = view.posAtDOM(box);
      view.dispatch({ changes: { from: at + 3, to: at + 4, insert: this.done ? ' ' : 'x' } });
    };
    return box;
  }
  ignoreEvent() {
    return true;
  }
}

class Bullet extends WidgetType {
  toDOM() {
    return Object.assign(document.createElement('span'), { className: 'cm-bullet', textContent: '•' });
  }
}

// Lets a picture be dragged to another place in the text. A finger holds it
// first, so that swiping over it still scrolls.
function movable(view, box, media) {
  let drag = null;
  let mark = null;
  const still = (e) => drag?.active && e.preventDefault();
  media.draggable = false;
  media.oncontextmenu = (e) => e.preventDefault();
  media.addEventListener('touchmove', still, { passive: false });

  // Where a drop at this height would go: between two lines.
  const target = (y) => {
    const height = y - view.documentTop;
    const block = view.lineBlockAtHeight(height);
    const after = height > block.top + block.height / 2;
    return { block, after, edge: view.documentTop + block.top + (after ? block.height : 0) };
  };

  const start = () => {
    drag.active = true;
    box.classList.add('moving');
    mark = document.body.appendChild(Object.assign(document.createElement('div'), { className: 'drop-mark' }));
  };
  const end = () => {
    clearTimeout(drag?.timer);
    box.classList.remove('moving');
    mark?.remove();
    mark = drag = null;
  };

  media.onpointerdown = (e) => {
    if (e.button) return;
    media.setPointerCapture(e.pointerId);
    drag = { x: e.clientX, y: e.clientY, touch: e.pointerType === 'touch', active: false };
    if (drag.touch) drag.timer = setTimeout(start, 300);
  };
  media.onpointermove = (e) => {
    if (!drag) return;
    const far = Math.hypot(e.clientX - drag.x, e.clientY - drag.y) > 8;
    if (!drag.active) {
      // A finger that moves before the hold is up is scrolling.
      if (far) drag.touch ? end() : start();
      if (!drag?.active) return;
    }
    if (e.clientY < 60) scrollBy(0, -12);
    else if (e.clientY > innerHeight - 90) scrollBy(0, 12);
    const around = view.contentDOM.getBoundingClientRect();
    Object.assign(mark.style, { left: `${around.left}px`, width: `${around.width}px`, top: `${target(e.clientY).edge - 1}px` });
  };
  media.onpointercancel = end;
  media.onpointerup = (e) => {
    const active = drag?.active;
    end();
    if (!active) return;
    const { doc } = view.state;
    const own = doc.lineAt(view.posAtDOM(box));
    const { block, after } = target(e.clientY);
    if (block.from <= own.to && block.to >= own.from) return;
    // The line goes with one of its line breaks.
    const cut = own.to < doc.length ? { from: own.from, to: own.to + 1 } : { from: Math.max(0, own.from - 1), to: own.to };
    const put = after ? { from: block.to, insert: `\n${own.text}` } : { from: block.from, insert: `${own.text}\n` };
    view.dispatch({ changes: [cut, put] });
  };
}

// A picture, drawing or recording standing in the text.
class Held extends WidgetType {
  constructor(file, width, host) {
    super();
    Object.assign(this, { file, width, host });
  }
  eq(other) {
    return other.file.id === this.file.id && other.width === this.width;
  }
  toDOM(view) {
    const { file, host } = this;
    const audio = file.mime.startsWith('audio/');
    const box = document.createElement('div');
    box.className = 'embed';
    const inner = box.appendChild(document.createElement('div'));
    inner.style.width = audio ? '100%' : `${this.width}%`;
    inner.className = 'holder';
    const media = inner.appendChild(document.createElement(audio ? 'audio' : 'img'));
    media.src = `/api/note-files/${file.id}`;
    if (audio) Object.assign(media, { controls: true, preload: 'none' });
    else {
      media.alt = file.mime === 'image/png' ? 'Drawing' : 'Picture';
      if (file.mime === 'image/png') media.className = 'sketch';
      media.onload = () => view.requestMeasure();
      movable(view, box, media);
    }
    const remove = inner.appendChild(Object.assign(document.createElement('button'), { className: 'remove', textContent: '×' }));
    remove.setAttribute('aria-label', 'Remove');
    remove.onclick = () => host.detach(file);
    if (audio) return box;
    const grip = inner.appendChild(Object.assign(document.createElement('span'), { className: 'grip', textContent: '⤡' }));
    grip.setAttribute('aria-label', 'Size');
    let width = null;
    grip.onpointerdown = (e) => {
      e.preventDefault();
      grip.setPointerCapture(e.pointerId);
      width = this.width;
    };
    grip.onpointermove = (e) => {
      if (width === null) return;
      const around = box.getBoundingClientRect();
      width = Math.min(100, Math.max(20, Math.round(((e.clientX - around.left) / around.width) * 100)));
      inner.style.width = `${width}%`;
    };
    grip.onpointerup = grip.onpointercancel = () => {
      if (width === null) return;
      const from = view.posAtDOM(box);
      const text = view.state.doc.sliceString(from).match(/^\[\[file:\d+:\d+\]\]/)?.[0];
      if (text) view.dispatch({ changes: { from, to: from + text.length, insert: `[[file:${file.id}:${width}]]` } });
      width = null;
    };
    return box;
  }
  ignoreEvent() {
    return true;
  }
}

function decorate(state, host) {
  const out = [];
  const doc = state.doc;
  const text = doc.toString();
  const cursor = state.selection.main;
  const touched = (from, to) => host.focused && cursor.from <= to && cursor.to >= from;
  const lineTouched = (pos) => {
    const line = doc.lineAt(pos);
    return touched(line.from, line.to);
  };
  const hide = (from, to, widget) => from < to && out.push(Decoration.replace(widget ? { widget } : {}).range(from, to));

  syntaxTree(state).iterate({
    enter: ({ name, from, to, node }) => {
      const heading = name.match(/^ATXHeading(\d)/);
      if (heading) out.push(Decoration.line({ class: `cm-h cm-h${heading[1]}` }).range(doc.lineAt(from).from));
      else if (name === 'HeaderMark' && !lineTouched(from)) hide(from, doc.sliceString(to, to + 1) === ' ' ? to + 1 : to);
      else if (['EmphasisMark', 'StrikethroughMark', 'CodeMark'].includes(name) && node.parent.name !== 'FencedCode') {
        if (!touched(node.parent.from, node.parent.to)) hide(from, to);
      } else if (name === 'ListMark') {
        const task = doc.sliceString(to, to + 5).match(/^ \[([ xX])\]/);
        if (task) {
          const done = task[1] !== ' ';
          hide(from, Math.min(to + 5, doc.lineAt(from).to), new Box(done));
          if (done) out.push(Decoration.line({ class: 'cm-done' }).range(doc.lineAt(from).from));
        } else if (/^[-*+]$/.test(doc.sliceString(from, to)) && !lineTouched(from)) hide(from, to, new Bullet());
      }
    },
  });

  for (const m of text.matchAll(FILE)) {
    const file = host.files.find((f) => f.id === +m[1]);
    const line = doc.lineAt(m.index);
    if (file && line.text === m[0]) out.push(Decoration.replace({ widget: new Held(file, +m[2], host), block: true }).range(line.from, line.to));
  }
  for (const m of text.matchAll(/\[\[(?!file:)([^[\]\n]+)\]\]/g)) {
    const to = m.index + m[0].length;
    out.push(Decoration.mark({ class: 'cm-link', attributes: { 'data-note': m[1].trim() } }).range(m.index + 2, to - 2));
    if (!touched(m.index, to)) {
      hide(m.index, m.index + 2);
      hide(to - 2, to);
    }
  }
  for (const m of text.matchAll(/(?<=^|\s)#[\p{L}\p{N}_/-]*\p{L}[\p{L}\p{N}_/-]*/gu)) out.push(Decoration.mark({ class: 'cm-tag' }).range(m.index, m.index + m[0].length));
  return Decoration.set(out, true);
}

// Toolbar actions.
function lines(view, mark, matches) {
  const { from, to } = view.state.selection.main;
  const changes = [];
  for (let pos = from; ; ) {
    const line = view.state.doc.lineAt(pos);
    const old = line.text.match(/^(#{1,6} |[-*+] \[[ xX]\] |[-*+] )?/)[0];
    const next = matches(old) ? mark(old) : mark('');
    changes.push({ from: line.from, to: line.from + old.length, insert: next });
    if (line.to >= to) break;
    pos = line.to + 1;
  }
  const set = view.state.changes(changes);
  view.dispatch({ changes: set, selection: view.state.selection.map(set, 1) });
}

function around(view, open, close = open) {
  const { from, to } = view.state.selection.main;
  view.dispatch({ changes: [{ from, insert: open }, { from: to, insert: close }], selection: { anchor: from + open.length, head: to + open.length } });
}

const tools = {
  heading: (v) => lines(v, (old) => ({ '': '# ', '# ': '## ', '## ': '### ' })[old] ?? '', () => true),
  bold: (v) => around(v, '**'),
  bullet: (v) => lines(v, (old) => (old ? '' : '- '), (old) => old === '- '),
  check: (v) => lines(v, (old) => (old ? '' : '- [ ] '), (old) => old.includes('[')),
  link: (v) => around(v, '[[', ']]'),
};

export function createEditor(parent, { text, files, titles, allTags, changed, open, detach, focus }) {
  const host = { files, detach, focused: false };
  let used = false;

  const decorations = StateField.define({
    create: (state) => decorate(state, host),
    update: (old, tr) => (tr.docChanged || tr.selection || tr.effects.some((e) => e.is(refresh)) ? decorate(tr.state, host) : old),
    provide: (field) => [EditorView.decorations.from(field)],
  });

  const complete = (context) => {
    const link = context.matchBefore(/\[\[[^\]\n]*/);
    if (link) {
      const closed = context.state.sliceDoc(context.pos, context.pos + 2) === ']]';
      return { from: link.from + 2, options: titles().map((label) => ({ label, apply: closed ? label : `${label}]]` })) };
    }
    const tag = context.matchBefore(/#[\p{L}\p{N}_/-]+/u);
    if (tag) return { from: tag.from + 1, options: allTags().map((label) => ({ label })) };
    return null;
  };

  const view = new EditorView({
    parent,
    state: EditorState.create({
      doc: text,
      extensions: [
        history(),
        keymap.of([...defaultKeymap, ...historyKeymap]),
        markdown({ base: markdownLanguage }),
        syntaxHighlighting(look),
        autocompletion({ override: [complete], icons: false }),
        decorations,
        EditorView.lineWrapping,
        placeholder('Write… # heading, - [ ] to tick off, [[ to link'),
        EditorView.contentAttributes.of({ 'aria-label': 'Note', autocapitalize: 'sentences', spellcheck: 'true' }),
        EditorView.updateListener.of((update) => {
          if (update.docChanged) changed(update.state.doc.toString());
          if (update.focusChanged) {
            host.focused = update.view.hasFocus;
            used ||= host.focused;
            queueMicrotask(() => update.view.dom.isConnected && update.view.dispatch({ effects: refresh.of(null) }));
          }
        }),
        EditorView.domEventHandlers({
          mousedown: (event) => {
            const title = event.target.closest?.('.cm-link')?.dataset.note;
            // While the brackets show, a click places the cursor instead.
            if (!title || event.target.closest('.cm-line').textContent.includes(`[[${title}`)) return false;
            event.preventDefault();
            open(title);
            return true;
          },
        }),
      ],
    }),
  });
  if (focus) view.focus();

  return {
    format: (name) => {
      tools[name](view);
      view.focus();
    },
    // Puts a file on a line of its own where the cursor is, or at the end.
    insert(id, width) {
      const doc = view.state.doc;
      const line = doc.lineAt(used ? view.state.selection.main.head : doc.length);
      const before = line.length ? '\n' : '';
      const insert = `${before}[[file:${id}:${width}]]\n`;
      view.dispatch({ changes: { from: line.to, insert }, selection: { anchor: line.to + insert.length } });
    },
    set(next) {
      if (next !== view.state.doc.toString()) view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: next } });
    },
    files(next) {
      host.files = next;
      view.dispatch({ effects: refresh.of(null) });
    },
    destroy: () => view.destroy(),
  };
}

export { links, tags };
