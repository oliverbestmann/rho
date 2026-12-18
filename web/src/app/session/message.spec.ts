import { TestBed } from '@angular/core/testing';
import { Router } from '@angular/router';
import { Acp } from '../acp';
import { ChatMessage } from './message';

async function render(text: string) {
  const fixture = TestBed.createComponent(ChatMessage);
  fixture.componentRef.setInput('from', 'agent');
  fixture.componentRef.setInput('text', text);
  fixture.componentRef.setInput('sessionId', 's');
  await fixture.whenStable();
  const el = fixture.nativeElement as HTMLElement;
  return { el, stable: () => fixture.whenStable() };
}

const button = (el: HTMLElement, text: string) =>
  [...el.querySelectorAll('button')].find((b) => b.textContent?.includes(text))!;

describe('ChatMessage comments', () => {
  beforeEach(() => localStorage.clear());

  it('comments on a block, keeps the draft and sends it', async () => {
    const send = vi.fn().mockResolvedValue(undefined);
    TestBed.configureTestingModule({
      providers: [{ provide: Acp, useValue: { send, title: () => undefined } }],
    });
    const { el, stable } = await render('First\n\n- item');
    el.querySelector<HTMLButtonElement>('.edit')!.click();
    await stable();
    el.querySelectorAll<HTMLElement>('app-plan-comments .block')[1].click();
    await stable();
    const input = el.querySelector('textarea')!;
    input.value = 'why?';
    input.dispatchEvent(new Event('input'));
    await stable();

    // A new bubble for the same response opens with the draft.
    const again = await render('First\n\n- item');
    expect(again.el.querySelector('.comment-text')?.textContent).toBe('why?');

    button(el, 'Send comments (1)').click();
    expect(send).toHaveBeenCalledWith('s', 'Comments on your response:\n\n> - item\n\nwhy?');
    await stable();
    expect(el.querySelector('app-plan-comments')).toBeNull();
    expect(localStorage.length).toBe(0);
  });
});

describe('ChatMessage comment gestures', () => {
  beforeEach(() => {
    localStorage.clear();
    TestBed.configureTestingModule({
      providers: [{ provide: Acp, useValue: { title: () => undefined } }],
    });
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  // jsdom may lack PointerEvent.
  const pointer = (type: string, pointerType: string, x = 0) =>
    Object.assign(new Event(type), { pointerType, button: 0, clientX: x, clientY: 0 });
  const commenting = (el: HTMLElement) => !!el.querySelector('app-plan-comments');

  it('opens comment mode on a double click, not on mouse clicks counted as taps', async () => {
    const { el, stable } = await render('First');
    el.dispatchEvent(pointer('pointerup', 'mouse'));
    el.dispatchEvent(pointer('pointerup', 'mouse'));
    await stable();
    expect(commenting(el)).toBe(false);

    el.dispatchEvent(new MouseEvent('dblclick', { clientY: 0 }));
    await stable();
    expect(commenting(el)).toBe(true);
  });

  it('opens the comment box of the block that was double tapped', async () => {
    // jsdom has no layout: each block is 20px high, in order.
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (
      this: HTMLElement,
    ) {
      const i = [...(this.parentElement?.querySelectorAll('.block') ?? [])].indexOf(this);
      return { top: i * 20, bottom: i * 20 + 20 } as DOMRect;
    });
    const { el, stable } = await render('First\n\n- one\n- two\n\nLast');
    const tap = () =>
      el.dispatchEvent(
        Object.assign(new Event('pointerup'), { pointerType: 'touch', clientX: 0, clientY: 45 }),
      );
    tap();
    tap();
    await stable();
    const selected = el.querySelector('.block.selected');
    expect(selected?.textContent?.trim()).toBe('two');
    expect(el.querySelector('textarea.comment-input')).not.toBeNull();
  });

  it('opens comment mode on a double tap, not on two slow taps', async () => {
    const { el, stable } = await render('First');
    let now = 1000;
    vi.spyOn(Date, 'now').mockImplementation(() => now);
    const tap = (after: number) => {
      now += after;
      el.dispatchEvent(pointer('pointerup', 'touch'));
    };
    tap(0);
    tap(500);
    await stable();
    expect(commenting(el)).toBe(false);
    tap(200);
    await stable();
    expect(commenting(el)).toBe(true);
  });
});

describe('ChatMessage session links', () => {
  it('shows @<id> as a link with the title and opens it in the app', async () => {
    const id = '019b1c2e-7a3f-7c41-9d2e-5f6a7b8c9d0e';
    const title = (s: string) => (s === id ? 'Backend [api]' : undefined);
    TestBed.configureTestingModule({ providers: [{ provide: Acp, useValue: { title } }] });
    const navigate = vi.spyOn(TestBed.inject(Router), 'navigateByUrl').mockResolvedValue(true);
    const other = id.replace('019b', '019c');
    const { el } = await render(`ask @${id} and @${other}`);
    const links = el.querySelectorAll('.markdown a');
    expect([...links].map((a) => a.textContent)).toEqual(['@Backend [api]', '@019c1c2e']);
    expect(links[0].getAttribute('href')).toBe(`/session/${id}`);
    expect(links[0].hasAttribute('target')).toBe(false);
    (links[0] as HTMLElement).click();
    expect(navigate).toHaveBeenCalledWith(`/session/${id}`);
  });
});

describe('ChatMessage mermaid', () => {
  it('draws a closed mermaid block and keeps a broken one as code', async () => {
    TestBed.configureTestingModule({
      providers: [{ provide: Acp, useValue: { title: () => undefined } }],
    });
    const { el } = await render(
      '```mermaid\nflowchart LR\n  A --> B\n```\n\n```mermaid\nnot a diagram\n```',
    );
    await vi.waitFor(() => expect(el.querySelector('.diagram svg')).not.toBeNull(), {
      timeout: 5000,
    });
    const pres = [...el.querySelectorAll('pre')];
    expect(pres.map((pre) => pre.hidden)).toEqual([true, false]);
    expect(el.querySelectorAll('.diagram').length).toBe(1);
  });
});
