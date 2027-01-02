<script module>
  // Uploads can finish after leaving and returning to Settings.
  let sent = $state(null); // 0 to 1 while uploading
  let revision = $state(0);
  let problem = $state('');
</script>

<script>
  import { Copy, ExternalLink, KeyRound, Lock, SquareTerminal, TriangleAlert, Upload } from '@lucide/svelte';
  import { cache } from '../lib/cache.svelte.js';
  import { since } from '../lib/ago.js';
  import { api } from '../lib/api.svelte.js';
  import { run } from '../lib/terminal.svelte.js';
  import Waiting, { remember } from './Waiting.svelte';

  let { refresh, warning } = $props();
  let checkedWarning = $state();

  // An older prefetch or status request must not bring back a discarded upload.
  let vault = $state(null);
  const published = $derived(vault?.url && vault.published === true);
  const upgrade = $derived(vault?.backup_upgrade && !vault.recovering);
  let latest = 0;
  let token = $state('');
  let keyMessage = $state('');
  let revealing = $state(false);
  let unavailable = $state(false);
  let loading = $state(false);
  const arrived = $derived(!!vault && !unavailable && checkedWarning === warning);

  async function load() {
    const reason = warning;
    const request = ++latest;
    loading = true;
    try {
      const current = await api('GET', 'vault');
      if (request !== latest) return;
      if (current.recovering || !(current.key_available ?? current.url)) hide();
      checkedWarning = reason;
      vault = current;
      unavailable = false;
    } catch {
      if (request !== latest) return;
      unavailable = true;
      hide();
    } finally {
      if (request === latest) loading = false;
    }
  }

  $effect(() => {
    refresh;
    revision;
    cache.attention;
    load();
  });

  // XMLHttpRequest, because fetch cannot say how far an upload is.
  async function pick(event) {
    const input = event.currentTarget;
    const file = input.files[0];
    input.value = '';
    if (!file) return;
    problem = '';
    sent = 0;
    await new Promise((done) => {
      const request = new XMLHttpRequest();
      request.open('PUT', '/api/vault/import');
      request.upload.onprogress = (e) => e.lengthComputable && (sent = e.loaded / e.total);
      request.onload = () => {
        if (request.status !== 204) {
          const reason = request.getResponseHeader('Content-Type')?.startsWith('text/plain') && request.responseText.trim();
          problem = reason || `The upload failed (${request.status}).`;
        }
        done();
      };
      request.onabort = request.onerror = () => {
        problem = 'The connection was lost.';
        done();
      };
      request.send(file);
    });
    sent = null;
    revision += 1;
  }

  async function discard() {
    const id = vault.upload_id;
    if (!id) return;
    if (!confirm('Discard the uploaded file? The vault on this server stays as it is.')) return;
    problem = '';
    try {
      await api('DELETE', `vault/import?id=${encodeURIComponent(id)}`);
    } catch (error) {
      problem = error.message;
    }
    revision += 1;
  }

  function hide() {
    token = '';
    keyMessage = '';
  }

  async function reveal() {
    revealing = true;
    keyMessage = '';
    try {
      const key = await api('POST', 'vault/token');
      if (!unavailable && !vault.recovering && (vault.key_available ?? vault.url)) token = key.token;
    } catch {
      keyMessage = 'Could not load the administration key.';
    } finally {
      revealing = false;
    }
  }

  async function copy() {
    keyMessage = '';
    try {
      await navigator.clipboard.writeText(token);
      if (token) keyMessage = 'Copied';
    } catch {
      if (token) keyMessage = 'Could not copy. Select the key and copy it manually.';
    }
  }

  // Older setup scripts ignore arguments and import whatever is waiting.
  function setup(id = null) {
    problem = '';
    if (id !== null && !/^\d+-\d+-\d+-\d{9}$/.test(id)) {
      problem = 'Refresh Trove and check the waiting upload.';
      return;
    }
    const action = id === null ? '--configure' : `--import ${id}`;
    run(`sudo sh -c 'cd /var/lib/trove-deploy/repo 2>/dev/null || cd trove-app || exit 1; grep -qx "# trove-vault-2" vaultwarden.sh || { echo "Update Trove and its setup scripts first."; exit 1; }; sh vaultwarden.sh ${action}'`);
  }
