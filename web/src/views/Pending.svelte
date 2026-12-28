<script>
  // Changes a model wanted while nobody was there to say yes.
  import { Check, ShieldQuestion, X } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { ago } from '../lib/ago.js';
  import { cache, loadPending } from '../lib/cache.svelte.js';

  let { refresh, done } = $props();
  let busy = $state(null);
  let problem = $state('');

  $effect(() => {
    refresh;
    loadPending();
  });

  async function settle(item, allow) {
    busy = item.id;
    problem = '';
    try {
      await api('POST', `ai/pending/${item.id}`, { allow });
    } catch (error) {
      problem = error.message;
    }
    busy = null;
    await loadPending();
    if (allow) done?.();
  }
</script>

{#if cache.pending?.length || problem}
  <section class="card pending">
    <h2>Waiting for your yes <span>· {cache.pending?.length ?? 0}</span></h2>
    {#if problem}<p class="error" role="alert">{problem}</p>{/if}
    <ul>
      {#each cache.pending ?? [] as item (item.id)}
        <li>
          <p class="icon"><ShieldQuestion size={17} /><strong>{item.title}</strong><span class="muted">· {ago(item.at)}</span></p>
          <ul class="lines">
            {#each item.detail.split('\n') as line, i (i)}<li>{line}</li>{/each}
          </ul>
          {#if item.reason || item.why}<p class="muted">{item.reason}{item.why ? ` (Not auto-approved: ${item.why}.)` : ''}</p>{/if}
          <div class="row">
            <button class="primary small" disabled={busy === item.id} onclick={() => settle(item, true)}><Check size={15} />Approve</button>
            <button class="small quiet" disabled={busy === item.id} onclick={() => settle(item, false)}><X size={15} />Dismiss</button>
          </div>
        </li>
      {/each}
    </ul>
  </section>
{/if}

<style>
  .pending {
    border-color: color-mix(in srgb, var(--accent) 50%, var(--line));
  }
  p {
    margin: 0.25rem 0;
    overflow-wrap: anywhere;
  }
  .lines {
    margin: 0.2rem 0 0.2rem 0.2rem;
    overflow-wrap: anywhere;
  }
  .lines li {
    border: 0;
    padding: 0.1rem 0;
  }
  .row {
    margin: 0.4rem 0 0.2rem;
  }
</style>
