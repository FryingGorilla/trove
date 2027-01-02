<script>
  import { untrack } from 'svelte';
  import { Bot, CalendarDays, CircleCheck, Ellipsis, Flame, Folder, GraduationCap, House, Inbox as InboxIcon, Newspaper, NotebookPen, Settings as Cog, SquareTerminal } from '@lucide/svelte';
  import { api, session, setSignedIn, status } from './lib/api.svelte.js';
  import { cache, loadAttention, prefetch } from './lib/cache.svelte.js';
  import { inUse as chatting } from './lib/chat.svelte.js';
  import { iso } from './lib/dates.js';
  import { inUse as terminalInUse } from './lib/terminal.svelte.js';
  import { keepingFiles } from './lib/keep.js';
  import { keepVisible } from './lib/visible.js';
  import { hidden, keep, wall } from './lib/zone.js';
  import TimeZone from './views/TimeZone.svelte';
  import Calendar from './views/Calendar.svelte';
  import Chat from './views/Chat.svelte';
  import Files, { filesBusy, filesWaiting } from './views/Files.svelte';
  import Habits from './views/Habits.svelte';
  import Home from './views/Home.svelte';
  import Inbox from './views/Inbox.svelte';
  import Login from './views/Login.svelte';
  import News from './views/News.svelte';
  import Notes from './views/Notes.svelte';
  import School from './views/School.svelte';
  import Settings from './views/Settings.svelte';
  import Terminal from './views/Terminal.svelte';
  import Todos from './views/Todos.svelte';

  // `bar`: on the phone's bottom bar; the rest are behind "More". `apart`
  // starts a new group in the desktop's side menu.
  const tabs = {
    home: { view: Home, icon: House, label: 'Home', bar: true },
    calendar: { view: Calendar, icon: CalendarDays, label: 'Calendar', bar: true },
    todos: { view: Todos, icon: CircleCheck, label: 'Tasks', bar: true },
    habits: { view: Habits, icon: Flame, label: 'Habits' },
    notes: { view: Notes, icon: NotebookPen, label: 'Notes' },
    files: { view: Files, icon: Folder, label: 'Files' },
    inbox: { view: Inbox, icon: InboxIcon, label: 'Inbox', apart: true },
    news: { view: News, icon: Newspaper, label: 'News' },
    school: { view: School, icon: GraduationCap, label: 'School' },
    chat: { view: Chat, icon: Bot, label: 'Chat', bar: true, apart: true },
    terminal: { view: Terminal, icon: SquareTerminal, label: 'Terminal' },
    settings: { view: Settings, icon: Cog, label: 'Settings' },
  };
  // "#files/holiday" is the files tab; the view reads the rest.
  const fromHash = () => {
    const name = location.hash.slice(1).split('/')[0];
    return name in tabs ? name : 'home';
  };
  let more = $state(false);
  function moved() {
    tab = fromHash();
    more = false;
  }

  let tab = $state(fromHash());
  let today = $state(iso(wall()));
  // Bumped when the app comes back to the front, so views reload.
  let refresh = $state(0);

  let View = $derived(tabs[tab].view);

  api('GET', 'me').then(
    () => setSignedIn(true),
    () => {},
  );

  $effect(() => {
    if (session.signedIn) untrack(prefetch);
  });

  // A browser that hides the time zone is told the one kept on the server.
  $effect(() => {
    if (!session.signedIn || !hidden) return;
    refresh;
    api('GET', 'planner').then(
      (planner) => {
        keep(planner.zone);
        today = iso(wall());
      },
      () => {},
    );
  });

  // The dots: looked at on every page change, and now and then while in view.
  $effect(() => {
    if (!session.signedIn) return;
    tab;
    refresh;
    untrack(loadAttention);
    const timer = setInterval(() => document.visibilityState === 'visible' && loadAttention(), 30000);
    return () => clearInterval(timer);
  });

  const waiting = $derived(tab !== 'files' && filesWaiting()
    ? { ...cache.attention, files: [filesWaiting()] }
    : cache.attention);
  // On the phone the pages behind "More" share its dot.
  const behind = $derived(Object.keys(waiting).some((name) => !tabs[name]?.bar));

  function wake() {
    if (document.visibilityState !== 'visible') return;
    today = iso(wall());
    refresh++;
    renew(Date.now());
  }

  // A page may stay open for days. It looks for a newer Trove as you come back to
  // it and once a minute, and loads it when nothing was touched for a minute, or
  // since you came back: never under your finger, nor in the middle of something.
  const mine = document.querySelector('script[src^="/assets/"]')?.getAttribute('src');
  const inUse = () =>
    ['terminal', 'chat'].includes(tab) ||
    chatting() ||
    terminalInUse() ||
    filesBusy() || keepingFiles() ||
    document.querySelector('.modal, .shade') ||
    [...document.querySelectorAll('input:not([type=checkbox], [type=radio]), textarea, [contenteditable=true]')].some((e) => (e.value ?? e.textContent).trim());
  let newer = $state(false);
  let touched = Date.now();
  async function renew(quiet) {
    if (!newer) {
      const page = await fetch('/').then((r) => r.text(), () => '');
      newer = !!mine && page.includes('/assets/') && !page.includes(mine);
    }
    if (newer && touched < quiet && !inUse()) location.reload();
  }
  function updateNow() {
    if (confirm('Update and reload Trove? Open terminal sessions and their running programs will stop. Unsaved changes on this page may be lost.')) location.reload();
  }
  $effect(() => {
    const timer = setInterval(() => document.visibilityState === 'visible' && renew(Date.now() - 60_000), 60_000);
    return () => clearInterval(timer);
  });

  // Clicking a label normally focuses its select without opening it.
  function openSelect(event) {
    if (event.defaultPrevented || !(event.target instanceof Element) || event.target.closest('select, a, button, input, textarea')) return;
    const field = event.target.closest('label')?.control;
    if (!(field instanceof HTMLSelectElement) || field.matches(':disabled') || !field.showPicker) return;
    try {
      field.focus();
      field.showPicker();
      event.preventDefault();
    } catch {
      // Keep native label behaviour if the platform declines to open it.
    }
  }

  // What has the focus is framed for those who move it with the keyboard. Browsers
  // go by any key, and some tablets have sensors that count as keyboards.
  function used(event) {
    touched = Date.now();
    if (event.key === 'Tab') document.documentElement.dataset.keys = '';
    else if (event.type === 'pointerdown') delete document.documentElement.dataset.keys;
  }
