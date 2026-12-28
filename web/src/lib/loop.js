// Loop Habit Tracker's arithmetic: which days count, the strength score and
// streaks. A day's value is 1 (done) or -1 (skipped); measured habits hold the
// amount times 1000.
import { addDays } from './dates.js';

export const SKIP = -1;

// Loop's palette, in its order, so that imported habits keep their colours.
export const COLORS = [
  '#d32f2f', '#e64a19', '#f57c00', '#ff8f00', '#f9a825', '#afb42b', '#7cb342', '#388e3c', '#00897b', '#00acc1',
  '#039be5', '#1976d2', '#5e6bd0', '#7e57c2', '#8e24aa', '#d81b60', '#8d6e63', '#757575', '#78909c', '#9e9e9e',
];

export const succeeded = (habit, value) =>
  habit.measured ? value !== undefined && value !== SKIP && value / 1000 >= habit.target : value === 1;

// Every day from the first record to today, oldest first. `auto` marks a day
// that needs nothing because the frequency was already met.
export function timeline(habit, today) {
  const recorded = Object.keys(habit.days).sort();
  let day = recorded[0] && recorded[0] < today ? recorded[0] : today;
  const days = [];
  for (; day <= today; day = addDays(day, 1)) days.push({ day, value: habit.days[day], auto: false });

  const { times, period } = habit;
  if (!habit.measured && times < period) {
    // Wherever `times` successes fall within `period` days, that whole period
    // is satisfied.
    const done = days.flatMap((d, i) => (d.value === 1 ? [i] : []));
    for (let i = times - 1; i < done.length; i++) {
      const first = done[i - times + 1];
      if (done[i] - first >= period) continue;
      for (let j = first; j < Math.min(first + period, days.length); j++) if (days[j].value === undefined) days[j].auto = true;
    }
  }
  return days;
}

// The score after each day, 0 to 1. Recent days weigh more; skips change nothing.
export function scores(habit, days) {
  let { times, period } = habit;
  if (times < period) [times, period] = [times * 2, period * 2];
  const multiplier = 0.5 ** (Math.sqrt(habit.times / habit.period) / 13);
  let score = 0;
  let sum = 0;
  return days.map((d, i) => {
    const amount = (x) => (habit.measured ? (x.value > 0 ? x.value / 1000 : 0) : x.value === 1 ? 1 : 0);
    sum += amount(d);
    if (i >= period) sum -= amount(days[i - period]);
    if (d.value !== SKIP) {
      const wanted = habit.measured ? (habit.target * period) / habit.period : times;
      const reached = wanted > 0 ? Math.min(1, sum / wanted) : 1;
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
    if (succeeded(habit, d.value) || d.auto) {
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
