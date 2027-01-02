<script>
  import { local } from '../lib/zone.js';
  // One measure over time. A gap in the data stays a gap.
  let { label, icon: Icon, points, now, from, to, max, format } = $props();

  const WIDTH = 300;
  const HEIGHT = 80;
  let pointer = $state(null);

  const top = $derived(max ?? Math.ceil(Math.max(1, ...points.map((p) => p.value)) / 10) * 10);
  const x = (time) => ((time - from) / (to - from)) * WIDTH;
  const y = (value) => HEIGHT - (Math.min(value, top) / top) * HEIGHT;

  // Unbroken runs: two samples further apart than this were not measured between.
  const gap = $derived(Math.max(150, ((to - from) / 168) * 2.5));
  const runs = $derived.by(() => {
    const found = [];
    let last = -Infinity;
    for (const p of points) {
      if (p.time - last > gap) found.push([]);
      found.at(-1).push(p);
      last = p.time;
    }
    return found;
  });
  const path = (run) => run.map((p, i) => `${i ? 'L' : 'M'}${x(p.time).toFixed(1)} ${y(p.value).toFixed(1)}`).join('');
  const area = (run) => `${path(run)}L${x(run.at(-1).time).toFixed(1)} ${HEIGHT}L${x(run[0].time).toFixed(1)} ${HEIGHT}Z`;

  // Keep the labels short even on a 12-hour clock. The crosshair gives the
  // full local time. Each label sits directly below its point on the axis.
  const week = $derived(to - from > 86400);
  const ticks = $derived.by(() => {
    const count = week ? 7 : 12;
    const label = new Intl.DateTimeFormat('en-GB', local(week ? { weekday: 'short' } : { hour: '2-digit', minute: '2-digit' }));
    return Array.from({ length: count + 1 }, (_, i) => {
      const part = i / count;
      return { part, text: label.format((from + (to - from) * part) * 1000) };
    });
  });
  const clock = (time) =>
    new Date(time * 1000).toLocaleString(undefined, local({ ...(week && { weekday: 'short' }), hour: '2-digit', minute: '2-digit' }));

  const hover = $derived.by(() => {
    if (pointer === null) return null;
    const time = from + pointer * (to - from);
    return points.reduce((best, p) => {
      const distance = Math.abs(p.time - time);
      return distance <= gap / 2 && (!best || distance < Math.abs(best.time - time)) ? p : best;
    }, null);
  });

  function point(event) {
    const box = event.currentTarget.getBoundingClientRect();
    pointer = (event.clientX - box.left) / box.width;
  }
</script>

<figure class="chart">
  <figcaption>
    <span class="icon"><Icon size={16} />{label}</span>
    <strong>{hover ? format(hover.value) : pointer !== null || now == null ? '—' : format(now)}</strong>
  </figcaption>
  <div class="plot">
    <div class="scale muted"><span>{format(top, true)}</span><span>{format(top / 2, true)}</span><span>{format(0, true)}</span></div>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="canvas" onpointermove={point} onpointerdown={point} onpointerleave={() => (pointer = null)} onpointercancel={() => (pointer = null)}>
      <svg viewBox="0 0 {WIDTH} {HEIGHT}" preserveAspectRatio="none" role="img" aria-label="{label}, {now == null ? 'no current reading' : `latest ${format(now)}`}. History shows averages.">
        {#each [0.5, HEIGHT / 2, HEIGHT - 0.5] as line (line)}<line class="grid" x1="0" x2={WIDTH} y1={line} y2={line} />{/each}
        {#each runs as run, i (i)}
          {#if run.length === 1}
            <circle cx={x(run[0].time)} cy={y(run[0].value)} r="2" fill="var(--accent)" />
          {:else}
            <path class="area" d={area(run)} />
            <path class="line" d={path(run)} />
          {/if}
        {/each}
        {#if hover}<line class="cross" x1={x(hover.time)} x2={x(hover.time)} y1="0" y2={HEIGHT} />{/if}
      </svg>
      {#if !points.length}
        <span class="muted empty">No readings in this range</span>
      {:else if pointer !== null}
        <span class="reading" class:right={pointer < 0.5}>{hover ? `Avg · ${clock(hover.time)}` : 'No reading'}</span>
      {/if}
    </div>
  </div>
  <div class="times muted" class:week>
    {#each ticks as tick, i (i)}
      <span style:left="{tick.part * 100}%">{tick.text}</span>
    {/each}
  </div>
</figure>

<style>
  .plot { margin-right: 0.65rem; }
  .times {
    position: relative;
    container-type: inline-size;
    height: 1.15rem;
    margin: 0.4rem 0.65rem 0 2.25rem;
    font-size: 0.7rem;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .times span {
    position: absolute;
    transform: translateX(-50%);
  }
  .times span::before {
    content: '';
    position: absolute;
    left: 50%;
    top: -0.4rem;
    height: 0.22rem;
    border-left: 1px solid var(--line);
  }
  /* Four divisions in small cards and six in wider ones. */
  .times:not(.week) span:not(:nth-child(3n + 1)) { display: none; }
  @container (min-width: 16.5rem) {
    .times:not(.week) span:nth-child(odd) { display: block; }
    .times:not(.week) span:nth-child(even) { display: none; }
  }
  @container (max-width: 12.5rem) {
    .times.week span:nth-child(even) { display: none; }
  }
  .reading {
    position: absolute;
    top: 0.25rem;
    left: 0.15rem;
    padding: 0.05rem 0.4rem;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: 0.35rem;
    font-size: 0.75rem;
    pointer-events: none;
  }
  .reading.right { left: auto; right: 0.15rem; }
  strong { white-space: nowrap; font-variant-numeric: tabular-nums; }
</style>
