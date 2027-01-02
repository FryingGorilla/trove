// When a message already became an event, show the detailed timetable block
// once. Leave the event in its own calendar.
export function withoutExams(events, lessons) {
  const exams = lessons.filter((e) => e.lesson?.exam && !e.cancelled);
  const words = (s) => s.toLowerCase().match(/\p{L}+/gu) ?? [];
  const marker = (w) => ['arvestus', 'exam', 'eksam', 'assessment', 'test', 'arv'].includes(w);
  return events.filter((event) => !exams.some((e) => {
    if (event.day !== e.day || (event.start && event.start !== e.start)) return false;
    const name = e.lesson.name.toLowerCase();
    if (event.start && event.title.trim().toLowerCase() === name) return true;
    const title = words(event.title);
    const subject = words(name).filter((w) => !marker(w));
    return title.some(marker) && subject.length && subject.every((w) => title.includes(w));
  }));
}

const time = (s) => s?.replace('.', ':').padStart(5, '0');

// Date and time first. Accept lines from a spreadsheet as well as a plain
// list with a parenthesized room and an optional teacher.
export function parsePlan(text, dates, anchor) {
  const entries = [];
  const invalid = [];
  for (const [i, line] of text.split(/\r?\n/).entries()) {
    if (!line.trim()) continue;
    const match = line.trim().match(/^(\d{4}-\d\d-\d\d|\d{1,2}\.\d{1,2}\.?)\s+(?:kl\s+)?(\d{1,2}[:.]\d{2})(?:\s*[-–—]\s*(\d{1,2}[:.]\d{2}))?\s+(.+)$/i);
    if (!match) { invalid.push(i + 1); continue; }
    const [, date, from, to, rest] = match;
    let day = date;
    if (date.includes('.')) {
      const [d, m] = date.split('.').map(Number);
      const suffix = '-' + String(m).padStart(2, '0') + '-' + String(d).padStart(2, '0');
      day = dates.find((item) => item.day.endsWith(suffix))?.day ?? (anchor.slice(0, 4) + suffix);
    }
    const start = time(from);
    const slots = dates.find((item) => item.day === day)?.assessment?.hours;
    const end = time(to) ?? slots?.find(([a]) => a === start)?.[1];
    let [name, room = '', teacher = '', extra] = rest.split(/[\t|;]/).map((s) => s.trim());
    if (!room && !teacher) {
      room = name.match(/\(([^()]+)\)\.?$/)?.[1] ?? '';
      name = name.replace(/\s*\([^()]+\)\.?$/, '');
      [name, teacher = ''] = name.split(/\s+õp\.?\s+/i);
    }
    name = name.replace(/,?\s+arvestus$/i, '').trim();
    const valid = new Date(day + 'T12:00Z');
    if (!name || extra !== undefined || !end || start >= end || ![start,end].every((t) => /^([01]\d|2[0-3]):[0-5]\d$/.test(t))
        || isNaN(valid) || valid.toISOString().slice(0, 10) !== day || entries.some((e) => e.day === day && e.start === start)) {
      invalid.push(i + 1);
    } else {
      entries.push({ day, start, end, name, room, teacher });
    }
  }
  return { entries, invalid };
}
