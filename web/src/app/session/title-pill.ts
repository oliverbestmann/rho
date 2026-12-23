import { A11yModule } from '@angular/cdk/a11y';
import { OverlayModule } from '@angular/cdk/overlay';
import {
  afterRenderEffect,
  Component,
  computed,
  effect,
  input,
  output,
  signal,
} from '@angular/core';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { ago } from '../time';
import { Title, titleInView } from './titles';

/** How far below the top of the list a line counts as reached: a jump stops it under the pill. */
const UNDER_PILL = 64;

/**
 * Names the title of the messages in view while the user is scrolled up
 * (ADR 0098). A tap opens the list of the session's titles, to jump to one
 * or open the part under it on its own (ADR 0099).
 */
@Component({
  selector: 'app-title-pill',
  imports: [A11yModule, MatButtonModule, MatIconModule, OverlayModule],
  template: `
    <div class="pill" cdkOverlayOrigin #origin="cdkOverlayOrigin">
      <button
        type="button"
        class="name"
        aria-haspopup="dialog"
        [attr.aria-expanded]="open()"
        (click)="open.set(true)"
      >
        <mat-icon>title</mat-icon>
        <span>{{ inView()?.title ?? 'Titles in this session' }}</span>
        <mat-icon>{{ open() ? 'expand_less' : 'expand_more' }}</mat-icon>
      </button>
      @if (inView(); as t) {
        <button
          matIconButton
          [attr.aria-label]="'Open only ' + t.title"
          [disabled]="!ended(t)"
          (click)="picked.emit(t.seq)"
        >
          <mat-icon>open_in_new</mat-icon>
        </button>
      }
    </div>
    <ng-template
      cdkConnectedOverlay
      [cdkConnectedOverlayOrigin]="origin"
      [cdkConnectedOverlayOpen]="open()"
      cdkConnectedOverlayMatchWidth
      cdkConnectedOverlayHasBackdrop
      cdkConnectedOverlayBackdropClass="cdk-overlay-transparent-backdrop"
      [cdkConnectedOverlayOffsetY]="6"
      (backdropClick)="open.set(false)"
      (detach)="open.set(false)"
    >
      <ul
        role="dialog"
        aria-label="Titles in this session"
        cdkTrapFocus
        [cdkTrapFocusAutoCapture]="true"
      >
        @for (t of newestFirst(); track t.seq) {
          <li [class.current]="t === inView()">
            <button
              type="button"
              class="row"
              [disabled]="!reachable(t)"
              [attr.aria-current]="t === inView()"
              (click)="pick(t)"
            >
              <span class="title">{{ t.title }}</span>
              <span class="detail">
                {{ when(t) }} · {{ t.prompts }} {{ t.prompts === 1 ? 'prompt' : 'prompts' }}
                @if (!reachable(t)) {
                  · not loaded here
                }
              </span>
            </button>
            <button
              matIconButton
              [attr.aria-label]="'Open only ' + t.title"
              [disabled]="!ended(t)"
              (click)="open.set(false); picked.emit(t.seq)"
            >
              <mat-icon>open_in_new</mat-icon>
            </button>
          </li>
        }
      </ul>
    </ng-template>
  `,
  styles: `
    :host {
      position: absolute;
      top: 8px;
      inset-inline: 12px;
      z-index: 2;
      max-width: 520px;
      margin-inline: auto;
    }
    .pill {
      display: flex;
      align-items: center;
      min-height: 40px;
      border-radius: 20px;
      background: var(--mat-sys-surface-container-high);
      box-shadow: var(--mat-sys-level2);
      color: var(--mat-sys-on-surface-variant);
    }
    .pill [matIconButton] {
      flex: none;
      width: 40px;
      height: 40px;
      padding: 8px;
    }
    .name,
    .row {
      all: unset;
      flex: 1;
      min-width: 0;
      box-sizing: border-box;
      cursor: pointer;
      -webkit-tap-highlight-color: transparent;
    }
    .name:focus-visible,
    .row:focus-visible {
      outline: 2px solid var(--mat-sys-primary);
      outline-offset: -2px;
      border-radius: 18px;
    }
    .name {
      display: flex;
      align-items: center;
      gap: 8px;
      height: 40px;
      padding: 0 8px 0 14px;
      font: var(--mat-sys-label-large);
      span {
        flex: 1;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        color: var(--mat-sys-on-surface);
      }
      mat-icon {
        flex: none;
        font-size: 18px;
        width: 18px;
        height: 18px;
      }
    }
    ul {
      width: 100%;
      max-height: 60vh;
      box-sizing: border-box;
      margin: 0;
      padding: 0;
      overflow-y: auto;
      overscroll-behavior: contain;
      list-style: none;
      border-radius: 18px;
      background: var(--mat-sys-surface-container);
      color: var(--mat-sys-on-surface);
      box-shadow: var(--mat-sys-level3);
    }
    li {
      display: flex;
      align-items: center;
      padding-right: 4px;
    }
    li + li {
      border-top: 1px solid var(--mat-sys-outline-variant);
    }
    li [matIconButton] {
      flex: none;
      color: var(--mat-sys-on-surface-variant);
    }
    li [matIconButton]:disabled {
      opacity: 0.38;
    }
    .current {
      background: var(--mat-sys-secondary-container);
      color: var(--mat-sys-on-secondary-container);
    }
    .row {
      padding: 9px 4px 9px 14px;
      &:disabled {
        cursor: default;
        color: var(--mat-sys-on-surface-variant);
      }
      > * {
        display: block;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
      }
    }
    .title {
      font: var(--mat-sys-body-large);
      font-weight: 500;
    }
    .detail {
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-small);
    }
  `,
})
export class TitlePill {
  /** Oldest first. */
  readonly titles = input.required<Title[]>();
  /** `seq`s of the titles with a line in the feed. */
  readonly placed = input.required<ReadonlySet<number>>();
  /** Older messages can be loaded, which may have the lines of the others. */
  readonly earlier = input(false);
  /** A turn runs: the part under the last title has no end yet. */
  readonly running = input(false);
  /** The list with the lines (`data-title`). */
  readonly scroller = input.required<HTMLElement>();
  readonly jumped = output<number>();
  readonly picked = output<number>();

