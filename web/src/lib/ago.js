// How long ago a time (seconds since 1970) was, briefly.

import { local } from './zone.js';
export function ago(at) {
  const s = Math.max(0, Date.now() / 1000 - at);
  if (s < 90) return 'now';
  if (s < 3600) return `${Math.round(s / 60)} min`;
  if (s < 86400) return `${Math.round(s / 3600)} h`;
  if (s < 7 * 86400) return `${Math.round(s / 86400)} d`;
  return new Date(at * 1000).toLocaleDateString(undefined, local({ day: 'numeric', month: 'short' }));
}

// The same in a sentence: "just now", "5 min ago", "on 3 Jan".
export function since(at) {
  const time = ago(at);
  if (time === 'now') return 'just now';
  return / (min|h|d)$/.test(time) ? `${time} ago` : `on ${time}`;
}

export function size(bytes) {
  const units = ['B', 'kB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (bytes >= 1000 && i < units.length - 1) (bytes /= 1000), i++;
  return `${bytes >= 10 || i === 0 ? Math.round(bytes) : bytes.toFixed(1)} ${units[i]}`;
}
