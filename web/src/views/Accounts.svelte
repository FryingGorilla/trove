<script>
  import { LogIn, LogOut } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import Waiting from './Waiting.svelte';

  let { refresh } = $props();

  const names = { claude: 'Claude', codex: 'Codex' };
  let failed = $state(false);
  let accounts = $derived(cache.accounts);
  // The sign-in in progress: { id, output, ended }.
  let signing = $state(null);
  let code = $state('');
  let socket;

  const load = () => api('GET', 'ai/accounts').then((a) => (cache.accounts = a), () => (failed = true));

  $effect(() => {
    refresh;
    failed = false;
    load();
  });

  // Leaving the page ends the sign-in.
  $effect(() => () => socket?.close());

  // Without terminal colours and link markup.
  const plain = $derived(
    (signing?.output ?? '')
      .replace(/\x1b\][^\x07]*\x07/g, '')
      .replace(/\x1b\[[0-9;?]*[a-zA-Z]/g, '')
      .replace(/\r/g, ''),
  );
  const link = $derived(plain.match(/https:\/\/\S+/)?.[0]);
  // Codex: a short code to type on the page. Claude: a code to bring back.
  const oneTime = $derived(signing?.id === 'codex' ? plain.match(/^\s*([A-Z0-9]{4,}-[A-Z0-9]{4,})\s*$/m)?.[1] : null);

  function start(id) {
    socket?.close();
    signing = { id, output: '', ended: false };
    const current = signing;
    const decoder = new TextDecoder();
    socket = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/api/ai/login/${id}`);
    socket.binaryType = 'arraybuffer';
    socket.onmessage = (event) => (current.output += decoder.decode(event.data, { stream: true }));
    socket.onclose = () => {
      current.ended = true;
      load();
    };
  }

  function sendCode(event) {
    event.preventDefault();
    socket.send(JSON.stringify({ keys: code.trim() + '\r' }));
    code = '';
  }

  function close() {
    socket?.close();
    signing = null;
  }

  async function signOut(id) {
    if (!confirm(`Sign the server out of ${names[id]}?`)) return;
    await api('POST', `ai/logout/${id}`);
    await load();
  }
</script>

<h2>AI accounts</h2>
<ul>
  {#each Object.entries(names) as [id, name] (id)}
    <li>
      <div class="line account">
        <strong>{name}</strong>
        {#if !accounts && !failed}
          <Waiting inline text="Checking…" />
        {:else}
          <span class={['badge', { good: accounts?.[id] === true }]}>{!accounts ? 'unavailable' : accounts[id] === null ? 'not installed' : accounts[id] ? 'signed in' : 'signed out'}</span>
        {/if}
        {#if accounts?.[id] === true}<button class="quiet small row-end" onclick={() => signOut(id)}><LogOut size={15} />Sign out</button>{/if}
        {#if accounts?.[id] === false}<button class="small row-end" onclick={() => start(id)}><LogIn size={15} />Sign in</button>{/if}
      </div>

      {#if signing?.id === id && !accounts?.[id]}
        {#if link}
          <p><a class="button" href={link} target="_blank" rel="noopener noreferrer">Open the sign-in page</a></p>
          {#if oneTime}
            <p>Enter this code there: <strong class="code-big">{oneTime}</strong></p>
          {:else if id === 'claude' && !signing.ended}
            <form class="row" onsubmit={sendCode}>
              <input bind:value={code} placeholder="Paste the code from that page" aria-label="Sign-in code" autocapitalize="off" autocomplete="off" required />
              <button>Finish</button>
            </form>
          {/if}
        {:else if !signing.ended}
          <p class="muted">Starting…</p>
        {/if}
        <details open={signing.ended}><summary class="muted">What the program says</summary><pre class="says">{plain}</pre></details>
        <button class="quiet" onclick={close}>{signing.ended ? 'Close' : 'Cancel'}</button>
      {/if}
    </li>
  {/each}
</ul>

<style>
  .account {
    min-height: 2.6rem;
  }
</style>
