<script module>
  // When the sources were last asked. Opening the page does it, if it is a while ago.
  let looked = 0;
</script>

<script>
  import { untrack } from 'svelte';
  import { CalendarPlus, Check, CheckCheck, ListPlus, Mail, RefreshCw, Sparkles, X } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import { format } from '../lib/dates.js';
  import { LABELS } from '../lib/labels.js';
  import { render } from '../lib/markdown.js';
  import * as prefs from '../lib/prefs.js';
  import { ago } from '../lib/ago.js';
  import Bridges from './Bridges.svelte';
  import ModelPicker from './ModelPicker.svelte';
  import Thread from './Thread.svelte';

  let { refresh } = $props();

  // "#inbox/t/…" is one conversation.
  const fromHash = () => {
    const [, kind, id] = location.hash.slice(1).split('/');
    return kind === 't' && id ? decodeURIComponent(id) : '';
  };
  let openId = $state(fromHash());

  const inbox = $derived(cache.inbox);
  const chats = $derived(cache.chats);
  let app = $state('');
  let busy = $state('');
  let problem = $state('');
  let added = $state('');
  let shown = $state(40);
  let mail = $state({ host: '', port: 993, user: '', password: '' });
  let testing = $state('');

  async function load() {
    cache.inbox = await api('GET', 'inbox');
    const m = cache.inbox.mail;
    if (m && !mail.host) mail = { ...mail, host: m.host, port: m.port, user: m.user };
  }
  const loadChats = () =>
    api('GET', 'bridges').then(
      (found) => (cache.chats = found),
      // A device token may read messages but not manage accounts.
      () => (cache.chats = null),
    );
  $effect(() => {
    refresh;
    load().catch(() => {});
    loadChats();
    // New messages show up by themselves while you look.
    const timer = setInterval(() => document.visibilityState === 'visible' && load().catch(() => {}), 10_000);
    return () => clearInterval(timer);
  });

  const threads = $derived((inbox?.threads ?? []).filter((t) => !app || t.app === app));
  const current = $derived((inbox?.threads ?? []).find((t) => t.id === openId));
  const unseen = $derived((inbox?.threads ?? []).reduce((n, t) => n + t.unseen, 0));
  const muted = $derived(inbox?.settings?.muted ?? []);
  const digest = $derived(inbox?.digest);
  // How far back messages are fetched and summed up.
  const SPANS = [[7, 'Past week'], [14, 'Past 2 weeks'], [31, 'Past month']];
  const span = $derived(inbox?.settings?.days ?? 7);
  const spanName = (days) => SPANS.find((s) => s[0] === days)?.[1] ?? `Past ${days} days`;
  const needs = (t) => t.label === 'reply' || t.label === 'important';
  const waiting = $derived((inbox?.threads ?? []).filter((t) => needs(t) && !muted.includes(t.app)));
  // What a conversation suggests is offered with it; the rest below the summary.
  const proposals = $derived(digest?.proposals ?? []);
  const offered = (t) => proposals.filter((p) => p.thread === t.id);
  const others = $derived(proposals.filter((p) => !waiting.some((t) => t.id === p.thread)));
  const date = (p) => [p.day && format(p.day, { weekday: 'short', day: 'numeric', month: 'short' }), p.start].filter(Boolean).join(' ');

  async function run(name, work) {
    busy = name;
    problem = '';
    try {
      await work();
      await load();
    } catch (error) {
      problem = error.message;
    }
    busy = '';
  }

  let looking = $state(false);
  // Mail and Stuudium; chats come by themselves.
  async function look(quiet) {
    if (looking) return;
    looking = true;
    looked = Date.now();
    try {
      // By itself it does so silently: nobody asked.
      if (quiet) await fetch('/api/inbox/refresh', { method: 'POST' });
      else {
        problem = '';
        await api('POST', 'inbox/refresh');
      }
      await load();
    } catch (error) {
      if (!quiet) problem = error.message;
    }
    looking = false;
  }
  $effect(() => {
    refresh;
    if (Date.now() - looked > 120_000) untrack(() => look(true));
  });
  const sumUp = () => run('digest', () => api('POST', 'inbox/digest'));
  const markRead = () => run('seen', () => api('POST', 'inbox/seen', { upto: inbox.newest }));
  const setSettings = (fields) => run('settings', () => prefs.set('inbox', fields));
  const mute = (name, on) => setSettings({ muted: on ? [...muted, name] : muted.filter((a) => a !== name) });
  const handle = (t) => run('handled', () => api('POST', 'inbox/handled', { thread: t.id }));
  const drop = (p) => api('DELETE', `inbox/proposal?title=${encodeURIComponent(p.title)}&day=${p.day}`);
  const dismiss = (p) => run('proposal', () => drop(p));

  async function accept(proposal) {
    const { kind, title, day, start, end } = proposal;
    if (kind === 'lesson') {
      await run('proposal', async () => {
        await api('POST', 'school/lesson', proposal.correction);
        await drop(proposal);
        added = 'Lesson changed. You can undo it in School or Calendar.';
      });
      return;
    }
    if (kind === 'event') await api('POST', cache.calendar?.connected ? 'google/events' : 'events', { title, day, start, end });
    else {
      const minutes = start && end ? (+end.slice(0, 2) - +start.slice(0, 2)) * 60 + +end.slice(3) - +start.slice(3) : 0;
      await api('POST', 'todos', { title, due: day, start, minutes });
    }
    added = `Added “${title}” to your ${kind === 'event' ? 'calendar' : 'tasks'}.`;
    await dismiss(proposal);
    // With that in your plan, nothing is left to do there, unless they wait for an answer.
    const from = waiting.find((t) => t.id === proposal.thread);
    if (from?.label === 'important' && !offered(from).length) await handle(from);
  }

  async function saveMail(event) {
    event.preventDefault();
    testing = 'Checking…';
    try {
      await api('PUT', 'inbox/mail', { ...mail, port: +mail.port || 993 });
      mail.password = '';
      testing = 'Connected.';
      await load();
    } catch (error) {
      testing = error.message;
    }
  }

  async function forgetMail() {
    if (!confirm('Disconnect the mail account and remove its letters from Trove?')) return;
    await api('DELETE', 'inbox/mail');
    mail = { host: '', port: 993, user: '', password: '' };
    testing = '';
    await load();
  }

  const HUES = { Telegram: 200, Messenger: 268, Discord: 232, Mail: 28, Stuudium: 145 };
  const hue = (name) => HUES[name] ?? [...name].reduce((h, c) => (h * 31 + c.charCodeAt(0)) % 360, 7);
  const initial = (t) => {
    const name = t.app === 'Mail' ? t.sender : t.name;
    return [...name.replace(/^[^\p{L}\p{N}]+/u, '')][0]?.toUpperCase() ?? '#';
  };

  // Who said the last thing, when the name above does not tell.
  function snippet(t) {
    if (t.app === 'Mail') return t.text;
    if (t.mine) return `You: ${t.text}`;
    if (t.sender && t.name !== t.sender) return `${t.sender.split(' ')[0]}: ${t.text}`;
    if (t.title && t.title !== t.name) return `${t.title}: ${t.text}`;
    return t.text;
  }
