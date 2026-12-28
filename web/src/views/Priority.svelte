<script>
  import { Flag } from '@lucide/svelte';

  let { value, onchange } = $props();

  const levels = [['None', 0], ['Low', 1], ['Medium', 2], ['High', 3]];
</script>

<div class="segment priority" role="group" aria-label="Priority">
  {#each levels as [name, level] (level)}
    <button type="button" class="pri{level}" aria-pressed={value === level} onclick={() => onchange(level)}>
      {#if level}<Flag size={14} fill="currentColor" />{/if}{name}
    </button>
  {/each}
</div>

<style>
  .priority {
    display: flex;
    width: 100%;
  }
  .priority button {
    flex: 1;
    min-width: 0;
    padding-inline: 0.3rem;
  }
  .priority button :global(svg) {
    color: var(--pri);
    flex: none;
  }
</style>
