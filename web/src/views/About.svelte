<script>
  import { Info } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import { local } from '../lib/zone.js';
  import Waiting from './Waiting.svelte';

  let { refresh } = $props();

  const about = $derived(cache.version);
  let failed = $state(false);

  $effect(() => {
    refresh;
    failed = false;
    api('GET', 'version').then((a) => (cache.version = a), () => (failed = true));
  });

  // "1a2b3c4 2026-12-30": the commit and its day.
  const name = (version) => version.split(' ')[0];
  const when = (at) => new Date(at * 1000).toLocaleString(undefined, local({ dateStyle: 'medium', timeStyle: 'short' }));
</script>

<h2><Info size={14} /> Trove</h2>
{#if about}
  <p>
    <strong>Version {name(about.version)}</strong>
    {#if about.version.includes(' ')}<span class="muted">· from {about.version.split(' ')[1]}</span>{/if}
  </p>
  {#if about.installs.length}<p class="muted">Updated {when(about.installs[0].at)}.</p>{/if}
  {#if about.installs.length > 1}
    <details>
      <summary>Earlier updates</summary>
      <ul>
        {#each about.installs.slice(1) as install (install.at)}
          <li class="line"><span>{name(install.version)}</span><span class="muted">{when(install.at)}</span></li>
        {/each}
      </ul>
    </details>
  {/if}
{:else}
  <Waiting {failed} spinner={false} rows={2} />
{/if}
