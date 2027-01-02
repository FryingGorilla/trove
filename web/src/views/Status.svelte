<script module>
  let selectedHours = 24;
  const ranges = [[1, 'Hour'], [24, 'Day'], [168, 'Week']];
</script>

<script>
  import { BatteryMedium, Cpu, HardDrive, MemoryStick, Thermometer, TriangleAlert } from '@lucide/svelte';
  import { request } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import Chart from './Chart.svelte';
  import Waiting from './Waiting.svelte';

  const server = $derived(cache.status);
  let failed = $state(false);
  let hours = $state(selectedHours);
  let retry = $state(0);

  // A shorter range can have no samples from a sensor we just displayed.
  // Leave its card in place and show the gap until readings resume.
  const readings = (s) => s ? Object.keys(s.now).filter((key) => s.now[key] != null || s.history.some((p) => p[key] != null)) : [];
  const seen = new Set(readings(cache.status));

  $effect(() => {
    retry;
    const range = hours;
    failed = false;
    let active;
    let timer;

    function stop() {
      clearTimeout(timer);
      active?.abort();
      active = null;
    }

    async function load() {
      stop();
      if (document.hidden) return;
      const current = (active = new AbortController());
      const timeout = setTimeout(() => current.abort(), 25_000);
      try {
        const answer = await request('GET', `status?hours=${range}`, undefined, current.signal);
        const found = await answer.json();
        if (active === current && hours === range) {
          for (const key of readings(found)) seen.add(key);
          cache.status = { ...found, hours: range };
          failed = false;
        }
      } catch {
        if (active === current && hours === range) failed = true;
      } finally {
        clearTimeout(timeout);
        if (active === current) {
          active = null;
          if (!document.hidden) timer = setTimeout(load, 15_000);
        }
      }
    }

    load();
    document.addEventListener('visibilitychange', load);
    window.addEventListener('online', load);
    return () => {
      stop();
      document.removeEventListener('visibilitychange', load);
      window.removeEventListener('online', load);
    };
  });

  const select = (value) => { hours = selectedHours = value; };
  const rangeLabel = (hours) => ranges.find(([value]) => value === hours)?.[1];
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
        ].filter((c) => seen.has(c.key) || server.now[c.key] != null || server.history.some((s) => s[c.key] != null))
      : [],
  );
  const series = (key) => server.history.filter((s) => s[key] != null).map((s) => ({ time: s.time, value: s[key] }));
</script>

{#if server}
  <h2>Server <span>· up {since(server.uptime)}{server.now.plugged == null ? '' : server.now.plugged ? ' · plugged in' : ' · unplugged'}</span></h2>
  {#each server.warnings as warning (warning)}<p class="error icon" role="alert"><TriangleAlert size={16} />{warning}</p>{/each}
  <div class="segment" role="group" aria-label="Range">
    {#each ranges as [value, label] (value)}
      <button aria-pressed={server.hours === value} aria-busy={!failed && hours === value && server.hours !== hours} onclick={() => select(value)}>{label}</button>
    {/each}
  </div>
  {#if failed}
    <div class="row"><span class="muted" role="status">Could not refresh. Still showing the last {rangeLabel(server.hours).toLowerCase()}.</span><button type="button" class="small" onclick={() => retry++}>Retry</button></div>
  {/if}
  <div class="charts" aria-busy={!failed && server.hours !== hours}>
    {#if !failed && server.hours !== hours}
      <div class="progress"><Waiting inline text="{rangeLabel(server.hours)} shown · Loading {rangeLabel(hours).toLowerCase()}…" /></div>
    {/if}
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
  <div style:min-height="calc(11 * (var(--control) + 0.75rem))">
    <Waiting {failed} rows={11} />
    {#if failed}<button type="button" class="small" onclick={() => retry++}>Retry</button>{/if}
  </div>
{/if}

<style>
  .charts { position: relative; }
  .progress {
    position: absolute;
    z-index: 1;
    top: 3rem;
    left: 50%;
    transform: translateX(-50%);
    pointer-events: none;
  }
  .progress :global(.asking) {
    display: block;
    padding: 0.35rem 0.75rem;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    white-space: nowrap;
  }
</style>
