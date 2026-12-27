<script>
  import { api } from '../lib/api.svelte.js';

  let { refresh } = $props();

  let notes = $state([]);
  // The note being edited: { id: null until first saved, body }.
  let editing = $state(null);

  let timer;
  let saving = Promise.resolve();

  async function load() {
    notes = await api('GET', 'notes');
  }

  $effect(() => {
    refresh;
    load();
  });

  // Saves run one after another, so a new note is only created once.
  function save(note) {
    clearTimeout(timer);
    saving = saving
      .catch(() => {})
      .then(async () => {
        const body = note.body;
        if (!body.trim() || body === note.saved) return;
        if (note.id === null) note.id = (await api('POST', 'notes', { body })).id;
        else await api('PUT', `notes/${note.id}`, { body });
        note.saved = body;
      });
    return saving;
  }

  function typed() {
    const note = editing;
    clearTimeout(timer);
    timer = setTimeout(() => save(note), 500);
  }

  const edit = (note) => (editing = { id: note.id, body: note.body, saved: note.body });

  async function close() {
    await save(editing);
    editing = null;
    await load();
  }

  async function remove() {
    if (!confirm('Delete this note?')) return;
    clearTimeout(timer);
    await saving.catch(() => {});
    if (editing.id !== null) await api('DELETE', `notes/${editing.id}`);
    editing = null;
    await load();
  }

  // Do not lose the last words when switching tab or leaving the app.
  const flush = () => editing && save(editing);
  $effect(() => () => flush());
</script>

<svelte:document onvisibilitychange={flush} />

{#if editing}
  <div class="row">
    <button onclick={close}>Back</button>
    <button onclick={remove}>Delete</button>
  </div>
  <!-- svelte-ignore a11y_autofocus -->
  <textarea bind:value={editing.body} oninput={typed} autofocus={editing.id === null} aria-label="Note"></textarea>
{:else}
  <button class="wide" onclick={() => edit({ id: null, body: '' })}>New note</button>
  <ul>
    {#each notes as note (note.id)}
      <li>
        <button class="text clip" onclick={() => edit(note)}>{note.body.trim().split('\n')[0]}</button>
      </li>
    {:else}
      <li class="muted">No notes yet.</li>
    {/each}
  </ul>
{/if}
