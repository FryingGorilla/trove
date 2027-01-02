<script>
  import { BatteryMedium, Cpu, HardDrive, MemoryStick, Thermometer, TriangleAlert } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import Chart from './Chart.svelte';
  import Waiting from './Waiting.svelte';

  let { refresh } = $props();
  const server = $derived(cache.status);
  let failed = $state(false);
  let hours = $state(cache.status?.hours ?? 24);

  $effect(() => {
    refresh;
    failed = false;
    const range = hours;
    const load = () => api('GET', `status?hours=${range}`).then((s) => (cache.status = { ...s, hours: range }), () => (failed = true));
    load();
    const timer = setInterval(load, 15_000);
    return () => clearInterval(timer);
  });

  const percent = (v, short) => `${Math.round(v)}${short ? '' : '%'}`;
  const degrees = (v, short) => (short ? `${Math.round(v)}°` : `${v.toFixed(1)} °C`);
  const gigabytes = (b) => (b >= 1e9 ? `${(b / 1e9).toFixed(1)} GB` : `${(b / 1e6).toFixed(1)} MB`);
  const since = (s) => (s >= 86400 ? `${Math.floor(s / 86400)} d` : `${Math.floor(s / 3600)} h`);

  const charts = $derived(
    server
      ? [
          { label: 'Processor', icon: Cpu, key: 'cpu', max: 100, format: percent },
          { label: 'Memory', icon: MemoryStick, key: 'memory', max: 100, format: percent },
          { label: 'Hottest sensor', icon: Thermometer, key: 'hottest', max: 100, format: degrees },
          { label: 'Battery', icon: BatteryMedium, key: 'battery', max: 100, format: percent },
          { label: 'Battery heat', icon: Thermometer, key: 'temperature', max: 60, format: degrees },
        ].filter((c) => server.now[c.key] !== null)
      : [],
  );
  const series = (key) => server.history.filter((s) => s[key] !== null).map((s) => ({ time: s.time, value: s[key] }));
</script>

{#if server}
  <h2>Server <span>· up {since(server.uptime)}{server.now.plugged === null ? '' : server.now.plugged ? ' · charging' : ' · on battery'}</span></h2>
  {#each server.warnings as warning (warning)}<p class="error icon" role="alert"><TriangleAlert size={16} />{warning}</p>{/each}
  <div class="segment" role="group" aria-label="Range">
    {#each [[1, 'Hour'], [24, 'Day'], [168, 'Week']] as [value, label] (value)}
      <button aria-pressed={hours === value} onclick={() => (hours = value)}>{label}</button>
    {/each}
  </div>
  <div class="charts">
    {#each charts as chart (chart.key)}
      <Chart {...chart} points={series(chart.key)} now={server.now[chart.key]} from={server.now.time - server.hours * 3600} to={server.now.time} />
    {/each}
    <figure class="chart disk">
      <figcaption><span class="icon"><HardDrive size={16} />Disk</span><strong>{percent(server.now.disk)}</strong><span class="muted when">used</span></figcaption>
      {#if server.space}
        {@const space = server.space}
        {@const used = space.total - space.free}
        <div class="meter" role="img" aria-label="Disk: {percent(server.now.disk)} used">
          <i class="trove" style:width="{(space.data / space.total) * 100}%"></i>
          <i style:width="{(Math.max(0, used - space.data) / space.total) * 100}%"></i>
        </div>
        <p class="legend muted"><span class="trove">Trove {gigabytes(space.data)}</span><span class="other">Other {gigabytes(used - space.data)}</span><span class="rest">Free {gigabytes(space.free)}</span></p>
      {/if}
    </figure>
  </div>
  {#if server.sensors.length}
    <details>
      <summary class="icon"><Thermometer size={17} />All temperatures</summary>
      <ul>
        {#each server.sensors as sensor, i (i)}
          <li class="line"><span class="text">{sensor.name}</span><span class="value">{degrees(sensor.value)}</span></li>
        {/each}
      </ul>
    </details>
  {/if}
{:else}
  <h2>Server</h2>
  <Waiting {failed} rows={11} />
{/if}
