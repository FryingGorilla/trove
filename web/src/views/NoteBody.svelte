<script>
  import { Bold, Heading, Link2, List, ListChecks, X } from '@lucide/svelte';

  // A note's text, with its pictures, drawings and recordings in it.
  let { note, changed, detach, open, titles, allTags, focus } = $props();

  let parent = $state(null);
  let editor = $state.raw(null);

  // The editor is fetched when a note is first opened.
  $effect(() => {
    if (!parent) return;
    let made;
    let gone = false;
    import('../lib/editor.js').then(({ createEditor }) => {
      if (gone) return;
      made = createEditor(parent, {
        text: note.body,
        files: $state.snapshot(note.files),
        titles,
        allTags,
        focus,
        open,
        detach,
        changed: (body) => {
          note.body = body;
          changed();
        },
      });
      editor = made;
    });
    return () => {
      gone = true;
      made?.destroy();
    };
  });

  $effect(() => {
    editor?.files($state.snapshot(note.files));
  });
  $effect(() => {
    editor?.set(note.body);
  });

  export function insert(id, width) {
    if (editor) editor.insert(id, width);
    else note.body += `\n[[file:${id}:${width}]]\n`;
  }

  // Files from before they could be placed, or imported: after the text.
  const loose = $derived(note.files.filter((f) => !note.body.includes(`[[file:${f.id}:`)));
  const buttons = [
    ['heading', Heading, 'Heading'],
    ['bold', Bold, 'Bold'],
    ['bullet', List, 'List'],
    ['check', ListChecks, 'Checkbox'],
    ['link', Link2, 'Link to a note'],
  ];
</script>

<div class="row toolbar">
  {#each buttons as [name, Icon, label] (name)}
    <button class="quiet square" onmousedown={(e) => e.preventDefault()} onclick={() => editor?.format(name)} aria-label={label} title={label}><Icon size={17} /></button>
  {/each}
</div>
<div class="writing" bind:this={parent}></div>
{#each loose as file (file.id)}
  <div class="embed">
    <div class="holder">
      {#if file.mime.startsWith('audio/')}
        <audio controls preload="none" src="/api/note-files/{file.id}"></audio>
      {:else}
        <img class={{ sketch: file.mime === 'image/png' }} src="/api/note-files/{file.id}" alt="" />
      {/if}
      <button class="remove" onclick={() => detach(file)} aria-label="Remove"><X size={14} /></button>
    </div>
  </div>
{/each}
