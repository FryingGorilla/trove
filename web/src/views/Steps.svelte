<script>
  import { ChevronRight, Eye, FilePen, Terminal, Wrench } from '@lucide/svelte';

  // What a model did for a reply: { title, detail }.
  let { steps } = $props();

  // More than these fold away, so a long piece of work takes no more room.
  const FEW = 3;
  let all = $state(false);
  const hidden = $derived(steps.length > FEW ? steps.length - FEW + 1 : 0);

  function icon({ title, detail }) {
    if (detail.startsWith('$ ')) return Terminal;
    if (/^(Wrote|Changed) /.test(title)) return FilePen;
    return title.startsWith('Looked at ') ? Eye : Wrench;
  }
</script>

{#if steps.length}
  <div class="did muted">
    {#if hidden}
      <button type="button" class="quiet" aria-expanded={all} onclick={() => (all = !all)}>
        <span class={['turn', { open: all }]}><ChevronRight size={15} /></span>{hidden} earlier steps
      </button>
    {/if}
    {#each steps as step, i (i)}
      {@const Icon = icon(step)}
      {#if all || i >= hidden}
        {#if step.detail}
          <details>
            <summary><Icon size={15} /><span class="title">{step.title}</span><span class="turn"><ChevronRight size={14} /></span></summary>
            <pre>{step.detail}</pre>
          </details>
        {:else}
          <p><Icon size={15} /><span class="title">{step.title}</span></p>
        {/if}
      {/if}
    {/each}
  </div>
{/if}

<style>
  .did {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    justify-items: start;
    margin-bottom: 0.5rem;
    font-size: 0.875rem;
  }
  button,
  summary,
  p {
    display: flex;
    align-items: center;
    gap: 0.55rem;
    max-width: 100%;
    min-height: 2rem;
    height: auto;
    margin: 0;
    padding: 0.2rem 0;
    font-size: inherit;
    font-weight: inherit;
    line-height: 1.35;
    color: inherit;
  }
  summary {
    cursor: pointer;
    list-style: none;
  }
  summary::-webkit-details-marker {
    display: none;
  }
  details {
    justify-self: stretch;
    min-width: 0;
  }
  details[open] {
    margin-bottom: 0.4rem;
  }
  .title {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .did :global(svg) {
    flex: none;
  }
  .turn {
    display: inline-flex;
    transition: rotate 0.12s;
  }
  .open,
  details[open] .turn {
    rotate: 90deg;
  }
  pre {
    max-height: 18rem;
    margin: 0;
    padding: 0.7rem 0.85rem;
    overflow: auto;
    overscroll-behavior: contain;
    border: 1px solid var(--line);
    border-radius: 0.75rem;
    background: var(--surface);
    font-size: 0.8rem;
    line-height: 1.5;
    color: var(--fg);
  }
  @media (hover: hover) {
    button:hover,
    summary:hover {
      color: var(--fg);
    }
  }
</style>
