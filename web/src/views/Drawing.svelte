<script>
  import { Check, Eraser, MoveVertical, Undo2, X } from '@lucide/svelte';
  import { ALLOW, scrambled } from '../lib/files.js';

  // A sketch pad with a see-through page, so that it suits either theme. It
  // hands back a PNG cut to what was drawn, and how wide to show it.
  let { done } = $props();

  const INKS = ['#111111', '#d32f2f', '#1976d2', '#388e3c', '#f9a825', '#8e24aa'];
  const WIDTH = 800;
  let height = $state(450);
  let ink = $state(INKS[0]);
  let size = $state(4);
  let strokes = $state.raw([]);
  let problem = $state('');
  let canvas;
  let live = null;

  function paint() {
    const c = canvas.getContext('2d');
    c.clearRect(0, 0, WIDTH, height);
    c.lineCap = c.lineJoin = 'round';
    for (const s of live ? [...strokes, live] : strokes) {
      c.globalCompositeOperation = s.ink ? 'source-over' : 'destination-out';
      c.strokeStyle = s.ink ?? '#000';
      c.lineWidth = s.size;
      c.beginPath();
      c.moveTo(...s.points[0]);
      for (const p of s.points) c.lineTo(...p);
      c.stroke();
    }
    c.globalCompositeOperation = 'source-over';
  }

  $effect(() => {
    // Changing the height clears the canvas: paint again.
    height;
    paint();
  });

  function at(event) {
    const box = canvas.getBoundingClientRect();
    return [((event.clientX - box.left) / box.width) * WIDTH, ((event.clientY - box.top) / box.height) * height];
  }

  function down(event) {
    canvas.setPointerCapture(event.pointerId);
    live = { ink, size: ink ? size : 30, points: [at(event)] };
    paint();
  }

  function move(event) {
    if (!live) return;
    live.points.push(at(event));
    paint();
  }

  function up() {
    if (live) strokes = [...strokes, live];
    live = null;
  }

  function save() {
    if (scrambled()) return (problem = `${ALLOW}, then press Insert again.`);
    const all = strokes.filter((s) => s.ink).flatMap((s) => s.points);
    const xs = all.map((p) => p[0]);
    const ys = all.map((p) => p[1]);
    const x = Math.max(0, Math.floor(Math.min(...xs) - 20));
    const y = Math.max(0, Math.floor(Math.min(...ys) - 20));
    const w = Math.min(WIDTH, Math.ceil(Math.max(...xs) + 20)) - x;
    const h = Math.min(height, Math.ceil(Math.max(...ys) + 20)) - y;
    const cut = Object.assign(document.createElement('canvas'), { width: w, height: h });
    cut.getContext('2d').drawImage(canvas, x, y, w, h, 0, 0, w, h);
    done(cut.toDataURL('image/png').split(',')[1], Math.max(25, Math.round((w / WIDTH) * 100)));
  }
</script>

<div class="row">
  <button onclick={() => done(null)}><X size={16} />Cancel</button>
  <span class="spacer"></span>
  <button class="square" onclick={() => (strokes = strokes.slice(0, -1))} disabled={!strokes.length} aria-label="Undo"><Undo2 size={16} /></button>
  <button class="primary" onclick={save} disabled={!strokes.some((s) => s.ink)}><Check size={16} />Insert</button>
</div>
<canvas class="drawing sketch" bind:this={canvas} width={WIDTH} {height} onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={up} aria-label="Drawing area"></canvas>
{#if problem}<p class="error" role="alert">{problem}</p>{/if}
<button class="wide quiet" onclick={() => (height += 250)} disabled={height >= 1200}><MoveVertical size={16} />More room</button>
<div class="row swatches">
  {#each INKS as colour (colour)}
    <button class="sketch" role="radio" aria-checked={ink === colour} aria-label="Ink {colour}" style:background={colour} onclick={() => (ink = colour)}></button>
  {/each}
  <button class="square" aria-pressed={ink === null} onclick={() => (ink = null)} aria-label="Eraser"><Eraser size={16} /></button>
  {#each [2, 4, 10] as s (s)}
    <button class="square" aria-pressed={size === s} onclick={() => (size = s)} aria-label="Width {s}"><span class="dot" style:width="{s + 2}px" style:height="{s + 2}px"></span></button>
  {/each}
</div>
