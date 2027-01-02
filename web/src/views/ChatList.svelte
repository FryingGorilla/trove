<script>
  import { SquarePen, Trash2 } from '@lucide/svelte';
  import { chat, loadChats, open, remove } from '../lib/chat.svelte.js';
  import { ago } from '../lib/ago.js';

  let { onopen = () => {}, onnew, blank = false } = $props();

  let find = $state('');
  let tidying = $state(false);

  const found = $derived(chat.chats.filter((c) => c.title.toLowerCase().includes(find.trim().toLowerCase())));
  const named = (key) => chat.models.find((m) => `${m.provider}:${m.model}` === key)?.name ?? key.split(':').slice(1).join(':').split('/').at(-1);
  const when = (at) => (ago(at) === 'now' ? 'just now' : ago(at));
  // What goes on in a chat, or else when something last did.
  const says = (c) => (c.unseen === 2 ? 'needs your yes or no' : c.writing ? 'writing…' : c.unseen ? 'answer ready' : when(c.at));

  // Looked at anew while something is on its way.
  const moving = $derived(chat.chats.some((c) => c.writing));
  $effect(() => {
    if (!moving) return;
    const timer = setInterval(() => loadChats().catch(() => {}), 4000);
    return () => clearInterval(timer);
  });

  async function pick(id) {
    if (id === chat.id) return onopen();
    if ((chat.text || chat.files.length) && !confirm('Discard the unsent message and its attachments?')) return;
    if (chat.temporary && chat.messages.length && !confirm('Leave this temporary chat? Its messages will be lost.')) return;
    await open(id);
    onopen();
  }
</script>

{#if onnew}
  <button type="button" class="start" aria-label="New chat" onclick={onnew} disabled={blank}>
    <SquarePen size={17} />New chat
  </button>
{/if}
<div class="head">
  <h2>Earlier chats</h2>
  <button type="button" class="small quiet" onclick={() => (tidying = !tidying)}>{tidying ? 'Done' : 'Edit'}</button>
</div>
{#if chat.chats.length > 8}<input type="search" bind:value={find} placeholder="Find a chat" aria-label="Find a chat" />{/if}
<ul class={['chats', { tidying }]}>
  {#each found as item (item.id)}
    <li class="line">
      <button type="button" class={['text', { current: item.id === chat.id }]} onclick={() => pick(item.id)}>
        <span class="clip">{item.title}</span>
        <small class={['muted clip', { news: item.unseen || item.writing }]}>{named(item.model)} · {says(item)}</small>
      </button>
      <button type="button" class="quiet square bin" onclick={() => confirm(`Delete “${item.title}”?`) && remove(item.id)} aria-label="Delete chat: {item.title}" title="Delete"><Trash2 size={16} /></button>
    </li>
  {:else}
    <li class="muted">No chat is called that.</li>
  {/each}
</ul>

<style>
  .start {
    flex: none;
    margin-bottom: 0.9rem;
    background: var(--bg);
  }
  .start:disabled {
    color: var(--accent);
    background: color-mix(in srgb, var(--accent) 10%, transparent);
    border-color: transparent;
    opacity: 1;
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.25rem;
    margin-bottom: 0.25rem;
  }
  .head h2 {
    margin: 0;
  }
  input {
    margin-bottom: 0.5rem;
  }
  .text {
    flex-direction: column;
    align-items: stretch;
    gap: 0.1rem;
  }
  .current .clip:first-child {
    color: var(--accent);
    font-weight: 600;
  }
  .news {
    color: var(--accent);
  }
  /* A mouse sees it when pointing at a chat; a finger after "Edit". */
  .bin {
    display: none;
  }
  .tidying .bin {
    display: inline-flex;
  }
  @media (hover: hover) {
    .bin {
      display: inline-flex;
      opacity: 0;
    }
    li:hover .bin,
    .tidying .bin,
    .bin:focus-visible {
      opacity: 1;
    }
  }
</style>
