import { TestBed } from '@angular/core/testing';
import { Composer } from './composer';

async function render(draft: string, ready = true) {
  const fixture = TestBed.createComponent(Composer);
  fixture.componentRef.setInput('draft', draft);
  fixture.componentRef.setInput('ready', ready);
  const send = vi.fn();
  fixture.componentInstance.send.subscribe(send);
  await fixture.whenStable();
  const el = fixture.nativeElement as HTMLElement;
  const sendButton = el.querySelector<HTMLButtonElement>('button[aria-label="Send"]')!;
  return { el, send, sendButton };
}

describe('Composer', () => {
  it('sends on Ctrl+Enter and with the button', async () => {
    const { el, send, sendButton } = await render('hello');
    el.querySelector('textarea')!.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Enter', ctrlKey: true }),
    );
    sendButton.click();
    expect(send).toHaveBeenCalledTimes(2);
  });

  it('cannot send a blank draft or while not ready', async () => {
    expect((await render('  ')).sendButton.disabled).toBe(true);
    expect((await render('hello', false)).sendButton.disabled).toBe(true);
  });

  it('is disabled with the reason while locked', async () => {
    const fixture = TestBed.createComponent(Composer);
    fixture.componentRef.setInput('draft', 'hi');
    fixture.componentRef.setInput('ready', true);
    fixture.componentRef.setInput('locked', 'API run in progress');
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    const field = el.querySelector('textarea')!;
    expect(field.disabled).toBe(true);
    expect(field.placeholder).toBe('API run in progress');
    expect(el.querySelector<HTMLButtonElement>('button[aria-label="Send"]')!.disabled).toBe(true);
  });

  it('attaches a pasted image and sends it without text', async () => {
    const { el, sendButton } = await render('');
    // jsdom has no DataTransfer.
    const paste = Object.assign(new Event('paste', { cancelable: true }), {
      clipboardData: { files: [new File(['png'], 'a.png', { type: 'image/png' })] },
    });
    el.querySelector('textarea')!.dispatchEvent(paste);
    expect(paste.defaultPrevented).toBe(true);
    await vi.waitFor(() => expect(el.querySelectorAll('.image img').length).toBe(1));
    expect(el.querySelector('img')!.src).toBe('data:image/png;base64,cG5n');
    expect(sendButton.disabled).toBe(false);
  });

  it('hands other files over for upload and waits for their path', async () => {
    const fixture = TestBed.createComponent(Composer);
    fixture.componentRef.setInput('draft', '');
    fixture.componentRef.setInput('ready', true);
    fixture.componentRef.setInput('running', true);
    const upload = vi.fn();
    fixture.componentInstance.upload.subscribe(upload);
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    const files = [new File(['<svg>'], 'b.svg', { type: 'image/svg+xml' }), new File(['x'], 'c')];
    const paste = Object.assign(new Event('paste'), { clipboardData: { files } });
    el.querySelector('textarea')!.dispatchEvent(paste);
    expect(upload).toHaveBeenCalledWith(files);

    const queue = () => el.querySelector<HTMLButtonElement>('button[aria-label="Queue"]')!;
    fixture.componentRef.setInput('files', [{ name: 'c' }]);
    await fixture.whenStable();
    expect(queue().disabled).toBe(true);
    fixture.componentRef.setInput('files', [{ name: 'c', path: '/up/c' }]);
    await fixture.whenStable();
    expect(queue().disabled).toBe(false);
    el.querySelector<HTMLButtonElement>('button[aria-label="Remove c"]')!.click();
    expect(fixture.componentInstance.files()).toEqual([]);
  });

  it('cannot queue images while a turn runs', async () => {
    const fixture = TestBed.createComponent(Composer);
    fixture.componentRef.setInput('draft', 'hi');
    fixture.componentRef.setInput('ready', true);
    fixture.componentRef.setInput('running', true);
    fixture.componentRef.setInput('images', [{ mimeType: 'image/png', data: 'AA' }]);
    await fixture.whenStable();
    const queue = (fixture.nativeElement as HTMLElement).querySelector<HTMLButtonElement>(
      'button[aria-label="Queue"]',
    )!;
    expect(queue.disabled).toBe(true);
  });

  it('shows stop while a turn runs, and queue instead of attach once there is text', async () => {
    const fixture = TestBed.createComponent(Composer);
    fixture.componentRef.setInput('draft', '');
    fixture.componentRef.setInput('ready', true);
    fixture.componentRef.setInput('running', true);
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    const labels = () =>
      [...el.querySelectorAll('button')].map((b) => b.getAttribute('aria-label'));
    expect(labels()).toEqual(['Attach files', 'Stop']);
    fixture.componentRef.setInput('draft', 'more');
    await fixture.whenStable();
    expect(labels()).toEqual(['Stop', 'Queue']);
    fixture.componentRef.setInput('running', false);
    await fixture.whenStable();
    expect(labels()).toEqual(['Attach files', 'Send']);
  });

  it('stops only when held, or from the keyboard', async () => {
    vi.useFakeTimers();
    try {
      const fixture = TestBed.createComponent(Composer);
      fixture.componentRef.setInput('draft', '');
      fixture.componentRef.setInput('running', true);
      const cancel = vi.fn();
      fixture.componentInstance.cancel.subscribe(cancel);
      fixture.detectChanges();
      const el = fixture.nativeElement as HTMLElement;
      const stop = el.querySelector<HTMLButtonElement>('button[aria-label="Stop"]')!;
      const press = (type: string) => stop.dispatchEvent(new PointerEvent(type, { button: 0 }));

      press('pointerdown');
      vi.advanceTimersByTime(300);
      press('pointerup');
      stop.dispatchEvent(new MouseEvent('click', { detail: 1 }));
      vi.advanceTimersByTime(1000);
      fixture.detectChanges();
      expect(cancel).not.toHaveBeenCalled();
      expect(el.querySelector('.hint')?.textContent).toBe('Hold to stop');

      press('pointerdown');
      vi.advanceTimersByTime(500);
      press('pointerup');
      expect(cancel).toHaveBeenCalledTimes(1);

      stop.dispatchEvent(new MouseEvent('click', { detail: 0 }));
      expect(cancel).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it('suggests sessions for @ and inserts the id', async () => {
    const fixture = TestBed.createComponent(Composer);
    const sessions = [
      { sessionId: 's1', cwd: '/a', title: 'Backend API' },
      { sessionId: 's2', cwd: '/b', title: 'Web client' },
      { sessionId: 's3', cwd: '/c', title: 'API ticket', _meta: { rho: { tags: ['api'] } } },
    ];
    fixture.componentRef.setInput('sessions', sessions);
    fixture.componentRef.setInput('draft', 'ask @ap');
    const c = fixture.componentInstance as unknown as {
      mentions(): { sessionId: string }[];
      pick(e: { option: { value: unknown } }): void;
    };
    expect(c.mentions().map((s) => s.sessionId)).toEqual(['s1']);
    c.pick({ option: { value: sessions[0] } });
    expect(fixture.componentInstance.draft()).toBe('ask @s1 ');
    fixture.componentRef.setInput('draft', 'mail@ap');
    expect(c.mentions()).toEqual([]);
  });
});
