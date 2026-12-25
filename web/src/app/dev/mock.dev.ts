import type * as acp from '@agentclientprotocol/sdk';
import { taskOf } from '../sessions/list';
import type { RunningTask } from '../session/session-state';
import type { Title } from '../session/titles';
import { configOptions, Scene, scenes, Script, Step, turnFor } from './scenes';

/**
 * An in-memory rho for development (ADR 0093): it speaks ACP with rho's
 * `_meta.rho` fields over a `Stream`, plays scripted turns with delays and
 * asks plan approvals and questions. All tabs of a page share one world.
 */
// Not typed with `Mock`: this file replaces `./mock`, so it cannot import it.
export const mock: { url: string; connect(): acp.Stream } = {
  url: 'mock:',
  connect: () => new Connection(world()).stream,
};

type Message = acp.AnyMessage;
type Json = Record<string, unknown>;

interface Session {
  info: acp.SessionInfo;
  options: acp.SessionConfigOption[];
  updates: acp.SessionUpdate[];
  running: boolean;
  queue: { id: number; text: string; first?: boolean }[];
  /** Background tasks with their last output line, which rho only sends on `_rho/tasks`. */
  tasks: RunningTask[];
  /** Prompts steered into the running turn, shown at its next step. */
  steered: string[];
  /** Stops the running turn. */
  stop?: AbortController;
  /** The time history steps are dated with; live steps take the real time. */
  clock: number;
  /** A plan approval or question form waiting for an answer. */
  asked?: { method: string; params: Json; answer(result: Json | undefined): void };
}

class World {
  readonly sessions = new Map<string, Session>();
  readonly connections = new Set<Connection>();
  /** The folders under `~`, `/tmp` and their parents. */
  readonly folders = new Set(FOLDERS);
  private seq = 0;

  constructor() {
    for (const scene of scenes()) void this.start(scene);
  }

  /** The scene's history in order, then its live turn. */
  private async start(scene: Scene) {
    const s = this.add(scene.info);
    s.tasks = scene.tasks ?? [];
    for (const turn of scene.history) await this.play(s, turn, false);
    if (scene.live) void this.turn(s, scene.live.prompt, scene.live.script, scene.live.slow);
  }

  add(info: acp.SessionInfo): Session {
    const s: Session = {
      info,
      options: configOptions(),
      updates: [],
      running: false,
      queue: [],
      tasks: [],
      steered: [],
      clock: Date.parse(info.updatedAt ?? '') - 3_600_000 || Date.now(),
    };
    this.sessions.set(info.sessionId, s);
    return s;
  }

  /** The session as `session/list` sends it, with its earlier tasks that have no fork. */
  listed(s: Session): acp.SessionInfo {
    const id = s.info.sessionId;
    const forks = [...this.sessions.values()].filter((f) => rhoOf(f.info)['forkedFrom'] === id);
    const titles = titlesOf(s);
    const earlier = titles
      .map((t, i) => ({ ...t, endedAt: new Date(titles[i + 1]?.at ?? 0).toISOString() }))
      .slice(0, -1)
      .filter((t) => !rhoOf(s.info)['forkedFrom'] && !forks.some((f) => f.info.title === t.title));
    return { ...s.info, _meta: { rho: { ...rhoOf(s.info), earlier } } };
  }

  /** The title at `seq` of `sessionId` and the updates up to the end of its part. */
  part(params: Json) {
    const s = this.sessions.get(params['sessionId'] as string);
    if (!s) throw new Error('Unknown session');
    const titles = titlesOf(s);
    const i = titles.findIndex((t) => t.seq === params['seq']);
    if (i < 0) throw new Error('Unknown title');
    const end = Math.max(0, titles[i + 1]?.seq ?? s.updates.length);
    return { title: titles[i].title, updates: s.updates.slice(0, end) };
  }

  /** Records an update and sends it to the connections that loaded the session. */
  emit(s: Session, update: acp.SessionUpdate, except?: Connection) {
    s.updates.push(update);
    s.info = { ...s.info, updatedAt: new Date().toISOString() };
    for (const c of this.connections)
      if (c !== except && c.loaded.has(s.info.sessionId))
        c.notify('session/update', { sessionId: s.info.sessionId, update });
  }

