<script>
  import { Camera, SwitchCamera, X } from '@lucide/svelte';
  import { ALLOW, fitted, scrambled } from '../lib/files.js';
  import { refused } from '../lib/record.js';

  // Takes one photo, as a file. Works where there is no camera app to go to.
  let { onphoto, onclose } = $props();

  let video = $state();
  let side = $state(localStorage.getItem('camera') || 'environment');
  let several = $state(false);
  let ready = $state(false);
  let problem = $state('');

  $effect(() => {
    let stream;
    let gone = false;
    const stop = () => stream?.getTracks().forEach((track) => track.stop());
    ready = false;
    problem = '';
    const late = setTimeout(() => ready || problem || (problem = refused({}, 'camera')), 10_000);
    const wanted = { facingMode: side, width: { ideal: 1920 }, height: { ideal: 1440 } };
    (async () => {
      try {
        stream = await navigator.mediaDevices.getUserMedia({ video: wanted });
        if (gone) return stop();
        video.srcObject = stream;
        video.play().catch(() => {});
        const found = await navigator.mediaDevices.enumerateDevices();
        several = found.filter((d) => d.kind === 'videoinput').length > 1;
      } catch (error) {
        if (!gone) problem = refused(error, 'camera');
      }
    })();
    return () => {
      gone = true;
      clearTimeout(late);
      stop();
    };
  });

  function turn() {
    side = side === 'user' ? 'environment' : 'user';
    localStorage.setItem('camera', side);
  }

  async function take() {
    if (scrambled()) return (problem = `${ALLOW}, then take the photo again.`);
    const photo = fitted(video.videoWidth, video.videoHeight);
    photo.getContext('2d').drawImage(video, 0, 0, photo.width, photo.height);
    const blob = await new Promise((done) => photo.toBlob(done, 'image/jpeg', 0.92));
    onphoto(new File([blob], 'Photo.jpg', { type: 'image/jpeg' }));
  }
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && onclose()} />

<div class="modal camera" role="dialog" aria-label="Take a photo">
  <!-- svelte-ignore a11y_media_has_caption -->
  <video bind:this={video} class={{ ready, mirrored: side === 'user' }} autoplay playsinline muted onloadeddata={() => { ready = true; problem = ''; }}></video>
  {#if problem}<p class="error" role="alert">{problem}</p>{/if}
  <div class="controls">
    <button type="button" class="round" onclick={onclose} aria-label="Close"><X size={22} /></button>
    <button type="button" class="shutter" onclick={take} disabled={!ready} aria-label="Take the photo"><Camera size={28} /></button>
    {#if several}<button type="button" class="round" onclick={turn} aria-label="Other camera"><SwitchCamera size={22} /></button>{:else}<span></span>{/if}
  </div>
</div>

<style>
  .camera {
    z-index: 20;
    display: flex;
    flex-direction: column;
    padding: 0;
    background: black;
    color: white;
  }
  video {
    flex: 1;
    width: 100%;
    min-height: 0;
    object-fit: contain;
    visibility: hidden;
  }
  .ready {
    visibility: visible;
  }
  /* You see yourself as in a mirror; the photo is the right way round. */
  .mirrored {
    transform: scaleX(-1);
  }
  .error {
    position: absolute;
    inset: 0;
    display: grid;
    place-content: center;
    margin: 0;
    padding: 2rem;
    text-align: center;
  }
  .controls {
    position: relative;
    display: grid;
    grid-template-columns: 1fr auto 1fr;
    justify-items: center;
    align-items: center;
    width: 100%;
    padding: 1.1rem 1rem calc(1.1rem + env(safe-area-inset-bottom));
  }
  .round,
  .shutter {
    border-radius: 50%;
    padding: 0;
    color: white;
    background: rgb(255 255 255 / 0.14);
    border-color: transparent;
  }
  .round {
    width: 3rem;
    height: 3rem;
  }
  .shutter {
    width: 4.5rem;
    height: 4.5rem;
    border: 3px solid white;
  }
</style>
