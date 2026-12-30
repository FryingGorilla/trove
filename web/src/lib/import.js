// Bringing things over from other apps.

import { wall } from './zone.js';
import { api } from './api.svelte.js';
import { addDays, iso } from './dates.js';
import { events } from './ics.js';
import { attach } from './files.js';

async function calendar(file) {
  const today = iso(wall());
  const found = events(await file.text(), addDays(today, -90), addDays(today, 365));
  for (const event of found) await api('POST', 'events', event);
  return `${found.length} events`;
}

// Google Keep, from Google Takeout: one JSON file per note, pictures beside it.
async function keep(file, others) {
  const old = JSON.parse(await file.text());
  if (old.isTrashed) return false;
  const { id } = await api('POST', 'notes', {
    title: old.title ?? '',
    body: [old.textContent, ...(old.listContent ?? []).map((i) => `- [${i.isChecked ? 'x' : ' '}] ${i.text ?? ''}`)].filter(Boolean).join('\n'),
    pinned: !!old.isPinned,
    archived: !!old.isArchived,
  });
  for (const a of old.attachments ?? []) {
    const stem = a.filePath.replace(/\.[^.]+$/, '');
    const picture = others.find((f) => f.name.replace(/\.[^.]+$/, '') === stem);
    if (!picture || !picture.type.startsWith('image/')) continue;
    const { mime, data } = await attach(picture);
    await api('POST', `notes/${id}/files`, { mime, data });
  }
  return true;
}

export async function importFiles(files) {
  const said = [];
  let notes = 0;
  for (const file of files) {
    if (/\.db$/i.test(file.name)) {
      const res = await fetch('/api/import/loop', { method: 'POST', body: file });
      if (!res.ok) throw new Error(await res.text());
      said.push(`${(await res.json()).habits} habits`);
    } else if (/\.ics$/i.test(file.name)) said.push(await calendar(file));
    else if (/\.json$/i.test(file.name)) notes += (await keep(file, files)) ? 1 : 0;
    else if (!file.type.startsWith('image/')) throw new Error(`Don't know what ${file.name} is.`);
  }
  if (notes) said.push(`${notes} notes`);
  return said.length ? `Imported ${said.join(', ')}.` : 'Nothing to import there.';
}
