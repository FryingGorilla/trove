<script module>
  import { api, request } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import { addDays, format, iso } from '../lib/dates.js';
  import { mirror } from '../lib/mirror.js';
  import { keep, wall, zone } from '../lib/zone.js';

  // Kept while you look at another page: a change may still be on its way.
  const own = mirror(
    async () => {
      const [todos, events, habits, feeds, planner] = await Promise.all(['todos', 'events', 'habits', 'feeds', 'planner'].map((p) => api('GET', p)));
      // The server writes to Google in your time zone.
      const here = zone(planner.zone);
      if (planner.zone !== here) await api('PUT', 'planner', Object.assign(planner, { zone: here }));
      keep(here);
      return { todos, events, habits, feeds, planner };
    },
    (found) => (cache.calendar = { google: [], connected: false, ...cache.calendar, ...found }),
  );
  const reach = () => [addDays(iso(wall()), -90), addDays(iso(wall()), 180)];
  const google = mirror(
    () => api('GET', `google/events?from=${reach()[0]}&to=${reach()[1]}`),
    ({ events, connected }) => (cache.calendar = { ...cache.calendar, google: events, connected }),
  );

  // Google renames an event that moves: changes go one at a time and follow it.
  const renamed = new Map();
  const latest = (id) => {
    while (renamed.has(id)) id = renamed.get(id);
    return id;
  };
  // To this page it stays the one it was, or a finger that holds it would lose it.
  const roots = new Map();
  const root = (id) => roots.get(id) ?? id;
  let writing = Promise.resolve();
  function inTurn(work) {
    writing = writing.catch(() => {}).then(work);
    return writing;
  }

  // Returns whether what shows is now all that Google has of it: an event of
  // several days has a row for each.
  async function moveGoogle(first, body) {
    const old = latest(first);
    const { id } = await api('PATCH', `google/events/${old}`, body);
    const kept = cache.calendar.google.filter((e) => e.id === old);
    if (id !== old) {
      // Moved back to where it was once, it has its old name again.
      renamed.delete(id);
      renamed.set(old, id);
      roots.set(id, root(old));
      for (const e of kept) e.id = id;
    }
    return kept.length === 1;
  }
</script>

