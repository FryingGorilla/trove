<script>
  import { withoutExams } from '../lib/exams.js';
  import { wall } from '../lib/zone.js';
  import { CalendarDays, CircleCheck, Flame, GraduationCap, Inbox, Newspaper, Plus } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache, loadAgenda, loadInbox } from '../lib/cache.svelte.js';
  import { addDays, format } from '../lib/dates.js';
  import { COLORS, succeeded, timeline } from '../lib/loop.js';
  import { quick } from '../lib/quick.js';
  import { clock, long, minute, now } from '../lib/time.js';
  import { ago } from '../lib/ago.js';
  import HabitMark from './HabitMark.svelte';
  import Pending from './Pending.svelte';
  import Brief from './Brief.svelte';
  import QuickAsk from './QuickAsk.svelte';
  import WeatherCard from './WeatherCard.svelte';

  let { today, refresh } = $props();

  let typed = $state('');

  const calendar = $derived(cache.calendar);
  const todos = $derived(cache.todos ?? calendar?.todos ?? []);
  const habits = $derived((cache.habits ?? calendar?.habits ?? []).filter((h) => !h.archived));
  const tomorrow = $derived(addDays(today, 1));
  const lessons = $derived(cache.agenda?.lessons ?? []);
  const others = $derived([...(cache.agenda?.own ?? []), ...(cache.agenda?.far ?? [])]);

  const load = {
    todos: async () => (cache.todos = await api('GET', 'todos')),
    habits: async () => (cache.habits = await api('GET', 'habits')),
    news: async () => (cache.news = await api('GET', 'news')),
    inbox: loadInbox,
    school: async () => (cache.school = await api('GET', 'school')),
  };

  $effect(() => {
    refresh;
    for (const part of Object.values(load)) part().catch(() => {});
    loadAgenda(today).catch(() => {});
  });

  // The next day with something in the calendar: today, unless it is over.
  const agenda = $derived.by(() => {
    const all = [
      ...withoutExams(others, lessons).map((e) => ({ ...e, from: e.start })),
      ...lessons.filter((e) => !e.cancelled).map((e) => ({ ...e, kind: 'school', from: e.start })),
      ...todos.filter((t) => !t.done && t.due && t.start).map((t) => ({ ...t, kind: 'task', day: t.due, from: t.start })),
    ];
    const at = clock(now());
    const left = all.filter((e) => e.day === today && (!e.from || (e.end ? e.end : e.from) >= at));
    const day = left.length ? today : [...all.map((e) => e.day).filter((d) => d > today)].sort()[0];
    if (!day) return { day: today, items: [] };
    const items = (day === today ? left : all.filter((e) => e.day === day)).sort((a, b) => (a.from || '').localeCompare(b.from || ''));
    return { day, items };
  });

  const due = $derived(
    todos
      .filter((t) => !t.done && t.due && t.due <= addDays(today, 7))
      .sort((a, b) => a.due.localeCompare(b.due) || b.priority - a.priority || (a.start || '99').localeCompare(b.start || '99')),
  );
  const undated = $derived(todos.filter((t) => !t.done && !t.due && t.priority >= 2));

  const dayName = (d) => (d === today ? 'Today' : d === tomorrow ? 'Tomorrow' : d < today ? 'Overdue' : format(d, { weekday: 'short', day: 'numeric', month: 'short' }));

  const greeting = $derived.by(() => {
    refresh;
    const hour = wall().getHours();
    return hour < 5 ? 'Good night' : hour < 12 ? 'Good morning' : hour < 18 ? 'Good afternoon' : 'Good evening';
  });

  const reading = $derived(quick(typed, today, today));

  async function add(event) {
    event.preventDefault();
    const { title, day, start, minutes, priority, list, repeat } = reading;
    if (!title) return;
    await api('POST', 'todos', { title, due: day || today, start, minutes, priority, list, repeat });
    typed = '';
    await load.todos();
  }

  async function tick(todo) {
    await api('PATCH', `todos/${todo.id}`, { done: !todo.done });
    await load.todos();
  }

  async function mark(habit, value) {
    await api('PUT', `habits/${habit.id}/days/${today}`, { value });
    await load.habits();
  }

  const done = (h) => succeeded(h, h.days[today]) || timeline(h, today).some((d) => d.day === today && d.auto);
  const habitsDone = $derived(habits.filter(done).length);

  const news = $derived(cache.news?.items?.slice(0, 5) ?? []);
  const unread = $derived(cache.inbox?.apps?.filter((a) => a.unseen) ?? []);
  const waiting = $derived((cache.inbox?.threads ?? []).filter((t) => t.label === 'reply' || t.label === 'important').slice(0, 4));
  const school = $derived(cache.school);
  const homework = $derived(school?.stuudium?.homework?.slice(0, 4) ?? []);
