import { signal } from '@angular/core';

/** "yesterday" and "this minute", but not "last month": that is not a month ago. */
const auto = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' });
const always = new Intl.RelativeTimeFormat(undefined);
const DAY = 24 * 3600;

/** Counts the minutes, so that shown times move on. */
const minutes = signal(0);
setInterval(() => minutes.update((n) => n + 1), 60_000);

const UNITS: [Intl.RelativeTimeFormatUnit, number][] = [
  ['year', 365 * DAY],
  ['month', 30 * DAY],
  ['week', 7 * DAY],
  ['hour', 3600],
  ['minute', 60],
];

/** An RFC 3339 time relative to now, like "5 minutes ago"; reactive. */
export function ago(time: string | null | undefined, now = Date.now()): string {
  minutes();
  if (!time) return '';
  const at = Date.parse(time);
  const seconds = (at - now) / 1000;
  const size = Math.abs(seconds);
  // By the calendar: two nights ago is not "yesterday".
  if (size >= DAY && size < 7 * DAY)
    return auto.format(Math.round((midnight(at) - midnight(now)) / 1000 / DAY), 'day');
  for (const [unit, length] of UNITS) {
    if (size >= length) return always.format(Math.round(seconds / length), unit);
  }
  return auto.format(0, 'minute');
}

/** The local start of the day. */
function midnight(at: number) {
  return new Date(at).setHours(0, 0, 0, 0);
}

/** A duration as the steps show it: "0.2 s", "21 s", "1 min 52 s". */
export function duration(ms: number) {
  const s = Math.max(0, ms) / 1000;
  if (s < 1) return `${s.toFixed(1)} s`;
  if (s < 60) return `${Math.round(s)} s`;
  const whole = Math.round(s);
  return `${Math.floor(whole / 60)} min ${whole % 60} s`;
}
