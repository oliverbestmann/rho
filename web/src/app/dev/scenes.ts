import type * as acp from '@agentclientprotocol/sdk';
import type { RunningTask } from '../session/session-state';

/** What a scripted turn does, step by step; see `World.play` in `mock.dev.ts`. */
export type Step =
  | { kind: 'think' | 'say' | 'prompt'; text: string }
  /** A tool call that runs `ms`; terminal `output` lines come spread over that time. */
  | { kind: 'tool'; call: Call; output?: string[]; ms?: number; failed?: boolean }
  /** A tool call that stays running, e.g. while its approval waits; `end` finishes it. */
  | { kind: 'start'; call: Call }
  | { kind: 'end'; id: string; failed?: boolean; content?: acp.ToolCallContent[] }
  /** A tool call update with only `_meta`, after `ms`, e.g. a sub agent's progress. */
  | { kind: 'meta'; id: string; meta: Record<string, unknown>; ms?: number }
  | { kind: 'usage'; used: number; cost: number }
  | { kind: 'title'; title: string }
  /** A notice from rho (`_meta.rho.notice`), e.g. "Session idle". */
  /** `ends`: it ends the turn early, like a stop or a crash. */
  | { kind: 'notice'; title: string; text?: string; failed?: boolean; ends?: boolean }
  /** A request to the client; `then` gives the rest of the turn for its answer. */
  | {
      kind: 'ask';
      method: string;
      params: Record<string, unknown>;
      then(answer: Record<string, unknown> | undefined): Script;
    };
export type Script = Step[];
type Call = Omit<acp.ToolCall, 'status'>;

export interface Scene {
  info: acp.SessionInfo;
  /** Finished turns, each starting with its prompt. */
  history: Script[];
  /** A turn that runs when the mock starts. */
  live?: { prompt: string; script: Script; slow?: number };
  /** Running background tasks, with their last output line. */
  tasks?: RunningTask[];
}

let ids = 0;
const id = () => `call-${++ids}`;

const think = (text: string): Step => ({ kind: 'think', text });
const say = (text: string): Step => ({ kind: 'say', text });
const usage = (used: number, cost: number): Step => ({ kind: 'usage', used, cost });
const notice = (title: string, text?: string, failed?: boolean, ends?: boolean): Step => ({
  kind: 'notice',
  title,
  text,
  failed,
  ends,
});

function tool(
  tool: string,
  kind: acp.ToolKind,
  title: string,
  extra: Partial<Call> = {},
  ms = 400,
): Step {
  return {
    kind: 'tool',
    call: { toolCallId: id(), title, kind, ...extra, _meta: { rho: { tool } } },
    ms,
  };
}

const text = (t: string): acp.ToolCallContent => ({
  type: 'content',
  content: { type: 'text', text: t },
});

const read = (path: string, body: string) =>
  tool('Read', 'read', `Read ${path}`, { locations: [{ path }], content: [text(body)] }, 200);

const grep = (pattern: string, hits: string) =>
  tool('Grep', 'search', `Search ${pattern}`, { content: [text(hits)] }, 300);

const edit = (path: string, oldText: string, newText: string, title?: string) =>
  tool('Edit', 'edit', title ?? `Edit ${path}`, {
    locations: [{ path }],
    content: [{ type: 'diff', path, oldText, newText }],
  });

function bash(command: string, title: string, output: string[], ms = 2000): Step {
  const callId = id();
  return {
    kind: 'tool',
    call: {
      toolCallId: callId,
      title,
      kind: 'execute',
      rawInput: { command },
      content: [{ type: 'terminal', terminalId: callId }],
      _meta: {
        rho: { tool: 'Bash' },
        terminal_info: { terminal_id: callId, cwd: '~/private/rho' },
      },
    },
    output,
    ms,
  };
}

const prompt = (text: string): Step => ({ kind: 'prompt', text });

/** The turn with the call that sets the session's title, after its prompt. */
const titled = (title: string, [first, ...rest]: Script): Script => [
  first,
  tool('SetSessionTitle', 'other', `Set title: ${title}`, { rawInput: { title } }, 100),
  ...rest,
];

const AGENT_ANSWER = `\`finish_api_run\` is called in \`Api::execute\` (runs.rs:356) after each run and in \`cancel\` (runs.rs:247). On start, \`Store::open\` (store.rs:88) marks running runs failed.

Not checked: a daemon killed while \`finish_api_run\` writes.`;

