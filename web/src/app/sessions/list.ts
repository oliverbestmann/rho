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
  return byUpdate(all);
}

function byUpdate(sessions: acp.SessionInfo[]) {
  return sessions.sort((a, b) => (b.updatedAt ?? '').localeCompare(a.updatedAt ?? ''));
}

/** The id an earlier task of a session is opened with (ADR 0099). */
export function taskId(sessionId: string, seq: number) {
  return `${sessionId}~${seq}`;
}

/** The session and the title's `seq` of a `taskId`, undefined for a session's id. */
export function taskOf(id: string) {
  const m = id.match(/^(.+)~(-?\d+)$/);
  return m ? { sessionId: m[1], seq: Number(m[2]) } : undefined;
}

/** The current title of the session that `s`, a row from `withEarlier`, is an earlier task of. */
export function earlierIn(s: acp.SessionInfo) {
  const title = rhoMeta(s._meta)?.['earlierIn'];
  return typeof title === 'string' ? title : undefined;
}

/** The second line of an earlier task's row. */
export function earlierLine(s: acp.SessionInfo) {
  return `${projectOrDir(tagsOf(s), s.cwd)} · previous session`;
}

/** The sessions plus a row for each of their earlier tasks (`_meta.rho.earlier`, ADR 0099). */
export function withEarlier(sessions: acp.SessionInfo[]) {
  const tasks = sessions.flatMap((s) => {
    const earlier = rhoMeta(s._meta)?.['earlier'];
    if (!Array.isArray(earlier)) return [];
    return (earlier as { seq: number; title: string; endedAt: string }[]).map((t) => ({
      sessionId: taskId(s.sessionId, t.seq),
      cwd: s.cwd,
      title: t.title,
      updatedAt: t.endedAt,
      _meta: { rho: { tags: tagsOf(s), earlierIn: s.title || 'Untitled' } },
    }));
  });
  return byUpdate([...sessions, ...tasks]);
}

/** A turn runs in the session. */
export function isRunning(s: acp.SessionInfo) {
  return rhoRunning(s._meta) === true;
}

/** A question in the session waits for the user, on this device or another. */
export function isWaiting(s: acp.SessionInfo) {
  return rhoMeta(s._meta)?.['waiting'] === true;
}

/** A turn ended and the user has not seen it (ADR 0096). */
export function isUnread(s: acp.SessionInfo) {
  return rhoMeta(s._meta)?.['unread'] === true;
}

/** The id of the session `s` is a fork of (ADR 0098). */
export function forkedFrom(s: acp.SessionInfo) {
  const id = rhoMeta(s._meta)?.['forkedFrom'];
  return typeof id === 'string' ? id : undefined;
}

/** `_meta.rho.tags`: the session's tags (ADR 0083), sorted. */
export function tagsOf(s: acp.SessionInfo): string[] {
  const tags = rhoMeta(s._meta)?.['tags'];
  return Array.isArray(tags) ? tags.filter((t) => typeof t === 'string') : [];
}

/** Icon and label of a derived tag (`project:`, `user:`, `preset:`, `api`, `agent`), else undefined. */
export function tagKind(tag: string): { icon: string; label: string } | undefined {
  if (tag === 'api') return { icon: 'api', label: 'api' };
  if (tag === 'agent') return { icon: 'smart_toy', label: 'agent' };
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
  // A sub agent's parent is a session id, no use as a chip.
  const tags = sessions.flatMap(tagsOf).filter((t) => hit(t) && !t.startsWith('parent:'));
  return [...new Set([...tags, ...selected])].sort();
}

/** Every word of `query` is in the session's title, cwd or one of its tags, ignoring case. */
export function matches(s: acp.SessionInfo, query: string) {
  const fields = [s.title ?? '', s.cwd, ...tagsOf(s)].map((f) => f.toLowerCase());
  return words(query).every((w) => fields.some((f) => f.includes(w)));
}

/** A tag only sessions of the API (ADR 0089) or sub agents (ADR 0095) have, as the tag of that kind. */
function kindOf(tag: string) {
  if (tag === 'api' || tag.startsWith('user:') || tag.startsWith('preset:')) return 'api';
  return tag === 'agent' || tag.startsWith('parent:') ? 'agent' : undefined;
}

/**
 * Whether the lists leave out `s`: a session of the API or a sub agent,
 * unless `shown` has a tag of its kind.
 */
export function hidden(s: acp.SessionInfo, shown: string[] = []) {
  const kinds: string[] = shown.flatMap((t) => kindOf(t) ?? []);
  const tags = tagsOf(s);
  return ['api', 'agent'].some((k) => tags.includes(k) && !kinds.includes(k));
}

/** The sessions that have every `selected` tag. Sessions of the API and sub agents show only once a tag of theirs is selected. */
export function withTags(sessions: acp.SessionInfo[], selected: string[]) {
  return sessions.filter(
    (s) => !hidden(s, selected) && selected.every((t) => tagsOf(s).includes(t)),
  );
}

/** The five last updated sessions plus `current` if it is older, leaving out other hidden sessions. */
export function recentSessions(sessions: acp.SessionInfo[], current: string) {
  const shown = sessions.filter((s) => s.sessionId === current || !hidden(s));
  return shown.filter((s, i) => i < 5 || s.sessionId === current);
}

/** The session's project, else the last part of its cwd. */
function projectOrDir(tags: string[], cwd: string) {
  return tags.find((t) => t.startsWith('project:'))?.slice(8) || dir(cwd);
}

/** The page title of a session: `rho (<project>)`, else `rho (<last part of cwd>)`. */
export function pageTitle(tags: string[], cwd: string) {
  const where = projectOrDir(tags, cwd);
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

/** `path` with `~` for the home directory. */
export function tilde(path: string, home?: string) {
  return home && isIn(path, home) ? `~${path.slice(home.length)}` : path;
}

/** `path` with the home directory for `~`. */
export function absolute(path: string, home?: string) {
  return home && isIn(path, '~') ? home + path.slice(1) : path;
}

/** The level above `path`; `~` and `/` are their own. */
export function parentOf(path: string) {
  return path.slice(0, path.lastIndexOf('/')) || (path.startsWith('/') ? '/' : '~');
}

/** `path` is `folder` or below it. */
function isIn(path: string, folder: string) {
  return path === folder || path.startsWith(`${folder}/`);
}

/**
 * The shown sessions in each folder directly in `level` (an absolute path that ends with `/`) and
 * below it, by the folder's name.
 */
export function sessionsByFolder(sessions: acp.SessionInfo[], level: string) {
  const folders = new Map<string, acp.SessionInfo[]>();
  for (const s of sessions) {
    if (!s.cwd.startsWith(level) || hidden(s)) continue;
    const [name] = s.cwd.slice(level.length).split('/', 1);
    const inside = folders.get(name);
    if (inside) inside.push(s);
    else folders.set(name, [s]);
  }
  return folders;
}

/**
 * The last session of each of the four last used folders. Leaves out `/tmp`, which has its own
 * button, and folders the web client may not start sessions in (ADR 0057).
 */
export function recentFolders(sessions: acp.SessionInfo[], home?: string) {
  const last = new Map<string, acp.SessionInfo>();
  for (const s of sessions) {
    const allowed = !home || isIn(s.cwd, home) || isIn(s.cwd, '/tmp');
    if (allowed && s.cwd !== '/tmp' && !hidden(s) && !last.has(s.cwd)) last.set(s.cwd, s);
  }
  return [...last.values()].slice(0, 4);
}
