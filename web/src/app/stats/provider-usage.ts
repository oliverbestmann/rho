import { Component, computed, input } from '@angular/core';
import { BarChart, HOUR, LineChart, pace, type Series } from './charts';
import { count, dateTime, money, percent, sinceFormat } from './format';
import type { ProviderStats, WindowStats } from './usage';

const duration = (ms: number) => {
  const m = Math.round(ms / 60_000);
  return m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${m % 60} min`;
};

/** What a provider cost in the month: its rate limits, and the cost per day. */
@Component({
  selector: 'app-provider-usage',
  imports: [BarChart, LineChart],
  template: `
    <h2>
      {{ provider().provider }}
      <span class="sub"
        >{{ money.format(provider().cost) }} ·
        {{ count.format(provider().requests) }} requests</span
      >
    </h2>
    <div class="chips">
      @for (c of chips(); track c) {
        <span class="chip">{{ c }}</span>
      }
    </div>
    @if (limits(); as l) {
      <h3>
        Limits, hourly
        @if (l.since) {
          · recorded since {{ l.since }}
        }
      </h3>
      <app-line-chart [series]="l.series" [days]="days()" />
    }
    <h3>Cost per day · up to {{ money.format(max(provider().days)) }}</h3>
    <app-bar-chart [values]="provider().days" [days]="days()" />
  `,
  styleUrl: './section.scss',
  styles: `
    .chips {
      display: flex;
      flex-wrap: wrap;
      gap: 6px;
    }
    .chip {
      padding: 2px 10px;
      border-radius: 999px;
      background: var(--mat-sys-secondary-container);
      color: var(--mat-sys-on-secondary-container);
      font: var(--mat-sys-label-medium);
    }
  `,
})
export class ProviderUsage {
  readonly provider = input.required<ProviderStats>();
  /** The n+1 day bounds of the month. */
  readonly days = input.required<number[]>();
  /** The month still runs, so the pace of the limits is of use. */
  readonly current = input(false);
  protected readonly money = money;
  protected readonly count = count;

  protected readonly max = (values: number[]) => Math.max(0, ...values);

  /** The limit series of a provider, and when its first sample came if after the 1st. */
  protected readonly limits = computed<{ series: Series[]; since: string | null } | null>(() => {
    const p = this.provider();
    const windows = [
      { label: '5 h', w: p.fiveHour },
      { label: '7 d', w: p.sevenDay },
    ].filter((x) => x.w);
    if (!windows.length) return null;
    const first = Math.min(...windows.map((x) => x.w!.hourly.findIndex((v) => v !== null)));
    return {
      series: windows.map((x) => ({ label: x.label, values: x.w!.hourly })),
      since: first > 0 ? sinceFormat.format(this.days()[0] + first * HOUR) : null,
    };
  });

  protected readonly chips = computed(() => {
    const p = this.provider();
    const out: string[] = [];
    const window = (name: string, w: WindowStats | null, ms: number) => {
      if (!w) return;
      out.push(`${name} peak ${percent.format(w.peak)}`);
      if (w.highMs > 0) out.push(`${name} at 90%+ for ${duration(w.highMs)}`);
      if (!this.current() || w.latest.resetsAt < Date.now()) return;
      const pc = pace(w.latest, ms);
      if (!pc) return;
      out.push(
        pc.full === null
          ? `${name} pace: ${percent.format(pc.projected)} at reset`
          : `${name} pace: 100% by ${dateTime.format(pc.full)}`,
      );
    };
    window('5 h', p.fiveHour, 5 * HOUR);
    window('7 d', p.sevenDay, 7 * 24 * HOUR);
    return out;
  });
}
