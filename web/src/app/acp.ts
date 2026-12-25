import {
  computed,
  DestroyRef,
  effect,
  inject,
  Injectable,
  Injector,
  signal,
  untracked,
  WritableSignal,
} from '@angular/core';
import { Router } from '@angular/router';
import * as acp from '@agentclientprotocol/sdk';
import { MatSnackBar, MatSnackBarRef, TextOnlySnackBar } from '@angular/material/snack-bar';
import { createWebSocketStream } from '@agentclientprotocol/sdk/experimental/ws-client';
import { Server, Settings } from './settings';
import { rhoMeta, RunningTask, SessionState } from './session/session-state';
import type { Title } from './session/titles';
import { cursorOf, HistoryDb } from './session/history-db';
import type { Image } from './session/lazy-image';
import { listSessions, taskOf } from './sessions/list';
import { mock } from './dev/mock';

/** A session loaded over the current connection; its state follows the updates. */
export interface Opened {
  readonly state: SessionState;
  readonly loading: WritableSignal<boolean>;
  readonly error: WritableSignal<string | undefined>;
  /** Updates that came while loading: the replay, applied in one step once `session/load` answers. */
  readonly replay: acp.SessionNotification[];
}

/** A question from the agent that waits for the user. */
export type Ask =
  | {
      kind: 'permission';
      id: number;
      sessionId: string;
      request: acp.RequestPermissionRequest;
      answer(response: acp.RequestPermissionResponse): void;
    }
  | {
      kind: 'form';
      id: number;
      sessionId: string | undefined;
      request: acp.CreateElicitationRequest;
      answer(response: acp.CreateElicitationResponse): void;
    };

export type PermissionAsk = Extract<Ask, { kind: 'permission' }>;
export type FormAsk = Extract<Ask, { kind: 'form' }>;

type Status = 'offline' | 'connecting' | 'online';

/** Wait after a lost connection before connecting again. */
const LOST_MS = 1000;
/** How long a connection attempt may take. */
const ATTEMPT_MS = 60_000;
/** Time between the starts of two attempts. */
const RETRY_MS = 2000;
/** How long rho may take to answer a check of the connection. */
const CHECK_MS = 5000;
/** Entries shown from the browser's copy on a reload, and how many more each "Show earlier" adds. */
const WINDOW = 50;
/** Tool call images kept in memory; one can have megabytes. */
const IMAGES = 50;

/** An error with the JSON-RPC `data` rho puts the cause in. */
export function errorText(e: unknown) {
  if (e instanceof acp.RequestError && typeof e.data === 'string') return `${e.message}: ${e.data}`;
  // The socket's `error` event rejects the pending requests.
  if (e instanceof Event) return 'Connection lost';
  return e instanceof Error ? e.message : String(e);
}

/**
 * The one ACP connection to the rho daemon. Reconnects on its own; whoever
 * reads `agent()` reloads when it changes.
 */
@Injectable({ providedIn: 'root' })
export class Acp {
  private readonly settings = inject(Settings);
  private readonly snackBar = inject(MatSnackBar);
  private readonly router = inject(Router);

  readonly status = signal<Status>('offline');
  /** Seconds without a connection, 0 while online. */
  private readonly offlineSeconds = signal(0);
  /** For the reconnecting marker, after 10 s. Hidden from screen readers there, as it changes each second. */
  readonly offlineFor = computed(() => {
    const s = this.offlineSeconds();
    return s >= 10 ? ` ${s} s` : '';
  });
  readonly error = signal<string | undefined>(undefined);
  /** The agent of the open connection, undefined until `initialize` is done. */
  readonly agent = signal<acp.ClientContext | undefined>(undefined);
  /** Permission requests and forms waiting for an answer, over all sessions. */
  readonly asks = signal<Ask[]>([]);
  /** Counts the turns that ended in the opened sessions, so lists reload. */
  readonly turnsEnded = signal(0);

