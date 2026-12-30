<script>
  import { tick } from 'svelte';
  import { ArrowUp, Brain, Database, FileText, Globe, Image, Paperclip, PencilLine, Plus, RotateCcw, Square, Trash2, Wrench, X } from '@lucide/svelte';
  import { cancel, change, chat, choose, fresh, loadChats, loadModels, open, remove, removeMessage, retry, send, settings } from '../lib/chat.svelte.js';
  import { attach } from '../lib/files.js';
  import { render } from '../lib/markdown.js';
  import { ago } from '../lib/ago.js';
  import Ask from './Ask.svelte';

  let { refresh } = $props();

  let text = $state('');
  let box;
  let end;
  // Follow the reply only while the reader is at the bottom.
  let following = true;

  $effect(() => {
    refresh;
    loadModels().catch(() => {});
    loadChats().catch(() => {});
  });

  $effect(() => {
    chat.messages.at(-1)?.content;
    chat.messages.length;
    chat.note;
    if (following) tick().then(() => end?.scrollIntoView({ block: 'end' }));
  });

  const scrolled = () => (following = window.innerHeight + window.scrollY >= document.body.scrollHeight - 80);

  // Current models by provider; earlier versions in a group of their own.
  const groups = $derived(
    [
      ['Claude', (m) => m.provider === 'claude' && !m.older],
      ['Codex', (m) => m.provider === 'codex'],
      ['Your computers', (m) => m.provider.startsWith('local')],
      ['Earlier Claude versions', (m) => m.older],
    ]
      .map(([label, has]) => ({ label, models: chat.models.filter(has) }))
      .filter((g) => g.models.length),
  );
  const current = $derived(chat.models.find((m) => `${m.provider}:${m.model}` === chat.model));
  const chosen = $derived(settings());

  $effect(() => {
    if (!chat.draft) return;
    text = chat.draft;
    chat.draft = '';
    tick().then(grow);
  });

  let files = $state([]);
  let problem = $state('');

  async function add(list) {
    problem = '';
    for (const file of list) {
      try {
        const added = await attach(file);
        if (added.mime.startsWith('image/') && !current?.images) throw new Error('This model cannot look at images.');
        files.push(added);
      } catch (error) {
        problem = error.message;
      }
    }
  }

  function picked(event) {
    add([...event.currentTarget.files]);
    event.currentTarget.value = '';
  }

  function pasted(event) {
    const list = [...event.clipboardData.files];
    if (!list.length) return;
    event.preventDefault();
    add(list);
  }

  // An image already attached must not go to a model that cannot see it.
  const blocked = $derived(!current?.images && files.some((f) => f.mime.startsWith('image/')));
  const known = $derived(chat.models.some((m) => `${m.provider}:${m.model}` === chat.model));

  async function submit(event) {
    event?.preventDefault();
    const message = text.trim();
    if ((!message && !files.length) || chat.busy || !chat.model || blocked) return;
    const sending = files;
    text = '';
    files = [];
    following = true;
    await tick();
    box.style.height = '';
    await send(message, sending);
  }

  // Enter sends on a keyboard; on a phone it starts a new line.
  function keys(event) {
    if (event.key === 'Enter' && !event.shiftKey && !event.isComposing && matchMedia('(pointer: fine)').matches) {
      submit(event);
    }
  }

  function grow() {
    box.style.height = 'auto';
    box.style.height = `${box.scrollHeight + 2}px`;
  }

  const named = (key) => chat.models.find((m) => `${m.provider}:${m.model}` === key)?.name ?? key.split(':').slice(1).join(':').split('/').at(-1);
  const when = (at) => (ago(at) === 'now' ? 'just now' : ago(at));

  async function copy(event) {
    const button = event.target.closest('[data-copy]');
    if (!button) return;
    await navigator.clipboard.writeText(button.closest('figure').querySelector('code').textContent);
    button.textContent = 'Copied';
    setTimeout(() => (button.textContent = 'Copy'), 1500);
  }
</script>

<svelte:window onscroll={scrolled} />