  /** `_meta.rho` state that is not part of the transcript. */
  state(s: Session, rho: Json) {
    const update: acp.SessionUpdate = { sessionUpdate: 'session_info_update', _meta: { rho } };
    for (const c of this.connections)
      if (c.loaded.has(s.info.sessionId))
        c.notify('session/update', { sessionId: s.info.sessionId, update });
  }

  setRunning(s: Session, on: boolean) {
    s.running = on;
    s.info = { ...s.info, _meta: { rho: { ...rhoOf(s.info), running: on } } };
    this.state(s, { running: on });
  }

  setQueue(s: Session, queue: Session['queue']) {
    s.queue = queue;
    this.state(s, { queue });
  }

  enqueue(s: Session, text: string, first = false) {
    const item = { id: ++this.seq, text, first };
    this.setQueue(s, first ? [item, ...s.queue] : [...s.queue, item]);
  }

  /** A turn, or the note that answers a command. */
  async prompt(s: Session, text: string, from?: Connection): Promise<acp.StopReason> {
    if (!text.startsWith('/')) return this.turn(s, text, undefined, 1, from);
    this.emit(s, {
      sessionUpdate: 'agent_message_chunk',
      content: { type: 'text', text: `**/${text.slice(1).split(' ')[0]}**\n\nDone (mock).` },
      _meta: { rho: { note: true } },
    });
    return 'end_turn';
  }

  /** Runs a turn for `prompt`, then the queued prompts; resolves with the stop reason. */
  async turn(
    s: Session,
    prompt: string,
    script = turnFor(prompt),
    slow = 1,
    from?: Connection,
  ): Promise<acp.StopReason> {
    if (prompt) this.emit(s, userChunk(prompt), from);
    this.setRunning(s, true);
    const stop = new AbortController();
    s.stop = stop;
    const reason = await this.play(s, script, true, stop.signal, slow).then(
      () => 'end_turn' as const,
      () => 'cancelled' as const,
    );
    s.stop = undefined;
    if (reason === 'cancelled')
      await this.play(s, [{ kind: 'notice', title: 'Interrupted by the user', ends: true }], true);
    s.info = { ...s.info, _meta: { rho: { ...rhoOf(s.info), unread: true } } };
    this.setRunning(s, false);
    // rho holds its queue after a stop.
    const next = reason === 'end_turn' || s.queue[0]?.first ? s.queue[0] : undefined;
    if (next) {
      this.setQueue(s, s.queue.slice(1));
      void this.turn(s, next.text);
    }
    return reason;
  }

  /** Plays a script; without `live` at once and into the history only. */
  async play(s: Session, script: Script, live: boolean, abort?: AbortSignal, slow = 1) {
    const wait = (ms: number) => {
      if (live) return sleep(ms * slow, abort);
      s.clock += ms;
      return Promise.resolve();
    };
    for (const step of script) {
      for (const text of s.steered.splice(0)) this.emit(s, userChunk(text));
      if (step.kind !== 'ask') await this.step(s, step, live, wait);
      // History has no open questions.
      else if (live) await this.play(s, step.then(await this.ask(s, step)), live, abort, slow);
    }
  }

  /** `_meta.rho.at`, which dates the next update like rho does for live steps. */
  private dated(s: Session, live: boolean) {
    const at = live ? Date.now() : s.clock;
    this.emit(s, { sessionUpdate: 'session_info_update', _meta: { rho: { at } } });
  }

