<script>
  import { api } from '../lib/api.svelte.js';
  import { addDays, format } from '../lib/dates.js';

  let { today, refresh } = $props();

  let habits = $state([]);
  let name = $state('');
  let open = $state(null);

  let days = $derived(Array.from({ length: 7 }, (_, i) => addDays(today, i - 6)));

  async function load() {
    habits = await api('GET', `habits?today=${today}`);
  }

  $effect(() => {
    refresh;
    load();
  });

  async function add(event) {
    event.preventDefault();
    if (!name.trim()) return;
    await api('POST', 'habits', { name });
    name = '';
    await load();
  }

  async function toggle(habit, i) {
    await api('PUT', `habits/${habit.id}/days/${days[i]}`, { done: !habit.week[i] });
    await load();
  }

  async function remove(habit) {
    if (!confirm(`Delete "${habit.name}" and its history?`)) return;
    await api('DELETE', `habits/${habit.id}`);
    await load();
  }
</script>

<form onsubmit={add}>
  <input bind:value={name} placeholder="Add a habit" aria-label="New habit" enterkeyhint="done" />
</form>

<ul>
  {#each habits as habit (habit.id)}
    <li>
      <div class="line">
        <button class="text" onclick={() => (open = open === habit.id ? null : habit.id)}>{habit.name}</button>
        {#if habit.streak > 1}<span class="muted">{habit.streak} days</span>{/if}
      </div>
      <div class="week">
        {#each days as day, i (day)}
          <button aria-pressed={habit.week[i]} aria-label="{habit.name}, {day}" onclick={() => toggle(habit, i)}>
            {format(day, { weekday: 'narrow' })}
          </button>
        {/each}
      </div>
      {#if open === habit.id}
        <div class="row"><button onclick={() => remove(habit)}>Delete habit</button></div>
      {/if}
    </li>
  {:else}
    <li class="muted">No habits yet.</li>
  {/each}
</ul>