  /** Counts the sessions to load again on the same connection, so `session` readers do. */
  private readonly reloads = signal(0);
  /** Sessions loaded over this connection; rho keeps sending their updates. */
  private readonly opened = new Map<string, Opened>();
  /** Sessions of lost connections to the same server; loading one again sends only what it missed. */
  private readonly kept = new Map<string, SessionState>();
  /** Tool call images by their `rho-image:` uri, the latest `IMAGES`. */
  private readonly images = new Map<string, Promise<Image>>();
  /** The transcripts kept in the browser, for reloads (ADR 0074). */
  private readonly history = new HistoryDb();
  /** Updates that came while `earlier` read the kept entries, to apply again. */
  private readonly buffers = new Map<string, acp.SessionNotification[]>();
  /** Entries read from the kept copy, per session; `earlier` reads more. */
  private readonly windows = new Map<string, number>();
  /** Directory and title per session, from `session/list`: `session/load` needs the directory. */
  private readonly infos = new Map<string, acp.SessionInfo>();
  /** Bumped when `infos` changes, so `title` readers update. */
  private readonly infosChanged = signal(0);
  private url?: string;
  private connection?: acp.ClientConnection;
  private timer?: ReturnType<typeof setTimeout>;
  private seq = 0;
  private readonly injector = inject(Injector);

  constructor() {
    effect(() => {
      const server = this.settings.server();
      untracked(() => this.open(server));
    });
    // Phones drop sockets while asleep or without network: connect at once when the page is
    // shown or the network is back, dropping a pending attempt.
    const done = new AbortController();
    inject(DestroyRef).onDestroy(() => done.abort());
    const { signal: aborted } = done;
    const resume = () => {
      if (!this.canConnect()) return;
      if (this.status() === 'online') void this.check();
      else this.open(this.settings.server());
    };
    document.addEventListener('visibilitychange', resume, { signal: aborted });
    const network = signal(navigator.onLine);
    window.addEventListener(
      'online',
      () => {
        network.set(true);
        resume();
      },
      { signal: aborted },
    );
    window.addEventListener('offline', () => network.set(false), { signal: aborted });
    const lost = computed(() => this.status() !== 'online');
    effect((onCleanup) => {
      this.offlineSeconds.set(0);
      if (!lost()) return;
      const tick = setInterval(() => this.offlineSeconds.update((s) => s + 1), 1000);
      onCleanup(() => clearInterval(tick));
    });
    // Only while not connected: browsers report offline wrongly, e.g. on a network switch
    // or a phone that slept, while the socket works.
    let note: MatSnackBarRef<TextOnlySnackBar> | undefined;
    effect(() => {
      const show = !network() && this.status() !== 'online';
      untracked(() => {
        if (show && !note) {
          note = this.snackBar.open('No network');
          note.afterDismissed().subscribe(() => (note = undefined));
        } else if (!show) note?.dismiss();
      });
    });
  }

  /**
   * Hidden pages wait until they are shown. Without network it keeps trying: browsers report
   * offline wrongly, and attempts then fail fast.
   */
  private canConnect() {
    return !document.hidden;
  }

  /**
   * Closes the connection if rho does not answer, so it connects again: a
   * phone that slept or changed networks can hold a dead one for minutes.
   */
  private async check() {
    const conn = this.connection;
    if (!conn) return;
    const timer = setTimeout(() => conn.close(new Error('Connection lost')), CHECK_MS);
    // rho does not know the method; its error is an answer too.
    await conn.agent.request('_rho/ping', {}).catch(() => undefined);
    clearTimeout(timer);
  }

  /** The server does not take the token: the user has to change it, so this does not try again. */
  private refused(why: string) {
    this.status.set('offline');
    this.error.set(why);
    void this.router.navigateByUrl('/login');
  }

  /** Whether rho answers, but not for this token; browsers do not say why a WebSocket failed. */
  private async badToken({ url, token }: Server) {
    const headers = { Authorization: `Bearer ${token}` };
    const signal = AbortSignal.timeout(CHECK_MS);
    const page = url.replace(/^ws/, 'http');
    const res = await fetch(page, { headers, cache: 'no-store', signal }).catch(() => undefined);
    return res?.status === 401;
  }

  /** Only rho's own errors: a lost connection shows as the reconnecting marker. */
  report(e: unknown) {
    if (e instanceof acp.RequestError) this.snackBar.open(errorText(e), 'OK');
  }

