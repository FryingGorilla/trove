<script>
  import { local } from '../lib/zone.js';
  import { Archive, ArrowLeft, Brush, CheckSquare, History, Image, Mic, Palette, Pin, Plus, RotateCcw, Square, Trash2 } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import { attach } from '../lib/files.js';
  import { links, preview, relink, tags, without, words } from '../lib/inline.js';
  import Drawing from './Drawing.svelte';
  import NoteBody from './NoteBody.svelte';

  let { refresh } = $props();

  let notes = $derived(cache.notes ?? []);
  // The note being edited; id null until first saved.
  let editing = $state(null);
  let search = $state('');
  let tag = $state('');
  // 'notes', 'archive' or 'trash'.
  let box = $state('notes');
  let drawing = $state(false);
  let colors = $state(false);
  let versions = $state(null);
  let recorder = $state(null);
  let problem = $state('');
  let body = $state(null);

  let timer;
  let saving = Promise.resolve();
  let opened = 0;

  const living = $derived(notes.filter((n) => !n.deleted));
  const allTags = $derived([...new Set(living.flatMap((n) => tags(n.body)))].sort());
  const inBox = $derived(notes.filter((n) => (box === 'trash' ? n.deleted : !n.deleted && n.archived === (box === 'archive'))));
  const shown = $derived.by(() => {
    const word = search.trim().toLowerCase();
    return inBox.filter((n) => (!word || `${n.title} ${words(n.body)}`.toLowerCase().includes(word)) && (!tag || tags(n.body).includes(tag)));
  });
  const groups = $derived(
    [
      ['Pinned', shown.filter((n) => n.pinned && box !== 'trash')],
      [shown.some((n) => n.pinned) ? 'Others' : '', shown.filter((n) => !n.pinned || box === 'trash')],
    ].filter((g) => g[1].length),
  );
  const backlinks = $derived(editing?.title.trim() ? living.filter((n) => n.id !== editing.id && links(n.body).includes(editing.title.trim().toLowerCase())) : []);

  async function load() {
    cache.notes = await api('GET', 'notes');
  }

  $effect(() => {
    refresh;
    load();
  });

  // The home screen shortcut opens a blank note.
  $effect(() => {
    if (new URLSearchParams(location.search).get('new') !== 'note') return;
    history.replaceState(null, '', '/#notes');
    untrack(() => create());
  });

  const fields = ({ title, body, color, pinned, archived }) => ({ title, body, color, pinned, archived });

  // Saves run one after another, so a new note is only created once.
  function save(note) {
    clearTimeout(timer);
    saving = saving
      .catch(() => {})
      .then(async () => {
        const now = JSON.stringify(fields(note));
        if (now === note.saved) return;
        if (note.id === null) {
          if (!note.title.trim() && !note.body.trim()) return;
          note.id = (await api('POST', 'notes', fields(note))).id;
        } else await api('PUT', `notes/${note.id}`, fields(note));
        note.saved = now;
      });
    return saving;
  }

  function changed() {
    const note = editing;
    clearTimeout(timer);
    timer = setTimeout(() => save(note), 600);
  }

  function set(values) {
    Object.assign(editing, values);
    changed();
  }

  function show(note) {
    colors = false;
    versions = null;
    // A new key gives every note a fresh editor.
    editing = { ...note, key: ++opened, was: note.title, saved: note.id === null ? '' : JSON.stringify(fields(note)) };
  }
  const edit = (note) => show($state.snapshot(note));
  const create = (values = {}) => show({ id: null, title: '', body: '', color: 0, pinned: false, archived: false, files: [], ...values });

  // Saves the open note; links to it follow a change of title.
  async function leave() {
    recorder?.stop();
    const note = editing;
    await save(note);
    const [from, to] = [note.was.trim(), note.title.trim()];
    if (from && to && from !== to) {
      for (const other of living.filter((n) => n.id !== note.id && links(n.body).includes(from.toLowerCase()))) {
        await api('PUT', `notes/${other.id}`, { ...fields(other), body: relink(other.body, from, to) });
      }
    }
    await load();
  }

  async function close() {
    await leave();
    editing = null;
  }

  async function follow(title) {
    await leave();
    const found = living.find((n) => n.title.trim().toLowerCase() === title.toLowerCase());
    if (found) edit(found);
    else create({ title });
  }

  // Into the trash, where it stays for a month.
  async function remove() {
    clearTimeout(timer);
    await saving.catch(() => {});
    if (editing.id !== null) await api('DELETE', `notes/${editing.id}`);
    editing = null;
    await load();
  }

  async function restore(note) {
    await api('POST', `notes/${note.id}/restore`);
    await load();
  }

  async function destroy(note) {
    if (!confirm('Delete this note for good?')) return;
    await api('DELETE', `notes/${note.id}`);
    await load();
  }

  async function toggleHistory() {
    if (versions) return (versions = null);
    await save(editing);
    versions = await api('GET', `notes/${editing.id}/versions`);
  }

  async function revert(version) {
    await save(editing);
    await api('POST', `notes/${editing.id}/versions/${version.id}`);
    await load();
    edit(notes.find((n) => n.id === editing.id));
  }

  async function upload(mime, data, width = 100) {
    const note = editing;
    // A file needs a note to belong to, even one with no words yet.
    await save(note);
    if (note.id === null) {
      note.id = (await api('POST', 'notes', fields(note))).id;
      note.saved = JSON.stringify(fields(note));
    }
    const { id } = await api('POST', `notes/${note.id}/files`, { mime, data });
    note.files.push({ id, mime });
    body.insert(id, width);
    await save(note);
  }

  async function picture(event) {
    const input = event.currentTarget;
    for (const file of [...input.files]) {
      const added = await attach(file);
      await upload(added.mime, added.data);
    }
    input.value = '';
  }

  async function record() {
    if (recorder) return recorder.stop();
    problem = '';
    let stream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    } catch {
      problem = 'No microphone, or it was not allowed.';
      return;
    }
    const parts = [];
    recorder = new MediaRecorder(stream);
    recorder.ondataavailable = (e) => parts.push(e.data);
    recorder.onstop = () => {
      stream.getTracks().forEach((t) => t.stop());
      const mime = recorder.mimeType.split(';')[0];
      recorder = null;
      const reader = new FileReader();
      reader.onload = () => upload(mime, reader.result.split(',')[1]);
      reader.readAsDataURL(new Blob(parts, { type: mime }));
    };
    recorder.start();
  }

  async function detach(file) {
    if (!confirm('Remove this attachment for good?')) return;
    await api('DELETE', `note-files/${file.id}`);
    editing.files = editing.files.filter((f) => f.id !== file.id);
    set({ body: without(editing.body, file.id) });
  }

  // Do not lose the last words when switching tab or leaving the app.
  const flush = () => {
    recorder?.stop();
    if (editing) save(editing);
  };
  $effect(() => () => flush());
