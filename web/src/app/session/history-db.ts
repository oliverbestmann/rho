import type * as acp from '@agentclientprotocol/sdk';
import { rhoMeta } from './session-state';

/** `_meta.rho.cursor`: where an update ends in rho's transcript (ADR 0064, 0074). */
export interface Cursor {
  transcript: string;
  /** The entry, counted from the transcript's start. */
  entry: number;
  /** Bytes of a merged text, thinking or terminal output entry; 0 for others. */
  len: number;
  /** Where the previous epoch starts: rho no longer has the entries before it. */
  start?: number;
}

/** One entry of rho's transcript as kept: a merged entry's update has all of its text. */
export interface Stored {
  key: string;
  entry: number;
  update: acp.SessionUpdate;
}

interface Meta {
  key: string;
  cursor: Cursor;
}

/** What `HistoryDb.load` found. */
export interface Loaded {
  /** Undefined if nothing is kept: the entries are of no use without it. */
  cursor?: Cursor;
  entries: acp.SessionUpdate[];
  /** Older entries are kept than were read. */
  more: boolean;
}

export function cursorOf(n: acp.SessionNotification): Cursor | undefined {
  const c = rhoMeta(n._meta)?.['cursor'] as Cursor | undefined;
  return typeof c?.transcript === 'string' && typeof c.entry === 'number' ? c : undefined;
}

/** How long updates wait to be written together: each write of a growing entry has all of it. */
const WRITE_MS = 300;

/** The text of an update that rho merges into one entry, with a setter for the whole text. */
function mergeable(
  u: acp.SessionUpdate,
): [string, (text: string) => acp.SessionUpdate] | undefined {
  switch (u.sessionUpdate) {
    case 'agent_message_chunk':
    case 'agent_thought_chunk':
      if (u.content.type !== 'text' || rhoMeta(u._meta)?.['note'] === true) return undefined;
      return [u.content.text, (text) => ({ ...u, content: { ...u.content, text } })];
    case 'tool_call_update': {
      const out = u._meta?.['terminal_output'] as { data?: unknown } | undefined;
      if (typeof out?.data !== 'string') return undefined;
      return [
        out.data,
        (data) => ({ ...u, _meta: { ...u._meta, terminal_output: { ...out, data } } }),
      ];
    }
    default:
      return undefined;
  }
}

/**
 * The entry to keep for `update`, which ends at `cursor`; undefined to leave
 * what is kept. `at` is where the kept copy ends and `last` its last entry.
 * The copy grows only by what follows it, so it has no holes, and tabs that
 * write the same updates do not double them.
 */
export function extend(
  key: string,
  at: Cursor | undefined,
  last: Stored | undefined,
  update: acp.SessionUpdate,
  cursor: Cursor,
): Stored | undefined {
  const same = at?.transcript === cursor.transcript ? at : undefined;
  const { entry, len } = cursor;
  const grows = same?.entry === entry;
  if (!grows && entry !== (same ? same.entry + 1 : (cursor.start ?? 0))) return undefined;
  if (grows && len <= same.len) return undefined;
  // Without a length it is whole, also the end of a call that has output.
  const [chunk, set] = (len > 0 && mergeable(update)) || [];
  if (chunk === undefined || !set) return { key, entry, update };
  const kept = grows ? same.len : 0;
  const data = new TextEncoder().encode(chunk);
  // The chunk starts here; it may repeat what another tab wrote.
  const start = len - data.length;
  if (start > kept) return undefined;
  const rest = start === kept ? chunk : new TextDecoder().decode(data.subarray(kept - start));
  const old = (grows && last && mergeable(last.update)?.[0]) || '';
  return { key, entry, update: set(old + rest) };
}

function done<T>(r: IDBRequest<T>) {
  return new Promise<T>((resolve, reject) => {
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });
}

function committed(t: IDBTransaction) {
  return new Promise<void>((resolve, reject) => {
    t.oncomplete = () => resolve();
    t.onerror = t.onabort = () => reject(t.error);
  });
}

/** All entries of a session. */
const all = (key: string) => IDBKeyRange.bound([key, 0], [key, Infinity]);

/**
 * The transcripts of the sessions this browser showed, in IndexedDB, keyed
 * by server and session (ADR 0074). Tabs write the same entries; each
 * write is one transaction, so they do not interleave. Without IndexedDB
 * it keeps nothing.
 */
