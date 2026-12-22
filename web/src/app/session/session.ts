import {
  afterNextRender,
  afterRenderEffect,
  Component,
  computed,
  DestroyRef,
  effect,
  ElementRef,
  inject,
  input,
  linkedSignal,
  resource,
  signal,
  untracked,
  viewChild,
} from '@angular/core';
import { NgTemplateOutlet } from '@angular/common';
import { RouterLink } from '@angular/router';
import * as acp from '@agentclientprotocol/sdk';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { MatProgressSpinnerModule } from '@angular/material/progress-spinner';
import { MatBottomSheet } from '@angular/material/bottom-sheet';
import { MatDialog } from '@angular/material/dialog';
import { MatToolbarModule } from '@angular/material/toolbar';
import { Acp, Ask, Opened } from '../acp';
import { Diagram, loadHighlighter } from '../highlight';
import { valueOf } from '../resource';
import { DiagramViewer } from './diagram-viewer';
import { dir, pageTitle, recentSessions, tagsOf } from '../sessions/list';
import { AgentMessage } from './agent-message';
import { AskCard } from './ask-card';
import { Composer, Image } from './composer';
import { FooterActions } from './footer-actions';
import { ContextUsage } from './context-usage';
import { ChatMessage } from './message';
import { modelName, SelectOption } from './options';
import { QueuedList } from './queued-list';
import { SessionSwitcher } from './session-switcher';
import { SettingsSheet } from './settings-sheet';
import { TaskTab } from './task-tab';
import { imageRefs, rhoTool } from './session-state';
import { LazyImage } from './lazy-image';
import { groupSteps } from './step-groups';
import { Steps } from './steps';
import { endsTurn } from './tool-body';
import { ToolCard } from './tool-card';
import { EventLine } from './event';
import { Working } from './working';

/** The open session: loads it from rho and passes its state to the parts. */
@Component({
  selector: 'app-session',
  imports: [
    RouterLink,
    AgentMessage,
    AskCard,
    ChatMessage,
    Composer,
    ContextUsage,
    QueuedList,
    SessionSwitcher,
    Steps,
    TaskTab,
    ToolCard,
    LazyImage,
    EventLine,
    Working,
    MatButtonModule,
    MatIconModule,
    MatProgressSpinnerModule,
    MatToolbarModule,
    NgTemplateOutlet,
  ],
  templateUrl: './session.html',
  styleUrl: './session.scss',
  host: {
    '(window:resize)': 'checkKeyboard()',
    '(document:focusin)': 'checkKeyboard()',
    '(document:focusout)': 'checkKeyboard()',
    '(document:visibilitychange)': 'checkVisible()',
    '(diagram)': 'openDiagram($any($event).detail)',
  },
})
export class Session {
  /** Route parameter. */
  readonly id = input.required<string>();

  protected readonly acp = inject(Acp);

  /** Kept in localStorage per session, so it survives a reload. */
  protected readonly draft = linkedSignal(() => localStorage.getItem(draftKey(this.id())) ?? '');
  /** Attached to the draft; not kept over a reload. */
  protected readonly images = linkedSignal<string, Image[]>({
    source: this.id,
    computation: () => [],
  });

  protected readonly commands = computed(() => this.shown()?.state.commands() ?? []);
  /** Synchronous, unlike a resource: a session opened before shows at once. */
  protected readonly opened = computed(() => {
    const agent = this.acp.agent();
    return agent && this.acp.session(agent, this.id());
  });
  /** What the view shows: the last loaded state while offline or reloading. */
  protected readonly shown = linkedSignal<
    { id: string; opened: Opened | undefined; loading: boolean | undefined },
    Opened | undefined
  >({
    source: () => {
      const opened = this.opened();
      return { id: this.id(), opened, loading: opened?.loading() };
    },
    computation: ({ id, opened }, prev) =>
      keepShown(opened, prev?.source.id === id ? prev.value : undefined),
  });
  /** Offline, or the view shows history from a lost connection. */
  protected readonly reconnecting = computed(
    () => this.acp.status() !== 'online' || (!!this.shown() && this.shown() !== this.opened()),
  );
  /** Loaded without error: rho takes prompts for it. */
  protected readonly ready = computed(() => {
    const o = this.opened();
    return !!o && !o.loading() && !o.error();
  });

