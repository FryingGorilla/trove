// Shows the server's reminders, also when Trove is not open.
self.addEventListener('push', (event) => {
  const { title, body, tag, url } = event.data?.json() ?? {};
  event.waitUntil(self.registration.showNotification(title || 'Trove', { body, tag, icon: '/icon-192.png', data: { url } }));
});

self.addEventListener('notificationclick', (event) => {
  event.notification.close();
  const url = new URL(event.notification.data?.url || '/', self.location.origin).href;
  event.waitUntil(
    self.clients.matchAll({ type: 'window' }).then(async (open) => {
      const window = open[0];
      if (!window) return self.clients.openWindow(url);
      await window.focus();
      return window.navigate(url);
    }),
  );
});
