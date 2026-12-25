import { TestBed } from '@angular/core/testing';
import { Router } from '@angular/router';
import { Acp } from '../acp';
import { QuickSwitch, fuzzyMatch, searchSessions } from './quick-switch';

describe('fuzzyMatch', () => {
  it('matches the characters in order, ignoring case and spaces', () => {
    expect(fuzzyMatch('rwb', 'Rho web client')).toBe(true);
    expect(fuzzyMatch('rho cli', '/home/x/rho-client')).toBe(true);
    expect(fuzzyMatch('bwr', 'Rho web client')).toBe(false);
    expect(fuzzyMatch('', 'anything')).toBe(true);
  });
});

describe('searchSessions', () => {
  const session = (title: string, tags: string[]) => ({
    sessionId: title,
    title,
    cwd: '/w',
    _meta: { rho: { tags } },
  });
  const all = [session('Fix build', []), session('Ticket', ['api', 'user:crm'])];
  const titles = (q: string) => searchSessions(all, q).map((s) => s.title);

  it('shows sessions of the API only when a word of the query is api', () => {
    expect(titles('')).toEqual(['Fix build']);
    expect(titles('tick')).toEqual([]);
    expect(titles('api')).toEqual(['Ticket']);
    expect(titles('api crm')).toEqual(['Ticket']);
  });
});

describe('QuickSwitch', () => {
  it('opens on Ctrl+K, filters, moves with the arrows and opens on Enter', async () => {
    const sessions = [
      { sessionId: 'a', title: 'Fix login', cwd: '/home/x/web' },
      { sessionId: 'b', title: 'Add search', cwd: '/home/x/rho' },
      { sessionId: 'c', title: 'Search docs', cwd: '/home/x/docs' },
    ];
    // jsdom has no scrollIntoView.
    Element.prototype.scrollIntoView = vi.fn();
    const agent = { request: vi.fn().mockResolvedValue({ sessions }) };
    TestBed.inject(Acp).agent.set(agent as never);
    const navigate = vi.spyOn(TestBed.inject(Router), 'navigate').mockResolvedValue(true);

    const fixture = TestBed.createComponent(QuickSwitch);
    const el = fixture.nativeElement as HTMLElement;
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', ctrlKey: true }));
    await fixture.whenStable();

    const input = el.querySelector('input')!;
    input.value = 'srch';
    input.dispatchEvent(new Event('input'));
    await fixture.whenStable();
    expect([...el.querySelectorAll('li')].map((li) => li.textContent)).toEqual([
      'Add searchrho',
      'Search docsdocs',
    ]);

    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown' }));
    await fixture.whenStable();
    const option = el.querySelector(`#${input.getAttribute('aria-activedescendant')}`);
    expect(option?.textContent).toBe('Search docsdocs');
    const tab = new KeyboardEvent('keydown', { key: 'Tab', cancelable: true });
    input.dispatchEvent(tab);
    expect(tab.defaultPrevented).toBe(true);
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' }));
    expect(navigate).toHaveBeenCalledWith(['/session', 'c']);
    await fixture.whenStable();
    expect(el.querySelector('input')).toBeNull();
  });

  it('leaves keys to the input method, shows a failed load and gives the focus back', async () => {
    Element.prototype.scrollIntoView = vi.fn();
    const agent = { request: vi.fn().mockRejectedValue(new Error('no database')) };
    TestBed.inject(Acp).agent.set(agent as never);
    const before = document.body.appendChild(document.createElement('textarea'));
    before.focus();

    const fixture = TestBed.createComponent(QuickSwitch);
    document.body.append(fixture.nativeElement);
    const el = fixture.nativeElement as HTMLElement;
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', ctrlKey: true }));
    await fixture.whenStable();
    const input = el.querySelector('input')!;
    expect(document.activeElement).toBe(input);
    expect(el.querySelector('li')!.textContent).toBe('no database');

    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', isComposing: true }));
    await fixture.whenStable();
    expect(el.querySelector('input')).not.toBeNull();

    // Also without a connection.
    TestBed.inject(Acp).agent.set(undefined);
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', ctrlKey: true }));
    await fixture.whenStable();
    expect(el.querySelector('input')).toBeNull();
    expect(document.activeElement).toBe(before);
    before.remove();
  });
});
