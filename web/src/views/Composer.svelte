<script>
  import { tick } from 'svelte';
  import { ArrowUp, Camera as CameraIcon, FileText, Image, Paperclip, PencilLine, Plus, Square, X } from '@lucide/svelte';
  import { cancel, chat, send, settings } from '../lib/chat.svelte.js';
  import { attach } from '../lib/files.js';
  import Camera from './Camera.svelte';
  import Speak from './Speak.svelte';

  // `model` is the one that will answer; `onsend` is told when it is asked.
  let { model, onsend } = $props();

  // All of a chat goes to the model each time.
  const MOST = 22 << 20;

  let box = $state();
  let adding = $state(false);
  let taking = $state(false);
  let speaking = $state(false);
  let reading = $state('');
  let problem = $state('');

  // Also when the text comes from somewhere else.
  $effect(() => {
    chat.text;
    if (!box) return;
    box.style.height = 'auto';
    box.style.height = `${box.scrollHeight}px`;
  });
  $effect(() => {
    if (chat.editing !== null) box.focus();
  });

  const size = (list) => list.reduce((sum, f) => sum + f.data.length + (f.text?.length ?? 0), 0);

  async function add(list) {
    adding = false;
    problem = '';
    for (const file of list) {
      reading = file.name;
      try {
        const more = await attach(file, model, works);
        const all = [...chat.messages.flatMap((m) => m.files ?? []), ...chat.files, ...more];
        if (size(all) > MOST) throw new Error('That is too much for one chat. Start a new one for it.');
        chat.files.push(...more);
      } catch (error) {
        problem = error.message;
      }
    }
    reading = '';
  }

  function picked(event) {
    add([...event.currentTarget.files]);
    event.currentTarget.value = '';
  }

  function brought(event, { files }) {
    if (!files.length) return;
    event.preventDefault();
    add([...files]);
  }

  // Whether the model has a place where it can do something with any file.
  const works = $derived(chat.works && settings().scripts);
  const sees = $derived(model?.images || works);
  // What is already here must not go to a model that can do nothing with it.
  const blocked = $derived.by(() => {
    if (!model?.images && chat.files.some((f) => f.mime.startsWith('image/'))) return 'This model cannot look at pictures.';
    return !works && chat.files.some((f) => !f.data) ? 'Only scripts can open this file, and they are switched off above.' : '';
  });
  const ready = $derived((chat.text.trim() || chat.files.length) && chat.model && !blocked && !reading);

  async function submit(event) {
    event?.preventDefault();
    if (!ready || chat.busy) return;
    const { text, files } = chat;
    Object.assign(chat, { text: '', files: [] });
    problem = '';
    onsend();
    await send(text.trim(), files);
  }

  // Enter sends on a keyboard; on a phone it starts a new line.
  function keys(event) {
    if (event.key === 'Enter' && !event.shiftKey && !event.isComposing && matchMedia('(pointer: fine)').matches) submit(event);
  }

  async function said(words) {
    chat.text = [chat.text.trimEnd(), words].filter(Boolean).join(' ');
    await tick();
    box.scrollTop = box.scrollHeight;
  }

  function leave() {
    Object.assign(chat, { editing: null, text: '', files: [] });
  }
</script>

<svelte:window onpointerdown={(e) => adding && !e.target.closest('.adder') && (adding = false)} onkeydown={(e) => e.key === 'Escape' && (adding = false)} />

