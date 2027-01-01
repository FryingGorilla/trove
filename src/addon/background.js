// Keeps Trove signed in to Stuudium. When Trove has no sign-in that works, it gets
// this browser's: the cookies you would otherwise copy by hand. They go to your
// own Trove only, and nothing else is read.
//
// TROVE comes from trove.js, which Trove writes: { at, token, stuudium }.
const MINUTES = 15;
const HOUR = 3600 * 1000;

let busy = false;
let given = '';
let visited = 0;
let soon;

async function trove(method, body) {
  const answer = await fetch(`${TROVE.at}/api/school/stuudium`, {
    method,
    headers: { authorization: `Bearer ${TROVE.token}`, 'content-type': 'application/json' },
    body: body && JSON.stringify(body),
    credentials: 'omit',
  });
  if (!answer.ok) throw new Error(`Trove said ${answer.status}`);
  return answer.json();
}

// What the browser sends to the sign-in page: every cookie of Stuudium's.
async function cookies() {
  const all = await browser.cookies.getAll({ url: `https://${TROVE.stuudium}/auth/`, firstPartyDomain: null });
  return all.map(({ name, value }) => `${name}=${value}`).join('; ');
}

async function look() {
  if (busy) return;
  busy = true;
  try {
    let { needed } = await trove('GET');
    // First with the sign-in there is. If that is no good, a visit gets a new one,
    // provided that you asked Stuudium to sign you in automatically.
    for (const visit of [false, true]) {
      if (!needed) break;
      if (visit) {
        if (Date.now() - visited < HOUR) break;
        visited = Date.now();
        await fetch(`https://${TROVE.stuudium}/`, { credentials: 'include' });
      }
      const now = await cookies();
      if (now === given || !now.includes('_stdmss=')) continue;
      ({ needed } = await trove('PUT', { cookie: now, handed: true }));
      given = now;
    }
  } catch (error) {
    // Out of reach for now: the next look may do.
    console.warn('Trove for Stuudium:', error.message);
  }
  busy = false;
}

browser.alarms.create({ periodInMinutes: MINUTES });
browser.alarms.onAlarm.addListener(look);
// You may have just signed in. Stuudium sets several cookies at once.
browser.cookies.onChanged.addListener(({ removed, cookie }) => {
  if (removed || cookie.name !== '_stdmss') return;
  clearTimeout(soon);
  soon = setTimeout(look, 5000);
});
look();
