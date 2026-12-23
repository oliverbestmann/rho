import * as acp from '@agentclientprotocol/sdk';
import {
  allTags,
  earlierIn,
  earlierLine,
  matches,
  pageTitle,
  recentSessions,
  tagKind,
  tagsOf,
  taskOf,
  withEarlier,
  withTags,
} from './list';

const session = (sessionId: string, tags?: unknown, title?: string): acp.SessionInfo => ({
  sessionId,
  cwd: '/home/me/rho',
  title,
  _meta: tags === undefined ? undefined : { rho: { tags } },
});

describe('session tags', () => {
  const sessions = [
    session('a', ['project:rho', 'web']),
    session('b', ['web']),
    session('c'),
    session('d', 'not a list'),
  ];

  it('gives derived tags an icon and a label', () => {
    expect(tagKind('project:rho')).toEqual({ icon: 'folder_special', label: 'rho' });
    expect(tagKind('user:crm')).toEqual({ icon: 'person', label: 'crm' });
    expect(tagKind('preset:ticket')).toEqual({ icon: 'tune', label: 'ticket' });
    expect(tagKind('api')).toEqual({ icon: 'api', label: 'api' });
    expect(tagKind('web')).toBeUndefined();
    expect(tagKind('a:b')).toBeUndefined();
  });

  it('reads _meta.rho.tags', () => {
    expect(tagsOf(sessions[0])).toEqual(['project:rho', 'web']);
    expect(tagsOf(sessions[2])).toEqual([]);
    expect(tagsOf(sessions[3])).toEqual([]);
  });

  it('lists every tag once, selected ones included', () => {
    expect(allTags(sessions, [])).toEqual(['project:rho', 'web']);
    expect(allTags(sessions, ['gone'])).toEqual(['gone', 'project:rho', 'web']);
  });

  it('lists only tags with a word of the query, selected ones always', () => {
    expect(allTags(sessions, [], 'PROJ')).toEqual(['project:rho']);
    expect(allTags(sessions, [], 'proj we')).toEqual(['project:rho', 'web']);
    expect(allTags(sessions, ['web'], 'proj')).toEqual(['project:rho', 'web']);
    expect(allTags(sessions, [], 'nothing')).toEqual([]);
  });

  it('matches every query word in the title, cwd or tags', () => {
    const s = session('x', ['web'], 'Fix the Login');
    expect(matches(s, '')).toBe(true);
    expect(matches(s, 'login')).toBe(true);
    expect(matches(s, 'me/rho')).toBe(true);
    expect(matches(s, 'web')).toBe(true);
    expect(matches(s, 'web rho FIX')).toBe(true);
    expect(matches(s, 'web other')).toBe(false);
    expect(matches(session('y'), 'untitled')).toBe(false);
  });

  it('keeps sessions that have every selected tag', () => {
    const ids = (selected: string[]) => withTags(sessions, selected).map((s) => s.sessionId);
    expect(ids([])).toEqual(['a', 'b', 'c', 'd']);
    expect(ids(['web'])).toEqual(['a', 'b']);
    expect(ids(['web', 'project:rho'])).toEqual(['a']);
    expect(ids(['gone'])).toEqual([]);
  });

  it('shows sessions of the API only once an API tag is selected', () => {
    const all = [...sessions, session('e', ['api', 'preset:t', 'user:crm', 'web'])];
    const ids = (selected: string[]) => withTags(all, selected).map((s) => s.sessionId);
    expect(ids([])).toEqual(['a', 'b', 'c', 'd']);
    expect(ids(['web'])).toEqual(['a', 'b']);
    expect(ids(['api'])).toEqual(['e']);
    expect(ids(['user:crm', 'web'])).toEqual(['e']);
    expect(ids(['preset:t'])).toEqual(['e']);
  });

  it('shows sub agents only once agent or a parent tag is selected, without parent chips', () => {
    const all = [...sessions, session('f', ['agent', 'parent:a', 'web'])];
    const ids = (selected: string[]) => withTags(all, selected).map((s) => s.sessionId);
    expect(ids(['web'])).toEqual(['a', 'b']);
    expect(ids(['agent'])).toEqual(['f']);
    expect(ids(['parent:a'])).toEqual(['f']);
    expect(allTags(all, [])).not.toContain('parent:a');
    expect(allTags(all, ['parent:a'])).toContain('parent:a');
    expect(tagKind('agent')?.icon).toBe('smart_toy');
  });
});

describe('recentSessions', () => {
  it('lists five sessions without other sessions of the API, plus the current one', () => {
    const all = [session('a1', ['api']), ...'bcdefg'.split('').map((id) => session(id))];
    const ids = (current: string) => recentSessions(all, current).map((s) => s.sessionId);
    expect(ids('b')).toEqual(['b', 'c', 'd', 'e', 'f']);
    expect(ids('g')).toEqual(['b', 'c', 'd', 'e', 'f', 'g']);
    expect(ids('a1')).toEqual(['a1', 'b', 'c', 'd', 'e']);
  });
});

describe('pageTitle', () => {
  it('names the project, else the directory', () => {
    expect(pageTitle(['x', 'project:weaseway'], '/w/rho')).toBe('rho (weaseway)');
    expect(pageTitle([], '/w/player-service')).toBe('rho (player-service)');
    expect(pageTitle([], '')).toBe('rho');
  });
});

describe('withEarlier', () => {
  it('adds a row for each earlier task, sorted by when it ended', () => {
    const task = (seq: number, title: string, endedAt: string) => ({ seq, title, endedAt });
    const earlier = [task(0, 'One', '2026-01-01'), task(40, 'Two', '2026-01-03')];
    const rho = { tags: ['web'], running: true, unread: true, earlier };
    const all = [
      { sessionId: 'a', cwd: '/w', title: 'Three', updatedAt: '2026-01-04', _meta: { rho } },
      { sessionId: 'b', cwd: '/w', title: 'Other', updatedAt: '2026-01-02' },
    ];
    const rows = withEarlier(all);
    expect(rows.map((s) => s.sessionId)).toEqual(['a', 'a~40', 'b', 'a~0']);
    expect(rows.map(earlierIn)).toEqual([undefined, 'Three', undefined, 'Three']);
    expect(rows[1]._meta).toEqual({ rho: { tags: ['web'], earlierIn: 'Three' } });
    expect(earlierLine(rows[1])).toBe('w · previous session');
    expect(earlierLine({ ...rows[1], _meta: { rho: { tags: ['project:rho'] } } })).toBe(
      'rho · previous session',
    );
    expect(taskOf('a~40')).toEqual({ sessionId: 'a', seq: 40 });
    expect(taskOf('a')).toBeUndefined();
  });
});
