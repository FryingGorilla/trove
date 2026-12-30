<script>
  import { onMount } from 'svelte';
  import { Copy, Monitor, Plus, RotateCcw, Trash2 } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { choose, connect, keys, loadHosts, show, term } from '../lib/terminal.svelte.js';

  let box;

  onMount(() => {
    loadHosts().catch(() => {});
    loadModes();
    return show(box);
  });

  // The PC can restart into other modes, such as one for large models.
  let pc = $state({ modes: [], current: '' });
  let switching = $state('');
  const paired = $derived(term.hosts.find((h) => h.wake));
  const label = (mode) => (mode === 'ai' ? 'AI' : mode[0].toUpperCase() + mode.slice(1));
  const loadModes = () => api('GET', 'pc/boot').then((found) => (pc = found), () => {});

  async function restart(mode) {
    if (mode === pc.current || !confirm(`Restart the PC into ${label(mode)} mode? It wakes it first if needed.`)) return;
    switching = mode;
    try {
      await api('POST', 'pc/boot', { mode });
      // The old system answers for a few more seconds, then the new one comes up.
      for (let tries = 0; tries < 30 && pc.current !== mode; tries++) {
        await new Promise((done) => setTimeout(done, 5000));
        await loadModes();
      }
    } catch {
      // The page's error line says why.
    }
    switching = '';
  }

  let managing = $state(false);
  let host = $state({ name: '', user: '', address: '', wake: false });
  let copied = $state(false);

  async function add(event) {
    event.preventDefault();
    await api('POST', 'hosts', host);
    host = { name: '', user: '', address: '', wake: false };
    await loadHosts();
  }

  async function remove(item) {
    if (!confirm(`Remove ${item.name}?`)) return;
    await api('DELETE', `hosts/${item.id}`);
    if (term.host === item.id) choose(0);
    await loadHosts();
  }

  // Run on the other machine to let Trove in.
  const command = $derived(`mkdir -p ~/.ssh && echo '${term.key}' >> ~/.ssh/authorized_keys`);

  async function copy() {
    await navigator.clipboard.writeText(command);
    copied = true;
    setTimeout(() => (copied = false), 1500);
  }

  // Keys that a phone keyboard does not have.
  const extra = [
    ['Esc', '\x1b'], ['Tab', '\t'], ['←', '\x1b[D'], ['↓', '\x1b[B'],
    ['↑', '\x1b[A'], ['→', '\x1b[C'], ['|', '|'], ['/', '/'], ['-', '-'], ['~', '~'],
  ];
</script>

<div class="term-page">
  <div class="hosts">
    <select aria-label="Machine" value={term.host} onchange={(e) => choose(Number(e.currentTarget.value))}>
      {#each term.hosts as item (item.id)}<option value={item.id}>{item.name}</option>{/each}
    </select>
    <button aria-pressed={managing} onclick={() => (managing = !managing)}><Monitor size={16} />Machines</button>
  </div>
  {#if paired && pc.modes.length > 1}
    <div class="boot">
      <span class="muted">PC mode</span>
      <div class="segment" role="group" aria-label="PC mode">
        {#each pc.modes as mode (mode)}
          <button aria-pressed={pc.current === mode} disabled={!!switching} onclick={() => restart(mode)}>{label(mode)}</button>
        {/each}
      </div>
      <span class="muted" role="status">{switching ? `Restarting into ${label(switching)}…` : pc.current ? '' : 'off or asleep'}</span>
    </div>
  {/if}
  {#if managing}
    <div class="manage">
      <ul>
        {#each term.hosts.slice(1) as item (item.id)}
          <li class="line">
            <span class="text">{item.name} <span class="muted">{item.user}@{item.address}</span></span>
            <button onclick={() => remove(item)} aria-label="Remove {item.name}"><Trash2 size={16} /></button>
          </li>
        {/each}
      </ul>
      <form onsubmit={add} class="row">
        <input bind:value={host.name} placeholder="Name" aria-label="Name" required />
        <input bind:value={host.user} placeholder="User" aria-label="User" autocapitalize="off" required />
        <input bind:value={host.address} placeholder="Address or Tailscale name" aria-label="Address" autocapitalize="off" required />
        <label class="line"><input type="checkbox" bind:checked={host.wake} /> Wake this computer first (the one that runs your local models)</label>
        <button><Plus size={16} />Add</button>
      </form>
      {#if term.key}
        <p class="muted">Run this once on the machine, to let Trove in:</p>
        <pre>{command}</pre>
        <button onclick={copy}><Copy size={16} />{copied ? 'Copied' : 'Copy'}</button>
      {:else}
        <p class="muted">Trove has no key yet: run setup on the server.</p>
      {/if}
    </div>
  {/if}
  <div class="screen" bind:this={box} hidden={managing}></div>
  {#if term.closed}
    <button class="primary" onclick={connect}><RotateCcw size={16} />Reconnect</button>
  {/if}
  <div class="keys">
    <button aria-pressed={term.ctrl} onpointerdown={(e) => e.preventDefault()} onclick={() => (term.ctrl = !term.ctrl)}>Ctrl</button>
    {#each extra as [label, code] (label)}
      <button onpointerdown={(e) => e.preventDefault()} onclick={() => keys(code)}>{label}</button>
    {/each}
  </div>
</div>

<style>
  .boot {
    padding-inline: 0.3rem;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.6rem;
  }
</style>
