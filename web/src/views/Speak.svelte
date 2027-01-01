<script>
  import { Check, LoaderCircle, Mic, X } from '@lucide/svelte';
  import { onDestroy } from 'svelte';
  import { request, session } from '../lib/api.svelte.js';
  import { chat } from '../lib/chat.svelte.js';
  import { record } from '../lib/record.js';

  // Say it instead of typing it: `onsaid` gets the words. While `active`, this
  // fills the line it is in.
  let { onsaid, onproblem, active = $bindable(false), small = false } = $props();

  const LONGEST = 600; // seconds
  const BARS = 90;
  let levels = $state([]);
  let seconds = $state(0);
  let writing = $state(false);
  let recording = null;
  let timer, asking;

  const clock = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;

  async function start() {
    onproblem('');
    if (chat.models.length && !chat.hears) return onproblem('Writing down what you say needs Codex. Sign in under Settings → AI accounts.');
    active = true;
    levels = [];
    seconds = 0;
    try {
      recording = await record();
    } catch (error) {
      active = false;
      return onproblem(error.message);
    }
    const from = Date.now();
    timer = setInterval(() => {
      levels = [...levels.slice(1 - BARS), recording.level()];
      seconds = (Date.now() - from) / 1000;
      if (seconds >= LONGEST) done();
    }, 90);
  }

  async function done() {
    if (!recording || writing) return;
    clearInterval(timer);
    writing = true;
    const ended = recording;
    recording = null;
    asking = new AbortController();
    try {
      const res = await request('POST', 'ai/hear', await ended.stop(), asking.signal);
      const { text } = await res.json();
      if (text) onsaid(text);
      else onproblem('Nothing was heard.');
    } catch (error) {
      if (error.name !== 'AbortError' && session.signedIn) onproblem(error.message);
    }
    writing = false;
    active = false;
  }

  function cancel() {
    clearInterval(timer);
    recording?.cancel();
    recording = null;
    asking?.abort();
    active = false;
  }
  onDestroy(cancel);
</script>

{#if active}
  <div class="speaking">
    <button type="button" class={['quiet', 'square', { small }]} onclick={cancel} aria-label="Cancel" title="Cancel"><X size={18} /></button>
    {#if writing}
      <span class="muted wide" role="status">Writing it down…</span>
      <span class="square busy"><LoaderCircle size={18} /></span>
    {:else}
      <span class="bars wide" aria-hidden="true">{#each levels as level, i (i)}<i style:height="{8 + level * 92}%"></i>{/each}</span>
      <span class="muted time" role="timer">{clock(seconds)}</span>
      <button type="button" class={['primary', 'square', { small }]} onclick={done} disabled={!levels.length} aria-label="Done" title="Done"><Check size={18} /></button>
    {/if}
  </div>
{:else}
  <button type="button" class={['quiet', 'square', { small }]} onclick={start} aria-label="Speak" title="Speak instead of typing"><Mic size={19} /></button>
{/if}

<style>
  .speaking {
    display: flex;
    flex: 1;
    align-items: center;
    gap: 0.5rem;
    min-width: 0;
  }
  .wide {
    flex: 1;
    min-width: 0;
  }
  /* The newest on the right, the oldest slide out on the left. */
  .bars {
    display: flex;
    justify-content: flex-end;
    align-items: center;
    gap: 2px;
    height: 1.6rem;
    overflow: hidden;
  }
  .bars i {
    flex: none;
    width: 3px;
    border-radius: 2px;
    background: var(--accent);
  }
  .time {
    font-size: 0.85rem;
    font-variant-numeric: tabular-nums;
  }
  .busy {
    display: grid;
    place-items: center;
    width: var(--control);
    color: var(--muted);
    animation: turn 1s linear infinite;
  }
</style>
