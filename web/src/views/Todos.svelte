<script>
  import { wall } from '../lib/zone.js';
  import { api } from '../lib/api.svelte.js';
  import { Flag, Plus, Repeat, Sparkles, Sun, Sunrise, Trash2, X, Infinity as Someday } from '@lucide/svelte';
  import Priority from './Priority.svelte';
  import { plan } from '../lib/chat.svelte.js';
  import Length from './Length.svelte';
  import { cache } from '../lib/cache.svelte.js';
  import { addDays, format } from '../lib/dates.js';
  import { quick } from '../lib/quick.js';

  let { today, refresh } = $props();

  const PRIORITIES = ['No priority', 'Low', 'Medium', 'High'];
  const REPEATS = [['', 'Does not repeat'], ['daily', 'Every day'], ['weekdays', 'Weekdays'], ['weekly', 'Every week'], ['monthly', 'Every month'], ['yearly', 'Every year']];

  let todos = $derived(cache.todos ?? []);
  let typed = $state('');
  // Offset in days for new items, or null for "someday".
  let when = $state(0);
  let priority = $state(0);
  let open = $state(null);
  let search = $state('');
  let list = $state('');
  let step = $state('');

  const lists = $derived([...new Set(todos.filter((t) => !t.done && t.list).map((t) => t.list))].sort());
  // A day, a time and the rest can be typed with the title.
  const fallback = $derived(when === null ? '' : addDays(today, when));
  const reading = $derived(quick(typed, today, fallback));

  function schedule(todo) {
    const now = wall().toTimeString().slice(0, 5);
    const long = todo.minutes ? `, ${todo.minutes} minutes` : '';
    plan(
      `It is ${now} on ${today}. Find a time for task ${todo.id}, "${todo.title}"${long}${todo.due ? `, due ${todo.due}` : ''}. ` +
        'Read my tasks and calendar first, and move nothing else.',
      true,
    );
  }

  async function load() {
    cache.todos = await api('GET', 'todos');
  }

  $effect(() => {
    refresh;
    load();
  });

  async function add(event) {
    event.preventDefault();
    const { title, day, start, minutes, repeat } = reading;
    if (!title) return;
    // A repeating task needs a day to count from.
    const due = day || (repeat ? today : '');
    await api('POST', 'todos', { title, due, start, minutes, repeat, priority: reading.priority || priority, list: reading.list || list });
    typed = '';
    priority = 0;
    await load();
  }

  async function change(todo, fields) {
    await api('PATCH', `todos/${todo.id}`, fields);
    await load();
  }

  const steps = (todo, next) => change(todo, { steps: next });

  async function addStep(event, todo) {
    event.preventDefault();
    if (!step.trim()) return;
    const text = step.trim();
    step = '';
    await steps(todo, [...todo.steps, { text, done: false }]);
  }

  async function rollOver() {
    for (const t of todos.filter((t) => !t.done && t.due && t.due < today)) await api('PATCH', `todos/${t.id}`, { due: today, start: '' });
    await load();
  }

  async function remove(todo) {
    await api('DELETE', `todos/${todo.id}`);
    await load();
  }

  // Overdue, then one group per day for a week, then the rest.
  let groups = $derived.by(() => {
    const word = search.trim().toLowerCase();
    const shown = todos.filter((t) => (!list || t.list === list) && (!word || `${t.title} ${t.notes} ${t.list}`.toLowerCase().includes(word)));
    const week = Array.from({ length: 7 }, (_, i) => addDays(today, i));
    const names = ['Today', 'Tomorrow', ...week.slice(2).map((d) => format(d, { weekday: 'long' }))];
    const pending = shown.filter((t) => !t.done);
    return [
      { name: 'Overdue', dated: true, items: pending.filter((t) => t.due && t.due < today) },
      ...week.map((day, i) => ({ name: names[i], items: pending.filter((t) => t.due === day) })),
      { name: 'Later', dated: true, items: pending.filter((t) => t.due > week[6]) },
      { name: 'Someday', items: pending.filter((t) => !t.due) },
      { name: 'Done', items: shown.filter((t) => t.done) },
    ].filter((g) => g.items.length);
  });
</script>