const AGENT_STEPS: [string, string][] = [
  ['Grep', 'finish_api_run'],
  ['Read', '/home/oliver/private/rho/rho/src/features/api/runs.rs'],
  ['Read', '/home/oliver/private/rho/rho/src/features/api/store.rs'],
  ['Grep', 'Status::Running'],
  ['Read', '/home/oliver/private/rho/rho/src/store.rs'],
  ['Grep', 'mark_failed'],
];

/** A sub agent (ADR 0095) that reports its steps, then answers. */
function agentCall(title: string, session: string, steps = AGENT_STEPS.length): Script {
  const callId = id();
  const call = {
    toolCallId: callId,
    title,
    kind: 'other' as const,
    _meta: { rho: { tool: 'Agent' } },
  };
  const progress = (n: number) => ({
    rho: {
      agent: {
        session,
        steps: n,
        recent: AGENT_STEPS.slice(Math.max(0, n - 3), n).map(([tool, title]) => ({ tool, title })),
        cost: n * 0.004,
      },
    },
  });
  const result = `Agent session ${session} (14 steps, 0.05 USD):\n${AGENT_ANSWER}`;
  return [
    { kind: 'start', call },
    ...Array.from({ length: steps + 1 }, (_, n): Step => ({
      kind: 'meta',
      id: callId,
      meta: progress(n),
      ms: 1500,
    })),
    ...(steps < AGENT_STEPS.length
      ? []
      : [{ kind: 'end' as const, id: callId, content: [text(result)] }]),
  ];
}

/** The session settings rho offers: profile, model and thinking. */
export function configOptions(): acp.SessionConfigOption[] {
  return [
    {
      id: 'mode',
      name: 'Profile',
      type: 'select',
      category: 'mode',
      description: 'What the agent may do in this session',
      currentValue: 'write',
      options: [
        { value: 'write', name: 'Write', description: 'Read and change files' },
        { value: 'read-only', name: 'Read-only', description: 'No edits, read-only sandbox' },
      ],
    },
    {
      id: 'model',
      name: 'Model',
      type: 'select',
      category: 'model',
      description: 'Model for this session',
      currentValue: 'private/claude-opus-5-5',
      options: [
        model('private/claude-opus-5-5', 'Claude Opus 5.5', 'private', '1M', [15, 75]),
        model('private/claude-sonnet-5', 'Claude Sonnet 5', 'private', '1M', [3, 15]),
        model('private/claude-haiku-5', 'Claude Haiku 5', 'private', '200k', [1, 5]),
        model('work/claude-opus-5-5', 'Claude Opus 5.5', 'work', '1M', [15, 75]),
        model('work/claude-sonnet-5', 'Claude Sonnet 5', 'work', '1M', [3, 15]),
        model('work/claude-haiku-5', 'Claude Haiku 5', 'work', '200k', [1, 5]),
        model('github-copilot/claude-opus-5-5', 'Claude Opus 5.5', 'github-copilot', '1M'),
        model('github-copilot/gemini-4-neon', 'Gemini 4 Neon', 'github-copilot', '1M'),
        model('github-copilot/gpt-6', 'GPT-6', 'github-copilot', '400k'),
        model('github-copilot/gpt-6-mini', 'GPT-6 mini', 'github-copilot', '400k'),
        model('github-copilot/claude-sonnet-5', 'Claude Sonnet 5', 'github-copilot', '1M'),
        model('github-copilot/qwen4-coder', 'Qwen 4 Coder', 'github-copilot', '128k'),
      ],
    },
    {
      id: 'thought_level',
      name: 'Thinking',
      type: 'select',
      category: 'thought_level',
      description: 'Reasoning effort for this session',
      currentValue: 'high',
      options: ['off', 'low', 'medium', 'high', 'xhigh', 'max'].map((v) => ({ value: v, name: v })),
    },
  ];
}

function model(
  spec: string,
  name: string,
  provider: string,
  context: string,
  price?: [number, number],
): acp.SessionConfigSelectOption {
  const cost = price ? `, $${price[0]}/$${price[1]} per MTok` : '';
  return {
    value: spec,
    name: `${name} (${provider})`,
    description: `${spec}, ${context} context${cost}`,
  };
}