  /**
   * The session, loaded with `session/load` the first time it is asked for
   * on this connection. Later calls return the same, kept current; another
   * one after a failed load (`retry`) or when rho moved the session.
   */
  session(agent: acp.ClientContext, sessionId: string): Opened {
    this.reloads();
    const cached = this.opened.get(sessionId);
    if (cached) return cached;
    const kept = this.kept.get(sessionId);
    this.kept.delete(sessionId);
    const opened: Opened = {
      state: kept ?? new SessionState(),
      loading: signal(true),
      error: signal(undefined),
      replay: [],
    };
    this.opened.set(sessionId, opened);
    void this.load(agent, opened, sessionId);
    return opened;
  }

  /** Loads a session again whose load failed. */
  retry() {
    this.reloads.update((n) => n + 1);
  }

  /** All sessions, most recently updated first; their directories and titles are kept. */
  async listSessions(agent: acp.ClientContext) {
    const all = await listSessions(agent);
    for (const s of all) this.remember(s);
    return all;
  }

  /**
   * A session's directory and title, from the list if not known yet. For an earlier task those of
   * its session, without the title: rho sends the task's.
   */
  private async info(
    agent: acp.ClientContext,
    sessionId: string,
  ): Promise<acp.SessionInfo | undefined> {
    const task = taskOf(sessionId);
    if (task) {
      const info = await this.info(agent, task.sessionId);
      return info && { ...info, title: undefined };
    }
    if (!this.infos.has(sessionId)) await this.listSessions(agent).catch(() => undefined);
    return this.infos.get(sessionId);
  }

  /** Keeps a session's directory and title, e.g. of a new session, so loading it needs no list. */
  remember(info: acp.SessionInfo) {
    this.infos.set(info.sessionId, info);
    this.infosChanged.update((n) => n + 1);
  }

  /** A known session's title, e.g. for `@<id>` links; reactive. */
  title(sessionId: string) {
    this.infosChanged();
    return this.infos.get(sessionId)?.title ?? undefined;
  }

  private key(sessionId: string) {
    return `${this.url} ${sessionId}`;
  }

  /** `session/load`, after filling a new state from the browser's copy. */
  private async load(agent: acp.ClientContext, opened: Opened, sessionId: string) {
    const { state } = opened;
    // Awaited even when known: `session` runs inside a `computed`, which must not write signals.
    const info = await this.info(agent, sessionId);
    // Not in the list, e.g. without a message yet: rho knows whether it exists, and where.
    if (info) state.cwd.set(info.cwd);
    if (!state.title()) state.title.set(info?.title ?? undefined);
    // rho reads an earlier task anew each time, so no copy of it is kept.
    // A kept state has a cursor, unless the connection was lost before the copy was read.
    if (state.cursor === undefined && !taskOf(sessionId)) {
      const kept = await this.history.load(this.key(sessionId), WINDOW);
      if (kept.cursor && state.cursor === undefined) {
        state.restore(kept.entries, kept.more);
        state.cursor = kept.cursor;
        this.windows.set(sessionId, WINDOW);
      }
    }
    // rho replays the history as updates before it answers: after `since` if it still has it,
    // else it sends `_meta.rho.reset` and all.
    const since = state.cursor;
    await agent
      .request(acp.methods.agent.session.load, {
        sessionId,
        cwd: info?.cwd ?? '/',
        mcpServers: [],
        ...(since !== undefined && { _meta: { rho: { since } } }),
      })
      .then((res) => opened.state.options.set(res.configOptions ?? []))
      .catch((e: unknown) => {
        // Not kept, so the next visit tries again.
        if (this.opened.get(sessionId) === opened) this.opened.delete(sessionId);
        opened.error.set(errorText(e));
      })
      .finally(() => {
        // One render instead of each update scrolling by.
        for (const n of opened.replay.splice(0)) state.receive(n);
        opened.loading.set(false);
      });
  }

  /** Shows `more` of the entries kept in the browser. */
  async earlier(sessionId: string, more = WINDOW) {
    const opened = this.opened.get(sessionId);
    if (!opened || opened.loading() || this.buffers.has(sessionId)) return;
    const buffer: acp.SessionNotification[] = [];
    this.buffers.set(sessionId, buffer);
    const window = (this.windows.get(sessionId) ?? WINDOW) + more;
    const kept = await this.history.load(this.key(sessionId), window);
    this.buffers.delete(sessionId);
    // Gone meanwhile, or reset: what it shows is newer.
    if (this.opened.get(sessionId) !== opened || !kept.cursor || !opened.state.earlier()) return;
    this.windows.set(sessionId, window);
    opened.state.restore(kept.entries, kept.more);
    for (const n of buffer) opened.state.receive(n);
  }

