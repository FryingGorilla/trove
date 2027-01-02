<script>
  import { LoaderCircle } from '@lucide/svelte';

  let { label, rows = 3, spinner = true } = $props();
</script>

<div class="skeleton" role="status" aria-label={label}>
  {#each Array(rows) as _, i (i)}
    <div aria-hidden="true">
      <span class="icon-slot">{#if spinner && i === 0}<LoaderCircle size={18} />{/if}</span>
      <span class="title-slot"></span>
      <span class="detail-slot"></span>
    </div>
  {/each}
</div>

<style>
  .skeleton > div {
    display: flex;
    align-items: center;
    gap: 0.75rem;
    height: calc(var(--control) + 0.75rem);
  }
  .skeleton span {
    display: grid;
    place-items: center;
    background: color-mix(in srgb, var(--fg) 8%, transparent);
    height: 0.7rem;
    border-radius: 0.4rem;
  }
  .skeleton .icon-slot {
    width: 1.4rem;
    height: 1.4rem;
    color: var(--muted);
  }
  .icon-slot :global(svg) { animation: turn 1.2s linear 0.2s infinite; }
  .title-slot { width: min(45%, 18rem); }
  div:nth-child(even) > .title-slot { width: min(30%, 12rem); }
  .detail-slot { margin-left: auto; width: min(19%, 5rem); }
  @media (prefers-reduced-motion: reduce) {
    .icon-slot :global(svg) { animation: none; }
  }
</style>
