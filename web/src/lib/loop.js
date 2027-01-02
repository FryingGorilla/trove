// Loop Habit Tracker's arithmetic: which days count, the strength score and
// streaks. A day's value is 1 (done) or -1 (skipped); measured habits hold the
// amount times 1000.
import { addDays } from './dates.js';

export const SKIP = -1;
// Keep adjacent thousandths distinct when comparing against a stored REAL.
export const MAX_TARGET = 2 ** 43;

// Loop's palette, in its order, so that imported habits keep their colours.
export const COLORS = [
  '#d32f2f', '#e64a19', '#f57c00', '#ff8f00', '#f9a825', '#afb42b', '#7cb342', '#388e3c', '#00897b', '#00acc1',
  '#039be5', '#1976d2', '#5e6bd0', '#7e57c2', '#8e24aa', '#d81b60', '#8d6e63', '#757575', '#78909c', '#9e9e9e',
];

export function succeeded(habit, value) {
  if (!habit.measured) return value === 1;
  if (value == null || value < 0) return false;
  if (habit.target <= MAX_TARGET) return value / 1000 >= habit.target;
  // Large legacy goals have at most three decimal places in their shortest
  // representation. Amounts are stored as signed 64-bit thousandths.
  if (habit.target >= 1e16) return false;
  const [whole, fraction = ''] = String(habit.target).split('.');
  return BigInt(value) >= BigInt(whole + fraction.padEnd(3, '0'));
}

export const reading = (habit, day) => habit.exact?.[day] ?? habit.days[day];

// Keep thousandths exact. Only Clear sends null to the server.
export function measurement(text) {
  const raw = text.trim();
  if (!/^(?:\d+(?:[.,]\d{0,3})?|[.,]\d{1,3})$/.test(raw)) return;
  const [whole, fraction = ''] = raw.split(/[.,]/);
  const value = Number(whole + fraction.padEnd(3, '0'));
  if (Number.isSafeInteger(value)) return value;
}

export function amountText(value) {
  const digits = String(value).padStart(4, '0');
  const fraction = digits.slice(-3).replace(/0+$/, '');
  return digits.slice(0, -3) + (fraction ? `.${fraction}` : '');
}

// Every day from the first record to today, oldest first. `auto` marks a day
// that needs nothing because the frequency was already met.
export function timeline(habit, today, start) {
  let day = start ?? Object.keys(habit.days).reduce((first, d) => (d < first ? d : first), today);
  const days = [];
  for (; day <= today; day = addDays(day, 1)) days.push({ day, value: reading(habit, day), auto: false });

  const { times, period } = habit;
  if (habit.measured && times < period) {
    // Measured reminders use distinct days at goal in the rolling period.
    // A covered partial entry keeps its own amount, score and streak meaning.
    let count = 0;
    for (const [i, d] of days.entries()) {
      if (i >= period && succeeded(habit, days[i - period].value)) count--;
      if (succeeded(habit, d.value)) count++;
      else if (d.value !== SKIP && count >= times) d.auto = true;
    }
  } else if (times < period) {
    // Wherever `times` successes fall within `period` days, that whole period
    // is satisfied.
    const done = days.flatMap((d, i) => (d.value === 1 ? [i] : []));
    let covered = 0;
    for (let i = times - 1; i < done.length; i++) {
      const first = done[i - times + 1];
      if (done[i] - first >= period) continue;
      const end = Math.min(first + period, days.length);
      for (let j = Math.max(first, covered); j < end; j++) if (days[j].value === undefined) days[j].auto = true;
      covered = end;
    }
  }
  return days;
}

// On Home and Calendar only one day is needed. A later success can also
// cover a past day, so include both ends of any period containing it.
export function automatic(habit, day, today = day) {
  if (day > today || habit.times === habit.period || habit.days[day] === SKIP) return false;
  if (!habit.measured && habit.days[day] !== undefined) return false;
  const span = habit.period - 1;
  const end = habit.measured ? day : addDays(day, span);
  return timeline(habit, today < end ? today : end, addDays(day, -span))[span]?.auto ?? false;
}

export function totals(rows, day) {
  const due = rows.filter(({ habit }) => habit.days[day] !== SKIP);
  const done = due.filter(({ habit, auto }) => auto || succeeded(habit, reading(habit, day)));
  return { done: done.length, due: due.length, skipped: rows.length - due.length };
}

// The score after each day, 0 to 1. Recent days weigh more; skips change nothing.
export function scores(habit, days) {
  let { times, period } = habit;
  if (times < period) [times, period] = [times * 2, period * 2];
  const multiplier = 0.5 ** (Math.sqrt(habit.times / habit.period) / 13);
  let score = 0;
  // Subtracting a large expired measurement must leave the smaller ones
  // intact. A rolling sum can exceed the exact range of a single entry.
  const amount = habit.measured
    ? (d) => (d.value > 0 ? BigInt(d.value) : 0n)
    : (d) => (d.value === 1 ? 1 : 0);
  let sum = habit.measured ? 0n : 0;
  return days.map((d, i) => {
    sum += amount(d);
    if (i >= period) sum -= amount(days[i - period]);
    if (d.value !== SKIP) {
      // Keep historical measured scores: one target amount per period,
      // even when the goal calls for several successful days in it.
      const wanted = habit.measured ? (habit.target * period) / habit.period : times;
      const total = habit.measured ? Number(sum) / 1000 : sum;
      const reached = wanted > 0 ? Math.min(1, total / wanted) : 1;
      score = score * multiplier + reached * (1 - multiplier);
    }
    return score;
  });
}

// Runs of days that were done or needed nothing; a skip neither adds nor breaks.
export function streaks(habit, days) {
  const found = [];
  let run = null;
  for (const [i, d] of days.entries()) {
    if (succeeded(habit, d.value) || (!habit.measured && d.auto)) {
      run ??= { from: d.day, to: d.day, length: 0 };
      run.to = d.day;
      run.length++;
    } else if (d.value !== SKIP && i < days.length - 1) {
      // Today is not yet lost.
      if (run) found.push(run);
      run = null;
    }
  }
  const current = run?.length ?? 0;
  if (run) found.push(run);
  return { current, best: found.sort((a, b) => b.length - a.length).slice(0, 5) };
}

export function frequencyText({ times, period }) {
  if (times === period) return 'Every day';
  if (period === 7) return `${times} × a week`;
  if (period === 30 || period === 31) return `${times} × a month`;
  return times === 1 ? `Every ${period} days` : `${times} × in ${period} days`;
}