<form class="card" onsubmit={add}>
  <div class="compose">
    <input class="grow" bind:value={typed} placeholder="Add: “rent monthly !high #home”" aria-label="New task" enterkeyhint="done" />
    <button class="primary square" disabled={!reading.title} aria-label="Add"><Plus size={18} /></button>
  </div>
  <div class="row">
    <div class="segment" role="group" aria-label="Due">
      {#each [['Today', 0, Sun], ['Tomorrow', 1, Sunrise], ['Someday', null, Someday]] as [label, offset, Icon] (label)}
        <button type="button" aria-pressed={when === offset} onclick={() => (when = offset)}><Icon size={16} />{label}</button>
      {/each}
    </div>
  </div>
  <div class="row">
    <Priority value={reading.priority || priority} onchange={(level) => (priority = level)} />
  </div>
  {#if typed && reading.title}
    <p class="muted">
      {reading.title} · {reading.day ? format(reading.day, { weekday: 'short', day: 'numeric', month: 'short' }) : 'someday'}{reading.start ? ` · ${reading.start}` : ''}{reading.repeat ? ` · ${reading.repeat}` : ''}{reading.priority ? ` · ${PRIORITIES[reading.priority].toLowerCase()} priority` : ''}{reading.list ? ` · #${reading.list}` : ''}
    </p>
  {/if}
</form>

{#if todos.length > 5 || search}
  <input type="search" class="wide" bind:value={search} placeholder="Search tasks" aria-label="Search tasks" />
{/if}
{#if lists.length || list}
  <div class="row">
    {#each lists as name (name)}
      <button class="chip" aria-pressed={list === name} onclick={() => (list = list === name ? '' : name)}>#{name}</button>
    {/each}
  </div>
{/if}

{#each groups as group (group.name)}
  <section class="card">
  <h2 class={{ warn: group.name === 'Overdue' }}>{group.name}</h2>
  {#if group.name === 'Overdue'}<button onclick={rollOver}>Move all to today</button>{/if}
  <ul>
    {#each group.items as todo (todo.id)}
      {@const done = todo.steps.filter((s) => s.done).length}
      <li>
        <div class="line">
          <input type="checkbox" class="tick pri{todo.priority}" checked={todo.done} onchange={() => change(todo, { done: !todo.done })} aria-label="Done: {todo.title}" />
          <button class={['text', 'task', { done: todo.done }]} aria-expanded={open === todo.id} onclick={() => ((open = open === todo.id ? null : todo.id), (step = ''))}>
            <span>{todo.title}</span>
            {#if todo.list || todo.repeat || todo.steps.length || todo.notes || todo.priority}
              <small class="muted">
                {#if todo.priority}<span class="flag pri{todo.priority}"><Flag size={11} fill="currentColor" />{PRIORITIES[todo.priority]}</span>{/if}
                {#if todo.list}<span>#{todo.list}</span>{/if}
                {#if todo.repeat}<span><Repeat size={11} /> {todo.repeat}</span>{/if}
                {#if todo.steps.length}<span>{done}/{todo.steps.length} steps</span>{/if}
                {#if todo.notes}<span>has notes</span>{/if}
              </small>
            {/if}
          </button>
          {#if todo.start && !group.dated}<span class="muted">{todo.start}</span>{/if}
          {#if group.dated}<span class="muted">{format(todo.due, { day: 'numeric', month: 'short' })}</span>{/if}
        </div>
        {#if open === todo.id}
          <div class="details sheet">
            <label>Title<input value={todo.title} onchange={(e) => change(todo, { title: e.currentTarget.value })} /></label>
            <div class="pair">
              <label>Day<input type="date" value={todo.due} onchange={(e) => change(todo, { due: e.currentTarget.value })} /></label>
              <label>Time<input type="time" value={todo.start} onchange={(e) => change(todo, { start: e.currentTarget.value })} /></label>
              <label>How long<Length value={todo.minutes} onchange={(m) => change(todo, { minutes: m })} /></label>
              <label>Repeat
                <select value={todo.repeat} onchange={(e) => change(todo, { repeat: e.currentTarget.value, ...(e.currentTarget.value && !todo.due ? { due: today } : {}) })}>
                  {#each REPEATS as [value, name] (value)}<option {value}>{name}</option>{/each}
                </select>
              </label>
              <label>List<input value={todo.list} list="lists" placeholder="none" onchange={(e) => change(todo, { list: e.currentTarget.value.trim() })} /></label>
            </div>
            <Priority value={todo.priority} onchange={(level) => change(todo, { priority: level })} />
            <label>Notes<textarea rows="2" value={todo.notes} onchange={(e) => change(todo, { notes: e.currentTarget.value })}></textarea></label>
            {#if todo.steps.length}
              <ul class="steplist">
                {#each todo.steps as s, i (i)}
                  <li class="line">
                    <input type="checkbox" class="tick" checked={s.done} onchange={() => steps(todo, todo.steps.map((x, j) => (j === i ? { ...x, done: !x.done } : x)))} aria-label="Done: {s.text}" />
                    <span class={['text', { done: s.done }]}>{s.text}</span>
                    <button class="quiet square" onclick={() => steps(todo, todo.steps.filter((_, j) => j !== i))} aria-label="Remove step"><X size={14} /></button>
                  </li>
                {/each}
              </ul>
            {/if}
            <form class="row" onsubmit={(e) => addStep(e, todo)}>
              <input bind:value={step} placeholder="Add a step" aria-label="Add a step" />
              <button class="square" disabled={!step.trim()} aria-label="Add step"><Plus size={16} /></button>
            </form>
            <label class="inline"><input type="checkbox" checked={todo.plan} onchange={(e) => change(todo, { plan: e.currentTarget.checked })} />AI may schedule</label>
            <div class="row">
              <button onclick={() => schedule(todo)}><Sparkles size={16} />Schedule now</button>
              <span class="spacer"></span>
              <button class="danger" onclick={() => remove(todo)}><Trash2 size={16} />Delete</button>
            </div>
          </div>
        {/if}
      </li>
    {/each}
  </ul>
  </section>
{:else}
  {#if cache.todos}<p class="muted">{search || list ? 'Nothing found.' : 'Nothing to do.'}</p>{/if}
{/each}
<datalist id="lists">{#each lists as name (name)}<option value={name}></option>{/each}</datalist>
