<script>
  import { Download, FolderPlus, Trash2 } from '@lucide/svelte';
  import { ago, size } from '../lib/ago.js';
  import { chat, removeAttachment } from '../lib/chat.svelte.js';
  import { address, list } from '../lib/workspace.js';
  import { kept } from '../lib/keep.js';

  // All that is in a chat's folder: what you attached and what was made there.
  let { folder } = $props();

  let files = $state(null);
  let tidying = $state(false);
  let problem = $state('');

  const sum = $derived(files?.reduce((all, f) => all + f.size, 0) ?? 0);
  $effect(() => {
    if (files) kept.check(folder, files);
  });

  // The newest first.
  const load = async () => (files = (await list(folder)).sort((a, b) => b.at - a.at));
  $effect(() => {
    load().catch((error) => (problem = error.message));
  });

  async function remove(file) {
    await removeAttachment(folder, file.path);
    await load();
  }
</script>

<div class="head">
  <h2>Files in this chat</h2>
  {#if files?.length}<button type="button" class="small quiet" disabled={chat.busy} onclick={() => (tidying = !tidying)}>{tidying ? 'Done' : 'Edit'}</button>{/if}
</div>
{#if problem}
  <p class="error" role="alert">{problem}</p>
{:else if files}
  <ul class="chats">
    {#each files as file (file.path)}
      {const saved = $derived(kept.state(folder, file))}
      <li class="line">
        <a class="text" href={address(folder, file)} target="_blank" rel="noopener noreferrer">
          <span class="clip">{file.path}</span>
          <small class="muted">{saved?.label ?? `${size(file.size)} · ${ago(file.at)}`}</small>
        </a>
        {#if tidying}
          <button type="button" class="quiet square" disabled={chat.busy} onclick={() => confirm(`Delete “${file.path}”?`) && remove(file)} aria-label="Delete {file.path}" title="Delete"><Trash2 size={16} /></button>
        {:else}
          <button type="button" class="quiet square" disabled={saved?.pending} onclick={() => kept.save(folder, file)} aria-label="Keep {file.path} in Files" title="Keep in Files"><FolderPlus size={16} /></button>
          <a class="button square" href={address(folder, file)} download={file.path.split('/').at(-1)} aria-label="Download {file.path}" title="Download"><Download size={16} /></a>
        {/if}
      </li>
    {:else}
      <li class="muted">Nothing is there now.</li>
    {/each}
  </ul>
  {#if files.length}<p class="muted">{size(sum)} in all. Files go when the chat is deleted; keep what you need in Files.</p>{/if}
{/if}

<style>
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: 0.25rem;
  }
  .head h2 {
    margin: 0;
  }
  .text {
    flex-direction: column;
    align-items: stretch;
    gap: 0.1rem;
    padding-block: 0.4rem;
    color: inherit;
    text-decoration: none;
  }
  small {
    overflow-wrap: anywhere;
  }
  a.square {
    border-color: transparent;
    background: transparent;
    color: var(--muted);
  }
  p {
    margin: 0;
    font-size: 0.85rem;
  }
</style>
