// Times of day as HH:MM and as minutes from midnight.

import { wall } from './zone.js';

export const minute = (t) => +t.slice(0, 2) * 60 + +t.slice(3);
export const clock = (m) => `${String(Math.floor(m / 60) % 24).padStart(2, '0')}:${String(m % 60).padStart(2, '0')}`;
export const long = (m) => (m < 60 ? `${m} min` : m % 60 ? `${Math.floor(m / 60)} h ${m % 60} min` : `${m / 60} h`);

// An event that spans most of a day ("Dad away 6:00-23:59") says something
// about the day; it does not take your time. The server has the same rule.
export const passing = (e) => !!e.start && minute(e.end) - minute(e.start) >= 12 * 60;

export const now = () => {
  const d = wall();
  return d.getHours() * 60 + d.getMinutes();
};
