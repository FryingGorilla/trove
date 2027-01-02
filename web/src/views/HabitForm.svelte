<script>
  import { COLORS } from '../lib/loop.js';
  import Length from './Length.svelte';

  let { habit, save, cancel } = $props();
  let form = $state({
    name: '', question: '', color: 8, measured: false, unit: '', target: 0, times: 1, period: 1, archived: false, minutes: 0, plan: false,
    ...Object.fromEntries(Object.entries(habit ?? {}).filter(([k]) => !['id', 'days', 'slots'].includes(k))),
  });

  const presets = [['Every day', 1, 1], ['Every other day', 1, 2], ['3 × a week', 3, 7], ['Weekly', 1, 7], ['Monthly', 1, 30]];

  function submit(event) {
    event.preventDefault();
    save({ ...form, times: Math.min(+form.times || 1, +form.period || 1), period: +form.period || 1, minutes: +form.minutes, target: +form.target || 0 });
  }
</script>

<form class="sheet habitform card" onsubmit={submit}>
  <section class="sheet">
    <h2>{habit?.id ? 'Habit' : 'New habit'}</h2>
    <label>Name<input bind:value={form.name} placeholder="Exercise" required /></label>
    <label>Question<input bind:value={form.question} placeholder="Did you exercise today?" /></label>
    <div class="colours" role="radiogroup" aria-label="Colour">
      {#each COLORS as color, i (color)}
        <button type="button" role="radio" aria-checked={form.color === i} aria-label="Colour {i + 1}" style:background={color} onclick={() => (form.color = i)}></button>
      {/each}
    </div>
  </section>
  <section class="sheet">
    <h2>Goal</h2>
    <div class="segment" role="group" aria-label="Kind">
      <button type="button" aria-pressed={!form.measured} onclick={() => (form.measured = false)}>Yes or no</button>
      <button type="button" aria-pressed={form.measured} onclick={() => (form.measured = true)}>Measured</button>
    </div>
    {#if form.measured}
      <div class="pair">
        <label>At least<input type="number" step="any" min="0" bind:value={form.target} /></label>
        <label>Unit<input bind:value={form.unit} placeholder="pages" /></label>
      </div>
    {/if}
    <div class="presets">
      {#each presets as [label, times, period] (label)}
        <button type="button" class="chip" aria-pressed={+form.times === times && +form.period === period} onclick={() => Object.assign(form, { times, period })}>{label}</button>
      {/each}
    </div>
    <div class="pair">
      <label>Times<input type="number" min="1" max={form.period} bind:value={form.times} /></label>
      <label>In days<input type="number" min="1" max="365" bind:value={form.period} /></label>
    </div>
  </section>
  <footer>
    <div class="planning">
      <label>Duration<Length bind:value={form.minutes} /></label>
      <label class="inline"><input type="checkbox" bind:checked={form.plan} />AI may schedule</label>
    </div>
    <div class="row">
      <button class="primary">Save</button>
      <button type="button" onclick={cancel}>Cancel</button>
    </div>
  </footer>
</form>
