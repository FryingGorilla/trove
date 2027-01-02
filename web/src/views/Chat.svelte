<script>
  import { tick, untrack } from 'svelte';
  import { MediaQuery } from 'svelte/reactivity';
  import { Brain, Check, Copy, Database, FileText, FolderOpen, Globe, History, MessageCircleDashed, PencilLine, RotateCcw, SlidersHorizontal, SquarePen, SquareTerminal, Trash2, X } from '@lucide/svelte';
  import { catchUp, change, chat, choose, edit, fresh, loadModels, open, removeMessage, retry, seen, settings } from '../lib/chat.svelte.js';
  import { address } from '../lib/workspace.js';
  import Ask from './Ask.svelte';
  import ChatFiles from './ChatFiles.svelte';
  import ChatList from './ChatList.svelte';
  import Composer from './Composer.svelte';
  import Reply from './Reply.svelte';

  let { refresh } = $props();

  let end;
  const wide = new MediaQuery('(min-width: 1540px) and (min-width: 96rem)');
  const beside = $derived(wide.current && chat.chats.length > 0);
  const started = $derived(chat.messages.length > 0 || chat.id !== null);
  // Follow the reply only while the reader is at the bottom.
  let following = true;
  let choosing = $state(false); // what it may do
  let listing = $state(''); // over this chat: "chats" or "files"
  let picked = $state(-1); // the message that shows what can be done with it
  let copied = $state(-1);

  // "#chat/12", as from a notification, opens that one.
  async function go() {
    const id = +location.hash.split('/')[1];
    if (!id) return catchUp();
    history.replaceState(null, '', '#chat');
    if (id !== chat.id || !chat.busy) await open(id);
  }
  $effect(() => {
    refresh;
    loadModels().catch(() => {});
    untrack(go).catch(() => {});
  });
  // What you look at counts as seen.
  $effect(() => {
    chat.shown = true;
    untrack(seen);
    return () => (chat.shown = false);
  });

  $effect(() => {
    chat.messages.at(-1)?.content;
    chat.messages.length;
    chat.messages.at(-1)?.steps?.length;
    chat.messages.at(-1)?.files?.length;
    chat.note;
    chat.asks.length;
    if (following && started) tick().then(() => end?.scrollIntoView({ block: 'end' }));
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
  const known = $derived(!!current);
  const chosen = $derived(settings());
  const maker = $derived({ claude: 'Anthropic', codex: 'OpenAI' }[current?.provider]);

  const SAY = { allow: 'always', auto: 'auto', ask: 'ask', deny: 'never' };
  const MAY = [
    ['internet', 'Internet', Globe],
    ['data', 'Read data', Database],
    ['write', 'Change', PencilLine],
  ];
  const effort = $derived(current?.efforts.includes(chosen.effort) ? chosen.effort : '');
  // Only once there can be something in its folder.
  const worked = $derived(chat.folder && chat.messages.some((m) => m.files?.some((f) => f.path) || m.steps?.some((s) => s.detail)));

  function start(temporary) {
    if ((chat.text || chat.files.length) && !confirm('Discard the unsent message and its attachments?')) return;
    if (chat.temporary && started && !confirm('Leave this temporary chat? Its messages will be lost.')) return;
    // A mode toggle should not summon a phone keyboard or move the input.
    const focus = started;
    fresh(temporary);
    following = true;
    if (focus) tick().then(() => {
      window.scrollTo(0, 0);
      document.querySelector('.composer textarea')?.focus({ preventScroll: true });
    });
    listing = '';
    picked = -1;
  }

  async function copy(i) {
    await navigator.clipboard.writeText(chat.messages[i].content);
    copied = i;
    setTimeout(() => (copied = -1), 1500);
  }

  // A tap on a message shows what can be done with it; on a code block's
  // button, it copies the code.
  async function tapped(event, i) {
    const button = event.target.closest('[data-copy]');
    if (!button) {
      if (!event.target.closest('a, button, details, .file') && getSelection().isCollapsed) picked = picked === i ? -1 : i;
      return;
    }
    await navigator.clipboard.writeText(button.closest('figure').querySelector('code').textContent);
    button.textContent = 'Copied';
    setTimeout(() => (button.textContent = 'Copy'), 1500);
  }
</script>

<svelte:window onscroll={scrolled} onhashchange={() => go().catch(() => {})} onkeydown={(e) => e.key === 'Escape' && (listing = '')} />

{#if beside && listing !== 'chats'}
  <aside class="card chat-history" aria-label="Chat history">
    <ChatList onnew={() => start(false)} blank={!started} onopen={() => { following = true; tick().then(() => end?.scrollIntoView({ block: 'end' })); }} />
  </aside>
{/if}

<div class="top">
  <div class="bar">
    <select aria-label="Model" value={chat.model} onchange={(e) => choose(e.currentTarget.value)}>
      {#if chat.model && !known}<option value={chat.model}>{chat.model.split(':').slice(1).join(':')}</option>{/if}
      {#each groups as group (group.label)}
        <optgroup label={group.label}>
          {#each group.models as m (m.model)}<option value="{m.provider}:{m.model}">{m.name}</option>{/each}
        </optgroup>
      {/each}
    </select>
    {#if !beside && chat.chats.length}
      <button type="button" class="named" onclick={() => (listing = 'chats')} aria-label="Earlier chats" title="Earlier chats"><History size={18} /><span>History</span></button>
    {/if}
    {#if !started}
      <button type="button" class="mode" onclick={() => start(!chat.temporary)} aria-pressed={chat.temporary} title="A chat that is not kept"><MessageCircleDashed size={18} />Temporary</button>
    {:else if !beside}
      <button type="button" class="mode" onclick={() => start(false)} aria-label="New chat" title="New chat"><SquarePen size={18} />New chat</button>
    {:else if worked}
      <button type="button" class="mode" onclick={() => (listing = 'files')} aria-label="Files in this chat" title="Files in this chat"><FolderOpen size={18} />Files</button>
    {/if}
  </div>
  <div class="tools">
    <button type="button" class="quiet may" aria-expanded={choosing} onclick={() => (choosing = !choosing)}>
      <SlidersHorizontal size={14} />
      <span>{[effort && `thinking ${effort}`, `web ${SAY[chosen.internet]}`, `read ${SAY[chosen.data]}`, `change ${SAY[chosen.write]}`, chat.works && `scripts ${chosen.scripts ? 'on' : 'off'}`].filter(Boolean).join(' · ')}</span>
    </button>
    {#if !beside && worked}<button type="button" class="named quiet files" onclick={() => (listing = 'files')} aria-label="Files in this chat" title="Files in this chat"><FolderOpen size={16} /><span>Files</span></button>{/if}
  </div>
  {#if choosing}
    <div class="options">
      <label title={current?.detail}>
        <span class="muted icon"><Brain size={16} />Thinking</span>
        <select value={effort} onchange={(e) => change({ effort: e.currentTarget.value })} disabled={!current?.efforts.length}>
          <option value="">auto</option>
          {#each current?.efforts ?? [] as level (level)}<option value={level}>{level}</option>{/each}
        </select>
      </label>
      {#each MAY as [what, label, Icon] (what)}
        <label>
          <span class="muted icon"><Icon size={16} />{label}</span>
          <select value={chosen[what]} onchange={(e) => change({ [what]: e.currentTarget.value })}>
            {#each Object.entries(SAY) as [value, word] (value)}<option {value}>{word}</option>{/each}
          </select>
        </label>
      {/each}
      {#if chat.works}
        <label title="Run scripts and make files in the workspace">
          <span class="muted icon"><SquareTerminal size={16} />Run scripts</span>
          <select aria-label="Run scripts and make files" value={chosen.scripts ? 'on' : 'off'} onchange={(e) => change({ scripts: e.currentTarget.value === 'on' })}>
            <option>on</option>
            <option>off</option>
          </select>
        </label>
      {/if}
    </div>
  {/if}
</div>

{#each chat.notes as note (note)}<p class="muted">{note}</p>{/each}

{#if chat.messages.length}
  {#if chat.temporary}<p class="muted icon passing"><MessageCircleDashed size={15} />Temporary: gone once you start another chat or close Trove.</p>{/if}
  <div class="talk">
    {#each chat.messages as message, i (i)}
      {@const last = i === chat.messages.length - 1}
      {@const mine = message.role === 'user'}
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <div class={['turn', mine ? 'from-me' : 'from-model', { shown: picked === i || (last && !mine) }]} onclick={(e) => tapped(e, i)}>
        {#if mine}
          {#each message.files?.filter((f) => f.mime.startsWith('image/')) ?? [] as file}<img class="sent" src="data:{file.mime};base64,{file.data}" alt={file.name} />{/each}
          {#each message.files?.filter((f) => !f.mime.startsWith('image/')) ?? [] as file}
            {#if file.path && chat.folder}
              <a class="chip sent" href={address(chat.folder, file)} target="_blank" rel="noopener noreferrer"><FileText size={14} /><span class="clip">{file.name}</span></a>
            {:else}
              <span class="chip sent"><FileText size={14} /><span class="clip">{file.name}</span></span>
            {/if}
          {/each}
          {#if message.content}<div class="mine">{message.content}</div>{/if}
        {:else}
          <div class="reply"><Reply {message} writing={chat.busy && last} /></div>
        {/if}
        {#if !chat.busy}
          <div class="acts">
            {#if message.content}<button type="button" class="quiet" onclick={() => copy(i)} aria-label="Copy" title="Copy">{#if copied === i}<Check size={15} />{:else}<Copy size={15} />{/if}</button>{/if}
            {#if mine}<button type="button" class="quiet" onclick={() => edit(i)} aria-label="Change and ask again" title="Change and ask again"><PencilLine size={15} /></button>{/if}
            {#if last}<button type="button" class="quiet" onclick={retry} aria-label="Try again" title="Try again"><RotateCcw size={15} /></button>{/if}
            <button type="button" class="quiet" onclick={() => confirm('Delete this message?') && removeMessage(i)} aria-label="Delete message" title="Delete"><Trash2 size={15} /></button>
          </div>
        {/if}
      </div>
    {/each}
  </div>
{:else if started}
  <p class="muted">No messages in this chat.</p>
{:else}
  <h1 class="new-chat">{chat.temporary ? 'Temporary chat' : 'New chat'}</h1>
{/if}
<Ask />
<div bind:this={end} class="end"></div>

{#if listing}
  <div class="modal" role="presentation" onclick={(e) => e.target === e.currentTarget && (listing = '')}>
    <div class="card window" role="dialog" aria-label={listing === 'files' ? 'Files in this chat' : 'Earlier chats'}>
      {#if listing === 'files'}<ChatFiles folder={chat.folder} />{:else}<ChatList onopen={() => (listing = '')} />{/if}
      <button type="button" onclick={() => (listing = '')}><X size={16} />Close</button>
    </div>
  </div>
{/if}

<Composer model={current} onsend={() => (following = true)} />
{#if chat.temporary && !started}
  <p class="muted about">
    Trove skips memory and forgets this chat when you start another or close Trove.
    {#if maker}{maker} still receives your messages.{/if}
  </p>
{/if}

<style>
  .named span {
    display: none;
  }
  @media (min-width: 34rem) {
    .named span {
      display: inline;
    }
  }
  /* Keep the same top inset at the start and end of a conversation. */
  .top {
    margin-top: -1.1rem;
    padding-top: 1.1rem;
  }
  @media (min-width: 52rem) {
    .top { margin-top: -1.5rem; padding-top: 1.5rem; }
  }
  @media (min-width: 1000px) and (min-width: 52rem) {
    .top { margin-top: -1.6rem; padding-top: 1.6rem; }
  }
  /* Temporary and the action for an open conversation share the right end. */
  .mode { flex: 0 0 8.8rem; }
  .bar select:only-child { flex: 0 1 calc(100% - 9.3rem); }
  .tools {
    display: flex;
    align-items: center;
    margin-top: 0.3rem;
  }
  .files {
    flex: none;
    margin-left: auto;
    height: 2rem;
  }
  .may {
    max-width: 100%;
    height: auto;
    min-height: 2rem;
    padding-inline: 0.65rem;
    justify-content: flex-start;
    text-align: left;
    white-space: normal;
    font-size: 0.8rem;
  }
  .talk {
    gap: 0.25rem;
  }
  .turn {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 0.35rem;
    min-width: 0;
  }
  .from-me {
    align-items: flex-end;
  }
  .reply {
    align-self: stretch;
  }
  .sent {
    max-width: min(18rem, 85%);
  }
  img.sent {
    max-height: 16rem;
    border-radius: 0.9rem;
  }
  .sent .clip {
    width: auto;
  }
  a.sent {
    color: inherit;
    text-decoration: none;
  }
  /* Its room is always there, so nothing moves when it shows. */
  .acts {
    display: flex;
    height: 2rem;
    margin-inline: -0.5rem;
    opacity: 0;
    pointer-events: none;
    transition: opacity 0.12s;
  }
  .acts button {
    width: 2.1rem;
    height: 2rem;
    padding: 0;
  }
  .shown .acts,
  .acts:focus-within {
    opacity: 1;
    pointer-events: auto;
  }
  @media (hover: hover) {
    .turn:hover .acts {
      opacity: 1;
      pointer-events: auto;
    }
  }
  .passing {
    font-size: 0.85rem;
  }
  .chat-history {
    position: fixed;
    top: 1.6rem;
    left: calc(12rem + var(--gutter));
    width: min(21rem, (100% - 70rem) / 2 - var(--gutter));
    max-height: calc(100dvh - 3.2rem);
    display: flex;
    flex-direction: column;
  }
  .chat-history :global(input) { flex: none; }
  .chat-history :global(.chats) { overflow-y: auto; overscroll-behavior: contain; }
  .new-chat { text-align: center; margin-top: 20dvh; }
  @media (min-width: 1000px) and (min-height: 640px) {
    .new-chat { margin-top: clamp(6rem, 26dvh, 23rem); }
    .new-chat ~ .end { height: 0; scroll-margin-bottom: 0; }
    .new-chat ~ :global(.composer) { position: static; width: 100%; padding-inline: 0; }
  }
  .about {
    max-width: 32rem;
    margin: 0.5rem auto;
    text-align: center;
  }
  @media (max-width: 999px), (max-height: 639px) {
    .new-chat ~ .end:has(~ .about) { height: 0; }
    .about { padding-bottom: 9rem; }
  }
  @media (max-height: 480px) {
    .new-chat { margin-top: 1.5rem; }
  }
  .window {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    max-height: min(44rem, calc(100dvh - 2rem));
  }
  .window :global(.chats) {
    overflow-y: auto;
    overscroll-behavior: contain;
  }
  .end {
    height: 10rem;
  }
</style>
