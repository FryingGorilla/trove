<script>
  import { local } from '../lib/zone.js';
  import { ChevronRight, Download, EllipsisVertical, File, FileAudio, FileImage, FileText, FileVideo, Folder, FolderInput, FolderOpen, FolderPlus, HardDrive, Pencil, RefreshCw, Trash2, Upload, X } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import { size } from '../lib/ago.js';

  let { refresh } = $props();

  // The folder shown is in the address, so that back goes up.
  const fromHash = () => decodeURIComponent(location.hash.split('/').slice(1).join('/'));
  let path = $state(fromHash());
  // What this folder held last time shows while it is read again.
  const entries = $derived(cache.files[path] ?? null);
  let total = $state(null);
  let menu = $state(null);
  let over = $state(false);
  let uploads = $state([]);
  let picker;
  let problem = $state('');

  const q = (p) => encodeURIComponent(p);
  const join = (a, b) => (a ? `${a}/${b}` : b);
  const raw = (name) => `/api/files/raw?path=${q(join(path, name))}`;

  async function load() {
    try {
      const found = await api('GET', `files?path=${q(path)}`);
      cache.files[path] = found.sort((a, b) => b.folder - a.folder || a.name.localeCompare(b.name, undefined, { numeric: true }));
      problem = '';
      total = (await api('GET', 'files/size')).bytes;
    } catch (error) {
      // A folder that is gone: go to the top.
      if (path) go('');
      else problem = error.message;
    }
  }
  $effect(() => {
    refresh;
    path;
    load();
  });

  function go(to) {
    location.hash = to ? `files/${to.split('/').map(q).join('/')}` : 'files';
    path = to;
    menu = null;
  }

  // XMLHttpRequest, because fetch cannot say how far an upload is.
  function send(file, to, item) {
    return new Promise((done) => {
      const request = new XMLHttpRequest();
      request.open('PUT', `/api/files/raw?path=${q(to)}`);
      request.upload.onprogress = (e) => e.lengthComputable && (item.done = e.loaded / e.total);
      request.onload = () => {
        if (request.status >= 300) item.error = request.responseText || 'failed';
        done();
      };
      request.onerror = () => {
        item.error = 'The connection was lost.';
        done();
      };
      request.send(file);
    });
  }

  async function upload(files) {
    const folder = path;
    const taken = new Set((entries ?? []).map((e) => e.name));
    for (const file of files) {
      if (taken.has(file.name) && !confirm(`Replace ${file.name}?`)) continue;
      uploads.push({ name: file.name, done: 0, error: '' });
      const item = uploads.at(-1);
      await send(file, join(folder, file.name), item);
      if (!item.error) uploads.splice(uploads.indexOf(item), 1);
      await load();
    }
  }

  function picked(event) {
    upload([...event.currentTarget.files]);
    event.currentTarget.value = '';
  }

  function dropped(event) {
    event.preventDefault();
    over = false;
    upload([...event.dataTransfer.files]);
  }

  async function makeFolder() {
    const name = prompt('Name of the new folder')?.trim();
    if (!name) return;
    await api('POST', 'files/folder', { path: join(path, name) });
    await load();
  }

  async function rename(entry) {
    menu = null;
    const name = prompt('New name', entry.name)?.trim();
    if (!name || name === entry.name) return;
    await api('POST', 'files/move', { from: join(path, entry.name), to: join(path, name) });
    await load();
  }

  async function move(entry) {
    menu = null;
    const folder = prompt('Move into which folder? (empty for the top)', path);
    if (folder === null || folder === path) return;
    const to = folder.split('/').filter(Boolean).join('/');
    await api('POST', 'files/move', { from: join(path, entry.name), to: join(to, entry.name) });
    await load();
  }

  async function remove(entry) {
    menu = null;
    if (!confirm(`Delete ${entry.name}? It stays in the server's trash for 30 days.`)) return;
    await api('DELETE', `files?path=${q(join(path, entry.name))}`);
    await load();
  }

  const icon = (name) => {
    const end = name.split('.').pop().toLowerCase();
    if (['png', 'jpg', 'jpeg', 'gif', 'webp', 'heic'].includes(end)) return FileImage;
    if (['mp3', 'm4a', 'flac', 'ogg', 'wav'].includes(end)) return FileAudio;
    if (['mp4', 'webm', 'mkv', 'mov'].includes(end)) return FileVideo;
    if (['txt', 'md', 'pdf', 'doc', 'docx', 'odt'].includes(end)) return FileText;
    return File;
  };
  const date = (seconds) => new Date(seconds * 1000).toLocaleDateString(undefined, local({ day: 'numeric', month: 'short', year: 'numeric' }));
  const dav = `${location.origin}/dav/`;
  const parts = $derived(path ? path.split('/') : []);
