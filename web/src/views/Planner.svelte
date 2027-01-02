<script>
  import { api } from '../lib/api.svelte.js';
  import { cache, loadGoogle } from '../lib/cache.svelte.js';
  import { long, minute } from '../lib/time.js';
  import Waiting from './Waiting.svelte';

  // How you like your days, and your own standing instructions.
  let { refresh } = $props();

  // A copy to type into; the cache holds what the server last said.
  let settings = $state(cache.planner && { ...cache.planner });
  let saved = $state(false);
  let failed = $state(false);

  $effect(() => {
    refresh;
    failed = false;
    api('GET', 'planner').then((s) => (settings = { ...(cache.planner = s) }), () => (failed = true));
    loadGoogle();
  });

  const asleep = $derived(settings ? (minute(settings.wake) - minute(settings.sleep) + 1440) % 1440 : 0);

  async function save() {
    await api('PUT', 'planner', { ...settings, gap: +settings.gap, length: +settings.length });
    cache.planner = { ...settings };
    saved = true;
    setTimeout(() => (saved = false), 1500);
  }
</script>

{#if settings}
  <h2>Your days {#if saved}<span role="status">· saved</span>{/if}</h2>
  <form class="sheet" onchange={save} onsubmit={(e) => e.preventDefault()}>
    <div class="fields">
      <label>Wake up<input type="time" bind:value={settings.wake} required /></label>
      <label>Go to sleep<input type="time" bind:value={settings.sleep} required /></label>
      <label>Focus from<input type="time" bind:value={settings.focus_from} required /></label>
      <label>Focus until<input type="time" bind:value={settings.focus_to} required /></label>
      <label>Break between (min)<input type="number" min="0" max="120" bind:value={settings.gap} /></label>
      <label>Usual task (min)<input type="number" min="5" max="480" bind:value={settings.length} /></label>
    </div>
    <p class="muted">{long(asleep)} of sleep a night.</p>
    <h2>Your instructions</h2>
    <label>For planning<textarea rows="3" bind:value={settings.rules} placeholder="Nothing after 21:00 on weekdays."></textarea></label>
    <label>For chat<textarea rows="3" bind:value={settings.chat_rules} placeholder="Answer briefly, in English."></textarea></label>
    <label class="inline"><input type="checkbox" bind:checked={settings.copy_tasks} />Copy timed tasks to Google Calendar</label>
  </form>
  {#if cache.google}<p class="muted">Google Calendar is {cache.google.connected ? "connected" : "set up under General"}.</p>{/if}
{:else}
  <h2>Your days</h2>
  <Waiting {failed} rows={12} />
{/if}
