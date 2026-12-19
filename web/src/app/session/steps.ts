import {
  afterNextRender,
  afterRenderEffect,
  Component,
  computed,
  effect,
  ElementRef,
  inject,
  Injector,
  input,
  signal,
  WritableSignal,
} from '@angular/core';
import { NgTemplateOutlet } from '@angular/common';
import { RouterLink } from '@angular/router';
import type * as acp from '@agentclientprotocol/sdk';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { MatProgressSpinnerModule } from '@angular/material/progress-spinner';
import { Acp } from '../acp';
import { HighlightCode } from '../highlight';
import { MarkdownPipe } from '../markdown';
import { LazyImage } from './lazy-image';
import { AgentProgress, agentResult, Entry, imageRefs, rhoTool } from './session-state';
import { TerminalView } from './terminal';
import { endsTurn, hasBody, isNotice, toolIcon, toolLogo, ToolBodyPipe } from './tool-body';

/** A thinking block or a tool call: one step of a turn. */
export type Step =
  { kind: 'thought'; text: WritableSignal<string>; at?: number } | Extract<Entry, { kind: 'tool' }>;

/**
 * The entries of a session, with the steps between two messages as one group
 * (ADR 0093); `end`: when the entry after the group started.
 */
export type Item =
  | Entry
  | { kind: 'steps'; steps: Step[]; end?: number }
  /** A notice from rho between messages, shown as a thin line. */
  | { kind: 'event'; tool: Extract<Entry, { kind: 'tool' }> };

/**
 * Groups the steps between messages. ShowImage and ShareFile stay single
 * tool cards: they are there to be seen.
 */
export function groupSteps(entries: Entry[]): Item[] {
  const items: Item[] = [];
  for (const entry of entries) {
    // A notice during a turn stays in its group; between messages, or ending a turn, it is an event line.
    if (entry.kind === 'tool' && isNotice(entry.call())) {
      const last = items.at(-1);
      if (last?.kind === 'steps' && !endsTurn(entry.call())) last.steps.push(entry);
      else items.push({ kind: 'event', tool: entry });
      continue;
    }
    if (entry.kind !== 'thought' && (entry.kind !== 'tool' || shownAlone(entry.call()))) {
      const last = items.at(-1);
      if (last?.kind === 'steps' && 'at' in entry) last.end = entry.at;
      items.push(entry);
      continue;
    }
    const step = entry as Step;
    const last = items.at(-1);
    if (last?.kind === 'steps') last.steps.push(step);
    else items.push({ kind: 'steps', steps: [step] });
  }
  return items;
}

function shownAlone(call: acp.ToolCall) {
  const tool = rhoTool(call);
  return tool === 'ShowImage' || tool === 'ShareFile';
}

/** A duration as the steps show it: "0.2 s", "21 s", "1 min 52 s". */
export function duration(ms: number) {
  const s = Math.max(0, ms) / 1000;
  if (s < 1) return `${s.toFixed(1)} s`;
  if (s < 60) return `${Math.round(s)} s`;
  const whole = Math.round(s);
  return `${Math.floor(whole / 60)} min ${whole % 60} s`;
}

/** Icons for the tools of a sub agent's steps, which come as names only. */
const KID_ICONS: Record<string, string> = {
  Read: 'description',
  ReadImage: 'image',
  Grep: 'search',
  Glob: 'search',
  Bash: 'terminal',
  SubmitResult: 'data_object',
};

/** The Material icon of a step. */
function stepIcon(step: Step) {
  return step.kind === 'thought' ? 'psychology' : toolIcon(step.call());
}

