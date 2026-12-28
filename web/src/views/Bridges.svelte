<script>
  // The accounts the bridges read, and signing in to them. Each bridge says
  // what it needs one step at a time.
  import { Link, SquareTerminal } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cookies } from '../lib/cookies.js';
  import { run } from '../lib/terminal.svelte.js';

  let { chats, reload } = $props();

  // Ways in that are for developers or bots.
  const HIDDEN = ['bot', 'manual', 'qr', 'messenger-lite-android'];
  const NAMES = { phone: 'Phone number', facebook: 'facebook.com cookies', messenger: 'messenger.com cookies', 'messenger-lite': 'Email and password', token: 'Account token' };

  let bridge = $state(null); // Which one is being signed in to.
  let step = $state(null);
  let values = $state({});
  let pasted = $state('');
  let busy = $state(false);
  let problem = $state('');
  let servers = $state(null);

  const needs = $derived(!chats?.bridges?.some((b) => b.logins.some((l) => !l.problem)));

  async function attempt(work) {
    busy = true;
    problem = '';
    try {
      await work();
    } catch (error) {
      problem = error.message;
    }
    busy = false;
  }

  function close() {
    bridge = step = null;
    values = {};
    pasted = problem = '';
  }

  async function take(next) {
    values = {};
    pasted = '';
    if (next.type === 'complete') {
      close();
      await reload();
      return;
    }
    step = next;
    // Nothing to type: the answer comes when you have acted elsewhere.
    if (next.type === 'display_and_wait') await send({});
  }

  const start = (b, flow) => {
    close();
    bridge = b.id;
    return attempt(async () => take(await api('POST', `bridges/${b.id}/login`, { flow })));
  };

  async function send(found) {
    const { login_id, step_id, type } = step;
    await take(await api('POST', `bridges/${bridge}/step`, { login_id, step_id, type, values: found }));
  }

  function submit(event) {
    event.preventDefault();
    attempt(async () => {
      if (step.type !== 'cookies') return send(values);
      const have = cookies(pasted);
      const found = {};
      const missing = [];
      for (const field of step.cookies.fields) {
        const name = field.sources?.find((s) => s.type === 'cookie')?.name ?? field.id;
        if (have[name]) found[field.id] = have[name];
        else if (field.required) missing.push(name);
      }
      if (missing.length) throw new Error(`Not in what you pasted: ${missing.join(', ')}`);
      await send(found);
    });
  }

  const signOut = (b, login) =>
    confirm(`Sign out of ${b.name}? Messages already here stay.`) &&
    attempt(async () => {
      await api('POST', `bridges/${b.id}/logout`, { login_id: login.id });
      await reload();
    });

  const loadServers = () => attempt(async () => (servers = await api('GET', 'bridges/discord/servers')));
  const setServer = (server, on) =>
    attempt(async () => {
      await api('POST', 'bridges/discord/servers', { id: server.id, on });
      server.on = on;
    });

  const site = (url) => new URL(url).host.replace('www.', '');
</script>

