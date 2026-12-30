// The time zone, when the browser will not say. LibreWolf and others that
// resist fingerprinting claim UTC, so the one kept on the server is used.
const HIDING = ['UTC', 'Etc/UTC', 'Atlantic/Reykjavik'];

export const here = () => Intl.DateTimeFormat().resolvedOptions().timeZone;
export const hidden = HIDING.includes(here());

let kept = localStorage.getItem('zone') || '';
export function keep(zone) {
  kept = zone;
  localStorage.setItem('zone', zone);
}

const other = () => (hidden && kept && !HIDING.includes(kept) ? kept : '');

// The browser hides it and no other is known yet.
export const unknown = () => hidden && !other();

// The zone to plan in: a hidden one never replaces one already known.
export const zone = (stored) => (hidden && stored ? stored : here());

// A Date whose getHours() and the like tell the time on your wall. Only for
// reading those off: it is not the same moment.
export function wall(date = new Date()) {
  const timeZone = other();
  // Swedish writes dates the way Date reads them.
  return timeZone ? new Date(date.toLocaleString('sv-SE', { timeZone }).replace(' ', 'T')) : date;
}

// Options for toLocaleString and its like.
export const local = (options = {}) => (other() ? { ...options, timeZone: other() } : options);
