import { Component, inject, input, signal } from '@angular/core';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { MatMenuModule } from '@angular/material/menu';
import { MatProgressSpinnerModule } from '@angular/material/progress-spinner';
import { Acp } from '../acp';
import type { RunningTask } from './session-state';
import { duration } from './steps';

/**
 * The running background tasks as a small tab on the composer's top line
 * (ADR 0093); a tap lists them with their last output line and a stop button.
 */
@Component({
  selector: 'app-task-tab',
  imports: [MatButtonModule, MatIconModule, MatMenuModule, MatProgressSpinnerModule],
  template: `
    <button
      type="button"
      class="tab"
      [matMenuTriggerFor]="menu"
      yPosition="above"
      (menuOpened)="opened()"
    >
      <mat-spinner diameter="12" strokeWidth="2" aria-hidden="true" />
      {{ tasks().length }} background {{ tasks().length === 1 ? 'task' : 'tasks' }}
    </button>
    <mat-menu #menu yPosition="above" class="task-menu">
      <div class="head">Background tasks</div>
      @for (t of tasks(); track t.id) {
        <div class="row">
          <mat-spinner diameter="12" strokeWidth="2" aria-hidden="true" />
          <div class="text">
            <div class="title">{{ t.title }}</div>
            @if (last()[t.id]; as line) {
              <div class="last">{{ line }}</div>
            }
          </div>
          <span class="time">{{ took(t) }}</span>
          <button
            matIconButton
            [attr.aria-label]="'Stop ' + t.title"
            (click)="$event.stopPropagation(); stop(t.id)"
          >
            <mat-icon>stop_circle</mat-icon>
          </button>
        </div>
      }
    </mat-menu>
  `,
  styles: `
    :host {
      position: absolute;
      top: -14px;
      left: 50%;
      translate: -50%;
    }
    .tab {
      all: unset;
      display: flex;
      align-items: center;
      gap: 7px;
      height: 26px;
      padding: 0 12px;
      box-sizing: border-box;
      border: 1px solid var(--mat-sys-outline-variant);
      border-radius: var(--mat-sys-corner-full);
      background: var(--mat-sys-surface);
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-small);
      white-space: nowrap;
      cursor: pointer;
      -webkit-tap-highlight-color: transparent;
    }
    .tab:focus-visible {
      outline: 2px solid var(--mat-sys-primary);
    }
    .head {
      padding: 4px 16px 6px;
      font: var(--mat-sys-body-small);
      color: var(--mat-sys-on-surface-variant);
    }
    .row {
      display: flex;
      align-items: center;
      gap: 12px;
      padding: 4px 4px 4px 16px;
      font: var(--mat-sys-body-medium);
    }
    .title {
      font-weight: 500;
    }
    .text {
      flex: 1;
      min-width: 0;
    }
    .title,
    .last {
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    .last {
      font:
        11.5px/1.4 Iosevka,
        ui-monospace,
        monospace;
      color: var(--mat-sys-on-surface-variant);
    }
    .time {
      font: var(--mat-sys-body-small);
      color: var(--mat-sys-on-surface-variant);
      font-variant-numeric: tabular-nums;
    }
  `,
})
export class TaskTab {
  private readonly acp = inject(Acp);
  readonly sessionId = input.required<string>();
  readonly tasks = input.required<RunningTask[]>();
  /** The last output line per task id, fetched when the menu opens. */
  protected readonly last = signal<Record<string, string | undefined>>({});
  private readonly now = signal(Date.now());

  protected async opened() {
    this.now.set(Date.now());
    const tasks = await this.acp.tasks(this.sessionId());
    this.last.set(Object.fromEntries(tasks.map((t) => [t.id, t.last])));
  }

  protected took(t: RunningTask) {
    return duration(this.now() - t.started);
  }

  protected stop(id: string) {
    void this.acp.cancelTask(this.sessionId(), id);
  }
}