</script>

<header class="hello">
  <h1>{greeting}</h1>
  <p class="muted">{format(today, { weekday: 'long', day: 'numeric', month: 'long' })}</p>
</header>

<div class="board">
  <div>
    <QuickAsk {refresh} />
    <Pending {refresh} done={() => (Object.values(load).forEach((part) => part().catch(() => {})), loadAgenda(today).catch(() => {}))} />
    <Brief {refresh} />

    <WeatherCard {refresh} />
  </div>
  <div>
    <section class="card">
      <div class="line">
        <h2>{agenda.day === today ? 'Next today' : dayName(agenda.day)}</h2>
        <a class="more row-end" href="#calendar"><CalendarDays size={14} />Calendar</a>
      </div>
      <ul>
        {#each agenda.items.slice(0, 7) as item, i (`${item.kind}${item.id ?? i}`)}
          <li class="line agenda">
            <span class="time">{item.from || 'all day'}</span>
            <span class={['bar', item.kind]}></span>
            <span class="text">{item.title}{#if item.end}<span class="muted">&nbsp;· until {item.end}</span>{:else if item.kind === 'task' && item.minutes}<span class="muted">&nbsp;· {long(item.minutes)}</span>{/if}</span>
          </li>
        {:else}
          <li class="muted">Nothing with a time in the coming week.</li>
        {/each}
      </ul>
      {#if agenda.items.length > 7}<p class="muted">and {agenda.items.length - 7} more</p>{/if}
    </section>

    <section class="card">
      <div class="line">
        <h2>Tasks</h2>
        <a class="more row-end" href="#todos"><CircleCheck size={14} />All</a>
      </div>
      <form class="row" onsubmit={add}>
        <input bind:value={typed} placeholder="Add a task" aria-label="Add a task" enterkeyhint="done" />
        <button class="square" disabled={!reading.title} aria-label="Add"><Plus size={16} /></button>
      </form>
      <ul>
        {#each [...due, ...undated].slice(0, 8) as todo (todo.id)}
          <li class="line">
            <input type="checkbox" class="tick pri{todo.priority}" checked={todo.done} onchange={() => tick(todo)} aria-label="Done: {todo.title}" />
            <span class="text">{todo.title}</span>
            {#if todo.due}<span class={['muted', 'when', { error: todo.due < today }]}>{dayName(todo.due)}</span>{/if}
          </li>
        {:else}
          <li class="muted">Nothing due this week.</li>
        {/each}
      </ul>
      {#if due.length + undated.length > 8}<p class="muted">and {due.length + undated.length - 8} more</p>{/if}
    </section>

    {#if habits.length}
      <section class="card">
        <div class="line">
          <h2>Habits <span>· {habitsDone} of {habits.length}</span></h2>
          <a class="more row-end" href="#habits"><Flame size={14} />All</a>
        </div>
        <ul>
          {#each habits as habit (habit.id)}
            <li class="line">
              <span class="text" style:color={COLORS[habit.color]}>{habit.name}</span>
              <span class="habit-mark" style:--habit={COLORS[habit.color]}><HabitMark {habit} day={today} auto={!succeeded(habit, habit.days[today]) && done(habit)} set={(v) => mark(habit, v)} /></span>
            </li>
          {/each}
        </ul>
      </section>
    {/if}
  </div>
  <div>
    <section class="card">
      <div class="line">
        <h2>News</h2>
        <a class="more row-end" href="#news"><Newspaper size={14} />All</a>
      </div>
      <ul>
        {#each news as item (item.id)}
          <li>
            <a class="headline" href={item.url} target="_blank" rel="noopener noreferrer">{item.title}</a>
            {#if item.brief}<p class="brief">{item.brief}</p>{/if}
            <span class="muted">{item.source}{item.category ? ` · ${item.category}` : ''} · {ago(item.published)}</span>
          </li>
        {:else}
          <li class="muted">No news yet. <a href="#news">Choose your sources</a>.</li>
        {/each}
      </ul>
    </section>

    <section class="card">
      <div class="line">
        <h2>Inbox</h2>
        <a class="more row-end" href="#inbox"><Inbox size={14} />All</a>
      </div>
      {#if unread.length}
        <p class="chips">
          {#each unread as app (app.app)}<a class="badge" href="#inbox">{app.app} <strong>{app.unseen}</strong></a>{/each}
        </p>
      {/if}
      {#if waiting.length}
        <ul>
          {#each waiting as t (t.id)}
            <li><a class="waits" href="#inbox/t/{encodeURIComponent(t.id)}"><strong>{t.name}</strong><span class="muted">{t.why}</span></a></li>
          {/each}
        </ul>
      {:else if !unread.length}
        <p class="muted">{cache.inbox?.threads?.length ? 'Nothing new.' : 'Connect your chats or mail under Inbox.'}</p>
      {/if}
    </section>

    <section class="card">
      <div class="line">
        <h2>School</h2>
        <a class="more row-end" href="#school"><GraduationCap size={14} />All</a>
      </div>
      {#if school?.settings?.class || school?.stuudium?.homework?.length}
        <ul>
          {#each homework as work, i (i)}
            <li class="line">
              <span class="text"><strong>{work.subject}</strong> <span class="clip muted">{work.text}</span></span>
              <span class="muted when">{dayName(work.due)}</span>
            </li>
          {/each}
        </ul>
        {#if school.infoleht?.[0]}<p><a href="#school">{school.infoleht[0].title}</a></p>{/if}
      {:else}
        <p class="muted"><a href="#school">Choose your class</a> to see lessons, the infoleht and homework.</p>
      {/if}
    </section>
  </div>
</div>

<style>
  .waits {
    display: grid;
    color: inherit;
    text-decoration: none;
    overflow-wrap: anywhere;
  }
  .hello h1 {
    margin-bottom: 0;
  }
  .hello p {
    margin: 0 0 var(--gap);
  }
  h2 {
    margin: 0;
  }
  .line h2 + .more {
    margin-left: auto;
  }
  .more {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    font-size: 0.85rem;
    color: var(--muted);
    text-decoration: none;
    padding: 0.25rem 0;
  }
  section > .line {
    margin-bottom: 0.4rem;
  }
  li .text {
    min-height: 0;
  }
  .agenda {
    align-items: stretch;
  }
  .agenda .time {
    width: 3.2rem;
    flex: none;
    font-variant-numeric: tabular-nums;
    font-size: 0.85rem;
    color: var(--muted);
  }
  .bar {
    width: 3px;
    flex: none;
    border-radius: 2px;
    background: var(--accent);
  }
  .bar.event,
  .bar.google {
    background: var(--string);
  }
  .bar.school {
    background: var(--school);
  }
  .bar.feed {
    background: var(--muted);
  }
  .when {
    white-space: nowrap;
  }
  .habit-mark {
    width: 2.75rem;
    display: flex;
    justify-content: center;
  }
  .headline {
    color: var(--fg);
    text-decoration: none;
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .brief {
    margin: 0.2rem 0;
    font-size: 0.9rem;
  }
  .headline + .muted,
  .brief + .muted {
    display: block;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
  }
  .chips a {
    text-decoration: none;
  }
</style>
