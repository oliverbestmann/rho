import { NgTemplateOutlet } from '@angular/common';
import { Component, input, TemplateRef } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { Router } from '@angular/router';
import { Acp } from '../acp';
import { ChatMessage } from './message';
import { FooterActions } from './footer-actions';

/** Renders the footer buttons, as the session view does. */
@Component({
  imports: [NgTemplateOutlet],
  template: '<ng-container [ngTemplateOutlet]="actions()" />',
})
class Outlet {
  readonly actions = input<TemplateRef<unknown>>();
}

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

    // A new bubble for the same response opens with the draft and ends the
    // first one's comment mode: one answer is in comment mode at a time.
    const again = await render('First\n\n- item');
    expect(again.el.querySelector('.comment-text')?.textContent).toBe('why?');
    await stable();
    expect(el.querySelector('app-plan-comments')).toBeNull();

    // Cancel and Send take the composer's place.
    const footer = TestBed.inject(FooterActions);
    const outlet = TestBed.createComponent(Outlet);
    outlet.componentRef.setInput('actions', footer.shown());
    await outlet.whenStable();
    button(outlet.nativeElement as HTMLElement, 'Send 1 comment').click();
    expect(send).toHaveBeenCalledWith('s', 'Comments on your response:\n\n> - item\n\nwhy?');
    await again.stable();
    expect(again.el.querySelector('app-plan-comments')).toBeNull();
    expect(footer.shown()).toBeUndefined();
    expect(localStorage.length).toBe(0);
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