</script>

<svelte:document onvisibilitychange={() => editing && save(editing)} />

{#if drawing}
  <Drawing
    done={async (data, width) => {
      drawing = false;
      if (data) await upload('image/png', data, width);
    }}
  />
{/if}
{#if editing}
  <!-- Hidden while drawing, so that the cursor keeps its place. -->
  <div class="open" hidden={drawing}>
    <div class="row">
      <button onclick={close}><ArrowLeft size={16} />Back</button>
      <span class="spacer"></span>
      <button aria-pressed={!!versions} aria-label="Earlier versions" title="Earlier versions" disabled={editing.id === null} onclick={toggleHistory}><History size={16} /></button>
      <button aria-pressed={editing.pinned} aria-label="Pin" title="Pin" onclick={() => set({ pinned: !editing.pinned })}><Pin size={16} /></button>
      <button aria-pressed={editing.archived} aria-label="Archive" title="Archive" onclick={() => set({ archived: !editing.archived })}><Archive size={16} /></button>
      <button aria-label="Delete" title="Move to trash" onclick={remove}><Trash2 size={16} /></button>
    </div>
    {#if versions}
      <div class="card">
        {#each versions as v (v.id)}
          <div class="line">
            <span class="version"><strong>{new Date(v.saved.replace(' ', 'T') + 'Z').toLocaleString(undefined, local())}</strong><span class="muted">{words(`${v.title}\n${v.body}`).slice(0, 80)}</span></span>
            <button onclick={() => revert(v)}>Restore</button>
          </div>
        {:else}
          <p class="muted">No earlier versions yet.</p>
        {/each}
      </div>
    {/if}
    <div class="note editor c{editing.color}">
      <input class="title" bind:value={editing.title} oninput={changed} placeholder="Title" aria-label="Title" />
      {#key editing.key}
        <NoteBody bind:this={body} note={editing} {changed} {detach} open={follow} titles={() => living.map((n) => n.title.trim()).filter(Boolean)} allTags={() => allTags} focus={editing.id === null} />
      {/key}
    </div>
    {#if backlinks.length}
      <h2>Linked from</h2>
      <div class="row">
        {#each backlinks as n (n.id)}<button onclick={() => follow(n.title.trim())}>{n.title || 'Untitled'}</button>{/each}
      </div>
    {/if}
    {#if problem}<p class="error" role="alert">{problem}</p>{/if}
    {#if colors}
      <div class="swatches" role="radiogroup" aria-label="Colour">
        {#each [0, 1, 2, 3, 4, 5, 6, 7] as c (c)}
          <button role="radio" aria-checked={editing.color === c} aria-label="Colour {c + 1}" class="note c{c}" onclick={() => set({ color: c })}></button>
        {/each}
      </div>
    {/if}
    <div class="row">
      <button onclick={() => (drawing = true)}><Brush size={16} />Draw</button>
      <label class="button"><Image size={16} />Picture<input type="file" accept="image/*" multiple onchange={picture} hidden /></label>
      <button aria-pressed={!!recorder} onclick={record}>{#if recorder}<Square size={16} />Stop{:else}<Mic size={16} />Record{/if}</button>
      <button aria-pressed={colors} onclick={() => (colors = !colors)}><Palette size={16} />Colour</button>
    </div>
  </div>
{:else}
  <div class="row finding">
    <input bind:value={search} type="search" placeholder="Search notes" aria-label="Search notes" />
    <button aria-pressed={box === 'archive'} onclick={() => (box = box === 'archive' ? 'notes' : 'archive')} aria-label="Archive" title="Archive"><Archive size={16} /></button>
    <button aria-pressed={box === 'trash'} onclick={() => (box = box === 'trash' ? 'notes' : 'trash')} aria-label="Trash" title="Trash"><Trash2 size={16} /></button>
  </div>
  <div class="row">
    <button onclick={() => create()}><Plus size={16} />Note</button>
    <button onclick={() => create({ body: '- [ ] ' })}><CheckSquare size={16} />List</button>
    <button onclick={() => (create(), (drawing = true))}><Brush size={16} />Drawing</button>
  </div>
  {#if allTags.length && box !== 'trash'}
    <div class="row tags">
      {#each allTags as name (name)}
        <button class="chip" aria-pressed={tag === name} onclick={() => (tag = tag === name ? '' : name)}>#{name}</button>
      {/each}
    </div>
  {/if}
  {#if box === 'trash'}<p class="muted">Removed for good after 30 days.</p>{/if}
  {#snippet inside(note)}
    {#if note.title}<strong>{note.title}</strong>{/if}
    {#each note.files.filter((f) => f.mime.startsWith('image/')).slice(0, 1) as file (file.id)}<img class={{ sketch: file.mime === 'image/png' }} src="/api/note-files/{file.id}" alt="" loading="lazy" />{/each}
    {#each preview(note.body) as line, i (i)}
      {#if line.kind === 'check'}
        <span class={['item', { done: line.done }]}>{#if line.done}<CheckSquare size={13} />{:else}<Square size={13} />{/if}{line.text}</span>
      {:else}
        <span class={{ head: line.kind === 'head' }}>{line.text}</span>
      {/if}
    {/each}
    {#if note.files.some((f) => f.mime.startsWith('audio/'))}<span class="muted icon"><Mic size={13} />Recording</span>{/if}
  {/snippet}
  {#each groups as [label, list] (label)}
    {#if label}<h2>{label}</h2>{/if}
    <div class="masonry">
      {#each list as note (note.id)}
        {#if box === 'trash'}
          <div class="note card-note c{note.color}">
            {@render inside(note)}
            <span class="row">
              <button onclick={() => restore(note)}><RotateCcw size={15} />Restore</button>
              <button class="square" onclick={() => destroy(note)} aria-label="Delete for good" title="Delete for good"><Trash2 size={15} /></button>
            </span>
          </div>
        {:else}
          <button class="note card-note c{note.color}" onclick={() => edit(note)}>{@render inside(note)}</button>
        {/if}
      {/each}
    </div>
  {:else}
    {#if cache.notes}<p class="muted">{search || tag ? 'Nothing found.' : box === 'archive' ? 'Nothing archived.' : box === 'trash' ? 'The trash is empty.' : 'No notes yet.'}</p>{/if}
  {/each}
{/if}
