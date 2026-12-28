export const theme = $state({ value: localStorage.getItem('theme') || 'auto' });

export function setTheme(value) {
  theme.value = value;
  localStorage.setItem('theme', value);
  if (value === 'auto') delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = value;
}

// The server's choice, set in chat ("use the dark theme"), is applied once when
// it changes; after that each device may pick its own again.
export function follow(value) {
  if (!value || value === localStorage.getItem('theme-server')) return;
  localStorage.setItem('theme-server', value);
  setTheme(value === 'system' ? 'auto' : value);
}