  /** The page is shown, not in a hidden tab or behind a locked screen. */
  private readonly visible = signal(!document.hidden);

  protected checkVisible() {
    this.visible.set(!document.hidden);
  }

  /** For the switcher; reloaded each time it opens. */
  protected readonly sessions = resource({
    params: () => this.acp.agent(),
    loader: ({ params: agent }) => this.acp.listSessions(agent),
  });
  /** The other sessions, for `@` mentions in the composer. */
  protected readonly others = computed(() =>
    (valueOf(this.sessions) ?? []).filter((s) => s.sessionId !== this.id()),
  );
  /** For the switcher. */
  protected readonly recent = computed(() =>
    recentSessions(valueOf(this.sessions) ?? [], this.id()),
  );

  /**
   * The entries, steps grouped, in chunks of `CHUNK` items, keyed per session
   * so the switcher does not reuse a rendered chunk. Only the chunks with the
   * last `CHUNK` items render at once, the older ones when scrolled to: `@defer`
   * keeps them once shown.
   */
  protected readonly chunks = computed(() => {
    const items = this.items();
    const id = this.id();
    const chunks = [];
    for (let start = 0; start < items.length; start += CHUNK) {
      const end = start + CHUNK;
      chunks.push({
        key: `${id}:${start}`,
        items: items.slice(start, end),
        eager: end > items.length - CHUNK,
      });
    }
    return chunks;
  });

  protected readonly items = computed(() => groupSteps(this.shown()?.state.entries() ?? []));

  /** The steps the running turn works on, unless it waits for an answer. */
  protected readonly live = computed(() => {
    const last = this.items().at(-1);
    return this.running() && !this.asks().length && last?.kind === 'steps' ? last : undefined;
  });

  /** The line of a turn that ended early, while it is the last thing and nothing runs: it offers Continue. */
  protected readonly stopped = computed(() => {
    const last = this.items().at(-1);
    return !this.running() && last?.kind === 'event' && endsTurn(last.tool.call())
      ? last
      : undefined;
  });

  /** Sends a prompt so the model goes on where the turn stopped. */
  protected continueTurn() {
    if (!this.ready()) return;
    void this.acp.prompt(this.id(), 'Continue.', []);
    this.scrollToEnd();
  }

  /** Running background tasks, shown as a tab on the composer. */
  protected readonly tasks = computed(() => this.opened()?.state.tasks() ?? []);

  /** Typed while a turn ran; sent after it, see `Acp.prompt`. */
  protected readonly queued = computed(
    () =>
      this.opened()
        ?.state.queue()
        .map((q) => q.text) ?? [],
  );

  protected readonly asks = computed(() =>
    this.acp.asks().filter((a) => a.sessionId === this.id()),
  );

  /** The tool call a permission request is about, e.g. a gated `git commit`. */
  protected askedCall(a: Ask) {
    return a.kind === 'permission'
      ? this.opened()?.state.call(a.request.toolCall.toolCallId)
      : undefined;
  }

  private readonly sheet = inject(MatBottomSheet);
  /** Buttons in the composer's place, e.g. in comment mode. */
  protected readonly footerActions = inject(FooterActions).shown;

  /** The session's tags; they come from the session list. */
  private readonly tags = computed(() => {
    const info = valueOf(this.sessions)?.find((s) => s.sessionId === this.id());
    return info ? tagsOf(info) : [];
  });

  protected readonly title = computed(() => this.shown()?.state.title() ?? 'Session');

  /** The on-screen keyboard is open: the title bar gives the messages its room (ADR 0093). */
  protected readonly keyboard = signal(false);

  /**
   * shortcut: guesses from a focused field and a window much shorter than the screen
   * (the viewport resizes with the keyboard); use the VirtualKeyboard API if it misfires.
   */
  protected checkKeyboard() {
    // focusout comes before the next field's focusin, so look once focus has settled.
    setTimeout(() => {
      const field = !!document.activeElement?.matches('textarea, input:not([type=checkbox])');
      const touch = matchMedia('(pointer: coarse)').matches;
      this.keyboard.set(field && touch && innerHeight < screen.height * 0.75);
    });
  }

