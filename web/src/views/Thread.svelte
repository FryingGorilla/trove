<script>
  // One conversation, to read: there is nothing to write with.
  import { local, wall } from '../lib/zone.js';
  import { ArrowLeft, Sparkles, Trash2 } from '@lucide/svelte';
  import { tick, untrack } from 'svelte';
  import { api } from '../lib/api.svelte.js';
  import { iso, format } from '../lib/dates.js';
  import { LABELS } from '../lib/labels.js';

  let { thread, hue, initial, onread, onremoved } = $props();

  let messages = $state(null);
  let open = $state(null);
  let problem = $state('');
  let end = $state(null);

  const mail = $derived(thread.app === 'Mail');
  const group = $derived(mail || new Set((messages ?? []).filter((m) => !m.mine).map((m) => m.sender)).size > 1);

  // Again whenever the conversation changes or something new is in it.
  $effect(() => {
    const { id, at, unseen } = thread;
    void at;
    untrack(() => load(id, unseen));
  });

  async function load(id, unseen) {
    const first = messages === null || messages.id !== id;
    try {
      const found = await api('GET', `inbox/thread?id=${encodeURIComponent(id)}`);
      if (id !== thread.id) return;
      const more = first || found.at(-1)?.id !== messages.at(-1)?.id;
      messages = Object.assign(found, { id });
      problem = '';
      if (unseen) await api('POST', 'inbox/seen', { thread: id }).then(onread);
      if (more) {
        await tick();
        end?.scrollIntoView({ block: 'end' });
      }
    } catch (error) {
      problem = error.message;
    }
  }

  async function remove(message) {
    try {
      await api('DELETE', `inbox/${message.id}`);
      messages = Object.assign(
        messages.filter((m) => m.id !== message.id),
        { id: messages.id },
      );
      onremoved(messages.length);
    } catch (error) {
      problem = error.message;
    }
  }

  const day = (at) => iso(wall(new Date(at * 1000)));
  const clock = (at) => new Date(at * 1000).toLocaleTimeString(undefined, local({ hour: '2-digit', minute: '2-digit' }));
  // Text in pieces, so that addresses in it can be links.
  const pieces = (text) => text.split(/(https?:\/\/[^\s<>"]*[^\s<>".,;:!?)\]'])/);
</script>

<header>
  <a class="back" href="#inbox" aria-label="Back to conversations"><ArrowLeft size={20} /></a>
  <span class="avatar" style:--h={hue(thread.app)} aria-hidden="true">{initial(thread)}</span>
  <span class="who">
    <strong class={{ mail }}>{thread.name}</strong>
    <span class="muted">{thread.app}</span>
  </span>
</header>

{#if problem}<p class="error" role="alert">{problem}</p>{/if}

{#if thread.summary || thread.why}
  <aside>
    <p class="icon"><Sparkles size={15} /><strong>{LABELS[thread.label]}</strong></p>
    {#if thread.summary || thread.why}<p>{thread.summary || thread.why}</p>{/if}
  </aside>
{/if}

<ol>
  {#each messages ?? [] as m, i (m.id)}
    {@const before = messages[i - 1]}
    {#if !before || day(before.at) !== day(m.at)}
      <li class="day">{format(day(m.at), { weekday: 'short', day: 'numeric', month: 'long' })}</li>
    {/if}
    <li class={['message', { own: m.mine }]}>
      {#if group && !m.mine && (!before || before.mine || before.sender !== m.sender || day(before.at) !== day(m.at))}
        <span class="sender">{m.sender}</span>
      {/if}
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <div class="bubble" onclick={(e) => !e.target.closest('a') && (open = open === m.id ? null : m.id)}>
        {#if m.title && m.title !== thread.name}<strong class="subject">{m.title}</strong>{/if}
        {#if m.picture}
          <a href="/api/inbox/media/{m.id}" target="_blank" rel="noreferrer"><img src="/api/inbox/media/{m.id}" alt={m.text} loading="lazy" onload={() => i === messages.length - 1 && end?.scrollIntoView({ block: 'end' })} /></a>
        {/if}
        {#if !m.picture || !/^(Photo|Sticker)\b/.test(m.text) || m.text.includes(': ')}
          <p>{#each pieces(m.text) as piece, j (j)}{#if j % 2}<a href={piece} target="_blank" rel="noreferrer">{piece}</a>{:else}{piece}{/if}{/each}</p>
        {/if}
        <time>{clock(m.at)}</time>
      </div>
      {#if open === m.id}
        <button class="small quiet" onclick={() => remove(m)}><Trash2 size={14} />Remove here</button>
      {/if}
    </li>
  {:else}
    <li class="muted">{messages ? 'Nothing here.' : 'Loading…'}</li>
  {/each}
</ol>
<div class="end" bind:this={end}></div>

<style>
  header {
    position: sticky;
    top: 0;
    z-index: 2;
    display: flex;
    align-items: center;
    gap: 0.7rem;
    padding: 0.7rem 0;
    background: var(--bg);
    border-bottom: 1px solid var(--line);
  }
  .back {
    display: flex;
    padding: 0.4rem;
    color: var(--fg);
  }
  .avatar {
    flex: none;
    display: grid;
    place-items: center;
    width: 2.4rem;
    height: 2.4rem;
    border-radius: 50%;
    font-weight: 600;
    background: hsl(var(--h) 70% 50% / 0.18);
    color: light-dark(hsl(var(--h) 70% 30%), hsl(var(--h) 70% 78%));
  }
  .who {
    display: grid;
    min-width: 0;
    line-height: 1.3;
  }
  .who strong {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .who .mail {
    white-space: normal;
    overflow-wrap: anywhere;
    display: -webkit-box;
    -webkit-line-clamp: 3;
    -webkit-box-orient: vertical;
  }
  .who .muted {
    font-size: 0.8rem;
  }
  aside {
    margin-top: 0.8rem;
    padding: 0.6rem 0.8rem;
    border: 1px solid var(--line);
    border-radius: 12px;
    background: var(--surface);
    overflow-wrap: anywhere;
  }
  aside p {
    margin: 0.15rem 0;
  }
  ol {
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
    margin: 0;
    padding: 0.9rem 0 0;
    list-style: none;
  }
  ol li {
    border: 0;
    padding: 0;
  }
  .day {
    align-self: center;
    margin: 0.6rem 0 0.2rem;
    font-size: 0.75rem;
    color: var(--muted);
  }
  .message {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 0.2rem;
    min-width: 0;
  }
  .message.own {
    align-items: flex-end;
  }
  .sender {
    overflow-wrap: anywhere;
    margin: 0.35rem 0 0 0.3rem;
    font-size: 0.78rem;
    font-weight: 600;
    color: var(--muted);
  }
  .bubble {
    display: flow-root;
    max-width: min(34rem, 88%);
    padding: 0.5rem 0.75rem;
    border-radius: 1rem 1rem 1rem 0.3rem;
    background: var(--surface);
    border: 1px solid var(--line);
    overflow-wrap: anywhere;
    line-height: 1.45;
  }
  .own .bubble {
    border-radius: 1rem 1rem 0.3rem 1rem;
    border-color: transparent;
    background: color-mix(in srgb, var(--accent) 16%, transparent);
  }
  .bubble a {
    color: var(--accent);
  }
  .bubble p {
    display: inline;
    margin: 0;
    white-space: pre-wrap;
  }
  .subject {
    display: block;
    margin-bottom: 0.2rem;
  }
  img {
    display: block;
    max-width: 100%;
    max-height: 20rem;
    margin: 0.15rem 0 0.3rem;
    border-radius: 0.6rem;
  }
  time {
    float: right;
    margin: 0.3rem 0 0 0.7rem;
    font-size: 0.68rem;
    color: var(--muted);
  }
  .end {
    height: 0.5rem;
    scroll-margin-bottom: calc(var(--nav) + 1rem);
  }
</style>
