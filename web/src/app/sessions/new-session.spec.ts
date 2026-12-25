import { signal } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { MAT_BOTTOM_SHEET_DATA, MatBottomSheetRef } from '@angular/material/bottom-sheet';
import { provideRouter, Router } from '@angular/router';
import { Acp } from '../acp';
import { NewSession } from './new-session';
import { NewSessionSheet } from './new-session-sheet';

const LEVELS: Record<string, string[]> = {
  '~/': ['src', 'work'],
  '~/.': ['.config'],
  '~/src/': ['blog', 'old-scripts', 'rho', 'scanpipe'],
  '/': ['home', 'tmp'],
};
const DIRS: Record<string, string> = {
  '~': '/home/me',
  '~/': '/home/me',
  '~/.': '/home/me',
  '~/src': '/home/me/src',
  '~/src/': '/home/me/src',
  '~/src/rho': '/home/me/src/rho',
  '/home/me/src/rho': '/home/me/src/rho',
  '/tmp': '/tmp',
};
const SESSIONS = [
  { sessionId: 'a', cwd: '/tmp', title: 'T', updatedAt: '2026-01-05T00:00:00Z' },
  { sessionId: 'b', cwd: '/home/me/src/rho', title: 'R', updatedAt: '2026-01-04T00:00:00Z' },
  { sessionId: 'c', cwd: '/srv/outside', title: 'O', updatedAt: '2026-01-03T00:00:00Z' },
  { sessionId: 'd', cwd: '/home/me/src/gone', title: 'G', updatedAt: '2026-01-02T00:00:00Z' },
  { sessionId: 'e', cwd: '/home/me/src/rho', title: 'R', updatedAt: '2026-01-01T00:00:00Z' },
];

function setup() {
  const request = vi.fn(async (method: string, params: { path: string }) => {
    if (method === '_rho/dirs')
      return { entries: LEVELS[params.path] ?? [], dir: DIRS[params.path] ?? null };
    if (method === '_rho/mkdir') return { dir: params.path.replace('~', '/home/me') };
    return { sessionId: 's1' };
  });
  const [remember, dismiss] = [vi.fn(), vi.fn()];
  const listSessions = async () => SESSIONS;
  TestBed.configureTestingModule({
    providers: [
      provideRouter([]),
      { provide: Acp, useValue: { agent: signal({ request }), remember, listSessions } },
      { provide: MatBottomSheetRef, useValue: { dismiss } },
      { provide: MAT_BOTTOM_SHEET_DATA, useValue: signal(SESSIONS) },
    ],
  });
  const navigate = vi.spyOn(TestBed.inject(Router), 'navigate').mockResolvedValue(true);
  return { request, remember, dismiss, navigate };
}

const texts = (el: HTMLElement, selector: string) =>
  [...el.querySelectorAll(selector)].map((e) => e.textContent!.trim());
const button = (el: HTMLElement, text: string) =>
  [...el.querySelectorAll('button')].find((b) => b.textContent!.includes(text))!;

describe('NewSessionSheet', () => {
  async function sheet() {
    const mocks = setup();
    const fixture = TestBed.createComponent(NewSessionSheet);
    await fixture.whenStable();
    return { ...mocks, fixture, el: fixture.nativeElement as HTMLElement };
  }

  it('starts a temporary session in /tmp', async () => {
    const { el, fixture, request, remember, navigate, dismiss } = await sheet();
    button(el, 'Temporary session').click();
    await fixture.whenStable();
    expect(request).toHaveBeenCalledWith('session/new', { cwd: '/tmp', mcpServers: [] });
    expect(remember).toHaveBeenCalledWith({ sessionId: 's1', cwd: '/tmp' });
    expect(navigate).toHaveBeenCalledWith(['/session', 's1']);
    expect(dismiss).toHaveBeenCalled();
  });

  it('offers the recent folders a session may start in, and shows why a start failed', async () => {
    const { el, fixture, request, dismiss } = await sheet();
    expect(texts(el, '.folders .name')).toEqual(['rho', 'gone']);
    expect(el.querySelector('.folders .detail')!.textContent).toContain('~/src/rho · ');
    expect(el.querySelector('a')!.getAttribute('href')).toBe('/new?at=~%2Fsrc');
    button(el, 'gone').click();
    await fixture.whenStable();
    expect(el.querySelector('.error')!.textContent).toContain('/home/me/src/gone is no folder');
    expect(request).not.toHaveBeenCalledWith('session/new', expect.anything());
    expect(dismiss).not.toHaveBeenCalled();
  });
});

