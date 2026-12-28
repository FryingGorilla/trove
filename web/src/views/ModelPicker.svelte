<script>
  import { chat, loadModels } from '../lib/chat.svelte.js';

  // Picks a model for one job; `set` gets { provider, model, effort }.
  let { value, set, label = 'Model', none = 'None' } = $props();

  $effect(() => {
    loadModels().catch(() => {});
  });

  const key = $derived(value?.model ? `${value.provider}:${value.model}` : '');
  const current = $derived(chat.models.find((m) => `${m.provider}:${m.model}` === key));

  function pick(picked) {
    const [provider, ...rest] = picked.split(':');
    set({ provider: picked ? provider : '', model: rest.join(':'), effort: '' });
  }
</script>

<div class="picker">
  <label class="field">{label}
    <select value={key} onchange={(e) => pick(e.currentTarget.value)}>
      <option value="">{none}</option>
      {#if key && !current}<option value={key}>{value.model}</option>{/if}
      {#each chat.models as m (`${m.provider}:${m.model}`)}
        <option value="{m.provider}:{m.model}">{m.name}{m.provider.startsWith('local') ? ' · your computer' : ''}</option>
      {/each}
    </select>
  </label>
  {#if current?.efforts.length}
    <label class="field">Thinking
      <select value={value.effort} onchange={(e) => set({ ...value, effort: e.currentTarget.value })}>
        <option value="">auto</option>
        {#each current.efforts as effort (effort)}<option value={effort}>{effort}</option>{/each}
      </select>
    </label>
  {/if}
</div>

<style>
  .picker {
    display: grid;
    grid-template-columns: minmax(0, 2fr) minmax(0, 1fr);
    gap: 0.6rem;
  }
  .picker > :only-child {
    grid-column: 1 / -1;
  }
</style>
