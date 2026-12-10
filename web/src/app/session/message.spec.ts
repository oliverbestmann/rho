import { TestBed } from '@angular/core/testing';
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
    TestBed.configureTestingModule({ providers: [{ provide: Acp, useValue: { send } }] });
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