  private readonly dialog = inject(MatDialog);

  /** The images of a finished ShowImage call, shown without a card; undefined for a card. */
  protected shownImages(call: acp.ToolCall) {
    if (rhoTool(call) !== 'ShowImage' || call.status !== 'completed') return undefined;
    const refs = imageRefs(call);
    return refs.length ? refs : undefined;
  }

  protected openDiagram(diagram: Diagram) {
    this.dialog.open(DiagramViewer, {
      data: diagram,
      width: '100vw',
      height: '100%',
      maxWidth: '100vw',
      maxHeight: '100%',
      panelClass: 'full-screen',
      autoFocus: false,
    });
  }

  protected closeKeyboard() {
    (document.activeElement as HTMLElement | null)?.blur();
  }
  protected readonly cwd = computed(() => this.shown()?.state.cwd() ?? '');
  /** Profile, model and thinking, changed from the title's menu. */
  protected readonly options = computed(() =>
    (this.shown()?.state.options() ?? []).filter((o): o is SelectOption => o.type === 'select'),
  );
  /** Shown under the title, after the project. */
  protected readonly model = computed(() => modelName(this.options()));
  private readonly project = computed(() =>
    this.tags()
      .find((t) => t.startsWith('project:'))
      ?.slice(8),
  );
  /** The project, else the last part of the directory (ADR 0093). */
  protected readonly where = computed(() => this.project() || dir(this.cwd()));

  protected readonly usage = computed(() => {
    const u = this.shown()?.state.usage();
    return u && u.size > 0 ? u : undefined;
  });

  /** rho refuses prompts while a run of its API or a sub agent's run is active. */
  private readonly apiRun = computed(() => !!this.opened()?.state.apiRun());
  protected readonly locked = computed(() => {
    if (!this.apiRun()) return undefined;
    return this.parent() ? 'Agent run in progress' : 'API run in progress';
  });

  /** The session that started this sub agent (ADR 0095), from its `parent:` tag. */
  protected readonly parent = computed(() => {
    const id = this.tags()
      .find((t) => t.startsWith('parent:'))
      ?.slice(7);
    if (!id) return undefined;
    const info = valueOf(this.sessions)?.find((s) => s.sessionId === id);
    return { id, title: info?.title || 'another session' };
  });

  /** A sub agent's first prompt: the brief its parent wrote. */
  protected readonly brief = computed(() => {
    const state = this.shown()?.state;
    if (!this.parent() || !state || state.earlier()) return undefined;
    return state.entries().find((e) => e.kind === 'user');
  });

  protected briefText(text: string) {
    return `**From ${this.parent()!.title}**\n\n${text}`;
  }

  /** A turn runs, so a send goes to rho's queue. */
  protected readonly running = computed(
    () => this.acp.prompting().has(this.id()) || !!this.opened()?.state.running(),
  );

  /**
   * The list follows new output while true: scrolling up clears it, reaching the
   * end sets it again. Shows the jump button when false.
   */
  protected readonly atBottom = signal(true);
  /**
   * The message list. While `atBottom`, a ResizeObserver keeps it at the end when
   * output arrives or the list shrinks; scrolled up, the browser's scroll anchoring
   * holds the reading position. Not `column-reverse`: it re-runs pre-paint for the
   * whole list every frame.
   */
  private readonly scroller = viewChild.required<ElementRef<HTMLElement>>('scroller');

