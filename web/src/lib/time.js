// Times of day as HH:MM and as minutes from midnight.
export const minute = (t) => +t.slice(0, 2) * 60 + +t.slice(3);
export const clock = (m) => `${String(Math.floor(m / 60) % 24).padStart(2, '0')}:${String(m % 60).padStart(2, '0')}`;
export const long = (m) => (m < 60 ? `${m} min` : m % 60 ? `${Math.floor(m / 60)} h ${m % 60} min` : `${m / 60} h`);

export const now = () => {
  const d = new Date();
  return d.getHours() * 60 + d.getMinutes();
};
