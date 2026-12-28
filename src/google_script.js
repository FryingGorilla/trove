// Trove's way into your Google Calendar. Anyone who has this script's web
// address AND the key below can use it: keep both to yourself.
const KEY = '__KEY__';

function doPost(e) {
  try {
    const q = JSON.parse(e.postData.contents);
    if (q.key !== KEY) throw new Error('wrong key');
    return reply(run(q));
  } catch (error) {
    return reply({ error: String((error && error.message) || error) });
  }
}

function reply(value) {
  return ContentService.createTextOutput(JSON.stringify(value)).setMimeType(ContentService.MimeType.JSON);
}

// Tasks get a calendar of their own, to colour or hide as you like.
function tasks() {
  return CalendarApp.getCalendarsByName('Trove tasks')[0] || CalendarApp.createCalendar('Trove tasks');
}

function at(day, time, zone) {
  return Utilities.parseDate(day + ' ' + time, zone, 'yyyy-MM-dd HH:mm');
}

// Repeats of an event share an id, so the start time tells them apart.
function name(event) {
  return Utilities.base64EncodeWebSafe(event.getId() + '|' + event.getStartTime().getTime());
}

function find(calendar, id) {
  const parts = Utilities.newBlob(Utilities.base64DecodeWebSafe(id)).getDataAsString().split('|');
  const ms = Number(parts[1]);
  return calendar
    .getEvents(new Date(ms), new Date(ms + 60000))
    .find((e) => e.getId() === parts[0] && e.getStartTime().getTime() === ms);
}

function run(q) {
  if (q.action === 'ping') {
    tasks();
    return { name: CalendarApp.getDefaultCalendar().getName() };
  }
  if (q.action === 'list') {
    const here = Session.getScriptTimeZone();
    const until = new Date(at(q.to, '00:00', q.zone).getTime() + 86400000);
    const events = CalendarApp.getDefaultCalendar().getEvents(at(q.from, '00:00', q.zone), until);
    return {
      items: events.map((e) => {
        const stamp = (date) => ({ dateTime: Utilities.formatDate(date, q.zone, "yyyy-MM-dd'T'HH:mm") });
        const dayOf = (date) => ({ date: Utilities.formatDate(date, here, 'yyyy-MM-dd') });
        const all = e.isAllDayEvent();
        return {
          id: name(e),
          summary: e.getTitle(),
          start: all ? dayOf(e.getAllDayStartDate()) : stamp(e.getStartTime()),
          end: all ? dayOf(e.getAllDayEndDate()) : stamp(e.getEndTime()),
        };
      }),
    };
  }
  const calendar = q.task ? tasks() : CalendarApp.getDefaultCalendar();
  let event = q.id ? find(calendar, q.id) : null;
  if (q.action === 'delete') {
    if (event) event.deleteEvent();
    return {};
  }
  if (q.action !== 'save') throw new Error('unknown action');
  if (q.id && !event && !q.task) throw new Error('that event is no longer there');
  const v = q.event;
  if (event) event.setTitle(v.title);
  if (!v.start) {
    const noon = at(v.day, '12:00', Session.getScriptTimeZone());
    if (event) event.setAllDayDate(noon);
    else event = calendar.createAllDayEvent(v.title, noon);
  } else {
    const from = at(v.day, v.start, q.zone);
    const to = at(v.day, v.end || v.start, q.zone);
    if (event) event.setTime(from, to);
    else event = calendar.createEvent(v.title, from, to);
  }
  return { id: name(event) };
}
