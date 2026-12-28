<script>
  import { Check, SkipForward, X } from '@lucide/svelte';
  import { SKIP, succeeded } from '../lib/loop.js';

  // One day of one habit: a tap cycles done, skipped, clear.
  let { habit, day, auto = false, set, label } = $props();
  const value = $derived(habit.days[day]);

  function tap() {
    if (habit.measured) {
      const answer = prompt(`${habit.name}, ${day}: how much${habit.unit ? ` (${habit.unit})` : ''}?`, value > 0 ? value / 1000 : '');
      if (answer === null) return;
      const amount = Number(answer.replace(',', '.'));
      set(answer.trim() && amount >= 0 ? Math.round(amount * 1000) : null);
    } else set(value === 1 ? SKIP : value === SKIP ? null : 1);
  }
</script>

<button
  class={['mark', { on: succeeded(habit, value), auto }]}
  style:--c="var(--habit)"
  onclick={tap}
  aria-label="{habit.name}, {day}: {value === undefined ? 'not done' : value === SKIP ? 'skipped' : habit.measured ? value / 1000 : 'done'}"
>
  {#if label}<small>{label}</small>{/if}
  {#if value === SKIP}<SkipForward size={16} />
  {:else if habit.measured && value !== undefined}<b>{+(value / 1000).toFixed(1)}</b>
  {:else if value === 1 || auto}<Check size={18} strokeWidth={3} />
  {:else}<X size={16} />{/if}
</button>