const MERMAID_ANSWER = `The web client now draws closed \`mermaid\` blocks as diagrams, in the app's colours.

\`\`\`mermaid
flowchart LR
  P[Prompt] --> T{Tool call?}
  T -->|yes| R[(Run tool)]
  R --> P
  T -->|no| A[Answer]
\`\`\`

mermaid loads on the first diagram, so the main bundle does not grow:

\`\`\`ts
const m = await import('mermaid');
m.initialize({ securityLevel: 'strict' });
\`\`\`

- A diagram that fails stays code.
- Diagrams are drawn again when the colour scheme changes.

I did not check ER, state or gantt diagrams.`;

const THEME_ANSWER = `The diagrams take the app's Material colours now, in light and dark mode:

| Part | Token |
| --- | --- |
| Nodes | \`primary-container\` |
| Lines | \`outline\` |
| Labels | \`on-surface\` |
| Panel | \`surface\` |

mermaid only takes literal colours, so each token is resolved on a probe span first.`;

const TESTS = [
  '',
  '> web@0.0.0 test',
  '> ng test --watch=false',
  '',
  ' RUN  v5.0.0 /home/oliver/private/rho/web',
  '',
  ' ✓ src/app/markdown.spec.ts (9 tests) 41ms',
  ' ✓ src/app/session/message.spec.ts (14 tests) 380ms',
  ' ✓ src/app/session/ask-card.spec.ts (21 tests) 512ms',
  ' ✓ src/app/acp.spec.ts (24 tests) 190ms',
  '',
  ' Test Files  20 passed (20)',
  '      Tests  110 passed (110)',
  '   Duration  2.23s',
];

/** The finished first turn of the mermaid session. */
function mermaidTurn(): Script {
  return [
    prompt('Now also add support for mermaid diagram rendering in the frontend.'),
    think(
      'The markdown pipe renders code blocks, and `HighlightCode` highlights them after render. ' +
        'Drawing diagrams there keeps one place for code blocks. mermaid is large, so it should load lazily.',
    ),
    grep('highlight', 'web/src/app/highlight.ts:12\nweb/src/app/markdown.ts:31'),
    read(
      'web/src/app/markdown.ts',
      'export function render(text: string) {\n  return marked(text);\n}',
    ),
    read('web/src/app/highlight.ts', "import hljs from 'highlight.js/lib/core';\n// …"),
    bash('npm install mermaid', 'Install mermaid', ['added 112 packages in 21s'], 900),
    grep('mermaid.initialize', 'node_modules/mermaid/dist/mermaid.d.ts:88'),
    edit(
      'web/src/app/highlight.ts',
      'export class HighlightCode {',
      'export class HighlightCode {\n  // Draws closed mermaid blocks.',
      'Draw mermaid blocks in HighlightCode',
    ),
    edit(
      'web/src/app/session/message.ts',
      'pre',
      '.diagram, pre',
      'Leave diagrams out of reading aloud',
    ),
    edit('web/src/styles.scss', '', '.diagram { overflow: auto; }', 'Style mermaid diagrams'),
    bash('npx ng test --watch=false', 'Run web checks', TESTS, 1500),
    bash('ls dist/browser | grep -c mermaid', 'Check mermaid in main bundle', ['0']),
    say(MERMAID_ANSWER),
    usage(12_400, 0.21),
    notice('Session idle', 'Unloaded after 30 minutes without a client.'),
  ];
}

function themeTurn(): Script {
  return [
    prompt('Ensure that the theme matches the rest of the frontend in dark and light mode.'),
    notice('MCP', 'blender: did not start', true),
    think('mermaid only takes literal colours, so each token has to be resolved first.'),
    bash('node render.mjs', 'Render a sample SVG to inspect theme', ['wrote /tmp/sample.svg'], 700),
    // The mock answers every `_rho/image` request with the same chart.
    tool('ShowImage', 'read', 'Sample diagram before the theme', {
      content: [
        {
          type: 'content',
          content: {
            type: 'image',
            uri: 'rho-image:mock',
            mimeType: 'image/svg+xml',
            data: '',
            _meta: { rho: { width: 640, height: 400 } },
          },
        },
      ],
    }),
    notice('Context over 50%: 104k of 200k tokens.'),
    grep('themeVariables', 'node_modules/mermaid/dist/themes/theme-base.d.ts:4'),
    edit(
      'web/src/app/highlight.ts',
      "theme: 'default'",
      "theme: 'base'",
      'Theme diagrams from Material tokens',
    ),
    bash('npx ng test --watch=false', 'Run web checks', TESTS.slice(-4), 900),
    say(THEME_ANSWER),
    usage(31_800, 0.12),
  ];
}