</script>

<svelte:window onhashchange={() => location.hash.startsWith('#files') && (path = fromHash())} />

<div class="row top-row">
  <button class="primary" onclick={() => picker.click()}><Upload size={16} />Upload</button>
  <input type="file" multiple bind:this={picker} onchange={picked} hidden />
  <button onclick={makeFolder}><FolderPlus size={16} />New folder</button>
  <span class="spacer"></span>
  {#if total !== null}<span class="muted">{size(total)} in use</span>{/if}
</div>

{#if problem}<p class="error" role="alert">{problem}</p>{/if}

<!-- svelte-ignore a11y_no_static_element_interactions -->
<section class={['card', 'drop', { over }]} ondragover={(e) => (e.preventDefault(), (over = true))} ondragleave={() => (over = false)} ondrop={dropped}>
  <nav class="crumbs" aria-label="Folder">
    <button class="quiet small" onclick={() => go('')}><HardDrive size={15} />Files</button>
    {#each parts as part, i (i)}
      <ChevronRight size={14} />
      <button class="quiet small" onclick={() => go(parts.slice(0, i + 1).join('/'))}>{part}</button>
    {/each}
  </nav>

  {#each uploads as item (item)}
    <div class="uploading">
      <span class="clip">{item.name}</span>
      {#if item.error}
        <span class="error">{item.error}</span>
        <button class="quiet small" onclick={() => uploads.splice(uploads.indexOf(item), 1)} aria-label="Dismiss"><X size={14} /></button>
      {:else}<progress value={item.done} max="1"></progress>{/if}
    </div>
  {/each}

  <ul class="entries">
    {#each entries ?? [] as entry, i (entry.name)}
      {@const Icon = entry.folder ? Folder : icon(entry.name)}
      {#snippet details()}
        <Icon size={20} class={entry.folder ? 'folder' : 'plain'} />
        <span class="filename">{entry.name}</span>
        <span class="muted about" id="file-info-{i}">{entry.folder ? '' : size(entry.size)}<span class="when">{date(entry.modified)}</span></span>
      {/snippet}
      <li>
        <div class="line entry">
          {#if entry.folder}
            <button class="text name" aria-label={entry.name} aria-describedby="file-info-{i}" onclick={() => go(join(path, entry.name))}>{@render details()}</button>
          {:else}
            <a class="text name" aria-label={entry.name} aria-describedby="file-info-{i}" href={raw(entry.name)} target="_blank" rel="noopener noreferrer">{@render details()}</a>
          {/if}
          <button class="ghost square" aria-label="Actions for {entry.name}" aria-expanded={menu === entry.name} onclick={() => (menu = menu === entry.name ? null : entry.name)}><EllipsisVertical size={16} /></button>
        </div>
        {#if menu === entry.name}
          <div class="row actions-row">
            {#if !entry.folder}<a class="button small" href={raw(entry.name)} download={entry.name}><Download size={15} />Download</a>{/if}
            <button class="small" onclick={() => rename(entry)}><Pencil size={15} />Rename</button>
            <button class="small" onclick={() => move(entry)}><FolderInput size={15} />Move</button>
            <button class="small danger" onclick={() => remove(entry)}><Trash2 size={15} />Delete</button>
          </div>
        {/if}
      </li>
    {:else}
      <li class="muted empty-note">
        {#if entries === null}
          Loading…
        {:else}
          <FolderOpen size={32} strokeWidth={1.5} />
          <strong>This folder is empty</strong>
          <span>Drop files here or choose Upload.</span>
        {/if}
      </li>
    {/each}
  </ul>
</section>

<details class="card">
  <summary class="icon"><RefreshCw size={16} />Sync with your devices<span class="spacer"></span><ChevronRight size={16} /></summary>
  <p>These files are served over WebDAV at:</p>
  <p><code class="address">{dav}</code></p>
  <p class="muted">Sign in with any user name and, as the password, a device token from <a href="#settings">Settings → Devices</a>.</p>
  <ul class="apps">
    <li><strong>Android</strong> <span class="muted">Round Sync (rclone) or FolderSync keep folders in step, photos too.</span></li>
    <li><strong>Windows, macOS, Linux</strong> <span class="muted">Add it as a network drive (“Connect to server”), or use rclone.</span></li>
    <li><strong>Notes apps</strong> <span class="muted">Obsidian (Remotely Save) and Joplin sync over WebDAV.</span></li>
    <li><strong>Device to device</strong> <span class="muted">For two-way sync that works offline, <code>deploy/syncthing.sh</code> installs Syncthing on this folder.</span></li>
  </ul>
</details>

<style>
  .top-row {
    margin-top: 0;
  }
  .drop.over {
    outline: 2px dashed var(--accent);
    outline-offset: -6px;
  }
  .crumbs {
    position: static;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-start;
    gap: 0.15rem;
    padding: 0;
    margin: 0 0 0.5rem -0.55rem;
    border: 0;
    background: transparent;
    width: auto;
  }
  .entry {
    gap: 0.3rem;
    margin-inline: -0.5rem;
  }
  .name {
    color: var(--fg);
    text-decoration: none;
    display: flex;
    align-items: center;
    gap: 0.75rem;
    padding-inline: 0.5rem;
    border-radius: var(--radius);
  }
  .filename {
    flex: 1;
    min-width: 0;
  }
  .entry .ghost {
    color: var(--muted);
  }
  .entry .ghost[aria-expanded='true'] {
    color: var(--accent);
    background: color-mix(in srgb, var(--accent) 10%, transparent);
  }
  @media (hover: hover) {
    .name:hover, .entry .ghost:hover {
      background: color-mix(in srgb, var(--fg) 6%, transparent);
    }
    .name:hover :global(.plain), .entry .ghost:hover {
      color: var(--accent);
      border-color: transparent;
    }
  }
  .about {
    display: flex;
    gap: 0.75rem;
    white-space: nowrap;
  }
  .about .when {
    width: 6.5rem;
    text-align: right;
  }
  @media (max-width: 34rem) {
    .about .when {
      display: none;
    }
  }
  :global(.lucide.folder) {
    color: var(--accent);
  }
  :global(.lucide.plain) {
    color: var(--muted);
  }
  .actions-row {
    justify-content: flex-end;
  }
  .uploading {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) auto;
    align-items: center;
    gap: 0.75rem;
    padding: 0.35rem 0;
  }
  .entries .empty-note {
    display: grid;
    justify-items: center;
    gap: 0.3rem;
    padding: clamp(2rem, 5vw, 4rem) 0;
    border: 0;
    text-align: center;
  }
  .empty-note strong {
    color: var(--fg);
    margin-top: 0.5rem;
    font-size: 1rem;
  }
  details.card {
    padding-block: 0.5rem;
  }
  details[open] {
    padding-bottom: 1.1rem;
  }
  details[open] summary :global(svg:last-child) {
    transform: rotate(90deg);
  }
  details > :is(p, ul) {
    max-width: 48rem;
  }
  .address {
    user-select: all;
    overflow-wrap: anywhere;
  }
  .apps strong {
    display: block;
  }
  summary {
    cursor: pointer;
  }
</style>
