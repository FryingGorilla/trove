<script>
  import { onMount } from 'svelte';
  import { ClipboardPaste, Copy, Ellipsis, Minus, Monitor, Plus, Power, RotateCcw, Server, Settings2, TextSelect, Trash2, X } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { close, connect, focus, loadHosts, open, paste, press, select, show, term, text, zoom } from '../lib/terminal.svelte.js';

  let box;
  const active = $derived(term.sessions.find((s) => s.id === term.active));

  onMount(() => {
    loadHosts().catch(() => {});
    loadModes();
    keyboard();
    visualViewport.addEventListener('resize', keyboard);
    const hide = show(box);
    return () => {
      visualViewport.removeEventListener('resize', keyboard);
      hide();
    };
  });

  // A phone's keyboard covers part of the window, and not every browser makes
  // the page smaller for it. While it is up the menu makes room too.
  let free = $state(0);
  const tallest = {};
  function keyboard() {
    const { width, height } = visualViewport;
    const turned = Math.round(width);
    tallest[turned] = Math.max(tallest[turned] ?? 0, height);
    free = matchMedia('(pointer: coarse)').matches && height < tallest[turned] - 120 ? height : 0;
  }

  /* Menus: which one is open, and where. */
  let menu = $state(null);
  function toggle(event, name) {
    const { left, bottom } = event.currentTarget.getBoundingClientRect();
    menu = menu?.name === name ? null : { name, left: Math.max(8, Math.min(left, innerWidth - 17 * 15 - 8)), top: bottom + 4 };
  }
  function pick(action) {
    menu = null;
    action();
  }
  // Away from menus and sheets, back to typing.
  function leave() {
    menu = null;
    sheet = '';
    focus();
  }

  const label = (session) => (session.number > 1 ? `${session.name} ${session.number}` : session.name);
  const STATES = { connecting: 'connecting', open: 'connected', lost: 'disconnected', ended: 'ended' };

  function shut(session) {
    if (session.state === 'open' && !confirm(`Close ${label(session)}? What runs in it stops.`)) return;
    close(session.id);
  }

  /* The PC can restart into other modes, such as one for large models. */
  let pc = $state({ modes: [], current: '' });
  let switching = $state('');
  const paired = $derived(term.hosts.find((h) => h.wake));
  const called = (mode) => (mode === 'ai' ? 'AI' : mode[0].toUpperCase() + mode.slice(1));
  const loadModes = () => api('GET', 'pc/boot').then((found) => (pc = found), () => {});

  async function restart(mode) {
    if (mode === pc.current || !confirm(`Restart the PC into ${called(mode)} mode? It wakes it first if needed.`)) return;
    switching = mode;
    try {
      await api('POST', 'pc/boot', { mode });
      // The old system answers for a few more seconds, then the new one comes up.
      for (let tries = 0; tries < 30 && pc.current !== mode; tries++) {
        await new Promise((done) => setTimeout(done, 5000));
        await loadModes();
      }
    } catch {
      // The page's error line says why.
    }
    switching = '';
  }

  /* Machines, and the terminal's text to copy from */
  let sheet = $state('');
  let shown = $state('');
  let host = $state({ name: '', user: '', address: '', wake: false });
  let copied = $state('');

  async function add(event) {
    event.preventDefault();
    await api('POST', 'hosts', host);
    host = { name: '', user: '', address: '', wake: false };
    await loadHosts();
  }

  async function remove(item) {
    if (!confirm(`Remove ${item.name}?`)) return;
    await api('DELETE', `hosts/${item.id}`);
    await loadHosts();
  }

  // Run on the other machine to let Trove in.
  const command = $derived(`mkdir -p ~/.ssh && echo '${term.key}' >> ~/.ssh/authorized_keys`);

  async function copy(what) {
    await navigator.clipboard.writeText(what);
    copied = what;
    setTimeout(() => (copied = ''), 1500);
  }

  // Keys that a phone keyboard lacks or hides, laid out as in Termux.
  const KEYS = [
    ['Esc', '\x1b'], ['/', '/'], ['|', '|'], ['Home', 'home'], ['↑', 'up', 'Up'], ['End', 'end'], ['PgUp', '\x1b[5~', 'Page up'], ['~', '~'], ['paste'],
    ['Tab', '\t'], ['ctrl'], ['alt'], ['←', 'left', 'Left'], ['↓', 'down', 'Down'], ['→', 'right', 'Right'], ['PgDn', '\x1b[6~', 'Page down'], ['-', '-'], ['^C', '\x03', 'Ctrl C'],
  ];

  // An arrow held down repeats.
  let again;
  function down(event, key) {
    // Keeps the keyboard up.
    event.preventDefault();
    stop();
    press(key);
    if (['up', 'down', 'left', 'right'].includes(key)) again = setTimeout(() => (again = setInterval(press, 60, key)), 400);
  }
  const stop = () => {
    clearTimeout(again);
    clearInterval(again);
  };
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && (menu || sheet) && leave()} />