<details class="card" open={chats && (!chats.setup || needs)}>
  <summary class="icon"><Link size={16} />Chat accounts</summary>
  {#if !chats}
    <p class="muted">Loading…</p>
  {:else if !chats.setup}
    <p>Telegram, Messenger and Discord can come here straight from their servers, without the phone’s notifications. Small bridges on this server do it; one command sets them up.</p>
    <p class="muted">It asks for Telegram keys (free, from my.telegram.org) and then you sign in here.</p>
    <button class="primary" onclick={() => run('sudo sh trove-app/bridges.sh')}><SquareTerminal size={16} />Set up in Terminal</button>
  {:else}
    <p class="muted">Trove only reads: nothing is sent or marked as read. Telegram allows other apps. Meta and Discord do not, and have locked accounts for using them.</p>
    <ul>
      {#each chats.bridges as b (b.id)}
        <li class="account">
          <div class="line">
            <strong class="who">{b.name}</strong>
            {#if b.error}<span class="badge bad">{b.error}</span>
            {:else if b.logins.some((l) => l.problem)}<span class="badge bad">needs you</span>
            {:else if b.logins.length}<span class="badge good">signed in</span>
            {:else}<span class="badge">signed out</span>{/if}
          </div>
          {#each b.logins as login (login.id)}
            <div class="line">
              <span class="who muted">{login.name}{login.problem ? ` · ${login.problem}` : ''}</span>
              <button class="small quiet" onclick={() => signOut(b, login)} disabled={busy}>Sign out</button>
            </div>
          {/each}
          {#if !b.error && (!b.logins.length || b.logins.some((l) => l.problem)) && bridge !== b.id}
            <div class="row">
              {#each b.flows.filter((f) => !HIDDEN.includes(f.id)) as flow (flow.id)}
                <button class="small" onclick={() => start(b, flow.id)} disabled={busy}>{NAMES[flow.id] ?? flow.name}</button>
              {/each}
            </div>
          {/if}

          {#if b.id === 'discord' && b.logins.length}
            <details ontoggle={(e) => e.currentTarget.open && !servers && loadServers()}>
              <summary>Servers</summary>
              <p class="muted">Direct messages come by themselves. Turn on the servers whose channels you want too.</p>
              {#each servers ?? [] as server (server.id)}
                <label class="inline"><input type="checkbox" checked={server.on} onchange={(e) => setServer(server, e.currentTarget.checked)} />{server.name}</label>
              {:else}
                <p class="muted">{servers ? 'None.' : 'Loading…'}</p>
              {/each}
            </details>
          {/if}

          {#if bridge === b.id}
            <form class="sheet step" onsubmit={submit}>
              {#if step?.type === 'cookies'}
                <ol class="muted">
                  <li>In a computer browser, open a private window and sign in at <a href={step.cookies.url} target="_blank" rel="noreferrer">{site(step.cookies.url)}</a>.</li>
                  <li>Open the developer tools (F12) → Network, then reload the page.</li>
                  <li>Right-click the first request → Copy → Copy as cURL, and paste it below. Close the window without signing out.</li>
                </ol>
                <label>Paste here<textarea rows="4" bind:value={pasted} required spellcheck="false" autocomplete="off"></textarea></label>
              {:else if step?.type === 'user_input'}
                {#if b.id === 'discord'}
                  <ol class="muted">
                    <li>Open discord.com/app in a computer browser and sign in.</li>
                    <li>Developer tools (F12) → Network, then click any channel.</li>
                    <li>Pick a request to discord.com/api and copy the value of its <code>authorization</code> header. Treat it like your password.</li>
                  </ol>
                {:else if step.instructions}
                  <p class="muted">{step.instructions}</p>
                {/if}
                {#each step.user_input.fields as field (field.id)}
                  <label>
                    {field.name}
                    {#if field.type === 'select'}
                      <select bind:value={values[field.id]} required>
                        {#each field.options ?? [] as option (option)}<option value={option}>{option}</option>{/each}
                      </select>
                    {:else}
                      <!-- A changing type rules out bind:value. -->
                      <input
                        type={['password', 'token'].includes(field.type) ? 'password' : field.type === 'email' ? 'email' : field.type === 'phone_number' ? 'tel' : 'text'}
                        value={values[field.id] ?? ''}
                        oninput={(e) => (values[field.id] = e.currentTarget.value)}
                        required={!field.optional}
                        placeholder={field.placeholder ?? (field.type === 'phone_number' ? '+372…' : '')}
                        inputmode={field.type === '2fa_code' ? 'numeric' : undefined}
                        autocomplete="off"
                        autocapitalize="off"
                      />
                    {/if}
                    {#if field.description}<small class="muted">{field.description}</small>{/if}
                  </label>
                {/each}
              {:else if step?.type === 'display_and_wait'}
                <p>{step.instructions}</p>
                {#if step.display_and_wait.data}<p class="code">{step.display_and_wait.data}</p>{/if}
              {:else if step}
                <p class="error">This way of signing in needs something Trove cannot show. Try another.</p>
              {/if}
              <div class="row">
                {#if step?.type === 'user_input' || step?.type === 'cookies'}<button class="primary" disabled={busy}>{busy ? 'Working…' : 'Continue'}</button>{/if}
                <button type="button" class="quiet" onclick={close}>Cancel</button>
                {#if busy && !step}<span class="muted" role="status">Asking {b.name}…</span>{/if}
              </div>
            </form>
          {/if}
        </li>
      {/each}
    </ul>
    {#if problem}<p class="error" role="alert">{problem}</p>{/if}
  {/if}
</details>

<style>
  summary {
    cursor: pointer;
  }
  .account {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 0.5rem;
    padding: 0.8rem 0;
  }
  .account .row {
    margin: 0;
  }
  .who {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  ol {
    margin: 0;
    padding-left: 1.2rem;
    display: grid;
    gap: 0.35rem;
    font-size: 0.9rem;
  }
  ol li {
    border: 0;
    padding: 0;
  }
  code,
  .code {
    overflow-wrap: anywhere;
  }
  .code {
    font: 600 1.4rem ui-monospace, monospace;
  }
  small {
    font-size: 0.75rem;
  }
</style>
