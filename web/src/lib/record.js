// Records what you say, until stopped.
const KINDS = ['audio/webm;codecs=opus', 'audio/ogg;codecs=opus', 'audio/mp4'];

// Why a microphone or camera did not start, in words.
export function refused(error, what) {
  if (!navigator.mediaDevices) return `A ${what} works only over https.`;
  if (error.name === 'NotAllowedError') return `Trove may not use the ${what}. Allow it in the settings for this page, or of the app.`;
  if (error.name === 'NotFoundError' || error.name === 'OverconstrainedError') return `No ${what} was found.`;
  return `The ${what} did not start. Is something else using it?`;
}

export async function record() {
  let stream;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, noiseSuppression: true, autoGainControl: true } });
  } catch (error) {
    throw new Error(refused(error, 'microphone'));
  }
  const recorder = new MediaRecorder(stream, { mimeType: KINDS.find((k) => MediaRecorder.isTypeSupported(k)), audioBitsPerSecond: 32_000 });
  const parts = [];
  recorder.ondataavailable = (event) => parts.push(event.data);
  const sound = new AudioContext();
  const ear = sound.createAnalyser();
  ear.fftSize = 1024;
  sound.createMediaStreamSource(stream).connect(ear);
  const wave = new Float32Array(ear.fftSize);
  recorder.start(1000);

  function close() {
    for (const track of stream.getTracks()) track.stop();
    sound.close();
  }
  return {
    // How loud it is now, 0 to 1.
    level() {
      ear.getFloatTimeDomainData(wave);
      const power = wave.reduce((sum, v) => sum + v * v, 0) / wave.length;
      return Math.min(1, Math.sqrt(power) * 5);
    },
    async stop() {
      const ended = new Promise((done) => (recorder.onstop = done));
      recorder.stop();
      await ended;
      close();
      return new Blob(parts, { type: recorder.mimeType });
    },
    cancel() {
      recorder.stop();
      close();
    },
  };
}