/** A turn for a prompt typed in the mock: a plan or questions if asked for, else some work. */
export function turnFor(text: string): Script {
  const t = text.toLowerCase();
  if (t.includes('busy')) return busyTurn();
  if (t.includes('plan')) return planTurn();
  if (t.includes('question') || t.includes('ask')) return questionTurn();
  if (t.includes('fail'))
    return [
      bash('cargo test', 'Run tests', ['error: could not compile'], 800),
      say('The build fails; see the test output.'),
    ];
  return workTurn();
}

function workTurn(): Script {
  return [
    think(
      'The flowchart and sequence diagrams match now. mermaid only takes literal colours, so each ' +
        'token has to be resolved first: a probe span with `color: var(--mat-sys-primary)` gives the ' +
        'computed rgb. The mindmap still uses mermaid’s own palette, so `cScale` needs the container ' +
        'colours too, and its lines come from `cScaleInv`. Next I check the git graph and the ' +
        'timeline in dark mode, then the sequence diagram notes.',
    ),
    grep('cScale', 'node_modules/mermaid/dist/themes/theme-base.d.ts:61'),
    bash(
      'node render.mjs --all',
      'Render every diagram type',
      [
        'flowchart ok',
        'sequence ok',
        'mindmap ok',
        'gitGraph ok',
        'timeline ok',
        'er ok',
        'gantt ok',
      ],
      3500,
    ),
    think('All types render. The git graph uses `git0` to `git7`; those take the palette as well.'),
    edit('web/src/app/highlight.ts', 'cScale0', 'cScale0, git0', 'Palette for git graphs'),
    bash('npx ng test --watch=false', 'Run web checks', TESTS, 2500),
    say(
      'Every diagram type now takes the app’s colours. The git graph and the mindmap use the ' +
        'container palette.\n\n- 7 diagram types rendered without errors.\n- Web checks pass.',
    ),
    usage(48_200, 0.09),
  ];
}

const PLAN = `## Mermaid diagrams in the web client

Render closed \`mermaid\` blocks with a lazily loaded mermaid, in the app's colours.

1. Install \`mermaid\`, update the npm hash in the flake.
2. Draw diagrams in \`HighlightCode\`; failures stay code.
3. Add a test, run the web checks.
4. Write ADR 0092.

\`\`\`mermaid
flowchart LR
  A[Code block] --> B{mermaid?}
  B -->|yes| C[Diagram]
  B -->|no| D[Highlighted code]
\`\`\``;

function planTurn(): Script {
  const callId = id();
  return [
    think('I will present a plan first, so the user can comment before I change anything.'),
    grep('HighlightCode', 'web/src/app/highlight.ts:40'),
    {
      kind: 'start',
      call: {
        toolCallId: callId,
        title: 'Plan: Mermaid diagrams in the web client',
        kind: 'think',
        rawInput: { plan: PLAN },
        content: [text(PLAN)],
        _meta: { rho: { tool: 'PresentPlan' } },
      },
    },
    {
      kind: 'ask',
      method: 'session/request_permission',
      params: {
        toolCall: { toolCallId: callId, title: 'Approve this plan and start implementing?' },
        options: [
          { optionId: 'allow', name: 'Approve', kind: 'allow_once' },
          { optionId: 'reject', name: 'Skip, let me add something', kind: 'reject_once' },
        ],
      },
      then: (answer) => {
        const picked = (answer?.['outcome'] as { optionId?: string } | undefined)?.optionId;
        if (picked !== 'allow')
          return [
            { kind: 'end', id: callId, failed: true },
            say('Waiting for your feedback on the plan.'),
          ];
        return [
          { kind: 'end', id: callId },
          bash('npm install mermaid', 'Install mermaid', ['added 112 packages in 21s'], 1200),
          edit(
            'web/src/app/highlight.ts',
            '',
            '// mermaid',
            'Draw mermaid blocks in HighlightCode',
          ),
          bash('npx ng test --watch=false', 'Run web checks', TESTS, 1500),
          say('Done: diagrams render, and the web checks pass.'),
          usage(22_000, 0.18),
        ];
      },
    },
  ];
}