  private async step(
    s: Session,
    step: Exclude<Step, { kind: 'ask' }>,
    live: boolean,
    wait: (ms: number) => Promise<void>,
  ) {
    if (
      step.kind === 'start' ||
      step.kind === 'end' ||
      step.kind === 'think' ||
      step.kind === 'say'
    )
      this.dated(s, live);
    switch (step.kind) {
      case 'prompt':
        this.emit(s, userChunk(step.text));
        return;
      case 'start':
        this.emit(s, { sessionUpdate: 'tool_call', ...step.call, status: 'in_progress' });
        return;
      case 'end':
        this.emit(s, {
          sessionUpdate: 'tool_call_update',
          toolCallId: step.id,
          status: step.failed ? 'failed' : 'completed',
          ...(step.content && { content: step.content }),
        });
        return;
      case 'meta':
        await wait(step.ms ?? 0);
        this.emit(s, { sessionUpdate: 'tool_call_update', toolCallId: step.id, _meta: step.meta });
        return;
      case 'think':
      case 'say': {
        const sessionUpdate = step.kind === 'think' ? 'agent_thought_chunk' : 'agent_message_chunk';
        for (const piece of live ? pieces(step.text) : [step.text]) {
          this.emit(s, { sessionUpdate, content: { type: 'text', text: piece } });
          await wait(step.kind === 'think' ? 90 : 35);
        }
        if (!live) s.clock += step.text.length * 25;
        return;
      }
      case 'tool': {
        const { call, output, ms = 600 } = step;
        this.dated(s, live);
        this.emit(s, { sessionUpdate: 'tool_call', ...call, status: 'in_progress' });
        for (const line of output ?? []) {
          await wait(ms / Math.max(1, output!.length));
          this.emit(s, {
            sessionUpdate: 'tool_call_update',
            toolCallId: call.toolCallId,
            _meta: { terminal_output: { terminal_id: call.toolCallId, data: line + '\r\n' } },
          });
        }
        if (!output) await wait(ms);
        this.dated(s, live);
        this.emit(s, {
          sessionUpdate: 'tool_call_update',
          toolCallId: call.toolCallId,
          status: step.failed ? 'failed' : 'completed',
        });
        return;
      }
      case 'usage': {
        // rho's `Turn: …` note, with what the turn used in `_meta.rho.turn`.
        const turn = {
          requests: 3,
          prompt: step.used * 0.9,
          output: step.used * 0.1,
          cost: step.cost,
        };
        this.emit(s, {
          sessionUpdate: 'tool_call',
          toolCallId: `notice-${++this.seq}`,
          title: `Turn: 3 requests · 12.0s · input ${turn.prompt} (90% cached, 0 written) · output ${turn.output} · $${step.cost}`,
          kind: 'other',
          status: 'completed',
          _meta: { rho: { notice: true, turn } },
        });
        this.emit(s, {
          sessionUpdate: 'usage_update',
          used: step.used,
          size: 200_000,
          cost: { amount: step.cost, currency: 'USD' },
          _meta: {
            rho: {
              model: 'anthropic/claude-opus-5-5',
              request: { input: 1200, output: 900, cacheRead: step.used - 2100, cacheWrite: 0 },
              session: { input: 9000, output: 7000, cacheRead: step.used * 4, cacheWrite: 30000 },
              cacheHitRate: 0.93,
              cacheTtlSecs: 300,
              historyBytes: step.used * 4,
              requestBytes: step.used * 4 + 9000,
              epochRequests: 12,
            },
          },
        });
        return;
      }
      case 'notice':
        this.emit(s, {
          sessionUpdate: 'tool_call',
          toolCallId: `notice-${++this.seq}`,
          title: step.title,
          kind: 'other',
          status: step.failed ? 'failed' : 'completed',
          content: step.text
            ? [{ type: 'content', content: { type: 'text', text: step.text } }]
            : [],
          _meta: { rho: { notice: true, ...(step.ends && { ends: true }) } },
        });
        return;
      case 'title':
        s.info = { ...s.info, title: step.title };
        this.emit(s, { sessionUpdate: 'session_info_update', title: step.title });
        return;
    }
  }

  /** Sends the question to the first connection that has the session, and to later ones. */
  ask(s: Session, step: Extract<Step, { kind: 'ask' }>): Promise<Json | undefined> {
    const params = { ...step.params, sessionId: s.info.sessionId };
    return new Promise((done) => {
      s.asked = {
        method: step.method,
        params,
        answer: (result) => {
          s.asked = undefined;
          for (const c of this.connections) c.withdraw(s);
          done(result);
        },
      };
      for (const c of this.connections) if (c.loaded.has(s.info.sessionId)) c.put(s);
      s.stop?.signal.addEventListener('abort', () => s.asked?.answer(undefined), { once: true });
    });
  }
}

