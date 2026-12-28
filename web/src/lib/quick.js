// Reads "call mom tomorrow 18:00 30m !high #family every week" into a title, a
// day, a time, a length, a priority, a list and a repeat.
import { addDays } from './dates.js';
import { clock } from './time.js';

const WEEKDAYS = ['sunday', 'monday', 'tuesday', 'wednesday', 'thursday', 'friday', 'saturday'];

export function quick(text, today, day) {
  const found = { title: text, day, start: '', minutes: 0, priority: 0, list: '', repeat: '' };
  const take = (pattern, use) => {
    const match = found.title.match(pattern);
    if (match && use(match) !== false) found.title = found.title.replace(match[0], ' ');
  };

  take(/(?:^|\s)(?:!(high|medium|med|low)|p([1-3]))(?=\s|$)/i, (m) => {
    found.priority = m[2] ? 4 - Number(m[2]) : { high: 3, medium: 2, med: 2, low: 1 }[m[1].toLowerCase()];
  });
  take(/(?:^|\s)#([\p{L}\p{N}_-]*\p{L}[\p{L}\p{N}_-]*)/u, (m) => (found.list = m[1]));
  take(/\b(?:every ?(day|weekday|week|month|year)|(daily|weekly|monthly|yearly))\b/i, (m) => {
    found.repeat = m[2]?.toLowerCase() ?? { day: 'daily', weekday: 'weekdays', week: 'weekly', month: 'monthly', year: 'yearly' }[m[1].toLowerCase()];
  });
  take(/\b(today|tonight)\b/i, () => (found.day = today));
  take(/\b(tomorrow|tmrw)\b/i, () => (found.day = addDays(today, 1)));
  take(new RegExp(`\\b(?:on |next )?(${WEEKDAYS.join('|')})\\b`, 'i'), (m) => {
    const ahead = (WEEKDAYS.indexOf(m[1].toLowerCase()) - new Date(`${today}T12:00`).getDay() + 7) % 7;
    found.day = addDays(today, ahead || 7);
  });
  take(/\b(?:for )?(\d+(?:[.,]\d+)?) ?(h|hours?|hrs?|m|min|mins|minutes)\b/i, (m) => {
    found.minutes = Math.round(Number(m[1].replace(',', '.')) * (m[2].toLowerCase().startsWith('h') ? 60 : 1));
  });
  // "18:00", "at 9", "9am": a bare number counts only after "at".
  take(/\b(?:at )?(\d{1,2})[:.](\d{2}) ?(am|pm)?\b|\bat (\d{1,2}) ?(am|pm)?\b|\b(\d{1,2}) ?(am|pm)\b|\b(?:at )?(noon)\b/i, (m) => {
    if (m[8]) return (found.start = '12:00');
    let hour = Number(m[1] ?? m[4] ?? m[6]);
    const half = (m[3] ?? m[5] ?? m[7])?.toLowerCase();
    if (half === 'pm' && hour < 12) hour += 12;
    if (half === 'am' && hour === 12) hour = 0;
    const past = Number(m[2] ?? 0);
    if (hour > 23 || past > 59) return false;
    found.start = clock(hour * 60 + past);
  });
  found.title = found.title.replace(/\s+/g, ' ').trim();
  return found;
}
