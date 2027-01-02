<script>
  import { Check, Copy, Unlink } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache, loadGoogle } from '../lib/cache.svelte.js';
  import Waiting from './Waiting.svelte';

  let { refresh } = $props();

  const google = $derived(cache.google);
  let url = $state('');
  let busy = $state(false);
  let said = $state('');
  let copied = $state(false);
  let box = $state(null);
  let asked = $state(false);

  let loaded = false;
  $effect(() => {
    refresh;
    if (loaded) return;
    asked = false;
    loadGoogle().then(() => {
      asked = true;
      loaded = !!cache.google;
    });
  });

  async function copy() {
    // The clipboard API needs https; selecting and copying works anywhere.
    if (navigator.clipboard) await navigator.clipboard.writeText(google.script);
    else {
      box.closest('details').open = true;
      getSelection().selectAllChildren(box);
      document.execCommand('copy');
    }
    copied = true;
  }

  async function connect(address) {
    busy = true;
    said = '';
    try {
      const { name } = await api('PUT', 'google', { url: address });
      said = address ? `Connected to “${name}”.` : 'Disconnected.';
      url = '';
      await loadGoogle();
    } catch (error) {
      said = error.message;
    }
    busy = false;
  }
</script>

<section class="card">
  <h2>Google Calendar</h2>
  {#if google?.connected}
    <p>Connected. Events are read and written; tasks with a time go into a calendar of their own, “Trove tasks”.</p>
    <button onclick={() => confirm('Disconnect Google Calendar?') && connect('')} disabled={busy}><Unlink size={16} />Disconnect</button>
    <p class="muted">To shut the door on Google's side too, archive the deployment in the script.</p>
  {:else if google}
    <p class="muted">Set up once, in your own Google account. A computer is easiest.</p>
    <ol class="steps">
      <li>Open <a href="https://script.google.com/home/projects/create" target="_blank" rel="noopener noreferrer">a new Apps Script project</a>.</li>
      <li>
        Replace everything there with this script, and save.
        <div class="row">
          <button onclick={copy}>{#if copied}<Check size={16} />Copied{:else}<Copy size={16} />Copy script{/if}</button>
        </div>
        <details>
          <summary class="muted">Read the script</summary>
          <pre class="script" bind:this={box}>{google.script}</pre>
        </details>
      </li>
      <li>Deploy → New deployment → type <b>Web app</b>. Execute as <b>Me</b>, who has access <b>Anyone</b>.</li>
      <li>Allow access. Google warns that the app is unverified, as it is yours: Advanced → Go to the project.</li>
      <li>
        Copy the web app's address and paste it here.
        <div class="row">
          <input type="url" class="grow" bind:value={url} placeholder="https://script.google.com/macros/s/…/exec" aria-label="Web app address" />
          <button class="primary" onclick={() => connect(url)} disabled={busy || !url.trim()}>{busy ? 'Checking…' : 'Connect'}</button>
        </div>
      </li>
    </ol>
    <p class="muted">The script holds a key made for this server. Keep it and the address to yourself.</p>
  {:else}
    <Waiting failed={asked} spinner={false} rows={5} />
  {/if}
  {#if said}<p role="status">{said}</p>{/if}
</section>