/** The steps of a turn as one row; opened, a list where a tap shows a step's output. */
@Component({
  selector: 'app-steps',
  imports: [
    HighlightCode,
    LazyImage,
    MarkdownPipe,
    ToolBodyPipe,
    RouterLink,
    MatButtonModule,
    MatIconModule,
    MatProgressSpinnerModule,
    NgTemplateOutlet,
    TerminalView,
  ],
  template: `
    <!-- The newest thought's last lines, under the row or under the opened list (ADR 0093). -->
    <ng-template #tailBody let-t>
      @if (t.held) {
        <div class="label">Last thought</div>
      }
      <div class="lines">
        <div class="markdown" [innerHTML]="t.text | markdown"></div>
      </div>
    </ng-template>
    <button class="head" type="button" [attr.aria-expanded]="open()" (click)="toggleOpen()">
      <span class="stack" aria-hidden="true">
        @for (icon of icons(); track icon) {
          <span
            ><mat-icon>{{ icon }}</mat-icon></span
          >
        }
      </span>
      <span class="summary">
        <b>{{ steps().length }} {{ steps().length === 1 ? 'step' : 'steps' }}</b>
        @if (!open()) {
          · {{ title(steps().at(-1)!) }}
          @if (live() && took(steps().length - 1); as t) {
            · {{ t }}
          }
        } @else if (total(); as t) {
          · {{ t }}
        }
      </span>
      @if (live() && !open()) {
        <span class="pulse" aria-label="Running"></span>
      }
      <mat-icon class="chevron" [class.up]="open()">expand_more</mat-icon>
    </button>
    @if (!open()) {
      @if (tail(); as t) {
        <div class="tail" [class.held]="t.held" animate.leave="expand-leave">
          <ng-container *ngTemplateOutlet="tailBody; context: { $implicit: t }" />
        </div>
      }
    }
    @if (open()) {
      <ol animate.enter="expand-enter" animate.leave="expand-leave">
        @for (step of steps(); track $index) {
          @let shown = shownSteps().has(step);
          @let current = live() && $last;
          <li class="step" [class.open]="shown" [class.live]="current" [class.last]="$last">
            <button
              class="row"
              type="button"
              [disabled]="!hasOutput(step)"
              [attr.aria-expanded]="hasOutput(step) ? shown : null"
              (click)="toggle(step)"
            >
              <span
                class="dot"
                [class.failed]="failed(step)"
                [class.agent]="step.kind === 'tool' && isAgent(step.call())"
              >
                @if (step.kind === 'tool' && running(step.call())) {
                  <mat-spinner diameter="14" />
                } @else if (failed(step)) {
                  <mat-icon>error</mat-icon>
                } @else if (step.kind === 'tool' && logo(step.call()); as path) {
                  <svg viewBox="0 0 24 24" aria-hidden="true"><path [attr.d]="path" /></svg>
                } @else {
                  <mat-icon>{{ icon(step) }}</mat-icon>
                }
              </span>
              <span class="name">{{ title(step) }}</span>
              @if (current) {
                <span class="pulse" aria-label="Running"></span>
              }
              @if (took($index); as t) {
                <span class="time">{{ t }}</span>
              }
            </button>
            @if (step.kind === 'tool' && isReview(step.call()) && !asked(step.call())) {
              <a
                class="review"
                matIconButton
                aria-label="Open review"
                title="Open review"
                [routerLink]="['review', step.call().toolCallId]"
              >
                <mat-icon>rate_review</mat-icon>
              </a>
            }
          </li>
          @if (step.kind === 'tool' && running(step.call()) && step.agent(); as a) {
            <!-- A running sub agent's last steps (ADR 0095): four lines that do not grow. -->
            <li class="kids" [class.last]="$last">
              <div class="kid-list">
                <div class="kid more">
                  <span class="n">{{ earlier(a) }}</span>
                  <a class="open-agent" [routerLink]="['/session', a.session]"
                    >Open<mat-icon>open_in_new</mat-icon></a
                  >
                </div>
                @for (k of a.recent; track $index) {
                  <div class="kid" [class.now]="$last">
                    <mat-icon>{{ kidIcon(k.tool) }}</mat-icon>
                    <span class="n">{{ k.tool }} {{ short(k.title) }}</span>
                    @if ($last) {
                      <span class="pulse small" aria-label="Running"></span>
                    }
                  </div>
                }
              </div>
            </li>
          }
          @if (shown) {
            <li
              class="output"
              [class.last]="$last"
              animate.enter="expand-enter"
              animate.leave="expand-leave"
            >
              @if (step.kind === 'thought') {
                <div class="markdown thought" [innerHTML]="step.text() | markdown"></div>
              } @else if (step.terminal() !== undefined) {
                <app-terminal [data]="step.terminal()!" />
              } @else {
                @let c = step.call();
                @let html = c | toolBody | markdown;
                <div class="markdown" [innerHTML]="html" [appHighlight]="html"></div>
                @for (ref of imageRefs(c); track ref.uri) {
                  <app-lazy-image [sessionId]="sessionId()" [image]="ref" />
                }
                @if (agentResult(c); as r) {
                  <div class="agent-foot">
                    @if (r.steps !== undefined) {
                      <span
                        >{{ r.steps }} {{ r.steps === 1 ? 'step' : 'steps' }} ·
                        {{ r.cost!.toFixed(2) }} USD</span
                      >
                    }
                    <a class="open-agent" [routerLink]="['/session', r.session]"
                      >Open<mat-icon>open_in_new</mat-icon></a
                    >
                  </div>
                }
              }
            </li>
          }
        }
        @if (tail(); as t) {
          @if (!shownSteps().has(t.step)) {
            <li class="tail in-row" [class.held]="t.held" animate.leave="expand-leave">
              <ng-container *ngTemplateOutlet="tailBody; context: { $implicit: t }" />
            </li>
          }
        }
      </ol>
    }
  `,
  styles: `
    :host {
      /* Lets the expand animation run to and from height: auto (Chromium; elsewhere it fades). */
      interpolate-size: allow-keywords;
      --ease: cubic-bezier(0.2, 0, 0, 1);
      display: block;
      align-self: flex-start;
      /* toggleOpen animates between the two widths. */
      width: fit-content;
      max-width: 100%;
      --speed: 150ms;
      border-radius: 20px;
      background: var(--mat-sys-surface-container);
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-medium);
      overflow: hidden;
    }
    :host(.open),
    :host(.live) {
      width: 100%;
    }
    :host(.open) {
      --speed: 200ms;
    }
    button {
      all: unset;
      box-sizing: border-box;
      display: flex;
      align-items: center;
      width: 100%;
      cursor: pointer;
      &:focus-visible {
        outline: 2px solid var(--mat-sys-primary);
        outline-offset: -2px;
      }
      &:disabled {
        cursor: default;
      }
    }
    .head {
      gap: 10px;
      height: 40px;
      padding: 0 8px 0 10px;
      transition-property: height, padding;
      transition-duration: var(--speed);
      transition-timing-function: var(--ease);
    }
    :host(.open) .head,
    :host(.live) .head {
      height: 44px;
      padding-left: 12px;
    }
    .stack {
      display: flex;
      flex: none;
      span {
        display: grid;
        place-items: center;
        width: 24px;
        height: 24px;
        margin-left: -6px;
        border-radius: 50%;
        background: var(--mat-sys-surface-container-high);
        box-shadow: 0 0 0 2px var(--mat-sys-surface-container);
        &:first-child {
          margin-left: 0;
        }
      }
      mat-icon {
        font-size: 14px;
        width: 14px;
        height: 14px;
      }
    }
    .summary {
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
      b {
        color: var(--mat-sys-on-surface);
        font-weight: 600;
      }
    }
    .chevron {
      flex: none;
      margin-left: auto;
      font-size: 20px;
      width: 20px;
      height: 20px;
      transition: rotate 200ms var(--ease);
      &.up {
        rotate: 180deg;
      }
    }
    /* animate.enter and animate.leave classes: opening and closing slide. */
    .expand-enter {
      overflow: clip;
      animation: expand 200ms var(--ease) both;
    }
    .expand-leave {
      overflow: clip;
      animation: expand 150ms var(--ease) reverse both;
    }
    @keyframes expand {
      from {
        height: 0;
        min-height: 0;
        padding-block: 0;
        opacity: 0;
      }
    }
    ol {
      /* Its lines do not widen a closed group while it opens or closes. */
      contain: inline-size;
      margin: 0;
      padding: 0 0 8px;
      list-style: none;
    }
    .pulse {
      flex: none;
      width: 8px;
      height: 8px;
      margin: 0 6px 0 auto;
      border-radius: 50%;
      background: var(--mat-sys-primary);
      box-shadow: 0 0 0 4px color-mix(in srgb, var(--mat-sys-primary) 22%, transparent);
      animation: pulse 1.4s ease-in-out infinite;
    }
    .pulse + .chevron {
      margin-left: 0;
    }
    @keyframes pulse {
      50% {
        opacity: 0.4;
      }
    }
    @media (prefers-reduced-motion: reduce) {
      .pulse,
      .expand-enter,
      .expand-leave {
        animation: none;
      }
      .head,
      .chevron {
        transition: none;
      }
    }
    /*
     * Grows to ten lines, newest at the bottom; then older lines fade out at the top.
     * The constructor keeps it from shrinking during the turn.
     */
    .tail {
      display: flex;
      flex-direction: column;
      justify-content: flex-end;
      max-height: calc(10 * 1.5em + 16px);
      margin: 0 12px 12px;
      padding: 8px 12px 8px 14px;
      box-sizing: border-box;
      overflow: hidden;
      border-radius: 12px;
      background: var(--mat-sys-surface-container-lowest);
      color: var(--mat-sys-on-surface-variant);
      font-size: 12.5px;
      line-height: 1.5;
      font-style: italic;
      .label {
        flex: none;
        margin-bottom: 2px;
        font-style: normal;
        font-size: 11px;
        font-weight: 500;
        letter-spacing: 0.02em;
        text-transform: uppercase;
        color: var(--mat-sys-outline);
      }
      .lines {
        display: flex;
        flex-direction: column;
        justify-content: flex-end;
        min-height: 0;
        overflow: hidden;
        &.full {
          mask-image: linear-gradient(transparent 0, #000 2.2em);
        }
      }
      &.held .lines {
        opacity: 0.55;
      }
      &.in-row {
        margin: 2px 12px 8px 44px;
      }
    }
    /* The timeline through the step icons, past opened output, ending at the last icon. */
    .step::before,
    .kids:not(.last)::before,
    .output:not(.last)::before {
      content: '';
      position: absolute;
      left: 25px;
      top: 0;
      bottom: 0;
      width: 2px;
      background: var(--mat-sys-outline-variant);
      opacity: 0.6;
    }
    .step {
      position: relative;
      display: flex;
      align-items: center;
      color: var(--mat-sys-on-surface);
      &:first-child::before {
        top: 50%;
      }
      &.last::before {
        bottom: 50%;
      }
      &.live .name {
        font-weight: 600;
      }
      &.live .dot {
        background: var(--mat-sys-primary-container);
        color: var(--mat-sys-on-primary-container);
      }
    }
    .row {
      gap: 12px;
      min-width: 0;
      height: 36px;
      padding: 0 14px 0 16px;
    }
    .dot {
      position: relative;
      display: grid;
      place-items: center;
      flex: none;
      width: 20px;
      height: 20px;
      border-radius: 50%;
      background: var(--mat-sys-surface-container);
      color: var(--mat-sys-on-surface-variant);
      mat-icon {
        font-size: 16px;
        width: 16px;
        height: 16px;
      }
      svg {
        width: 14px;
        height: 14px;
        fill: currentColor;
      }
      &.failed {
        color: var(--mat-sys-error);
      }
      &.agent {
        background: var(--mat-sys-tertiary-container);
        color: var(--mat-sys-on-tertiary-container);
      }
    }
    .kids {
      position: relative;
      padding: 0 14px 6px 44px;
      font-size: 12.5px;
    }
    .kid-list {
      padding: 2px 0 2px 10px;
      border-left: 2px solid var(--mat-sys-outline-variant);
    }
    .kid {
      display: flex;
      align-items: center;
      gap: 8px;
      height: 22px;
      color: var(--mat-sys-on-surface-variant);
      mat-icon {
        flex: none;
        font-size: 14px;
        width: 14px;
        height: 14px;
      }
      .n {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
      }
      &.more {
        color: var(--mat-sys-outline);
      }
      &.now {
        color: var(--mat-sys-on-surface);
        font-weight: 600;
      }
    }
    .pulse.small {
      width: 6px;
      height: 6px;
      margin-right: 2px;
      box-shadow: none;
    }
    .open-agent {
      display: inline-flex;
      align-items: center;
      gap: 2px;
      margin-left: auto;
      color: var(--mat-sys-primary);
      font: var(--mat-sys-label-medium);
      text-decoration: none;
      mat-icon {
        font-size: 14px;
        width: 14px;
        height: 14px;
      }
    }
    .agent-foot {
      display: flex;
      align-items: center;
      padding: 6px 4px 0;
      font-size: 12px;
      color: var(--mat-sys-outline);
    }
    .name {
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    .time {
      flex: none;
      margin-left: auto;
      padding-left: 8px;
      font-size: 12px;
      color: var(--mat-sys-outline);
      font-variant-numeric: tabular-nums;
    }
    .pulse + .time {
      margin-left: 0;
    }
    .review {
      flex: none;
      margin-right: 4px;
    }
    /* An opened output sits in the same dark panel as the running step's last lines. */
    .output {
      position: relative;
      padding: 2px 12px 8px 44px;
      min-width: 0;
      > .markdown,
      > app-terminal {
        padding: 8px 12px;
        border-radius: 12px;
        background: var(--mat-sys-surface-container-lowest);
      }
      .markdown {
        color: var(--mat-sys-on-surface);
        overflow-x: auto;
      }

      .thought {
        color: var(--mat-sys-on-surface-variant);
        font-style: italic;
      }
    }
  `,
  host: { '[class.open]': 'open()', '[class.live]': 'live()' },
})
export class Steps {
  readonly steps = input.required<Step[]>();
  /** For fetching images and review links. */
  readonly sessionId = input.required<string>();
  /** The running turn works on these steps: the last one shows its last lines. */
  readonly live = input(false);
  /** When the entry after the steps started, see `Item`. */
  readonly end = input<number>();

