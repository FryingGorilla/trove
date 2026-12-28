<script>
  // What matters now, picked from everything. Off until turned on.
  import { RefreshCw, SlidersHorizontal, Sparkles, ThumbsDown, Trash2, X } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { ago } from '../lib/ago.js';
  import { cache, loadBrief } from '../lib/cache.svelte.js';
  import * as prefs from '../lib/prefs.js';
  import ModelPicker from './ModelPicker.svelte';

  let { refresh } = $props();
  let busy = $state(false);
  let problem = $state('');
  let open = $state(false);

  const data = $derived(cache.brief);
  const settings = $derived(data?.settings);
  const brief = $derived(data?.brief);
  const GROUPS = [['needs_you', 'Needs you'], ['today', 'Today'], ['soon', 'Coming up'], ['fyi', 'Worth knowing']];

  $effect(() => {
    refresh;
    loadBrief();
  });

  async function run(work) {
    problem = '';
    try {
      await work();
    } catch (error) {
      problem = error.message;
    }
    await loadBrief();
  }
  async function write() {
    busy = true;
    await run(() => api('POST', 'brief'));
    busy = false;
  }
  const set = (fields) => run(() => prefs.set('brief', fields));
  async function turnOn() {
    await set({ enabled: true });
    if (!cache.brief?.model) open = true;
    else if (!cache.brief.brief) await write();
  }
  const hide = (item, less) => run(() => api('POST', 'brief/hide', { key: item.key, title: item.title, less }));
  const unhide = (key) => run(() => api('DELETE', `brief/hide?key=${encodeURIComponent(key)}`));
</script>

{#if settings && !settings.enabled}
  <section class="card invite">
    <p class="icon"><Sparkles size={18} /><span><strong>Briefing</strong><br /><span class="muted">What matters from your calendar, tasks, school, messages and news, in a few lines.</span></span></p>
    <button class="small" onclick={turnOn}>Turn on</button>
  </section>
{:else if settings}
  <section class="card brief" aria-busy={busy}>
    <header>
      <h2>Briefing {#if brief}<span>· {ago(brief.at)}</span>{/if}</h2>
      <button class="small quiet" onclick={write} disabled={busy || !data.model}><RefreshCw size={15} />{busy ? 'Reading…' : brief ? 'Update' : 'Write it'}</button>
      <button class="small quiet square" onclick={() => (open = !open)} aria-expanded={open} aria-label="Briefing settings"><SlidersHorizontal size={15} /></button>
    </header>
    {#if problem || data.error}<p class="error" role="alert">{problem || data.error}</p>{/if}
    {#if !data.model}<p class="muted">Pick a model to write it.</p>{/if}

    {#if brief}
      <p class="headline">{brief.headline}</p>
      {#each GROUPS as [kind, title] (kind)}
        {@const items = brief.items.filter((i) => i.kind === kind)}
        {#if items.length}
          <h3 class={kind}>{title}</h3>
          <ul>
            {#each items as item (item.key + item.title)}
              <li>
                <svelte:element this={item.link ? 'a' : 'div'} class="what" href={item.link || undefined} target={item.link.startsWith('http') ? '_blank' : undefined} rel="noreferrer">
                  <strong>{item.title}</strong>
                  {#if item.why}<span class="muted">{item.why}</span>{/if}
                </svelte:element>
                <button class="quiet square" onclick={() => hide(item, false)} aria-label="Done with: {item.title}" title="Done with this"><X size={15} /></button>
                <button class="quiet square" onclick={() => hide(item, true)} aria-label="Fewer like: {item.title}" title="Show fewer like this"><ThumbsDown size={14} /></button>
              </li>
            {/each}
          </ul>
        {/if}
      {/each}
      {#if !brief.items.length}<p class="muted">Nothing needs you.</p>{/if}
    {/if}

    {#if open}
      <div class="setup">
        <ModelPicker value={settings.model} set={(model) => set({ model })} none="The quick prompt's model" />
        <label class="field">What matters to you
          <textarea rows="2" maxlength="1000" value={settings.care} placeholder="Deadlines and anything about the maths olympiad. No sports." onchange={(e) => set({ care: e.currentTarget.value })}></textarea>
        </label>
        <div class="clocks">
          <label class="field">Every morning at<input type="time" value={settings.morning} onchange={(e) => set({ morning: e.currentTarget.value })} /></label>
          <label class="field">And evening at<input type="time" value={settings.evening} onchange={(e) => set({ evening: e.currentTarget.value })} /></label>
        </div>
        <p class="muted">An empty time means only when you press Update. The model you pick reads the material, message previews included; one on your own computer keeps it at home.</p>
        {#if data.less.length}
          <div>
            <h3>Shown less</h3>
            <ul>
              {#each data.less as l (l.key)}
                <li><span class="what">{l.title}</span><button class="quiet square" onclick={() => unhide(l.key)} aria-label="Show again: {l.title}"><Trash2 size={14} /></button></li>
              {/each}
            </ul>
          </div>
        {/if}
        <button class="small danger" onclick={() => (set({ enabled: false }), (open = false))}>Turn the briefing off</button>
      </div>
    {/if}
  </section>
{/if}

<style>
  .invite {
    display: flex;
    align-items: center;
    gap: 0.75rem;
    flex-wrap: wrap;
    justify-content: space-between;
  }
  .invite p {
    margin: 0;
    flex: 1;
    min-width: 14rem;
    align-items: flex-start;
  }
  header {
    display: flex;
    align-items: center;
    gap: 0.25rem;
  }
  header h2 {
    flex: 1;
    margin: 0;
  }
  .headline {
    margin: 0.6rem 0;
    font-size: 1.05rem;
    line-height: 1.45;
  }
  h3 {
    margin: 0.9rem 0 0.1rem;
    font-size: 0.75rem;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--muted);
  }
  h3.needs_you {
    color: var(--accent);
  }
  li {
    display: flex;
    align-items: center;
    gap: 0.15rem;
  }
  .what {
    flex: 1;
    display: grid;
    min-width: 0;
    gap: 0.1rem;
    color: inherit;
    text-decoration: none;
    overflow-wrap: anywhere;
  }
  a.what:hover strong {
    text-decoration: underline;
  }
  .what span {
    font-size: 0.88rem;
  }
  .setup {
    display: grid;
    gap: 0.7rem;
    margin-top: 0.9rem;
    padding-top: 0.9rem;
    border-top: 1px solid var(--line);
  }
  .clocks {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(9rem, 1fr));
    gap: 0.6rem;
  }
  .setup > .danger {
    justify-self: start;
  }
</style>
