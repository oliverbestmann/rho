import { signal } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { Acp } from '../acp';
import { Sessions } from './sessions';

describe('Sessions', () => {
  afterEach(() => vi.useRealTimers());

  it('keeps the list offline, and loads it again while a session runs or waits', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
    let meta: Record<string, unknown> = { running: true };
    const listSessions = vi.fn(async () => [
      { sessionId: 'a', cwd: '/w', title: 'Build', _meta: { rho: meta } },
    ]);
    const agent = signal<unknown>({});
    const acp = {
      agent,
      listSessions,
      status: () => (agent() ? 'online' : 'offline'),
      reconnectText: () => 'Reconnecting…',
      turnsEnded: () => 0,
      asks: () => [],
    };
    TestBed.configureTestingModule({
      providers: [provideRouter([]), { provide: Acp, useValue: acp }],
    });
    const fixture = TestBed.createComponent(Sessions);
    const el = fixture.nativeElement as HTMLElement;
    const icon = () => el.querySelector('a .avatar')?.getAttribute('aria-label');
    await fixture.whenStable();
    expect(icon()).toBe('Running');

    agent.set(undefined);
    await fixture.whenStable();
    expect(icon()).toBe('Running');
    agent.set({});
    await fixture.whenStable();

    meta = { running: true, waiting: true };
    vi.advanceTimersByTime(10_000);
    await fixture.whenStable();
    expect(icon()).toBe('Waiting for an answer');

    meta = { unread: true };
    vi.advanceTimersByTime(10_000);
    await fixture.whenStable();
    expect(icon()).toBe('Unread');

    // Nothing runs: it does not ask again.
    const calls = listSessions.mock.calls.length;
    vi.advanceTimersByTime(60_000);
    await fixture.whenStable();
    expect(listSessions.mock.calls.length).toBe(calls);
  });
});