  /**
   * Sends a prompt; whether rho took it, else the caller keeps the text. rho
   * starts it, or queues it while a turn runs, also when this client is gone.
   * Every client gets the message from rho, this one too. `steer`: into the
   * running turn, the model gets it with the next tool results. `first`: next
   * after the running turn, even if that is stopped.
   */
  async send(sessionId: string, text: string, how: { steer?: true; first?: true } = {}) {
    // These answer the connection that sent them, so they cannot wait in the queue.
    const command = /^\s*\/(cwd:(change|add)|session:join)(\s|$)/.test(text);
    if (command && !this.opened.get(sessionId)?.state.running()) {
      const prompt = [{ type: 'text', text }];
      return this.request(acp.methods.agent.session.prompt, { sessionId, prompt });
    }
    return this.request('_rho/queue', { sessionId, text, ...how });
  }

  /** Removes a queued prompt; one that started already is not an error. */
  async unqueue(sessionId: string, id: number) {
    await this.request('_rho/unqueue', { sessionId, id });
  }

  /**
   * Takes a queued prompt out and steers it into the running turn, in one
   * step in rho, so a prompt that started meanwhile is not sent twice.
   */
  async steerQueued(sessionId: string, id: number) {
    await this.request('_rho/unqueue', { sessionId, id, steer: true });
  }

  /** Stops the turn and starts a queued prompt next, in one step like `steerQueued`. */
  async sendNow(sessionId: string, id: number) {
    await this.request('_rho/unqueue', { sessionId, id, now: true });
  }

  /** The user sees the idle session: it is not unread anymore (ADR 0096). */
  async seen(sessionId: string) {
    await this.agent()
      ?.request('_rho/seen', { sessionId })
      .catch((e: unknown) => this.report(e));
  }

  /** The titles the model set in the session, oldest first (ADR 0098); none if that failed. */
  async titles(sessionId: string): Promise<Title[]> {
    try {
      const r = (await this.agent()?.request('_rho/titles', { sessionId })) as
        { titles: Title[] } | undefined;
      return r?.titles ?? [];
    } catch (e) {
      this.report(e);
      return [];
    }
  }

  /**
   * Forks the part under a title and sends the fork a prompt. Returns the new
   * session, loaded, and whether the prompt was sent; undefined if it could
   * not be made.
   */
  async fork(sessionId: string, seq: number, text: string) {
    const agent = this.agent();
    if (!agent) return undefined;
    try {
      const r = (await agent.request('_rho/fork', { sessionId, seq })) as { sessionId: string };
      const id = r.sessionId;
      const opened = this.session(agent, id);
      await this.until(() => !opened.loading());
      return { id, sent: !opened.error() && (await this.send(id, text)) };
    } catch (e) {
      this.report(e);
      return undefined;
    }
  }

  /** Forgets an earlier task (ADR 0099), here and in rho. */
  closeTask(id: string) {
    // Still loading: the updates on their way would mix with those of the next load.
    if (this.opened.get(id)?.loading()) return;
    this.kept.delete(id);
    if (!this.opened.delete(id)) return;
    this.agent()
      ?.request(acp.methods.agent.session.close, { sessionId: id })
      .catch(() => undefined);
  }

  /** The session's background tasks with their last output line; none if that failed. */
  async tasks(sessionId: string): Promise<RunningTask[]> {
    try {
      const r = (await this.agent()?.request('_rho/tasks', { sessionId })) as
        { tasks: RunningTask[] } | undefined;
      return r?.tasks ?? [];
    } catch (e) {
      this.report(e);
      return [];
    }
  }

  /** Stops a background task; the model gets no message for it. */
  async cancelTask(sessionId: string, id: string) {
    await this.request('_rho/task/cancel', { sessionId, id });
  }

  /**
   * Answers a permission request with its reject option and sends `text`
   * after the turn: review comments that go with "Request changes". Neither
   * if rho did not take the text.
   */
  async rejectWith(ask: PermissionAsk, text: string) {
    if (!(await this.send(ask.sessionId, text, { first: true }))) return false;
    const reject = ask.request.options.find((o) => o.kind.startsWith('reject'));
    ask.answer({
      outcome: reject
        ? { outcome: 'selected', optionId: reject.optionId }
        : { outcome: 'cancelled' },
    });
    return true;
  }

