import { signal, WritableSignal } from '@angular/core';
import type * as acp from '@agentclientprotocol/sdk';

export type Entry =
  | {
      kind: 'user' | 'agent' | 'thought';
      text: WritableSignal<string>;
      /** When it started, in ms since the epoch; rho dates live steps with `_meta.rho.at`. */
      at?: number;
      /** What the turn used, on its answer (the last agent text); from `_meta.rho.turn`. */
      turn?: WritableSignal<TurnUsage | undefined>;
    }
  /** A notice from rho shown as text, from `_meta.rho.note`; `cls` from `_meta.rho.class`, e.g. `hint`. */
  | { kind: 'note'; text: WritableSignal<string>; cls?: string }
  | {
      kind: 'tool';
      call: WritableSignal<acp.ToolCall>;
      /** Terminal output, from rho's `_meta.terminal_output`; undefined if not a terminal. */
      terminal: WritableSignal<string | undefined>;
      /** When it started and ended, in ms since the epoch, see `at` above. */
      at?: number;
      end: WritableSignal<number | undefined>;
      /** A running sub agent's progress, from `_meta.rho.agent` (ADR 0095). */
      agent: WritableSignal<AgentProgress | undefined>;
    };

/** The transcript of one session, built from its `session/update`s. */
export class SessionState {
  readonly entries = signal<Entry[]>([]);
  readonly title = signal<string | undefined>(undefined);
  /** The working directory, from `session/list`. */
  readonly cwd = signal<string | undefined>(undefined);
  readonly usage = signal<acp.UsageUpdate | undefined>(undefined);
  /** Model, thinking level and other session settings. */
  readonly options = signal<acp.SessionConfigOption[]>([]);
  /** Values picked while a turn runs, by option id: rho applies them after it. */
  readonly picked = signal<Readonly<Record<string, string>>>({});
  /** Slash commands advertised by the agent. */
  readonly commands = signal<acp.AvailableCommand[]>([]);
  /** A turn runs, from any client; rho sends it in `_meta.rho.running`. */
  readonly running = signal(false);
  /** A run of rho's API is active: rho refuses prompts; in `_meta.rho.api_run`. */
  readonly apiRun = signal(false);
  /** Prompts rho runs after the current turn, from any client; in `_meta.rho.queue`. */
  readonly queue = signal<Queued[]>([]);
  /** Commands rho runs in the background for this session; in `_meta.rho.tasks`. */
  readonly tasks = signal<RunningTask[]>([]);
  /** Where rho's last update was in its transcript, `_meta.rho.cursor`; sent back on a reload. */
  cursor: unknown;
  /** Filled from the browser's copy, which has older entries than shown, see `restore`. */
  readonly earlier = signal(false);
  private readonly tools = new Map<string, Extract<Entry, { kind: 'tool' }>>();
  /** From the `_meta.rho.at` before the update that it dates. */
  private at: number | undefined;

  /** A `session/update` from rho. */
  receive(n: acp.SessionNotification) {
    const cursor = rhoMeta(n._meta)?.['cursor'];
    if (cursor !== undefined) this.cursor = cursor;
    // rho no longer has our cursor and sends everything again.
    const u = n.update;
    if (u.sessionUpdate === 'session_info_update' && rhoMeta(u._meta)?.['reset'] === true) {
      this.tools.clear();
      this.entries.set([]);
      this.earlier.set(false);
    }
    this.apply(u);
  }

  /** Shows the kept `updates` instead of what it showed; `earlier`: older ones are kept. */
  restore(updates: acp.SessionUpdate[], earlier: boolean) {
    this.tools.clear();
    this.entries.set([]);
    for (const u of updates) {
      // Of a call that started before them: alone it would be an empty card.
      if (u.sessionUpdate === 'tool_call_update' && !this.tools.has(u.toolCallId)) continue;
      this.apply(u);
    }
    this.earlier.set(earlier);
  }

