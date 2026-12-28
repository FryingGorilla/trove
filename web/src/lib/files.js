// Turns a picked or pasted file into an attachment.
const MAX_SIDE = 1600;
const MAX_TEXT = 200_000;

// Photos are scaled down: models do not need more, and uploads stay small.
async function image(file) {
  const bitmap = await createImageBitmap(file);
  const scale = Math.min(1, MAX_SIDE / Math.max(bitmap.width, bitmap.height));
  const canvas = new OffscreenCanvas(Math.round(bitmap.width * scale), Math.round(bitmap.height * scale));
  const context = canvas.getContext('2d');
  context.fillStyle = 'white';
  context.fillRect(0, 0, canvas.width, canvas.height);
  context.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
  const blob = await canvas.convertToBlob({ type: 'image/jpeg', quality: 0.85 });
  const bytes = new Uint8Array(await blob.arrayBuffer());
  let binary = '';
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return { name: file.name || 'image.jpg', mime: 'image/jpeg', data: btoa(binary) };
}

export async function attach(file) {
  if (file.type.startsWith('image/')) return image(file);
  if (file.size > MAX_TEXT) throw new Error(`${file.name} is too large (200 kB at most for text files).`);
  const data = await file.text();
  if (data.includes('\0')) throw new Error(`${file.name} is not a text file. Only text and images can be attached.`);
  return { name: file.name, mime: 'text/plain', data };
}
