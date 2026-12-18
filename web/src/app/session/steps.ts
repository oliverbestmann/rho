import { Component, computed, inject, input, signal, WritableSignal } from '@angular/core';
import { RouterLink } from '@angular/router';
import type * as acp from '@agentclientprotocol/sdk';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { MatProgressSpinnerModule } from '@angular/material/progress-spinner';
import { Acp } from '../acp';
import { HighlightCode } from '../highlight';
import { MarkdownPipe } from '../markdown';
import { LazyImage } from './lazy-image';
import { Entry, imageRefs, rhoTool } from './session-state';
import { TerminalView } from './terminal';
import { hasBody, toolIcon, toolLogo, ToolBodyPipe } from './tool-body';

/** A thinking block or a tool call: one step of a turn. */
export type Step =
  { kind: 'thought'; text: WritableSignal<string> } | Extract<Entry, { kind: 'tool' }>;

/** The entries of a session, with the steps between two messages as one group (ADR 0093). */
export type Item = Entry | { kind: 'steps'; steps: Step[] };

/**
 * Groups the steps between messages. ShowImage and ShareFile stay single
 * tool cards: they are there to be seen.
 */
export function groupSteps(entries: Entry[]): Item[] {
  const items: Item[] = [];
  for (const entry of entries) {
    if (entry.kind !== 'thought' && entry.kind !== 'tool') {
      items.push(entry);
      continue;
    }
    if (entry.kind === 'tool' && shownAlone(entry.call())) {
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
    TerminalView,
  ],
  template: `
    <button class="head" type="button" [attr.aria-expanded]="open()" (click)="open.set(!open())">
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
        }
      </span>
      <mat-icon class="chevron">{{ open() ? 'expand_less' : 'expand_more' }}</mat-icon>
    </button>
    @if (open()) {
      <ol>
        @for (step of steps(); track $index) {
          @let shown = shownSteps().has(step);
          <li [class.open]="shown">
            <button
              class="row"
              type="button"
              [disabled]="!hasOutput(step)"
              [attr.aria-expanded]="hasOutput(step) ? shown : null"
              (click)="toggle(step)"
            >
              <span class="dot" [class.failed]="failed(step)">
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
          @if (shown) {
            <li class="output">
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
              }
            </li>
          }
        }
      </ol>
    }
  `,
  styles: `
    :host {
      display: block;
      align-self: flex-start;
      max-width: 100%;
      border-radius: 20px;
      background: var(--mat-sys-surface-container);
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-medium);
      overflow: hidden;
    }
    :host(.open) {
      align-self: stretch;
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
    }
    :host(.open) .head {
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
    }
    ol {
      margin: 0;
      padding: 0 0 8px;
      list-style: none;
    }
    li:not(.output) {
      position: relative;
      display: flex;
      align-items: center;
      color: var(--mat-sys-on-surface);
      /* The timeline through the step icons. */
      &::before {
        content: '';
        position: absolute;
        left: 25px;
        top: 0;
        bottom: 0;
        width: 2px;
        background: var(--mat-sys-outline-variant);
        opacity: 0.6;
      }
      &:first-child::before {
        top: 50%;
      }
      &.open {
        background: var(--mat-sys-surface-container-high);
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
    }
    .name {
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    .review {
      flex: none;
      margin-right: 4px;
    }
    .output {
      margin: 8px 12px 8px 44px;
      min-width: 0;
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
  host: { '[class.open]': 'open()' },
})
export class Steps {
  readonly steps = input.required<Step[]>();
  /** For fetching images and review links. */
  readonly sessionId = input.required<string>();

  protected readonly open = signal(false);
  /** The steps whose output shows. */
  protected readonly shownSteps = signal(new Set<Step>());

  /** Up to three different step icons, the newest last. */
  protected readonly icons = computed(() => {
    const icons = [...new Set(this.steps().map(stepIcon).reverse())].slice(0, 3);
    return icons.reverse();
  });

  protected readonly icon = stepIcon;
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