</script>

<svelte:window
  onhashchange={moved}
  onpointerdowncapture={used}
  onkeydowncapture={used}
  onwheelcapture={used}
  onkeydown={(e) => e.key === 'Escape' && (more = false)}
/>
<svelte:document onvisibilitychange={wake} onclick={openSelect} />

{#snippet update()}
  {#if newer && terminalInUse()}
    <div class={['update', { terminal: tab === 'terminal' }]}>
      <span role="status">Update available. Terminals are in use.</span>
      <button class="small" onclick={updateNow}>Update now…</button>
    </div>
  {/if}
{/snippet}

{#if session.signedIn === false}
  <Login />
{:else if session.signedIn}
  <main class="page-{tab}" use:keepVisible>
    {#if tab !== 'terminal'}{@render update()}{/if}
    {#if status.error}
      <p class="error" role="alert">{status.error}</p>
    {/if}
    <TimeZone />
    {#if !['home', 'chat', 'terminal'].includes(tab)}<h1>{tabs[tab].label}</h1>{/if}
    <!-- What the dot is about, where the page does not say it itself. -->
    {#if tab === 'inbox' && waiting[tab]}<p class="why-dot">{waiting[tab].join(' · ')}</p>{/if}
    <View {today} {refresh} {update} />
  </main>

  <nav class={['menu', { more }]}>
    {#each Object.entries(tabs) as [name, { icon: Icon, label, bar, apart }] (name)}
      <a
        href="#{name}"
        class={{ extra: !bar, apart }}
        data-dot={waiting[name] ? '' : undefined}
        title={waiting[name]?.join('\n')}
        aria-label={waiting[name] ? `${label}, needs you` : undefined}
        aria-current={tab === name ? 'page' : undefined}
        onclick={() => (more = false)}
      >
        <Icon size={21} />
        <span>{label}</span>
      </a>
    {/each}
    <button class={['ghost', 'more-button', { current: !tabs[tab].bar }]} data-dot={behind ? '' : undefined} aria-expanded={more} onclick={() => (more = !more)}>
      <Ellipsis size={21} />
      <span>{tabs[tab].bar ? 'More' : tabs[tab].label}</span>
    </button>
  </nav>
  {#if more}<div class="shade" role="presentation" onclick={() => (more = false)}></div>{/if}
{:else if status.error}
  <main><p class="error" role="alert">{status.error}</p></main>
{/if}

<style>
  .update {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem 0.75rem;
    padding: 0.6rem 0.75rem;
    margin-bottom: 0.75rem;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    font-size: 0.9rem;
  }
  .update.terminal {
    flex: none;
    margin: 0;
    border-radius: 0;
  }
</style>
