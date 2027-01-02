<script>
  import { local } from '../lib/zone.js';
  import { Bug, Trash2 } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import Waiting from './Waiting.svelte';

  let { refresh } = $props();
  let failed = $state(false);

  const load = () => api('GET', 'errors').then((e) => (cache.errors = e), () => (failed = true));

  $effect(() => {
    refresh;
    failed = false;
    load();
  });

  async function clear() {
    await api('DELETE', 'errors');
    await load();
  }

  // The server stores UTC.
  const when = (at) => new Date(`${at.replace(' ', 'T')}Z`).toLocaleString(undefined, local());
</script>

{#if cache.errors}
  <details>
    <summary class="icon"><Bug size={17} />Error log <span class="muted">· {cache.errors.length || 'empty'}</span></summary>
    {#if cache.errors.length}
      <ul>
        {#each cache.errors as entry (entry.id)}
          <li><span class="muted">{when(entry.at)} · {entry.source}</span><pre class="says">{entry.message}</pre></li>
        {/each}
      </ul>
      <button class="quiet" onclick={clear}><Trash2 size={15} />Clear</button>
    {/if}
  </details>
{:else}
  <div class="icon unread"><Bug size={17} />Error log <Waiting inline {failed} text="· loading…" /></div>
{/if}

<style>
  .unread {
    padding: 0.5rem 0;
  }
</style>
