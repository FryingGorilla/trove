<script>
  import { Plus, Trash2 } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import Waiting from './Waiting.svelte';

  // What the models have picked up about you. Everything in it is here to edit.
  let { refresh } = $props();

  const memory = $derived(cache.memory);
  let fresh = $state('');
  let kind = $state('routine');
  let failed = $state(false);

  const KINDS = { routine: 'routine', preference: 'preference', chat: 'chat style', goal: 'goal', fact: 'fact' };
  const GROUPS = [
    ['How you like your days', ['routine', 'preference']],
    ['How you like to be talked to', ['chat']],
    ['Goals and facts', ['goal', 'fact']],
  ];

  const load = async () => (cache.memory = await api('GET', 'memory'));

  $effect(() => {
    refresh;
    failed = false;
    load().catch(() => (failed = true));
  });

  async function configure(values) {
    const { enabled, change } = { ...memory, ...values };
    await api('PUT', 'memory', { enabled, change });
    await load();
  }

  async function add(event) {
    event.preventDefault();
    if (!fresh.trim()) return;
    await api('POST', 'memory/entries', { text: fresh, kind });
    fresh = '';
    await load();
  }

  async function edit(entry, text) {
    if (text.trim()) await api('PUT', `memory/entries/${entry.id}`, { text });
    else await api('DELETE', `memory/entries/${entry.id}`);
    await load();
  }

  async function forget(entry) {
    await api('DELETE', `memory/entries/${entry.id}`);
    await load();
  }
</script>

{#if memory}
  <h2>Memory</h2>
  <p class="muted">What models learn about you. They get it with every message, so keep secrets out.</p>
  <div class="row">
    <div class="segment" role="group" aria-label="Use memory">
      <button aria-pressed={memory.enabled} onclick={() => configure({ enabled: true })}>On</button>
      <button aria-pressed={!memory.enabled} onclick={() => configure({ enabled: false })}>Off</button>
    </div>
    <label class="inline">Models may change it
      <select value={memory.change} onchange={(e) => configure({ change: e.currentTarget.value })} disabled={!memory.enabled}>
        <option value="ask">after asking</option>
        <option value="allow">freely</option>
        <option value="deny">never</option>
      </select>
    </label>
  </div>
  {#each GROUPS as [label, kinds] (label)}
    {@const lines = memory.entries.filter((e) => kinds.includes(e.kind))}
    {#if lines.length}
      <h3>{label}</h3>
      <ul>
        {#each lines as entry (entry.id)}
          <li class="line">
            <textarea class="memo" rows="1" value={entry.text} onchange={(e) => edit(entry, e.currentTarget.value)} aria-label="Memory line" title={entry.updated && `Written ${entry.updated}`}></textarea>
            <button class="ghost square" onclick={() => forget(entry)} aria-label="Forget"><Trash2 size={15} /></button>
          </li>
        {/each}
      </ul>
    {/if}
  {/each}
  <form class="row" onsubmit={add}>
    <select bind:value={kind} aria-label="Kind">
      {#each Object.entries(KINDS) as [value, label] (value)}<option {value}>{label}</option>{/each}
    </select>
    <input bind:value={fresh} placeholder="I like a walk after eating" aria-label="Add to memory" />
    <button><Plus size={16} />Add</button>
  </form>
{:else}
  <h2>Memory</h2>
  <Waiting {failed} spinner={false} rows={5} />
{/if}
