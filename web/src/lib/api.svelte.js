// The one place that talks to the server, and the error shown when that fails.
export const status = $state({ error: '' });

export async function api(method, path, body) {
  let res;
  try {
    res = await fetch(`/api/${path}`, {
      method,
      headers: body === undefined ? {} : { 'Content-Type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch {
    status.error = "Can't reach the server. Is Tailscale on?";
    throw new Error(status.error);
  }
  if (!res.ok) {
    status.error = (await res.text()).trim() || res.statusText;
    throw new Error(status.error);
  }
  status.error = '';
  return res.status === 204 ? null : res.json();
}