  private until(reached: () => boolean) {
    return new Promise<void>((done) => {
      const ref = effect(
        () => {
          if (!reached()) return;
          ref.destroy();
          done();
        },
        { injector: this.injector },
      );
    });
  }

  /** The data of a tool call image that rho sent as a `rho-image:` uri. */
  image(sessionId: string, uri: string): Promise<Image> {
    let image = this.images.get(uri);
    // The one used last goes to the end.
    this.images.delete(uri);
    if (image) this.images.set(uri, image);
    if (!image) {
      const agent = this.agent();
      if (!agent) return Promise.reject(new Error('Not connected'));
      // The browser's copy shows before rho has the session open for us.
      const opened = this.opened.get(sessionId);
      image = this.until(() => !opened?.loading()).then(
        () => agent.request('_rho/image', { sessionId, uri }) as Promise<Image>,
      );
      // A failed fetch is tried again the next time.
      image.catch(() => this.images.delete(uri));
      this.images.set(uri, image);
      const [oldest] = this.images.keys();
      if (this.images.size > IMAGES) this.images.delete(oldest);
    }
    return image;
  }

  /** Stores a file in rho's cache for a prompt and returns its path; undefined if that failed. */
  async upload(file: File): Promise<string | undefined> {
    const server = this.settings.server();
    if (!server) return undefined;
    try {
      const url = new URL(
        `/upload/${encodeURIComponent(file.name)}`,
        server.url.replace(/^ws/, 'http'),
      );
      const headers = { Authorization: `Bearer ${server.token}` };
      const res = await fetch(url, { method: 'POST', headers, body: file });
      const text = await res.text();
      if (!res.ok) throw new Error(text || res.statusText || `HTTP ${res.status}`);
      return text;
    } catch (e) {
      this.snackBar.open(`${file.name} not uploaded: ${errorText(e)}`, 'OK');
      return undefined;
    }
  }

  /** Whether rho accepted what the user did; an error is shown, also a lost connection. */
  private async request(method: string, params: Record<string, unknown>) {
    try {
      const agent = this.agent();
      if (!agent) throw new Error('Not connected');
      void this.check();
      await agent.request(method, params);
      return true;
    } catch (e) {
      this.snackBar.open(errorText(e), 'OK');
      return false;
    }
  }

  /** Stops the session's turns; rho holds its queue until a turn ends normally. */
  cancel(sessionId: string) {
    this.agent()?.notify(acp.methods.agent.session.cancel, { sessionId });
  }

  private update(params: acp.SessionNotification) {
    const { sessionId } = params;
    const opened = this.opened.get(sessionId);
    if (!opened) return;
    const key = this.key(sessionId);
    const u = params.update;
    if (u.sessionUpdate === 'session_info_update' && rhoMeta(u._meta)?.['reset'] === true) {
      this.history.clear(key);
      this.windows.delete(sessionId);
    }
    // Moved or joined to another by another client: rho does not send us its updates anymore.
    if (u.sessionUpdate === 'session_info_update' && rhoMeta(u._meta)?.['reload'] === true) {
      this.opened.delete(sessionId);
      this.kept.set(sessionId, opened.state);
      this.reloads.update((n) => n + 1);
      return;
    }
    // `/cwd:change` moved the session.
    const cwd = u.sessionUpdate === 'session_info_update' ? rhoMeta(u._meta)?.['cwd'] : undefined;
    if (typeof cwd === 'string') {
      opened.state.cwd.set(cwd);
      const info = this.infos.get(sessionId);
      if (info) this.infos.set(sessionId, { ...info, cwd });
    }
    const cursor = cursorOf(params);
    if (cursor && !taskOf(sessionId)) this.history.record(key, u, cursor);
    this.buffers.get(sessionId)?.push(params);
    if (opened.loading()) {
      opened.replay.push(params);
      return;
    }
    const ran = opened.state.running();
    opened.state.receive(params);
    if (ran && !opened.state.running()) this.turnsEnded.update((n) => n + 1);
  }

