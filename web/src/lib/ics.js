// Calendar files (iCalendar), such as Google Calendar's secret address: the
// events that fall between two days, with repeats written out.

import { wall } from './zone.js';
import ICAL from 'ical.js';
import { addDays, iso } from './dates.js';

const clock = (d) => `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;

// One occurrence as a row per day it touches, in this device's time.
function rows(title, start, end) {
  if (start.isDate) {
    const first = `${start.year}-${String(start.month).padStart(2, '0')}-${String(start.day).padStart(2, '0')}`;
    const count = Math.max(1, Math.min(60, Math.round((end.toJSDate() - start.toJSDate()) / 86400000)));
    return Array.from({ length: count }, (_, i) => ({ title, day: addDays(first, i), start: '', end: '' }));
  }
  const from = wall(start.toJSDate());
  const to = wall(end.toJSDate());
  const day = iso(from);
  let until = iso(to) === day ? clock(to) : '23:59';
  if (until <= clock(from)) until = '23:59';
  return [{ title, day, start: clock(from), end: until }];
}

export function events(text, first, last) {
  const root = new ICAL.Component(ICAL.parse(text));
  for (const zone of root.getAllSubcomponents('vtimezone')) ICAL.TimezoneService.register(zone);
  const all = root.getAllSubcomponents('vevent').map((c) => new ICAL.Event(c));
  const parents = new Map(all.filter((e) => !e.isRecurrenceException()).map((e) => [e.uid, e]));
  for (const e of all) if (e.isRecurrenceException()) parents.get(e.uid)?.relateException(e);

  const found = [];
  const take = (event, start, end) => {
    if (event.component.getFirstPropertyValue('status') === 'CANCELLED') return;
    for (const row of rows(event.summary || '(no title)', start, end)) if (row.day >= first && row.day <= last) found.push(row);
  };
  for (const event of parents.values()) {
    if (!event.isRecurring()) {
      take(event, event.startDate, event.endDate);
      continue;
    }
    const each = event.iterator();
    // A bound, for rules that never end and started long ago.
    for (let n = 0, next; n < 5000 && (next = each.next()); n++) {
      const at = event.getOccurrenceDetails(next);
      if (iso(wall(at.startDate.toJSDate())) > last) break;
      take(at.item, at.startDate, at.endDate);
    }
  }
  return found;
}