function questionTurn(): Script {
  const callId = id();
  const option = (title: string, description: string) => ({ const: title, title, description });
  const questions = {
    q0: {
      type: 'string',
      title: 'If the Shepherd token is missing or expired, what should PATCH /v1/player/me do?',
      description: 'Expired token',
      oneOf: [
        option(
          'Require re-login (Recommended)',
          'Reject the edit with 401 and ask the user to sign in again.',
        ),
        option(
          'Save locally anyway',
          'Log a warning; the names revert on the next Shepherd login.',
        ),
      ],
    },
    q0_text: {
      type: 'string',
      title: 'Expired token: your own answer or a note',
      description: 'Optional. Your own answer, or a note sent along with the selection above.',
    },
    q1: {
      type: 'string',
      title: 'Which profile edits should sync back to Shepherd?',
      description: 'Phone & postcode sync',
      oneOf: [
        option(
          'Name, postcode and confirmed phone (Recommended)',
          'Names and postcode on PATCH; the phone after OTP confirmation.',
        ),
        option('Personal details only', 'Phone changes stay local as today.'),
      ],
    },
    q1_text: {
      type: 'string',
      title: 'Phone & postcode sync: your own answer or a note',
      description: 'Optional. Your own answer, or a note sent along with the selection above.',
    },
  };
  return [
    think('Two behaviours are unclear from the ticket; I ask before writing the handler.'),
    {
      kind: 'start',
      call: {
        toolCallId: callId,
        title: '2 questions',
        kind: 'other',
        content: [text('**Expired token**: …\n\n**Phone & postcode sync**: …')],
        _meta: { rho: { tool: 'AskUserQuestion' } },
      },
    },
    {
      kind: 'ask',
      method: 'elicitation/create',
      params: {
        mode: 'form',
        toolCallId: callId,
        message: '2 questions from the assistant',
        requestedSchema: { type: 'object', properties: questions, required: [] },
      },
      then: (answer) => {
        const content = answer?.['content'] as Record<string, string> | undefined;
        if (answer?.['action'] !== 'accept' || !content)
          return [{ kind: 'end', id: callId, failed: true }, say('Understood, I stop here.')];
        return [
          { kind: 'end', id: callId },
          say(
            `Thanks. I go with:\n\n- **Expired token**: ${content['q0'] ?? content['q0_text'] ?? '(no answer)'}\n` +
              `- **Phone & postcode sync**: ${content['q1'] ?? content['q1_text'] ?? '(no answer)'}`,
          ),
          usage(9_000, 0.04),
        ];
      },
    },
  ];
}

/** A turn that runs for minutes, to watch the live view. */
function longTurn(): Script {
  const rounds: Script = [];
  for (let i = 1; i <= 8; i++) {
    rounds.push(
      think(
        `Round ${i}: the sequence diagram notes still use mermaid's yellow. ` +
          'They come from `noteBkgColor` and `noteTextColor`, which the base theme derives from ' +
          '`tertiaryColor`. Setting both from the tertiary container should fix the dark mode, ' +
          'but the border needs `noteBorderColor` as well, or it stays brown.',
      ),
      bash(
        `node render.mjs sequence --round ${i}`,
        `Render the sequence diagram (${i})`,
        Array.from(
          { length: 12 },
          (_, j) => `frame ${j + 1}/12: notes ${j % 3 ? 'ok' : 'checking…'}`,
        ),
        6000,
      ),
    );
  }
  return [
    ...rounds,
    say('The sequence diagram notes use the tertiary container now.'),
    usage(61_000, 0.31),
  ];
}

/** A new message and a new step every 100 ms for 30 s, to profile a busy feed. */
function busyTurn(): Script {
  return Array.from({ length: 300 }, (_, i) => [
    say(`Message ${i} done.`),
    tool('Read', 'read', `Read src/file${i}.ts`, {}, 65),
  ]).flat();
}

