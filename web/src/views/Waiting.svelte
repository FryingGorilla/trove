<script module>
  // Vault and backup details must be fetched anew. Remember just the space
  // they occupied, not their contents or anything opened by hand later.
  const sizes = new Map();

  function reserve(node, name) {
    if (!name) return;
    const card = node.closest('.card');
    const before = sizes.get(name);
    if (before?.width === card.getBoundingClientRect().width) {
      node.style.height = '0';
      node.style.height = `${Math.max(32, before.height - card.getBoundingClientRect().height)}px`;
    }
  }

  export function remember(name, arrived) {
    return (heading) => {
      if (!arrived) return;
      const frame = requestAnimationFrame(() => {
        const { width, height } = heading.closest('.card').getBoundingClientRect();
        sizes.set(name, { width, height });
      });
      return () => cancelAnimationFrame(frame);
    };
  }
</script>

<script>
  import Loading from './Loading.svelte';

  let { failed = false, text = 'Loading…', inline = false, rows, spinner, space } = $props();
</script>

{#if failed}
  <span class="muted" role="status">Could not load.</span>
{:else if inline}
  <span class="muted asking" role="status">{text}</span>
{:else}
  <div class="asking" {@attach (node) => reserve(node, space)}>
    <Loading label={text} {rows} {spinner} />
  </div>
{/if}

<style>
  /* Leave room immediately. Only show a placeholder if the wait is noticeable. */
  .asking { animation: waiting 0s 0.18s backwards; }
  div.asking { overflow: hidden; }
  @keyframes waiting { from { visibility: hidden; } }
</style>
