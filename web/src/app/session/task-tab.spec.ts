import { TestBed } from '@angular/core/testing';
import { Acp } from '../acp';
import { TaskTab } from './task-tab';

describe('TaskTab', () => {
  it('lists the tasks with their last line and stops one', async () => {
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
    const tab = (fixture.nativeElement as HTMLElement).querySelector<HTMLButtonElement>('.tab')!;
    expect(tab.textContent!.trim()).toBe('1 background task');

    tab.click();
    await vi.waitFor(() => expect(tasks).toHaveBeenCalledWith('s'));
    await fixture.whenStable();
    fixture.detectChanges();
    const row = document.querySelector('.row')!;
    expect(row.querySelector('.title')!.textContent).toBe('Run all tests');
    expect(row.querySelector('.last')!.textContent).toBe('ok');
    expect(row.querySelector('.time')!.textContent).toBe('1 min 35 s');

    row.querySelector<HTMLButtonElement>('button')!.click();
    expect(cancelTask).toHaveBeenCalledWith('s', '2');
    // The stop button keeps the menu open for the next one.
    expect(document.querySelector('.row')).not.toBeNull();
  });
});
