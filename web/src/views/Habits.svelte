<script module>
  // Keep the submitted draft and its result when the tab is remounted.
  let submittedEditor = $state(null);
</script>

<script>
  import { Plus } from '@lucide/svelte';
  import { cache } from '../lib/cache.svelte.js';
  import { addDays, format } from '../lib/dates.js';
  import { COLORS, MAX_TARGET, frequencyText, scores, streaks, timeline, totals } from '../lib/loop.js';
  import HabitDetail from './HabitDetail.svelte';
  import HabitForm from './HabitForm.svelte';
  import HabitMark, { habitFailure, habitNotice, habitRequest, loadHabits, markHabit, savedHabit } from './HabitMark.svelte';

  let { today, refresh } = $props();

  let habits = $derived(cache.habits ?? []);
  let open = $state(null);
  let local = $state(null);
  const editing = $derived(submittedEditor ?? local);
  let saving = $state(false);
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
        const recent = all.slice(-count).reverse();
        return { habit, score: scores(habit, all).at(-1), streak: streaks(habit, all).current, auto: recent[0].auto, recent };
      }),
  );
  const { done, due, skipped } = $derived(totals(rows, today));
  const current = $derived(habits.find((h) => h.id === open));

  $effect(() => {
    refresh;
    loadHabits();
  });

  function create() {
    local = { draft: { request_id: crypto.getRandomValues(new Uint32Array(4)).join('-') } };
  }

  function edit({ id, days, slots, exact, history_revision, ...original }) {
    local = { draft: { id, ...original }, original };
  }

  function close(editor) {
    if (submittedEditor === editor) submittedEditor = null;
    if (local === editor) local = null;
  }

  const matches = (habit, fields) => habit && Object.keys(fields).every((key) => fields[key] === habit[key]);

  // A lost reply can follow a committed creation. Only repeat the POST
  // after a fresh read finds no such request, using the same request ID.
  async function reconcile(editor) {
    if (!(await loadHabits())) {
      editor.problem = 'Could not confirm creation. Save again to check first.';
      return true;
    }
    const found = cache.habits.find((h) => h.request_id === editor.submitted.request_id);
    if (!found) {
      editor.problem = 'The habit was not found. Try saving again.';
      return false;
    }
    if (matches(found, editor.draft)) close(editor);
    else {
      editor.original = editor.submitted;
      editor.submitted = null;
      editor.draft = { ...editor.draft, id: found.id };
      editor.problem = matches(found, editor.original)
        ? 'The original habit was saved. Review your changes and save again to update it.'
        : 'The saved habit changed elsewhere. Cancel and reopen it to see the latest details.';
    }
    return true;
  }

  async function save(form) {
    const editor = editing;
    if (editor.saving) return;
    const { id } = editor.draft;
    const { original, submitted } = editor;
    editor.problem = '';
    form.name = form.name.trim();
    if (form.measured && (!form.target || form.target > MAX_TARGET) && (!original?.measured || original.target !== form.target)) {
      editor.problem = form.target ? `Use a goal of at most ${MAX_TARGET}.` : 'Set a measured goal above zero.';
      return;
    }
    editor.saving = true;
    editor.draft = id ? { id, ...form } : form;
    submittedEditor = editor;
    local = null;
    try {
      if (id) {
        let effect = '';
        if (form.measured !== original.measured) {
          effect = form.measured ? 'A done mark will read as 0.001.' : 'Only an amount of 0.001 will read as done.';
        } else if (form.measured && form.unit !== original.unit) {
          effect = 'Past amounts will use the new unit without conversion.';
        } else if (form.times !== original.times || form.period !== original.period || (form.measured && form.target !== original.target)) {
          effect = 'Scores and streaks may change.';
        }
        if (effect && !(await loadHabits())) {
          editor.problem = 'Could not check the latest history. Try again.';
          return;
        }
        const habit = cache.habits.find((h) => h.id === id);
        if (!matches(habit, original)) {
          editor.problem = 'This habit changed. Cancel and reopen it to see the latest details.';
          return;
        }
        const requireEmptyHistory = !!effect && !Object.keys(habit.days).length;
        if (effect && !requireEmptyHistory && !confirm(`Apply this goal to all past marks? ${effect} To keep the old goal, cancel and archive this habit before starting a new one.`)) return;
        await habitRequest('PATCH', `habits/${id}`, { habit: form, expected: original, require_empty_history: requireEmptyHistory });
        savedHabit(id, form);
      } else {
        if (submitted && (await reconcile(editor))) return;
        editor.submitted ??= form;
        const result = await habitRequest('POST', 'habits', form);
        savedHabit(result.id, form, true);
      }
      close(editor);
    } catch (e) {
      if (!id && (submitted || !e.status || e.status >= 500)) await reconcile(editor);
      else {
        editor.submitted = null;
        editor.problem = e.name === 'AbortError' ? 'Could not confirm the update. Check the latest details.' : e.message;
        if (id) loadHabits();
      }
    } finally {
      editor.saving = false;
    }
  }

  async function archive(habit, remove = false) {
    if (saving || (remove && !confirm(`Delete "${habit.name}" and its history?`))) return;
    const { id, days, slots, exact, ...snapshot } = habit;
    const body = remove ? snapshot : { archived: !habit.archived };
    saving = true;
    try {
      await habitRequest(remove ? 'DELETE' : 'PATCH', `habits/${id}`, body);
      savedHabit(id, remove ? undefined : body);
      open = null;
    } catch (e) {
      habitFailure(`habit/${id}`, e.status === 400 ? e.message : remove ? 'Could not confirm deletion.' : 'Could not confirm the archive change.');
      loadHabits();
    } finally {
      saving = false;
    }
  }