  protected readonly open = signal(false);
  protected readonly newestFirst = computed(() => [...this.titles()].reverse());
  private readonly seq = signal<number | undefined>(undefined);
  protected readonly inView = computed(() => this.titles().find((t) => t.seq === this.seq()));

  constructor() {
    effect((onCleanup) => {
      const scroller = this.scroller();
      const update = () => this.update();
      scroller.addEventListener('scroll', update, { passive: true });
      onCleanup(() => scroller.removeEventListener('scroll', update));
    });
    afterRenderEffect(() => {
      this.placed();
      this.update();
    });
  }

  private update() {
    const scroller = this.scroller();
    const top = scroller.getBoundingClientRect().top + UNDER_PILL;
    let above: number | undefined;
    let below: number | undefined;
    for (const line of scroller.querySelectorAll<HTMLElement>('[data-title]')) {
      const seq = Number(line.dataset['title']);
      if (line.getBoundingClientRect().top > top) {
        below = seq;
        break;
      }
      above = seq;
    }
    this.seq.set(titleInView(this.titles(), above, below)?.seq);
  }

  protected reachable(t: Title) {
    return this.placed().has(t.seq) || this.earlier();
  }

  protected ended(t: Title) {
    return !this.running() || t !== this.titles().at(-1);
  }

  protected when(t: Title) {
    return ago(new Date(t.at).toISOString());
  }

  protected pick(t: Title) {
    this.open.set(false);
    this.jumped.emit(t.seq);
  }
}