let shared: World | undefined;
function world() {
  return (shared ??= new World());
}

/** One client: JSON-RPC over an in-memory `Stream`. */
class Connection {
  readonly loaded = new Set<string>();
  readonly stream: acp.Stream;
  private out!: ReadableStreamDefaultController<Message>;
  private seq = 0;
  private readonly waiting = new Map<number, (result: Json | undefined) => void>();
  /** The request id of the question shown per session. */
  private readonly shown = new Map<string, number>();

  constructor(private readonly world: World) {
    world.connections.add(this);
    const readable = new ReadableStream<Message>({
      start: (c) => (this.out = c),
      cancel: () => this.close(),
    });
    const writable = new WritableStream<Message>({
      // Not awaited: a prompt answers when its turn ends.
      write: (m) => void this.receive(m as Json),
      close: () => this.close(),
      abort: () => this.close(),
    });
    this.stream = { readable, writable };
  }

  private close() {
    this.world.connections.delete(this);
  }

  notify(method: string, params: unknown) {
    this.out.enqueue({ jsonrpc: '2.0', method, params } as Message);
  }

  /** Shows the session's open question, if any and not shown yet. */
  put(s: Session) {
    const asked = s.asked;
    if (!asked || this.shown.has(s.info.sessionId)) return;
    const id = ++this.seq;
    this.shown.set(s.info.sessionId, id);
    this.waiting.set(id, (result) => asked.answer(result));
    this.out.enqueue({ jsonrpc: '2.0', id, method: asked.method, params: asked.params } as Message);
  }

  /** Answered elsewhere or stopped: the client drops the question. */
  withdraw(s: Session) {
    const id = this.shown.get(s.info.sessionId);
    if (id === undefined) return;
    this.shown.delete(s.info.sessionId);
    if (this.waiting.delete(id)) this.notify('$/cancel_request', { requestId: id });
  }

  private async receive(m: Json) {
    if (typeof m['method'] !== 'string') {
      // An answer to `put`.
      const done = this.waiting.get(m['id'] as number);
      this.waiting.delete(m['id'] as number);
      done?.((m['result'] as Json | undefined) ?? undefined);
      return;
    }
    const params = (m['params'] ?? {}) as Json;
    if (!('id' in m)) return this.notification(m['method'], params);
    try {
      const result = await this.request(m['method'], params);
      this.out.enqueue({ jsonrpc: '2.0', id: m['id'], result } as Message);
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      this.out.enqueue({
        jsonrpc: '2.0',
        id: m['id'],
        error: { code: -32603, message },
      } as Message);
    }
  }

  private notification(method: string, params: Json) {
    if (method === 'session/cancel') this.session(params).stop?.abort();
  }

  private session(params: Json) {
    const s = this.world.sessions.get(params['sessionId'] as string);
    if (!s) throw new Error('Unknown session');
    return s;
  }

