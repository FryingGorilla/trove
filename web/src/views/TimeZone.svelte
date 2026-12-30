<script>
  // Asked only of a browser that hides the time zone, when none is kept yet.
  import { api } from '../lib/api.svelte.js';
  import { hidden, keep, unknown } from '../lib/zone.js';

  const zones = Intl.supportedValuesOf('timeZone');
  let ask = $state(false);

  $effect(() => {
    if (!hidden) return;
    api('GET', 'planner').then((planner) => {
      keep(planner.zone);
      ask = unknown();
    }, () => {});
  });

  async function choose(event) {
    const zone = event.currentTarget.value;
    if (!zone) return;
    const planner = await api('GET', 'planner');
    await api('PUT', 'planner', { ...planner, zone });
    keep(zone);
    location.reload();
  }
</script>

{#if ask}
  <div class="card">
    <p>This browser hides your time zone, so times would be in UTC. Which one is yours?</p>
    <select aria-label="Time zone" onchange={choose}>
      <option value="">Choose…</option>
      {#each zones as zone (zone)}<option value={zone}>{zone}</option>{/each}
    </select>
  </div>
{/if}
