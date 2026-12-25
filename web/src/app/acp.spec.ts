import { computed } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import * as acp from '@agentclientprotocol/sdk';
import { Router } from '@angular/router';
import { Acp, errorText, PermissionAsk } from './acp';
import { Settings } from './settings';
import { MatSnackBar } from '@angular/material/snack-bar';

describe('Acp.session', () => {
  it('loads a session once and keeps it', async () => {
    const request = vi.fn().mockResolvedValue({ configOptions: [] });
    const agent = { request } as unknown as acp.ClientContext;
    const a = TestBed.inject(Acp);
    TestBed.tick(); // the connecting effect, which starts with an empty cache
    a.remember({ sessionId: 's', cwd: '/x' });

    // The view opens it inside a `computed`, where writing signals throws.
    const first = computed(() => a.session(agent, 's'))();
    expect(first.loading()).toBe(true);
    await vi.waitFor(() => expect(first.loading()).toBe(false));
    expect(a.session(agent, 's')).toBe(first);
    expect(request).toHaveBeenCalledTimes(1);
  });

  it('applies the replay in one step when session/load answers', async () => {
    let answer!: (r: unknown) => void;
    const request = vi.fn(() => new Promise((done) => (answer = done)));
    const agent = { request } as unknown as acp.ClientContext;
    const a = TestBed.inject(Acp);
    TestBed.tick(); // the connecting effect, which starts with an empty cache
    a.remember({ sessionId: 's', cwd: '/x' });
    const inner = a as unknown as { update(n: acp.SessionNotification): void };

    const opened = a.session(agent, 's');
    await vi.waitFor(() => expect(request).toHaveBeenCalled());
    for (const text of ['a', 'b']) {
      const content = { type: 'text', text } as const;
      inner.update({ sessionId: 's', update: { sessionUpdate: 'user_message_chunk', content } });
    }
    expect(opened.state.entries()).toHaveLength(0);
    answer({ configOptions: [] });
    await vi.waitFor(() => expect(opened.loading()).toBe(false));
    const entry = opened.state.entries()[0];
    expect(entry.kind === 'user' && entry.text()).toBe('ab');
  });

  it('loads again after a failed load', async () => {
    const request = vi.fn().mockRejectedValue(new Error('gone'));
    const agent = { request } as unknown as acp.ClientContext;
    const a = TestBed.inject(Acp);
    TestBed.tick(); // the connecting effect, which starts with an empty cache
    a.remember({ sessionId: 's', cwd: '/x' });

    const first = a.session(agent, 's');
    await vi.waitFor(() => expect(first.error()).toBe('gone'));
    expect(a.session(agent, 's')).not.toBe(first);
  });
});

describe('Acp session lookup', () => {
  it('gets the directory and title from session/list', async () => {
    const request = vi.fn((method: string) =>
      Promise.resolve(
        method === acp.methods.agent.session.list
          ? { sessions: [{ sessionId: 's', cwd: '/y', title: 'Listed' }] }
          : { configOptions: [] },
      ),
    );
    const agent = { request } as unknown as acp.ClientContext;
    const a = TestBed.inject(Acp);
    TestBed.tick(); // the connecting effect, which starts with an empty cache

    const opened = a.session(agent, 's');
    await vi.waitFor(() => expect(opened.loading()).toBe(false));
    expect(opened.state.cwd()).toBe('/y');
    expect(opened.state.title()).toBe('Listed');
    expect(request).toHaveBeenLastCalledWith(acp.methods.agent.session.load, {
      sessionId: 's',
      cwd: '/y',
      mcpServers: [],
    });
  });

  it('asks rho for a session that is not in the list', async () => {
    const request = vi.fn(async (method: string) => {
      if (method === acp.methods.agent.session.load) throw new Error('no such session');
      return { sessions: [] };
    });
    const agent = { request } as unknown as acp.ClientContext;
    const a = TestBed.inject(Acp);
    TestBed.tick(); // the connecting effect, which starts with an empty cache

    const opened = a.session(agent, 's');
    await vi.waitFor(() => expect(opened.error()).toBe('no such session'));
    expect(opened.loading()).toBe(false);
  });

  it('loads again when another client moved the session', async () => {
    const request = vi.fn().mockResolvedValue({ configOptions: [] });
    const agent = { request } as unknown as acp.ClientContext;
    const a = TestBed.inject(Acp);
    TestBed.tick(); // the connecting effect, which starts with an empty cache
    a.remember({ sessionId: 's', cwd: '/x' });
    const opened = computed(() => a.session(agent, 's'));
    const first = opened();
    await vi.waitFor(() => expect(first.loading()).toBe(false));
    const reload = { sessionUpdate: 'session_info_update', _meta: { rho: { reload: true } } };
    (a as unknown as { update(n: unknown): void }).update({ sessionId: 's', update: reload });
    expect(opened()).not.toBe(first);
    expect(opened().state).toBe(first.state);
    await vi.waitFor(() => expect(opened().loading()).toBe(false));
    expect(request).toHaveBeenCalledTimes(2);
  });
});

