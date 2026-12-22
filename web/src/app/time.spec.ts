import { duration } from './time';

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