  private async request(method: string, params: Json): Promise<unknown> {
    const w = this.world;
    switch (method) {
      case 'initialize':
        return {
          protocolVersion: 1,
          agentCapabilities: { loadSession: true, sessionCapabilities: { list: {} } },
          agentInfo: { name: 'rho (mock)', version: '0.0.0' },
          authMethods: [],
        };
      case 'session/list':
        return { sessions: [...w.sessions.values()].map((s) => w.listed(s)) };
      case 'session/new': {
        const id = `mock-${Date.now().toString(36)}`;
        const s = w.add({
          sessionId: id,
          cwd: (params['cwd'] as string) || '~/private/rho',
          title: 'New session',
          updatedAt: new Date().toISOString(),
          _meta: { rho: { tags: [] } },
        });
        this.loaded.add(id);
        return { sessionId: id, configOptions: s.options };
      }
      case 'session/load': {
        const task = taskOf(params['sessionId'] as string);
        if (task) {
          const { title, updates } = w.part({ ...params, ...task });
          const named: acp.SessionUpdate = { sessionUpdate: 'session_info_update', title };
          for (const update of [...updates, named])
            this.notify('session/update', { sessionId: params['sessionId'], update });
          return {};
        }
        const s = this.session(params);
        this.loaded.add(s.info.sessionId);
        for (const update of s.updates)
          this.notify('session/update', { sessionId: s.info.sessionId, update });
        this.notify('session/update', {
          sessionId: s.info.sessionId,
          update: {
            sessionUpdate: 'session_info_update',
            _meta: { rho: { running: s.running, queue: s.queue, tasks: shown(s.tasks) } },
          },
        });
        this.notify('session/update', {
          sessionId: s.info.sessionId,
          update: { sessionUpdate: 'available_commands_update', availableCommands: COMMANDS },
        });
        // After the answer, like rho, so the client knows the session.
        setTimeout(() => this.put(s));
        return { configOptions: s.options };
      }
      case 'session/prompt': {
        const s = this.session(params);
        const text = ((params['prompt'] as acp.ContentBlock[]) ?? [])
          .map((b) => (b.type === 'text' ? b.text : ''))
          .join('');
        return { stopReason: await w.prompt(s, text, this) };
      }
      case 'session/set_config_option': {
        const s = this.session(params);
        s.options = s.options.map((o) =>
          o.id === params['configId'] ? ({ ...o, currentValue: params['value'] } as typeof o) : o,
        );
        return { configOptions: s.options };
      }
      case '_rho/queue': {
        const s = this.session(params);
        const text = params['text'] as string;
        if (!s.running) void w.prompt(s, text);
        else if (params['steer']) s.steered.push(text);
        else w.enqueue(s, text, !!params['first']);
        return {};
      }
      case '_rho/unqueue': {
        const s = this.session(params);
        const item = s.queue.find((q) => q.id === params['id']);
        if (!item) return {};
        w.setQueue(
          s,
          s.queue.filter((q) => q !== item),
        );
        if (params['steer']) s.steered.push(item.text);
        if (params['now']) {
          w.setQueue(s, [{ ...item, first: true }, ...s.queue]);
          s.stop?.abort();
        }
        return {};
      }
      case 'session/close':
        return {};
      case '_rho/seen': {
        const s = this.session(params);
        s.info = { ...s.info, _meta: { rho: { ...rhoOf(s.info), unread: false } } };
        return {};
      }
      case '_rho/titles':
        return { titles: titlesOf(this.session(params)) };
      case '_rho/fork': {
        const s = this.session(params);
        const { title, updates } = w.part(params);
        const id = `fork-${Date.now().toString(36)}`;
        const fork = w.add({
          ...s.info,
          sessionId: id,
          title,
          _meta: { rho: { tags: rhoOf(s.info)['tags'], forkedFrom: s.info.sessionId } },
        });
        fork.updates = updates;
        const text = 'Files are as they are now.';
        await w.play(fork, [{ kind: 'notice', title: 'Forked here', text }], false);
        return { sessionId: id };
      }
      case '_rho/dirs': {
        const path = (params['path'] as string).replace(/^~/, HOME);
        const [parent, prefix] = [
          path.slice(0, path.lastIndexOf('/') + 1),
          path.split('/').at(-1)!,
        ];
        const all = [...w.folders];
        const below = all.filter((f) => f.startsWith(parent)).map((f) => f.slice(parent.length));
        const entries = [...new Set(below.map((f) => f.split('/')[0]))].filter(
          (n) => n && n.startsWith(prefix) && n.startsWith('.') === prefix.startsWith('.'),
        );
        const dir = path.replace(/\/\.?$/, '');
        return { entries: entries.sort(), dir: w.folders.has(dir) ? dir : null };
      }
      case '_rho/mkdir': {
        const dir = (params['path'] as string).replace(/^~/, HOME);
        w.folders.add(dir);
        return { dir };
      }
      case '_rho/tasks':
        return { tasks: this.session(params).tasks };
      case '_rho/task/cancel': {
        const s = this.session(params);
        s.tasks = s.tasks.filter((t) => t.id !== params['id']);
        w.state(s, { tasks: shown(s.tasks) });
        return {};
      }
      case '_rho/image':
        return { mimeType: 'image/svg+xml', data: btoa(CHART) };
      default:
        throw new Error(`Method not found: ${method}`);
    }
  }
}

