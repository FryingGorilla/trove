<script>
  // What waits for your yes: changes a model wanted while nobody was there,
  // and computers asking to be paired.
  import { Check, Monitor, ShieldQuestion, X } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { ago } from '../lib/ago.js';
  import { cache, loadAttention, loadPending } from '../lib/cache.svelte.js';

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
    await Promise.all([loadPending(), loadAttention()]);
    if (allow) done?.();
  }

  async function pair(computer, accept) {
    busy = `pair ${computer.id}`;
    problem = '';
    try {
      await api('POST', `pair/${computer.id}`, { accept });
    } catch (error) {
      problem = error.message;
    }
    busy = null;
    await Promise.all([loadPending(), loadAttention()]);
    if (accept) done?.();
  }

  const count = $derived((cache.pending?.length ?? 0) + (cache.pairing?.length ?? 0));
</script>

{#if count || problem}
  <section class="card pending">
    <h2>Waiting for your yes <span>· {count}</span></h2>
    {#if problem}<p class="error" role="alert">{problem}</p>{/if}
    <ul>
      {#each cache.pairing ?? [] as computer (computer.id)}
        <li>
          <p class="icon"><Monitor size={17} /><strong>Pair with {computer.name}?</strong><span class="muted">· {ago(computer.at)}</span></p>
          <p>It asks to answer your chats and sorting with its own models, at {computer.url}.</p>
          <p class="muted">Say yes only if you have just run <code>deploy/pair.sh</code> on that computer.{computer.replaces ? ` This replaces the computer already paired as ${computer.name}.` : ''}</p>
          <div class="row">
            <button class="primary small" disabled={busy === `pair ${computer.id}`} onclick={() => pair(computer, true)}><Check size={15} />Pair</button>
            <button class="small quiet" disabled={busy === `pair ${computer.id}`} onclick={() => pair(computer, false)}><X size={15} />Dismiss</button>
          </div>
        </li>
      {/each}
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