  /** Opens to the list of steps; their output stays closed. */
  protected readonly open = signal(true);
  private readonly host = inject(ElementRef<HTMLElement>).nativeElement;
  private readonly injector = inject(Injector);
  /** The steps whose output shows. */
  protected readonly shownSteps = signal(new Set<Step>());

  /** Up to three different step icons, the newest last. */
  protected readonly icons = computed(() => {
    const icons = [...new Set(this.steps().map(stepIcon).reverse())].slice(0, 3);
    return icons.reverse();
  });

  /**
   * The newest thought while live; `held` once a tool runs after it. Tool
   * output opens only on a tap.
   */
  protected readonly tail = computed(() => {
    if (!this.live()) return undefined;
    const steps = this.steps();
    let i = steps.length - 1;
    while (i >= 0 && steps[i].kind !== 'thought') i--;
    const step = steps[i];
    if (step?.kind !== 'thought') return undefined;
    return { step, text: step.text(), held: i < steps.length - 1 };
  });
  /** The panel's tallest height this turn, so it does not shrink. */
  private tallest = 0;

  /** Ticks every second while live, for the running step's time. */
  private readonly now = signal(Date.now());

  /** How long the steps took, from the first one's start; undefined if rho did not date them. */
  protected readonly total = computed(() => {
    const steps = this.steps();
    const start = steps[0]?.at;
    const end = this.end() ?? this.until(steps.length - 1);
    return start !== undefined && end !== undefined ? duration(end - start) : undefined;
  });

