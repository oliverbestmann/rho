import { Component, computed, inject, input, resource } from '@angular/core';
import { RouterLink } from '@angular/router';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { MatProgressBarModule } from '@angular/material/progress-bar';
import { MatToolbarModule } from '@angular/material/toolbar';
import { Acp, errorText } from '../acp';
import { lastValueOf } from '../resource';
import { Working } from '../session/working';
import {
  Calendar,
  change,
  compareRange,
  dayBounds,
  Heatmap,
  MATRIX_ZONE,
  monthKey,
  parseMonth,
} from './charts';
import { compact, count, date, hours, money, percent, signed } from './format';
import { ModelUsage } from './model-usage';
import { ProjectUsage } from './project-usage';
import { ProviderUsage } from './provider-usage';
import type { StatsResponse, Totals } from './usage';

const cacheHit = (t: Totals) => {
  const all = t.inputTokens + t.cacheReadTokens + t.cacheWriteTokens;
  return all ? t.cacheReadTokens / all : 0;
};

/** A month's usage: what it cost, when, and by which provider, project and model. */
@Component({
  selector: 'app-stats',
  imports: [
    RouterLink,
    MatButtonModule,
    MatIconModule,
    MatProgressBarModule,
    MatToolbarModule,
    Calendar,
    Heatmap,
    ModelUsage,
    ProjectUsage,
    ProviderUsage,
    Working,
  ],
  template: `
    <mat-toolbar>
      <a matIconButton routerLink="/" aria-label="Back"><mat-icon>arrow_back</mat-icon></a>
      <span class="title">{{ title() }}</span>
      <a
        matIconButton
        [routerLink]="['/stats', prev()]"
        [disabled]="!hasPrev()"
        aria-label="Previous month"
        ><mat-icon>chevron_left</mat-icon></a
      >
      <a
        matIconButton
        [routerLink]="['/stats', next()]"
        [disabled]="latest()"
        aria-label="Next month"
        ><mat-icon>chevron_right</mat-icon></a
      >
    </mat-toolbar>
    @if (stats.isLoading()) {
      <mat-progress-bar mode="indeterminate" />
    }
    <main>
      @if (acp.status() !== 'online') {
        <app-working class="note"
          >Reconnecting…<span aria-hidden="true">{{ acp.offlineFor() }}</span></app-working
        >
      }
      <p class="note">
        @if (current()) {
          Running · data up to {{ today }} ·
        }
        {{ zone }}
      </p>
      @if (stats.error(); as error) {
        <p class="error">{{ errorText(error) }}</p>
      }
      @if (value(); as s) {
        <section class="cards">
          @for (c of cards(); track c.label) {
            <div class="card">
              <span class="label">{{ c.label }}</span>
              <span class="value">{{ c.value }}</span>
              <span class="sub">
                @if (c.delta) {
                  <b>{{ c.delta }}</b> ·
                }
                {{ c.before }}
                {{ current() ? 'by this point the month before' : 'the month before' }}
              </span>
            </div>
          }
        </section>

        <div class="pair">
          <section class="account">
            <h2>When you work</h2>
            <span class="sub">Cost per weekday and hour, {{ matrixZone }}</span>
            <app-heatmap [hourly]="s.hourly" [start]="days()[0]" />
          </section>
          <section class="account">
            <h2>Calendar</h2>
            <span class="sub">Cost per day of the month</span>
            <app-calendar [days]="days()" [costs]="dailyCost()" />
          </section>
        </div>

        @for (p of s.providers; track p.provider) {
          <app-provider-usage [provider]="p" [days]="days()" [current]="current()" />
        } @empty {
          <p class="note">No requests this month.</p>
        }
        @if (s.projects.length) {
          <app-project-usage [projects]="s.projects" />
        }
        @if (s.models.length) {
          <app-model-usage [models]="s.models" />
        }
      }
    </main>
  `,
  styles: `
    mat-toolbar {
      background: var(--mat-sys-surface);
    }
    .title {
      flex: 1;
      font: var(--mat-sys-headline-small);
    }
    main {
      max-width: 1000px;
      margin: 0 auto;
      padding: 0 16px 24px;
    }
    .note,
    .sub,
    .label {
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-small);
    }
    .error {
      color: var(--mat-sys-error);
    }
    .cards {
      display: grid;
      grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
      gap: 8px;
    }
    .card,
    .account {
      display: flex;
      flex-direction: column;
      gap: 4px;
      padding: 12px 16px;
      border-radius: var(--mat-sys-corner-large);
      background: var(--mat-sys-surface-container-low);
    }
    .value {
      font: var(--mat-sys-headline-small);
    }
    .account {
      margin-top: 16px;
    }
    h2 {
      margin: 0;
      font: var(--mat-sys-title-medium);
    }
    .pair {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(min(100%, 400px), 1fr));
      gap: 0 16px;
    }
  `,
})
export class Stats {
  protected readonly acp = inject(Acp);
  protected readonly errorText = errorText;
  protected readonly matrixZone = MATRIX_ZONE;
  protected readonly zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  protected readonly today = date.format(new Date());

