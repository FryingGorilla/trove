<script>
  import { api } from '../lib/api.svelte.js';
  import { addDays, format } from '../lib/dates.js';

  let { today, refresh } = $props();

  let todos = $state([]);
  let title = $state('');
  // Offset in days for new items, or null for "someday"; picked overrides it.
  let when = $state(0);
  let picked = $state('');
  let open = $state(null);

  async function load() {
    todos = await api('GET', 'todos');
  }

  $effect(() => {
    refresh;
    load();
  });

  async function add(event) {
    event.preventDefault();
    if (!title.trim()) return;
    const due = picked || (when === null ? '' : addDays(today, when));
    await api('POST', 'todos', { title, due });
    title = '';
    await load();
  }

  async function change(todo, fields) {
    await api('PATCH', `todos/${todo.id}`, fields);
    await load();
  }

  async function remove(todo) {
    await api('DELETE', `todos/${todo.id}`);
    await load();
  }

  // Overdue, then one group per day for a week, then the rest.
  let groups = $derived.by(() => {
    const week = Array.from({ length: 7 }, (_, i) => addDays(today, i));
    const names = ['Today', 'Tomorrow', ...week.slice(2).map((d) => format(d, { weekday: 'long' }))];
    const pending = todos.filter((t) => !t.done);
    return [
      { name: 'Overdue', dated: true, items: pending.filter((t) => t.due && t.due < today) },
      ...week.map((day, i) => ({ name: names[i], items: pending.filter((t) => t.due === day) })),
      { name: 'Later', dated: true, items: pending.filter((t) => t.due > week[6]) },
      { name: 'Someday', items: pending.filter((t) => !t.due) },
      { name: 'Done', items: todos.filter((t) => t.done) },
    ].filter((g) => g.items.length);
  });

  const choose = (offset) => {
    when = offset;
    picked = '';
  };
</script>

<form onsubmit={add}>
  <input bind:value={title} placeholder="Add a todo" aria-label="New todo" enterkeyhint="done" />
  <div class="row">
    {#each [['Today', 0], ['Tomorrow', 1], ['Someday', null]] as [label, offset] (label)}
      <button type="button" aria-pressed={!picked && when === offset} onclick={() => choose(offset)}>{label}</button>
    {/each}
    <input type="date" bind:value={picked} aria-label="Due date" />
  </div>
</form>

{#each groups as group (group.name)}
  <h2 class={{ warn: group.name === 'Overdue' }}>{group.name}</h2>
  <ul>
    {#each group.items as todo (todo.id)}
      <li>
        <div class="line">
          <input type="checkbox" checked={todo.done} onchange={() => change(todo, { done: !todo.done })} aria-label="Done: {todo.title}" />
          <button class={['text', { done: todo.done }]} onclick={() => (open = open === todo.id ? null : todo.id)}>{todo.title}</button>
          {#if group.dated}<span class="muted">{format(todo.due, { day: 'numeric', month: 'short' })}</span>{/if}
        </div>
        {#if open === todo.id}
          <div class="row">
            <input value={todo.title} onchange={(e) => change(todo, { title: e.currentTarget.value })} aria-label="Title" />
            <input type="date" value={todo.due} onchange={(e) => change(todo, { due: e.currentTarget.value })} aria-label="Due date" />
            <button onclick={() => remove(todo)}>Delete</button>
          </div>
        {/if}
      </li>
    {/each}
  </ul>
{:else}
  <p class="muted">Nothing to do.</p>
{/each}
