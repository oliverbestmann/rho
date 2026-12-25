import { Component, computed, inject, input, output } from '@angular/core';
import { RouterLink } from '@angular/router';
import type * as acp from '@agentclientprotocol/sdk';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { MatProgressSpinnerModule } from '@angular/material/progress-spinner';
import { Acp } from '../acp';
import { Pulse } from './pulse';
import { rhoTool } from './session-state';
import { Step, stepIcon, stepTitle } from './step-groups';
import { callRuns, hasBody, toolLogo } from './tool-body';

/** One step's line: its icon or state, its title and how long it took. A tap toggles its output. */
@Component({
  selector: 'app-step-row',
  imports: [MatButtonModule, MatIconModule, MatProgressSpinnerModule, Pulse, RouterLink],
  host: { '[class.live]': 'live()' },
  template: `
    <button
      class="row"
      type="button"
      [disabled]="!hasOutput()"
      [attr.aria-expanded]="hasOutput() ? open() : null"
      (click)="toggled.emit()"
    >
      <span class="dot" [class.failed]="failed()" [class.agent]="tool() === 'Agent'">
        @if (running()) {
          <mat-spinner diameter="14" />
        } @else if (failed()) {
          <mat-icon>error</mat-icon>
        } @else if (logo(); as path) {
          <svg viewBox="0 0 24 24" aria-hidden="true"><path [attr.d]="path" /></svg>
        } @else {
          <mat-icon>{{ icon() }}</mat-icon>
        }
      </span>
      <span class="name">{{ title() }}</span>
      @if (live()) {
        <app-pulse />
      }
      @if (time(); as t) {
        <span class="time">{{ t }}</span>
      }
    </button>
    @if (review(); as id) {
      <a
        class="review"
        matIconButton
        aria-label="Open review"
        title="Open review"
        [routerLink]="['review', id]"
      >
        <mat-icon>rate_review</mat-icon>
      </a>
    }
  `,
  styles: `
    :host {
      display: flex;
      align-items: center;
      width: 100%;
      min-width: 0;
    }
    :host(.live) .name {
      font-weight: 600;
    }
    :host(.live) .dot {
      background: var(--mat-sys-primary-container);
      color: var(--mat-sys-on-primary-container);
    }
    .row {
      all: unset;
      box-sizing: border-box;
      display: flex;
      align-items: center;
      gap: 12px;
      width: 100%;
      min-width: 0;
      height: 36px;
      padding: 0 14px 0 16px;
      cursor: pointer;
      &:focus-visible {
        outline: 2px solid var(--mat-sys-primary);
        outline-offset: -2px;
      }
      &:disabled {
        cursor: default;
      }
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
      color: var(--mat-sys-on-surface-variant);
      font-variant-numeric: tabular-nums;
    }
    .review {
      flex: none;
      margin-right: 4px;
    }
    app-pulse + .time {
      margin-left: 0;
    }
  `,
})
export class StepRow {
  readonly step = input.required<Step>();
  /** The running turn works on it. */
  readonly live = input(false);
  /** Its output shows. */
  readonly open = input(false);
  /** How long it took, or runs so far. */
  readonly time = input<string>();
  readonly toggled = output();
  private readonly acp = inject(Acp);

  private readonly call = computed(() => {
    const step = this.step();
    return step.kind === 'tool' ? step.call() : undefined;
  });
  private ofCall<T>(f: (call: acp.ToolCall) => T) {
    const call = this.call();
    return call && f(call);
  }

  protected readonly tool = computed(() => this.ofCall(rhoTool));
  protected readonly title = computed(() => stepTitle(this.step()));
  protected readonly icon = computed(() => stepIcon(this.step()));
  protected readonly logo = computed(() => this.ofCall(toolLogo));
  protected readonly running = computed(() => this.ofCall(callRuns));
  protected readonly failed = computed(() => this.call()?.status === 'failed');

  protected readonly hasOutput = computed(() => {
    const step = this.step();
    return step.kind === 'thought' || step.terminal() !== undefined || hasBody(step.call());
  });

  /**
   * The id of a `PresentDiff` call, whose diff has its own page (ADR 0076). Not while its
   * approval waits: the approval card links the review then.
   */
  protected readonly review = computed(() => {
    if (this.tool() !== 'PresentDiff') return undefined;
    const id = this.call()!.toolCallId;
    const asked = this.acp
      .asks()
      .some((a) => a.kind === 'permission' && a.request.toolCall.toolCallId === id);
    return asked ? undefined : id;
  });
}
