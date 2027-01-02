<script>
  import { Cpu, Plus, Trash2 } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { chat, loadModels } from '../lib/chat.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import Waiting from './Waiting.svelte';

  let { refresh } = $props();
  const form = (found) => found.map((h) => ({ ...h, token: '' }));
  let hosts = $state(cache.hosts && form(cache.hosts));
  let said = $state('');
  let failed = $state(false);
  let checked = $state(localStorage.getItem('workspace') !== null);

  async function load() {
    hosts = form((cache.hosts = await api('GET', 'ai/hosts')));
  }
  $effect(() => {
    refresh;
    failed = false;
    load().catch(() => (failed = true));
    loadModels().then(() => (checked = true), () => {});
  });

  const add = () => hosts.push({ name: hosts.length ? `pc${hosts.length + 1}` : 'pc', url: '', token: '', mac: '' });

  async function save(event) {
    event?.preventDefault();
    said = 'Saving…';
    try {
      await api('PUT', 'ai/hosts', hosts.map(({ name, url, token, mac }) => ({ name, url, token, mac })));
      said = 'Saved.';
      await load();
    } catch (error) {
      said = error.message;
    }
  }

  async function remove(i) {
    if (!confirm(`Forget ${hosts[i].name}?`)) return;
    hosts.splice(i, 1);
    await save();
  }
</script>

<h2><Cpu size={14} /> Computers with models</h2>
<p class="muted">Any OpenAI-style model server: Trove’s agent, llama.cpp, Ollama, LM Studio. With a MAC address, a sleeping computer is woken when you send to it.</p>
{#if checked && !chat.works}
  <p>To run scripts and create files in chat, set up a workspace on the server. See “Scripts and files” in the README.</p>
{/if}
<form class="sheet" onsubmit={save}>
  {#each hosts ?? [] as host, i (i)}
    <fieldset>
      <div class="pairs">
        <label class="field">Name<input bind:value={host.name} required pattern="[A-Za-z0-9_\-]+" maxlength="30" /></label>
        <label class="field">Address<input type="url" bind:value={host.url} placeholder="http://100.x.y.z:10533" required /></label>
        <label class="field">Token<input type="password" bind:value={host.token} placeholder={host.token_set ? 'kept' : 'if it needs one'} autocomplete="new-password" /></label>
        <label class="field">MAC address<input bind:value={host.mac} placeholder="to wake it" autocapitalize="off" /></label>
      </div>
      <button type="button" class="small quiet" onclick={() => remove(i)}><Trash2 size={14} />Forget</button>
    </fieldset>
  {:else}
    {#if hosts}<p class="muted">None yet.</p>{:else}<Waiting {failed} spinner={false} rows={4} />{/if}
  {/each}
  <div class="row">
    <button type="button" onclick={add} disabled={!hosts}><Plus size={16} />Add a computer</button>
    {#if hosts?.length}<button class="primary">Save</button>{/if}
    <span class="muted" role="status">{said}</span>
  </div>
</form>

<style>
  fieldset {
    border: 1px solid var(--line);
    border-radius: var(--radius);
    padding: 0.75rem;
    margin: 0;
    min-width: 0;
    display: grid;
    gap: 0.5rem;
    justify-items: start;
  }
  .pairs {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 14rem), 1fr));
    gap: 0.6rem;
    width: 100%;
  }
</style>
