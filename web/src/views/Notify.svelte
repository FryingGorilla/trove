<script>
  import { Bell, BellOff, Send } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache, loadSubscription } from '../lib/cache.svelte.js';
  import Waiting from './Waiting.svelte';

  let { refresh } = $props();

  // Push needs a secure page: https, or this computer itself.
  const able = 'serviceWorker' in navigator && 'PushManager' in window && isSecureContext;

  const server = $derived(cache.notify);
  // A copy to type into; the cache holds what the server last said.
  let settings = $state(cache.notify && { ...cache.notify.settings });
  // This browser's subscription, if it has one.
  const mine = $derived(cache.subscription);
  let busy = $state(false);
  let said = $state('');
  let failed = $state(false);

  async function load() {
    cache.notify = await api('GET', 'notify');
    settings = { ...cache.notify.settings };
    await loadSubscription();
  }

  let loaded = false;
  $effect(() => {
    refresh;
    if (loaded) return;
    failed = false;
    load().then(() => (loaded = true), () => (failed = true));
  });

  async function attempt(work) {
    busy = true;
    said = '';
    try {
      await work();
    } catch (error) {
      said = error.message;
    }
    busy = false;
  }

  const turnOn = () =>
    attempt(async () => {
      if ((await Notification.requestPermission()) !== 'granted') throw new Error('The browser did not allow notifications. Change that in its settings for this site.');
      await navigator.serviceWorker.register('/sw.js');
      const registration = await navigator.serviceWorker.ready;
      const key = Uint8Array.from(atob(server.key.replaceAll('-', '+').replaceAll('_', '/')), (c) => c.charCodeAt(0));
      // A subscription made for another server's key cannot be reused.
      await (await registration.pushManager.getSubscription())?.unsubscribe();
      const made = await registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
      await api('POST', 'notify/browser', made.toJSON());
      await load();
    });

  const turnOff = () =>
    attempt(async () => {
      await api('DELETE', 'notify/browser', { endpoint: mine.endpoint });
      await mine.unsubscribe();
      await load();
    });

  const test = () =>
    attempt(async () => {
      const { sent } = await api('POST', 'notify/test');
      // A test also drops expired subscriptions from the server.
      await load();
      said = sent ? `Sent to ${sent} ${sent === 1 ? 'device' : 'devices'}.` : 'No device has notifications on.';
    });

  const save = () =>
    attempt(async () => {
      await api('PUT', 'notify', { ...settings, lead: +settings.lead });
      cache.notify = { ...cache.notify, settings: { ...settings } };
      said = 'Saved.';
    });
</script>

<section class="card">
  <h2>Notifications</h2>
  {#if !able}
    <p class="muted">This browser cannot receive them here. Open Trove by its https address, in Chrome, Firefox or an installed app.</p>
  {:else if server}
    <div class="row">
      {#if mine && server.browsers}
        <button onclick={turnOff} disabled={busy}><BellOff size={16} />Turn off on this device</button>
      {:else}
        <button class="primary" onclick={turnOn} disabled={busy}><Bell size={16} />Turn on on this device</button>
      {/if}
      <button onclick={test} disabled={busy || !server.browsers}><Send size={16} />Test</button>
    </div>
    <p class="muted">{server.browsers ? `On for ${server.browsers} ${server.browsers === 1 ? 'device' : 'devices'}.` : 'Not on anywhere yet.'}</p>
  {/if}
  {#if settings}
    <div class="sheet" onchange={save}>
      <label class="inline"><input type="checkbox" bind:checked={settings.tasks} />Tasks with a time</label>
      <label class="inline"><input type="checkbox" bind:checked={settings.events} />Events</label>
      <label class="inline"><input type="checkbox" bind:checked={settings.habits} />Habits at their time</label>
      <label class="inline"><input type="checkbox" bind:checked={settings.chats} />Answers in chat, when they are ready and you are elsewhere</label>
      <label class="inline"><input type="checkbox" bind:checked={settings.lessons} />Lessons that differ from the timetable</label>
      <div class="pair">
        <label>Warn before
          <select bind:value={settings.lead}>
            {#each [0, 5, 10, 15, 30, 60, 1440] as m (m)}<option value={m}>{m === 0 ? 'At the time' : m === 1440 ? '1 day' : `${m} minutes`}</option>{/each}
          </select>
        </label>
        <span></span>
        <label>Morning summary<input type="time" bind:value={settings.morning} /></label>
        <label>Habits left, evening<input type="time" bind:value={settings.evening} /></label>
      </div>
      <p class="muted">Leave a time empty for none.</p>
      <label class="inline"><input type="checkbox" bind:checked={settings.quiet} />Quiet outside waking hours</label>
      <label class="inline"><input type="checkbox" bind:checked={settings.titles} />Show names (they appear on the lock screen)</label>
    </div>
  {:else}
    <Waiting {failed} rows={11} />
  {/if}
  {#if said}<p role="status">{said}</p>{/if}
</section>