</script>

<svelte:window onhashchange={() => location.hash.startsWith('#inbox') && (openId = fromHash())} />

{#snippet offer(p)}
  <div class="offer">
    <button class="small" onclick={() => accept(p)} disabled={busy === 'proposal'} title={p.kind === 'lesson' ? 'Change this lesson' : p.kind === 'event' ? 'Add to your calendar' : 'Add to your tasks'}>
      {#if p.kind !== 'task'}<CalendarPlus size={15} />{:else}<ListPlus size={15} />{/if}<span class={{ clip: p.kind !== 'lesson' }}>{p.title}</span>{#if date(p)}<span class="muted">{p.kind === 'task' ? 'by ' : ''}{date(p)}</span>{/if}
    </button>
    <button class="small quiet" onclick={() => dismiss(p)} aria-label="Not in my plan: {p.title}" title="Not in my plan"><X size={15} /></button>
  </div>
{/snippet}

<div class={['inbox', { reading: !!current }]}>
  <div class="column">
    <div class="row actions">
      <button class="primary" onclick={sumUp} disabled={!!busy || !inbox?.threads?.length}><Sparkles size={16} />{busy === 'digest' ? 'Reading…' : 'Sum up'}</button>
      <select class="span" aria-label="How far back" value={String(span)} onchange={(e) => setSettings({ days: +e.currentTarget.value })} disabled={!!busy}>
        {#each SPANS as [days, name] (days)}<option value={String(days)}>{name}</option>{/each}
      </select>
      {#if inbox?.mail || inbox?.stuudium}<button onclick={() => look()} disabled={looking} title="Look for new mail and Stuudium messages"><span class={['turning', { on: looking }]}><RefreshCw size={16} /></span>{looking ? 'Looking…' : 'Refresh'}</button>{/if}
      {#if unseen}<button class="quiet" onclick={markRead}><CheckCheck size={16} />Mark {unseen} read</button>{/if}
    </div>

    {#if problem}<p class="error" role="alert">{problem}</p>{/if}
    {#if inbox?.mail_error}<p class="error" role="alert">Mail: {inbox.mail_error}</p>{/if}

    {#if waiting.length}
      <section class="card needs">
        <h2>Needs you <span>· {waiting.length}</span></h2>
        <ul>
          {#each waiting as t (t.id)}
            <li>
              <div class="line">
                <a href="#inbox/t/{encodeURIComponent(t.id)}">
                  <strong>{t.name}</strong>
                  {#if t.app === 'Mail'}<span class="muted small-print">{t.mine ? 'You' : t.sender}</span>{/if}
                  {#if t.why}<span>{t.why}</span>{/if}
                  <span class="muted small-print">{LABELS[t.label]} · {t.app} · {ago(t.at)}</span>
                </a>
                <button class="small quiet" onclick={() => handle(t)} aria-label="Done with {t.name}"><Check size={15} />Done</button>
              </div>
              {#each offered(t) as p (`${p.title}:${p.day}`)}{@render offer(p)}{/each}
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if added}<p class="muted" role="status">{added}</p>{/if}

    {#if others.length}
      <section class="card">
        <h2>Put in your plan?</h2>
        <ul>
          {#each others as p (`${p.title}:${p.day}`)}<li class="other">{@render offer(p)}{#if p.reason}<span class="muted small-print">{p.reason}</span>{/if}</li>{/each}
        </ul>
      </section>
    {/if}

    {#if digest?.summary}
      <!-- What needs you says it already, so then this stays closed. -->
      <details class="card digest" open={!waiting.length && Date.now() / 1000 - digest.at < 600}>
        <summary class="icon"><Sparkles size={16} />{spanName(digest.days || span)} <span class="muted">· {ago(digest.at)}</span></summary>
        <div class="md">{@html render(digest.summary)}</div>
      </details>
    {/if}

    {#if inbox?.apps?.length > 1}
      <div class="filters" role="group" aria-label="Show">
        <button class="chip" aria-pressed={!app} onclick={() => (app = '')}>All</button>
        {#each inbox.apps.filter((a) => !muted.includes(a.app)) as a (a.app)}
          <button class="chip" aria-pressed={app === a.app} onclick={() => (app = a.app)}>{a.app}{a.unseen ? ` ${a.unseen}` : ''}</button>
        {/each}
      </div>
    {/if}

    {#if !inbox || inbox.threads.length}
      <section class="card list">
        <ul>
          {#each threads.slice(0, shown) as t (t.id)}
            <li class={{ unseen: t.unseen, current: t.id === openId, noise: t.label === 'noise' }}>
              <a href="#inbox/t/{encodeURIComponent(t.id)}" aria-current={t.id === openId ? 'true' : undefined}>
                <span class="avatar" style:--h={hue(t.app)} aria-hidden="true">{initial(t)}</span>
                <span class="head">
                  <strong class={{ mail: t.app === 'Mail' }}>{t.name}</strong>
                  <span class="muted when">{ago(t.at)}</span>
                </span>
                {#if t.app === 'Mail'}
                  <span class="writer">{t.mine ? 'You' : t.sender}</span>
                {/if}
                <span class="foot">
                  <span class="app" style:--h={hue(t.app)}>{t.app}</span>
                  {#if needs(t)}<span class="tag">{t.label === 'reply' ? 'reply' : 'important'}</span>{/if}
                  <span class="snippet">{snippet(t)}</span>
                  {#if t.unseen}<span class="count">{t.unseen > 99 ? '99+' : t.unseen}</span>{/if}
                </span>
              </a>
            </li>
          {:else}
            <li class="muted none">{inbox ? 'Nothing from there.' : 'Loading…'}</li>
          {/each}
        </ul>
        {#if threads.length > shown}<button class="wide quiet" onclick={() => (shown += 40)}>Show more</button>{/if}
      </section>
    {/if}

    <Bridges {chats} reload={async () => (await loadChats(), await load())} />

    <details class="card">
      <summary class="icon"><Mail size={16} />Mail {#if inbox?.mail}<span class="badge good">{inbox.mail.user}</span>{/if}</summary>
      <form class="sheet" onsubmit={saveMail}>
        <p class="muted">Read over IMAP; letters stay unread. For Gmail use an app password (Google account → Security → App passwords), with server imap.gmail.com.</p>
        <div class="mail-fields">
          <label class="field">Server<input bind:value={mail.host} placeholder="imap.gmail.com" autocapitalize="off" required /></label>
          <label class="field">Port<input type="number" bind:value={mail.port} min="1" max="65535" /></label>
        </div>
        <label class="field">Address<input bind:value={mail.user} autocomplete="off" autocapitalize="off" required /></label>
        <label class="field">{inbox?.mail ? 'New password (empty keeps it)' : 'Password'}<input type="password" bind:value={mail.password} autocomplete="new-password" required={!inbox?.mail} /></label>
        <div class="row">
          <button class="primary">Connect</button>
          {#if inbox?.mail}<button type="button" class="danger" onclick={forgetMail}>Disconnect</button>{/if}
          <span class="muted" role="status">{testing}</span>
        </div>
      </form>
    </details>

    <details class="card">
      <summary class="icon"><Sparkles size={16} />Summaries and sources</summary>
      <div class="sheet">
        <p class="muted">“Sum up” has a model read everything from the time chosen above, say what needs you, and suggest what to plan. A local model keeps your messages at home.</p>
        <ModelPicker value={inbox?.settings?.model} set={(model) => setSettings({ model })} />
        <label class="inline"><input type="checkbox" checked={!!inbox?.settings?.auto} onchange={(e) => setSettings({ auto: e.currentTarget.checked })} />Sort new messages by itself, every ten minutes</label>
        <label class="field">Keep messages for
          <select value={String(inbox?.settings?.keep_days ?? 30)} onchange={(e) => setSettings({ keep_days: +e.currentTarget.value })}>
            {#each [7, 30, 90, 365] as days (days)}<option value={String(days)}>{days} days</option>{/each}
          </select>
        </label>
        {#if inbox?.apps?.length}
          <div>
            <h3>Shown</h3>
            {#each inbox.apps as a (a.app)}
              <label class="inline"><input type="checkbox" checked={!muted.includes(a.app)} onchange={(e) => mute(a.app, !e.currentTarget.checked)} />{a.app} <span class="muted">({a.count})</span></label>
            {/each}
          </div>
        {/if}
      </div>
    </details>
  </div>

  <div class="pane">
    {#if current}
      {#key current.id}
        <Thread thread={current} {hue} {initial} onread={() => load()} onremoved={(left) => (left ? load() : (location.hash = 'inbox'))} />
      {/key}
    {:else}
      <p class="muted pick">Pick a conversation to read it.</p>
    {/if}
  </div>
</div>

<style>
  .span {
    width: auto;
  }
  .actions {
    margin-top: 0;
  }
  .turning {
    display: inline-flex;
  }
  .turning.on {
    animation: turn 0.9s linear infinite;
  }
  summary {
    cursor: pointer;
  }
  details.digest[open] summary {
    margin-bottom: 0.75rem;
  }
  .needs {
    border-color: color-mix(in srgb, var(--accent) 50%, var(--line));
  }
  .needs a {
    display: grid;
    flex: 1;
    min-width: 0;
    gap: 0.1rem;
    color: inherit;
    text-decoration: none;
    overflow-wrap: anywhere;
  }
  .needs .line > button {
    flex: none;
  }
  .offer {
    display: flex;
    align-items: center;
    gap: 0.25rem;
    min-width: 0;
    margin-block: 0.5rem 0.35rem;
  }
  .offer > :first-child {
    min-width: 0;
    max-width: 100%;
  }
  .offer button[title="Change this lesson"] {
    height: auto;
    white-space: normal;
    text-align: left;
    flex-wrap: wrap;
    overflow-wrap: anywhere;
  }
  .offer .clip {
    width: auto;
    color: var(--fg);
  }
  .offer .muted {
    flex: none;
  }
  .other {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    overflow-wrap: anywhere;
  }
  .small-print {
    font-size: 0.78rem;
  }
  .noise {
    opacity: 0.55;
  }
  .tag {
    flex: none;
    font-size: 0.68rem;
    font-weight: 700;
    color: var(--accent);
  }
  .filters {
    display: flex;
    gap: 0.4rem;
    overflow-x: auto;
    padding-bottom: 0.25rem;
    margin-bottom: var(--gap);
  }
  .filters .chip {
    flex: none;
    height: 2.1rem;
  }
  .list li {
    padding: 0;
  }
  .list a {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    column-gap: 0.75rem;
    row-gap: 0.2rem;
    align-items: center;
    padding: 0.75rem 0.9rem;
    color: inherit;
    text-decoration: none;
  }
  .list .current a {
    background: color-mix(in srgb, var(--accent) 10%, transparent);
  }
  .avatar {
    grid-row: 1 / span 2;
    display: grid;
    place-items: center;
    width: 2.6rem;
    height: 2.6rem;
    border-radius: 50%;
    font-weight: 600;
    background: hsl(var(--h) 70% 50% / 0.18);
    color: light-dark(hsl(var(--h) 70% 30%), hsl(var(--h) 70% 78%));
  }
  .avatar:has(~ .writer) {
    grid-row: 1 / span 3;
  }
  .writer {
    font-size: 0.85rem;
  }
  .head,
  .foot {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    min-width: 0;
  }
  .head strong,
  .writer,
  .snippet {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .head strong {
    font-weight: 500;
  }
  .head .mail {
    display: -webkit-box;
    -webkit-line-clamp: 2;
    -webkit-box-orient: vertical;
    white-space: normal;
    overflow-wrap: anywhere;
    line-height: 1.35;
  }
  .unseen .head strong {
    font-weight: 700;
  }
  .when {
    flex: none;
    font-size: 0.75rem;
  }
  .app {
    flex: none;
    font-size: 0.68rem;
    padding: 0 0.45rem;
    border-radius: 999px;
    background: hsl(var(--h) 70% 50% / 0.16);
    color: light-dark(hsl(var(--h) 70% 30%), hsl(var(--h) 70% 75%));
  }
  .snippet {
    font-size: 0.85rem;
    color: var(--muted);
  }
  .unseen .snippet {
    color: var(--fg);
  }
  .count {
    flex: none;
    min-width: 1.25rem;
    padding: 0 0.35rem;
    border-radius: 999px;
    text-align: center;
    font-size: 0.72rem;
    font-weight: 700;
    line-height: 1.25rem;
    background: var(--accent);
    color: light-dark(#fff, #0f0f10);
  }
  .none {
    padding: 0.9rem;
  }
  .mail-fields {
    display: grid;
    grid-template-columns: minmax(0, 3fr) minmax(0, 1fr);
    gap: 0.6rem;
  }
  .pane {
    display: none;
    min-width: 0;
  }
  .reading .column {
    display: none;
  }
  .reading .pane {
    display: block;
  }
  /* A conversation takes the page, so its own name is the heading. */
  @media (max-width: 69.99rem) {
    :global(main.page-inbox:has(.reading) > h1) {
      display: none;
    }
    :global(main.page-inbox:has(.reading)) {
      padding-top: 0;
    }
  }
  /* Room for both: the list on the left, the conversation beside it, each
     scrolling on its own. */
  @media (min-width: 70rem) {
    .inbox {
      flex: 1;
      min-height: 0;
      display: grid;
      grid-template-columns: 25rem minmax(0, 1fr);
      grid-template-rows: minmax(0, 1fr);
      gap: var(--gap);
    }
    .inbox .column,
    .inbox .pane {
      display: block;
      min-height: 0;
      overflow: hidden auto;
    }
    .pane {
      padding: 0 1rem;
      border: 1px solid var(--line);
      border-radius: 14px;
    }
    .pick {
      display: grid;
      place-items: center;
      height: 100%;
      margin: 0;
    }
  }
</style>
