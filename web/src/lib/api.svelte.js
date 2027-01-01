// The one place that talks to the server, and the error shown when that fails.
export const status = $state({ error: '' });
// Starts from what was true last time, so the page does not blink while the
// server is asked. null means never signed in here and not yet asked.
export const session = $state({ signedIn: localStorage.getItem('signed-in') ? true : null });

export function setSignedIn(value) {
  session.signedIn = value;
  if (value) localStorage.setItem('signed-in', '1');
  else localStorage.removeItem('signed-in');
}

// Errors in the page go to the server's log, a few per visit at most.
let reports = 0;
export function report(message) {
  if (reports++ >= 10) return;
  fetch('/api/errors', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ message: String(message).slice(0, 1000) }),
  }).catch(() => {});
}

// A new version of Trove takes its place within seconds. Until then whatever is in
// front of it answers that nobody is there: what only asks, asks again.
async function ask(url, options) {
  for (let wait = 500; ; wait *= 2) {
    const res = await fetch(url, options);
    const away = [502, 503, 504].includes(res.status);
    if (!away || options.method !== 'GET' || wait > 8000) return [res, away];
    await new Promise((done) => setTimeout(done, wait));
  }
}

export async function request(method, path, body, signal) {
  let res, away;
  // A recording goes as it is; the browser names its kind.
  const plain = body === undefined || body instanceof Blob;
  try {
    [res, away] = await ask(`/api/${path}`, {
      method,
      signal,
      headers: plain ? {} : { 'Content-Type': 'application/json' },
      body: plain ? body : JSON.stringify(body),
    });
  } catch (error) {
    if (error.name === 'AbortError') throw error;
    status.error = "Can't reach the server. Is Tailscale on?";
    throw new Error(status.error);
  }
  if (res.status === 401) {
    setSignedIn(false);
    status.error = '';
    throw new Error('signed out');
  }
  if (!res.ok) {
    status.error = away ? 'Trove is not answering. If it is just being updated, try again in a moment.' : (await res.text()).trim() || res.statusText;
    // Without a status, Trove itself has not said no.
    throw Object.assign(new Error(status.error), away ? {} : { status: res.status });
  }
  status.error = '';
  return res;
}

export async function api(method, path, body) {
  const res = await request(method, path, body);
  return res.status === 204 ? null : res.json();
}
