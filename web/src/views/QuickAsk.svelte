<script>
  import { ArrowUp, MessageSquare, SlidersHorizontal, Square, Wrench } from '@lucide/svelte';
  import { cancel, chat, choose, fresh, loadModels, send } from '../lib/chat.svelte.js';
  import { render } from '../lib/markdown.js';
  import * as prefs from '../lib/prefs.js';
  import { loadPending } from '../lib/cache.svelte.js';
  import Ask from './Ask.svelte';
  import ModelPicker from './ModelPicker.svelte';

  let { refresh } = $props();

  const SAY = { allow: 'always', auto: 'auto', ask: 'ask', deny: 'never' };

  let text = $state('');
  let home = $state(JSON.parse(localStorage.getItem('home') || 'null'));
  let open = $state(false);
  // Only the reply to a question asked here is shown here.
  let asked = $state(false);

  async function load() {
    home = await prefs.load('home');
    localStorage.setItem('home', JSON.stringify(home));
  }
  $effect(() => {
    refresh;
    load().catch(() => {});
    loadModels().catch(() => {});
  });

  async function change(fields) {
    home = { ...home, ...fields };
    await prefs.set('home', fields);
    await load();
  }

  const key = $derived(home?.model ? `${home.provider}:${home.model}` : chat.model);
  const name = $derived(chat.models.find((m) => `${m.provider}:${m.model}` === key)?.name ?? 'No model');
  const reply = $derived(asked && chat.messages.at(-1)?.role === 'assistant' ? chat.messages.at(-1) : null);

  async function ask(event) {
    event.preventDefault();
    const question = text.trim();
    if (!question || chat.busy || !key) return;
    fresh();
    asked = true;
    text = '';
    const effort = home?.effort ?? '';
    await send(question, [], { model: key, internet: may('internet'), data: may('data'), write: may('write'), effort, unattended: true });
    await loadPending();
  }

  // What the server takes an unset permission to be.
  const may = (what) => home?.[what] || { internet: 'auto', data: 'allow', write: 'ask' }[what];

  function more() {
    choose(key);
    location.hash = 'chat';
  }

  function keys(event) {
    if (event.key === 'Enter' && !event.shiftKey && !event.isComposing && matchMedia('(pointer: fine)').matches) ask(event);
  }
</script>

<section class="card quickask">
  <form class="compose" onsubmit={ask}>
    <textarea bind:value={text} rows="1" placeholder="Ask or tell Trove…" aria-label="Ask a model" onkeydown={keys}></textarea>
    {#if chat.busy}
      <button type="button" class="square" onclick={cancel} aria-label="Stop"><Square size={16} /></button>
    {:else}
      <button class="primary square" disabled={!text.trim() || !key} aria-label="Send"><ArrowUp size={18} /></button>
    {/if}
  </form>
  <button type="button" class="quiet options-line" aria-expanded={open} onclick={() => (open = !open)}>
    <SlidersHorizontal size={14} />
    <span class="wrap">{name} · read: {SAY[may('data')]} · change: {may('write') === 'ask' ? 'ask later' : SAY[may('write')]} · web: {SAY[may('internet')]}</span>
  </button>
  {#if open && home}
    <div class="choices">
      <ModelPicker value={home} set={(picked) => change(picked)} none="The chat's last model" />
      <div class="permissions">
        {#each [['internet', 'Web'], ['data', 'Read my data'], ['write', 'Change it']] as [what, label] (what)}
          <label class="field">{label}
            <select value={may(what)} onchange={(e) => change({ [what]: e.currentTarget.value })}>
              {#each Object.entries(SAY) as [value, word] (value)}
                <option {value}>{what === 'write' && value === 'ask' ? 'later' : word}</option>
              {/each}
            </select>
          </label>
        {/each}
      </div>
    </div>
  {/if}

  {#if reply}
    <div class="answer">
      {#each reply.tools ?? [] as tool}<p class="muted icon"><Wrench size={14} />{tool}</p>{/each}
      <div class="md">{@html render(reply.content)}</div>
      {#if chat.busy}<p class="muted pulse" role="status">{chat.note || (reply.content ? '●' : 'Thinking…')}</p>{/if}
      {#if reply.error}<p class="error" role="alert">{reply.error}</p>{/if}
    </div>
    <Ask />
    {#if !chat.busy}
      <div class="row">
        <button type="button" class="small" onclick={more}><MessageSquare size={15} />Continue in chat</button>
        <button type="button" class="small quiet" onclick={() => (asked = false)}>Close</button>
      </div>
    {/if}
  {/if}
</section>

<style>
  .wrap {
    min-width: 0;
    white-space: normal;
    text-align: left;
  }
  .compose textarea {
    flex: 1;
    min-height: var(--control);
    max-height: 30vh;
    margin: 0;
    resize: none;
    field-sizing: content;
  }
  .options-line {
    max-width: 100%;
    margin-top: 0.4rem;
    justify-content: flex-start;
    padding-inline: 0.25rem;
    height: auto;
    min-height: 2rem;
  }
  .choices {
    display: grid;
    gap: 0.6rem;
    margin-top: 0.5rem;
  }
  .permissions {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 0.6rem;
  }
  .answer {
    margin-top: 0.75rem;
    padding-top: 0.75rem;
    border-top: 1px solid var(--line);
    max-height: 50vh;
    overflow-y: auto;
    overflow-wrap: anywhere;
  }
</style>
