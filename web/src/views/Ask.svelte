<script>
  import { Check, CheckCheck, ShieldQuestion, X } from '@lucide/svelte';
  import { approve, chat } from '../lib/chat.svelte.js';
</script>

<!-- What a model wants to do, waiting for a yes or a no. -->
{#each chat.asks as ask (ask.id)}
  <div class="ask" role="alertdialog" aria-label={ask.title}>
    <p class="icon"><ShieldQuestion size={18} /><strong>{ask.title}?</strong></p>
    {#if ask.reason}<p>{ask.reason}</p>{/if}
    {#if ask.detail.startsWith('$ ')}
      <pre>{ask.detail}</pre>
    {:else if ask.detail}
      <ul class="muted">
        {#each ask.detail.split('\n') as line, i (i)}<li>{line}</li>{/each}
      </ul>
    {/if}
    <div class="row">
      <button type="button" class="primary" onclick={() => approve(ask, true)}><Check size={16} />Allow</button>
      <button type="button" onclick={() => approve(ask, false)}><X size={16} />Deny</button>
    </div>
    {#if ask.always}
      <button type="button" class="small quiet always" onclick={() => approve(ask, true, true)}><CheckCheck size={15} /><span>Always allow {ask.always}</span></button>
    {/if}
  </div>
{/each}

<style>
  pre {
    max-height: 14rem;
    margin: 0 0 0.6rem;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-size: 0.8rem;
    line-height: 1.5;
    color: var(--muted);
  }
  .always {
    padding-inline: 0.25rem;
    max-width: 100%;
    height: auto;
    min-height: 2rem;
    white-space: normal;
    text-align: left;
    overflow-wrap: anywhere;
  }
</style>
