<script>
  import { ListCollapse, Plus, RefreshCw, Rss, SlidersHorizontal, Sparkles, Trash2 } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import * as prefs from '../lib/prefs.js';
  import { ago } from '../lib/ago.js';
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
  let shown = $state(30);
  let categories = $state('');
  let priorities = $state('');
  // The front of the page ends: what matters today, then the rest if you like.
  let all = $state(false);
  let open = $state({});
  let reading = $state(null);

  async function load() {
    cache.news = await api('GET', 'news');
  }
  async function loadSettings() {
    settings = await prefs.load('news');
    categories = settings.categories.join(', ');
    priorities = settings.priorities;
  }
  $effect(() => {
    refresh;
    load().catch(() => {});
    loadSettings().catch(() => {});
  });

  const matters = $derived((news?.items ?? []).filter((i) => i.score >= 6 && i.published > Date.now() / 1000 - 2 * 86400).slice(0, 10));
  const digest = $derived(!category && !all && matters.length > 0);
  const items = $derived(digest ? matters : (news?.items ?? []).filter((i) => !category || i.category === category));
  const found = $derived([...new Set((news?.items ?? []).map((i) => i.category).filter(Boolean))]);
  const unsorted = $derived((news?.items ?? []).filter((i) => i.score < 0).length);
  const followed = $derived(new Set((news?.sources ?? []).map((s) => s.url)));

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

  const fetchNow = () => run('fetch', () => api('POST', 'news/refresh'));
  const sort = () => run('sort', () => api('POST', 'news/sort'));
  const add = (address, name) => run('add', () => api('POST', 'news/sources', { url: address, name }));
  const drop = (source) => confirm(`Stop following ${source.name}?`) && run('drop', () => api('DELETE', `news/sources/${source.id}`));
  const change = (fields) => run('settings', async () => (await prefs.set('news', fields), await loadSettings()));

  async function summarise(item) {
    if (item.more) {
      open[item.id] = !open[item.id];
      return;
    }
    reading = item.id;
    problem = '';
    try {
      await api('POST', `news/${item.id}/summary`);
      open[item.id] = true;
      await load();
    } catch (error) {
      problem = error.message;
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

<div class="row top-row">
  <button class="primary" onclick={sort} disabled={!!busy || !unsorted}><Sparkles size={16} />{busy === 'sort' ? 'Sorting…' : unsorted ? `Sort ${Math.min(unsorted, 40)} with AI` : 'All sorted'}</button>
  <button onclick={fetchNow} disabled={!!busy}><RefreshCw size={16} />{busy === 'fetch' ? 'Fetching…' : 'Refresh'}</button>
</div>

{#if problem}<p class="error" role="alert">{problem}</p>{/if}
{#if settings && !settings.model.model && news?.sources.length}
  <p class="muted">Choose a model under “What matters to you” below, and the news is sorted for you before each briefing.</p>
{/if}
{#each news?.errors ?? [] as error (error)}<p class="error">{error}</p>{/each}

{#if found.length}
  <div class="filters" role="group" aria-label="Category">
    <button class="chip" aria-pressed={!category} onclick={() => (category = '')}>Top</button>
    {#each found as name (name)}
      <button class="chip" aria-pressed={category === name} onclick={() => (category = name)}>{name}</button>
    {/each}
  </div>
{/if}

<section class="card">
  <ul class="stories">
    {#each items.slice(0, shown) as item (item.id)}
      <li class="item">
        <span class="score" class:high={item.score >= 7} title={item.score < 0 ? 'Not sorted yet' : `Matters ${item.score} of 10`}>{item.score < 0 ? '·' : item.score}</span>
        <div class="what">
          <a href={item.url} target="_blank" rel="noopener noreferrer">{item.title}</a>
          {#if open[item.id] && item.more}<p class="brief long">{item.more.replace(/^- /gm, '• ')}</p>
          {:else if item.brief || item.summary}<p class={{ brief: true, clamp: !item.brief }}>{item.brief || item.summary}</p>{/if}
          <div class="about">
            <span class="muted">{item.source}{item.category ? ` · ${item.category}` : ''} · {ago(item.published)}</span>
            {#if settings?.model.model || item.more}
              <button class="small quiet" onclick={() => summarise(item)} disabled={reading !== null} aria-expanded={!!open[item.id]}>
                <ListCollapse size={14} />{reading === item.id ? 'Reading…' : open[item.id] ? 'Less' : 'Summarize'}
              </button>
            {/if}
          </div>
        </div>
      </li>
    {:else}
      <li class="muted">{!news ? 'Loading…' : news.sources.length ? 'Nothing yet: press Refresh.' : 'Follow a few sources below.'}</li>
    {/each}
  </ul>
  {#if digest}
    <p class="muted end">That is what matters today.</p>
    <button class="wide quiet" onclick={() => (all = true)}>Show everything</button>
  {:else if items.length > shown}<button class="wide quiet" onclick={() => (shown += 30)}>Show more</button>{/if}
</section>

<div class="news-settings">
<details class="card" open={news && !news.sources.length}>
  <summary class="icon"><Rss size={16} />Sources</summary>
  <ul>
    {#each news?.sources ?? [] as source (source.id)}
      <li class="line">
        <span class="text">{source.name}<span class="muted own-line clip">{source.url}</span></span>
        <button class="ghost square" onclick={() => drop(source)} aria-label="Stop following {source.name}"><Trash2 size={16} /></button>
      </li>
    {/each}
  </ul>
  <form class="row" onsubmit={submit}>
    <input bind:value={url} placeholder="Address of an RSS or Atom feed" aria-label="Feed address" autocapitalize="off" />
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
        <textarea rows="4" bind:value={priorities} onchange={() => change({ priorities })} maxlength="2000"></textarea>
      </label>
      <label class="field">Categories, separated by commas
        <input bind:value={categories} onchange={() => change({ categories: categories.split(',').map((c) => c.trim()).filter(Boolean) })} />
      </label>
      <ModelPicker value={settings.model} set={(model) => change({ model })} />
      <label class="inline"><input type="checkbox" checked={settings.auto} onchange={(e) => change({ auto: e.currentTarget.checked })} />Sort new items shortly before the morning and evening briefing (a local model only when its computer is awake)</label>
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
