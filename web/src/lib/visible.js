// Changing columns can move a focused item or anything below the grid.
// Ignore height-only changes such as arrivals in a scrolling list.
export function keepVisible(page) {
  // A capped page can still change its padding and reflow the grid.
  let width;
  const observer = new ResizeObserver(([entry]) => {
    if (entry.contentRect.width === width) return;
    width = entry.contentRect.width;
    const active = document.activeElement;
    if (page.contains(active) && active.matches(':focus-visible')) {
      active.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    }
  });
  observer.observe(page);
  return { destroy: () => observer.disconnect() };
}
