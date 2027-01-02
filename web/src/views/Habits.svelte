<script>
  import { Plus } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import { addDays, format } from '../lib/dates.js';
  import { COLORS, SKIP, frequencyText, scores, streaks, succeeded, timeline } from '../lib/loop.js';
  import HabitDetail from './HabitDetail.svelte';
  import HabitForm from './HabitForm.svelte';
  import HabitMark from './HabitMark.svelte';

  let { today, refresh } = $props();

  let habits = $derived(cache.habits ?? []);
  let open = $state(null);
  // A habit being edited, {} for a new one.
  let editing = $state(null);
  let archived = $state(false);
  let width = $state(360);

  // Newest first, as in Loop; more columns on a wider screen.
  const measured = $derived(habits.some((habit) => habit.archived === archived && habit.measured));
  const count = $derived.by(() => {
    // Five-digit step counts need room between neighbouring measurements.
    if (width >= (measured ? 1600 : 1220)) return 21;
    if (width >= (measured ? 1080 : 930)) return 14;
    if (width >= (measured ? 780 : 700)) return 10;
    return width > 480 ? 6 : width > 320 ? 4 : 3;
  });
  const days = $derived(Array.from({ length: count }, (_, i) => addDays(today, -i)));
  $effect.pre(() => {
    const visible = days;
    const cell = document.activeElement?.closest('.habits [data-day]');
    if (cell && !visible.includes(cell.dataset.day)) {
      cell.closest('.habitrow').querySelector('button.name')?.focus();
    }
  });
  const rows = $derived(
    habits
      .filter((h) => h.archived === archived)
      .map((habit) => {
        const all = timeline(habit, today);
        return { habit, score: scores(habit, all).at(-1), streak: streaks(habit, all).current, auto: new Set(all.filter((d) => d.auto).map((d) => d.day)) };
      }),
  );
  // Today at a glance. A skipped habit is not asked for.
  const due = $derived(rows.filter((r) => r.habit.days[today] !== SKIP));
  const done = $derived(due.filter((r) => succeeded(r.habit, r.habit.days[today]) || r.auto.has(today)).length);
  const current = $derived(habits.find((h) => h.id === open));

  async function load() {
    cache.habits = await api('GET', 'habits');
  }

  $effect(() => {
    refresh;
    load();
  });

  async function set(habit, day, value) {
    await api('PUT', `habits/${habit.id}/days/${day}`, { value });
    await load();
  }

  async function save(form) {
    if (editing.id) await api('PATCH', `habits/${editing.id}`, form);
    else await api('POST', 'habits', form);
    editing = null;
    await load();
  }

  async function archive(habit) {
    const { id, days: _, slots: __, ...fields } = habit;
    await api('PATCH', `habits/${id}`, { ...fields, archived: !habit.archived });
    open = null;
    await load();
  }

  async function remove(habit) {
    if (!confirm(`Delete "${habit.name}" and its history?`)) return;
    await api('DELETE', `habits/${habit.id}`);
    open = null;
    await load();
  }
</script>

<div bind:clientWidth={width}>
  {#if editing}
    <HabitForm habit={editing} {save} cancel={() => (editing = null)} />
  {:else if current}
    <HabitDetail
      habit={current}
      {today}
      back={() => (open = null)}
      edit={() => (editing = current)}
      archive={() => archive(current)}
      remove={() => remove(current)}
      set={(day, value) => set(current, day, value)}
    />
  {:else}
    <div class="habits" style:--habit-day={measured ? (width > 370 ? '3.5rem' : '3rem') : null}>
      <section class="card summary">
        <div>
          <h2>{archived ? 'Archived' : 'Today'}</h2>
          {#if !archived && due.length}
            <p><strong>{done}</strong> of {due.length} done</p>
          {/if}
        </div>
        <button class="primary" onclick={() => (editing = {})}><Plus size={16} />Habit</button>
        {#if !archived && due.length}
          <div class="meter" role="meter" aria-label="Done today" aria-valuemin="0" aria-valuemax={due.length} aria-valuenow={done}><i style:width="{(done / due.length) * 100}%"></i></div>
        {/if}
      </section>
      {#if rows.length}
        <section class="card list">
          <div class="habitrow head">
            <span class="name"></span>
            {#each days as day (day)}
              <span class={['day', { today: day === today }]}>{format(day, { weekday: 'short' })}<b>{+day.slice(8)}</b></span>
            {/each}
          </div>
          {#each rows as { habit, score, streak, auto } (habit.id)}
            <div class="habitrow" style:--habit={COLORS[habit.color]}>
              <button class="name" onclick={() => (open = habit.id)}>
                <svg viewBox="0 0 36 36" class="ring" aria-label="Score {Math.round(score * 100)}%">
                  <circle cx="18" cy="18" r="15" />
                  <circle cx="18" cy="18" r="15" pathLength="100" stroke-dasharray="{score * 100} 100" />
                </svg>
                <span>{habit.name}<small>{frequencyText(habit)}{streak > 1 ? ` · ${streak} in a row` : ''}</small></span>
              </button>
              {#each days as day (day)}
                <span class={['day', { today: day === today }]} data-day={day}><HabitMark {habit} {day} auto={auto.has(day)} set={(value) => set(habit, day, value)} /></span>
              {/each}
            </div>
          {/each}
        </section>
        <p class="muted hint">Tap a day: done, skipped, clear. Tap a name for its history.</p>
      {:else if cache.habits}
        <p class="muted">{archived ? 'Nothing archived.' : 'No habits yet.'}</p>
      {/if}
    </div>
    {#if habits.some((h) => h.archived) || archived}
      <button class="quiet" onclick={() => (archived = !archived)}>{archived ? 'Back to current habits' : 'Show archived'}</button>
    {/if}
  {/if}
</div>
