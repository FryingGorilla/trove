<script>
  import { CalendarPlus, FileInput, Trash2 } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import { importFiles } from '../lib/import.js';
  import Waiting from './Waiting.svelte';

  let { refresh } = $props();
  let failed = $state(false);

  const feeds = $derived(cache.feeds ?? []);
  let name = $state('');
  let url = $state('');
  let message = $state('');

  const load = async () => (cache.feeds = await api('GET', 'feeds'));

  $effect(() => {
    refresh;
    failed = false;
    load().catch(() => (failed = true));
  });

  async function follow(event) {
    event.preventDefault();
    await api('POST', 'feeds', { name, url });
    name = url = '';
    await load();
  }

  async function unfollow(feed) {
    if (!confirm(`Stop following ${feed.name}?`)) return;
    await api('DELETE', `feeds/${feed.id}`);
    await load();
  }

  async function bring(event) {
    const input = event.currentTarget;
    const files = [...input.files];
    input.value = '';
    message = 'Importing…';
    try {
      message = await importFiles(files);
    } catch (error) {
      message = error.message;
    }
  }
</script>

<h2>Google Calendar and other calendars</h2>
{#if !cache.feeds}
  <Waiting {failed} text="Loading calendars…" rows={2} spinner={false} />
{/if}
<ul>
  {#each feeds as feed (feed.id)}
    <li class="line">
      <span class="text">{feed.name}</span>
      <button class="quiet" onclick={() => unfollow(feed)} aria-label="Stop following {feed.name}"><Trash2 size={15} /></button>
    </li>
  {/each}
</ul>
<details>
  <summary class="icon"><CalendarPlus size={17} />Follow a calendar</summary>
  <p class="muted">In Google Calendar on a computer: Settings, pick the calendar, then copy “Secret address in iCal format”. Events show here read only.</p>
  <form class="row" onsubmit={follow}>
    <input bind:value={name} placeholder="Name" aria-label="Name" required />
    <input bind:value={url} placeholder="https://…/basic.ics" aria-label="Secret address" autocomplete="off" required />
    <button>Follow</button>
  </form>
</details>

<h2>Import</h2>
<div class="row">
  <label class="button"><FileInput size={16} />Choose files…<input type="file" multiple onchange={bring} hidden /></label>
</div>
<p class="muted">Loop Habit Tracker backup (.db), calendar files (.ics), Google Keep from Takeout (.json, with its pictures).</p>
{#if message}<p role="status">{message}</p>{/if}
