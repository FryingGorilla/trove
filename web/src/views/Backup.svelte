<script>
  import { local } from '../lib/zone.js';
  import { CloudUpload, Play, Trash2 } from '@lucide/svelte';
  import { api, request } from '../lib/api.svelte.js';
  import Waiting, { remember } from './Waiting.svelte';

  let { refresh } = $props();

  let backup = $state(null);
  let unavailable = $state(false);
  let loading = $state(false);
  const arrived = $derived(!!backup && !unavailable);
  const configured = $derived(backup?.configured);
  const status = $derived(backup?.status || {});
  const success = $derived(status.success);
  const previous = $derived(!success && (status.previous || (status.state === 'done' && status.at)));
  const empty = { user: '', password: '', address: '', conf: '', phrase: '', code: '' };
  function kept(b) {
    if (!b?.configured) return { ...empty, kind: 'mega', folder: 'trove-backup', encrypt: true, files: true, daily: true };
    const { kind, folder, encrypt, files, daily } = b.settings;
    return { ...empty, kind, folder, encrypt, files, daily };
  }
  let form = $state(kept(null));
  let said = $state('');
  let busy = $state(false);
  let dirty = $state(false);
  let editing = $state(false);
  let read = 0;

  $effect(() => {
    if (configured !== undefined) editing = configured === false;
  });

  async function load() {
    const id = ++read;
    loading = true;
    try {
      const found = await api('GET', 'backup');
      if (id !== read) return;
      unavailable = false;
      backup = found;
      if (!dirty) form = kept(found);
    } catch {
      if (id === read) unavailable = true;
    } finally {
      if (id === read) loading = false;
    }
  }
  $effect(() => {
    refresh;
    load();
  });

  // Poll after the previous read finishes, even on a slow connection.
  $effect(() => {
    if (!backup?.running || unavailable || loading || busy) return;
    const timer = setTimeout(load, 4000);
    return () => clearTimeout(timer);
  });

  async function save(event) {
    event.preventDefault();
    busy = true;
    said = 'Checking settings…';
    try {
      await api('PUT', 'backup', form);
      Object.assign(form, empty);
      dirty = false;
      editing = false;
      said = 'Saved.';
    } catch (error) {
      said = error.message;
    } finally {
      await load();
      form.code = '';
      busy = false;
    }
  }

  async function run() {
    busy = true;
    said = '';
    try {
      await request('POST', 'backup/run');
    } catch (error) {
      said = error.message;
    } finally {
      await load();
      busy = false;
    }
  }

  async function forget() {
    if (!confirm('Stop copying off the device? What is already there stays there.')) return;
    busy = true;
    said = '';
    try {
      await api('DELETE', 'backup');
      dirty = false;
      form = kept(null);
    } catch (error) {
      said = error.message;
    } finally {
      await load();
      busy = false;
    }
  }

  const providers = { mega: 'MEGA', webdav: 'WebDAV', sftp: 'SFTP', s3: 'S3', rclone: 'rclone' };
  const needs = {
    mega: { user: 'Email', password: 'Password' },
    webdav: { address: 'Address (https://…)', user: 'User', password: 'Password' },
    sftp: { address: 'Host', user: 'User', password: 'Password' },
    s3: { address: 'Endpoint (https://…)', user: 'Access key', password: 'Secret key' },
    rclone: {},
  };

  const when = (at) => new Date(at).toLocaleString(undefined, local({ dateStyle: 'medium', timeStyle: 'short' }));
  const bytes = (b) => (b >= 1e9 ? `${(b / 1e9).toFixed(1)} GB` : b >= 1e6 ? `${(b / 1e6).toFixed(1)} MB` : `${Math.ceil(b / 1e3)} kB`);
</script>

