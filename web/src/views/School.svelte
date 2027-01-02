<script>
  import ExamPlan from './ExamPlan.svelte';
  import LessonEdit from './LessonEdit.svelte';
  let revising = $state(null);
  import { CalendarOff, Check, ExternalLink, Eye, EyeOff, KeyRound, ListPlus, Puzzle, RefreshCw, Sparkles, Trash2 } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import { addDays, format } from '../lib/dates.js';
  import { since } from '../lib/ago.js';
  import * as prefs from '../lib/prefs.js';
  import ModelPicker from './ModelPicker.svelte';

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
  const day = $derived(Math.min(shownDay ?? (week === 'exams' ? Math.max(0, dates.indexOf(chosenPlan)) : weekday < 5 ? weekday : 0), dates.length - 1));
  // This week, next week, the selected assessment dates, or the usual timetable.
  const linkedDay = location.hash.match(/^#school\/exams\/(\d{4}-\d\d-\d\d)$/)?.[1];
  let chosenWeek = $state(linkedDay ? 'exams' : undefined);
  const week = $derived(chosenWeek === undefined ? (weekday < 5 ? 0 : 1) : chosenWeek);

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
    // The event forgets its element once we wait.
    const { value } = event.currentTarget;
    await change({ class: value });
    if (value) await fetchNow();
  }

  const key = (l) => `${l.name}|${l.teacher}`;
  const hidden = $derived(new Set(settings?.hidden ?? []));
  const usual = $derived((table?.lessons ?? []).filter((l) => !hidden.has(key(l))).map((lesson) => ({ lesson })));
  // Each day of the shown week as it will be.
  let addingExam = $state('');
  let chosenPlan = $state(linkedDay ?? '');
  const plans = $derived.by(() => {
    const groups = new Map();
    for (const item of school?.weeks ?? []) {
      if (!item.assessment && !item.lessons.some((l) => l.lesson.exam)) continue;
      const key = item.assessment?.from ?? item.day;
      if (!groups.has(key)) groups.set(key, []);
      groups.get(key).push(item.day);
    }
    return [...groups.values()];
  });
  const selected = $derived(plans.find((p) => p.includes(chosenPlan)) ?? plans.find((p) => p.at(-1) >= today) ?? plans.at(-1) ?? []);
  const dates = $derived(week === 'exams' ? selected : days.map((_, d) => (week === null || !school?.monday ? '' : addDays(school.monday, week * 7 + d))));
  const labels = $derived(week === 'exams' ? dates.map((d) => format(d, { weekday: 'long' })) : days);
  function closeExam(saved) {
    addingExam = '';
    if (saved) {
      chosenPlan = saved;
      chosenWeek = 'exams';
      shownDay = Math.max(0, selected.indexOf(saved));
    }
  }
  const real = $derived(dates.map((date) => school?.weeks?.find((w) => w.day === date)));
  const lessons = $derived(
    dates.map((_, d) => {
      const periods = new Map();
      const list = week === null ? usual.filter((l) => l.lesson.weekday === d) : (real[d]?.lessons ?? []);
      for (const l of list) {
        const { period } = l.lesson;
        const slot = period || l.lesson.start;
        if (!periods.has(slot)) periods.set(slot, []);
        periods.get(slot).push(l);
      }
      return [...periods.entries()].sort((a, b) => a[1][0].lesson.start.localeCompare(b[1][0].lesson.start));
    }),
  );
  const assessment = $derived(real.find((d) => d?.assessment)?.assessment);
  const initialDate = $derived(week === 'exams' || real[day]?.assessment ? dates[day] : assessment?.from);
  const different = (d) => !!real[d] && (real[d].notes.length > 0 || real[d].lessons.some((l) => l.was || l.cancelled || l.note));
  // What the timetable says instead of this lesson, as far as it differs.
  function before({ lesson, was }) {
    if (!was) return '';
    const parts = [was.start === lesson.start && was.end === lesson.end ? '' : `${was.start}–${was.end}`];
    for (const part of ['name', 'room', 'teacher']) if (was[part] !== lesson[part]) parts.push(was[part]);
    return parts.filter(Boolean).join(' · ');
  }
  const homework = $derived(school?.stuudium?.homework ?? []);
  let allWork = $state(false);
  const later = $derived(homework.slice(6));
  const nextOff = $derived(settings?.off.find((o) => o.to >= today));

  let sorting = $state(false);
  let all = $state(false);
  const upcoming = $derived(school?.events?.filter((e) => e.shown) ?? []);
  // Each name once: your word about it covers all its days.
  const others = $derived([...new Map((school?.events ?? []).filter((e) => !e.shown).reverse().map((e) => [e.title, e])).values()].reverse());

  async function choose(event, show) {
    problem = '';
    try {
      await api('POST', 'school/choose', { title: event.title, show });
      await load();
    } catch (error) {
      problem = error.message;
    }
  }

  async function sortNow() {
    sorting = true;
    problem = '';
    try {
      await api('POST', 'school/sort');
      await load();
    } catch (error) {
      problem = error.message;
    }
    sorting = false;
  }

  async function personal(fields) {
    await change(fields);
    if (!problem && settings.model.model) await sortNow();
  }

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
    if (!confirm('Sign Trove out of Stuudium? The add-on stops working too, until you add it again.')) return;
    await api('PUT', 'school/stuudium', { cookie: '' });
    await load();
  }

  // The add-on is for desktop browsers of Firefox's family.
  const takesAddons = /Firefox/.test(navigator.userAgent) && !/Android|Mobile/.test(navigator.userAgent);
  const seen = $derived(school?.addon && Date.parse(`${school.addon.replace(' ', 'T')}Z`) / 1000);
  // It reports to Trove as soon as it is in.
  let adding = $state(false);
  async function waitForAddon() {
    adding = true;
    for (let tries = 0; tries < 60 && adding && !(school?.addon && !school.signed_out); tries++) {
      await new Promise((done) => setTimeout(done, 3000));
      await load().catch(() => {});
    }
    adding = false;
  }
  $effect(() => () => (adding = false));

  async function addTask(work, i) {
    await api('POST', 'school/homework', work);
    added = [...added, i];
  }

  async function addOff(event) {
    event.preventDefault();
    await change({ off: [...settings.off, { from: off.from, to: off.to || off.from, name: off.name || 'Day off' }].sort((a, b) => a.from.localeCompare(b.from)) });
    off = { from: '', to: '', name: '' };
  }

  const short = (d) => format(d, { day: 'numeric', month: 'short' });
