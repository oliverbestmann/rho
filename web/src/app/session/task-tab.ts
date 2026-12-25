import { Component, effect, inject, input, signal } from '@angular/core';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { RouterLink } from '@angular/router';
import { Acp } from '../acp';
import { duration } from '../time';
import type { RunningTask } from './session-state';

/**
 * The running background tasks as a small tab on the composer's top line
 * (ADR 0093). A tap opens a box under it with each task's last output line
 * and a stop button.
 */
@Component({
  selector: 'app-task-tab',
  imports: [MatButtonModule, MatIconModule, RouterLink],
  template: `
    <button
      type="button"
      class="tab"
      [class.open]="open()"
      [attr.aria-expanded]="open()"
      (click)="open.set(!open())"
    >
      {{ tasks().length }} background {{ tasks().length === 1 ? 'task' : 'tasks' }}
      @if (open()) {
        <mat-icon aria-hidden="true">expand_more</mat-icon>
      }
    </button>
    @if (open()) {
      <div class="box">
        <div class="head"><mat-icon>terminal</mat-icon>Background tasks</div>
        @for (t of tasks(); track t.id) {
          <div class="row">
            <div class="text">
              @if (t.session) {
                <!-- A sub agent (ADR 0095): its session, and its latest step. -->
                <a class="title agent" [routerLink]="['/session', t.session]"
                  ><mat-icon>smart_toy</mat-icon><span>{{ t.title }}</span></a
                >
              } @else {
                <div class="title">{{ t.title }}</div>
              }
              @if (last()[t.id]; as line) {
                <div class="last" [class.step]="t.session">{{ line }}</div>
              }
            </div>
            <span class="time">{{ took(t) }}</span>
            <button matIconButton [attr.aria-label]="'Stop ' + t.title" (click)="stop(t.id)">
              <mat-icon>stop_circle</mat-icon>
            </button>
          </div>
        }
      </div>
    }
  `,
  styles: `
    :host {
      display: contents;
    }
    .tab {
      all: unset;
      position: absolute;
      top: -14px;
      left: 50%;
      translate: -50%;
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
    .tab::after {
      content: '';
      position: absolute;
      inset: -10px 0 -4px;
    }
    .tab.open {
      padding-right: 6px;
      border-color: var(--mat-sys-secondary-container);
      background: var(--mat-sys-secondary-container);
      color: var(--mat-sys-on-secondary-container);
    }
    .tab mat-icon {
      font-size: 18px;
      width: 18px;
      height: 18px;
    }
    .tab:focus-visible {
      outline: 2px solid var(--mat-sys-primary);
    }
    .box {
      padding: 4px 0;
      border-radius: 18px;
      background: var(--mat-sys-surface-container);
    }
    .head {
      display: flex;
      align-items: center;
      gap: 6px;
      padding: 4px 12px 2px;
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-label-medium);
    }
    .head mat-icon {
      font-size: 16px;
      width: 16px;
      height: 16px;
    }
    .row {
      display: flex;
      align-items: center;
      gap: 12px;
      padding: 2px 4px 2px 14px;
      font: var(--mat-sys-body-medium);
    }
    .text {
      flex: 1;
      min-width: 0;
    }
    .title {
      font-weight: 500;
    }
    a.title {
      display: flex;
      align-items: center;
      gap: 4px;
      color: inherit;
      text-decoration: none;
      span {
        overflow: hidden;
        text-overflow: ellipsis;
      }
      mat-icon {
        flex: none;
        font-size: 16px;
        width: 16px;
        height: 16px;
        color: var(--mat-sys-tertiary);
      }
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
    .last.step {
      font: var(--mat-sys-body-small);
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
  /** The on-screen keyboard is open; it closes the box, which would leave the feed little room. */
  readonly keyboard = input(false);
  protected readonly open = signal(false);
  /** The last output line per task id, fetched while the box is open. */
  protected readonly last = signal<Record<string, string | undefined>>({});
  private readonly now = signal(Date.now());

  constructor() {
    effect(() => {
      if (this.keyboard()) this.open.set(false);
    });
    // rho does not push output lines, so the open box asks for them.
    effect((cleanup) => {
      if (!this.open()) return;
      const id = this.sessionId();
      const refresh = async () => {
        this.now.set(Date.now());
        const tasks = await this.acp.tasks(id);
        this.last.set(Object.fromEntries(tasks.map((t) => [t.id, t.last])));
      };
      void refresh();
      const timer = setInterval(() => void refresh(), 2000);
      cleanup(() => clearInterval(timer));
    });
  }

  protected took(t: RunningTask) {
    return duration(this.now() - t.started);
  }

  protected stop(id: string) {
    void this.acp.cancelTask(this.sessionId(), id);
  }
}
