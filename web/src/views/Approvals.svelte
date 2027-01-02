<script>
  // What models may do without asking, and who checks in "auto".
  import { Trash2 } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache, loadApprovals as load } from '../lib/cache.svelte.js';
  import ModelPicker from './ModelPicker.svelte';
  import Waiting from './Waiting.svelte';

  let { refresh } = $props();
  const rules = $derived(cache.approvals?.rules);
  const reviewer = $derived(cache.approvals?.reviewer);
  let problem = $state('');
  let failed = $state(false);

  $effect(() => {
    refresh;
    failed = false;
    load().catch(() => (failed = true));
  });

  async function run(work) {
    problem = '';
    try {
      await work();
      await load();
    } catch (error) {
      problem = error.message;
    }
  }
  const forget = (rule) => run(() => api('DELETE', `ai/rules?rule=${encodeURIComponent(rule)}`));
  const pick = (choice) => run(() => api('PUT', 'ai/reviewer', choice));
</script>

<h2>Approvals</h2>
<p class="muted">With “auto”, a second model reads what you wrote and what the assistant wants to do, and passes what you asked for. It never sees what was read from mail, chats or web pages, so nothing in them can talk it round. It can still be wrong.</p>
<ModelPicker value={reviewer} set={pick} label="Who checks" none="A quick model of the same kind" />

<h3>Always allowed</h3>
<ul>
  {#each rules ?? [] as r (r.rule)}
    <li class="line">
      <span class="allowed">{r.says[0].toUpperCase() + r.says.slice(1)}</span>
      <button class="small quiet" onclick={() => forget(r.rule)} aria-label="Stop allowing {r.says}"><Trash2 size={14} />Remove</button>
    </li>
  {:else}
    <li class="muted">{#if rules}Nothing yet. “Always allow” on a question adds it here.{:else}<Waiting inline {failed} />{/if}</li>
  {/each}
</ul>
{#if problem}<p class="error" role="alert">{problem}</p>{/if}

<style>
  .allowed {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
</style>