  constructor() {
    effect((onCleanup) => {
      if (!this.live()) return;
      this.now.set(Date.now());
      const timer = setInterval(() => this.now.set(Date.now()), 1000);
      onCleanup(() => clearInterval(timer));
    });
    afterRenderEffect(() => {
      this.tail();
      this.open(); // moves the panel
      this.shownSteps(); // hides it
      if (!this.live()) this.tallest = 0;
      const box = this.host.querySelector('.tail:not(.expand-leave)') as HTMLElement | null;
      const lines = box?.querySelector('.lines') as HTMLElement | null;
      if (!box || !lines) return;
      // The top fades only once the text is cut off there.
      lines.classList.toggle('full', lines.firstElementChild!.clientHeight > lines.clientHeight);
      this.tallest = Math.max(this.tallest, box.offsetHeight);
      box.style.minHeight = `${this.tallest}px`;
    });
  }

  /**
   * Opens or closes, growing to the full width or shrinking back. A CSS
   * transition to fit-content would start from the open summary's width.
   */
  protected toggleOpen() {
    const from = this.host.offsetWidth;
    this.open.update((open) => !open);
    afterNextRender(
      () => {
        const to = this.host.offsetWidth;
        if (to === from || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
        const style = getComputedStyle(this.host);
        this.host.animate(
          { width: [`${from}px`, `${to}px`] },
          {
            duration: parseFloat(style.getPropertyValue('--speed')),
            easing: style.getPropertyValue('--ease'),
          },
        );
      },
      { injector: this.injector },
    );
  }

  /** How long step `i` took, or runs so far; undefined if unknown or a finished step took under 2 s. */
  protected took(i: number) {
    const start = this.steps()[i]?.at;
    const end = this.until(i);
    if (start === undefined || end === undefined) return undefined;
    // Still running: the clock ticks each second and may be behind the start.
    if (end === this.now()) return `${Math.max(0, Math.floor((end - start) / 1000))} s`;
    // Quick steps stay unlabelled, so the slow ones stand out.
    return end - start < 2000 ? undefined : duration(end - start);
  }

  /** When step `i` ended: a call's end, a thought's next step; now if it still runs. */
  private until(i: number) {
    const steps = this.steps();
    const step = steps[i];
    const last = i === steps.length - 1;
    const end = step.kind === 'tool' ? step.end() : last ? this.end() : steps[i + 1].at;
    if (end !== undefined) return end;
    const running = step.kind === 'thought' || this.running(step.call());
    return this.live() && last && running ? this.now() : undefined;
  }

  protected readonly icon = stepIcon;
  protected readonly agentResult = agentResult;
  protected readonly logo = toolLogo;
  protected readonly imageRefs = imageRefs;

  private readonly acp = inject(Acp);

  protected title(step: Step) {
    return step.kind === 'thought' ? 'Thinking' : step.call().title;
  }

  protected hasOutput(step: Step) {
    return step.kind === 'thought' || step.terminal() !== undefined || hasBody(step.call());
  }

  protected running(c: acp.ToolCall) {
    return c.status === 'in_progress' || c.status === 'pending';
  }

  protected failed(step: Step) {
    return step.kind === 'tool' && step.call().status === 'failed';
  }

  protected toggle(step: Step) {
    const shown = new Set(this.shownSteps());
    if (!shown.delete(step)) shown.add(step);
    this.shownSteps.set(shown);
  }

  protected isAgent(c: acp.ToolCall) {
    return rhoTool(c) === 'Agent';
  }

  /** The line above a sub agent's last steps. */
  protected earlier(a: AgentProgress) {
    const n = a.steps - a.recent.length;
    if (!a.steps) return 'Starting…';
    return n > 0 ? `${n} earlier ${n === 1 ? 'step' : 'steps'}` : '';
  }

  protected kidIcon(tool: string) {
    return KID_ICONS[tool] ?? 'build';
  }

  /** A path as its last part, so a step's file shows; other titles as they are. */
  protected short(title: string) {
    return /^\S*\/\S+$/.test(title) ? title.slice(title.lastIndexOf('/') + 1) : title;
  }

  /** A `PresentDiff` call: its diff has its own page (ADR 0076). */
  protected isReview(c: acp.ToolCall) {
    return rhoTool(c) === 'PresentDiff';
  }

  /** Its approval waits: the approval card links the review then. */
  protected asked(c: acp.ToolCall) {
    return this.acp
      .asks()
      .some((a) => a.kind === 'permission' && a.request.toolCall.toolCallId === c.toolCallId);
  }
}