  /** No connection: rho forgot what we viewed, the next visit loads again. */
  private disconnected() {
    this.agent.set(undefined);
    this.asks.set([]);
    for (const [id, opened] of this.opened) this.kept.set(id, opened.state);
    this.opened.clear();
  }

  private async open(server: Server | undefined) {
    clearTimeout(this.timer);
    this.connection?.close();
    this.connection = undefined;
    this.disconnected();
    // Another rho has other transcripts.
    if (server?.url !== this.url) {
      this.kept.clear();
      this.infos.clear();
    }
    this.url = server?.url;
    if (!server) {
      this.status.set('offline');
      return;
    }
    this.status.set('connecting');
    const started = Date.now();

    let stream: acp.Stream;
    try {
      stream =
        mock?.url === server.url
          ? mock.connect()
          : createWebSocketStream(server.url, {
              // Browsers cannot set headers, rho takes the token as a subprotocol.
              protocols: ['acp.v1', `bearer.${server.token}`],
            });
    } catch (e) {
      // The address is not one, or the token has characters a subprotocol cannot have.
      return this.refused(errorText(e));
    }
    const conn = acp
      .client({ name: 'rho-web' })
      .onNotification(acp.methods.client.session.update, ({ params }) => this.update(params))
      .onRequest(acp.methods.client.session.requestPermission, ({ params, signal }) =>
        this.ask<acp.RequestPermissionResponse>(signal, (id, answer) => ({
          kind: 'permission',
          id,
          sessionId: params.sessionId,
          request: params,
          answer,
        })),
      )
      .onRequest(acp.methods.client.elicitation.create, ({ params, signal }) =>
        this.ask<acp.CreateElicitationResponse>(signal, (id, answer) => ({
          kind: 'form',
          id,
          sessionId: 'sessionId' in params ? (params.sessionId as string) : undefined,
          request: params,
          answer,
        })),
      )
      .connect(stream);
    this.connection = conn;
    const timeout = setTimeout(() => conn.close(new Error('Timed out')), ATTEMPT_MS);

    conn.closed
      .catch(() => undefined)
      .then(async () => {
        clearTimeout(timeout);
        if (this.connection !== conn) return;
        const lost = this.status() === 'online';
        this.connection = undefined;
        this.disconnected();
        this.status.set('offline');
        this.error.set(`Cannot reach ${server.url}`);
        if (!lost && (await this.badToken(server))) {
          if (this.settings.server() === server && this.status() === 'offline')
            this.refused('rho does not accept the token');
          return;
        }
        // Opened again meanwhile, e.g. when the page was shown.
        if (this.status() !== 'offline' || this.settings.server() !== server) return;
        // Attempts start RETRY_MS apart.
        const delay = lost ? LOST_MS : started + RETRY_MS - Date.now();
        if (this.canConnect())
          this.timer = setTimeout(() => this.open(this.settings.server()), delay);
      });

    try {
      await conn.agent.request(acp.methods.agent.initialize, {
        protocolVersion: acp.PROTOCOL_VERSION,
        // `terminal_output`: Bash output streams in as Zed's terminal `_meta`.
        // `rho.imageRefs`: tool call images come as `rho-image:` uris, see `image`.
        clientCapabilities: {
          elicitation: { form: {} },
          _meta: { terminal_output: true, rho: { imageRefs: true } },
        },
        clientInfo: { name: 'rho-web', version: '0.1.0' },
      });
    } catch (e) {
      if (this.connection === conn) conn.close(e);
      return;
    }
    if (this.connection !== conn) return;
    clearTimeout(timeout);
    this.error.set(undefined);
    this.status.set('online');
    this.agent.set(conn.agent);
  }

  /** Queues a question until the user answers it or the agent withdraws it. */
  private ask<R>(
    signal: AbortSignal,
    make: (id: number, answer: (r: R) => void) => Ask,
  ): Promise<R> {
    return new Promise<R>((resolve, reject) => {
      const id = ++this.seq;
      const remove = () => this.asks.update((asks) => asks.filter((a) => a.id !== id));
      // `$/cancel_request`: another client answered first.
      signal.addEventListener(
        'abort',
        () => {
          remove();
          reject(signal.reason);
        },
        { once: true },
      );
      const ask = make(id, (response) => {
        remove();
        resolve(response);
      });
      this.asks.update((asks) => [...asks, ask]);
    });
  }
}
