<script module>
  import { SvelteMap } from 'svelte/reactivity';
  import { request, status } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import { reading } from '../lib/loop.js';

  // The tabs share one list. A reply started before a later refresh is stale,
  // even when the page that asked for it is no longer open.
  let latest = 0;
  let latestRead;
  let saved = false;
  let warning = $state('');
  const failures = new SvelteMap();
  let measuring = $state(0);
  const marks = new SvelteMap();
  const moves = new Map();
  const find = (id) => cache.habits?.find((h) => h.id === id);

  export function habitFailure(key, message) {
    saved = false;
    warning = '';
    failures.set(key, message);
  }

  function publish(rows) {
    cache.habits = rows;
    if (cache.calendar) cache.calendar.habits = cache.habits;
  }

  // An interrupted response may follow a committed write. Bound the wait
  // and let the next read settle the outcome, without repeating the write.
  export async function habitRequest(method, path, body) {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 20000);
    try {
      const response = await request(method, path, body, controller.signal);
      if (response.status !== 204) return await response.json();
    } catch (e) {
      // These errors are shown with the relevant habit or open editor.
      if (status.error === e.message) status.error = '';
      throw e;
    } finally {
      clearTimeout(timer);
    }
  }

  // Apply acknowledged changes immediately so the next action uses the
  // saved fields, even if the following read fails.
  export function savedHabit(id, fields, created = false) {
    const rows = cache.habits ?? [];
    failures.delete(`habit/${id}`);
    if (!fields) publish(rows.filter((h) => h.id !== id));
    else {
      const habit = find(id);
      if (habit && (!created || habit.request_id === fields.request_id)) Object.assign(habit, fields);
      else if (created) publish([...rows.filter((h) => h.id !== id), { id, ...fields, days: {}, slots: {} }]);
    }
    loadHabits(true);
  }

  export async function loadHabits(afterWrite = false) {
    let read = latestRead = fetchHabits(afterWrite);
    let ok = await read;
    while (read !== latestRead) {
      read = latestRead;
      ok = await read;
    }
    return ok;
  }

  async function fetchHabits(afterWrite) {
    const ticket = ++latest;
    if (afterWrite) saved = true;
    try {
      const found = await habitRequest('GET', 'habits');
      if (ticket !== latest) return false;
      for (const { id, day, slot } of moves.values()) place(found.find((h) => h.id === id), day, slot);
      publish(found);
      saved = false;
      warning = '';
      return true;
    } catch {
      if (ticket === latest) warning = saved ? 'Saved. The habit list may be out of date.' : 'Could not refresh habits.';
      return false;
    }
  }

  function place(habit, day, slot) {
    if (!habit) return;
    if (slot?.start) habit.slots[day] = slot;
    else delete habit.slots[day];
  }

  // Keep the latest drag visible through any tab's refresh. A second edit
  // of the same slot waits for the first, so duration and start stay together.
  export async function scheduleHabit(id, day, slot) {
    const key = `${id}/${day}`;
    const habit = find(id);
    if (!habit) return;
    const before = moves.get(key)?.work ?? Promise.resolve(habit.slots[day]);
    place(habit, day, slot);
    const work = before.then(async (previous) => {
      try {
        await habitRequest('PUT', `habits/${id}/slots/${day}`, slot);
        failures.delete(`slot/${key}`);
        return slot;
      } catch {
        habitFailure(`slot/${key}`, 'Could not confirm the habit time.');
        return previous;
      }
    });
    moves.set(key, { id, day, slot, work });
    const result = await work;
    if (moves.get(key)?.work !== work) return;
    moves.delete(key);
    place(find(id), day, result);
    loadHabits(result === slot);
  }

  function expected(habit, day) {
    const { measured, unit, target, times, period } = habit;
    const value = reading(habit, day);
    return { measured, unit, target, times, period, value: value == null ? null : String(value) };
  }

  function unchanged(habit, day, old) {
    const now = expected(habit, day);
    return Object.keys(old).every((key) => old[key] === now[key]);
  }

  // A refresh may already show the saved value while its reply is still
  // pending. Until then don't issue a second tap with the same expectation.
  function waiting(habit, day) {
    const pending = marks.get(`${habit.id}/${day}`);
    return pending && unchanged(habit, day, pending.old);
  }

  export async function markHabit(id, day, value) {
    const key = `${id}/${day}`;
    const source = find(id);
    if (!source) return loadHabits();
    if (waiting(source, day)) return;
    const old = expected(source, day);
    const work = habitRequest('PUT', `habits/${id}/days/${day}`, { value, expected: old });
    marks.set(key, { work, old });
    if (old.measured) measuring++;
    try {
      await work;
      if (marks.get(key)?.work !== work) return;
      failures.delete(key);
      const habit = find(id);
      if (habit && habit.request_id === source.request_id && unchanged(habit, day, old)) {
        delete habit.exact?.[day];
        if (value === null) delete habit.days[day];
        else habit.days[day] = value;
      }
      loadHabits(true);
    } catch (e) {
      if (marks.get(key)?.work !== work) return;
      const message = e.status === 400 ? e.message : 'Could not confirm the entry. Refresh habits before trying again.';
      habitFailure(key, `${source.name}, ${day} · ${message}`);
      loadHabits();
      if (old.measured) throw new Error(message);
    } finally {
      if (old.measured) measuring--;
      if (marks.get(key)?.work === work) marks.delete(key);
    }
  }

  export { habitNotice };
