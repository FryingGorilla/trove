<script>
  import { Copy, ExternalLink, KeyRound, Lock, SquareTerminal, TriangleAlert, Upload } from '@lucide/svelte';
  import { cache } from '../lib/cache.svelte.js';
  import { since } from '../lib/ago.js';
  import { api } from '../lib/api.svelte.js';
  import { run } from '../lib/terminal.svelte.js';

  let { refresh, warning } = $props();

  let vault = $state(null);
  let unavailable = $state(false);
  let checkedWarning = $state();
  let latest = 0;
  let token = $state('');
  let copied = $state(false);

  async function load() {
    const reason = warning;
    const request = ++latest;
    try {
      const current = await api('GET', 'vault');
      if (request !== latest) return;
      checkedWarning = reason;
      vault = current;
      unavailable = false;
    } catch {
      if (request !== latest) return;
      unavailable = true;
      token = '';
    }
  }

  $effect(() => {
    // While this card is open, a newer copy may have been made or sent
    // even if the notification hasn't changed.
    refresh;
    cache.attention;
    load();
  });

  let sent = $state(null); // 0 to 1 while uploading
  let problem = $state('');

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
        if (request.status >= 300) {
          try {
            problem = JSON.parse(request.responseText).error;
          } catch {
            problem = `The upload failed (${request.status}).`;
          }
        }
        done();
      };
      request.onerror = () => {
        problem = 'The connection was lost.';
        done();
      };
      request.send(file);
    });
    sent = null;
    await load();
  }

  async function discard() {
    await api('DELETE', 'vault/import');
    await load();
  }

  async function reveal() {
    const key = await api('POST', 'vault/token');
    if (!unavailable) token = key.token;
    copied = false;
  }

  async function copy() {
    await navigator.clipboard?.writeText(token);
    copied = true;
  }

  // The updater keeps the newest scripts; a copy made by hand is in trove-app.
  const setup = "sudo sh -c 'cd /var/lib/trove-deploy/repo 2>/dev/null || cd trove-app; sh vaultwarden.sh'";
</script>

<h2><Lock size={14} /> Password manager</h2>
{#if warning && (unavailable || !vault || checkedWarning !== warning)}
  <p class="error icon" role="alert"><TriangleAlert size={16} />{warning}.</p>
{/if}
{#if unavailable}
  <p role="alert">Could not check the vault.</p>
  <button onclick={load}>Try again</button>
{:else if !vault}
  <p class="muted">Looking…</p>
{:else}
  <p>
    <span class={['badge', { good: vault.running }]}>{vault.running ? `Vaultwarden ${vault.version ?? ''} running` : vault.set_up ? 'installed, not running' : 'not installed'}</span>
  </p>
  {#if vault.overdue && checkedWarning === warning}
    <p class="error icon" role="alert"><TriangleAlert size={16} />{vault.overdue}.</p>
    {#if vault.backup_unreadable}
      <p class="muted">A backup may already exist. Check the daily backup job and folder permissions on the server. Keep any known good copy.</p>
    {:else if vault.overdue.includes('off the device')}
      <p class="muted">Check “Copies off the device” below to send them again.</p>
    {:else}
      <p class="muted">Check the daily backup job on the server. Keep any known good copy.</p>
    {/if}
  {/if}
  {#if vault.copied && checkedWarning === warning}
    <p class="muted">Last copied {since(vault.copied)}{vault.sent === vault.copied ? ', and sent off the device' : vault.sent ? `. The newest one off the device: ${since(vault.sent)}` : ''}.</p>
  {/if}
  {#if vault.url}
    <div class="row">
      <a class="button primary" href={vault.url} target="_blank" rel="noopener noreferrer"><ExternalLink size={16} />Open the vault</a>
      <a class="button" href="{vault.url}/admin" target="_blank" rel="noopener noreferrer"><KeyRound size={16} />Its settings</a>
    </div>
    <p class="muted">Use any Bitwarden app, with “self-hosted” and the address <code class="address">{vault.url}</code>.</p>
    {#if token}
      <p><code class="address">{token}</code></p>
      <button class="small" onclick={copy}><Copy size={14} />{copied ? 'Copied' : 'Copy'}</button>
    {:else}
      <button class="small" onclick={reveal}>Show the settings page’s key</button>
    {/if}
    <p class="muted">Sign-ups close once an account exists: run the setup again after making yours.</p>
  {:else}
    <p>Setting it up needs the server’s administrator password. It opens in the Terminal; run it, make your account at the address it prints, then run it once more to close sign-ups.</p>
  {/if}
  <div class="row">
    <button onclick={() => run(setup)}><SquareTerminal size={16} />{vault.set_up ? 'Update or reconfigure' : 'Set up'}</button>
  </div>
  <p class="muted">Opens the Terminal with the setup command typed in: press Enter there.</p>

  <h3>Move in an existing vault</h3>
  {#if vault.import}
    <p>A vault is uploaded and waiting. Importing runs in the Terminal and asks before replacing anything.</p>
    <div class="row">
      <button class="primary" onclick={() => run(setup)}><SquareTerminal size={16} />Import it</button>
      <button onclick={discard}>Discard</button>
    </div>
  {:else}
    <p class="muted">
      Upload the old server’s data folder as <code>.tar.gz</code> or <code>.zip</code>, or just its <code>db.sqlite3</code> (no attachments
      then). Stop the old server first. On it: <code class="address">tar -czf vault.tar.gz -C /var/lib/vaultwarden .</code>
    </p>
    <div class="row">
      <label class="button"><Upload size={16} />{sent === null ? 'Choose file' : `Uploading ${Math.round(sent * 100)}%`}<input type="file" hidden accept=".gz,.tgz,.tar,.zip,.sqlite3" disabled={sent !== null} onchange={pick} /></label>
    </div>
  {/if}
  {#if problem}<p class="error" role="alert">{problem}</p>{/if}
{/if}

<style>
  .address {
    user-select: all;
    overflow-wrap: anywhere;
  }
</style>