{#if taking}
  <Camera onclose={() => (taking = false)} onphoto={(photo) => { taking = false; add([photo]); }} />
{/if}

<form class="composer" onsubmit={submit} ondragover={(e) => e.preventDefault()} ondrop={(e) => brought(e, e.dataTransfer)}>
  {#if problem || blocked}<p class="error" role="alert">{problem || blocked}</p>{/if}
  <div class={['box', { temporary: chat.temporary }]}>
    {#if chat.editing !== null}
      <p class="muted editing"><PencilLine size={14} /><span>Changing an earlier message. What came after it goes.</span><button type="button" class="quiet" onclick={leave} aria-label="Leave it as it was"><X size={15} /></button></p>
    {/if}
    {#if chat.files.length || reading}
      <div class="chips">
        {#each chat.files as file, i}
          {#if file.mime.startsWith('image/')}
            <span class="thumb"><img src="data:{file.mime};base64,{file.data}" alt={file.name} /><button type="button" onclick={() => chat.files.splice(i, 1)} aria-label="Remove {file.name}"><X size={13} /></button></span>
          {:else}
            <span class="chip"><FileText size={14} /><span class="clip">{file.name}</span><button type="button" onclick={() => chat.files.splice(i, 1)} aria-label="Remove {file.name}"><X size={14} /></button></span>
          {/if}
        {/each}
        {#if reading}<span class="chip muted pulse" role="status"><FileText size={14} /><span class="clip">{reading}</span></span>{/if}
      </div>
    {/if}
    <textarea bind:this={box} bind:value={chat.text} rows="1" placeholder={chat.temporary ? 'Message, not kept' : 'Message'} aria-label="Message" onkeydown={keys} onpaste={(e) => brought(e, e.clipboardData)}></textarea>
    <div class="tools">
      {#if !speaking}
        <div class="adder">
          <button type="button" class="quiet square" onclick={() => (adding = !adding)} aria-expanded={adding} aria-label="Add a picture or file" title="Add a picture or file"><Plus size={20} /></button>
          {#if adding}
            <div class="card menu">
              <button type="button" disabled={!sees} onclick={() => { adding = false; taking = true; }}><CameraIcon size={18} />Take a photo</button>
              <label class={['button', { off: !sees }]}><Image size={18} />Picture<input type="file" accept="image/*" multiple onchange={picked} hidden disabled={!sees} /></label>
              <label class="button"><Paperclip size={18} />{works ? 'Any file' : 'File or PDF'}<input type="file" multiple onchange={picked} hidden /></label>
              {#if model && !model.images}<p class="muted">{model.name} cannot look at pictures{works ? ', only work on them with scripts' : ''}.</p>{/if}
            </div>
          {/if}
        </div>
        <span class="gap"></span>
      {/if}
      <Speak bind:active={speaking} onsaid={said} onproblem={(why) => (problem = why)} />
      {#if chat.busy && !speaking}
        <button type="button" class="square" onclick={cancel} aria-label="Stop" title="Stop"><Square size={17} /></button>
      {:else if !speaking}
        <button class="primary square" disabled={!ready} aria-label="Send" title="Send"><ArrowUp size={20} /></button>
      {/if}
    </div>
  </div>
</form>

<style>
  .composer {
    z-index: 3;
  }
  .error {
    margin: 0;
  }
  .box {
    border: 1px solid var(--line);
    border-radius: 1rem;
    background: var(--surface);
  }
  .box:focus-within {
    border-color: color-mix(in srgb, var(--accent) 55%, var(--line));
  }
  .box.temporary {
    border-style: dashed;
  }
  .box textarea {
    display: block;
    border: 0;
    padding: 0.75rem 0.95rem 0.25rem;
    background: transparent;
  }
  /* The text and tools share a single field. Keep Tab focus on individual buttons. */
  .box textarea:focus {
    outline: none;
  }
  :global([data-keys]) .box:has(textarea:focus) {
    outline: 2px solid var(--accent);
    outline-offset: -1px;
  }
  @media (forced-colors: active) {
    .box:has(textarea:focus) {
      outline: 2px solid Highlight;
    }
  }
  .tools {
    display: flex;
    align-items: center;
    gap: 0.35rem;
    padding: 0.35rem;
  }
  .tools .gap {
    flex: 1;
  }
  .tools :global(.square) {
    border-radius: 0.75rem;
  }
  .adder {
    position: relative;
  }
  .menu {
    position: absolute;
    left: 0;
    bottom: calc(100% + 0.6rem);
    display: grid;
    gap: 0.15rem;
    width: max-content;
    max-width: 16rem;
    margin: 0;
    padding: 0.4rem;
    box-shadow: 0 8px 30px rgb(0 0 0 / 0.35);
  }
  .menu :is(button, .button) {
    justify-content: flex-start;
    gap: 0.75rem;
    padding-inline: 0.75rem 1.5rem;
    border-color: transparent;
    background: transparent;
  }
  @media (hover: hover) {
    .menu :is(button, .button):hover {
      background: color-mix(in srgb, var(--fg) 7%, transparent);
    }
  }
  .menu p {
    margin: 0.35rem 0.75rem;
    font-size: 0.8rem;
  }
  .chips {
    align-items: center;
    gap: 0.6rem;
    padding: 0.75rem 0.75rem 0;
  }
  .chip {
    max-width: 100%;
  }
  .chip .clip {
    width: auto;
  }
  .thumb {
    position: relative;
  }
  .thumb img {
    display: block;
    width: 4rem;
    height: 4rem;
    border-radius: 0.6rem;
    object-fit: cover;
  }
  .thumb button {
    position: absolute;
    top: -0.4rem;
    right: -0.4rem;
    width: 1.5rem;
    height: 1.5rem;
    padding: 0;
    border-radius: 50%;
  }
  .editing {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    margin: 0;
    padding: 0.5rem 0.5rem 0 0.95rem;
    font-size: 0.85rem;
  }
  .editing span {
    flex: 1;
    min-width: 0;
  }
</style>