  constructor() {
    const destroyRef = inject(DestroyRef);
    effect(() => {
      const [key, draft] = [draftKey(this.id()), this.draft()];
      if (draft) localStorage.setItem(key, draft);
      else localStorage.removeItem(key);
    });
    // On opening, at the end of a turn and when the page is shown again (ADR 0096).
    effect(() => {
      const id = this.id();
      if (this.visible() && this.ready() && !this.running())
        untracked(() => void this.acp.seen(id));
    });
    // The project tag comes from the session list, the directory from the open session.
    effect(() => (document.title = pageTitle(this.tags(), this.cwd())));
    destroyRef.onDestroy(() => (document.title = 'rho'));
    // The switcher keeps this component: start the next session at its end.
    afterRenderEffect(() => {
      this.id();
      untracked(() => {
        const el = this.scroller().nativeElement;
        this.atBottom.set(true);
        el.scrollTop = el.scrollHeight;
      });
    });
    afterNextRender(() => {
      void loadHighlighter(); // in the background, not waited for
      const el = this.scroller().nativeElement;
      let last = el.scrollTop;
      const onScroll = () => {
        if (el.scrollHeight - el.clientHeight - el.scrollTop < 2) this.atBottom.set(true);
        // Only the user scrolls up: following output and the jump button scroll down.
        else if (el.scrollTop < last) this.atBottom.set(false);
        last = el.scrollTop;
      };
      const follow = new ResizeObserver(() => {
        if (this.atBottom()) el.scrollTop = el.scrollHeight;
      });
      follow.observe(el); // the keyboard or the composer resize the list
      follow.observe(el.firstElementChild!); // `main`, which grows with output
      el.addEventListener('scroll', onScroll, { passive: true });
      destroyRef.onDestroy(() => {
        el.removeEventListener('scroll', onScroll);
        follow.disconnect();
      });
    });
  }

  protected showEarlier() {
    void this.acp.earlier(this.id());
  }

  /** Jumps to the end, which then follows new output by itself. */
  protected scrollToEnd() {
    this.atBottom.set(true);
    // Wait a few frames so a closing keyboard has resized the list first.
    const el = this.scroller().nativeElement;
    const wait = (frames: number) =>
      frames
        ? requestAnimationFrame(() => wait(frames - 1))
        : el.scrollTo({ top: el.scrollHeight, behavior: 'smooth' });
    wait(3);
  }

  /** Sends the draft, or queues it while a turn runs. */
  protected send() {
    const text = this.draft().trim();
    const images = this.images();
    // rho queues text only, so images wait for the turn to end.
    if (!this.ready() || (!text && !images.length) || (images.length && this.running())) return;
    this.draft.set('');
    this.images.set([]);
    if (this.running()) {
      void this.acp.enqueue(this.id(), text);
    } else {
      void this.acp.prompt(this.id(), text, images);
      this.scrollToEnd();
    }
  }

  protected unqueue(index: number) {
    const queued = this.opened()?.state.queue()[index];
    if (queued) void this.acp.unqueue(this.id(), queued.id);
  }

  protected steer(index: number) {
    const queued = this.opened()?.state.queue()[index];
    if (queued) void this.acp.steerQueued(this.id(), queued.id);
  }

  protected sendNow(index: number) {
    const queued = this.opened()?.state.queue()[index];
    if (!queued) return;
    void this.acp.sendNow(this.id(), queued.id, queued.text);
    this.scrollToEnd();
  }

  /** Title, directory and settings in a bottom sheet. */
  protected openSettings() {
    this.sheet.open(SettingsSheet, {
      data: {
        title: this.title,
        cwd: this.cwd,
        project: this.project,
        options: this.options,
        set: (option: SelectOption, value: string) => void this.setOption(option, value),
      },
    });
  }

  protected async setOption(option: SelectOption, value: string) {
    const agent = this.acp.agent();
    const state = this.opened()?.state;
    if (!agent || !state) return;
    try {
      const res = await agent.request(acp.methods.agent.session.setConfigOption, {
        sessionId: this.id(),
        configId: option.id,
        value,
      });
      state.options.set(res.configOptions);
    } catch (e) {
      this.acp.report(e);
    }
  }

  protected cancel() {
    this.acp.cancel(this.id());
  }
}

/**
 * The session to show: the open one, unless it is gone (offline) or still
 * reloading after a reconnect and `old`, shown before, has its history.
 */
export function keepShown(opened: Opened | undefined, old: Opened | undefined) {
  return opened && !(opened.loading() && old && !old.loading()) ? opened : old;
}

/** Items per chunk of the chat, see `Session.chunks`. */
const CHUNK = 20;

function draftKey(sessionId: string) {
  return `rho.draft.${sessionId}`;
}
