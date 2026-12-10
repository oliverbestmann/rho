import * as acp from '@agentclientprotocol/sdk';
import { allTags, tagsOf, withTags } from './list';

const session = (sessionId: string, tags?: unknown): acp.SessionInfo => ({
  sessionId,
  cwd: '/tmp',
  _meta: tags === undefined ? undefined : { rho: { tags } },
});

describe('session tags', () => {
  const sessions = [
    session('a', ['project:rho', 'web']),
    session('b', ['web']),
    session('c'),
    session('d', 'not a list'),
  ];

  it('reads _meta.rho.tags', () => {
    expect(tagsOf(sessions[0])).toEqual(['project:rho', 'web']);
    expect(tagsOf(sessions[2])).toEqual([]);
    expect(tagsOf(sessions[3])).toEqual([]);
  });

  it('lists every tag once, selected ones included', () => {
    expect(allTags(sessions, [])).toEqual(['project:rho', 'web']);
    expect(allTags(sessions, ['gone'])).toEqual(['gone', 'project:rho', 'web']);
  });

  it('keeps sessions that have every selected tag', () => {
    const ids = (selected: string[]) => withTags(sessions, selected).map((s) => s.sessionId);
    expect(ids([])).toEqual(['a', 'b', 'c', 'd']);
    expect(ids(['web'])).toEqual(['a', 'b']);
    expect(ids(['web', 'project:rho'])).toEqual(['a']);
    expect(ids(['gone'])).toEqual([]);
  });
});
