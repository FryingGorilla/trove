// Runs before anything is drawn, so the chosen theme never flashes.
const root = document.documentElement;
const theme = localStorage.getItem('theme');
if (theme === 'light' || theme === 'dark') root.dataset.theme = theme;

// Dark Reader repaints light pages, the terminal's colours included, and LibreWolf
// says "light" whatever you prefer. Trove has a dark theme of its own: it is used
// instead, unless you chose the light one, and Dark Reader is told to stay out.
const asked = () => {
  if (root.dataset.darkreaderScheme !== 'dark') return;
  root.dataset.prefers = 'dark';
  root.dataset.theme ??= 'dark';
  const lock = document.createElement('meta');
  lock.name = 'darkreader-lock';
  document.head.append(lock);
  watch.disconnect();
};
const watch = new MutationObserver(asked);
watch.observe(root, { attributeFilter: ['data-darkreader-scheme'] });
asked();
