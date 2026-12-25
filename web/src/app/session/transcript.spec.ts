import { signal } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import type { Item } from './step-groups';
import { Transcript } from './transcript';

const items = (n: number) =>
  Array.from({ length: n }, (): Item => ({ kind: 'user', text: signal('') }));

it('keeps the chunks when older items come in front', () => {
  const { componentRef } = TestBed.createComponent(Transcript);
  const chunks = () =>
    componentRef.instance['chunks']().map((c) => [c.key, c.items.length, c.eager]);
  componentRef.setInput('sessionId', 's');
  componentRef.setInput('items', items(45));
  const shown = [
    ['s:0', 20, false],
    ['s:20', 20, true],
    ['s:40', 5, true],
  ];
  expect(chunks()).toEqual(shown);

  componentRef.setInput('items', items(45 + 25));
  componentRef.setInput('older', [25]);
  const older = [
    ['s:-25', 20, false],
    ['s:-5', 5, false],
  ];
  expect(chunks()).toEqual([...older, ...shown]);

  componentRef.setInput('items', items(45 + 25 + 3));
  componentRef.setInput('older', [3, 25]);
  expect(chunks()).toEqual([['s:-28', 3, false], ...older, ...shown]);
});