describe('Acp reconnects', () => {
  it('loads a kept session again from its cursor', async () => {
    const request = vi.fn().mockResolvedValue({ configOptions: [] });
    const agent = { request } as unknown as acp.ClientContext;
    const a = TestBed.inject(Acp);
    TestBed.tick(); // the connecting effect, which starts with an empty cache
    a.remember({ sessionId: 's', cwd: '/x' });

    const first = a.session(agent, 's');
    await vi.waitFor(() => expect(first.loading()).toBe(false));
    first.state.cursor = { transcript: 't', entry: 3, len: 0 };
    (a as unknown as { disconnected(): void }).disconnected();

    const again = a.session(agent, 's');
    expect(again).not.toBe(first);
    expect(again.state).toBe(first.state);
    await vi.waitFor(() => expect(again.loading()).toBe(false));
    expect(request).toHaveBeenLastCalledWith(acp.methods.agent.session.load, {
      sessionId: 's',
      cwd: '/x',
      mcpServers: [],
      _meta: { rho: { since: { transcript: 't', entry: 3, len: 0 } } },
    });
  });
});

/** A socket to rho; answers `initialize` if `answering` was set when it was made, else never opens. */
class FakeSocket extends EventTarget {
  static all: FakeSocket[] = [];
  static answering = true;
  readyState = FakeSocket.answering ? 1 : 0;
  closed = false;
  /** The network is gone, but nobody told the browser. */
  dead = false;

  constructor() {
    super();
    FakeSocket.all.push(this);
  }

  send(data: string) {
    if (this.dead) return;
    const { id } = JSON.parse(data) as { id: number };
    const result = { protocolVersion: acp.PROTOCOL_VERSION, agentCapabilities: {} };
    queueMicrotask(() =>
      this.dispatchEvent(
        new MessageEvent('message', { data: JSON.stringify({ jsonrpc: '2.0', id, result }) }),
      ),
    );
  }

  close() {
    if (this.closed) return;
    this.closed = true;
    this.readyState = 3;
    this.dispatchEvent(new Event('close'));
  }
}

