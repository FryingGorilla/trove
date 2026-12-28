// Cookies out of whatever the browser let you copy: a Cookie header, a request
// copied as cURL, rows from the developer tools' table, or a JSON object.
export function cookies(pasted) {
  const text = pasted.trim();
  const found = {};
  if (text.startsWith('{')) {
    try {
      for (const [name, value] of Object.entries(JSON.parse(text))) found[name] = String(value);
      return found;
    } catch {
      return found;
    }
  }
  const rows = text.split('\n').filter((line) => line.includes('\t'));
  if (rows.length) {
    for (const row of rows) {
      const [name, value] = row.split('\t');
      if (name && value) found[name.trim()] = value.trim();
    }
    return found;
  }
  // cURL puts them after -b, or in a Cookie header; a bare header is the list.
  const inside = text.match(/(?:-b|--cookie)\s+\$?(['"])(.*?)\1/s) ?? text.match(/(['"])cookie:\s*(.*?)\1/is);
  const list = inside ? inside[2] : (text.match(/^\s*cookie:\s*(.*)$/im)?.[1] ?? (text.startsWith('curl ') ? '' : text));
  for (const part of list.split(';')) {
    const at = part.indexOf('=');
    if (at > 0) found[part.slice(0, at).trim()] = part.slice(at + 1).trim();
  }
  return found;
}
