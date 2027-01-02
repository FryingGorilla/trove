<script module>
  // An upload can outlive the view. Keep its progress, unanswered question
  // and results in this tab until the user returns to Files.
  let busy = $state(false);
  let changes = $state(0);
  let listings = $state(0);
  let batch = $state(null);
  let collision = $state(null);
  let notice = $state(null);
  const incomplete = () => batch && !batch.file && (batch.failed.length || batch.unconfirmed.length || batch.unsent.length);
  export const filesBusy = () => busy || !!notice || !!incomplete();
  export const filesWaiting = () => batch?.file && collision ? 'Upload waiting for your choice'
    : notice || incomplete() ? 'Check the result in Files' : '';
</script>

<script>
  import { getAbortSignal, onDestroy } from 'svelte';
  import { local } from '../lib/zone.js';
  import { ChevronRight, Copy, Download, EllipsisVertical, File, FileAudio, FileImage, FileText, FileVideo, Folder, FolderInput, FolderOpen, FolderPlus, HardDrive, Pencil, RefreshCw, Trash2, Upload, X } from '@lucide/svelte';
  import { api, request, status } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import { size } from '../lib/ago.js';
  import Loading from './Loading.svelte';

  let { refresh } = $props();

  // The folder shown is in the address, so that back goes up.
  function fromHash() {
    try {
      return decodeURIComponent(location.hash.split('/').slice(1).join('/'));
    } catch {
      return '';
    }
  }
  let path = $state(fromHash());
  const key = (folder) => folder ? '/' + folder : '';
  // For a quick folder change, swap the breadcrumb and contents together.
  // Never let an action on the old rows operate in the new folder.
  let loadProblem = $state('');
  let previous = $state(null);
  const showing = $derived(previous ?? path);
  const entries = $derived(cache.files[key(showing)] ?? null);
  const pending = $derived(previous !== null || (entries === null && !loadProblem));
  $effect(() => {
    if (previous === null) return;
    const timer = setTimeout(() => previous = null, 180);
    return () => clearTimeout(timer);
  });
  let total = $state(null);
  let menu = $state(null);
  // Anchor the overlay to its button. Open above it when the navigation
  // bar or the bottom of the window is in the way.
  function actions(panel) {
    const trigger = panel.previousElementSibling;
    function fit() {
      const button = trigger.getBoundingClientRect();
      const nav = document.querySelector('nav.menu')?.getBoundingClientRect();
      // WebView can report a temporarily enlarged window during insertion.
      const bottom = document.documentElement.clientHeight - (nav?.top > 0 ? nav.height : 0);
      const above = button.top - 10;
      const below = bottom - button.bottom - 10;
      const height = panel.scrollHeight + 2;
      if (Math.max(above, below) < height && button.left > panel.offsetWidth + 10) {
        // A short landscape window can fit the whole list beside the button.
        const top = Math.max(6, Math.min(bottom - 6 - height, button.top + (button.height - height) / 2));
        panel.style.inset = (top - button.top) + 'px calc(100% + 0.25rem) auto auto';
        panel.style.maxHeight = (bottom - 12) + 'px';
      } else {
        const up = below < height && above > below;
        panel.style.inset = up ? 'auto 0 calc(100% + 0.25rem) auto' : 'calc(100% + 0.25rem) 0 auto auto';
        panel.style.maxHeight = Math.max(0, up ? above : below) + 'px';
      }
    }
    function outside(event) {
      if (!panel.parentElement.contains(event.target)) menu = null;
    }
    function escape(event) {
      if (event.key === 'Escape') {
        menu = null;
        trigger.focus({ preventScroll: true });
      }
    }
    fit();
    window.addEventListener('resize', fit);
    document.addEventListener('scroll', fit);
    document.addEventListener('pointerdown', outside, true);
    document.addEventListener('focusin', outside);
    document.addEventListener('keydown', escape);
    return () => {
      window.removeEventListener('resize', fit);
      document.removeEventListener('scroll', fit);
      document.removeEventListener('pointerdown', outside, true);
      document.removeEventListener('focusin', outside);
      document.removeEventListener('keydown', escape);
    };
  }
  let over = $state(false);
  let listing = $state(null);
  const destination = $derived(listing?.folder === path && listing.id ? listing : null);
  let picker;
  let problem = $state('');
  let trashOpen = $state(false);
  let recent = $state(null);
  let trashLoadProblem = $state('');
  let shown = $state(20);
  let restored = $state('');

  const q = (p) => encodeURIComponent(p);
  const join = (a, b) => (a ? `${a}/${b}` : b);
  const raw = (name) => `/api/files/raw?path=${q(join(showing, name))}`;

  // A later refresh or navigation retires the earlier request, including
  // any late failure that would otherwise send us back to the top.
  async function read(url, show, failed) {
    const signal = getAbortSignal();
    try {
      const response = await request('GET', url, undefined, signal);
      const data = await response.json();
      if (!signal.aborted) show(data, response.headers);
    } catch (error) {
      if (signal.aborted) return;
      if (failed && status.error === error.message) status.error = '';
      failed?.(error);
    }
  }
  $effect(() => {
    refresh;
    listings;
    const folder = path;
    read(`files?path=${q(folder)}`, (found, headers) => {
      previous = null;
      loadProblem = '';
      listing = { folder, id: headers.get('x-directory') };
      if (menu && !found.some((entry) => entry.name === menu)) menu = null;
      cache.files[key(folder)] = found.sort((a, b) => b.folder - a.folder || a.name.localeCompare(b.name, undefined, { numeric: true }));
    }, (error) => {
      previous = null;
      listing = null;
      if (error.status === 404 && folder && path === folder) go('');
      else loadProblem = error.message;
    });
  });
  // Only once per batch. This walks the whole tree on the server.
  $effect(() => {
    refresh;
    changes;
    read('files/size', (data) => total = data);
  });
  $effect(() => {
    refresh;
    listings;
    if (trashOpen) {
      read(`files/trash?limit=${shown + 1}`, (data) => {
        recent = data;
        trashLoadProblem = '';
      }, (error) => trashLoadProblem = error.message);
    } else {
      recent = null;
      trashLoadProblem = restored = '';
      shown = 20;
    }
  });

  function navigate(to) {
    if (path === to) return;
    if (collision && !batch?.file) decide('left');
    listing = null;
    previous = entries && !cache.files[key(to)] && !loadProblem ? showing : null;
    path = to;
    menu = null;
    problem = loadProblem = '';
  }

  function go(to) {
    location.hash = to ? `files/${to.split('/').map(q).join('/')}` : 'files';
    navigate(to);
  }

  async function change(action, name = '', restoring = false) {
    if (busy) return;
    busy = true;
    menu = null;
    problem = restored = '';
    try {
      if (await action() !== false) changes++;
    } catch (error) {
      if (!error.status) changes++;
      const message = error.status ? error.message : 'No confirmation. Check Files and Recently deleted before trying again.';
      notice = { restoring, text: name ? `${name} · ${message}` : message };
      if (status.error === error.message) status.error = '';
    } finally {
      // Even a rolled-back move can change the source's version.
      listings++;
      busy = false;
    }
  }

  let dialog;
  let away = false;
  function decide(answer) {
    dialog?.close();
    if (answer === 'cancel') batch.cancelled = true;
    collision?.resolve(answer);
    collision = null;
  }
  // The dialog's close event may arrive after the view is gone.
  function answer(event) {
    event.preventDefault();
    decide(event.submitter?.value ?? 'skip');
  }
  $effect(() => {
    if (collision) dialog.showModal();
  });
  onDestroy(() => {
    away = true;
    if (!batch?.file) decide('left');
  });

  // Even an unseen name can collide, including with an earlier upload in
  // this batch. A changed destination needs its own fresh decision.
  async function save(to, folder, write, taken) {
    let option = '';
    let sourceVersion;
    const start = path;
    while (true) {
      if (taken) {
        const left = !batch?.file && (away || path !== start);
        const answer = left ? 'left' : await new Promise((resolve) => {
          collision = { to, taken, changed: !!option, replace: !folder && !taken.folder && taken.version, resolve };
        });
        if (answer === 'left') {
          notice = { text: `Move cancelled. “${to}” already exists.` };
          return false;
        }
        if (answer === 'both') option = 'both=true';
        else if (answer === 'replace') option = `replace=${q(taken.version)}`;
        else return false;
      }
      try {
        await write(option, sourceVersion, taken?.directory);
        return true;
      } catch (error) {
        if (error.status !== 409 || !error.message.startsWith('{')) throw error;
        status.error = '';
        taken = JSON.parse(error.message);
        sourceVersion = taken.sourceVersion ?? sourceVersion;
      }
    }
  }

  // XMLHttpRequest, because fetch cannot say how far an upload is.
  function send(file, to, option, id) {
    return new Promise((done, fail) => {
      const xhr = new XMLHttpRequest();
      xhr.open('PUT', `/api/files/raw?path=${q(to)}&directory=${q(id)}${option ? '&' + option : ''}`);
      xhr.upload.onprogress = (e) => e.lengthComputable && (batch.done = e.loaded / e.total);
      xhr.onload = () => {
        if (xhr.status >= 200 && xhr.status < 300) done(xhr.getResponseHeader('x-file-version'));
        else fail(Object.assign(new Error(xhr.responseText || 'Upload failed.'), { status: xhr.status }));
      };
      xhr.onerror = xhr.onabort = () => fail(new Error('The connection was lost.'));
      batch.request = xhr;
      xhr.send(file);
    });
  }

  function upload(files, selected) {
    if (!files.length) return;
    if (!selected?.id) {
      problem = 'Wait for the folder to load before uploading.';
      return;
    }
    const { folder, id } = selected;
    const known = new Map((cache.files[key(folder)] ?? []).map((e) => [e.name, e]));
    change(async () => {
      batch = { uploaded: 0, skipped: 0, failed: [], unconfirmed: [], unsent: [], file: '', done: 0 };
      for (const [i, file] of files.entries()) {
        batch.more = i + 1 < files.length;
        const to = join(folder, file.name);
        batch.file = to;
        batch.done = 0;
        try {
          const saved = await save(to, false, async (option) => {
            const version = await send(file, to, option, id);
            // A numbered copy leaves the existing name and version alone.
            if (version) known.set(file.name, { version, size: file.size, modified: Date.now() / 1000 });
          }, known.get(file.name));
          if (saved) batch.uploaded++;
          else if (batch.cancelled && !batch.request) batch.unsent.push(file.name);
          else batch.skipped++;
        } catch (error) {
          // A lost reply (including an abort) doesn't rule out publication.
          if (!error.status || [502, 503, 504].includes(error.status)) batch.unconfirmed.push(to);
          else batch.failed.push({ name: file.name, reason: error.message });
        }
        batch.request = null;
        if (batch.cancelled) {
          batch.unsent = batch.unsent.concat(files.slice(i + 1).map((f) => f.name));
          break;
        }
      }
      batch.file = '';
      return batch.uploaded > 0 || batch.unconfirmed.length > 0;
    });
  }

  function cancelUpload() {
    batch.cancelled = true;
    batch.request?.abort();
  }

  let pickedIn;
  function picked(event) {
    upload([...event.currentTarget.files], pickedIn ?? destination);
    pickedIn = undefined;
    event.currentTarget.value = '';
  }

  function dropped(event) {
    event.preventDefault();
    over = false;
    if (busy) problem = 'Please finish the current operation before dropping more files.';
    else upload([...event.dataTransfer.files], destination);
  }

  function makeFolder() {
    const folder = path;
    const name = prompt('Name of the new folder')?.trim();
    if (name) change(() => api('POST', 'files/folder', { path: join(folder, name) }), join(folder, name));
  }

  function move(entry, rename) {
    menu = null;
    const folder = path;
    const from = join(folder, entry.name);
    const input = rename ? prompt('New name', entry.name)?.trim() : prompt('Move into which folder? (empty for the top)', folder);
    if (input == null || (rename && !input)) return;
    const to = rename ? join(folder, input) : join(input.split('/').filter(Boolean).join('/'), entry.name);
    if (from === to) return;
    change(() => save(to, entry.folder, (option, version = entry.version, directory) => {
      if (directory) option += `&directory=${q(directory)}`;
      return api('POST', option ? 'files/move?' + option : 'files/move', { from, to, version });
    }), from);
  }

  function remove(entry) {
    menu = null;
    const from = join(path, entry.name);
    if (!confirm(`Delete ${entry.name}? It stays in Recently deleted for 30 days.`)) return;
    change(() => api('DELETE', `files?path=${q(from)}&version=${q(entry.version)}`), from);
  }

  function restore(item, elsewhere) {
    const to = elsewhere ? prompt('Path in Files, including the name', item.path)?.trim() : item.path;
    if (!to) return;
    change(async () => {
      const result = await api('POST', 'files/trash', { id: item.id, to: elsewhere ? to : undefined });
      if (result?.partial) {
        notice = { restoring: true, text: `Recovered ordinary contents to ${to}. Some names or items could not be restored. The original stays in Recently deleted until it expires.` };
      } else restored = `Restored ${to}`;
    }, to, true);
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
  const deletedAt = (seconds) => new Date(seconds * 1000).toLocaleString(undefined, local({ day: 'numeric', month: 'short', hour: 'numeric', minute: '2-digit' }));
  const dav = `${location.origin}/dav/`;
  const parts = $derived(showing ? showing.split('/') : []);

  let davBox = $state(null);
  let davSaid = $state('');
  async function copyDav() {
    davSaid = '';
    let copied = false;
    try {
      await navigator.clipboard.writeText(dav);
      copied = true;
    } catch {
      // Missing without https, or refused: selecting and copying may still work.
      if (!davBox?.isConnected) return;
      try {
        getSelection()?.selectAllChildren(davBox);
        copied = document.execCommand('copy');
      } catch {
        // The address stays selected, to copy by hand.
      }
    }
    davSaid = copied ? 'Address copied.' : 'Could not copy. Select the address and copy it by hand.';
  }
</script>

<svelte:window onhashchange={() => location.hash.startsWith('#files') && navigate(fromHash())} />

<div class={['row', 'top-row', { pending: !busy && !destination }]}>
  <button class="primary" disabled={busy || !destination} onclick={() => picker.click()}><Upload size={16} />Upload</button>
  <input type="file" multiple bind:this={picker} disabled={busy || !destination} onclick={() => pickedIn = destination} onchange={picked} hidden />
  <button onclick={makeFolder} disabled={busy || pending}><FolderPlus size={16} />New folder</button>
  <span class="spacer"></span>
  <span class="muted usage">{#if total}{total.incomplete ? 'At least ' : ''}{size(total.bytes)} in use{/if}</span>
</div>

<dialog bind:this={dialog} aria-labelledby="taken" oncancel={answer}>
  {#if collision}
    <form method="dialog" onsubmit={answer}>
      <h3 id="taken">{collision.changed ? 'The destination changed' : 'This name is taken'}</h3>
      <p><strong>{collision.to}</strong></p>
      <p class="muted">{collision.taken.folder ? 'Folder' : size(collision.taken.size)} · Modified {date(collision.taken.modified)}</p>
      <p>Keep both adds a number to the name.{collision.replace ? ' Replace moves the old file to Recently deleted for 30 days.' : ''}</p>
      <div class="row">
        <button value="skip">Skip</button>
        <button value="both" class="primary">Keep both</button>
        {#if collision.replace}<button value="replace" class="danger">Replace</button>{/if}
        {#if batch?.file && batch.more}<button value="cancel" class="quiet">Cancel batch</button>{/if}
      </div>
    </form>
  {/if}
</dialog>

{#snippet warning()}
  <div class="row">
    <p class="error spacer" role="alert">{notice.text}</p>
    <button class="small" onclick={() => notice = null}>Dismiss</button>
  </div>
{/snippet}
{#if notice && !(notice.restoring && trashOpen)}{@render warning()}{/if}
{#if problem}<p class="error" role="alert">{problem}</p>{/if}
{#if loadProblem}
  <div class="row"><p class="error" role="alert">{loadProblem}</p><button class="small" onclick={() => listings++}>Retry</button></div>
{/if}

<!-- svelte-ignore a11y_no_static_element_interactions -->
<section class={['card', 'drop', { over }]} ondragover={(e) => (e.preventDefault(), (over = true))} ondragleave={() => (over = false)} ondrop={dropped}>
  <nav class="crumbs" aria-label="Folder">
    <button class="quiet small" onclick={() => go('')}><HardDrive size={15} />Files</button>
    {#each parts as part, i (i)}
      <ChevronRight size={14} />
      <button class="quiet small" onclick={() => go(parts.slice(0, i + 1).join('/'))}>{part}</button>
    {/each}
  </nav>

  {#if batch}
    <div class="batch">
      {#if batch.file}
        <span class="clip">{batch.file}</span>
        <progress value={batch.done} max="1"></progress>
      {/if}
      <div class="line">
        <span class="muted spacer" role="status">
          {batch.uploaded} uploaded · {batch.skipped} skipped · {batch.failed.length} failed{batch.unconfirmed.length ? ` · ${batch.unconfirmed.length} unconfirmed` : ''}
        </span>
        {#if batch.file}
          <button class="small" onclick={cancelUpload}>Cancel</button>
        {:else}
          <button class="quiet small" onclick={() => batch = null} aria-label="Dismiss"><X size={14} /></button>
        {/if}
      </div>
      {#if batch.unconfirmed.length}
        <p class="error">No reply for <strong>{batch.unconfirmed.join(', ')}</strong>. Check Files and Recently deleted before trying again.</p>
      {/if}
      {#if batch.unsent.length}
        <details open={batch.unsent.length <= 3}>
          <summary>{batch.unsent.length} not sent</summary>
          <p>{batch.unsent.join(', ')}</p>
        </details>
      {/if}
      {#each batch.failed as failure}
        <p class="error"><strong>{failure.name}</strong> — {failure.reason}</p>
      {/each}
    </div>
  {/if}

  <ul class="entries" inert={previous !== null} aria-busy={pending}>
    {#each entries ?? [] as entry, i (entry.name)}
      {const Icon = $derived(entry.folder ? Folder : icon(entry.name))}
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
          <div class="more-actions">
            <button class="ghost square" aria-label="Actions for {entry.name}" aria-expanded={menu === entry.name} onclick={() => (menu = menu === entry.name ? null : entry.name)}><EllipsisVertical size={16} /></button>
            {#if menu === entry.name}
              <div class="actions-row" role="group" aria-label="Actions for {entry.name}" {@attach actions}>
                <span class="muted mobile-date">Modified {date(entry.modified)}</span>
                {#if !entry.folder}<a class="button" href={raw(entry.name)} download={entry.name} onclick={() => menu = null}><Download size={16} />Download</a>{/if}
                <button disabled={busy} onclick={() => move(entry, true)}><Pencil size={16} />Rename</button>
                <button disabled={busy} onclick={() => move(entry, false)}><FolderInput size={16} />Move</button>
                <button class="danger" disabled={busy} onclick={() => remove(entry)}><Trash2 size={16} />Delete</button>
              </div>
            {/if}
          </div>
        </div>
      </li>
    {:else}
      {#if entries === null && !loadProblem}
        <li class="skeleton-row"><Loading label="Loading files" /></li>
      {:else if !loadProblem}
        <li class="muted empty-note">
          <FolderOpen size={32} strokeWidth={1.5} />
          <strong>This folder is empty</strong>
          <span>Drop files here or choose Upload.</span>
        </li>
      {/if}
    {/each}
  </ul>
</section>

<details class="card" bind:open={trashOpen}>
  <summary class="icon"><Trash2 size={16} />Recently deleted<span class="spacer"></span><ChevronRight size={16} /></summary>
  <p class="muted">Items stay here for 30 days. Use Restore as to choose a different name or folder.</p>
  {#if notice?.restoring && trashOpen}{@render warning()}{/if}
  {#if trashLoadProblem}<p class="error" role="alert">{trashLoadProblem}</p>{/if}
  {#if restored}<p role="status">{restored}</p>{/if}
  <ul>
    {#each recent?.slice(0, shown) ?? [] as item (item.id)}
      <li class="row">
        <div class="deleted">
          <div class="icon">{#if item.folder}<Folder size={17} class="folder" />{/if}{item.path}</div>
          <div class="muted">{deletedAt(item.deleted)} · {item.folder ? 'Folder' : size(item.size)}{item.legacy ? ' · Restores to Files' : ''}{item.later ? ' · Later edits' : ''}</div>
        </div>
        <div class="icon">
          <button class="small" disabled={busy} onclick={() => restore(item, false)}>Restore</button>
          <button class="small" disabled={busy} onclick={() => restore(item, true)}>Restore as…</button>
        </div>
      </li>
    {:else}
      {#if !trashLoadProblem}<li class="muted">{recent === null ? 'Loading…' : 'Nothing recently deleted.'}</li>{/if}
    {/each}
  </ul>
  {#if recent?.length > shown}<button class="small" onclick={() => shown += 20}>Show more</button>{/if}
</details>

<details class="card sync">
  <summary class="icon"><RefreshCw size={16} />Sync with your devices<span class="spacer"></span><ChevronRight size={16} /></summary>
  <p>Apps that support WebDAV can open these files at this address.</p>
  <div class="row">
    <code class="address" bind:this={davBox}>{dav}</code>
    <button class="small" onclick={copyDav} aria-label="Copy the WebDAV address"><Copy size={14} />Copy</button>
  </div>
  <p class="muted said" role="status">{davSaid}</p>
  <p class="muted">Make a separate token for each app in <a href="#settings">Settings</a> → General → Devices and apps. Use it as the password with any user name. Only give tokens to apps you trust. They also open the rest of Trove. If you lose a device, revoke its token there.</p>
  <ul class="apps">
    <li><strong>Android</strong> <span class="muted">Round Sync (rclone) or FolderSync keep folders in step, photos too.</span></li>
    <li><strong>Windows, macOS, Linux</strong> <span class="muted">Add it as a network drive (“Connect to server”), or use rclone.</span></li>
    <li><strong>Notes apps</strong> <span class="muted">For a new Obsidian (Remotely Save) or Joplin setup, give each app its own folder. Add its name to the address above. Edit notes in the app.</span></li>
    <li><strong>Offline sync</strong> <span class="muted">Syncthing keeps copies on each device and catches up when they reconnect. To set it up, run <code>sudo sh trove-app/syncthing.sh</code> on the server.</span></li>
  </ul>
  <h3>Changes and deleted files</h3>
  <p>Two-way sync can delete a file everywhere. Keep a separate backup.</p>
  <ul class="apps">
    <li><strong>Trove</strong> <span class="muted">Look in Recently deleted for 30 days after deleting here. The nightly database snapshot excludes files. For offsite backup, choose “Your files too” in Settings → Server.</span></li>
    <li><strong>WebDAV</strong> <span class="muted">The last save can overwrite another edit. Deletions and replacements bypass Recently deleted.</span></li>
    <li><strong>Syncthing</strong> <span class="muted">Compare any “sync-conflict” copy before you delete it. With the setup above, the server keeps the last version another device deleted or replaced in <code>.stversions</code> for up to 30 days.</span></li>
  </ul>
</details>

<style>
  .top-row {
    margin-top: 0;
  }
  dialog {
    width: min(26rem, 92vw);
    color: var(--fg);
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: 14px;
    padding: 1.1rem;
  }
  dialog::backdrop {
    background: rgb(0 0 0 / 0.45);
  }
  dialog h3 {
    margin-top: 0;
  }
  dialog .row {
    margin: 1rem 0 0;
  }
  p, .deleted, .crumbs button {
    overflow-wrap: anywhere;
  }
  .deleted {
    flex: 1 1 13rem;
    min-width: 0;
  }
  @media (max-width: 29rem) {
    /* The folder size can take longer than the listing. */
    .usage { flex-basis: 100%; min-height: 1.55em; }
  }
  .top-row.pending button:disabled {
    transition: opacity 0.1s 0.18s;
  }
  .entries .skeleton-row {
    padding: 0.5rem;
    border: 0;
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
  .crumbs button {
    white-space: normal;
    height: auto;
    min-height: 2.1rem;
    max-width: 100%;
    text-align: left;
  }
  .entries {
    margin-inline: -0.5rem;
    column-gap: 1rem;
  }
  .entry {
    gap: 0.3rem;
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
  .more-actions {
    position: relative;
    display: flex;
  }
  .actions-row {
    position: absolute;
    inset: 100% 0 auto auto;
    z-index: 4;
    display: grid;
    width: min(13.5rem, 80vw);
    padding: 0.3rem;
    border: 1px solid var(--line);
    border-radius: 0.75rem;
    background: var(--surface);
    box-shadow: 0 0.4rem 1.5rem rgb(0 0 0 / 0.2);
    overflow: auto;
    overscroll-behavior: contain;
  }
  .actions-row :is(button, a) {
    width: 100%;
    justify-content: flex-start;
    gap: 0.7rem;
    font-size: 0.9rem;
    border: 0;
  }
  @media (hover: hover) {
    .actions-row :is(button:enabled, a):hover {
      background: color-mix(in srgb, var(--fg) 7%, transparent);
    }
  }
  .mobile-date { display: none; }
  @media (max-width: 34rem) {
    .about .when { display: none; }
    .mobile-date {
      display: block;
      padding: 0.5rem 0.75rem;
    }
  }
  :global(.lucide.folder) {
    color: var(--accent);
  }
  :global(.lucide.plain) {
    color: var(--muted);
  }
  .batch {
    padding-bottom: 0.35rem;
    border-bottom: 1px solid var(--line);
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
  details.sync > :is(p, ul) {
    max-width: 48rem;
  }
  .address {
    user-select: all;
    overflow-wrap: anywhere;
  }
  h3 {
    margin-top: 1.75rem;
    font-size: 1.1rem;
  }
  .said:empty {
    margin: 0;
  }
  .apps code {
    overflow-wrap: anywhere;
  }
  .apps strong {
    display: block;
  }
  summary {
    cursor: pointer;
  }
</style>
