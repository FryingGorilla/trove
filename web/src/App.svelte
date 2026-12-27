<script>
  import { status } from './lib/api.svelte.js';
  import { iso } from './lib/dates.js';
  import Habits from './views/Habits.svelte';
  import More from './views/More.svelte';
  import Notes from './views/Notes.svelte';
  import Todos from './views/Todos.svelte';

  const views = { todos: Todos, habits: Habits, notes: Notes, more: More };
  const fromHash = () => (location.hash.slice(1) in views ? location.hash.slice(1) : 'todos');

  let tab = $state(fromHash());
  let today = $state(iso(new Date()));
  // Bumped when the app comes back to the front, so views reload.
  let refresh = $state(0);

  let View = $derived(views[tab]);

  function wake() {
    if (document.visibilityState !== 'visible') return;
    today = iso(new Date());
    refresh++;
  }
</script>

<svelte:window onhashchange={() => (tab = fromHash())} />
<svelte:document onvisibilitychange={wake} />

<main>
  {#if status.error}
    <p class="error" role="alert">{status.error}</p>
  {/if}
  <View {today} {refresh} />
</main>

<nav>
  {#each Object.keys(views) as name (name)}
    <a href="#{name}" aria-current={tab === name ? 'page' : undefined}>{name}</a>
  {/each}
</nav>
