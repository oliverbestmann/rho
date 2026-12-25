import {
  afterNextRender,
  Component,
  computed,
  DestroyRef,
  effect,
  ElementRef,
  inject,
  Injector,
  input,
  linkedSignal,
  resource,
  signal,
  untracked,
  viewChild,
} from '@angular/core';
import { NgTemplateOutlet } from '@angular/common';
import { Router } from '@angular/router';
import * as acp from '@agentclientprotocol/sdk';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { MatProgressSpinnerModule } from '@angular/material/progress-spinner';
import { MatBottomSheet } from '@angular/material/bottom-sheet';
import { MatDialog } from '@angular/material/dialog';
import { Acp, Ask, Opened } from '../acp';
import { Diagram, loadHighlighter } from '../highlight';
import { valueOf } from '../resource';
import { DiagramViewer } from './diagram-viewer';
import {
  dir,
  forkedFrom,
  pageTitle,
  recentSessions,
  tagsOf,
  taskId,
  taskOf,
} from '../sessions/list';
import { AskCard } from './ask-card';
import { Composer, Upload } from './composer';
import { FollowEnd } from './follow-end';
import { FooterActions } from './footer-actions';
import { screenKeyboard } from './keyboard';
import { modelName, SelectOption } from './options';
import { QueuedList } from './queued-list';
import type { Queued } from './session-state';
import { SessionToolbar } from './session-toolbar';
import { SettingsSheet } from './settings-sheet';
import { TaskTab } from './task-tab';
import { TitlePill } from './title-pill';
import { Uploads } from './uploads';
import { placeTitles, Title } from './titles';
import { Brief, Transcript } from './transcript';
import { groupSteps } from './step-groups';
import { endsTurn } from './tool-body';
import { Working } from './working';

/** The open session: loads it from rho and passes its state to the parts. */
@Component({
  selector: 'app-session',
  imports: [
    AskCard,
    Composer,
    FollowEnd,
    MatButtonModule,
    MatIconModule,
    MatProgressSpinnerModule,
    NgTemplateOutlet,
    QueuedList,
    SessionToolbar,
    TaskTab,
    TitlePill,
    Transcript,
    Working,
  ],
  templateUrl: './session.html',
  styleUrl: './session.scss',
  host: {
    '(document:visibilitychange)': 'checkVisible()',
    '(diagram)': 'openDiagram($any($event).detail)',
  },
})
export class Session {
  /** Route parameter. */
  readonly id = input.required<string>();

  protected readonly acp = inject(Acp);

  /** The session and title this shows, if it is an earlier task (ADR 0099): read-only in rho. */
  private readonly task = computed(() => taskOf(this.id()));