describe('Acp reconnect policy', () => {
  let hidden = false;
  let online = true;
  let a: Acp;
  let fetched: ReturnType<typeof vi.fn>;

  beforeEach(async () => {
    vi.useFakeTimers({
      toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date'],
    });
    vi.stubGlobal('WebSocket', FakeSocket);
    fetched = vi.fn().mockRejectedValue(new TypeError('Failed to fetch'));
    vi.stubGlobal('fetch', fetched);
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => hidden });
    Object.defineProperty(navigator, 'onLine', { configurable: true, get: () => online });
    hidden = false;
    online = true;
    FakeSocket.all = [];
    FakeSocket.answering = true;
    TestBed.inject(Settings).server.set({ url: 'ws://rho', token: 't' });
    a = TestBed.inject(Acp);
    TestBed.tick();
    await vi.waitFor(() => expect(a.status()).toBe('online'));
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    delete (document as { hidden?: boolean }).hidden;
    delete (navigator as { onLine?: boolean }).onLine;
  });

  function setHidden(value: boolean) {
    hidden = value;
    document.dispatchEvent(new Event('visibilitychange'));
  }

  it('waits 1 s after a loss, then tries every 2 s with a 60 s timeout', async () => {
    FakeSocket.answering = false;
    FakeSocket.all[0].close();
    await vi.advanceTimersByTimeAsync(999);
    expect(a.status()).toBe('offline');
    expect(FakeSocket.all).toHaveLength(1);

    await vi.advanceTimersByTimeAsync(1);
    expect(FakeSocket.all).toHaveLength(2);
    expect(a.status()).toBe('connecting');

    await vi.advanceTimersByTimeAsync(59_999);
    expect(FakeSocket.all[1].closed).toBe(false);
    await vi.advanceTimersByTimeAsync(1);
    expect(FakeSocket.all[1].closed).toBe(true);
    // The next attempt is due at once, after the close settled.
    await vi.advanceTimersByTimeAsync(1);
    expect(FakeSocket.all).toHaveLength(3);

    // A quick failure still waits for the 2 s.
    FakeSocket.all[2].close();
    await vi.advanceTimersByTimeAsync(1999);
    expect(FakeSocket.all).toHaveLength(3);
    FakeSocket.answering = true;
    await vi.advanceTimersByTimeAsync(1);
    expect(FakeSocket.all).toHaveLength(4);
    await vi.waitFor(() => expect(a.status()).toBe('online'));
  });

  it('checks an open connection when shown and leaves a dead one', async () => {
    const [socket] = FakeSocket.all;
    setHidden(true);
    setHidden(false);
    await vi.advanceTimersByTimeAsync(6000);
    expect(socket.closed).toBe(false);

    socket.dead = true;
    setHidden(true);
    setHidden(false);
    await vi.advanceTimersByTimeAsync(4999);
    expect(socket.closed).toBe(false);
    await vi.advanceTimersByTimeAsync(1001);
    expect(socket.closed).toBe(true);
    expect(FakeSocket.all).toHaveLength(2);
    await vi.waitFor(() => expect(a.status()).toBe('online'));
  });

  it('asks for the token again if rho refuses it, and stops trying', async () => {
    const navigate = vi.spyOn(TestBed.inject(Router), 'navigateByUrl').mockResolvedValue(true);
    FakeSocket.answering = false;
    FakeSocket.all[0].close();
    await vi.advanceTimersByTimeAsync(1000);
    fetched.mockResolvedValue({ status: 401 });
    FakeSocket.all[1].close();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(FakeSocket.all).toHaveLength(2);
    expect(a.error()).toBe('rho does not accept the token');
    expect(navigate).toHaveBeenCalledWith('/login');
  });

  it('waits while hidden and connects at once when visible', async () => {
    setHidden(true);
    FakeSocket.answering = false;
    FakeSocket.all[0].close();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(FakeSocket.all).toHaveLength(1);

    setHidden(false);
    expect(FakeSocket.all).toHaveLength(2);

    // Back again during an attempt: that one is dropped for a new one.
    FakeSocket.answering = true;
    setHidden(true);
    setHidden(false);
    expect(FakeSocket.all[1].closed).toBe(true);
    expect(FakeSocket.all).toHaveLength(3);
    await vi.waitFor(() => expect(a.status()).toBe('online'));
  });

  it('keeps trying without network and connects at once when it is back', async () => {
    online = false;
    window.dispatchEvent(new Event('offline'));
    FakeSocket.answering = false;
    FakeSocket.all[0].close();
    await vi.advanceTimersByTimeAsync(1000);
    // The browser may be wrong about the network.
    expect(FakeSocket.all).toHaveLength(2);

    FakeSocket.answering = true;
    online = true;
    window.dispatchEvent(new Event('online'));
    expect(FakeSocket.all[1].closed).toBe(true);
    expect(FakeSocket.all).toHaveLength(3);
    await vi.waitFor(() => expect(a.status()).toBe('online'));
  });

  it('shows the seconds without a connection after 10 s', async () => {
    FakeSocket.answering = false;
    FakeSocket.all[0].close();
    await vi.advanceTimersByTimeAsync(0);
    TestBed.tick();
    await vi.advanceTimersByTimeAsync(9999);
    expect(a.reconnectText()).toBe('Reconnecting…');
    await vi.advanceTimersByTimeAsync(1);
    expect(a.reconnectText()).toBe('Reconnecting… 10 s');

    FakeSocket.answering = true;
    FakeSocket.all.at(-1)!.close();
    await vi.advanceTimersByTimeAsync(2000);
    await vi.waitFor(() => expect(a.status()).toBe('online'));
    TestBed.tick();
    expect(a.reconnectText()).toBe('Reconnecting…');
  });

  it('says "No network" only while not connected', async () => {
    const open = vi.spyOn(TestBed.inject(MatSnackBar), 'open');
    online = false;
    window.dispatchEvent(new Event('offline'));
    TestBed.tick();
    // The socket still works: the browser is wrong.
    expect(open).not.toHaveBeenCalled();

    FakeSocket.all[0].close();
    await vi.advanceTimersByTimeAsync(0);
    TestBed.tick();
    expect(open).toHaveBeenCalledWith('No network');
  });

  it('shows rho errors but not a lost connection', () => {
    const open = vi.spyOn(TestBed.inject(MatSnackBar), 'open');
    a.report(new Error('ACP connection closed'));
    a.report(new Event('error'));
    expect(open).not.toHaveBeenCalled();
    a.report(new acp.RequestError(-32603, 'Internal error', 'boom'));
    expect(open).toHaveBeenCalledWith('Internal error: boom', 'OK');
  });
});

