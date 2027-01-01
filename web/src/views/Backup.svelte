<script>
  import { local } from '../lib/zone.js';
  import { CloudUpload, Play, Trash2 } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';

  let { refresh } = $props();

  const backup = $derived(cache.backup);
  function kept(b) {
    if (!b?.configured) return {};
    const { kind, folder, encrypt, files, daily } = b.settings;
    return { kind, folder, encrypt, files, daily };
  }
  let form = $state({ kind: 'mega', folder: 'trove-backup', encrypt: true, files: true, daily: true, user: '', password: '', address: '', conf: '', phrase: '', code: '', ...kept(cache.backup) });
  let said = $state('');
  let busy = $state(false);

  async function load() {
    Object.assign(form, kept((cache.backup = await api('GET', 'backup'))));
  }
  $effect(() => {
    refresh;
    load().catch(() => {});
  });

  // While copies are being sent, look now and then.
  $effect(() => {
    if (!backup?.running) return;
    const timer = setInterval(() => load().catch(() => {}), 4000);
    return () => clearInterval(timer);
  });

  async function save(event) {
    event.preventDefault();
    busy = true;
    said = 'Saving…';
    try {
      await api('PUT', 'backup', form);
      Object.assign(form, { password: '', phrase: '', conf: '' });
      said = 'Saved.';
      await load();
    } catch (error) {
      said = error.message;
    }
    // A two-factor code is only good once.
    form.code = '';
    busy = false;
  }

  async function run() {
    await api('POST', 'backup/run');
    said = '';
    setTimeout(() => load().catch(() => {}), 500);
  }

  async function forget() {
    if (!confirm('Stop copying off the device? What is already there stays there.')) return;
    await api('DELETE', 'backup');
    said = '';
    await load();
  }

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

<h2><CloudUpload size={14} /> Copies off the device</h2>
{#if backup && !backup.installed}
  <p class="error">rclone is not installed on the server. Run the server setup again, or <code>apk add rclone</code>.</p>
{/if}
<p class="muted">The database is snapshotted every night. Here it is also sent away, so it survives losing the phone.</p>

{#if backup?.configured}
  <p class="status">
    {#if backup.running}<span class="badge">sending…</span>
    {:else if backup.status?.state === 'done'}<span class="badge good">sent {when(backup.status.at)}</span>
    {:else if backup.status?.state === 'failed'}<span class="badge bad">failed {when(backup.status.at)}</span>
    {:else}<span class="badge">not sent yet</span>{/if}
  </p>
  {#if backup.status?.why}<p class="error">{backup.status.why}</p>{/if}
  {#if backup.status?.size !== undefined}
    <p class="muted">
      The copies take {bytes(backup.status.size)} there.
      {#if backup.status.total}The account has {bytes(backup.status.used)} of {bytes(backup.status.total)} used.{/if}
    </p>
  {/if}
  {#if backup.status?.nearly_full}
    <p class="error" role="alert">
      The account is nearly full. You can delete the dated folders in files-old and vaultwarden-old there; on MEGA, empty the rubbish bin
      too.
    </p>
  {/if}
  <div class="row">
    <button onclick={run} disabled={backup.running || !backup.installed}><Play size={16} />Send now</button>
    <button class="danger" onclick={forget}><Trash2 size={16} />Stop</button>
  </div>
{/if}

<details open={backup && !backup.configured}>
  <summary>{backup?.configured ? 'Change where they go' : 'Set up'}</summary>
  <form class="sheet" onsubmit={save}>
    <label class="field">To
      <select bind:value={form.kind}>
        <option value="mega">MEGA</option>
        <option value="webdav">WebDAV (Nextcloud, Koofr…)</option>
        <option value="sftp">Another computer (SFTP)</option>
        <option value="s3">S3 (Backblaze, Cloudflare R2…)</option>
        <option value="rclone">Anything else rclone knows</option>
      </select>
    </label>
    {#if form.kind === 'rclone'}
      <p class="muted">For Google Drive, Dropbox, OneDrive and 40 more: run <code>rclone config</code> on your computer, then <code>rclone config show NAME</code>, and paste the lines here.</p>
      <label class="field">Configuration<textarea rows="5" bind:value={form.conf} placeholder={'type = drive\ntoken = {…}'} autocapitalize="off" spellcheck="false"></textarea></label>
    {/if}
    {#each Object.entries(needs[form.kind]) as [field, label] (field)}
      <label class="field">{label}
        <input type={field === 'password' ? 'password' : 'text'} bind:value={form[field]} autocomplete="new-password" autocapitalize="off" placeholder={backup?.configured && backup.settings.kind === form.kind ? 'kept' : ''} />
      </label>
    {/each}
    {#if form.kind === 'mega'}
      <label class="field">Two-factor code<input bind:value={form.code} inputmode="numeric" autocomplete="one-time-code" maxlength="6" placeholder="only if your account asks for one" /></label>
      <p class="muted">Asked once: the server stays signed in. To sign in again, enter email, password and a new code.</p>
    {/if}
    <label class="field">Folder there<input bind:value={form.folder} required /></label>
    <label class="inline"><input type="checkbox" bind:checked={form.encrypt} />Encrypt before sending</label>
    {#if form.encrypt}
      <label class="field">Encryption phrase<input type="password" bind:value={form.phrase} autocomplete="new-password" placeholder={backup?.configured && backup.settings.encrypt ? 'kept' : ''} /></label>
      <p class="muted">Write it down somewhere else: without it the copies cannot be read.</p>
    {/if}
    <label class="inline"><input type="checkbox" bind:checked={form.files} />Your files too</label>
    <label class="inline"><input type="checkbox" bind:checked={form.daily} />Every day on its own</label>
    <div class="row"><button class="primary" disabled={busy}>Save</button><span class="muted" role="status">{said}</span></div>
  </form>
</details>

<style>
  summary {
    cursor: pointer;
    padding: 0.4rem 0;
  }
</style>