</script>

<h2 {@attach remember('vault', arrived)}><Lock size={14} /> Password manager</h2>
{#if warning && (unavailable || !vault || checkedWarning !== warning)}
  <p class="error icon" role="alert"><TriangleAlert size={16} />{warning}.</p>
{/if}
{#if unavailable && !loading}
  <p role="alert">Could not check the vault.</p>
  <button onclick={load}>Try again</button>
{:else if !vault || unavailable}
  <Waiting text="Looking…" space="vault" rows={8} />
{:else}
  {#if vault.recovering}
    <p class="error" role="alert">Setup or recovery is unfinished. Daily copies are paused.</p>
    <p>If setup is still running, wait for it to finish. If it stopped, keep the upload and all saved copies. Ask the server administrator to read <code class="address">/etc/conf.d/.vaultwarden-import/paths</code> for the recovery locations.</p>
    <p class="muted">Keep that folder and its saved settings. Verify the database, attachments and Send files before restoring automatic startup from <code>runlevels</code> in the same folder.</p>
    <button onclick={load}>Check again</button>
  {:else}
    <p>
      <span class={['badge', { good: vault.running && published }]}>
        {vault.running ? `Vaultwarden ${vault.version ?? ''} running${published ? '' : ' locally'}` : vault.set_up ? 'Vaultwarden is not responding' : 'Setup not detected'}
      </span>
    </p>
  {/if}
  {#if !vault.recovering && checkedWarning === warning && vault.backup_pending}
    <p class="error icon" role="alert"><TriangleAlert size={16} />The imported vault has no verified backup yet.</p>
    <p class="muted">Earlier copies may belong to the previous vault.{vault.url ? '' : ' The vault address is also unconfirmed.'} Check the backup error in the Terminal before running setup again.</p>
  {:else if !vault.recovering && checkedWarning === warning && vault.overdue}
    <p class="error icon" role="alert"><TriangleAlert size={16} />{vault.overdue}.</p>
    {#if vault.backup_unreadable}
      <p class="muted">A backup may already exist. Keep any known good copy.</p>
    {:else if vault.overdue.includes('off the device')}
      <p class="muted">Check “Copies off the device” below to send them again.</p>
    {:else if !vault.backup_upgrade && !vault.import}
      <p class="muted">Run setup to make a fresh copy once the vault is running.</p>
    {/if}
  {/if}
  {#if !vault.recovering && checkedWarning === warning && !vault.backup_pending && vault.copied}
    <p class="muted">Last copied {since(vault.copied)}{vault.sent === vault.copied ? ', and sent off the device' : vault.sent ? `. The latest copy off the device was made ${since(vault.sent)}` : ''}.</p>
  {/if}
  {#if upgrade}
    {#if !vault.backup_pending}
      <p>Update or retry the daily backup job to make a fresh copy.{vault.backup_unreadable ? '' : ' Keep any known good backup.'}</p>
    {/if}
    <button disabled={sent !== null} onclick={() => setup()}><SquareTerminal size={16} />Update or reconfigure</button>
    <p class="muted">Run this between backups. Press Enter in Terminal and enter the server’s administrator password. Check “Last copied” here afterward.</p>
  {/if}
  {#if !vault.recovering && vault.url}
    {#if vault.published === false || (!published && !upgrade)}
      <p role="alert">Setup hasn’t confirmed this address. Check the Terminal before retrying.</p>
    {/if}
    <div class="row">
      <a class="button primary" href={vault.url} target="_blank" rel="noopener noreferrer"><ExternalLink size={16} />Open the vault</a>
      <a class="button" href="{vault.url}/admin" target="_blank" rel="noopener noreferrer"><KeyRound size={16} />Settings</a>
    </div>
    <p class="muted">{published ? 'Use any Bitwarden app with “self-hosted” and the address' : 'Last saved address'} <code class="address">{vault.url}</code>.</p>
  {:else if !vault.recovering && vault.set_up && !vault.backup_pending}
    <p class="muted">The vault address hasn’t been confirmed. Check the Terminal and run setup again.</p>
  {/if}
  {#if !vault.recovering && (vault.key_available ?? vault.url)}
    <p class="muted">The administration key opens Vaultwarden settings. It’s separate from your vault’s master password.</p>
    {#if token}
      <p><code class="address">{token}</code></p>
      <div class="row">
        <button class="small" onclick={copy}><Copy size={14} />Copy key</button>
        <button class="small" onclick={hide}>Hide key</button>
      </div>
    {:else}
      <button class="small" disabled={revealing} onclick={reveal}>Show administration key</button>
    {/if}
    {#if keyMessage}<p role="status">{keyMessage}</p>{/if}
  {/if}
  {#if vault.import && !vault.recovering}
    <h3>Move in an existing vault</h3>
    {#if vault.upload_id}
      <p>A vault is waiting. Choose Import it and press Enter in the Terminal to check it. Setup asks before replacing the vault and keeps the previous files.</p>
    {:else}
      <p>A vault is waiting. Update Trove and refresh this page to select it safely.</p>
    {/if}
    <p class="muted">Update or reconfigure leaves the upload in place.</p>
    <div class="row">
      {#if vault.upload_id}
        <button class="primary" onclick={() => setup(vault.upload_id)}><SquareTerminal size={16} />Import it</button>
        <button onclick={discard}>Discard</button>
      {:else}
        <button onclick={load}>Check again</button>
      {/if}
      {#if !upgrade}<button onclick={() => setup()}>Update or reconfigure</button>{/if}
    </div>
  {:else if !vault.recovering}
    {#if !upgrade}
      <h3>Setup</h3>
      <div class="row">
        <button disabled={sent !== null} onclick={() => setup()}><SquareTerminal size={16} />{vault.set_up ? 'Update or reconfigure' : 'Set up'}</button>
      </div>
      <p class="muted">Press Enter in the Terminal. You’ll need the server’s administrator password.</p>
    {/if}
    <ol class="steps">
      <li><strong>Create account</strong> in the vault if you’re starting fresh.</li>
      <li><strong>Run setup again to close <span>sign-ups.</span></strong> Saved settings can override setup. Verify sign-ups in Vaultwarden settings.</li>
    </ol>
    <h3>Move in an existing vault</h3>
    <p class="muted">
      Stop the old server first. Pack its data folder as <code>.tar.gz</code>, <code>.tar</code> or <code>.zip</code> with <code>db.sqlite3</code>
      at the top or inside a single folder. Include <code>db.sqlite3-wal</code> if present.
    </p>
    <p class="muted"><code class="address">tar -czf vault.tar.gz -C /var/lib/vaultwarden .</code></p>
    <p class="muted">
      A lone database can miss recent changes still in the WAL. Use a consistent SQLite snapshot for database-only recovery.
      This leaves out attachments and Send files. Missing files prevent complete backups.
    </p>
    <div class="row">
      <label class="button"><Upload size={16} />{sent === null ? 'Choose file' : `Uploading ${Math.round(sent * 100)}%`}<input type="file" hidden accept=".gz,.tgz,.tar,.zip,.sqlite3" disabled={sent !== null} onchange={pick} /></label>
    </div>
  {/if}
  {#if problem}<p class="error" role="alert">{problem}</p>{/if}
{/if}

<style>
  .badge {
    white-space: normal;
    overflow-wrap: anywhere;
  }
  .steps {
    gap: 0.4rem;
  }
  .steps li {
    padding: 0;
  }
  .steps span {
    white-space: nowrap;
  }
  .address {
    user-select: all;
    overflow-wrap: anywhere;
  }
</style>
