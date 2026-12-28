<script>
  import { api, setSignedIn, status } from '../lib/api.svelte.js';

  let password = $state('');
  let busy = $state(false);

  async function signIn(event) {
    event.preventDefault();
    busy = true;
    try {
      await api('POST', 'login', { password });
      setSignedIn(true);
    } catch {
      password = '';
    } finally {
      busy = false;
    }
  }
</script>

<form class="login" onsubmit={signIn}>
  <h1>Trove</h1>
  <input type="password" bind:value={password} placeholder="Password" aria-label="Password" autocomplete="current-password" required />
  <button disabled={busy}>Sign in</button>
  {#if status.error}<p class="error" role="alert">{status.error}</p>{/if}
</form>