export class HistoryDb {
  private db?: Promise<IDBDatabase | undefined>;
  /** Per session, so its writes and reads keep their order. */
  private readonly chains = new Map<string, Promise<unknown>>();
  /** Per session, updates to write together. */
  private readonly pending = new Map<string, [acp.SessionUpdate, Cursor][]>();
  /** Sessions with a failed write: later updates would leave a hole. */
  private readonly failed = new Set<string>();

  private open() {
    this.db ??= new Promise((resolve) => {
      if (typeof indexedDB === 'undefined') return resolve(undefined);
      // The first version kept some transcripts with holes.
      indexedDB.deleteDatabase('rho-history');
      const r = indexedDB.open('rho-history-2', 1);
      r.onupgradeneeded = () => {
        r.result.createObjectStore('entries', { keyPath: ['key', 'entry'] });
        r.result.createObjectStore('sessions', { keyPath: 'key' });
      };
      r.onsuccess = () => resolve(r.result);
      r.onerror = () => resolve(undefined);
    });
    return this.db;
  }

  /** Runs `f` after the session's earlier calls; undefined without IndexedDB or on errors. */
  private queue<T>(key: string, f: (db: IDBDatabase) => Promise<T>): Promise<T | undefined> {
    const next = (this.chains.get(key) ?? Promise.resolve())
      .then(() => this.open())
      .then((db) => (db ? f(db) : undefined))
      .catch((e: unknown) => {
        console.warn('rho history', e);
        return undefined;
      });
    this.chains.set(key, next);
    return next;
  }

  /** Keeps an update rho sent with a cursor. */
  record(key: string, update: acp.SessionUpdate, cursor: Cursor) {
    const pending = this.pending.get(key);
    if (pending) {
      pending.push([update, cursor]);
      return;
    }
    this.pending.set(key, [[update, cursor]]);
    setTimeout(() => this.flush(key), WRITE_MS);
  }

  /** Writes the updates that wait. */
  private flush(key: string) {
    const updates = this.pending.get(key);
    this.pending.delete(key);
    if (!updates) return;
    void this.queue(key, async (db) => {
      if (this.failed.has(key)) return;
      try {
        await this.write(db, key, updates);
      } catch (e) {
        this.failed.add(key);
        throw e;
      }
    });
  }

  private async write(db: IDBDatabase, key: string, updates: [acp.SessionUpdate, Cursor][]) {
    const t = db.transaction(['entries', 'sessions'], 'readwrite');
    const entries = t.objectStore('entries');
    const sessions = t.objectStore('sessions');
    let at = (await done<Meta | undefined>(sessions.get(key)))?.cursor;
    let last: Stored | undefined = at && (await done(entries.get([key, at.entry])));
    let changed = false;
    for (const [update, cursor] of updates) {
      const next = extend(key, at, last, update, cursor);
      if (!next) continue;
      // Another transcript: rho sent everything again.
      if (at && at.transcript !== cursor.transcript) entries.delete(all(key));
      else if (last && last.entry !== next.entry) entries.put(last);
      changed = true;
      at = cursor;
      last = next;
    }
    if (changed && at) {
      entries.put(last);
      if (at.start) entries.delete(IDBKeyRange.bound([key, 0], [key, at.start], false, true));
      sessions.put({ key, cursor: at } satisfies Meta);
    }
    await committed(t);
  }

  /** rho sends everything again: what is kept goes. */
  clear(key: string) {
    this.pending.delete(key);
    void this.queue(key, async (db) => {
      this.failed.delete(key);
      const t = db.transaction(['entries', 'sessions'], 'readwrite');
      t.objectStore('entries').delete(all(key));
      t.objectStore('sessions').delete(key);
      await committed(t);
    });
  }

  /** The cursor and the last `limit` entries, after the writes so far. */
  async load(key: string, limit: number): Promise<Loaded> {
    this.flush(key);
    const loaded = await this.queue(key, async (db) => {
      const t = db.transaction(['entries', 'sessions'], 'readonly');
      const meta: Meta | undefined = await done(t.objectStore('sessions').get(key));
      if (!meta) return undefined;
      const found: Stored[] = [];
      await new Promise<void>((resolve, reject) => {
        const r = t.objectStore('entries').openCursor(all(key), 'prev');
        r.onerror = () => reject(r.error);
        r.onsuccess = () => {
          const c = r.result;
          // One more than asked tells whether there are more.
          if (!c || found.length > limit) return resolve();
          found.push(c.value as Stored);
          c.continue();
        };
      });
      const more = found.length > limit;
      const entries = found
        .slice(0, limit)
        .reverse()
        .map((s) => s.update);
      return { cursor: meta.cursor, entries, more };
    });
    return loaded ?? { entries: [], more: false };
  }
}
