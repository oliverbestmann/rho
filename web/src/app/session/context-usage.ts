import { Component, computed, input } from '@angular/core';
import type * as acp from '@agentclientprotocol/sdk';
import { MatButtonModule } from '@angular/material/button';
import { MatMenuModule } from '@angular/material/menu';
import { percent, UsageDetails } from './usage-details';

/** A ring that fills with the context used, like Zed's; tap it for the numbers. */
@Component({
  selector: 'app-context-usage',
  imports: [MatButtonModule, MatMenuModule, UsageDetails],
  template: `
    <button
      matIconButton
      [attr.aria-label]="'Context used: ' + percent() + '%'"
      [matMenuTriggerFor]="details"
    >
      <svg viewBox="0 0 20 20" aria-hidden="true">
        <circle class="track" cx="10" cy="10" r="8" />
        <circle
          class="fill"
          [class]="level()"
          cx="10"
          cy="10"
          r="8"
          pathLength="100"
          [attr.stroke-dasharray]="percent() + ' 100'"
        />
      </svg>
    </button>
    <mat-menu #details xPosition="before">
      <!-- Created each time the menu opens, so its numbers are fresh. -->
      <ng-template matMenuContent>
        <app-usage-details [usage]="usage()" [sessionId]="sessionId()" />
      </ng-template>
    </mat-menu>
  `,
  styles: `
    svg {
      width: 20px;
      height: 20px;
      transform: rotate(-90deg);
    }
    circle {
      fill: none;
      stroke-width: 2.5;
    }
    .track {
      stroke: var(--mat-sys-outline-variant);
    }
    .fill {
      stroke: var(--mat-sys-primary);
    }
    .fill.yellow {
      stroke: light-dark(#9a6700, #d29922);
    }
    .fill.orange {
      stroke: light-dark(#bc4c00, #f0883e);
    }
    .fill.red {
      stroke: light-dark(#cf222e, #f85149);
    }
  `,
})
export class ContextUsage {
  readonly usage = input.required<acp.UsageUpdate>();
  readonly sessionId = input.required<string>();

  protected readonly percent = computed(() => percent(this.usage()));

  protected readonly level = computed(() => {
    const p = this.percent();
    return p >= 75 ? 'red' : p >= 50 ? 'orange' : p >= 25 ? 'yellow' : '';
  });
}