describe('Acp prompts', () => {
  /** An Acp with a loaded session `s`. */
  async function setup() {
    const request = vi.fn((_method: string, _params?: unknown) =>
      Promise.resolve<unknown>({ configOptions: [] }),
    );
    const agent = { request, notify: vi.fn() } as unknown as acp.ClientContext;
    const a = TestBed.inject(Acp);
    TestBed.tick(); // the connecting effect, which starts with an empty cache
    a.remember({ sessionId: 's', cwd: '/x' });
    a.agent.set(agent);
    const opened = a.session(agent, 's');
    await vi.waitFor(() => expect(opened.loading()).toBe(false));
    return { a, request, opened };
  }

  it('sends through the queue of rho and says whether rho took it', async () => {
    const { a, request, opened } = await setup();
    const open = vi.spyOn(TestBed.inject(MatSnackBar), 'open');
    expect(await a.send('s', 'two')).toBe(true);
    expect(request).toHaveBeenLastCalledWith('_rho/queue', { sessionId: 's', text: 'two' });
    await a.send('s', 'three', { steer: true });
    const steered = { sessionId: 's', text: 'three', steer: true };
    expect(request).toHaveBeenLastCalledWith('_rho/queue', steered);
    // rho answers it on this connection, so it cannot wait in the queue.
    await a.send('s', '/cwd:change /x');
    expect(request).toHaveBeenLastCalledWith(acp.methods.agent.session.prompt, {
      sessionId: 's',
      prompt: [{ type: 'text', text: '/cwd:change /x' }],
    });
    // Shown when rho sends it, as to every client.
    expect(opened.state.entries()).toEqual([]);

    expect(open).not.toHaveBeenCalled();
    request.mockRejectedValueOnce(new Event('error'));
    expect(await a.send('s', 'four')).toBe(false);
    expect(open).toHaveBeenLastCalledWith('Connection lost', 'OK');
    a.agent.set(undefined);
    expect(await a.send('s', 'five')).toBe(false);
    expect(open).toHaveBeenLastCalledWith('Not connected', 'OK');
  });

  it('rejects with comments only if rho took them, and before the turn ends', async () => {
    const { a, request } = await setup();
    const answer = vi.fn();
    const options = [{ optionId: 'no', kind: 'reject_once', name: 'No' }];
    const ask = { sessionId: 's', request: { options }, answer } as unknown as PermissionAsk;
    request.mockRejectedValueOnce(new Event('error'));
    expect(await a.rejectWith(ask, 'fix it')).toBe(false);
    expect(answer).not.toHaveBeenCalled();
    expect(await a.rejectWith(ask, 'fix it')).toBe(true);
    const params = { sessionId: 's', text: 'fix it', first: true };
    expect(request).toHaveBeenLastCalledWith('_rho/queue', params);
    expect(answer).toHaveBeenCalledWith({ outcome: { outcome: 'selected', optionId: 'no' } });
  });

  it('asks for an image once rho has the session open', async () => {
    const { a, request, opened } = await setup();
    opened.loading.set(true);
    const image = a.image('s', 'rho-image:1');
    TestBed.tick();
    expect(request).not.toHaveBeenCalledWith('_rho/image', expect.anything());
    opened.loading.set(false);
    TestBed.tick();
    await image;
    expect(request).toHaveBeenLastCalledWith('_rho/image', {
      sessionId: 's',
      uri: 'rho-image:1',
    });
  });

  it('uploads a file and returns its path', async () => {
    const { a } = await setup();
    TestBed.inject(Settings).server.set({ url: 'ws://rho/', token: 't' });
    const fetch = vi.spyOn(globalThis, 'fetch').mockResolvedValueOnce(new Response('/up/a b'));
    const file = new File(['x'], 'a b/ü.txt');
    expect(await a.upload(file)).toBe('/up/a b');
    const [url, init] = fetch.mock.calls[0];
    expect(String(url)).toBe('http://rho/upload/a%20b%2F%C3%BC.txt');
    expect(init).toEqual({ method: 'POST', headers: { Authorization: 'Bearer t' }, body: file });
    fetch.mockResolvedValueOnce(new Response('disk full', { status: 500 }));
    expect(await a.upload(file)).toBeUndefined();
    fetch.mockRestore();
  });

  it('follows a session that moved to another directory', async () => {
    const { a, opened } = await setup();
    const inner = a as unknown as {
      infos: Map<string, acp.SessionInfo>;
      update(n: acp.SessionNotification): void;
    };
    const moved = { sessionUpdate: 'session_info_update', _meta: { rho: { cwd: '/y' } } } as const;
    inner.update({ sessionId: 's', update: moved });
    expect(opened.state.cwd()).toBe('/y');
    expect(inner.infos.get('s')?.cwd).toBe('/y');
  });

  it('counts ended turns', async () => {
    const { a } = await setup();
    const update = (running: boolean) =>
      (a as unknown as { update(n: acp.SessionNotification): void }).update({
        sessionId: 's',
        update: { sessionUpdate: 'session_info_update', _meta: { rho: { running } } },
      });
    update(false); // was idle
    update(true);
    expect(a.turnsEnded()).toBe(0);
    update(false);
    expect(a.turnsEnded()).toBe(1);
  });

  it('steers a queued prompt or sends it now with one request', async () => {
    const { a, request } = await setup();
    await a.steerQueued('s', 7);
    expect(request).toHaveBeenLastCalledWith('_rho/unqueue', {
      sessionId: 's',
      id: 7,
      steer: true,
    });
    await a.sendNow('s', 7);
    expect(request).toHaveBeenLastCalledWith('_rho/unqueue', { sessionId: 's', id: 7, now: true });
  });
});