  apply(u: acp.SessionUpdate) {
    const at = this.at;
    this.at = undefined;
    switch (u.sessionUpdate) {
      case 'user_message_chunk':
        // rho marks where a message starts; images it adds to one follow.
        this.chunk('user', u.content, at, rhoMeta(u._meta)?.['start'] === true);
        break;
      case 'agent_message_chunk': {
        // A note comes whole, in one chunk: never merged with its neighbors.
        const rho = rhoMeta(u._meta);
        const text = blockText(u.content);
        const cls = typeof rho?.['class'] === 'string' ? rho['class'] : undefined;
        if (rho?.['note'] === true)
          this.entries.update((e) => [...e, { kind: 'note', text: signal(text), cls }]);
        else this.chunk('agent', u.content, at);
        break;
      }
      case 'agent_thought_chunk':
        this.chunk('thought', u.content, at);
        break;
      case 'tool_call': {
        const { sessionUpdate: _, ...call } = u;
        // A turn's `Turn: …` note: shown under its answer.
        const turn = rhoMeta(u._meta)?.['turn'] as TurnUsage | undefined;
        const answer = turn && this.answer();
        if (answer) {
          answer.turn!.set(turn);
          break;
        }
        const tool = this.tool(call.toolCallId);
        tool.at ??= at;
        tool.call.set(call);
        if (u._meta?.['terminal_info']) tool.terminal.set('');
        this.terminal(tool, u._meta);
        break;
      }
      case 'tool_call_update': {
        // `_meta` stays from `tool_call` (the tool name); terminal output is read below.
        const { sessionUpdate: _, _meta: __, ...fields } = u;
        // Only the fields that are set change.
        const set = Object.fromEntries(Object.entries(fields).filter(([, v]) => v != null));
        const tool = this.tool(u.toolCallId);
        // The same call for more terminal output: everything that lists the calls would run again.
        tool.call.update((c) =>
          Object.entries(set).some(([k, v]) => c[k as keyof acp.ToolCall] !== v)
            ? { ...c, ...set }
            : c,
        );
        if (at !== undefined && (u.status === 'completed' || u.status === 'failed'))
          tool.end.set(at);
        this.terminal(tool, u._meta);
        const agent = rhoMeta(u._meta)?.['agent'];
        if (typeof agent === 'object' && agent) tool.agent.set(agent as AgentProgress);
        break;
      }
      case 'session_info_update': {
        const dated = rhoMeta(u._meta)?.['at'];
        if (typeof dated === 'number') this.at = dated;
        if (u.title) this.title.set(u.title);
        const running = rhoRunning(u._meta);
        if (running !== undefined) this.running.set(running);
        const apiRun = rhoMeta(u._meta)?.['api_run'];
        if (typeof apiRun === 'boolean') this.apiRun.set(apiRun);
        const queue = rhoMeta(u._meta)?.['queue'];
        if (Array.isArray(queue)) this.queue.set(queue as Queued[]);
        const tasks = rhoMeta(u._meta)?.['tasks'];
        if (Array.isArray(tasks)) this.tasks.set(tasks as RunningTask[]);
        break;
      }
      case 'config_option_update':
        this.options.set(u.configOptions);
        break;
      case 'available_commands_update':
        this.commands.set(u.availableCommands);
        break;
      case 'usage_update':
        this.usage.set({ used: u.used, size: u.size, cost: u.cost, _meta: u._meta });
        break;
    }
  }

  private chunk(
    kind: 'user' | 'agent' | 'thought',
    content: acp.ContentBlock,
    at?: number,
    start = false,
  ) {
    const text = blockText(content);
    const last = this.entries().at(-1);
    if (last?.kind === kind && !start) last.text.update((t) => t + text);
    else {
      const turn = kind === 'agent' ? signal<TurnUsage | undefined>(undefined) : undefined;
      this.entries.update((e) => [...e, { kind, text: signal(text), at, turn }]);
    }
  }

  /** The last agent text since the last prompt. */
  private answer() {
    const entries = this.entries();
    for (let i = entries.length - 1; i >= 0; i--) {
      const e = entries[i];
      if (e.kind === 'user') return undefined;
      if (e.kind === 'agent') return e;
    }
    return undefined;
  }

  /** The tool call with this id, if known. */
  call(id: string): acp.ToolCall | undefined {
    return this.tools.get(id)?.call();
  }

  /** The tool call with this id; a new one at the end if unknown. */
  private tool(id: string) {
    let tool = this.tools.get(id);
    if (!tool) {
      const t = {
        kind: 'tool' as const,
        call: signal<acp.ToolCall>({ toolCallId: id, title: '' }),
        terminal: signal<string | undefined>(undefined),
        end: signal<number | undefined>(undefined),
        agent: signal<AgentProgress | undefined>(undefined),
      };
      this.tools.set(id, t);
      this.entries.update((e) => [...e, t]);
      tool = t;
    }
    return tool;
  }

  /** Appends `_meta.terminal_output.data`, the output rho streams to terminal clients. */
  private terminal(tool: Extract<Entry, { kind: 'tool' }>, meta: Meta) {
    const out = meta?.['terminal_output'] as { data?: unknown } | undefined;
    if (typeof out?.data === 'string') {
      const data = out.data;
      tool.terminal.update((t) => (t ?? '') + data);
    }
  }
}

