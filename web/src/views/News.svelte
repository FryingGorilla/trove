<script module>
  // Changes of the settings go one after another, in the order you made them.
  let writing = Promise.resolve();
</script>

<script>
  import { untrack } from 'svelte';
  import { ListCollapse, Plus, RefreshCw, Rss, SlidersHorizontal, Sparkles, Trash2 } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache, loadNews } from '../lib/cache.svelte.js';
  import * as prefs from '../lib/prefs.js';
  import { ago, since } from '../lib/ago.js';
  import ModelPicker from './ModelPicker.svelte';

  let { refresh } = $props();

  // Feeds worth knowing, added with one tap.
  const suggested = [
    ['ERR uudised', 'https://www.err.ee/rss'],
    ['ERR News (English)', 'https://news.err.ee/rss'],
    ['Treffner', 'https://www.htg.tartu.ee/rss.xml'],
    ['BBC World', 'https://feeds.bbci.co.uk/news/world/rss.xml'],
    ['Hacker News', 'https://hnrss.org/frontpage'],
    ['Ars Technica', 'https://feeds.arstechnica.com/arstechnica/index'],
  ];

  const news = $derived(cache.news);
  let settings = $state(null);
  let category = $state('');
  let url = $state('');
  let busy = $state('');
  let problem = $state('');
  // What you are writing under “What matters to you”, and as it was saved.
  let draft = $state({ categories: '', priorities: '' });
  let saved = { categories: '', priorities: '' };
  // The ones that could not be saved.
  let unsaved = $state({});
  // What could not be loaded.
  let lost = $state({});
  // The front of the page ends: what matters today, then the rest if you like.
  // '' until you choose: what matters, if anything does.
  let mode = $state('');
  let open = $state({});
  let reading = $state(null);
  // Why an article was not summed up: said where you pressed.
  let unread = $state({});
  // Summaries as they were answered: a list asked for before is without them.
  let written = $state({});
  // The sources, open by themselves while there are none.
  let choosing = $state(cache.news?.sources.length === 0);

  // What a longer summary was written from.
  const bases = { article: 'AI summary of article text', partial: 'AI summary of partial article text', excerpt: 'AI summary of an excerpt' };

  const matters = $derived((news?.items ?? []).filter((i) => i.score >= 6 && i.published > Date.now() / 1000 - 2 * 86400).slice(0, 10));
  const digest = $derived(!category && (mode || (matters.length ? 'top' : 'recent')) === 'top');
  // The part of the server's list on show: a category, or '' for all of it.
  const wanted = $derived(!news || digest ? null : category);
  let list = $state.raw({ of: null, items: [], next: null, total: 0, mark: '', changed: false });
  let listing = $state(false);
  const items = $derived(digest ? matters : list.of === wanted ? list.items : []);
  const found = $derived([...new Set([...(news?.items ?? []).map((i) => i.category), ...Object.keys(news?.categories ?? {}), category].filter(Boolean))]);
  const unsorted = $derived(news?.unsorted ?? (news?.items ?? []).filter((i) => i.score < 0).length);
  const failed = $derived((news?.sources ?? []).filter((s) => s.failed));
  const followed = $derived(new Set((news?.sources ?? []).map((s) => s.url)));

  async function load() {
    try {
      await loadNews();
      lost.news = false;
      if (cache.news?.sources.length === 0) choosing = true;
    } catch {
      lost.news = true;
    }
  }

  // An answer that a later question has overtaken is not shown.
  let asked = 0;
  async function loadSettings() {
    const mine = ++asked;
    try {
      await writing;
      const answer = await prefs.load('news');
      if (mine !== asked) return;
      settings = answer;
      lost.settings = false;
      const now = { categories: settings.categories.join(', '), priorities: settings.priorities };
      for (const field in now) {
        // What you are in the middle of writing stays.
        if (draft[field] === saved[field]) draft[field] = now[field];
        saved[field] = now[field];
      }
    } catch {
      if (mine === asked) lost.settings = true;
    }
  }

  // What is listed from its beginning, or `more` of it. To `check` a long
  // list only asks whether it has changed: you may be far down in it.
  let parts = 0;
  let again = '';
  async function fill(how = '') {
    const of = wanted;
    const mine = ++parts;
    again = how;
    lost.list = false;
    listing = false;
    if (of === null) return;
    // A server from before this had one list, and no more.
    if (news.total === undefined) {
      const all = news.items.filter((i) => !of || i.category === of);
      if (!of) all.sort((a, b) => b.published - a.published);
      list = { of, items: all, next: null, total: all.length };
      return;
    }
    const had = list.of === of ? list.items : [];
    const more = how === 'more';
    const check = how === 'check' && had.length > 200;
    listing = !check;
    try {
      const query = new URLSearchParams({ category: of, after: more ? list.next : '', limit: check ? 1 : more ? 30 : Math.min(Math.max(had.length, 30), 200) });
      const part = await api('GET', `news/items?${query}`);
      if (mine !== parts) return;
      const changed = (more || check) && (list.changed || part.mark !== list.mark);
      if (check) {
        list = { ...list, changed };
      } else if (more) {
        const ids = new Set(had.map((i) => i.id));
        list = { of, ...part, items: [...had, ...part.items.filter((i) => !ids.has(i.id))], mark: list.mark, changed };
      } else {
        list = { of, ...part, changed };
      }
    } catch {
      if (mine === parts) lost.list = true;
    } finally {
      if (mine === parts) listing = false;
    }
  }

  async function reload() {
    await Promise.all([load(), loadSettings()]);
    await fill('check');
  }
  $effect(() => {
    refresh;
    untrack(() => (load(), loadSettings()));
  });
  $effect(() => {
    refresh;
    wanted;
    untrack(() => fill('check'));
  });

  async function run(name, work) {
    busy = name;
    problem = '';
    let heard = true;
    try {
      await work();
    } catch (error) {
      problem = error.message;
      // It said no: then what is shown here may be out of date.
      heard = !!error.status;
    }
    if (heard) {
      await load();
      await fill(problem ? 'check' : '');
    }
    busy = '';
  }

  const fetchNow = () => run('fetch', () => api('POST', 'news/refresh'));
  const sort = () => run('sort', () => api('POST', 'news/sort'));
  const add = (address, name) => run('add', () => api('POST', 'news/sources', { url: address, name }));
  const kept = (source) => (source.articles ? ` This also removes its ${source.articles === 1 ? 'article' : `${source.articles} articles`} from Trove, summaries included.` : '');
  // The server's reasons end with or without a full stop.
  const sentence = (why) => (/[.?!]$/.test(why) ? why : `${why}.`);
  const drop = (source) => confirm(`Stop following ${source.name}?${kept(source)}`) && run('drop', () => api('DELETE', `news/sources/${source.id}`, { url: source.url }));
  // Says whether nothing has changed the same since.
  const edits = {};
  async function change(fields) {
    const texts = { ...draft };
    const mine = {};
    for (const field in fields) mine[field] = edits[field] = (edits[field] ?? 0) + 1;
    const latest = (field) => mine[field] === edits[field];
    const write = writing.then(() => prefs.set('news', fields));
    writing = write.catch(() => {});
    problem = '';
    try {
      await write;
      settings = { ...settings, ...fields };
      for (const field in fields) {
        if (field in saved) saved[field] = texts[field];
        if (latest(field)) unsaved[field] = false;
      }
      await Promise.all([loadSettings(), load()]);
    } catch (error) {
      for (const field in fields) if (latest(field)) unsaved[field] = true;
      problem = error.message;
    }
    return Object.keys(fields).every(latest);
  }
  const savePriorities = () => change({ priorities: draft.priorities });
  const saveCategories = () => change({ categories: draft.categories.split(',').map((c) => c.trim()).filter(Boolean) });
  async function saveAuto(event) {
    const box = event.currentTarget;
    if (await change({ auto: box.checked })) box.checked = settings.auto;
  }

  function view(name, of = '') {
    mode = name;
    category = of;
  }

  // The number alone may be another article's once a source has gone.
  const key = (item) => `${item.id} ${item.source} ${item.title}`;
  const summary = (item) => (item.more ? item : (written[key(item)] ?? item));

  async function summarise(item) {
    const at = key(item);
    if (summary(item).more) {
      open[at] = !open[at];
      return;
    }
    reading = at;
    unread = {};
    try {
      written[at] = await api('POST', `news/${item.id}/summary`);
      open[at] = true;
    } catch (error) {
      unread[at] = error.message;
    }
    reading = null;
  }

  async function submit(event) {
    event.preventDefault();
    const address = url.trim();
    if (!address) return;
    await add(/^https?:\/\//.test(address) ? address : `https://${address}`);
    if (!problem) url = '';
  }
</script>

{#snippet notSaved(field, save)}
  {#if unsaved[field]}<p class="error">Not saved yet. <button class="small" onclick={save}>Save</button></p>{/if}
{/snippet}

<div class="row top-row">
  <button class="primary" onclick={sort} disabled={!!busy || !unsorted}><Sparkles size={16} />{busy === 'sort' ? 'Sorting…' : unsorted ? `Sort ${Math.min(unsorted, 40)} with AI` : news?.items.length ? 'All sorted' : 'Sort with AI'}</button>
  <button onclick={fetchNow} disabled={!!busy}><RefreshCw size={16} />{busy === 'fetch' ? 'Fetching…' : 'Refresh'}</button>
</div>

{#if problem}<p class="error" role="alert">{problem}</p>{/if}
{#if lost.news || lost.settings}
  <p class="error">{news && settings ? 'This could not be brought up to date.' : 'Not everything could be loaded.'} <button class="small" onclick={reload}>Try again</button></p>
{/if}
{#if settings && !settings.model.model && news?.sources.length}
  <p class="muted">Choose a model under “What matters to you” below, and the news is sorted for you before each briefing.</p>
{/if}
{#if unsorted > 40 || (unsorted && news.waiting)}
  <p class="muted">{unsorted} not sorted yet.{news.waiting ? ` Automatic sorting is put off: ${sentence(news.waiting)} It will be tried again.` : ''}</p>
{/if}
{#each news?.total === undefined ? (news?.errors ?? []) : [] as error (error)}<p class="error">{error}</p>{/each}
{#if failed.length}<p class="error">{failed.length === 1 ? failed[0].name : `${failed.length} sources`} could not be refreshed: see Sources below.</p>{/if}

{#if news?.items.length}
  <div class="modes segment" role="group" aria-label="Show">
    <button aria-pressed={digest} onclick={() => view('top')}>Top</button>
    <button aria-pressed={!digest && !category} onclick={() => view('recent')}>Recent</button>
  </div>
{/if}
{#if found.length}
  <div class="filters" role="group" aria-label="Category">
    {#each found as name (name)}
      <button class="chip" aria-pressed={category === name} onclick={() => view(mode, name)}>{name}</button>
    {/each}
  </div>
{/if}

{#if news || !lost.news}
  <section class="card">
    {#if !digest && list.of === wanted && list.changed}
      <p class="muted changed">This list has changed since you opened it. <button class="small" onclick={() => fill()} disabled={listing}>Show the new one</button></p>
    {/if}
    <ul class="stories">
      {#each items as item (item.id)}
        {@const at = key(item)}
        {@const long = summary(item)}
        <li class="item">
          <span class="score" class:high={item.score >= 7} title={item.score < 0 ? 'Not sorted yet' : `Matters ${item.score} of 10`}>{item.score < 0 ? '·' : item.score}</span>
          <div class="what">
            <a href={item.url} target="_blank" rel="noopener noreferrer">{item.title}</a>
            {#if open[at] && long.more}
              <p class="muted basis">{bases[long.basis] ?? 'AI summary · coverage unknown'}</p>
              <p class="brief long">{long.more.replace(/^- /gm, '• ')}</p>
            {:else if item.brief || item.summary}<p class={{ brief: true, clamp: !item.brief }}><span class="muted">{item.brief ? 'AI' : 'Excerpt'} ·</span> {item.brief || item.summary}</p>{/if}
            {#if unread[at]}<p class="error brief" role="alert">{unread[at]}</p>{/if}
            <div class="about">
              <span class="muted">{item.source}{item.category ? ` · ${item.category}` : ''} · {ago(item.published)}</span>
              {#if settings?.model.model || long.more}
                <button class="small quiet" onclick={() => summarise(item)} disabled={reading !== null} aria-expanded={!!open[at]}>
                  <ListCollapse size={14} />{reading === at ? 'Reading…' : open[at] ? 'Less' : 'Summarize'}
                </button>
              {/if}
            </div>
          </div>
        </li>
      {:else}
        {#if !lost.list}
          <li class="muted">{!news || listing ? 'Loading…' : !news.sources.length ? 'Follow a few sources below.' : !news.items.length ? 'Nothing yet: press Refresh.' : digest ? 'Nothing stands out today.' : 'Nothing here now.'}</li>
        {/if}
      {/each}
    </ul>
    {#if digest}
      {#if items.length}<p class="muted end">That is what matters today.</p>{/if}
      <button class="wide quiet" onclick={() => view('recent')}>Show recent articles</button>
    {:else if lost.list}
      <p class="error end">The list could not be loaded.</p>
      <button class="wide quiet" onclick={() => fill(again)} disabled={listing}>Try again</button>
    {:else if list.of === wanted && list.next}
      <p class="muted end">{items.length} of {list.total} {category ? 'articles' : 'recent articles'}</p>
      <button class="wide quiet" onclick={() => fill('more')} disabled={listing || !!busy}>{listing ? 'Loading…' : 'Show more'}</button>
    {/if}
  </section>
{/if}

<div class="news-settings">
<details class="card" bind:open={choosing}>
  <summary class="icon"><Rss size={16} />Sources</summary>
  <ul>
    {#each news?.sources ?? [] as source (source.id)}
      <li class="line">
        <span class="text">{source.name}<span class="muted own-line clip">{source.url}</span>
          <span class={['own-line', source.failed ? 'error failure' : 'muted']}>{source.failed ? `Could not be refreshed: ${sentence(source.failed)} ` : ''}{source.fetched ? `Last refreshed ${since(source.fetched)}` : 'Not refreshed yet'}</span></span>
        <button class="ghost square" onclick={() => drop(source)} aria-label="Stop following {source.name}"><Trash2 size={16} /></button>
      </li>
    {/each}
  </ul>
  <form class="row" onsubmit={submit}>
    <input bind:value={url} placeholder="RSS or Atom URL" aria-label="Feed address" autocapitalize="off" />
    <button disabled={!!busy || !url.trim()}><Plus size={16} />Add</button>
  </form>
  <div class="chips">
    {#each suggested.filter(([, u]) => !followed.has(u)) as [name, address] (address)}
      <button class="chip" onclick={() => add(address, name)} disabled={!!busy}><Plus size={13} />{name}</button>
    {/each}
  </div>
</details>

{#if settings}
  <details class="card">
    <summary class="icon"><SlidersHorizontal size={16} />What matters to you</summary>
    <div class="sheet">
      <label class="field">Priorities, in your own words
        <textarea rows="4" bind:value={draft.priorities} onchange={savePriorities} maxlength="2000"></textarea>
      </label>
      {@render notSaved('priorities', savePriorities)}
      <label class="field">Categories, separated by commas
        <input bind:value={draft.categories} onchange={saveCategories} />
      </label>
      {@render notSaved('categories', saveCategories)}
      <ModelPicker value={settings.model} set={(model) => change({ model })} />
      <label class="inline"><input type="checkbox" checked={settings.auto} onchange={saveAuto} />Sort new items shortly before the morning and evening briefing (a local model only when its computer is awake)</label>
      <p class="muted">You can also tell the chat: “show me less sport” and it changes this, after asking.</p>
    </div>
  </details>
{/if}
</div>

<style>
  .top-row {
    margin-top: 0;
  }
  summary {
    cursor: pointer;
  }
  .own-line {
    display: block;
  }
  .modes {
    margin-bottom: var(--gap);
  }
  .changed {
    margin: 0 0 0.5rem;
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
  .item {
    display: flex;
    gap: 0.75rem;
    padding: 0.7rem 0;
  }
  .score {
    flex: none;
    width: 1.75rem;
    height: 1.75rem;
    display: grid;
    place-items: center;
    border-radius: 50%;
    background: color-mix(in srgb, var(--fg) 7%, transparent);
    font-size: 0.8rem;
    font-variant-numeric: tabular-nums;
    color: var(--muted);
  }
  .score.high {
    background: color-mix(in srgb, var(--accent) 18%, transparent);
    color: var(--accent);
    font-weight: 700;
  }
  .what {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .what a {
    color: var(--fg);
    font-weight: 600;
    text-decoration: none;
  }
  .what a:visited {
    color: var(--muted);
  }
  .brief {
    margin: 0.25rem 0;
    font-size: 0.9rem;
  }
  .basis {
    margin: 0.25rem 0 0;
  }
  .failure {
    font-size: 0.85rem;
  }
  .long {
    white-space: pre-line;
  }
  .about {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.25rem 0.75rem;
  }
  .about button {
    flex: none;
  }
  .end {
    height: auto;
    margin: 0.75rem 0 0.5rem;
    text-align: center;
  }
  .clamp {
    display: -webkit-box;
    -webkit-line-clamp: 3;
    line-clamp: 3;
    -webkit-box-orient: vertical;
    overflow: hidden;
    color: var(--muted);
  }
  .chips .chip {
    height: 2.1rem;
  }
</style>
