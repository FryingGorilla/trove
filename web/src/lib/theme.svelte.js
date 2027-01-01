export const theme = $state({ value: localStorage.getItem('theme') || 'auto' });

export function setTheme(value) {
  theme.value = value;
  localStorage.setItem('theme', value);
  const page = document.documentElement.dataset;
  // What Dark Reader asked for, if it is there: see theme.js.
  const wanted = value === 'auto' ? page.prefers : value;
  if (wanted) page.theme = wanted;
  else delete page.theme;
}

// The server's choice, set in chat ("use the dark theme"), is applied once when
// it changes; after that each device may pick its own again.
export function follow(value) {
  if (!value || value === localStorage.getItem('theme-server')) return;
  localStorage.setItem('theme-server', value);
  setTheme(value === 'system' ? 'auto' : value);
}
