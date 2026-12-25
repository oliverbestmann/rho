import { Clipboard } from '@angular/cdk/clipboard';
import { TestBed } from '@angular/core/testing';
import { Router } from '@angular/router';
import { Acp } from '../acp';
import { AgentMessage, tokens } from './agent-message';
import { FooterActions } from './footer-actions';

/** The buttons that take the composer's place, rendered as the session view does. */
function footerButtons() {
  const view = TestBed.inject(FooterActions).shown()!.createEmbeddedView(undefined);
  view.detectChanges();
  return view.rootNodes.filter((n): n is HTMLButtonElement => n instanceof HTMLButtonElement);
}

async function render(text: string) {
  const fixture = TestBed.createComponent(AgentMessage);
  fixture.componentRef.setInput('text', text);
  fixture.componentRef.setInput('sessionId', 's');
  await fixture.whenStable();
  const el = fixture.nativeElement as HTMLElement;
  return { el, stable: () => fixture.whenStable() };
}

describe('AgentMessage comments', () => {
  beforeEach(() => localStorage.clear());

  it('comments on a block, keeps the draft and sends it', async () => {
    const send = vi.fn().mockResolvedValueOnce(false).mockResolvedValue(true);
    TestBed.configureTestingModule({
      providers: [{ provide: Acp, useValue: { send, title: () => undefined } }],
    });
    // Short responses and single paragraphs have no comment button.
    expect((await render('First\n\n- item')).el.querySelector('.edit')).toBeNull();
    expect((await render('First '.repeat(80))).el.querySelector('.edit')).toBeNull();
    const long = `${'First '.repeat(70)}\n\n- item`;
    const { el, stable } = await render(long);
    el.querySelector<HTMLButtonElement>('.edit')!.click();
    await stable();
    el.querySelectorAll<HTMLElement>('app-plan-comments .block')[1].click();
    await stable();
    const input = el.querySelector('textarea')!;
    input.value = 'why?';
    input.dispatchEvent(new Event('input'));
    await stable();

    // A new bubble for the same response opens with the draft and ends the
    // first one's comment mode: one answer is in comment mode at a time.
    const again = await render(long);
    expect(again.el.querySelector('.comment-text')?.textContent).toBe('why?');
    await stable();
    expect(el.querySelector('app-plan-comments')).toBeNull();

    // Cancel and Send take the composer's place; the draft stays until rho has it.
    const press = () =>
      footerButtons()
        .find((b) => b.textContent?.includes('Send 1 comment'))!
        .click();
    press();
    await again.stable();
    expect(again.el.querySelector('.comment-text')?.textContent).toBe('why?');
    press();
    expect(send).toHaveBeenCalledWith('s', 'Comments on your response:\n\n> - item\n\nwhy?');
    await again.stable();
    expect(again.el.querySelector('app-plan-comments')).toBeNull();
    expect(TestBed.inject(FooterActions).shown()).toBeUndefined();
    expect(localStorage.length).toBe(0);
  });
});

describe('AgentMessage session links', () => {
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

describe('AgentMessage mermaid', () => {
  it('draws a closed mermaid block and keeps a broken one as code', async () => {
    TestBed.configureTestingModule({
      providers: [{ provide: Acp, useValue: { title: () => undefined } }],
    });
    const { el, stable } = await render(
      '```mermaid\nflowchart LR\n  A --> B\n```\n\n```mermaid\nnot a diagram\n```',
    );
    await vi.waitFor(() => expect(el.querySelector('.diagram svg')).not.toBeNull(), {
      timeout: 5000,
    });
    const pres = [...el.querySelectorAll('pre')];
    expect(pres.map((pre) => pre.hidden)).toEqual([true, false]);
    expect(el.querySelectorAll('.diagram').length).toBe(1);

    // The expand button sends the diagram up, with a way to comment on its block.
    const opened = vi.fn();
    el.addEventListener('diagram', (e) => opened((e as CustomEvent).detail));
    el.querySelector<HTMLElement>('.diagram .expand')!.click();
    const diagram = opened.mock.calls[0][0];
    expect(diagram.source).toBe('flowchart LR\n  A --> B\n');
    diagram.comment();
    await stable();
    await vi.waitFor(() =>
      expect(el.querySelector('app-plan-comments .selected .diagram')).not.toBeNull(),
    );
  });
});

describe('AgentMessage code blocks', () => {
  it('copies the code of a block', async () => {
    TestBed.configureTestingModule({
      providers: [{ provide: Acp, useValue: { title: () => undefined } }],
    });
    const copy = vi.spyOn(TestBed.inject(Clipboard), 'copy').mockReturnValue(true);
    const { el } = await render(
      '```sh\necho "<a>"\nls\n```\n\n```diff\n-old\n\n+new\n```\n\n```\nplain\n```',
    );
    const buttons = [...el.querySelectorAll<HTMLElement>('.fence .copy')];
    buttons.forEach((b) => b.click());
    expect(copy.mock.calls).toEqual([['echo "<a>"\nls'], ['-old\n\n+new'], ['plain']]);
    expect(buttons[0].textContent).toBe('check');
  });
});

describe('tokens', () => {
  it('counts in k and M', () => {
    expect([950, 12_400, 999_960, 1_699_571].map(tokens)).toEqual(['950', '12.4k', '1M', '1.7M']);
  });
});