</script>

<script>
  import { Check, CircleCheck, SkipForward, X } from '@lucide/svelte';
  import { SKIP, amountText, measurement, succeeded } from '../lib/loop.js';

  let { habit, day, auto = false, set, label, history = false } = $props();
  const value = $derived(reading(habit, day));
  const on = $derived(succeeded(habit, value));
  const skip = $derived(value === SKIP);
  const measured = $derived(habit.measured && value !== undefined && !skip);
  const state = $derived.by(() => {
    if (skip) return 'skipped';
    if (measured) return `${amountText(value)}${habit.unit ? ' ' + habit.unit : ''}, ${on ? 'target met' : 'below target'}${auto ? ', frequency met' : ''}`;
    if (auto) return 'automatic, frequency met';
    return on ? 'done' : 'not done';
  });
  const description = $derived(`${habit.name}, ${day}, ${state}`);

  let draft = $state(null);
  const conflict = $derived(draft && !unchanged(habit, day, draft.original));
  let error = $state('');
  let saving = $state(false);
  // Keep the button focusable for keyboard users and dialog focus return.
  const busy = $derived(saving || !!waiting(habit, day));
  let dialog;

  function tap() {
    if (busy) return;
    if (!habit.measured) return set(value === 1 ? SKIP : skip ? null : 1);
    error = '';
    draft = { day, amount: measured ? amountText(value) : '', original: expected(habit, day) };
  }

  // Home and Calendar can reuse the button for a new day after midnight.
  $effect(() => {
    if (draft && draft.day !== day) dismiss();
  });

  function show(node) {
    dialog = node;
    node.showModal();
    node.querySelector('input').select();
  }

  function dismiss() {
    // The browser's close event may arrive after the next tap.
    dialog?.close();
    draft = null;
  }

  function cancel(event) {
    event.preventDefault();
    dismiss();
  }

  async function record(next) {
    if (saving || draft?.day !== day || conflict) return;
    if (next === undefined) {
      error = Number(draft.amount.replace(',', '.')) > Number.MAX_SAFE_INTEGER / 1000
        ? `Enter an amount up to ${amountText(Number.MAX_SAFE_INTEGER)}.`
        : 'Enter zero or more, with up to three decimal places. Leave out the unit.';
      return;
    }
    saving = true;
    try {
      await set(next);
      if (draft) dismiss();
    } catch (e) {
      error = e.message;
    } finally {
      saving = false;
    }
  }
</script>

{#snippet habitNotice()}
  {#if measuring}
    <div class="habit-notice" role="status">Saving measurement…</div>
  {:else if failures.size || warning}
    <div class="row habit-notice" role="alert">
      {#each failures as [key, message] (key)}
        <span>{message}</span>
      {:else}
        {warning}
      {/each}
      <button class="small" onclick={async () => { if (await loadHabits()) failures.clear(); }}>Refresh habits</button>
    </div>
  {/if}
{/snippet}

<button
  type="button"
  class={{ mark: !history, on, auto, skip, partial: measured && !on }}
  onclick={tap}
  aria-disabled={busy}
  aria-busy={busy}
  aria-label={busy ? `${description}, saving` : description}
  title={description}
>
  {#if label}<small>{label}</small>{/if}
  {#if busy}…
  {:else if history}{+day.slice(8)}
  {:else if skip}<SkipForward size={16} />
  {:else if measured}<b>{amountText(value)}</b>
  {:else if auto}<CircleCheck size={17} />
  {:else if on}<Check size={18} strokeWidth={3} />
  {:else}<X size={16} />{/if}
</button>

{#if draft}
  <dialog class="measurement" aria-label="{habit.name}, {draft.day}" {@attach show} oncancel={cancel}>
    <form class="sheet" onsubmit={(e) => { e.preventDefault(); record(measurement(draft.amount)); }}>
      <div>
        <h2>{draft.day}</h2>
        <strong>{habit.name}</strong>
      </div>
      <label>Amount{draft.original.unit ? ` (${draft.original.unit})` : ''}
        <input inputmode="decimal" bind:value={draft.amount} readonly={saving || conflict} aria-invalid={!!error} oninput={() => (error = '')} />
      </label>
      {#if conflict}<p class="error" role="alert">This entry or goal changed. Cancel and reopen the day to see the latest value.</p>
      {:else if error}<p class="error" role="alert">{error}</p>{/if}
      <div class="pair">
        <button class="primary" disabled={saving || conflict}>{saving ? 'Saving…' : 'Save'}</button>
        <button type="button" onclick={cancel}>{saving ? 'Close' : 'Cancel'}</button>
        <button type="button" disabled={saving || conflict || skip} onclick={() => record(SKIP)}>Skip</button>
        <button type="button" class="danger" disabled={saving || conflict || value === undefined} onclick={() => record(null)}>Clear</button>
      </div>
    </form>
  </dialog>
{/if}