  /** Kept in localStorage per session, so it survives a reload. */
  protected readonly draft = linkedSignal(() => localStorage.getItem(draftKey(this.id())) ?? '');
  /** Attached to the draft, sent as paths in the text (ADR 0101). */
  private readonly uploads = inject(Uploads);
  protected readonly files = computed(() => this.uploads.of(this.id()));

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
    if (this.ready() && !this.busy()) void this.prompt('Continue.');
  }

  /** Running background tasks, shown as a tab on the composer. */
  protected readonly tasks = computed(() => this.opened()?.state.tasks() ?? []);

  /** Typed while a turn ran; sent after it, see `Acp.send`. */
  protected readonly queued = computed(() => this.opened()?.state.queue() ?? []);

  protected readonly asks = computed(() =>
    this.acp.asks().filter((a) => a.sessionId === this.id()),
  );

  /** Says to screen readers that the turn waits. */
  protected readonly waiting = computed(() => {
    const ask = this.asks()[0];
    if (!ask) return '';
    return ask.kind === 'form' ? 'Question waiting' : 'Approval waiting';
  });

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
    const id = this.task()?.sessionId ?? this.id();
    const info = valueOf(this.sessions)?.find((s) => s.sessionId === id);
    return info ? tagsOf(info) : [];
  });

  protected readonly title = computed(() => this.shown()?.state.title() ?? 'Session');

  /** The on-screen keyboard is open: the title bar gives the messages its room (ADR 0093). */
  protected readonly keyboard = screenKeyboard();

  private readonly dialog = inject(MatDialog);

  protected openDiagram(diagram: Diagram) {
    this.dialog.open(DiagramViewer, {
      data: diagram,
      width: '100vw',
      height: '100%',
      maxWidth: '100vw',
      maxHeight: '100%',
      panelClass: 'full-screen',
      ariaLabel: 'Full screen view',
      autoFocus: false,
      closeOnNavigation: false, // see `closeFirst`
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
    return id && !this.task() ? { id, title: this.titleOf(id) } : undefined;
  });

  /** The session this one is a fork of (ADR 0098). */
  protected readonly forkedFrom = computed(() => {
    const info = valueOf(this.sessions)?.find((s) => s.sessionId === this.id());
    const id = info && forkedFrom(info);
    return id ? { id, title: this.titleOf(id) } : undefined;
  });

  /** The session this is an earlier task of (ADR 0099). */
  protected readonly earlierIn = computed(() => {
    const id = this.task()?.sessionId;
    return id ? { id, title: this.titleOf(id) } : undefined;
  });

  private titleOf(sessionId: string) {
    const info = valueOf(this.sessions)?.find((s) => s.sessionId === sessionId);
    return info?.title || 'another session';
  }

  /** The titles the model set, oldest first (ADR 0098). */
  protected readonly titles = linkedSignal<string, Title[]>({
    source: this.id,
    computation: () => [],
  });
  protected readonly places = computed(() =>
    placeTitles(this.shown()?.state.entries() ?? [], this.titles()),
  );
  /** The titles with a line in the feed. */
  protected readonly placed = computed(
    () => new Set([...this.places().values()].map((t) => t.seq)),
  );
  protected readonly jumpedTo = signal<Title | undefined>(undefined);

  /** For `Transcript.older`. */
  protected readonly older = linkedSignal<string, number[]>({
    source: this.id,
    computation: () => [],
  });

  private async earlier(more?: number) {
    const id = this.id();
    const before = this.items().length;
    await this.acp.earlier(id, more);
    const added = this.items().length - before;
    if (this.id() === id && added > 0) this.older.update((sizes) => [added, ...sizes]);
  }

  /** Loads older messages above the ones shown, which stay where they are. */
  protected async showEarlier() {
    const first = this.host.querySelector('app-transcript > *');
    const top = first?.getBoundingClientRect().top ?? 0;
    await this.earlier();
    // Browsers do not hold the position of a list that is scrolled to its start.
    afterNextRender(
      () => {
        if (first?.isConnected) this.follow().by(first.getBoundingClientRect().top - top);
      },
      { injector: this.injector },
    );
  }

  /** Scrolls to a title's line; loads older messages from the browser's copy until it is there. */
  protected async jumpTo(seq: number) {
    const id = this.id();
    const state = this.shown()?.state;
    // Each load reads all from the end again, so they grow.
    for (let more = 50; !this.placed().has(seq) && state?.earlier(); more *= 2) {
      const before = state.entries().length;
      await this.earlier(more);
      if (this.id() !== id || state.entries().length <= before) return;
    }
    this.jumpedTo.set([...this.places().values()].find((t) => t.seq === seq));
    this.follow().show(`[data-title="${seq}"]`);
  }

  private readonly router = inject(Router);
  private readonly injector = inject(Injector);
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;

  /** Opens the part under a title on its own. */
  protected openTask(seq: number) {
    void this.router.navigate(['/session', taskId(this.id(), seq)]);
  }

  /** Sessions with a prompt that rho did not take yet. */
  private readonly sending = signal<string[]>([]);
  /** The prompt is on its way to rho; the composer keeps it until rho has it. */
  protected readonly busy = computed(() => this.sending().includes(this.id()));
  /** The earlier task gets its first prompt: a fork is made for it. */
  protected readonly forking = computed(() => this.busy() && !!this.task());

  /**
   * Sends a prompt to the session; one to an earlier task goes to a new fork,
   * shown instead. Whether rho has it, or it is the fork's draft.
   */
  private async prompt(text: string) {
    const id = this.id();
    const task = this.task();
    this.follow().toEnd();
    this.sending.update((ids) => [...ids, id]);
    const sent = task ? await this.continueTask(id, task, text) : await this.acp.send(id, text);
    this.sending.update((ids) => ids.filter((i) => i !== id));
    return sent;
  }

  private async continueTask(id: string, task: { sessionId: string; seq: number }, text: string) {
    const fork = await this.acp.fork(task.sessionId, task.seq, text);
    if (!fork) return false;
    if (!fork.sent) localStorage.setItem(draftKey(fork.id), text);
    // The user may have gone elsewhere meanwhile.
    if (this.destroyed || this.id() !== id) return true;
    this.sessions.reload();
    void this.router.navigate(['/session', fork.id], { replaceUrl: true });
    return true;
  }

  private destroyed = false;

  /** A sub agent's first prompt: the brief its parent wrote. */
  protected readonly brief = computed<Brief | undefined>(() => {
    const parent = this.parent();
    const state = this.shown()?.state;
    if (!parent || !state || state.earlier()) return undefined;
    const entry = state.entries().find((e) => e.kind === 'user');
    if (entry?.kind !== 'user') return undefined;
    return { entry, text: `**From ${parent.title}**\n\n${entry.text()}` };
  });

  /** A turn runs, so a send goes to rho's queue. */
  protected readonly running = computed(() => !!this.opened()?.state.running());

  private readonly follow = viewChild.required(FollowEnd);

  constructor() {
    const destroyRef = inject(DestroyRef);
    effect(() => {
      const [key, draft] = [draftKey(this.id()), this.draft()];
      if (draft) localStorage.setItem(key, draft);
      else localStorage.removeItem(key);
    });
    // What an earlier task shows may change, and rho keeps it only for this page.
    effect((onCleanup) => {
      const id = this.id();
      if (this.task()) onCleanup(() => this.acp.closeTask(id));
    });
    // On opening, at the end of a turn and when the page is shown again (ADR 0096).
    effect(() => {
      const id = this.id();
      if (!this.task() && this.visible() && this.ready() && !this.running())
        untracked(() => void this.acp.seen(id));
    });
    // On opening, when the model set a title, and at the end of a turn.
    effect(() => {
      const id = this.id();
      this.title();
      this.running();
      if (!this.ready() || this.task()) return;
      untracked(async () => {
        const titles = await this.acp.titles(id);
        if (this.id() === id) this.titles.set(titles);
      });
    });
    // The project tag comes from the session list, the directory from the open session.
    effect(() => (document.title = pageTitle(this.tags(), this.cwd())));
    destroyRef.onDestroy(() => {
      document.title = 'rho';
      this.destroyed = true;
    });
    afterNextRender(() => loadHighlighter().catch(() => {})); // in the background, not waited for
  }

  /** Uploads `files` for the draft; one that fails is dropped. */
  protected upload(files: File[]) {
    const attached = this.files();
    for (const file of files) {
      const pending: Upload = { file };
      attached.update((all) => [...all, pending]);
      void this.acp.upload(file).then((path) => {
        // Not there anymore if it was removed.
        attached.update((all) =>
          all.flatMap((f) => (f !== pending ? [f] : path ? [{ ...f, path }] : [])),
        );
      });
    }
  }

  /** Sends the draft, or queues it while a turn runs. */
  protected async send() {
    const [id, attached, draft] = [this.id(), this.files(), this.draft()];
    const files = attached();
    if (this.busy() || files.some((f) => !f.path)) return;
    const paths = files.map((f) => `- \`${f.path}\``).join('\n');
    const text = [draft.trim(), paths && `Uploaded files:\n${paths}`].filter(Boolean).join('\n\n');
    if (!this.ready() || !text) return;
    // Refused, like `/cwd:change` during a turn, or no connection: it stays in the composer.
    if (!(await this.prompt(text))) return;
    attached.update((all) => all.filter((f) => !files.includes(f)));
    // What was typed meanwhile stays, also if another session or page shows now.
    const rest = (now: string) => (now.startsWith(draft) ? now.slice(draft.length) : now);
    if (this.id() === id && !this.destroyed) this.draft.update(rest);
    else {
      const key = draftKey(id);
      const left = rest(localStorage.getItem(key) ?? '');
      if (left) localStorage.setItem(key, left);
      else localStorage.removeItem(key);
    }
  }

  protected sendNow(queued: Queued) {
    void this.acp.sendNow(this.id(), queued.id);
    this.follow().toEnd();
  }

  /** Title, directory and settings in a bottom sheet. */
  protected openSettings() {
    this.sheet.open(SettingsSheet, {
      ariaLabel: 'Session settings',
      closeOnNavigation: false, // see `closeFirst`
      data: {
        title: this.title,
        cwd: this.cwd,
        project: this.project,
        options: this.options,
        picked: computed(() => {
          const state = this.shown()?.state;
          return state?.running() ? state.picked() : {};
        }),
        set: (option: SelectOption, value: string) => void this.setOption(option, value),
      },
    });
  }

  protected async setOption(option: SelectOption, value: string) {
    const agent = this.acp.agent();
    const state = this.opened()?.state;
    if (!agent || !state) return;
    state.picked.update((p) => ({ ...p, [option.id]: value }));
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
    // Not a later pick of the same option.
    if (state.picked()[option.id] === value)
      state.picked.update((p) => ({ ...p, [option.id]: '' }));
  }
}

/**
 * The session to show: the open one, unless it is gone (offline) or still
 * reloading after a reconnect and `old`, shown before, has its history.
 */
export function keepShown(opened: Opened | undefined, old: Opened | undefined) {
  return opened && !(opened.loading() && old && !old.loading()) ? opened : old;
}

function draftKey(sessionId: string) {
  return `rho.draft.${sessionId}`;
}
