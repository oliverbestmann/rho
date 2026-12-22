import {
  afterNextRender,
  Component,
  computed,
  effect,
  ElementRef,
  inject,
  Injector,
  input,
  signal,
} from '@angular/core';
import { MatIconModule } from '@angular/material/icon';
import { duration } from '../time';
import { AgentSteps } from './agent-steps';
import { Pulse } from './pulse';
import { Step, stepIcon, stepTitle } from './step-groups';
import { StepOutput } from './step-output';
import { StepRow } from './step-row';
import { ThoughtTail } from './thought-tail';
import { callRuns } from './tool-body';

/** The steps of a turn as one row; opened, a list where a tap shows a step's output. */
@Component({
  selector: 'app-steps',
  imports: [AgentSteps, MatIconModule, Pulse, StepOutput, StepRow, ThoughtTail],
  template: `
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
        <app-pulse />
      }
      <mat-icon class="chevron" [class.up]="open()">expand_more</mat-icon>
    </button>
    @if (!open()) {
      @if (tail(); as t) {
        <div
          [appThoughtTail]="t.text"
          [held]="t.held"
          [(tallest)]="tallest"
          animate.leave="expand-leave"
        ></div>
      }
    }
    @if (open()) {
      <ol animate.enter="expand-enter" animate.leave="expand-leave">
        @for (step of steps(); track $index) {
          @let shown = shownSteps().has(step);
          <li class="step" [class.last]="$last">
            <app-step-row
              [step]="step"
              [live]="live() && $last"
              [open]="shown"
              [time]="took($index)"
              (toggled)="toggle(step)"
            />
          </li>
          @if (step.kind === 'tool' && callRuns(step.call()) && step.agent(); as a) {
            <li class="agent" [class.last]="$last"><app-agent-steps [progress]="a" /></li>
          }
          @if (shown) {
            <li
              class="output"
              [class.last]="$last"
              animate.enter="expand-enter"
              animate.leave="expand-leave"
            >
              <app-step-output [step]="step" [sessionId]="sessionId()" />
            </li>
          }
        }
        @if (tail(); as t) {
          @if (!shownSteps().has(t.step)) {
            <li
              [appThoughtTail]="t.text"
              [held]="t.held"
              inRow
              [(tallest)]="tallest"
              animate.leave="expand-leave"
            ></li>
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
    .head {
      all: unset;
      box-sizing: border-box;
      display: flex;
      align-items: center;
      width: 100%;
      cursor: pointer;
      gap: 10px;
      height: 40px;
      padding: 0 8px 0 10px;
      transition-property: height, padding;
      transition-duration: var(--speed);
      transition-timing-function: var(--ease);
      &:focus-visible {
        outline: 2px solid var(--mat-sys-primary);
        outline-offset: -2px;
      }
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
    app-pulse + .chevron {
      margin-left: 0;
    }
    @media (prefers-reduced-motion: reduce) {
      .expand-enter,
      .expand-leave {
        animation: none;
      }
      .head,
      .chevron {
        transition: none;
      }
    }
    /* The timeline through the step icons, past opened output, ending at the last icon. */
    .step::before,
    .agent:not(.last)::before,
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
      color: var(--mat-sys-on-surface);
      &:first-child::before {
        top: 50%;
      }
      &.last::before {
        bottom: 50%;
      }
    }
    .agent {
      position: relative;
      padding: 0 14px 6px 44px;
    }
    .output {
      position: relative;
      padding: 2px 12px 8px 44px;
      min-width: 0;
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
  /** The thought panel's tallest height this turn, so it does not shrink. */
  protected readonly tallest = signal(0);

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
      this.tallest.set(0);
      if (!this.live()) return;
      this.now.set(Date.now());
      const timer = setInterval(() => this.now.set(Date.now()), 1000);
      onCleanup(() => clearInterval(timer));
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
    const running = step.kind === 'thought' || callRuns(step.call());
    return this.live() && last && running ? this.now() : undefined;
  }

  protected readonly title = stepTitle;
  protected readonly callRuns = callRuns;

  protected toggle(step: Step) {
    const shown = new Set(this.shownSteps());
    if (!shown.delete(step)) shown.add(step);
    this.shownSteps.set(shown);
  }
}