describe('errorText', () => {
  it('names a socket error event instead of [object Event]', () => {
    expect(errorText(new Event('error'))).toBe('Connection lost');
  });
});

describe('Acp earlier tasks', () => {
  const { load, list, prompt, close } = acp.methods.agent.session;

  async function setup(answers: Record<string, () => unknown> = {}) {
    const sessions = ['s', 'f'].map((sessionId) => ({ sessionId, cwd: '/y', title: 'Now' }));
    const request = vi.fn(async (method: string, _params?: unknown) => {
      if (answers[method]) return answers[method]();
      if (method === '_rho/fork') return { sessionId: 'f' };
      return method === list ? { sessions } : { stopReason: 'end_turn' };
    });
    const a = TestBed.inject(Acp);
    TestBed.tick(); // the connecting effect, which starts with an empty cache
    const agent = { request } as unknown as acp.ClientContext;
    a.agent.set(agent);
    const opened = a.session(agent, 's~3');
    await vi.waitFor(() => expect(opened.loading()).toBe(false));
    const params = (method: string) =>
      request.mock.calls.filter((c) => c[0] === method).map((c) => c[1]);
    // `fork` waits with an effect.
    const fork = async () => {
      const done = a.fork('s', 3, 'go on');
      const tick = setInterval(() => TestBed.tick(), 5);
      return done.finally(() => clearInterval(tick));
    };
    return { a, opened, params, fork };
  }

  it('opens one with the directory of its session and forgets it when closed', async () => {
    const { a, opened, params } = await setup();
    expect(opened.state.cwd()).toBe('/y');
    expect(opened.state.title()).toBeUndefined();
    expect(params(load)).toEqual([{ sessionId: 's~3', cwd: '/y', mcpServers: [] }]);
    a.closeTask('s~3');
    expect(params(close)).toEqual([{ sessionId: 's~3' }]);
    expect(a.session(a.agent()!, 's~3')).not.toBe(opened);
  });

  it('sends the first prompt to a fork once that is loaded', async () => {
    const { params, fork } = await setup();
    expect(await fork()).toEqual({ id: 'f', sent: true });
    expect(params('_rho/fork')).toEqual([{ sessionId: 's', seq: 3 }]);
    expect(params('_rho/queue')).toEqual([{ sessionId: 'f', text: 'go on' }]);
  });

  it('sends nothing if the fork was not made', async () => {
    const { params, fork } = await setup({ '_rho/fork': () => Promise.reject(new Error('no')) });
    expect(await fork()).toBeUndefined();
    expect(params(prompt)).toEqual([]);
  });
});
