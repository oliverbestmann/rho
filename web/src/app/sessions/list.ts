import * as acp from '@agentclientprotocol/sdk';
import { rhoMeta, rhoRunning } from '../session/session-state';

/** All sessions, most recently updated first. */
export async function listSessions(agent: acp.ClientContext) {
  const all: acp.SessionInfo[] = [];
  let cursor: string | undefined;
  do {
    const page = await agent.request(acp.methods.agent.session.list, { cursor });
    all.push(...page.sessions);
    cursor = page.nextCursor ?? undefined;
  } while (cursor);
  return all.sort((a, b) => (b.updatedAt ?? '').localeCompare(a.updatedAt ?? ''));
}

/** A turn runs in the session. */
export function isRunning(s: acp.SessionInfo) {
  return rhoRunning(s._meta) === true;
}

/** `_meta.rho.tags`: the session's tags (ADR 0083), sorted. */
export function tagsOf(s: acp.SessionInfo): string[] {
  const tags = rhoMeta(s._meta)?.['tags'];
  return Array.isArray(tags) ? tags.filter((t) => typeof t === 'string') : [];
}

/** Icon and label of a derived tag (`project:`, `user:`, `preset:`, `api`), else undefined. */
export function tagKind(tag: string): { icon: string; label: string } | undefined {
  if (tag === 'api') return { icon: 'api', label: 'api' };
  const i = tag.indexOf(':');
  const icon = { project: 'folder_special', user: 'person', preset: 'tune' }[tag.slice(0, i)];
  return icon ? { icon, label: tag.slice(i + 1) } : undefined;
}

/** The lowercase words of a search query. */
function words(query: string) {
  return query.toLowerCase().split(/\s+/).filter(Boolean);
}

/**
 * The tags of `sessions` that contain a word of `query` (all of them for an
 * empty query), plus the `selected` ones, sorted.
 */
export function allTags(sessions: acp.SessionInfo[], selected: string[], query = '') {
  const q = words(query);
  const hit = (t: string) => !q.length || q.some((w) => t.toLowerCase().includes(w));
  return [...new Set([...sessions.flatMap(tagsOf).filter(hit), ...selected])].sort();
}

/** Every word of `query` is in the session's title, cwd or one of its tags, ignoring case. */
export function matches(s: acp.SessionInfo, query: string) {
  const fields = [s.title ?? '', s.cwd, ...tagsOf(s)].map((f) => f.toLowerCase());
  return words(query).every((w) => fields.some((f) => f.includes(w)));
}

/** A tag only sessions of the API have (ADR 0089). */
function apiTag(tag: string) {
  return tag === 'api' || tag.startsWith('user:') || tag.startsWith('preset:');
}

/** The sessions that have every `selected` tag. Sessions of the API show only once an API tag is selected. */
export function withTags(sessions: acp.SessionInfo[], selected: string[]) {
  const api = selected.some(apiTag);
  return sessions.filter((s) => {
    const tags = tagsOf(s);
    return (api || !tags.includes('api')) && selected.every((t) => tags.includes(t));
  });
}

/** The five last updated sessions plus `current` if it is older, leaving out other sessions of the API. */
export function recentSessions(sessions: acp.SessionInfo[], current: string) {
  const shown = sessions.filter((s) => s.sessionId === current || !tagsOf(s).includes('api'));
  return shown.filter((s, i) => i < 5 || s.sessionId === current);
}

/** The page title of a session: `rho (<project>)`, else `rho (<last part of cwd>)`. */
export function pageTitle(tags: string[], cwd: string) {
  const where = tags.find((t) => t.startsWith('project:'))?.slice(8) || (cwd && dir(cwd));
  return where ? `rho (${where})` : 'rho';
}

/** A hue (0-359) from the working directory, so sessions of one directory share a color. */
export function hue(cwd: string) {
  let h = 0;
  for (const c of cwd) h = (Math.imul(h, 31) + c.charCodeAt(0)) | 0;
  return (h >>> 0) % 360;
}

/** The last part of a path, for showing a session's working directory. */
export function dir(cwd: string) {
  return cwd.split('/').filter(Boolean).at(-1) ?? cwd;
}
