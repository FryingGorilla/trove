<script>
  import { tick } from 'svelte';
  import { cache } from '../lib/cache.svelte.js';
  import { Download, LogOut, Monitor, Moon, Smartphone, Sun, Upload } from '@lucide/svelte';
  import { api, setSignedIn } from '../lib/api.svelte.js';
  import { setTheme, theme } from '../lib/theme.svelte.js';
  import About from './About.svelte';
  import Accounts from './Accounts.svelte';
  import Backup from './Backup.svelte';
  import Devices from './Devices.svelte';
  import Hosts from './Hosts.svelte';
  import Vault from './Vault.svelte';
  import Errors from './Errors.svelte';
  import Feeds from './Feeds.svelte';
  import Google from './Google.svelte';
  import Memory from './Memory.svelte';
  import Notify from './Notify.svelte';
  import Planner from './Planner.svelte';
  import Approvals from './Approvals.svelte';
  import Status from './Status.svelte';

  let { refresh } = $props();
  let message = $state('');
  let part = $state(localStorage.getItem('settings-part') || 'general');

  const warnings = $derived(cache.attention.settings ?? []);
  const vaultWarning = $derived(warnings.find((why) => /\bvault(?:warden)?\b/i.test(why)));
  const otherWarnings = $derived(warnings.filter((why) => why !== vaultWarning));
  let passwordManager = $state();

  async function openVault() {
    show('server');
    await tick();
    passwordManager?.focus({ preventScroll: true });
    passwordManager?.scrollIntoView({ block: 'start' });
  }

  function show(value) {
    part = value;
    localStorage.setItem('settings-part', value);
  }

  async function signOut() {
    await api('POST', 'logout');
    setSignedIn(false);
  }

  async function restore(event) {
    const input = event.currentTarget;
    const file = input.files[0];
    input.value = '';
    message = '';
    if (!file || !confirm(`Replace everything in Trove with ${file.name}?`)) return;
    let data;
    try {
      data = JSON.parse(await file.text());
    } catch {
      message = 'That file is not a Trove export.';
      return;
    }
    await api('POST', 'restore', data);
    message = 'Restored.';
  }
</script>

<div class="segment wide" role="group" aria-label="Settings part">
  {#each [['general', 'General'], ['planner', 'Planner & AI'], ['server', 'Server']] as [value, label] (value)}
    <button aria-pressed={part === value} onclick={() => show(value)}>{label}</button>
  {/each}
</div>

{#if otherWarnings.length}<p class="why-dot">{otherWarnings.join(' · ')}</p>{/if}
{#if vaultWarning && part !== 'server'}
  <div class="why-dot row">
    <span>{vaultWarning}.</span>
    <button onclick={openVault}>Go to Password manager</button>
  </div>
{/if}

<div class="settings-grid {part}">
{#if part === 'general'}
  <div>
    {#if window.TroveApp}
      {@const tablet = navigator.userAgent.includes('TroveTablet')}
      <section class="card">
        <h2>{tablet ? 'This tablet' : 'This phone'}</h2>
        <p class="muted">{tablet ? 'Brightness, sound, Wi-Fi, when the screen goes dark, and the pattern.' : 'The server it connects to, and which apps’ notifications go to the inbox.'}</p>
        <button onclick={() => window.TroveApp.openSettings()}><Smartphone size={16} />{tablet ? 'Tablet settings' : 'Phone settings'}</button>
      </section>
    {/if}
    <section class="card">
      <h2>Theme</h2>
      <div class="segment">
        {#each [['auto', 'System', Monitor], ['light', 'Light', Sun], ['dark', 'Dark', Moon]] as [value, label, Icon] (value)}
          <button aria-pressed={theme.value === value} onclick={() => setTheme(value)}><Icon size={16} />{label}</button>
        {/each}
      </div>
    </section>
    <section class="card"><Accounts {refresh} /></section>
    <section class="card"><Feeds {refresh} /></section>
  </div>
  <div class="connections">
    <Notify {refresh} />
    <Google {refresh} />
  </div>
  <div>
    <section class="card"><Devices {refresh} /></section>
    <section class="card">
      <h2>Your data</h2>
      <div class="row">
        <a class="button" href="/api/export" download><Download size={16} />Export</a>
        <label class="button"><Upload size={16} />Restore…<input type="file" accept="application/json" onchange={restore} hidden /></label>
        <span class="spacer"></span>
        <button onclick={signOut}><LogOut size={16} />Sign out</button>
      </div>
      {#if message}<p role="status">{message}</p>{/if}
    </section>
  </div>
{:else if part === 'planner'}
  <div>
    <section class="card"><Hosts {refresh} /></section>
    <section class="card"><Approvals {refresh} /></section>
  </div>
  <div>
    <section class="card"><Planner {refresh} /></section>
    <section class="card"><Memory {refresh} /></section>
  </div>
{:else}
  <div>
    <section class="card"><About {refresh} /></section>
    <section class="card" tabindex="-1" bind:this={passwordManager}><Vault {refresh} warning={vaultWarning} /></section>
  </div>
  <div>
    <section class="card"><Backup {refresh} /></section>
  </div>
  <div class="monitoring">
    <section class="card"><Status {refresh} /></section>
    <section class="card"><Errors {refresh} /></section>
  </div>
{/if}
</div>