<h2 {@attach remember('backup', arrived)}><CloudUpload size={14} /> Copies off the device</h2>
{#if unavailable && !loading}
  <p class="error" role="alert">Could not check the backup destination. Check again before sending or changing it.</p>
  <button onclick={load} disabled={loading}>Check again</button>
{:else if !backup || unavailable}
  <Waiting text="Checking backups…" spinner={false} space="backup" rows={6} />
{:else}
  {#if !backup.installed}
    <p class="error">rclone is not installed on the server. Run the server setup again, or <code>apk add rclone</code>.</p>
  {/if}
  <dl aria-live="polite">
    <div><dt>Daily snapshot</dt><dd class={{ error: !backup.recent }}>{backup.snapshot_error ? 'Could not check' : backup.snapshot_unverified ? 'Unverified' : backup.snapshot ? when(backup.snapshot) : 'None found'}</dd></div>
    {#if backup.configured}
      <div><dt>Last sent</dt><dd>{success ? when(success.at) : 'No verified copy yet'}</dd></div>
      {#if backup.running}
        <div><dt>In progress</dt><dd>{status.state === 'running' ? 'Sending…' : 'Checking settings…'}</dd></div>
      {:else if status.state === 'failed' || status.state === 'interrupted'}
        <div class="error"><dt>{status.state === 'failed' ? 'Failed' : 'Interrupted'}</dt><dd>{when(status.at)}</dd></div>
      {/if}
    {/if}
  </dl>
  {#if backup.snapshot_unverified}
    <p class="error">The latest daily snapshot has not passed an integrity check. Check the server logs. Older snapshots are kept if verification fails.</p>
  {:else if !backup.recent}
    <p class="error">A complete daily snapshot from the last two days is needed to send. Check free space and server errors.</p>
  {/if}

  {#if backup.configured}
    <p class="muted destination">
      {providers[backup.settings.kind]} · {backup.settings.folder} · {backup.settings.encrypt ? 'Encrypted' : 'Unencrypted'} · {backup.settings.daily ? 'Daily' : 'Manual'}
    </p>
    {#if previous}<p class="muted">An earlier version reported a send on {when(previous)} without checking the database copy.</p>{/if}
    {#if status.why}<p class="error">{status.why}</p>{/if}
    {#if status.vault_unverified}
      <p class="error destination">Trove could no longer verify vault generation <code>{status.vault_unverified}</code>. Before restoring it, verify the database and all its files or try an earlier generation.</p>
    {/if}
    {#if status.state === 'interrupted' && backup.settings.daily}<p class="muted">Trove will retry automatically after a pause.</p>{/if}
    <p class="muted">
      {#if status.size != null}Last measured size was {bytes(status.size)}.{/if}
      {#if status.total}The account reported {bytes(status.used)} of {bytes(status.total)} used.{:else}Account quota unavailable.{/if}
    </p>
    {#if status.nearly_full}
      <p class="error" role="alert">
        Storage is nearly full. New copies may fail. Removing old versions frees space but loses those recovery points.
        {#if backup.settings.kind === 'mega'}MEGA also counts items in the rubbish bin.{/if}
      </p>
    {/if}
    <div class="row">
      <button onclick={run} disabled={busy || backup.running || !backup.installed || dirty}><Play size={16} />Send now</button>
      <button class="danger" onclick={forget} disabled={busy || backup.running || dirty}><Trash2 size={16} />Stop</button>
    </div>
    {#if dirty}<p class="muted">Save or cancel your changes before sending or stopping backups.</p>{/if}
    <p class="muted">Send now uses existing daily snapshots{backup.settings.files ? ', your files' : ''} and any available vault backup. It does not take a new snapshot.</p>
  {:else}
    <p class="muted">Trove takes a daily database snapshot on this server. Send copies elsewhere to recover them if the server is lost.</p>
  {/if}

  <details>
    <summary>Recovery</summary>
    <div class="muted recovery">
      {#if success}
        <p>The last successful send included daily snapshots through <code>{success.database}</code>. {success.files ? 'It included your files.' : 'Your files were excluded.'}
          {#if success.vault}It included the vault copy from {when(success.vault * 1000)}.
            {#if success.vault_generation}Generation <code>{success.vault_generation}</code>.{/if}
          {:else}No current vault copy was confirmed in that send.{/if}
        </p>
      {/if}
      <p>Use Restore in Settings → General → Your data for a Trove JSON export. Files and the vault are separate.</p>
      <p>For the full database, including sign-ins and secrets, restore a daily <code>.db</code> from <code>database</code> with Trove stopped. Trove keeps 14 daily snapshots locally. Offsite snapshots can expire after 60 days.</p>
      <p>Retrieve individual items from <code>files</code>. Earlier versions in <code>files-old</code> are grouped by replacement date. A later replacement on the same day can overwrite that earlier version.</p>
      <p>For the vault, start with the newest generation under <code>vaultwarden-generations</code> that has a <code>complete</code> marker. The marker records that the copy passed verification when it was sent. Check that the database and all its files are intact before packing the contents of its <code>snapshot</code> folder. If verification fails or you cannot verify it, try an earlier generation. Import the verified archive under Password manager.</p>
      <p>Trove keeps earlier vault generations and legacy data under <code>vaultwarden</code> and <code>vaultwarden-old</code>. For legacy recovery, check that the dated folder contains the database and all its files before packing it.</p>
      <p>Keep the storage address, folder, sign-in, two-factor recovery codes, encryption phrases and vault master password somewhere you can access without this server or vault. Use rclone with the matching crypt phrase to read encrypted copies.</p>
    </div>
  </details>

  <details bind:open={editing}>
    <summary>{backup?.configured ? 'Change where they go' : 'Set up'}</summary>
    <form onsubmit={save} oninput={() => { dirty = true; said = ''; }}>
      <fieldset class="sheet" disabled={busy || backup?.running}>
        <label class="field">To
          <select bind:value={form.kind} onchange={() => Object.assign(form, empty)}>
            <option value="mega">MEGA</option>
            <option value="webdav">WebDAV (Nextcloud, Koofr…)</option>
            <option value="sftp">Another computer (SFTP)</option>
            <option value="s3">S3 (Backblaze, Cloudflare R2…)</option>
            <option value="rclone">Anything else rclone knows</option>
          </select>
        </label>
        {#if form.kind === 'rclone'}
          <p class="muted">For Google Drive, Dropbox, OneDrive and other providers, run <code>rclone config</code> on your computer, then <code>rclone config show NAME</code>, and paste the lines here.</p>
          <label class="field">Configuration<textarea rows="5" bind:value={form.conf} placeholder={'type = drive\ntoken = {…}'} autocapitalize="off" spellcheck="false"></textarea></label>
        {/if}
        {#if backup?.configured && backup.settings.kind === form.kind}
          <p class="muted">Blank fields keep the saved sign-in.{form.kind !== 'rclone' ? ' For a new address or account, enter your sign-in details again.' : ''}</p>
        {/if}
        {#each Object.entries(needs[form.kind]) as [field, label] (field)}
          <label class="field">{label}
            <input type={field === 'password' ? 'password' : 'text'} bind:value={form[field]} autocomplete="new-password" autocapitalize="off" placeholder={backup?.configured && backup.settings.kind === form.kind ? 'kept' : ''} />
          </label>
        {/each}
        {#if form.kind === 'mega'}
          <label class="field">Two-factor code<input bind:value={form.code} inputmode="numeric" autocomplete="one-time-code" maxlength="6" placeholder="only if your account asks for one" /></label>
          <p class="muted">The server stays signed in. To sign in again, enter email, password and a new code.</p>
        {/if}
        <label class="field">Folder there<input bind:value={form.folder} required /></label>
        <label class="inline"><input type="checkbox" bind:checked={form.encrypt} />Encrypt before sending</label>
        {#if form.encrypt}
          <label class="field">Encryption phrase<input type="password" bind:value={form.phrase} autocomplete="new-password" placeholder={backup?.configured && backup.settings.encrypt ? 'kept' : ''} /></label>
          <p class="muted">Keep a separate record of this phrase. You need it to read the copies.</p>
        {/if}
        <label class="inline"><input type="checkbox" bind:checked={form.files} />Your files too</label>
        <label class="inline"><input type="checkbox" bind:checked={form.daily} />Every day on its own</label>
        <div class="row">
          <button class="primary">Save</button>
          {#if dirty}<button type="button" onclick={() => { form = kept(backup); dirty = false; said = ''; }}>Cancel</button>{/if}
        </div>
      </fieldset>
    </form>
  </details>

{/if}
{#if said}<p role="status">{said}</p>{/if}

<style>
  dl {
    margin: 0;
  }
  dl div {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: 0 0.6rem;
    padding: 0.25rem 0;
  }
  dd {
    margin: 0;
    font-variant-numeric: tabular-nums;
  }
  fieldset {
    border: 0;
    padding: 0.5rem 0;
    margin: 0;
    min-width: 0;
  }
  .destination, .recovery, [role='status'] {
    overflow-wrap: anywhere;
  }
  summary {
    cursor: pointer;
    padding: 0.4rem 0;
  }
</style>
