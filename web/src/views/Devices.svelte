<script>
  import { Copy, KeyRound, Plus, Trash2 } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import { since } from '../lib/ago.js';
  import Waiting from './Waiting.svelte';

  let { refresh } = $props();
  let failed = $state(false);
  const devices = $derived(cache.devices);
  let name = $state('');
  let made = $state(null);
  let copied = $state(false);

  const load = async () => (cache.devices = await api('GET', 'devices'));
  $effect(() => {
    refresh;
    failed = false;
    load().catch(() => (failed = true));
  });

  async function add(event) {
    event.preventDefault();
    made = await api('POST', 'devices', { name });
    copied = false;
    name = '';
    await load();
  }

  async function remove(device) {
    if (!confirm(`Sign out ${device.name}? It will need a new token.`)) return;
    await api('DELETE', `devices/${device.id}`);
    await load();
  }

  async function copy() {
    await navigator.clipboard?.writeText(made.token);
    copied = true;
  }

  const seen = (d) => (d.seen ? `used ${since(Date.parse(`${d.seen.replace(' ', 'T')}Z`) / 1000)}` : 'not used yet');
</script>

<h2><KeyRound size={14} /> Devices and apps</h2>
<p class="muted">The phone app gets its own token when you sign in. Make one here for a file sync app (as its password).</p>
{#if !cache.devices}
  <Waiting {failed} text="Loading devices…" rows={2} spinner={false} />
{/if}
<ul>
  {#each devices ?? [] as device (device.id)}
    <li class="line">
      <span class="text">{device.name}<span class="muted own-line">{seen(device)}</span></span>
      <button class="ghost square" onclick={() => remove(device)} aria-label="Remove {device.name}"><Trash2 size={16} /></button>
    </li>
  {/each}
</ul>
<form class="row" onsubmit={add}>
  <input bind:value={name} placeholder="Name, like “laptop sync”" aria-label="Device name" maxlength="60" />
  <button disabled={!name.trim()}><Plus size={16} />New token</button>
</form>
{#if made}
  <div class="ask">
    <p>Copy it now: it is not shown again.</p>
    <p><code class="token">{made.token}</code></p>
    <button class="small" onclick={copy}><Copy size={14} />{copied ? 'Copied' : 'Copy'}</button>
  </div>
{/if}

<style>
  .own-line {
    display: block;
  }
  .token {
    user-select: all;
    overflow-wrap: anywhere;
  }
</style>
