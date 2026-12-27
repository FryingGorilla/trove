<script>
  import { api } from '../lib/api.svelte.js';

  let { refresh } = $props();

  let machines = $state([]);
  let name = $state('');
  let mac = $state('');
  let message = $state('');

  async function load() {
    machines = await api('GET', 'machines');
  }

  $effect(() => {
    refresh;
    load();
  });

  async function add(event) {
    event.preventDefault();
    await api('POST', 'machines', { name, mac });
    name = mac = '';
    await load();
  }

  async function wake(machine) {
    message = '';
    await api('POST', `machines/${machine.id}/wake`);
    message = `Wake signal sent to ${machine.name}.`;
  }

  async function remove(machine) {
    if (!confirm(`Remove ${machine.name}?`)) return;
    await api('DELETE', `machines/${machine.id}`);
    await load();
  }

  async function restore(event) {
    const input = event.currentTarget;
    const file = input.files[0];
    input.value = '';
    message = '';
    if (!file || !confirm(`Replace everything in Trove with ${file.name}?`)) return;
    let data;
    try {
      data = JSON.parse(await file.text());
    } catch {
      message = 'That file is not a Trove export.';
      return;
    }
    await api('POST', 'restore', data);
    message = 'Restored.';
    await load();
  }
</script>

<h2>Wake a computer</h2>
<ul>
  {#each machines as machine (machine.id)}
    <li class="line">
      <span class="text">{machine.name} <span class="muted">{machine.mac}</span></span>
      <button onclick={() => wake(machine)}>Wake</button>
      <button onclick={() => remove(machine)} aria-label="Remove {machine.name}">×</button>
    </li>
  {/each}
</ul>
<form onsubmit={add} class="row">
  <input bind:value={name} placeholder="Name" aria-label="Computer name" required />
  <input bind:value={mac} placeholder="aa:bb:cc:dd:ee:ff" aria-label="MAC address" autocapitalize="off" spellcheck="false" required />
  <button>Add</button>
</form>

<h2>Your data</h2>
<div class="row">
  <a class="button" href="/api/export" download>Export</a>
  <label class="button">Restore…<input type="file" accept="application/json" onchange={restore} hidden /></label>
</div>

{#if message}<p role="status">{message}</p>{/if}