<div class={['term-page', { typing: free }]} style:height={free ? `${free}px` : null}>
  <div class="strip">
    <div class="tabs" role="tablist" aria-label="Terminals">
      {#each term.sessions as session (session.id)}
        {@const on = session.id === term.active}
        <div class={['tab', { on }]}>
          <button role="tab" aria-selected={on} title={session.title || STATES[session.state]} onclick={() => select(session.id)}>
            <i class={session.state} aria-hidden="true"></i>
            <span>{label(session)}</span>
          </button>
          {#if on && term.sessions.length > 1}
            <button class="shut" aria-label="Close {label(session)}" onclick={() => shut(session)}><X size={15} /></button>
          {/if}
        </div>
      {/each}
    </div>
    <button class="tool" aria-label="New terminal" title="New terminal" aria-expanded={menu?.name === 'new'} onclick={(e) => toggle(e, 'new')}><Plus size={18} /></button>
    <span class="spacer"></span>
    {#if paired && pc.modes.length > 1}
      <button class="tool" aria-expanded={menu?.name === 'pc'} onclick={(e) => toggle(e, 'pc')}>
        <Power size={16} />
        <span class="wide-only">{switching ? `Restarting into ${called(switching)}…` : `PC: ${pc.current ? called(pc.current) : 'off or asleep'}`}</span>
      </button>
    {/if}
    <button class="tool" aria-label="More" title="More" aria-expanded={menu?.name === 'more'} onclick={(e) => toggle(e, 'more')}><Ellipsis size={18} /></button>
  </div>

  <div class="screen" bind:this={box}></div>

  {#if active && ['lost', 'ended'].includes(active.state)}
    <div class="gone" role="status">
      <span>{active.state === 'lost' ? 'The connection was lost.' : 'This session has ended.'}</span>
      <button class="primary small" onclick={() => connect()}><RotateCcw size={15} />Open again</button>
    </div>
  {/if}

  <div class="keys">
    {#each KEYS as [name, key, spoken] (name)}
      {#if name === 'paste'}
        <button aria-label="Paste" onpointerdown={(e) => e.preventDefault()} onclick={paste}><ClipboardPaste size={17} /></button>
      {:else if name === 'ctrl' || name === 'alt'}
        <button aria-pressed={term[name]} onpointerdown={(e) => e.preventDefault()} onclick={() => (term[name] = !term[name])}>{name === 'ctrl' ? 'Ctrl' : 'Alt'}</button>
      {:else}
        <button aria-label={spoken} onpointerdown={(e) => down(e, key)} onpointerup={stop} onpointercancel={stop} onpointerleave={stop} oncontextmenu={(e) => e.preventDefault()}>{name}</button>
      {/if}
    {/each}
  </div>

  {#if menu}
    <div class="away" role="presentation" onclick={leave}></div>
    <div class="pop" style:left="{menu.left}px" style:top="{menu.top}px">
      {#if menu.name === 'new'}
        <h2>New terminal</h2>
        {#each term.hosts as item (item.id)}
          <button onclick={() => pick(() => open(item.id))}>
            {#if item.id}<Monitor size={17} />{:else}<Server size={17} />{/if}
            <span>{item.name}</span>
            {#if item.wake}<small>wakes it first</small>{/if}
          </button>
        {/each}
        <hr />
        <button onclick={() => pick(() => (sheet = 'machines'))}><Settings2 size={17} /><span>Machines…</span></button>
      {:else if menu.name === 'pc'}
        <h2>PC mode</h2>
        {#each pc.modes as mode (mode)}
          <button aria-pressed={pc.current === mode} disabled={!!switching} onclick={() => pick(() => restart(mode))}>
            <span>{called(mode)}</span>
            {#if pc.current === mode}<small>now</small>{/if}
          </button>
        {/each}
      {:else}
        <div class="size">
          <span>Text size</span>
          <button class="square" aria-label="Smaller text" onclick={() => zoom(-1)}><Minus size={16} /></button>
          <b>{term.size}</b>
          <button class="square" aria-label="Larger text" onclick={() => zoom(1)}><Plus size={16} /></button>
        </div>
        <button onclick={() => pick(() => { shown = text(); sheet = 'text'; })}><TextSelect size={17} /><span>Select and copy text…</span></button>
      {/if}
    </div>
  {/if}
</div>

{#if sheet}
  <div class={['modal', { broad: sheet === 'text' }]} role="presentation" onclick={(e) => e.target === e.currentTarget && leave()}>
    <div class="card sheet" role="dialog" aria-modal="true" aria-label={sheet === 'text' ? 'Terminal text' : 'Machines'}>
      {#if sheet === 'text'}
        <strong>Terminal text</strong>
        <pre class="script all">{shown || 'Nothing yet.'}</pre>
        <div class="row">
          <button class="primary" onclick={() => copy(shown)}><Copy size={16} />{copied === shown ? 'Copied' : 'Copy all'}</button>
          <button onclick={leave}>Close</button>
        </div>
      {:else}
        <strong>Machines</strong>
        <ul>
          {#each term.hosts.slice(1) as item (item.id)}
            <li class="line">
              <span class="text">{item.name}<br /><span class="muted">{item.user}@{item.address}{item.wake ? ' · woken first' : ''}</span></span>
              <button class="square ghost" onclick={() => remove(item)} aria-label="Remove {item.name}"><Trash2 size={16} /></button>
            </li>
          {:else}
            <li class="muted">Only this server so far.</li>
          {/each}
        </ul>
        <form class="sheet" onsubmit={add}>
          <h2>Add a machine</h2>
          <div class="fields">
            <label>Name<input bind:value={host.name} placeholder="Laptop" required /></label>
            <label>User<input bind:value={host.user} autocapitalize="off" autocomplete="off" required /></label>
          </div>
          <label>Address or Tailscale name<input bind:value={host.address} autocapitalize="off" autocomplete="off" required /></label>
          <label class="inline"><input type="checkbox" bind:checked={host.wake} />Wake it first: the computer that runs your local models</label>
          <div class="row"><button class="primary"><Plus size={16} />Add</button></div>
        </form>
        <div>
          <h2>Let Trove in</h2>
          {#if term.key}
            <p class="muted">Run this once on the machine:</p>
            <pre class="script command">{command}</pre>
            <div class="row"><button class="small" onclick={() => copy(command)}><Copy size={15} />{copied === command ? 'Copied' : 'Copy'}</button></div>
          {:else}
            <p class="muted">Trove has no key yet: run setup on the server.</p>
          {/if}
        </div>
        <div class="row"><button onclick={leave}>Done</button></div>
      {/if}
    </div>
  </div>
{/if}

<style>
  /* The whole window beside the menu, and dark in both themes: that is what
     programs choose their colours for. The colours are the dark theme's, named
     again because the build fixes those of app.css at the top of the page. */
  .term-page {
    color-scheme: dark;
    --bg: #0f0f10;
    --surface: #19191b;
    --fg: #ededed;
    --muted: #9a9aa2;
    --line: #2c2c30;
    --accent: #60a5fa;
    position: fixed;
    inset: 0 0 calc(var(--nav) + env(safe-area-inset-bottom));
    display: flex;
    flex-direction: column;
    background: var(--bg);
    color: var(--fg);
  }
  .term-page.typing {
    bottom: auto;
  }
  :global(body:has(.term-page.typing) nav.menu) {
    display: none;
  }
  @media (min-width: 52rem) {
    .term-page {
      left: 12rem;
    }
  }

  .strip {
    flex: none;
    display: flex;
    align-items: stretch;
    gap: 0.25rem;
    height: 2.9rem;
    padding: 0.4rem 0.5rem 0;
    background: var(--surface);
    box-shadow: inset 0 -1px var(--line);
  }
  .tabs {
    display: flex;
    gap: 0.25rem;
    min-width: 0;
    overflow-x: auto;
    scrollbar-width: none;
  }
  .tab {
    flex: 0 0 auto;
    display: flex;
    max-width: 14rem;
    border: 1px solid transparent;
    border-bottom: 0;
    border-radius: var(--radius) var(--radius) 0 0;
    color: var(--muted);
  }
  .tab.on {
    background: var(--bg);
    border-color: var(--line);
    color: var(--fg);
  }
  .tab button {
    height: 100%;
    border: 0;
    background: transparent;
    font-size: 0.9rem;
  }
  .tab button:first-child {
    gap: 0.55rem;
    min-width: 0;
    padding-inline: 0.8rem;
  }
  .tab .shut {
    padding: 0 0.6rem 0 0;
    color: var(--muted);
  }
  .tab .shut:hover {
    color: var(--fg);
  }
  .tab span {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .tab i {
    flex: none;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: #4ade80;
  }
  .tab i.connecting {
    background: #fbbf24;
    animation: pulse 1.2s ease-in-out infinite;
  }
  .tab i:is(.lost, .ended) {
    background: transparent;
    box-shadow: inset 0 0 0 1.5px var(--muted);
  }
  .tool {
    flex: none;
    height: auto;
    min-width: 2.4rem;
    margin-bottom: 0.4rem;
    padding: 0 0.6rem;
    border: 0;
    background: transparent;
    color: var(--muted);
    font-size: 0.85rem;
  }
  .tool[aria-expanded='true'] {
    background: color-mix(in srgb, var(--fg) 9%, transparent);
    color: var(--fg);
  }
  @media (hover: hover) {
    .tool:hover {
      background: color-mix(in srgb, var(--fg) 9%, transparent);
      color: var(--fg);
    }
  }
  @media (max-width: 40rem) {
    .wide-only {
      display: none;
    }
  }

  .screen {
    flex: 1;
    min-height: 0;
    padding: 0.75rem 0.35rem 0.5rem 0.9rem;
    overflow: hidden;
    touch-action: none;
  }
  /* The general textarea style must not reach xterm's hidden input. */
  .screen :global(.xterm textarea) {
    min-height: 0;
    margin: 0;
    padding: 0;
    border: 0;
    background: transparent;
  }

  .gone {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    padding: 0.6rem 0.9rem;
    border-top: 1px solid var(--line);
    background: var(--surface);
    font-size: 0.9rem;
  }

  .keys {
    display: none;
  }
  @media (pointer: coarse) {
    .screen {
      padding: 0.5rem 0.1rem 0.25rem 0.5rem;
    }
    .keys {
      flex: none;
      display: grid;
      grid-template-columns: repeat(9, minmax(0, 1fr));
      gap: 4px;
      padding: 5px;
      border-top: 1px solid var(--line);
      background: var(--surface);
    }
    .keys button {
      height: 2.5rem;
      padding: 0;
      border: 0;
      border-radius: 6px;
      background: color-mix(in srgb, var(--fg) 9%, transparent);
      font-size: 0.75rem;
      touch-action: manipulation;
      user-select: none;
      -webkit-user-select: none;
    }
    .keys button:active {
      background: color-mix(in srgb, var(--fg) 22%, transparent);
    }
    .keys button[aria-pressed='true'] {
      background: var(--accent);
      color: #0f0f10;
    }
  }

  .away {
    position: fixed;
    inset: 0;
    z-index: 11;
  }
  .pop {
    position: fixed;
    z-index: 12;
    width: 17rem;
    max-width: calc(100vw - 1rem);
    padding: 0.4rem;
    border: 1px solid var(--line);
    border-radius: 12px;
    background: var(--surface);
    box-shadow: 0 12px 32px rgb(0 0 0 / 0.45);
  }
  .pop h2 {
    margin: 0.4rem 0.6rem 0.35rem;
  }
  .pop hr {
    margin: 0.4rem 0;
    border: 0;
    border-top: 1px solid var(--line);
  }
  .pop > button {
    width: 100%;
    justify-content: flex-start;
    gap: 0.7rem;
    padding-inline: 0.6rem;
    border: 0;
    background: transparent;
  }
  .pop > button:hover:not(:disabled) {
    background: color-mix(in srgb, var(--fg) 8%, transparent);
  }
  .pop small {
    margin-left: auto;
    color: var(--muted);
  }
  .size {
    display: flex;
    align-items: center;
    gap: 0.35rem;
    padding: 0.2rem 0.2rem 0.4rem 0.6rem;
  }
  .size span {
    flex: 1;
  }
  .size b {
    min-width: 1.6rem;
    text-align: center;
    font-variant-numeric: tabular-nums;
  }

  .modal .card {
    max-height: 100%;
    overflow-y: auto;
  }
  /* A long address or command does not widen it. */
  .modal .sheet {
    grid-template-columns: minmax(0, 1fr);
  }
  .command {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .modal.broad {
    grid-template-columns: minmax(0, 56rem);
  }
  .all {
    font-family: 'Trove Mono', 'Trove Symbols', monospace;
    min-height: 8rem;
    max-height: 60dvh;
    user-select: text;
    -webkit-user-select: text;
  }
</style>