</script>

{#if addingExam}
  <ExamPlan dates={school.weeks} group={settings.class} initial={addingExam} reload={load} close={closeExam} />
{:else if revising}
  <LessonEdit {...revising} reload={load} close={() => (revising = null)} />
{/if}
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
{#each Object.entries(school?.errors ?? {}) as [source, why] (source)}
  <p class="error">{why.startsWith(source) ? why : `${source}: ${why}`}{#if source === 'Stuudium' && school.signed_out}. {school.addon ? 'Sign in to Stuudium in your browser and Trove follows by itself.' : 'See Stuudium below.'}{/if}</p>
{/each}

{#if nextOff && settings?.class && !school.weeks.some((d) => d.assessment && d.day >= nextOff.from && d.day <= nextOff.to)}
  <p class="muted icon"><CalendarOff size={15} />{nextOff.from <= today ? `No school: ${nextOff.name} until ${short(nextOff.to)}` : `${nextOff.name} from ${short(nextOff.from)}`}</p>
{/if}

<div class="school-grid">
{#if settings?.class}
  <section class="card timetable">
    <h2>Timetable {#if table && week !== 'exams' && !assessment}<span>· {table.period}</span>{/if}</h2>
    {#if school.new_timetable}
      <details class="news">
        <summary>The school changed the timetable {since(school.new_timetable.at)}</summary>
        <ul>
          {#each school.new_timetable.lessons as l (`${l.weekday}-${l.period}`)}
            <li>{days[l.weekday]}, lesson {l.period}: {l.now || 'nothing'} <span class="muted">was {l.was || 'nothing'}</span></li>
          {/each}
        </ul>
      </details>
    {/if}
    <div class="segment wide weeks" role="group" aria-label="Which week">
      {#each [[0, 'This week'], [1, 'Next week'], ['exams', 'Exams'], [null, 'Usual']] as [which, name] (name)}
        <button aria-pressed={week === which} onclick={() => { chosenWeek = which; shownDay = null; }}>{name}</button>
      {/each}
    </div>
    {#if week === 'exams' || assessment}
      <div class="exam-head">
        <div class="row">
          {#if week === 'exams' && plans.length}
            <select aria-label="Assessment dates" value={selected[0]} onchange={(e) => { chosenPlan = e.currentTarget.value; shownDay = 0; }}>
              {#each plans as p (p[0])}
                <option value={p[0]}>{short(p[0])}{p.length > 1 ? ' – ' + short(p.at(-1)) : ''}</option>
              {/each}
            </select>
          {:else}
            <strong>Assessments</strong>
          {/if}
          <button class="small row-end" onclick={() => (addingExam = initialDate || today)}>Add exam</button>
        </div>
        {#if assessment}
          {#if !assessment.source}
            <p>Full assessment plan not found yet.</p>
          {:else if week === 'exams'}
            <p>Assessment plan · {assessment.source}</p>
          {/if}
          <div class="hours" aria-label="Assessment slots">
            {#each assessment.hours as [start,end] (start)}<span>{start}–{end}</span>{/each}
          </div>
        {:else if !dates.length}
          <p class="muted">No assessment dates yet. You can add exams or paste a plan.</p>
        {/if}
      </div>
    {:else if !table}
      <p class="muted">{busy ? 'Fetching the timetable…' : 'No timetable yet. Press Refresh.'}</p>
    {/if}
    {#if labels.length > 1}
      <div class="segment wide days" role="group" aria-label="Day">
        {#each labels as name, d (d)}
          <button aria-pressed={day === d} onclick={() => (shownDay = d)}>{labels.length > 5 ? short(dates[d]).replace(/[^0-9]/g, '') : name.slice(0, 3)}{#if different(d)}<i class="mark" title="Different from usual"></i>{/if}</button>
        {/each}
      </div>
    {/if}
    <div class={['week', { six: labels.length === 6 }]}>
      {#each labels as name, d (d)}
        <div class={['column', { picked: day === d, today: dates[d] === today }]}>
          <h3>{name}</h3>
          {#if dates[d]}<p class="muted date">{short(dates[d])}</p>{/if}
          {#each real[d]?.notes ?? [] as note, i (i)}<p class="said">{note}</p>{/each}
          <ol>
            {#each lessons[d] as [period, list] (period)}
              <li>
                <span class="period">{list[0].lesson.period || '+'}</span>
                <div class="slot">
                  {#each list as item, i (i)}
                    {@const lesson = item.lesson}
                    <button class={['lesson', { exam: lesson.exam, cancelled: item.cancelled, changed: item.was || item.note }]} onclick={() => (editing = editing === lesson ? null : lesson)} aria-expanded={editing === lesson}>
                      <span class="time">{lesson.start}–{lesson.end}</span>
                      <strong>{#if lesson.exam}<span class="exam-label">Exam ·</span>{' '}{/if}{lesson.name}</strong>
                      <span class="muted">{[lesson.room, lesson.teacher].filter(Boolean).join(' · ')}</span>
                      {#if item.cancelled}<span class="was">Cancelled</span>{:else if before(item)}<span class="was">was {before(item)}</span>{/if}
                    </button>
                    {#if item.note}<p class="said">{item.note}</p>{/if}
                    {#if item.manual}<span class="was">{item.id.startsWith('exam-') ? 'Added by you' : 'Changed by you'}</span>{/if}
                    {#if editing === lesson}
                      {#if dates[d]}<button class="small" onclick={() => (revising = { item, day: dates[d] })}>Change this day</button>{/if}
                      {#if !item.id?.startsWith('exam-')}<button class="small" onclick={() => hide(item.was ?? lesson)}><EyeOff size={14} />Not my group</button>{/if}
                    {/if}
                  {/each}
                </div>
              </li>
            {:else}
              <li class="muted">{real[d]?.assessment ? (real[d].assessment.source ? 'No sessions.' : 'Awaiting plan.') : dates[d] && !real[d] ? 'No school.' : 'No lessons.'}</li>
            {/each}
          </ol>
        </div>
      {/each}
    </div>
    <label class="inline"><input type="checkbox" checked={settings.in_calendar} onchange={(e) => change({ in_calendar: e.currentTarget.checked })} />Show lessons and exams in the calendar and plan around them</label>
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
{:else if settings}
  <section class="card"><p class="muted">Choose your class to see the Treffner timetable, the infoleht and days off.</p></section>
{/if}

{#if settings}
  <section class="card homework">
    <h2>Homework <span>· Stuudium {#if school.stuudium?.fetched}· {since(school.stuudium.fetched)}{/if}</span></h2>
    <label class="inline"><input type="checkbox" checked={settings.homework_tasks} onchange={(e) => change({ homework_tasks: e.currentTarget.checked })} />Add new homework to Tasks</label>
    <ul>
      {#each allWork ? homework : homework.slice(0, 6) as work, i (i)}
        <li class="line">
          <span class="text"><strong>{work.subject}</strong> <span class="muted">· {format(work.due, { weekday: 'short', day: 'numeric', month: 'short' })}</span><br />{work.text}</span>
          {#if work.task || added.includes(i)}<span class="badge good"><Check size={13} />task</span>
          {:else}<button class="ghost square" onclick={() => addTask(work, i)} aria-label="Add as a task" title="Add as a task"><ListPlus size={17} /></button>{/if}
        </li>
      {:else}
        {#if school.stuudium?.fetched}<li class="muted">No homework ahead.</li>{/if}
      {/each}
    </ul>
    {#if later.length}
      <button class="small" aria-expanded={allWork} onclick={() => (allWork = !allWork)}>
        {allWork ? 'Show fewer' : `Show all ${homework.length} assignments`}
      </button>
    {/if}
  </section>
{/if}

{#if school?.events?.length || school?.infoleht?.length}
  <section class="card coming">
    <h2>Coming up <span>· Stuudium and the infoleht</span></h2>
    <ul>
      {#each all ? upcoming : upcoming.slice(0, 8) as event, i (i)}
        <li class="line soon">
          <span class="date-col">{format(event.day, { weekday: 'short', day: 'numeric', month: 'short' })}{#if event.start}<span class="muted">{event.start}</span>{/if}</span>
          <span class="text">{event.title}{#if event.source === 'Infoleht'}<span class="badge">infoleht</span>{/if}</span>
          <span class="acts">
            {#if event.maybe}<button class="ghost square" onclick={() => choose(event, true)} aria-label="It is mine: {event.title}" title="It is mine"><Check size={16} /></button>{/if}
            <button class="ghost square" onclick={() => choose(event, false)} aria-label="Not for me: {event.title}" title="Not for me"><EyeOff size={16} /></button>
          </span>
        </li>
      {:else}
        <li class="muted">Nothing coming up.</li>
      {/each}
    </ul>
    {#if upcoming.length > 8}<button class="small" onclick={() => (all = !all)}>{all ? 'Show fewer' : `Show all ${upcoming.length}`}</button>{/if}
    {#if others.length}
      <details>
        <summary class="muted">{others.length} not for you</summary>
        <ul>
          {#each others as event, i (i)}
            <li class="line soon">
              <span class="date-col">{format(event.day, { day: 'numeric', month: 'short' })}</span>
              <span class="text">{event.title}</span>
              <button class="ghost square" onclick={() => choose(event, true)} aria-label="Show {event.title}" title="Show it"><Eye size={16} /></button>
            </li>
          {/each}
        </ul>
      </details>
    {/if}
    <details open={!settings.model.model}>
      <summary class="icon"><Sparkles size={16} />What concerns you</summary>
      <div class="sheet">
        <p class="muted">A model reads the calendar titles and each new infoleht, hides what is for others and adds the infoleht's dates. It is told your class, what you write here and your planner memory.</p>
        <ModelPicker value={settings.model} set={(model) => personal({ model })} none="Off: show the whole calendar" />
        <label class="field">You also take part in<input value={settings.mine} onchange={(e) => personal({ mine: e.currentTarget.value })} placeholder="choir, folk dance, maths olympiad…" /></label>
        {#if settings.model.model}<div class="row"><button onclick={sortNow} disabled={sorting}><RefreshCw size={16} />{sorting ? 'Reading…' : 'Read what is new'}</button></div>{/if}
      </div>
    </details>
  </section>
{/if}

{#if school?.infoleht?.length}
  <section class="card bulletins">
    <h2>{school.infoleht.length === 1 ? 'Infoleht' : 'Infolehed'}</h2>
    {#each school.infoleht as sheet, i (sheet.url)}
      <details class="sheet-item">
        <summary>{sheet.title}{#if i === 0 && school.infoleht.length > 1} <span class="badge">Latest</span>{/if}</summary>
        <div class="text-body">{sheet.text}</div>
        <p><a href={sheet.url} target="_blank" rel="noopener noreferrer" class="icon"><ExternalLink size={14} />On the school's site</a></p>
      </details>
    {/each}
  </section>
{/if}

{#if settings}
  <div class="school-controls">
  <details class="card" open={Boolean(school.errors?.Stuudium) || adding}>
    <summary class="icon"><KeyRound size={16} />Stuudium
      {#if school.errors?.Stuudium || (school.addon && school.signed_out)}<span class="badge bad">needs you</span>
      {:else if school.cookie_set && school.stuudium.fetched}<span class="badge good">connected</span>{/if}
    </summary>
    <div class="sheet">
      {#if school.addon}
        <p>{school.signed_out ? 'Trove has no sign-in right now. Sign in to Stuudium in the browser with the add-on, and Trove follows within seconds.' : 'The add-on in your browser keeps Trove signed in.'}</p>
        {#if Date.now() / 1000 - seen > 3 * 3600}<p class="muted">The add-on was last heard from {since(seen)}.</p>{/if}
      {:else}
        <p>An add-on for LibreWolf can keep Trove signed in: whenever Trove needs it, it hands over that browser's sign-in to Stuudium. There is nothing to copy.</p>
        {#if takesAddons}
          <div class="row"><a class="button primary" href="/api/school/addon.xpi?at={encodeURIComponent(location.origin)}" onclick={waitForAddon}><Puzzle size={16} />Add it to this browser</a></div>
          {#if adding}<p class="muted" role="status">Say yes to both of your browser's questions. Then it connects by itself.</p>{/if}
        {:else}
          <p class="muted">To add it, open this page in LibreWolf on your computer.</p>
        {/if}
      {/if}
      <p class="muted">When you sign in to Stuudium, tick <strong>“Logi mind tulevikus automaatselt sisse”</strong>, or you will have to sign in there again each time it ends the session. Stuudium offers it once you have signed in from that browser on a few different days.</p>
      {#if !school.addon && school.cookie_set && !school.signed_out && school.renews !== null}
        <p class={school.renews ? 'muted' : 'error'}>{school.renews ? 'The cookies you pasted renew themselves: Trove signs itself back in when the session runs out.' : 'The cookies you pasted cannot renew themselves: they work until Stuudium ends the session.'}</p>
      {/if}
      <details>
        <summary class="muted">Paste the cookies yourself, or choose another school</summary>
        <form class="sheet" onsubmit={saveCookie}>
          <ol class="muted steps">
            <li>Sign in to Stuudium in your usual browser.</li>
            <li>Open the developer tools → Network, tick “Preserve log”, and go to <code>{host || 'htg.ope.ee'}/auth/</code></li>
            <li>Click that first request and copy its whole “Cookie” request header here.</li>
          </ol>
          <label class="field">Your school's Stuudium<input bind:value={host} placeholder="htg.ope.ee" autocapitalize="off" /></label>
          <label class="field">Cookie<textarea rows="3" bind:value={cookie} placeholder={school.cookie_set ? 'kept; paste to replace' : '_stdmss=…; __stclid=…; …'} autocomplete="off"></textarea></label>
          <div class="row"><button class="primary" disabled={busy}>Save and fetch</button></div>
        </form>
      </details>
      <p class="muted">Stuudium has no personal API, so Trove reads your pages the way your browser does, with its cookies. They are kept on your server and sent only to Stuudium.</p>
      {#if school.cookie_set || school.addon}<div class="row"><button class="danger" onclick={forget}>Sign Trove out of Stuudium</button></div>{/if}
    </div>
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
  </div>
{/if}
</div>

<style>
  /* Only the last row in each stack stretches to match its neighbours.
     A short homework list leaves the bulletins directly within reach. */
  @media (min-width: 1000px) and (min-width: 52rem) {
    .school-grid {
      display: grid;
      grid-template-columns: repeat(2, minmax(0, 1fr));
      align-items: start;
      column-gap: var(--gap);
    }
    .school-grid > * { min-width: 0; }
    .school-grid:has(.timetable) { grid-template-rows: auto max-content max-content 1fr; }
    .timetable { grid-column: 1 / -1; }
    .school-grid:has(.timetable) .coming { grid-area: 2 / 2 / 5; }
    .school-grid:has(.timetable) :is(.homework, .bulletins, .school-controls) { grid-column: 1; }
    .school-grid:has(.timetable):not(:has(.coming)) .school-controls { grid-column: 2; }
  }
  @media (min-width: 1660px) and (min-width: 52rem) {
    .school-grid:has(.timetable) {
      grid-template-columns: minmax(0, 2fr) minmax(0, 1fr);
      grid-template-rows: max-content 1fr auto;
    }
    .timetable { grid-area: 1 / 1 / 3; }
    .school-grid:has(.timetable) .homework { grid-area: 1 / 2; }
    .school-grid:has(.timetable) .coming { grid-area: 2 / 2; }
    .school-grid:has(.timetable) .school-controls { grid-column: 2; }
  }
  @media (min-width: 2060px) and (min-width: 52rem) {
    .school-grid:has(.timetable) {
      grid-template-columns: minmax(0, 2.4fr) minmax(0, 1fr) minmax(0, 1.08fr);
      grid-template-rows: max-content max-content 1fr;
    }
    .timetable { grid-row: 1 / 4; }
    .school-grid:has(.timetable) .coming { grid-area: 1 / 3 / 4; }
    .school-grid:has(.timetable) .bulletins { grid-column: 2; }
    .school-grid:has(.timetable):not(:has(.coming)) {
      grid-template-columns: minmax(0, 2fr) minmax(0, 1fr);
    }
  }
  .weeks button, .days button { padding-inline: 0.2rem; }
  .segment.weeks button { flex: 1 1 auto; font-size: 0.88rem; }
  @media (max-width: 26rem) {
    .exam-head .hours { display: grid; grid-template-columns: repeat(2, 1fr); gap: 0.2rem; }
    .days button { font-size: 0.85rem; gap: 0.1rem; }
  }
  .exam-head { margin-bottom: var(--gap); }
  .exam-head .row { margin-top: 0; }
  .exam-head select { font-size: 0.9rem; }
  .exam-head p { font-size: 0.88rem; overflow-wrap: anywhere; }
  .hours { display: flex; gap: 0.35rem 1.2rem; flex-wrap: wrap; font-size: 0.85rem; color: var(--muted); font-variant-numeric: tabular-nums; }
  .lesson.exam { background: color-mix(in srgb, var(--school) 16%, transparent); }
  .exam-label { color: var(--school); }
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
  .date-col {
    flex: none;
    width: 6.2rem;
    display: grid;
    font-size: 0.8rem;
    line-height: 1.5;
  }
  .soon .text {
    min-height: 0;
  }
  .acts {
    display: flex;
    flex: none;
  }
  .text .badge {
    margin-left: 0.5rem;
  }
  /* The date goes above the title where both cannot have room. */
  @media (max-width: 34rem) {
    .soon {
      display: grid;
      grid-template-columns: minmax(0, 1fr) auto;
      gap: 0.15rem 0.75rem;
    }
    .soon .date-col {
      grid-column: 1;
      width: auto;
      display: flex;
      gap: 0.6rem;
    }
    .soon .text {
      grid-column: 1;
      padding-inline: 0;
    }
    .soon > button,
    .soon .acts {
      grid-column: 2;
      grid-row: 1 / span 2;
    }
  }
  ul + .small {
    margin-top: 0.5rem;
  }
  details {
    margin-top: 0.75rem;
  }
  details.card {
    margin-top: 0;
  }
  details .sheet {
    margin-top: 0.75rem;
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
  .slot > .was { color: var(--muted); }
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
  .lesson .muted,
  .lesson .was {
    font-size: 0.78rem;
  }
  .lesson.changed,
  .lesson.cancelled {
    border-left-color: var(--warn);
  }
  .lesson.cancelled {
    background: transparent;
  }
  .lesson.cancelled :is(strong, .time, .muted) {
    text-decoration: line-through;
    color: var(--muted);
  }
  .was {
    font-size: 0.8rem;
    color: var(--warn);
  }
  .said {
    margin: 0.15rem 0 0.3rem;
    font-size: 0.78rem;
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .date {
    margin: 0;
    font-size: 0.8rem;
  }
  .segment + .segment {
    margin-top: 0.5rem;
  }
  .mark {
    display: inline-block;
    width: 0.4rem;
    height: 0.4rem;
    margin-left: 0.15rem;
    flex: none;
    border-radius: 50%;
    background: var(--warn);
  }
  .news {
    margin: 0 0 0.75rem;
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
    .week.six { grid-template-columns: repeat(3, minmax(0, 1fr)); }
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
  .sheet-item {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .sheet-item + .sheet-item {
    border-top: 1px solid var(--line);
  }
  .sheet-item summary {
    padding: 0.6rem 0;
  }
  .sheet-item .badge {
    margin-left: 0.4rem;
  }
  .text-body {
    max-width: 76ch;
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
