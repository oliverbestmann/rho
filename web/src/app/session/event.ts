import { Component, computed, input, signal } from '@angular/core';
import type * as acp from '@agentclientprotocol/sdk';
import { MatIconModule } from '@angular/material/icon';
import { MatProgressSpinnerModule } from '@angular/material/progress-spinner';
import { blockText } from './session-state';
import { callRuns, toolIcon } from './tool-body';

/** A notice from rho between messages, e.g. "Session idle": a thin line, a tap shows all its text (ADR 0093). */
@Component({
  selector: 'app-event',
  imports: [MatIconModule, MatProgressSpinnerModule],
  template: `
    <button
      type="button"
      [disabled]="!detail()"
      [attr.aria-expanded]="detail() ? open() : null"
      (click)="open.set(!open())"
    >
      @if (running()) {
        <mat-spinner diameter="14" />
      } @else {
        <mat-icon>{{ failed() ? 'error' : icon() }}</mat-icon>
      }
      <span class="text"
        ><b>{{ call().title }}</b>
        @if (detail(); as d) {
          · {{ d }}
        }
      </span>
    </button>
  `,
  styles: `
    :host {
      display: flex;
      align-items: center;
      gap: 8px;
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-small);
    }
    :host::before,
    :host::after {
      content: '';
      flex: 1 0 16px;
      height: 1px;
      background: var(--mat-sys-outline-variant);
    }
    :host(.failed) {
      color: var(--mat-sys-error);
    }
    button {
      all: unset;
      display: flex;
      align-items: center;
      gap: 6px;
      min-width: 0;
      max-width: 85%;
      cursor: pointer;
      &:disabled {
        cursor: default;
      }
      &:focus-visible {
        outline: 2px solid var(--mat-sys-primary);
        outline-offset: 2px;
        border-radius: 4px;
      }
    }
    mat-icon {
      flex: none;
      font-size: 16px;
      width: 16px;
      height: 16px;
    }
    .text {
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    :host(.open) .text {
      white-space: normal;
    }
    b {
      font-weight: 500;
      color: var(--mat-sys-on-surface-variant);
    }
    :host(.failed) b {
      color: inherit;
    }
  `,
  host: { '[class.open]': 'open()', '[class.failed]': 'failed()', role: 'note' },
})
export class EventLine {
  readonly call = input.required<acp.ToolCall>();
  protected readonly open = signal(false);
  protected readonly icon = computed(() => toolIcon(this.call()));
  protected readonly running = computed(() => callRuns(this.call()));
  protected readonly failed = computed(() => this.call().status === 'failed');
  /** The notice's text, on one line. */
  protected readonly detail = computed(() =>
    (this.call().content ?? [])
      .map((c) => (c.type === 'content' ? blockText(c.content) : ''))
      .join(' ')
      .replace(/\s+/g, ' ')
      .trim(),
  );
}