<div class="top">
<div class="bar">
  <select aria-label="Model" value={chat.model} onchange={(e) => choose(e.currentTarget.value)}>
    {#if chat.model && !known}<option value={chat.model}>{chat.model}</option>{/if}
    {#each groups as group (group.label)}
      <optgroup label={group.label}>
        {#each group.models as m (m.model)}<option value="{m.provider}:{m.model}">{m.name}</option>{/each}
      </optgroup>
    {/each}
  </select>
  <button onclick={fresh} disabled={!chat.messages.length}><Plus size={16} />New</button>
</div>

<div class="options">
  <label title={current?.detail}>
    <Brain size={16} /><span class="muted">Thinking</span>
    <select value={current?.efforts.includes(chosen.effort) ? chosen.effort : ''} onchange={(e) => change({ effort: e.currentTarget.value })} disabled={!current?.efforts.length}>
      <option value="">auto</option>
      {#each current?.efforts ?? [] as effort (effort)}<option value={effort}>{effort}</option>{/each}
    </select>
  </label>
  <label>
    <Globe size={16} /><span class="muted">Internet</span>
    <select value={chosen.internet} onchange={(e) => change({ internet: e.currentTarget.value })}>
      <option value="allow">always</option>
      <option value="auto">auto</option>
      <option value="ask">ask</option>
      <option value="deny">never</option>
    </select>
  </label>
  <label>
    <Database size={16} /><span class="muted">Read</span>
    <select value={chosen.data} onchange={(e) => change({ data: e.currentTarget.value })}>
      <option value="allow">always</option>
      <option value="auto">auto</option>
      <option value="ask">ask</option>
      <option value="deny">never</option>
    </select>
  </label>
  <label>
    <PencilLine size={16} /><span class="muted">Write</span>
    <select value={chosen.write} onchange={(e) => change({ write: e.currentTarget.value })}>
      <option value="allow">always</option>
      <option value="auto">auto</option>
      <option value="ask">ask</option>
      <option value="deny">never</option>
    </select>
  </label>
</div>
</div>

{#each chat.notes as note (note)}<p class="muted">{note}</p>{/each}

{#if chat.messages.length}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="talk" onclick={copy}>
    {#each chat.messages as message, i (i)}
      <div class={['turn', message.role === 'user' ? 'from-me' : 'from-model']}>
        {#if message.role === 'user'}
          <div class="mine">
            {#each message.files ?? [] as file}
              {#if file.mime.startsWith('image/')}<img src="data:{file.mime};base64,{file.data}" alt={file.name} />
              {:else}<span class="chip"><FileText size={14} />{file.name}</span>{/if}
            {/each}
            {message.content}
          </div>
        {:else}
          <div class="reply">
            {#each message.tools ?? [] as tool}<p class="muted icon"><Wrench size={14} />{tool}</p>{/each}
            <div class="md">{@html render(message.content)}</div>
            {#if chat.busy && i === chat.messages.length - 1}
              <p class="muted pulse" role="status">{chat.note || (message.content ? '●' : 'Thinking…')}</p>
            {/if}
            {#if message.error}<p class="error" role="alert">{message.error}</p>{/if}
          </div>
        {/if}
        {#if !chat.busy}
          <button class="quiet drop" onclick={() => confirm('Delete this message?') && removeMessage(i)} aria-label="Delete message" title="Delete message"><Trash2 size={14} /></button>
        {/if}
      </div>
    {/each}
  </div>
  {#if !chat.busy}
    <div class="row">
      <button class="quiet" onclick={retry}><RotateCcw size={15} />Try again</button>
    </div>
  {/if}
{:else if chat.chats.length}
  <ul class="card chats" aria-label="Earlier chats">
    {#each chat.chats as item (item.id)}
      <li class="line">
        <button class="text" onclick={() => open(item.id)}>
          <span class="clip">{item.title}</span>
          <small class="muted clip">{named(item.model)} · {when(item.at)}</small>
        </button>
        <button class="ghost square" onclick={() => confirm(`Delete “${item.title}”?`) && remove(item.id)} aria-label="Delete chat: {item.title}" title="Delete chat"><Trash2 size={16} /></button>
      </li>
    {/each}
  </ul>
{:else}
  <p class="muted">Ask something below.</p>
{/if}
<Ask />
<div bind:this={end} class="end"></div>

<form class="composer" onsubmit={submit}>
  {#if problem}<p class="error" role="alert">{problem}</p>{/if}
  {#if blocked}<p class="error" role="alert">This model cannot look at images.</p>{/if}
  {#if files.length}
    <div class="chips">
      {#each files as file, i}
        <span class="chip">
          {#if file.mime.startsWith('image/')}<img src="data:{file.mime};base64,{file.data}" alt="" />{:else}<FileText size={14} />{/if}
          {file.name}
          <button type="button" onclick={() => files.splice(i, 1)} aria-label="Remove {file.name}"><X size={14} /></button>
        </span>
      {/each}
    </div>
  {/if}
  <div class="compose">
    <label class="button square" title="Attach a text file"><Paperclip size={18} /><input type="file" multiple onchange={picked} hidden aria-label="Attach a file" /></label>
    <label class={['button', 'square', { off: !current?.images }]} title={current?.images ? 'Attach an image' : 'This model cannot look at images'}>
      <Image size={18} /><input type="file" accept="image/*" multiple onchange={picked} hidden disabled={!current?.images} aria-label="Attach an image" />
    </label>
    <textarea bind:this={box} bind:value={text} rows="1" placeholder="Message" aria-label="Message" onkeydown={keys} oninput={grow} onpaste={pasted}></textarea>
    {#if chat.busy}
      <button type="button" class="square" onclick={cancel} aria-label="Stop"><Square size={18} /></button>
    {:else}
      <button class="primary square" disabled={(!text.trim() && !files.length) || !chat.model || blocked} aria-label="Send"><ArrowUp size={20} /></button>
    {/if}
  </div>
</form>

<style>
  .turn {
    position: relative;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    min-width: 0;
  }
  .from-me {
    align-items: flex-end;
  }
  .reply {
    align-self: stretch;
  }
  .drop {
    height: 2rem;
    min-height: 0;
    margin-block: 0 -0.6rem;
    opacity: 0.55;
  }
  /* With a mouse it shows when asked for, in the space between messages. A
     finger cannot hover. */
  @media (hover: hover) {
    .drop {
      position: absolute;
      top: 100%;
      z-index: 1;
      height: 1.25rem;
      margin: 0;
      opacity: 0;
    }
    .turn:hover .drop,
    .drop:focus-visible {
      opacity: 1;
    }
  }
  .chats {
    margin-top: 1rem;
    padding-block: 0.3rem;
  }
  .chats .text {
    flex-direction: column;
    align-items: stretch;
    gap: 0.1rem;
    padding-block: 0.4rem;
  }
</style>