/** The sessions the mock starts with. */
export function scenes(): Scene[] {
  const hours = (h: number) => new Date(Date.now() - h * 3_600_000).toISOString();
  const info = (sessionId: string, title: string, cwd: string, h: number, tags: string[]) => ({
    sessionId,
    title,
    cwd,
    updatedAt: hours(h),
    _meta: { rho: { tags } },
  });
  return [
    {
      info: info('mermaid', 'Mermaid diagrams in the web client', '/home/oliver/private/rho', 0.1, [
        'project:rho',
      ]),
      history: [mermaidTurn(), themeTurn()],
      tasks: [
        {
          id: '1',
          title: 'Serve the web client',
          started: Date.now() - 754_000,
          last: '➜  Local:   http://localhost:4300/',
        },
        {
          id: '2',
          title: 'Run all tests',
          started: Date.now() - 95_000,
          last: 'test sessions::load_replays ... ok',
        },
      ],
    },
    {
      // Many chunks, to try scrolling up through deferred chunks while a turn streams.
      info: info('long', 'A long session', '/home/oliver/private/rho', 0.15, ['project:rho']),
      history: Array.from({ length: 8 }, (_, i) => {
        const turn = i % 2 ? themeTurn() : mermaidTurn();
        const title = ['Draw mermaid diagrams', '', 'Match the theme', '', '', 'A long session'][i];
        return title ? titled(title, turn) : turn;
      }),
      live: { prompt: 'Fix the colours of sequence diagram notes.', script: longTurn() },
    },
    {
      // About 200 items; a prompt with "busy" adds two items every 100 ms, for profiling.
      info: info('busy', 'A busy session', '/home/oliver/private/rho', 0.16, ['project:rho']),
      history: Array.from({ length: 36 }, (_, i) => (i % 2 ? themeTurn() : mermaidTurn())),
    },
    {
      info: info('running', 'Diagram notes in dark mode', '/home/oliver/private/rho', 0.2, [
        'project:rho',
      ]),
      history: [],
      live: {
        prompt: 'Fix the colours of sequence diagram notes in dark mode.',
        script: longTurn(),
      },
    },
    {
      info: info(
        'questions',
        'Review profile and contact sync',
        '/home/oliver/github/player-api',
        0.5,
        ['work'],
      ),
      history: [
        [
          prompt('Review the profile edit endpoint and the contact sync.'),
          read('src/player/me.go', 'func PatchMe() {}'),
        ],
      ],
      live: { prompt: '', script: questionTurn() },
    },
    {
      info: info('plan', 'Plan: mermaid diagrams', '/home/oliver/private/rho', 1, ['project:rho']),
      history: [[prompt('Plan support for mermaid diagrams in the web client.')]],
      live: { prompt: '', script: planTurn() },
    },
    {
      info: info('api', 'Summarize ticket STAR-1234', '/tmp/api', 3, [
        'api',
        'user:bob',
        'preset:summary',
      ]),
      history: [
        [prompt('Summarize STAR-1234.'), say('The ticket asks for a retry on 429 responses.')],
      ],
    },
    {
      info: info('stopped', 'Run the sessions tests', '/home/oliver/private/rho', 2, [
        'project:rho',
      ]),
      history: [
        [
          prompt('Run the full cargo test suite.'),
          think('The whole workspace takes a few minutes.'),
          bash('cargo test --workspace', 'Run all tests', ['   Compiling rho v0.1.0'], 3000),
          notice('Interrupted by the user', undefined, false, true),
        ],
        [
          prompt('Only the sessions tests, please.'),
          bash('cargo test --test sessions', 'Run sessions tests', ['running 17 tests'], 2500),
          notice('rho stopped during this turn', 'Its open tool calls were ended.', false, true),
        ],
      ],
    },
    {
      info: info(
        'agent',
        'API runs stay running after a restart',
        '/home/oliver/private/rho',
        0.05,
        ['project:rho'],
      ),
      history: [
        [
          prompt('After a restart, some API runs still say running. Find out why.'),
          grep('fn finish', 'rho/src/features/api/runs.rs:356'),
          ...agentCall('Find who finishes API runs', 'agent-child'),
          say('Two agents check the web client and the restart path.'),
        ],
      ],
      live: {
        prompt: 'Check the restart path once more.',
        script: [
          think('Another agent can read the store code.'),
          ...agentCall('Review the restart path', 'agent-child', 5),
        ],
      },
      tasks: [
        {
          id: '1',
          title: 'Check how the web shows run status',
          started: Date.now() - 40_000,
          last: 'Read session-state.ts',
          session: 'agent-child',
        },
        { id: '2', title: 'Run all tests', started: Date.now() - 95_000, last: 'test ok' },
      ],
    },
    {
      info: info('agent-child', 'Find who finishes API runs', '/home/oliver/private/rho', 0.06, [
        'project:rho',
        'agent',
        'parent:agent',
      ]),
      history: [
        [
          prompt(
            'In /home/oliver/private/rho, find every call of `finish_api_run` and what marks running runs failed after a restart. Give file:line and say what you did not check.',
          ),
          grep('finish_api_run', 'rho/src/features/api/runs.rs:356'),
          read('rho/src/features/api/runs.rs', 'fn finish_api_run() {}'),
          say(AGENT_ANSWER),
        ],
      ],
    },
    {
      info: info('idle', 'Empty session', '/home/oliver/private/rho', 30, []),
      history: [],
    },
  ];
}
