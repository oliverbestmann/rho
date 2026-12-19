import { TestBed } from '@angular/core/testing';
import { Acp } from '../acp';
import { TaskTab } from './task-tab';

describe('TaskTab', () => {
  it('opens a box with the tasks and their last line, and stops one', async () => {
    const started = Date.now() - 95_000;
    const tasks = vi.fn(async () => [{ id: '2', title: 'Run all tests', started, last: 'ok' }]);
    const cancelTask = vi.fn(async () => undefined);
    TestBed.configureTestingModule({
      providers: [{ provide: Acp, useValue: { tasks, cancelTask } }],
    });
    const fixture = TestBed.createComponent(TaskTab);
    fixture.componentRef.setInput('sessionId', 's');
    fixture.componentRef.setInput('tasks', [{ id: '2', title: 'Run all tests', started }]);
    fixture.detectChanges();
    const el = fixture.nativeElement as HTMLElement;
    const tab = el.querySelector<HTMLButtonElement>('.tab')!;
    expect(tab.textContent!.trim()).toBe('1 background task');
    expect(el.querySelector('.box')).toBeNull();

    tab.click();
    fixture.detectChanges();
    await vi.waitFor(() => expect(tasks).toHaveBeenCalledWith('s'));
    await fixture.whenStable();
    const row = el.querySelector('.box .row')!;
    expect(row.querySelector('.title')!.textContent).toBe('Run all tests');
    expect(row.querySelector('.last')!.textContent).toBe('ok');
    expect(row.querySelector('.time')!.textContent).toBe('1 min 35 s');

    row.querySelector<HTMLButtonElement>('button')!.click();
    expect(cancelTask).toHaveBeenCalledWith('s', '2');

    tab.click();
    fixture.detectChanges();
    expect(el.querySelector('.box')).toBeNull();
  });

  it('refreshes only while open, and closes when the keyboard opens', async () => {
    vi.useFakeTimers();
    try {
      const tasks = vi.fn(async () => []);
      TestBed.configureTestingModule({ providers: [{ provide: Acp, useValue: { tasks } }] });
      const fixture = TestBed.createComponent(TaskTab);
      fixture.componentRef.setInput('sessionId', 's');
      fixture.componentRef.setInput('tasks', [{ id: '1', title: 'Serve', started: 0 }]);
      fixture.detectChanges();
      const el = fixture.nativeElement as HTMLElement;
      el.querySelector<HTMLButtonElement>('.tab')!.click();
      fixture.detectChanges();
      vi.advanceTimersByTime(4000);
      expect(tasks).toHaveBeenCalledTimes(3);

      fixture.componentRef.setInput('keyboard', true);
      fixture.detectChanges();
      expect(el.querySelector('.box')).toBeNull();
      vi.advanceTimersByTime(4000);
      expect(tasks).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });
});
