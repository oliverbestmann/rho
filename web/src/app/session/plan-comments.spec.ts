import { planBlocks, planMessage } from './plan-comments';

describe('planBlocks', () => {
  it('splits lists into their items, nested ones included', () => {
    const blocks = planBlocks('Intro\n\n- a\n  - nested\n- b\n\n```sh\nls\n```\n');
    expect(blocks).toEqual([
      { raw: 'Intro' },
      { raw: '- a', item: { first: true, last: false, depth: 0 } },
      { raw: '- nested', item: { first: false, last: false, depth: 1 } },
      { raw: '- b', item: { first: false, last: true, depth: 0 } },
      { raw: '```sh\nls\n```' },
    ]);
  });

  it('keeps the numbers of nested ordered lists and what follows a nested list', () => {
    const blocks = planBlocks('3. a\n   more\n   1. x\n   2. y\n\n   tail\n');
    expect(blocks.map((b) => [b.raw, b.item?.depth])).toEqual([
      ['3. a\nmore', 0],
      ['1. x', 1],
      ['2. y', 1],
      ['tail', 1],
    ]);
    expect(blocks.at(-1)!.item!.last).toBe(true);
  });
});

describe('planMessage', () => {
  it('quotes each commented block in plan order', () => {
    const blocks = planBlocks('A\n\nB\nC\n\nD');
    expect(planMessage(blocks, { 2: 'last', 0: ' first ', 1: '  ' })).toBe(
      'Comments on the plan:\n\n> A\n\nfirst\n\n> D\n\nlast',
    );
  });
});
