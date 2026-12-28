<script>
  import { CalendarOff, Check, ExternalLink, EyeOff, KeyRound, ListPlus, RefreshCw, Trash2 } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import { format } from '../lib/dates.js';
  import { ago } from '../lib/ago.js';
  import * as prefs from '../lib/prefs.js';

  let { today, refresh } = $props();

  const school = $derived(cache.school);
  const settings = $derived(school?.settings);
  const table = $derived(school?.timetable);
  let busy = $state(false);
  let problem = $state('');
  let editing = $state(null);
  let cookie = $state('');
  let host = $state('');
  let added = $state([]);
  let off = $state({ from: '', to: '', name: '' });
  const weekday = $derived((new Date(`${today}T12:00`).getDay() + 6) % 7);
  let shownDay = $state(null);
  const day = $derived(shownDay ?? (weekday < 5 ? weekday : 0));

  const classes = ['10', '11', '12'].flatMap((n) => ['a', 'b', 'c', 'd', 'e'].map((c) => n + c));
  const days = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday'];

  async function load() {
    cache.school = await api('GET', 'school');
    host = cache.school.settings.stuudium || 'htg.ope.ee';
  }
  $effect(() => {
    refresh;
    load().catch(() => {});
  });

  async function fetchNow() {
    busy = true;
    problem = '';
    try {
      cache.school = await api('POST', 'school/refresh');
    } catch (error) {
      problem = error.message;
    }
    busy = false;
  }

  async function change(fields) {
    problem = '';
    try {
      await prefs.set('school', fields);
      await load();
    } catch (error) {
      problem = error.message;
    }
  }

  async function chooseClass(event) {
    await change({ class: event.currentTarget.value });
    if (event.currentTarget.value) await fetchNow();
  }

  const key = (l) => `${l.name}|${l.teacher}`;
  const hidden = $derived(new Set(settings?.hidden ?? []));
  const lessons = $derived(
    days.map((_, d) => {
      const periods = new Map();
      for (const l of table?.lessons ?? []) {
        if (l.weekday !== d || hidden.has(key(l))) continue;
        if (!periods.has(l.period)) periods.set(l.period, []);
        periods.get(l.period).push(l);
      }
      return [...periods.entries()].sort((a, b) => a[0] - b[0]);
    }),
  );
  const dated = $derived(school?.stuudium?.grades?.filter((g) => g.day) ?? []);
  // A whole course's grade has no day.
  const overall = $derived(school?.stuudium?.grades?.filter((g) => !g.day) ?? []);
  const nextOff = $derived(settings?.off.find((o) => o.to >= today));

  function hide(lesson) {
    if (confirm(`Hide “${lesson.name}”${lesson.teacher ? ` with ${lesson.teacher}` : ''}? For groups you are not in.`)) change({ hidden: [...settings.hidden, key(lesson)] });
    editing = null;
  }

  async function saveCookie(event) {
    event.preventDefault();
    problem = '';
    try {
      await change({ stuudium: host.trim() });
      if (problem) return;
      if (cookie.trim()) await api('PUT', 'school/stuudium', { cookie });
      cookie = '';
      await fetchNow();
    } catch (error) {
      problem = error.message;
    }
  }

  async function forget() {
    await api('PUT', 'school/stuudium', { cookie: '' });
    await load();
  }

  async function addTask(work, i) {
    await api('POST', 'todos', { title: `${work.subject}: ${work.text}`.slice(0, 200), due: work.due, list: 'school' });
    added = [...added, i];
  }

  async function addOff(event) {
    event.preventDefault();
    await change({ off: [...settings.off, { from: off.from, to: off.to || off.from, name: off.name || 'Day off' }].sort((a, b) => a.from.localeCompare(b.from)) });
    off = { from: '', to: '', name: '' };
  }

  const short = (d) => format(d, { day: 'numeric', month: 'short' });
</script>