describe('NewSession', () => {
  async function page(at?: string) {
    const mocks = setup();
    const fixture = TestBed.createComponent(NewSession);
    fixture.componentRef.setInput('at', at);
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    const type = async (text: string) => {
      const input = el.querySelector('input')!;
      input.value = text;
      input.dispatchEvent(new Event('input'));
      await fixture.whenStable();
    };
    const start = () => button(el, 'Start in');
    return { ...mocks, fixture, el, type, start, rows: () => texts(el, '.folders .name') };
  }

  it('lists folders with sessions first and opens one', async () => {
    const { el, rows, start, navigate } = await page('~/src');
    expect(rows()).toEqual(['rho', 'blog', 'old-scripts', 'scanpipe']);
    expect(el.querySelector('.folders .detail')!.textContent).toContain('2 sessions');
    expect(texts(el, 'nav button')).toEqual(['~', 'src']);
    expect(start().textContent).toContain('Start in ~/src');
    button(el, 'blog').click();
    expect(navigate).toHaveBeenCalledWith([], { queryParams: { at: '~/src/blog' } });
  });

  it('filters by any part of the name without asking rho again', async () => {
    const { type, rows, request } = await page('~/src');
    const calls = request.mock.calls.length;
    await type('SC');
    expect(rows()).toEqual(['old-scripts', 'scanpipe', 'Create “SC”']);
    expect(request.mock.calls.length).toBe(calls);
  });

  it('starts in a pasted path, in the canonical folder', async () => {
    const { el, type, start, fixture, request } = await page();
    await type('~/src/rho');
    expect(texts(el, 'nav button')).toEqual(['~', 'src']);
    expect(start().textContent).toContain('Start in ~/src/rho');
    start().click();
    await fixture.whenStable();
    expect(request).toHaveBeenCalledWith('session/new', {
      cwd: '/home/me/src/rho',
      mcpServers: [],
    });
  });

  it('shows hidden folders for a leading dot, and no start above the roots', async () => {
    const { type, rows, start } = await page();
    await type('.co');
    expect(rows()).toEqual(['.config', 'Create “.co”']);
    await type('/');
    expect(rows()).toEqual(['tmp', 'home']);
    expect(start().disabled).toBe(true);
  });

  it('creates the folder on Enter once the user asked for a new one', async () => {
    const { el, type, navigate, request, fixture } = await page('~/src');
    const enter = async () => {
      el.querySelector('form')!.dispatchEvent(new Event('submit', { cancelable: true }));
      await fixture.whenStable();
    };
    await type('scr ');
    await enter();
    expect(navigate).toHaveBeenLastCalledWith([], { queryParams: { at: '~/src/old-scripts' } });
    el.querySelector<HTMLElement>('[aria-label="New folder"]')!.click();
    await type('scr ');
    await enter();
    expect(request).toHaveBeenCalledWith('_rho/mkdir', { path: '~/src/scr' });
    expect(navigate).toHaveBeenLastCalledWith([], { queryParams: { at: '~/src/scr' } });
  });

  it('stays where the user went while a session starts', async () => {
    const { fixture, start, request, navigate } = await page('~/src');
    start().click();
    fixture.destroy();
    await vi.waitFor(() => expect(request).toHaveBeenCalledWith('session/new', expect.anything()));
    await new Promise((done) => setTimeout(done));
    expect(navigate).not.toHaveBeenCalled();
  });

  it('creates a missing folder and opens it', async () => {
    const { el, type, fixture, request, navigate } = await page('~/src');
    await type('new');
    button(el, 'Create “new”').click();
    await fixture.whenStable();
    expect(request).toHaveBeenCalledWith('_rho/mkdir', { path: '~/src/new' });
    expect(navigate).toHaveBeenCalledWith([], { queryParams: { at: '~/src/new' } });
  });
});