<script>
  import { withoutExams } from '../lib/exams.js';
  import LessonEdit from './LessonEdit.svelte';
  let revising = $state(null);
  import { CalendarCheck, ChevronLeft, ChevronRight, Flame, Plus, Sparkles, Trash2, X } from '@lucide/svelte';
  import { plan } from '../lib/chat.svelte.js';
  import { events as parse } from '../lib/ics.js';
  import { COLORS, succeeded, timeline } from '../lib/loop.js';
  import { quick } from '../lib/quick.js';
  import { clock, long, minute, now, passing } from '../lib/time.js';
  import HabitMark from './HabitMark.svelte';

  let { today, refresh } = $props();

  let picked = $state(null);
  const day = $derived(picked ?? today);
  let month = $state(null);
  const shownMonth = $derived(month ?? day.slice(0, 7));
  let width = $state(400);
  const coarse = matchMedia('(pointer: coarse)').matches;
  const wide = $derived(width >= 700);

  const data = $derived(cache.calendar ?? { todos: [], events: [], habits: [], feeds: [], google: [], connected: false, planner: null });
  let followed = $state([]);
  let problem = $state('');
  let said = $state('');
  // The block or task being edited.
  let editing = $state(null);

  async function load() {
    await own.load();
    problem = '';
    // Google takes seconds to answer: the rest shows first, with what it said last.
    try {
      await google.load();
    } catch (error) {
      problem = error.message;
    }
    const all = await Promise.all(
      data.feeds.map(async (feed) => {
        try {
          const text = await (await request('GET', `feeds/${feed.id}/ics`)).text();
          return parse(text, ...reach()).map((e) => ({ ...e, feed: feed.name }));
        } catch (error) {
          problem = `${feed.name}: ${error.message}`;
          return [];
        }
      }),
    );
    followed = all.flat();
  }

  $effect(() => {
    refresh;
    load();
  });

  // Lessons for the weeks around what is shown; the server leaves out days off.
  let lessons = $state([]);
  const around = $derived(addDays(week[0], -14));
  const loadSchool = () =>
    api('GET', `school/events?from=${around}&to=${addDays(around, 56)}`).then(
      (found) => (lessons = found),
      () => {},
    );
  $effect(() => {
    refresh;
    loadSchool();
  });

  // Your word on whether a school entry is yours.
  async function choose(entry, show) {
    await api('POST', 'school/choose', { title: entry.title, show });
    editing = null;
    await loadSchool();
  }
  // Lessons and followed calendars are looked at, not moved.
  const fixed = (kind) => kind === 'feed' || kind === 'school';

  // Tasks with a time are copied to Google, at once rather than in a minute.
  async function change(work) {
    try {
      await own.change(work);
    } finally {
      await own.load();
    }
    if (data.connected) api('POST', 'google/sync').catch((e) => (problem = e.message));
  }

  async function changeGoogle(work) {
    let known;
    try {
      known = await google.change(() => inTurn(work));
    } finally {
      if (known !== true) await google.load();
    }
  }

  const events = $derived([
    ...withoutExams(data.events, lessons).map((e) => ({ ...e, kind: 'event' })),
    ...withoutExams(data.google, lessons).map((e) => ({ ...e, kind: 'google', root: root(e.id) })),
    ...followed.map((e) => ({ ...e, kind: 'feed' })),
    ...lessons.map((e) => ({ ...e, kind: 'school', feed: e.teacher || 'school' })),
  ]);

  const weeks = $derived.by(() => {
    const first = `${shownMonth}-01`;
    const offset = (new Date(`${first}T12:00`).getDay() + 6) % 7;
    return Array.from({ length: 42 }, (_, i) => addDays(first, i - offset)).filter((d, i) => i < 35 || d.startsWith(shownMonth));
  });
  const week = $derived(Array.from({ length: 7 }, (_, i) => addDays(day, i - ((new Date(`${day}T12:00`).getDay() + 6) % 7))));
  const busy = $derived(new Set([...events.map((e) => e.day), ...data.todos.filter((t) => !t.done && t.due).map((t) => t.due)]));

  const LENGTH = $derived(data.planner?.length ?? 30);

  // What is on the day's timeline.
  const timed = $derived([
    ...events
      .filter((e) => e.day === day && e.start && !passing(e))
      .map((e, i) => ({ ...e, key: `${e.kind}${e.root ?? e.id ?? i}`, from: minute(e.start), to: minute(e.end) })),
    ...data.todos
      .filter((t) => t.due === day && t.start)
      .map((t) => ({ ...t, kind: 'task', key: `task${t.id}`, from: minute(t.start), to: minute(t.start) + (t.minutes || LENGTH) })),
    ...data.habits
      .filter((h) => !h.archived && h.slots[day])
      .map((h) => {
        const from = minute(h.slots[day].start);
        return { ...h, kind: 'habit', key: `habit${h.id}`, title: h.name, done: succeeded(h, h.days[day]), from, to: from + (h.slots[day].minutes || LENGTH) };
      }),
  ]);

  // Dragging a block moves it; its edges change when it starts and ends. A mouse
  // drags at once. A finger rests on a block to lift it, since one that moves
  // straight away is scrolling; the block it lifted keeps round handles, and
  // follows at once from then on.
  let drag = $state(null);
  let chosen = $state(null);
  let grid = $state();
  const SHORTEST = 24;

  // Side by side where they overlap, counting the height a short block really takes.
  const blocks = $derived.by(() => {
    const list = timed.map((b) => ({ ...b })).sort((a, b) => a.from - b.from || b.to - a.to);
    // The block in hand lies over the rest, which keep still until it is let go.
    // It keeps its place in the page: a phone forgets a touch whose element moves.
    const held = drag?.active && drag.moved ? list.find((b) => b.key === drag.key) : null;
    let group = [];
    let end = 0;
    const place = () => {
      const columns = [];
      for (const b of group) {
        let c = columns.findIndex((until) => until <= b.from);
        if (c < 0) c = columns.push(0) - 1;
        columns[c] = Math.max(b.to, b.from + SHORTEST);
        b.column = c;
      }
      for (const b of group) b.columns = columns.length;
      group = [];
    };
    for (const b of list) {
      if (b === held) continue;
      if (b.from >= end) place();
      group.push(b);
      end = Math.max(end, b.to, b.from + SHORTEST);
    }
    place();
    const top = { dragged: true, column: 0, columns: 1 };
    if (held) Object.assign(held, shifted(drag), top);
    else if (drag?.mode === 'place' && drag.start != null) list.push({ ...drag.block, from: drag.start, to: drag.start + drag.to, ...top });
    return list;
  });
  // Where the handles go, and which times to show beside the day.
  const handled = $derived(blocks.find((b) => b.key === chosen && !fixed(b.kind)));
  const inHand = $derived(blocks.find((b) => b.dragged));

  const wake = $derived(data.planner ? minute(data.planner.wake) : 7 * 60);
  const sleep = $derived.by(() => {
    const at = data.planner ? minute(data.planner.sleep) : 23 * 60;
    return at <= wake ? 24 * 60 : at;
  });
  const first = $derived(Math.floor(Math.min(wake, ...timed.map((b) => b.from)) / 60));
  const last = $derived(Math.min(24, Math.ceil(Math.max(sleep, ...timed.map((b) => b.to)) / 60)));
  const HOUR = 3.75;

  // Above the timeline: all-day events, and those long enough to be the same.
  const allDay = $derived(events.filter((e) => e.day === day && (!e.start || passing(e))));
  const untimed = $derived(data.todos.filter((t) => t.due === day && !t.start));
  const overdue = $derived(data.todos.filter((t) => !t.done && t.due && t.due < today));
  const habits = $derived(
    day > today
      ? []
      : data.habits
          .filter((h) => !h.archived)
          .map((h) => ({ ...h, done: succeeded(h, h.days[day]) || timeline(h, today).some((d) => d.day === day && d.auto) })),
  );

  // Waking time that nothing has claimed; for today, only what is left of it.
  const free = $derived.by(() => {
    if (day < today) return null;
    const start = day === today ? Math.max(wake, now()) : wake;
    let until = start;
    let taken = 0;
    for (const b of timed.filter((b) => !b.maybe && !b.cancelled).sort((a, b) => a.from - b.from)) {
      const from = Math.max(b.from, until);
      const to = Math.min(b.to, sleep);
      if (to > from) {
        taken += to - from;
        until = to;
      }
    }
    const whole = Math.max(0, sleep - start);
    const waiting = untimed.filter((t) => !t.done).reduce((sum, t) => sum + (t.minutes || LENGTH), 0);
    return { whole, taken, left: whole - taken, waiting, asleep: 24 * 60 - (sleep - wake) };
  });

  function shifted({ mode, from, to, by }) {
    if (mode === 'size') return { from, to: Math.min(24 * 60 - 1, Math.max(from + 15, to + by)) };
    if (mode === 'start') return { from: Math.max(0, Math.min(to - 15, from + by)), to };
    const start = Math.min(24 * 60 - (to - from), Math.max(0, from + by));
    return { from: start, to: start + (to - from) };
  }

  const quarter = (minutes) => Math.round(minutes / 15) * 15;
  // The minute of the day at a height on the screen.
  function minuteAt(y) {
    const box = grid.getBoundingClientRect();
    return (first + ((y - box.top) / box.height) * (last - first)) * 60;
  }

  function press(event, block, mode) {
    if (event.button > 0 || event.target.closest('input, button.act, .mark')) return;
    event.stopPropagation();
    const finger = event.pointerType !== 'mouse';
    if (chosen !== block.key) chosen = null;
    const { clientX: x, clientY: y } = event;
    drag = { key: block.key, block, mode, finger, from: block.from, to: block.to, by: 0, x, y, px: x, py: y, grabbed: minuteAt(y), active: false, moved: false };
    if (fixed(block.kind)) return;
    if (!finger || chosen) drag.active = true;
    else
      drag.timer = setTimeout(() => {
        drag.active = drag.lifted = true;
        if (mode !== 'place') chosen = drag.key;
        navigator.vibrate?.(15);
      }, 300);
  }

  function moved(event) {
    if (!drag) return;
    drag.px = event.clientX;
    drag.py = event.clientY;
    if (Math.abs(drag.py - drag.y) > 6 || Math.abs(drag.px - drag.x) > 6) drag.moved = true;
    if (drag.active) follow();
    else if (drag.moved) cancel();
  }

  // Onto the quarter hour that is nearest to the finger.
  function follow() {
    const { mode, from, to, px, py, grabbed } = drag;
    if (mode === 'place') {
      const box = grid.getBoundingClientRect();
      const inside = px > box.left && px < box.right && py > box.top && py < box.bottom;
      drag.start = inside && drag.moved ? Math.min(24 * 60 - to, Math.max(0, quarter(minuteAt(py) - to / 2))) : null;
      return;
    }
    const edge = mode === 'size' ? to : from;
    drag.by = quarter(edge + minuteAt(py) - grabbed) - edge;
  }

  // Near the end of what is shown the page goes along.
  $effect(() => {
    if (!drag?.active) return;
    const card = grid.closest('.main');
    const own = card.scrollHeight > card.clientHeight && getComputedStyle(card).overflowY === 'auto';
    const box = own ? card : document.scrollingElement;
    const menu = document.querySelector('nav.menu').getBoundingClientRect();
    const end = own ? null : menu.top > innerHeight / 2 ? menu.top : innerHeight;
    let frame;
    const go = () => {
      frame = requestAnimationFrame(go);
      if (!drag?.moved) return;
      const shown = own ? card.getBoundingClientRect() : { top: 0, bottom: end };
      const over = Math.min(0, drag.py - shown.top - 64) || Math.max(0, drag.py - shown.bottom + 64);
      const before = box.scrollTop;
      if (over) box.scrollTop += Math.max(-10, Math.min(10, over / 5));
      if (box.scrollTop !== before) follow();
    };
    go();
    return () => cancelAnimationFrame(frame);
  });

  const open = (block) => (editing = { ...block, start: clock(block.from), length: block.to - block.from, date: day });
  // A tap opens a block at its click, not before: a window that opened when the
  // finger left would get that click itself, and close. One that ends a drag does nothing.
  let dragged = false;

  async function release() {
    if (!drag) return;
    const was = drag;
    cancel();
    dragged = was.active && (was.moved || !!was.lifted);
    if (was.mode === 'place') {
      if (was.start == null) return;
      if (was.finger) chosen = was.key;
      await put(was.block, { title: was.block.title, date: day, start: clock(was.start), length: was.to });
    } else if (was.active && was.moved && was.by) {
      const { from, to } = shifted(was);
      await put(was.block, { title: was.block.title, date: day, start: clock(from), length: to - from });
    }
  }

  function cancel() {
    clearTimeout(drag?.timer);
    drag = null;
  }

  // While a finger drags a block the page must hold still.
  $effect(() => {
    const hold = (e) => drag?.active && e.preventDefault();
    window.addEventListener('touchmove', hold, { passive: false });
    return () => window.removeEventListener('touchmove', hold);
  });

  // Shows a change at once, so nothing jumps back while it is being saved.
  function show(item, { title, date, start, length }, end) {
    const id = item.kind === 'google' ? latest(item.id) : item.id;
    const change = (list, values) => Object.assign(list.find((x) => x.id === id) ?? {}, values);
    const kept = cache.calendar;
    if (item.kind === 'task') change(kept.todos, { title, due: date, start, minutes: +length });
    else if (item.kind === 'event') change(kept.events, { title, day: date, start, end });
    else if (item.kind === 'google') change(kept.google, { title, day: date, start, end });
    else if (item.kind === 'habit') {
      const habit = kept.habits.find((h) => h.id === item.id);
      if (start) habit.slots[date] = { start, minutes: +length };
      else delete habit.slots[date];
    }
  }

  // Writes a block's title, day, time and length wherever it lives.
  async function put(item, values) {
    const { title, date, start, length } = values;
    const end = start ? clock(Math.min(minute(start) + (+length || 60), 23 * 60 + 59)) : '';
    show(item, values, end);
    if (item.kind === 'task') await change(() => api('PATCH', `todos/${item.id}`, { title, due: date, start, minutes: +length }));
    else if (item.kind === 'event') await change(() => api('PATCH', `events/${item.id}`, { title, day: date, start, end }));
    else if (item.kind === 'google') await changeGoogle(() => moveGoogle(item.id, { title, day: date, start, end }));
    else if (item.kind === 'habit') await change(() => api('PUT', `habits/${item.id}/slots/${date}`, { start, minutes: +length }));
  }

  async function save(event) {
    event.preventDefault();
    const item = editing;
    editing = null;
    await put(item, item);
  }

  async function remove(item) {
    editing = null;
    if (item.kind === 'habit') await change(() => api('PUT', `habits/${item.id}/slots/${day}`, { start: '', minutes: 0 }));
    else if (item.kind === 'task') await change(() => api('DELETE', `todos/${item.id}`));
    else if (item.kind === 'event') await change(() => api('DELETE', `events/${item.id}`));
    else if (item.kind === 'google') await changeGoogle(() => api('DELETE', `google/events/${latest(item.id)}`));
  }

  // A task given a time or a length is work to do; "at noon" alone is an event.
  let typed = $state('');
  let asEvent = $state(false);
  const reading = $derived(quick(typed, today, day));

  async function add(event) {
    event.preventDefault();
    const { title, day: date, start, minutes, priority, list, repeat } = reading;
    if (!title) return;
    const post = async (to, body) => {
      await api('POST', to, body);
      said = `Added ${asEvent ? 'event' : 'task'}: ${title}, ${format(date, { weekday: 'short', day: 'numeric', month: 'short' })} ${start}`;
      typed = '';
    };
    const end = start ? clock(Math.min(minute(start) + (minutes || 60), 23 * 60 + 59)) : '';
    if (!asEvent) await change(() => post('todos', { title, due: date, start, minutes, priority, list, repeat }));
    else if (data.connected) await changeGoogle(() => post('google/events', { title, day: date, start, end }));
    else await change(() => post('events', { title, day: date, start, end }));
  }

  async function mark(habit, value) {
    await change(() => api('PUT', `habits/${habit.id}/days/${day}`, { value }));
  }

  async function tick(todo) {
    await change(() => api('PATCH', `todos/${todo.id}`, { done: !todo.done }));
  }

  async function rollOver() {
    await change(async () => {
      for (const t of overdue) await api('PATCH', `todos/${t.id}`, { due: today, start: '' });
    });
  }

  function step(n) {
    if (!wide) {
      picked = addDays(day, n * 7);
      month = null;
      return;
    }
    const d = new Date(+shownMonth.slice(0, 4), +shownMonth.slice(5) - 1 + n, 1, 12);
    month = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}`;
  }

  function ask(span, words) {
    const known = events
      .filter((e) => fixed(e.kind) && !e.assessment && !e.maybe && !e.cancelled && !passing(e) && e.day >= day && e.day <= addDays(day, span - 1))
      .map((e) => `- ${e.day} ${e.start ? `${e.start}-${e.end}` : 'all day'}: ${e.title}`);
    const task = words
      ? `Put this into my plan (the day I am looking at is ${day}): ${words}\n\n` +
        'Read my tasks and calendar first. Fixed times become events; work to be done becomes tasks, split over days if it is long or has a deadline.'
      : `Plan my ${span === 1 ? `day, ${day}` : `week, ${day} to ${addDays(day, span - 1)}`}. ` +
        'Read my tasks, calendar and habits, then give the open tasks, and habits due, that are marked for planning start times and lengths around what is fixed. ' +
        'Ask me first if something important is unclear.';
    plan(task + (known.length ? `\n\nAlso fixed (school lessons and followed calendars):\n${known.join('\n')}` : ''), !!words);
  }
</script>

<!-- A finger that rests asks Firefox for a menu, and the touch would end there. -->
<svelte:window
  onpointerdowncapture={() => (dragged = false)}
  onpointerdown={() => (chosen = null)}
  onpointermove={moved}
  onpointerup={release}
  onpointercancel={cancel}
  oncontextmenu={(e) => drag?.finger && e.preventDefault()}
/>

<div class="calendar" bind:clientWidth={width}>
  <form class="card quickadd" onsubmit={add}>
    <input bind:value={typed} oninput={() => (said = '')} placeholder="Add: “report tomorrow 9:00 1h”" aria-label="Add to the calendar" />
    <div class="row">
      <div class="segment" role="group" aria-label="Kind">
        <button type="button" aria-pressed={!asEvent} onclick={() => (asEvent = false)}>Task</button>
        <button type="button" aria-pressed={asEvent} onclick={() => (asEvent = true)}>Event</button>
      </div>
      <span class="spacer"></span>
      <button type="button" class="square" disabled={!typed.trim()} onclick={() => ask(1, typed.trim())} aria-label="Ask AI" title="Ask AI to put this into your plan"><Sparkles size={16} /></button>
      <button class="primary" disabled={!reading.title}><Plus size={16} />Add</button>
    </div>
    {#if typed && reading.title}
      <p class="muted">{reading.title} · {format(reading.day, { weekday: 'short', day: 'numeric', month: 'short' })}{reading.start ? ` · ${reading.start}` : ''}{reading.minutes ? ` · ${long(reading.minutes)}` : ''}</p>
    {:else if said}<p class="muted" role="status">{said}</p>{/if}
  </form>

  <div class="side">
    <div class="card">
      <div class="monthbar">
        <button class="ghost square" onclick={() => step(-1)} aria-label="Back"><ChevronLeft size={18} /></button>
        <strong>{format(wide ? `${shownMonth}-01` : day, { month: 'long', year: 'numeric' })}</strong>
        <button class="ghost" onclick={() => ((picked = null), (month = null))}>Today</button>
        <button class="ghost square" onclick={() => step(1)} aria-label="Forward"><ChevronRight size={18} /></button>
      </div>
      <div class="month">
        {#each week as d (d)}<small class="muted">{format(d, { weekday: 'narrow' })}</small>{/each}
        {#each wide ? weeks : week as d (d)}
          <button
            class={{ other: wide && !d.startsWith(shownMonth), today: d === today, picked: d === day, busy: busy.has(d) }}
            aria-pressed={d === day}
            aria-label={d}
            onclick={() => ((picked = d), (month = null))}>{+d.slice(8)}</button
          >
        {/each}
      </div>
    </div>

    <div class="card">
      <h2>{format(day, { weekday: 'long', day: 'numeric', month: 'long' })}</h2>
      {#each allDay as event, i (i)}
        <p class="allday">
          {#if event.assessment}
            <span class="pending-plan">
              {event.title}
              <small class="muted">{#each event.assessment.hours as slot (slot[0])}<span>{slot.join('–')}</span>{/each}</small>
              <a href="#school/exams/{day}">Open assessment plan</a>
            </span>
          {:else}
          <button class="name" disabled={fixed(event.kind)} onclick={() => (editing = { ...event, date: day, length: event.start ? minute(event.end) - minute(event.start) : 60 })}>
            {event.title}{#if event.start}<small class="muted"> {event.start}–{event.end}</small>{/if}
          </button>
          {/if}
          {#if !fixed(event.kind)}<button class="ghost square" onclick={() => remove(event)} aria-label="Delete {event.title}"><X size={14} /></button>{/if}
        </p>
      {/each}
      {#if free}
        <p class="big">{long(free.left)} <span class="muted">free</span></p>
        <div class="meter" aria-hidden="true">
          <i style:width="{(free.taken / (free.whole || 1)) * 100}%"></i>
          <i class="waiting" style:width="{(Math.min(free.waiting, free.left) / (free.whole || 1)) * 100}%"></i>
        </div>
        <p class="muted">{long(free.taken)} planned{free.waiting ? ` · ${long(free.waiting)} still without a time` : ''} · {long(free.asleep)} for sleep</p>
        {#if free.waiting > free.left}<p class="error">More to do than there is time for. Move something to another day.</p>{/if}
      {/if}
      <div class="row">
        <button onclick={() => ask(1)}><Sparkles size={16} />Plan day</button>
        <button onclick={() => ask(7)}><Sparkles size={16} />Plan week</button>
      </div>
      {#if overdue.length && day === today}
        <button class="wide" onclick={rollOver}><CalendarCheck size={16} />Move {overdue.length} unfinished to today</button>
      {/if}
    </div>

    {#if untimed.length}
      <div class="card">
        <h2>Any time <span>· {coarse ? 'hold, then drag onto the day' : 'drag onto the day'}</span></h2>
        <ul>
          {#each untimed as todo (todo.id)}
            <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
            <li
              class={['line', 'loose', { lifted: drag?.active && drag.key === `task${todo.id}` }]}
              onpointerdown={(e) => press(e, { ...todo, kind: 'task', key: `task${todo.id}`, from: 0, to: todo.minutes || LENGTH }, 'place')}
              onclickcapture={(e) => dragged && e.stopPropagation()}
            >
              <input type="checkbox" class="pri{todo.priority}" checked={todo.done} onchange={() => tick(todo)} aria-label="Done: {todo.title}" />
              <button class={['text', { done: todo.done }]} onclick={() => (editing = { ...todo, kind: 'task', date: day, start: '', length: todo.minutes })}>{todo.title}</button>
              {#if todo.minutes}<span class="muted">{long(todo.minutes)}</span>{/if}
            </li>
          {/each}
        </ul>
      </div>
    {/if}

    {#if habits.length}
      <div class="card">
        <h2>Habits</h2>
        <div class="chips">
          {#each habits as habit (habit.id)}
            <span class={['chip', 'habitchip', { on: habit.done }]} style:--habit={COLORS[habit.color]}><Flame size={13} />{habit.name}{habit.done ? ' ✓' : ''}</span>
          {/each}
        </div>
      </div>
    {/if}
  </div>

  <div class="card main">
    {#if problem}<p class="error" role="alert">{problem}</p>{/if}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="timeline" bind:this={grid} style:height="{(last - first) * HOUR}rem">
      {#each Array.from({ length: last - first }, (_, i) => first + i) as hour (hour)}
        <div class={['hour', { night: hour * 60 < wake || hour * 60 >= sleep }]} style:top="{(hour - first) * HOUR}rem" style:height="{HOUR}rem"><span class="muted">{clock(hour * 60)}</span></div>
      {/each}
      <div class="blocks">
        {#if day === today && now() >= first * 60 && now() <= last * 60}<div class="nowline" style:top="{((now() - first * 60) / 60) * HOUR}rem"></div>{/if}
        {#each blocks as block (block.key)}
          <div
            class={['block', block.kind, { done: block.done, maybe: block.maybe, cancelled: block.cancelled, changed: block.was || block.note, short: block.to - block.from < 45, dragged: block.dragged, chosen: block === handled }]}
            style:--habit={block.kind === 'habit' ? COLORS[block.color] : null}
            style:top="{((block.from - first * 60) / 60) * HOUR}rem"
            style:height="{(Math.max(block.to - block.from, SHORTEST) / 60) * HOUR}rem"
            style:left="{(block.column / block.columns) * 100}%"
            style:width="{100 / block.columns}%"
            role="button"
            tabindex="0"
            aria-label="{block.title}, {clock(block.from)} to {clock(block.to)}"
            title="{block.title} · {clock(block.from)}–{clock(block.to)}"
            onpointerdown={(e) => press(e, block, 'move')}
            onclick={(e) => dragged || e.target.closest('input, button') || open(block)}
            onkeydown={(e) => e.key === 'Enter' && e.target === e.currentTarget && open(block)}
          >
            {#if block.kind === 'habit'}<HabitMark habit={block} {day} set={(value) => mark(block, value)} />{/if}
            {#if block.kind === 'task'}<input type="checkbox" class="pri{block.priority}" checked={block.done} onchange={() => tick(block)} aria-label="Done: {block.title}" />{/if}
            <span>{block.title}<small>{clock(block.from)}–{clock(block.to)}{block.feed ? ` · ${block.feed}` : ''}</small></span>
            {#if !fixed(block.kind)}<i class="resize" onpointerdown={(e) => press(e, block, 'size')}></i>{/if}
          </div>
        {/each}
        {#if handled}
          {@const at = (minutes) => `${((minutes - first * 60) / 60) * HOUR}rem`}
          <i class="handle start" style:top={at(handled.from)} style:left="{((handled.column + 1) / handled.columns) * 100}%" onpointerdown={(e) => press(e, handled, 'start')}></i>
          <i class="handle end" style:top={at(handled.to)} style:left="{(handled.column / handled.columns) * 100}%" onpointerdown={(e) => press(e, handled, 'size')}></i>
        {/if}
      </div>
      {#if inHand}
        <b class="at" style:top="{((inHand.from - first * 60) / 60) * HOUR}rem">{clock(inHand.from)}</b>
        <b class="at" style:top="{((inHand.to - first * 60) / 60) * HOUR}rem">{clock(inHand.to)}</b>
      {/if}
    </div>
    <p class="muted">{coarse ? 'Hold a block to lift it, then move it or pull its round handles.' : 'Drag to move, pull the lower edge to resize.'} Tap to edit.{data.connected ? ' Changes go to Google Calendar.' : ''}</p>
  </div>
</div>

{#if drag?.mode === 'place' && drag.active && (drag.moved || drag.lifted) && drag.start == null}
  <div class="carried" style:left="{drag.px}px" style:top="{drag.py}px">{drag.block.title}</div>
{/if}

{#if revising}
  <LessonEdit item={revising} day={revising.day} reload={loadSchool} close={() => (revising = null)} />
{:else if editing}
  <div class="modal" role="presentation" onclick={(e) => e.target === e.currentTarget && (editing = null)}>
    <form class="card sheet" onsubmit={save}>
      {#if fixed(editing.kind)}
        <strong>{editing.title}</strong>
        <p class="muted">{editing.start}–{clock(editing.to)} · {editing.kind === 'school' ? editing.feed : `from ${editing.feed}, which is read only`}</p>
        {#if editing.cancelled}<p>Cancelled.</p>{:else if editing.was}<p>Usually {editing.was}</p>{/if}
        {#if editing.note}<p class="muted">{editing.note}</p>{/if}
        {#if editing.maybe}<p class="muted">It may not be yours, so it is not counted as busy.</p>{/if}
        <div class="row">
          {#if editing.lesson}<button type="button" class="primary" onclick={() => { revising = editing; editing = null; }}>Change this day</button>{/if}
          {#if editing.maybe}<button type="button" class="primary" onclick={() => choose(editing, true)}>It is mine</button>{/if}
          {#if editing.source}<button type="button" onclick={() => choose(editing, false)}>Not for me</button>{/if}
          <button type="button" onclick={() => (editing = null)}>Close</button>
        </div>
      {:else}
        <label>Title<input bind:value={editing.title} disabled={editing.kind === 'habit'} required /></label>
        <div class="when">
          <label class="day">Day<input type="date" bind:value={editing.date} disabled={editing.kind === 'habit'} required /></label>
          <label>Start<input type="time" bind:value={editing.start} /></label>
          <label>Minutes<input type="number" min="0" max="1440" bind:value={editing.length} /></label>
        </div>
        <div class="row">
          <button class="primary">Save</button>
          <button type="button" onclick={() => (editing = null)}>Cancel</button>
          <span class="spacer"></span>
          <button type="button" class="danger" onclick={() => remove(editing)}><Trash2 size={16} />{editing.kind === 'habit' ? 'Remove time' : 'Delete'}</button>
        </div>
      {/if}
    </form>
  </div>
{/if}

<style>
  .pending-plan small { display: flex; flex-wrap: wrap; gap: 0.15rem 0.7rem; }
  .pending-plan small span { white-space: nowrap; }
  .pending-plan { display: grid; gap: 0.3rem; line-height: 1.5; min-width: 0; white-space: normal; }
</style>