<div class="row top-row">
  <label class="field class">Class
    <select value={settings?.class ?? ''} onchange={chooseClass}>
      <option value="">not set</option>
      {#each classes as c (c)}<option value={c}>{c}</option>{/each}
    </select>
  </label>
  <span class="spacer"></span>
  <button onclick={fetchNow} disabled={busy || !(settings?.class || settings?.stuudium)}><RefreshCw size={16} />{busy ? 'Fetching…' : 'Refresh'}</button>
</div>

{#if problem}<p class="error" role="alert">{problem}</p>{/if}
{#each Object.entries(school?.errors ?? {}) as [source, why] (source)}<p class="error">{source}: {why}</p>{/each}

{#if nextOff && settings?.class}
  <p class="muted icon"><CalendarOff size={15} />{nextOff.from <= today ? `No school: ${nextOff.name} until ${short(nextOff.to)}` : `${nextOff.name} from ${short(nextOff.from)}`}</p>
{/if}

{#if table}
  <section class="card">
    <h2>Timetable <span>· {table.period}</span></h2>
    <div class="segment wide days" role="group" aria-label="Day">
      {#each days as name, d (name)}
        <button aria-pressed={day === d} onclick={() => (shownDay = d)}>{name.slice(0, 3)}</button>
      {/each}
    </div>
    <div class="week">
      {#each days as name, d (name)}
        <div class={['column', { picked: day === d, today: weekday === d }]}>
          <h3>{name}</h3>
          <ol>
            {#each lessons[d] as [period, list] (period)}
              <li>
                <span class="period">{period}</span>
                <div class="slot">
                  {#each list as lesson, i (i)}
                    <button class="lesson" onclick={() => (editing = editing === lesson ? null : lesson)} aria-expanded={editing === lesson}>
                      <span class="time">{lesson.start}–{lesson.end}</span>
                      <strong>{lesson.name}</strong>
                      <span class="muted">{[lesson.room, lesson.teacher].filter(Boolean).join(' · ')}</span>
                    </button>
                    {#if editing === lesson}<button class="small" onclick={() => hide(lesson)}><EyeOff size={14} />Not my group</button>{/if}
                  {/each}
                </div>
              </li>
            {:else}
              <li class="muted">No lessons.</li>
            {/each}
          </ol>
        </div>
      {/each}
    </div>
    <label class="inline"><input type="checkbox" checked={settings.in_calendar} onchange={(e) => change({ in_calendar: e.currentTarget.checked })} />Show lessons in the calendar and plan around them</label>
    {#if settings.hidden.length}
      <details>
        <summary class="muted">{settings.hidden.length} hidden groups</summary>
        <ul>
          {#each settings.hidden as h (h)}
            <li class="line"><span class="text">{h.replace('|', ' · ')}</span><button class="small" onclick={() => change({ hidden: settings.hidden.filter((x) => x !== h) })}>Show</button></li>
          {/each}
        </ul>
      </details>
    {/if}
  </section>
{:else if settings?.class}
  <section class="card"><p class="muted">{busy ? 'Fetching the timetable…' : 'No timetable yet: press Refresh.'}</p></section>
{:else if settings}
  <section class="card"><p class="muted">Choose your class to see the Treffner timetable, the infoleht and days off.</p></section>
{/if}

{#if school?.stuudium?.homework?.length || school?.stuudium?.grades?.length}
  <section class="card">
    <h2>Homework <span>· from Stuudium {ago(school.stuudium.fetched)} ago</span></h2>
    <ul>
      {#each school.stuudium.homework as work, i (i)}
        <li class="line">
          <span class="text"><strong>{work.subject}</strong> <span class="muted">· {format(work.due, { weekday: 'short', day: 'numeric', month: 'short' })}</span><br />{work.text}</span>
          {#if added.includes(i)}<span class="badge good"><Check size={13} />task</span>
          {:else}<button class="ghost square" onclick={() => addTask(work, i)} aria-label="Add as a task" title="Add as a task"><ListPlus size={17} /></button>{/if}
        </li>
      {:else}
        <li class="muted">No homework ahead.</li>
      {/each}
    </ul>
    {#if dated.length}
      <h2>Latest grades</h2>
      <ul>
        {#each dated.slice(0, 10) as grade, i (i)}
          <li class="line"><span class="grade">{grade.grade}</span><span class="text">{grade.subject}{#if grade.note}<span class="muted"> · {grade.note}</span>{/if}</span><span class="muted">{short(grade.day)}</span></li>
        {/each}
      </ul>
    {/if}
    {#if overall.length}
      <h2>Course grades</h2>
      <ul>
        {#each overall as grade, i (i)}
          <li class="line"><span class="grade">{grade.grade}</span><span class="text">{grade.subject}{#if grade.note}<span class="muted"> · {grade.note}</span>{/if}</span></li>
        {/each}
      </ul>
    {/if}
  </section>
{/if}

{#if school?.infoleht?.length}
  <section class="card">
    <h2>Infoleht</h2>
    {#each school.infoleht as sheet, i (sheet.url)}
      <details class="sheet-item" open={i === 0}>
        <summary>{sheet.title}</summary>
        <div class="text-body">{sheet.text}</div>
        <p><a href={sheet.url} target="_blank" rel="noopener noreferrer" class="icon"><ExternalLink size={14} />On the school's site</a></p>
      </details>
    {/each}
  </section>
{/if}

{#if settings}
  <details class="card" open={Boolean(school.errors?.Stuudium)}>
    <summary class="icon"><KeyRound size={16} />Stuudium
      {#if school.errors?.Stuudium}<span class="badge bad">needs you</span>
      {:else if school.cookie_set && school.stuudium.fetched}<span class="badge good">connected</span>{/if}
    </summary>
    <form class="sheet" onsubmit={saveCookie}>
      {#if school.cookie_set && school.renews === true}
        <p class="muted">Trove signs itself back in when the session runs out.</p>
      {:else if school.cookie_set && school.renews === false}
        <p class="error">These cookies cannot renew themselves: when the session runs out you will have to paste again. See the first step below.</p>
      {/if}
      <p class="muted">Stuudium has no personal API, so Trove reads your pages the way your browser does, with its cookies. They are kept on your server and sent only to Stuudium.</p>
      <ol class="muted steps">
        <li>Sign in to Stuudium in your usual browser with <strong>“Logi mind tulevikus automaatselt sisse”</strong> ticked. Stuudium offers it once you have signed in from that browser on a few different days.</li>
        <li>Open the developer tools → Network, tick “Preserve log”, and go to <code>htg.ope.ee/auth/</code></li>
        <li>Click that first request and copy its whole “Cookie” request header here.</li>
      </ol>
      <label class="field">Your school's Stuudium<input bind:value={host} placeholder="htg.ope.ee" autocapitalize="off" /></label>
      <label class="field">Cookie<textarea rows="3" bind:value={cookie} placeholder={school.cookie_set ? 'kept; paste to replace' : '_stdmss=…; __stclid=…; …'} autocomplete="off"></textarea></label>
      <div class="row">
        <button class="primary" disabled={busy}>Save and fetch</button>
        {#if school.cookie_set}<button type="button" class="danger" onclick={forget}>Forget the cookie</button>{/if}
      </div>
    </form>
  </details>

  <details class="card">
    <summary class="icon"><CalendarOff size={16} />Days off</summary>
    <ul>
      {#each settings.off as o, i (i)}
        <li class="line">
          <span class="text">{o.name}<span class="muted own-line">{short(o.from)}{o.to !== o.from ? ` – ${short(o.to)}` : ''} {o.to.slice(0, 4)}</span></span>
          <button class="ghost square" onclick={() => change({ off: settings.off.filter((_, j) => j !== i) })} aria-label="Remove {o.name}"><Trash2 size={15} /></button>
        </li>
      {/each}
    </ul>
    <form class="sheet off-form" onsubmit={addOff}>
      <div class="off-fields">
        <label class="field">From<input type="date" bind:value={off.from} required /></label>
        <label class="field">To<input type="date" bind:value={off.to} min={off.from} /></label>
      </div>
      <label class="field">What<input bind:value={off.name} placeholder="Day off" /></label>
      <div class="row"><button>Add</button></div>
    </form>
  </details>
{/if}

<style>
  .top-row {
    margin-top: 0;
    align-items: flex-end;
  }
  .class select {
    width: 8rem !important;
  }
  summary {
    cursor: pointer;
    padding: 0.25rem 0;
  }
  .steps {
    margin: 0;
    padding-left: 1.2rem;
    display: grid;
    gap: 0.45rem;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }
  .own-line {
    display: block;
  }
  .week ol {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .week li {
    display: flex;
    gap: 0.5rem;
    padding: 0.4rem 0;
  }
  .week h3 {
    display: none;
  }
  .column {
    display: none;
    min-width: 0;
  }
  .column.picked {
    display: block;
  }
  .period {
    flex: none;
    width: 1.1rem;
    color: var(--muted);
    font-size: 0.8rem;
    padding-top: 0.3rem;
  }
  .slot {
    flex: 1;
    min-width: 0;
    display: grid;
    gap: 0.3rem;
  }
  .lesson {
    display: grid;
    width: 100%;
    height: auto;
    justify-content: stretch;
    text-align: left;
    white-space: normal;
    padding: 0.3rem 0.55rem;
    gap: 0;
    border: 0;
    border-left: 3px solid var(--school);
    border-radius: 6px;
    background: color-mix(in srgb, var(--school) 10%, transparent);
    overflow-wrap: anywhere;
  }
  .lesson .time {
    font-size: 0.75rem;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }
  .lesson strong {
    font-weight: 600;
    font-size: 0.9rem;
  }
  .lesson .muted {
    font-size: 0.78rem;
  }
  /* A whole week side by side where there is room. */
  @media (min-width: 72rem) {
    .segment.days {
      display: none;
    }
    .week {
      display: grid;
      grid-template-columns: repeat(5, minmax(0, 1fr));
      gap: 0.6rem;
    }
    .column {
      display: block;
    }
    .week h3 {
      display: block;
      margin-top: 0;
    }
    .column.today h3 {
      color: var(--accent);
    }
    .period {
      display: none;
    }
  }
  .grade {
    flex: none;
    width: 1.75rem;
    text-align: center;
    font-weight: 700;
  }
  .text-body {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    padding: 0.5rem 0;
  }
  .off-fields {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 0.6rem;
  }
</style>