  /** `YYYY-MM` from the route, the current month if missing. */
  readonly month = input<string>();

  private readonly parsed = computed(() => parseMonth(this.month()));
  protected readonly days = computed(() => dayBounds(this.parsed()));
  /** The month is not over; no later one can have data. */
  protected readonly latest = computed(() => this.days()[this.days().length - 1] > Date.now());
  protected readonly current = computed(() => this.latest() && this.days()[0] <= Date.now());
  protected readonly title = computed(() =>
    new Date(this.days()[0]).toLocaleDateString(undefined, { month: 'long', year: 'numeric' }),
  );
  protected readonly prev = computed(() => {
    const m = this.parsed();
    return monthKey({ year: m.year, month: m.month - 1 });
  });
  protected readonly next = computed(() => {
    const m = this.parsed();
    return monthKey({ year: m.year, month: m.month + 1 });
  });
  protected readonly hasPrev = computed(() => {
    const first = this.value()?.first;
    return first != null && first < this.days()[0];
  });

  protected readonly stats = resource({
    params: () => {
      const agent = this.acp.agent();
      return agent && { agent, month: this.parsed() };
    },
    loader: ({ params: { agent, month } }) =>
      agent.request<StatsResponse>('_rho/stats', {
        days: dayBounds(month),
        compare: compareRange(month),
      }),
  });

  protected readonly value = lastValueOf(this.stats, this.parsed);

  /** Cost per day over all providers. */
  protected readonly dailyCost = computed(() =>
    this.days()
      .slice(1)
      .map((_, i) => (this.value()?.providers ?? []).reduce((sum, p) => sum + p.days[i], 0)),
  );

  protected readonly cards = computed(() => {
    const s = this.value();
    if (!s) return [];
    const t = s.totals;
    const p = s.previous;
    const card = (label: string, cur: number, prev: number, fmt: (n: number) => string) => {
      const c = change(cur, prev);
      return {
        label,
        value: fmt(cur),
        delta: c === null ? null : signed.format(c),
        before: fmt(prev),
      };
    };
    const hit = cacheHit(t);
    const before = cacheHit(p);
    return [
      card('Cost', t.cost, p.cost, (n) => money.format(n)),
      card('Requests', t.requests, p.requests, (n) => count.format(n)),
      card('Sessions', t.sessions, p.sessions, (n) => count.format(n)),
      card('Active hours', t.activeHours, p.activeHours, (n) => hours.format(n)),
      card('Output tokens', t.outputTokens, p.outputTokens, (n) => compact.format(n)),
      {
        label: 'Cache hit',
        value: percent.format(hit),
        delta: p.requests ? `${Math.round((hit - before) * 100)} pt` : null,
        before: percent.format(before),
      },
    ];
  });
}
