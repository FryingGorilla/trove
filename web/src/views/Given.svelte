<script>
  import { Check, Download, FileArchive, FileChartColumn, FileCode, FileMusic, FileText, FileVideoCamera, FolderPlus } from '@lucide/svelte';
  import { size } from '../lib/ago.js';
  import { address, keep } from '../lib/workspace.js';

  // Files that a model made for you, in this chat's folder.
  let { files, folder } = $props();

  let kept = $state({});

  const KINDS = [
    [/\.(csv|tsv|xlsx?|ods)$/i, FileChartColumn],
    [/\.(zip|tar|t?gz|xz|7z)$/i, FileArchive],
    [/\.(mp3|wav|ogg|m4a|flac|mid)$/i, FileMusic],
    [/\.(mp4|webm|mkv|mov)$/i, FileVideoCamera],
    [/\.(html?|css|js|ts|json|py|rs|c|h|cpp|java|sh|sql|svg|xml|ya?ml|toml|tex|typ)$/i, FileCode],
  ];
  // One or two pictures get all the room there is.
  const large = $derived(files.filter((f) => f.mime.startsWith('image/')).length < 3);
  const icon = (name) => KINDS.find(([ending]) => ending.test(name))?.[1] ?? FileText;

  async function save(file) {
    kept[file.path] = (await keep(folder, file.path)).path;
  }
</script>

{#if files.length}
  <div class="given">
    {#each files as file (file.path)}
      {@const Icon = icon(file.name)}
      {@const link = address(folder, file)}
      <div class={['file', { large: large && file.mime.startsWith('image/') }]}>
        {#if file.mime.startsWith('image/')}
          <a class="look" href={link} target="_blank" rel="noopener noreferrer"><img src={link} alt={file.name} loading="lazy" /></a>
        {/if}
        <div class="line">
          <a class="name" href={link} target="_blank" rel="noopener noreferrer">
            {#if !file.mime.startsWith('image/')}<Icon size={20} />{/if}
            <span><span class="clip">{file.name}</span><small class="muted clip">{kept[file.path] ? 'Also in Files → From chats' : size(file.size)}</small></span>
          </a>
          <button type="button" class="quiet square" disabled={!!kept[file.path]} onclick={() => save(file)} aria-label="Keep {file.name} in Files" title="Keep in Files">{#if kept[file.path]}<Check size={17} />{:else}<FolderPlus size={17} />{/if}</button>
          <a class="button quiet square" href={link} download={file.name} aria-label="Download {file.name}" title="Download"><Download size={17} /></a>
        </div>
      </div>
    {/each}
  </div>
{/if}

<style>
  .given {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(17rem, 100%), 1fr));
    align-items: start;
    gap: 0.6rem;
    margin-top: 0.75rem;
  }
  .file {
    min-width: 0;
    overflow: hidden;
    border: 1px solid var(--line);
    border-radius: 0.9rem;
    background: var(--surface);
  }
  .large {
    grid-column: 1 / -1;
  }
  .look {
    display: block;
    border-bottom: 1px solid var(--line);
  }
  /* White under it: many drawings have no ground of their own. */
  img {
    display: block;
    max-width: 100%;
    max-height: 24rem;
    margin: auto;
    background: white;
  }
  .line {
    display: flex;
    align-items: center;
    gap: 0.1rem;
    padding: 0.3rem;
  }
  .name {
    flex: 1;
    display: flex;
    align-items: center;
    gap: 0.65rem;
    min-width: 0;
    padding: 0.25rem 0.25rem 0.25rem 0.55rem;
    color: inherit;
    text-decoration: none;
  }
  .name > span {
    display: grid;
    min-width: 0;
    line-height: 1.35;
  }
  .name :global(svg) {
    flex: none;
    color: var(--muted);
  }
  small {
    font-size: 0.8rem;
  }
  .square {
    width: 2.4rem;
    height: 2.4rem;
    padding: 0;
    flex: none;
    border-color: transparent;
    background: transparent;
    color: var(--muted);
  }
</style>
