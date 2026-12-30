<script>
  import { local } from '../lib/zone.js';
  // One measure over time. A gap in the data stays a gap.
  let { label, icon: Icon, points, now, from, to, max, format } = $props();

  const WIDTH = 300;
  const HEIGHT = 80;
  let hover = $state(null);

  const top = $derived(max ?? Math.ceil(Math.max(1, ...points.map((p) => p.value)) / 10) * 10);
  const x = (time) => ((time - from) / (to - from)) * WIDTH;
  const y = (value) => HEIGHT - (Math.min(value, top) / top) * HEIGHT;

  // Unbroken runs: two samples further apart than this were not measured between.
  const runs = $derived.by(() => {
    const gap = Math.max(150, ((to - from) / 168) * 2.5);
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

  const clock = (time) =>
    new Date(time * 1000).toLocaleString(undefined, local(to - from > 90_000 ? { weekday: 'short', hour: '2-digit', minute: '2-digit' } : { hour: '2-digit', minute: '2-digit' }));

  function point(event) {
    const box = event.currentTarget.getBoundingClientRect();
    const time = from + ((event.clientX - box.left) / box.width) * (to - from);
    hover = points.reduce((best, p) => (!best || Math.abs(p.time - time) < Math.abs(best.time - time) ? p : best), null);
  }
</script>

<figure class="chart">
  <figcaption>
    <span class="icon"><Icon size={16} />{label}</span>
    <strong>{format(hover ? hover.value : now)}</strong>
    <span class="muted when">{hover ? clock(hover.time) : 'now'}</span>
  </figcaption>
  <div class="plot">
    <div class="scale muted"><span>{format(top, true)}</span><span>{format(top / 2, true)}</span><span>{format(0, true)}</span></div>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="canvas" onpointermove={point} onpointerdown={point} onpointerleave={() => (hover = null)}>
      <svg viewBox="0 0 {WIDTH} {HEIGHT}" preserveAspectRatio="none" role="img" aria-label="{label}, now {format(now)}">
        {#each [0.5, HEIGHT / 2, HEIGHT - 0.5] as line (line)}<line class="grid" x1="0" x2={WIDTH} y1={line} y2={line} />{/each}
        {#each runs as run, i (i)}
          <path class="area" d={area(run)} />
          <path class="line" d={path(run)} />
        {/each}
        {#if hover}<line class="cross" x1={x(hover.time)} x2={x(hover.time)} y1="0" y2={HEIGHT} />{/if}
      </svg>
      {#if points.length < 2}<span class="muted empty">Collecting data…</span>{/if}
    </div>
  </div>
  <div class="times muted"><span>{clock(from)}</span><span>{clock((from + to) / 2)}</span><span>{clock(to)}</span></div>
</figure>
