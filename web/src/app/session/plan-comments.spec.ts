import { TestBed } from '@angular/core/testing';
import { PlanComments, planBlocks, planMessage } from './plan-comments';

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
      ['3. a\n   more', 0],
      ['1. x', 1],
      ['2. y', 1],
      ['tail', 1],
    ]);
    expect(blocks.at(-1)!.item!.last).toBe(true);
  });

  it('keeps multiple paragraphs before a nested list inside the list item', () => {
    const blocks = planBlocks('1. first\n\n   second\n\n   - child\n');
    expect(blocks).toEqual([
      { raw: '1. first\n\n   second', item: { first: true, last: false, depth: 0 } },
      { raw: '- child', item: { first: false, last: true, depth: 1 } },
    ]);
  });
});

describe('PlanComments', () => {
  it('renders ordered, nested, and multi-paragraph items as list blocks', async () => {
    const fixture = TestBed.createComponent(PlanComments);
    fixture.componentRef.setInput(
      'plan',
      '**Breaks**\n\n- first\n  - nested\n- second\n\n10. ten\n\n    more\n\n    - sub\n11. eleven\n',
    );
    fixture.componentRef.setInput('comments', {});
    await fixture.whenStable();
    const blocks = [...(fixture.nativeElement as HTMLElement).querySelectorAll('.block')];
    expect(blocks.length).toBe(7);
    expect(blocks[1].classList.contains('first')).toBe(true);
    expect(blocks[2].getAttribute('style')).toContain('--depth: 1');
    expect(blocks[3].classList.contains('last')).toBe(true);
    expect(blocks[4].querySelector('ol')?.getAttribute('start')).toBe('10');
    expect(blocks[4].querySelectorAll('li > p').length).toBe(2);
    expect(blocks[6].querySelector('ol')?.getAttribute('start')).toBe('11');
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
