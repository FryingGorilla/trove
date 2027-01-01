<script>
  import { chat } from '../lib/chat.svelte.js';
  import { render } from '../lib/markdown.js';
  import Given from './Given.svelte';
  import Steps from './Steps.svelte';

  // What a model answered: what it did, what it says, the files it made.
  // `writing`: it is not finished. While it waits for you, it says so itself.
  let { message, writing } = $props();
</script>

<Steps steps={message.steps ?? []} />
<div class="md">{@html render(message.content)}</div>
{#if writing && !chat.asks.length}<p class="muted pulse" role="status">{chat.note || (message.content ? '●' : 'Thinking…')}</p>{/if}
<Given files={message.files ?? []} folder={chat.folder} />
{#if message.error}<p class="error" role="alert">{message.error}</p>{/if}
