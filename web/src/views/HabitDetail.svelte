<script>
  import { Archive, ArrowLeft, Pencil, Trash2 } from '@lucide/svelte';
  import { addDays, format } from '../lib/dates.js';
  import { COLORS, SKIP, frequencyText, scores, streaks, succeeded, timeline } from '../lib/loop.js';

  let { habit, today, back, edit, archive, remove, set } = $props();

  const days = $derived(timeline(habit, today));
  const score = $derived(scores(habit, days));
  const runs = $derived(streaks(habit, days));
  const percent = (v) => Math.round(v * 100);
  const ago = (n) => score[score.length - 1 - n] ?? 0;
  const change = (n) => {
    const d = percent(ago(0)) - percent(ago(n));
    return `${d > 0 ? '+' : ''}${d}%`;
  };
  const total = $derived(days.filter((d) => succeeded(habit, d.value)).length);

  // Score at the end of each of the last 26 weeks.
  const curve = $derived(
    Array.from({ length: 26 }, (_, i) => (25 - i) * 7)
      .filter((n) => n < score.length)
      .map((n) => ({ day: days[days.length - 1 - n].day, value: ago(n) })),
  );

  const monthly = $derived.by(() => {
    const counts = new Map();
    for (let i = 11; i >= 0; i--) {
      const d = new Date(+today.slice(0, 4), +today.slice(5, 7) - 1 - i, 1, 12);
      counts.set(`${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}`, 0);
    }
    for (const d of days) {
      const month = d.day.slice(0, 7);
      if (counts.has(month) && succeeded(habit, d.value)) counts.set(month, counts.get(month) + 1);
    }
    return [...counts];
  });
  const most = $derived(Math.max(1, ...monthly.map((m) => m[1])));

  // Twenty weeks, a column each, Monday on top.
  const grid = $derived.by(() => {
    const weekday = (new Date(`${today}T12:00`).getDay() + 6) % 7;
    const start = addDays(today, -weekday - 19 * 7);
    return Array.from({ length: 19 * 7 + weekday + 1 }, (_, i) => addDays(start, i));
  });
  const automatic = $derived(new Set(days.filter((d) => d.auto).map((d) => d.day)));
</script>

<div class="detail" style:--habit={COLORS[habit.color]}>
  <div class="row actions">
    <button onclick={back}><ArrowLeft size={16} />Back</button>
    <span class="spacer"></span>
    <button onclick={edit}><Pencil size={16} />Edit</button>
    <button class="square" onclick={archive} aria-label={habit.archived ? 'Unarchive' : 'Archive'} title={habit.archived ? 'Unarchive' : 'Archive'}><Archive size={16} /></button>
    <button class="square danger" onclick={remove} aria-label="Delete" title="Delete"><Trash2 size={16} /></button>
  </div>
  <h1>{habit.name}</h1>
  <p class="muted">{habit.question}{habit.question ? ' · ' : ''}{frequencyText(habit)}{habit.measured ? ` · at least ${habit.target} ${habit.unit}` : ''}</p>

  <div class="card stats">
    <div><strong>{percent(ago(0))}%</strong><span>Score</span></div>
    <div><strong>{change(30)}</strong><span>Month</span></div>
    <div><strong>{change(365)}</strong><span>Year</span></div>
    <div><strong>{total}</strong><span>Total</span></div>
    <div><strong>{runs.current}</strong><span>Streak</span></div>
  </div>

  <div class="card">
    <h2>Score, by week</h2>
    <svg viewBox="0 0 260 80" preserveAspectRatio="none" role="img" aria-label="Score over the last {curve.length} weeks">
      {#each [1, 40, 79] as y (y)}<line x1="0" x2="260" y1={y} y2={y} />{/each}
      <polyline points={curve.map((p, i) => `${260 - (curve.length - 1 - i) * 10},${80 - p.value * 78}`).join(' ')} />
      {#each curve as p, i (p.day)}
        <circle cx={260 - (curve.length - 1 - i) * 10} cy={80 - p.value * 78} r="4"><title>{format(p.day, { day: 'numeric', month: 'short' })}: {percent(p.value)}%</title></circle>
      {/each}
    </svg>
    <div class="ends muted"><span>0 – 100%</span><span>this week</span></div>
  </div>

  <div class="card">
    <h2>History</h2>
    <div class="bars">
      {#each monthly as [month, count] (month)}
        <div title="{format(`${month}-01`, { month: 'long', year: 'numeric' })}: {count}">
          <small>{count || ''}</small>
          <i style:height="{(count / most) * 4}rem"></i>
          <small class="muted">{format(`${month}-01`, { month: 'narrow' })}</small>
        </div>
      {/each}
    </div>
  </div>

  <div class="card">
    <h2>Calendar <span class="muted">· tap to change</span></h2>
    <div class="grid">
      {#each grid as day (day)}
        {@const value = habit.days[day]}
        <button
          class={{ on: succeeded(habit, value), auto: automatic.has(day), skip: value === SKIP }}
          aria-label="{day}{succeeded(habit, value) ? ', done' : ''}"
          title={day}
          onclick={() => !habit.measured && set(day, value === 1 ? SKIP : value === SKIP ? null : 1)}
        >{+day.slice(8)}</button>
      {/each}
    </div>
  </div>

  <div class="card">
    <h2>Best streaks</h2>
    {#each runs.best as run (run.from)}
      <div class="streak">
        <span class="muted">{format(run.from, { day: 'numeric', month: 'short' })}</span>
        <div><b style:width="{(run.length / runs.best[0].length) * 100}%">{run.length}</b></div>
        <span class="muted">{format(run.to, { day: 'numeric', month: 'short' })}</span>
      </div>
    {:else}
      <p class="muted">None yet.</p>
    {/each}
  </div>
</div>
