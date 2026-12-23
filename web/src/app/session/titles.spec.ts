import { signal } from '@angular/core';
import type { Entry } from './session-state';
import { placeTitles, Title, titleInView } from './titles';

const user = (): Entry => ({ kind: 'user', text: signal('') });
const tool = (toolCallId: string): Entry => ({
  kind: 'tool',
  call: signal({ toolCallId, title: '' }),
  terminal: signal(undefined),
  end: signal(undefined),
  agent: signal(undefined),
});
const title = (seq: number, call: string | null = null): Title => ({
  seq,
  title: `Title ${seq}`,
  at: 0,
  prompts: 1,
  call,
});

describe('placeTitles', () => {
  it('puts a title above the prompt before its call', () => {
    const [u1, u2] = [user(), user()];
    const [one, two, old] = [title(1, 'a'), title(5, 'b'), title(0)];
    const places = placeTitles([u1, tool('a'), tool('x'), u2, tool('b')], [old, one, two]);
    expect([...places]).toEqual([
      [u1, one],
      [u2, two],
    ]);
  });

  it('leaves out a title whose prompt is not in the entries', () => {
    expect(placeTitles([tool('a'), user()], [title(1, 'a')]).size).toBe(0);
  });
});

describe('titleInView', () => {
  const titles = [title(0), title(5), title(9)];
  it('is the last line above the top', () => {
    expect(titleInView(titles, 5, 9)?.seq).toBe(5);
  });
  it('without one, is the title before the first line, if known', () => {
    expect(titleInView(titles, undefined, 5)?.seq).toBe(0);
    expect(titleInView(titles, undefined, 0)).toBeUndefined();
  });
  it('without any line, is the last title', () => {
    expect(titleInView(titles)?.seq).toBe(9);
  });
});
