import { ago, duration } from './time';

describe('ago', () => {
  it('counts nights for days, and says "last" for no week or month', () => {
    const at = (day: number, hour: number) => new Date(2026, 0, day, hour).getTime();
    const from = (day: number, hour: number, now: number) =>
      ago(new Date(at(day, hour)).toISOString(), now);
    const auto = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' });
    const always = new Intl.RelativeTimeFormat();
    expect(from(5, 23, at(7, 8))).toBe(auto.format(-2, 'day'));
    expect(from(6, 7, at(7, 8))).toBe(auto.format(-1, 'day'));
    expect(from(1, 8, at(9, 8))).toBe(always.format(-1, 'week'));
    expect(from(1, 8, at(31, 9))).toBe(always.format(-1, 'month'));
  });
});

describe('duration', () => {
  it('shows tenths below a second, then seconds, then minutes', () => {
    expect([200, 4_200, 21_000, 112_000].map(duration)).toEqual([
      '0.2 s',
      '4 s',
      '21 s',
      '1 min 52 s',
    ]);
  });
});