const HOME = '/home/oliver';
const FOLDERS = [
  HOME,
  ...['.config', '.dotfiles', 'Documents', 'Downloads', 'github', 'github/player-api', 'private']
    .concat(
      ['blog', 'keyboard', 'notes', 'old-scripts', 'rho', 'scanpipe'].map((n) => `private/${n}`),
    )
    .concat(Array.from({ length: 12 }, (_, i) => `private/project-${i + 1}`))
    .map((n) => `${HOME}/${n}`),
  '/tmp',
  '/tmp/api',
];

/** The titles set in the session, and one from before the messages rho still sends. */
function titlesOf(s: Session): Title[] {
  const titles: Title[] = [];
  let [prompt, at, prompts] = [0, 0, 0];
  s.updates.forEach((u, i) => {
    if (u.sessionUpdate === 'user_message_chunk') {
      prompt = i;
      if (titles.length) titles.at(-1)!.prompts = ++prompts;
    }
    const dated = rhoOf(u)['at'];
    if (typeof dated === 'number') at = dated;
    if (u.sessionUpdate !== 'tool_call' || rhoOf(u)['tool'] !== 'SetSessionTitle') return;
    // Its own prompt was counted for the title before.
    if (titles.length) titles.at(-1)!.prompts--;
    prompts = 1;
    const { title } = u.rawInput as { title: string };
    titles.push({ seq: prompt, title, at, prompts, call: u.toolCallId });
  });
  if (!titles.length) return [];
  const old = { seq: -1, title: 'An older task', at: titles[0].at - 86_400_000, prompts: 3 };
  return [{ ...old, call: null }, ...titles];
}

/** Tasks as rho pushes them, without the last output line. */
const shown = (tasks: RunningTask[]) => tasks.map(({ last: _, ...t }) => t);

/** The one image the mock sends for every `rho-image:` uri. */
const CHART = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 400" width="640" height="400">
<rect width="640" height="400" fill="#f4f1ea"/>
<rect x="60" y="60" width="160" height="70" rx="10" fill="#d9e3f7" stroke="#4a5d85"/>
<rect x="420" y="60" width="160" height="70" rx="10" fill="#f7dcd9" stroke="#855048"/>
<rect x="240" y="260" width="160" height="70" rx="10" fill="#dcefd9" stroke="#4d7a48"/>
<path d="M220 95H420M140 130L300 260M500 130L340 260" stroke="#555" stroke-width="2" fill="none"/>
<g font-family="sans-serif" font-size="20" text-anchor="middle" fill="#222">
<text x="140" y="102">Code block</text><text x="500" y="102">mermaid?</text><text x="320" y="302">Diagram</text>
</g></svg>`;

const COMMANDS: acp.AvailableCommand[] = [
  { name: 'compact', description: 'Compact the conversation' },
  { name: 'tags:list', description: 'List the session tags' },
];

function rhoOf(info: { _meta?: Json | null }) {
  return (info._meta?.['rho'] ?? {}) as Json;
}

function userChunk(text: string): acp.SessionUpdate {
  return {
    sessionUpdate: 'user_message_chunk',
    content: { type: 'text', text },
    _meta: { rho: { start: true } },
  };
}

/** Text in pieces of a few words, like a model streams it. */
function pieces(text: string) {
  return text.match(/(\S+\s*){1,3}|\s+/g) ?? [text];
}

function sleep(ms: number, abort?: AbortSignal) {
  return new Promise<void>((done, fail) => {
    if (abort?.aborted) return fail(abort.reason);
    const t = setTimeout(done, ms);
    abort?.addEventListener(
      'abort',
      () => {
        clearTimeout(t);
        fail(abort.reason);
      },
      { once: true },
    );
  });
}