type Meta = { [key: string]: unknown } | null | undefined;

/** What a turn used, from `_meta.rho.turn` of its `Turn: …` note; `prompt` includes cached tokens. */
export interface TurnUsage {
  requests: number;
  prompt: number;
  output: number;
  cost: number;
}

/** A prompt queued in rho; `id` removes it with `_rho/unqueue`. */
export interface Queued {
  id: number;
  text: string;
}

/** A background task in rho; `id` stops it with `_rho/task/cancel`. */
export interface RunningTask {
  id: string;
  title: string;
  /** Milliseconds since the Unix epoch. */
  started: number;
  /** The last output line, only from `Acp.tasks`. */
  last?: string;
  /** The session of a sub agent in the background (ADR 0095). */
  session?: string;
}

/** A running sub agent's progress on its `Agent` call, `_meta.rho.agent`. */
export interface AgentProgress {
  session: string;
  steps: number;
  /** The last three steps, oldest first. */
  recent: { tool: string; title: string }[];
  cost: number;
}

/** What an `Agent` call returned: its first line names the session (ADR 0095). */
export interface AgentResult {
  session: string;
  /** Unknown for a run in the background. */
  steps?: number;
  cost?: number;
  /** The answer, or what went wrong. */
  text: string;
}

/** The result of a finished `Agent` call; undefined for other calls or before it ends. */
export function agentResult(call: acp.ToolCall): AgentResult | undefined {
  if (rhoTool(call) !== 'Agent') return undefined;
  const text = (call.content ?? [])
    .map((c) => (c.type === 'content' ? blockText(c.content) : ''))
    .join('');
  const m = /^Agent session (\S+) (?:\((\d+) steps?, ([\d.]+) USD\):)?.*\n?/.exec(text);
  if (!m) return undefined;
  const [head, session, steps, cost] = m;
  const known = steps !== undefined;
  return {
    session,
    ...(known && { steps: Number(steps), cost: Number(cost) }),
    text: known ? text.slice(head.length) : text,
  };
}

/** `_meta.rho`, rho's own fields; undefined if not sent. */
export function rhoMeta(meta: Meta) {
  const rho = meta?.['rho'];
  return typeof rho === 'object' && rho ? (rho as { [key: string]: unknown }) : undefined;
}

/** `_meta.rho.tool`, the name of the tool a call runs; undefined if not sent. */
export function rhoTool(call: acp.ToolCall) {
  const tool = rhoMeta(call._meta)?.['tool'];
  return typeof tool === 'string' ? tool : undefined;
}

/** `_meta.rho.running`, where rho says whether a turn runs; undefined if not sent. */
export function rhoRunning(meta: Meta) {
  const running = rhoMeta(meta)?.['running'];
  return typeof running === 'boolean' ? running : undefined;
}

/** An image rho sent without data, to fetch with `Acp.image`. */
function isImageRef(b: acp.ContentBlock) {
  return b.type === 'image' && !b.data && !!b.uri?.startsWith('rho-image:');
}

/** A tool call image to fetch; the size, if rho could read it, is for the placeholder. */
export interface ImageRef {
  uri: string;
  width?: number;
  height?: number;
}

const refsOf = new WeakMap<acp.ToolCall, ImageRef[]>();

/**
 * The images of a tool call that rho sent as `rho-image:` uris, with `_meta.rho` sizes.
 * The same array for the same call object, so templates calling this keep their inputs.
 */
export function imageRefs(call: acp.ToolCall): ImageRef[] {
  let refs = refsOf.get(call);
  if (!refs) refsOf.set(call, (refs = readImageRefs(call)));
  return refs;
}

function readImageRefs(call: acp.ToolCall): ImageRef[] {
  return (call.content ?? []).flatMap((c) => {
    if (c.type !== 'content' || c.content.type !== 'image' || !isImageRef(c.content)) return [];
    const { width, height } = rhoMeta(c.content._meta) ?? {};
    const sized = typeof width === 'number' && typeof height === 'number' && width && height;
    return [{ uri: c.content.uri!, ...(sized && { width, height }) }];
  });
}

/** A content block as markdown. */
export function blockText(b: acp.ContentBlock): string {
  switch (b.type) {
    case 'text':
      return b.text;
    case 'image':
      // Fetched when shown, see `imageRefs`.
      if (isImageRef(b)) return '';
      // Own paragraph, so it does not glue onto surrounding text.
      return `\n\n![image](data:${b.mimeType};base64,${b.data})\n\n`;
    case 'resource_link':
      return `[${b.name}](${b.uri})`;
    case 'resource':
      return `*[${b.resource.uri}]*`;
    default:
      return '';
  }
}
