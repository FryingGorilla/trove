<script>
  import { untrack } from 'svelte';
  import { api } from '../lib/api.svelte.js';
  import { format } from '../lib/dates.js';

  let { item, day, close, reload } = $props();
  let lesson = $state(untrack(() => ({ ...item.lesson })));
  const added = $derived(item.id.startsWith('exam-'));
  const kind = $derived(lesson.exam ? 'exam' : 'lesson');
  let problem = $state('');
  let busy = $state(false);

  async function save(change) {
    busy = true;
    try {
      await api('POST', 'school/lesson', { day, id: item.id, change });
      await reload();
      close();
    } catch (error) {
      problem = error.message;
    } finally {
      busy = false;
    }
  }
</script>

<div class="modal" role="presentation" onclick={(e) => e.target === e.currentTarget && close()}>
  <form class="card sheet" onsubmit={(e) => { e.preventDefault(); save({ lesson, cancelled: false }); }}>
    <strong>Only for {format(day, { weekday: 'long', month: 'short', day: 'numeric' })}</strong>
    <label>{lesson.exam ? 'Subject' : 'Lesson'}<input required maxlength="300" bind:value={lesson.name} /></label>
    <div class="when">
      <label>Start<input required type="time" bind:value={lesson.start} /></label>
      <label>End<input required type="time" bind:value={lesson.end} /></label>
    </div>
    <label>Room<input maxlength="300" bind:value={lesson.room} /></label>
    <label>Teacher<input maxlength="300" bind:value={lesson.teacher} /></label>
    {#if problem}<p class="error" role="alert">{problem}</p>{/if}
    <div class="row">
      <button class="primary" disabled={busy}>{item.cancelled ? 'Reinstate ' + kind : 'Save'}</button>
      {#if !item.cancelled && !added}<button type="button" disabled={busy} onclick={() => save({ lesson: item.lesson, cancelled: true })}>Cancel {kind}</button>{/if}
      <button type="button" onclick={close}>Close</button>
    </div>
    {#if item.manual}<button type="button" disabled={busy} onclick={() => save(null)}>{added ? 'Remove exam' : 'Undo my changes'}</button>{/if}
  </form>
</div>

<style>
  .sheet { max-height: calc(100dvh - 2rem); overflow: auto; }
  .sheet label { min-width: 0; }
  .row { flex-wrap: wrap; }
</style>
