import { Component, input, output } from '@angular/core';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';

/** Messages waiting for the turn to end, one line each, cut off at the end. */
@Component({
  selector: 'app-queued-list',
  imports: [MatButtonModule, MatIconModule],
  template: `
    <div class="head"><mat-icon>schedule</mat-icon>Queued · sent when the turn ends</div>
    <ul aria-label="Queued messages">
      @for (text of items(); track $index) {
        <li>
          <span class="text">{{ text }}</span>
          <button
            matIconButton
            aria-label="Steer into the running turn"
            (click)="steer.emit($index)"
          >
            <mat-icon>call_merge</mat-icon>
          </button>
          <button
            matIconButton
            aria-label="Stop the turn and send now"
            (click)="sendNow.emit($index)"
          >
            <mat-icon>send</mat-icon>
          </button>
          <button matIconButton aria-label="Remove queued message" (click)="remove.emit($index)">
            <mat-icon>close</mat-icon>
          </button>
        </li>
      }
    </ul>
  `,
  styles: `
    :host {
      display: block;
      padding: 4px 4px 0 12px;
      border-radius: 18px;
      background: var(--mat-sys-surface-container);
    }
    .head {
      display: flex;
      align-items: center;
      gap: 6px;
      padding-top: 4px;
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-label-medium);
    }
    .head mat-icon {
      font-size: 16px;
      width: 16px;
      height: 16px;
    }
    ul {
      margin: 0;
      padding: 0;
      list-style: none;
    }
    li {
      display: flex;
      align-items: center;
      font: var(--mat-sys-body-medium);
    }
    .text {
      flex: 1;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
  `,
})
export class QueuedList {
  readonly items = input.required<readonly string[]>();
  /** The index of the message to drop. */
  readonly remove = output<number>();
  /** The index of the message to send in place of the running turn. */
  readonly sendNow = output<number>();
  /** The index of the message to give the model with the next tool results. */
  readonly steer = output<number>();
}
