<script>
  import { Archive, ArrowLeft, Pencil, Trash2 } from '@lucide/svelte';
  import { addDays, format } from '../lib/dates.js';
  import { COLORS, amountText, scores, streaks, succeeded, timeline } from '../lib/loop.js';
  import { long } from '../lib/time.js';
  import HabitMark from './HabitMark.svelte';

  let { habit, today, back, edit, archive, remove, set } = $props();

  const days = $derived(timeline(habit, today));
  const score = $derived(scores(habit, days));
  const runs = $derived(streaks(habit, days));
  const percent = (v) => Math.round(v * 100);
  const ago = (n) => score[score.length - 1 - n];
  const change = (n) => {
    if (ago(n) === undefined) return 'unavailable';
    const d = percent(ago(0)) - percent(ago(n));
    return `${d > 0 ? '+' : ''}${d}`;
  };
  const successful = (d) => succeeded(habit, d.value);
  const total = $derived(days.filter(successful).length);
  const recent = $derived(days.slice(-habit.period));
  const atGoal = $derived(recent.filter(successful).length);
  const amount = $derived(recent.reduce((sum, d) => d.value > 0 ? sum + BigInt(d.value) : sum, 0n));
  const scorePeriods = $derived(habit.times < habit.period ? 2 : 1);
  const slot = $derived(habit.slots[today]);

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
  const automatic = $derived(new Set(days.slice(-grid.length).filter((d) => d.auto).map((d) => d.day)));

  function newest(node) {
    node.scrollLeft = node.scrollWidth;
  }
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
  {#if habit.question}<p>{habit.question}</p>{/if}
  <p>
    {#if habit.measured}
      {habit.target ? `Reach at least ${habit.target} ${habit.unit}` : 'Record any amount, including zero'}
    {:else}
      Mark done
    {/if}
    {#if habit.times === habit.period}
      every day.
    {:else}
      on {habit.times === 1 ? '1 day' : `${habit.times} separate days`} in {habit.period} days.
    {/if}
  </p>
  <p class="muted facts">
    <span>{habit.minutes ? `${long(habit.minutes)} · ` : ''}{habit.plan ? 'AI may schedule' : 'AI scheduling off'}</span>
    {#if slot}<span>Today at {slot.start}{slot.minutes ? ` (${long(slot.minutes)})` : ''}</span>{/if}
  </p>

  <div class="card progress">
    <div class="stats">
      <div><strong>{percent(ago(0))}%</strong><span>{habit.measured ? 'Amount score' : 'Score'}</span></div>
      <div><strong>{total}</strong><span>Successful days</span></div>
      <div><strong>{runs.current}</strong><span>Streak</span></div>
    </div>
    {#if habit.measured}
      <p class="facts">
        <span>{habit.period === 1 ? 'Today' : `Last ${habit.period} days`} · {amountText(amount)} {habit.unit} in total</span>
        <span>{atGoal} {atGoal === 1 ? 'day' : 'days'} at goal · aim for {habit.times}</span>
      </p>
      {#if habit.target}
        <p class="muted">Partial amounts help your score. A successful day reaches the target on its own.</p>
      {:else}
        <p class="muted">With no minimum, each entry counts as a success. Even blank days earn full score credit.</p>
      {/if}
      {#if habit.times < habit.period}
        <p class="muted">Reminders pause while you have at least {habit.times === 1 ? '1 successful day' : `${habit.times} successful days`} in the last {habit.period} days.</p>
      {/if}
    {:else if habit.times < habit.period}
      <p class="muted">Once you meet the frequency, blank days in that period extend your streak automatically. Only days you mark done count as successful.</p>
    {/if}
    <p class="muted">{habit.measured || habit.times === habit.period ? 'A streak counts consecutive successful days. ' : ''}Skips leave your score and streak unchanged.</p>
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
    <p class="muted">
      {#if habit.measured && habit.target}
        Each day the score compares {habit.period === 1 ? "that day's amount" : `the total over the last ${scorePeriods * habit.period} days`} with {scorePeriods * habit.target}{habit.unit ? ' ' + habit.unit : ''}.
        {#if habit.times > 1}You can earn full credit with fewer than {habit.times} successful days.{/if}
      {:else if !habit.measured}
        Your score tracks how often you meet your goal.
      {/if}
      Recent days count more.
    </p>
    <p class="muted">Change in percentage points</p>
    <div class="muted facts"><span>30 days · {change(30)}</span><span>365 days · {change(365)}</span></div>
  </div>

  <div class="card">
    <h2>Successful days by month</h2>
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
    <div class="grid" {@attach newest}>
      {#each grid as day (day)}
        <HabitMark {habit} {day} history auto={automatic.has(day)} set={(value) => set(day, value)} />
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