</script>

<div bind:clientWidth={width}>
  {#if editing?.saving}
    <div class="row habit-notice" role="status">Saving habit…</div>
  {:else if editing?.problem}
    <div class="row habit-notice error" role="alert">{editing.problem}</div>
  {:else}
    {@render habitNotice()}
  {/if}
  {#if editing}
    <div inert={editing.saving} aria-busy={!!editing.saving}>
      <HabitForm habit={editing.draft} {save} cancel={() => close(editing)} />
    </div>
  {:else if current}
    <div inert={saving} aria-busy={saving}>
      <HabitDetail
        habit={current}
        {today}
        back={() => (open = null)}
        edit={() => edit(current)}
        archive={() => archive(current)}
        remove={() => archive(current, true)}
        set={(day, value) => markHabit(current.id, day, value)}
      />
    </div>
  {:else}
    <div class="habits" style:--habit-day={measured ? (width > 370 ? '3.5rem' : '3rem') : null}>
      <section class="card summary">
        <div>
          <h2>{archived ? 'Archived' : 'Today'}</h2>
          {#if !archived && rows.length}
            <p><strong>{done}</strong> of {due} done{skipped ? ` · ${skipped} skipped` : ''}</p>
          {/if}
        </div>
        <button class="primary" onclick={create}><Plus size={16} />Habit</button>
        {#if !archived && due}
          <div class="meter" role="meter" aria-label="Done today" aria-valuemin="0" aria-valuemax={due} aria-valuenow={done}><i style:width="{(done / due) * 100}%"></i></div>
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
          {#each rows as { habit, score, streak, recent } (habit.id)}
            <div class="habitrow" style:--habit={COLORS[habit.color]}>
              <button class="name" onclick={() => (open = habit.id)}>
                <svg viewBox="0 0 36 36" class="ring" aria-label="{habit.measured ? 'Amount score' : 'Score'} {Math.round(score * 100)}%">
                  <circle cx="18" cy="18" r="15" />
                  <circle cx="18" cy="18" r="15" pathLength="100" stroke-dasharray="{score * 100} 100" />
                  <circle class="dot" cx="18" cy="18" r="8" />
                </svg>
                <span>{habit.name}<small>{frequencyText(habit)}{streak > 1 ? ` · ${streak} in a row` : ''}</small></span>
              </button>
              {#each days as day, i (day)}
                <span class={['day', { today: day === today }]} data-day={day}><HabitMark {habit} {day} auto={recent[i]?.auto} set={(value) => markHabit(habit.id, day, value)} /></span>
              {/each}
            </div>
          {/each}
        </section>
        <p class="muted hint">Tap a day to enter an amount or cycle through done, skipped and clear. A circled check means the frequency is met. Tap a name for history.</p>
      {:else if cache.habits}
        <p class="muted">{archived ? 'Nothing archived.' : 'No habits yet.'}</p>
      {/if}
    </div>
    {#if habits.some((h) => h.archived) || archived}
      <button class="quiet" onclick={() => (archived = !archived)}>{archived ? 'Back to current habits' : 'Show archived'}</button>
    {/if}
  {/if}
</div>
