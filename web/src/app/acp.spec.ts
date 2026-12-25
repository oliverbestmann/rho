import { computed } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import * as acp from '@agentclientprotocol/sdk';
import { Acp, errorText } from './acp';
import { Settings } from './settings';
import { HistoryDb } from './session/history-db';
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

  it('fails for a session rho does not list', async () => {
    const request = vi.fn().mockResolvedValue({ sessions: [] });
    const agent = { request } as unknown as acp.ClientContext;
    const a = TestBed.inject(Acp);
    TestBed.tick(); // the connecting effect, which starts with an empty cache

    const opened = a.session(agent, 's');
    await vi.waitFor(() => expect(opened.error()).toBe('Unknown session'));
    expect(opened.loading()).toBe(false);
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

  constructor() {
    super();
    FakeSocket.all.push(this);
  }

  send(data: string) {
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

  beforeEach(async () => {
    vi.useFakeTimers({
      toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date'],
    });
    vi.stubGlobal('WebSocket', FakeSocket);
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
  /** An Acp with a loaded session `s`; prompts never end. */
  async function setup() {
    const request = vi.fn((method: string) =>
      method === acp.methods.agent.session.prompt
        ? new Promise(() => {})
        : Promise.resolve({ configOptions: [] }),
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

  it('shows a prompt but not a known command', async () => {
    const { a, opened } = await setup();
    opened.state.commands.set([{ name: 'usage', description: '' }]);
    void a.prompt('s', '/usage');
    void a.prompt('s', '/other x');
    void a.prompt('s', 'hi /usage');
    const users = opened.state.entries().filter((e) => e.kind === 'user');
    expect(users.map((e) => (e.kind === 'user' ? e.text() : ''))).toEqual([
      '/other x',
      'hi /usage',
    ]);
  });

  it('shows the image that rho adds to a sent prompt with its text', async () => {
    const { a, opened } = await setup();
    void a.prompt('s', 'look');
    const image = { type: 'image' as const, mimeType: 'image/png', data: 'AA' };
    opened.state.apply({ sessionUpdate: 'user_message_chunk', content: image });
    const user = opened.state.entries().at(-1)!;
    expect(user.kind === 'user' && user.text()).toMatch(/^look\s+!\[image\]\(data:image/);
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

  it('keeps the echo of its own prompt as the prompt', async () => {
    const { a, opened } = await setup();
    const inner = a as unknown as {
      history: HistoryDb;
      update(n: acp.SessionNotification): void;
    };
    const record = vi.spyOn(inner.history, 'record');
    void a.prompt('s', 'hi');
    const cursor = { transcript: 't', entry: 4, len: 0 };
    const echo = { sessionUpdate: 'session_info_update' } as const;
    inner.update({ sessionId: 's', update: echo, _meta: { rho: { cursor } } });
    const prompt = { sessionUpdate: 'user_message_chunk', content: { type: 'text', text: 'hi' } };
    expect(record).toHaveBeenLastCalledWith(expect.any(String), prompt, cursor);
    // Once per block: a later empty update stays as it is.
    inner.update({ sessionId: 's', update: echo, _meta: { rho: { cursor } } });
    expect(record).toHaveBeenLastCalledWith(expect.any(String), echo, cursor);
    expect(opened.state.entries().filter((e) => e.kind === 'user')).toHaveLength(1);
  });

  it('queues and unqueues in rho', async () => {
    const { a, request } = await setup();
    expect(await a.enqueue('s', 'two')).toBe(true);
    request.mockRejectedValueOnce(new Error('refused'));
    expect(await a.enqueue('s', '/cwd:change /x')).toBe(false);
    await a.unqueue('s', 7);
    expect(request).toHaveBeenCalledWith('_rho/queue', { sessionId: 's', text: 'two' });
    expect(request).toHaveBeenCalledWith('_rho/unqueue', { sessionId: 's', id: 7 });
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

  it('steers a queued prompt with one request', async () => {
    const { a, request } = await setup();
    await a.steerQueued('s', 7);
    expect(request).toHaveBeenCalledWith('_rho/unqueue', { sessionId: 's', id: 7, steer: true });
  });

  it('sends a queued prompt now: unqueue, stop, prompt once the turn ended', async () => {
    const { a, request, opened } = await setup();
    opened.state.running.set(true);
    const sent = a.sendNow('s', 7, 'two');
    await vi.waitFor(() =>
      expect(a.agent()!.notify).toHaveBeenCalledWith(acp.methods.agent.session.cancel, {
        sessionId: 's',
      }),
    );
    expect(request).toHaveBeenCalledWith('_rho/unqueue', { sessionId: 's', id: 7 });
    TestBed.tick();
    expect(request).not.toHaveBeenCalledWith(acp.methods.agent.session.prompt, expect.anything());

    opened.state.running.set(false);
    TestBed.tick();
    await vi.waitFor(() =>
      expect(request).toHaveBeenCalledWith(acp.methods.agent.session.prompt, {
        sessionId: 's',
        prompt: [{ type: 'text', text: 'two' }],
      }),
    );
    void sent;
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
    expect(params(prompt)).toEqual([{ sessionId: 'f', prompt: [{ type: 'text', text: 'go on' }] }]);
  });

  it('sends nothing if the fork was not made', async () => {
    const { params, fork } = await setup({ '_rho/fork': () => Promise.reject(new Error('no')) });
    expect(await fork()).toBeUndefined();
    expect(params(prompt)).toEqual([]);
  });
});
