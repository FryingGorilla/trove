<script>
  import { untrack } from 'svelte';
  import { api } from '../lib/api.svelte.js';
  import { format } from '../lib/dates.js';
  import { parsePlan } from '../lib/exams.js';

  let { dates, initial, group, reload, close } = $props();
  let day = $state(untrack(() => initial));
  const hours = $derived(dates.find((item) => item.day === day)?.assessment?.hours ?? []);
  let start = $state(untrack(() => hours[0]?.[0] ?? ''));
  let end = $state(untrack(() => hours[0]?.[1] ?? ''));
  let name = $state('');
  let room = $state('');
  let teacher = $state('');
  let paste = $state(false);
  let text = $state('');
  const plan = $derived(parsePlan(text, dates, day));
  let problem = $state('');
  let busy = $state(false);

  async function save(e) {
    e.preventDefault();
    const entries = paste ? plan.entries : [{ day, start, end, name: name.trim(), room: room.trim(), teacher: teacher.trim() }];
    busy = true;
    problem = '';
    try {
      await api('POST', 'school/exams', { class: group, entries });
      await reload();
      close(entries[0].day);
    } catch (error) {
      problem = error.message;
    } finally {
      busy = false;
    }
  }
</script>

<div class="modal" role="presentation" onclick={(e) => e.target === e.currentTarget && close()}>
  <form class="card sheet" onsubmit={save}>
    <strong>Assessments · {group}</strong>
    <div class="segment wide" role="group" aria-label="Entry method">
      <button type="button" aria-pressed={!paste} onclick={() => (paste = false)}>One exam</button>
      <button type="button" aria-pressed={paste} onclick={() => (paste = true)}>Paste plan</button>
    </div>
    {#if paste}
      <label>One exam per line · date, time and subject
        <textarea required rows="5" bind:value={text} placeholder="05.03 10:30–12:00 Art (204)"></textarea>
      </label>
      <small class="muted">Use DD.MM or YYYY-MM-DD. For a listed slot, the start time is enough. Put the room in brackets or paste room and teacher in separate columns.</small>
      {#if plan.invalid.length}<p class="error" role="alert">Check dates, times and repeated slots on line {plan.invalid.join(', ')}.</p>{/if}
      <ul>
        {#each plan.entries as item, i (i)}
          <li><b>{format(item.day, { day: 'numeric', month: 'short', year: 'numeric' })}</b> · {item.start}–{item.end}<br />{[item.name, item.room, item.teacher].filter(Boolean).join(' · ')}</li>
        {/each}
      </ul>
    {:else}
      <label>Day<input type="date" required bind:value={day} /></label>
      {#if hours.length}
        <div class="slots">
          {#each hours as [a, b] (a)}
            <button type="button" class="small" aria-pressed={start === a && end === b} onclick={() => { start = a; end = b; }}>{a}–{b}</button>
          {/each}
        </div>
      {/if}
      <div class="when">
        <label>Start<input required type="time" bind:value={start} /></label>
        <label>End<input required type="time" bind:value={end} /></label>
      </div>
      <label>Subject<input required maxlength="300" bind:value={name} /></label>
      <label>Room<input maxlength="300" bind:value={room} /></label>
      <label>Teacher<input maxlength="300" bind:value={teacher} /></label>
    {/if}
    {#if problem}<p class="error" role="alert">{problem}</p>{/if}
    <div class="row">
      <button class="primary" disabled={busy || (paste && (!plan.entries.length || plan.invalid.length > 0))}>{paste ? 'Save plan' : 'Save exam'}</button>
      <button type="button" onclick={() => close()}>Close</button>
    </div>
  </form>
</div>

<style>
  .sheet { max-height: calc(100dvh - 2rem); overflow: auto; overflow-wrap: anywhere; }
  .sheet label { min-width: 0; }
  .segment { margin: 0; }
  .slots { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 0.45rem; }
  small { line-height: 1.45; }
</style>
