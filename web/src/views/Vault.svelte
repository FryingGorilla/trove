<script>
  import { Copy, ExternalLink, KeyRound, Lock, SquareTerminal } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { run } from '../lib/terminal.svelte.js';

  let { refresh } = $props();

  let vault = $state(null);
  let token = $state('');
  let copied = $state(false);

  $effect(() => {
    refresh;
    api('GET', 'vault').then((v) => (vault = v), () => {});
  });

  async function reveal() {
    token = (await api('POST', 'vault/token')).token;
    copied = false;
  }

  async function copy() {
    await navigator.clipboard?.writeText(token);
    copied = true;
  }

  const setup = 'sudo sh trove-app/vaultwarden.sh';
</script>

<h2><Lock size={14} /> Password manager</h2>
{#if !vault}
  <p class="muted">Looking…</p>
{:else}
  <p>
    <span class={['badge', { good: vault.running }]}>{vault.running ? `Vaultwarden ${vault.version ?? ''} running` : vault.set_up ? 'installed, not running' : 'not installed'}</span>
  </p>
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
  <p class="muted">Opens the Terminal with <code>{setup}</code> typed in: press Enter there.</p>
{/if}

<style>
  .address {
    user-select: all;
    overflow-wrap: anywhere;
  }
</style>
