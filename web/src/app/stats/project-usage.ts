import { Component, input } from '@angular/core';
import { compact, count, money } from './format';
import type { ProjectStats } from './usage';

/** Tokens and cost per usage type of a project. */
export const usageTypes = (p: ProjectStats) => [
  { label: 'Input', tokens: p.inputTokens, cost: p.inputCost },
  { label: 'Cache write', tokens: p.cacheWriteTokens, cost: p.cacheWriteCost },
  { label: 'Cache read', tokens: p.cacheReadTokens, cost: p.cacheReadCost },
  { label: 'Output', tokens: p.outputTokens, cost: p.outputCost },
];

/** Cost of requests without a known price per token type. */
export const unpriced = (p: ProjectStats) =>
  p.cost - usageTypes(p).reduce((sum, t) => sum + t.cost, 0);

/** rho sends no more projects than these. */
const SENT = 10;

/** The last segment of a path. */
export const projectName = (path: string) => path.replace(/\/+$/, '').split('/').pop() || path;

/** The projects of the month, with their cost per token type. */
@Component({
  selector: 'app-project-usage',
  template: `
    <h2>
      Projects
      @if (projects().length >= SENT) {
        <span class="sub">the {{ SENT }} most expensive</span>
      }
    </h2>
    @for (p of projects(); track p.path) {
      <div class="project">
        <div class="head">
          <b [title]="p.path ?? ''">{{ p.path ? projectName(p.path) : 'No session' }}</b>
          <span class="sub">{{ count.format(p.requests) }} requests</span>
          <b>{{ money.format(p.cost) }}</b>
        </div>
        <div class="types">
          @for (t of usageTypes(p); track t.label) {
            <div>
              <span class="sub">{{ t.label }}</span>
              <span>{{ compact.format(t.tokens) }} · {{ money.format(t.cost) }}</span>
            </div>
          }
        </div>
        @if (unpriced(p) > 0.005) {
          <span class="sub">{{ money.format(unpriced(p)) }} without a breakdown</span>
        }
      </div>
    }
  `,
  styleUrl: './section.scss',
  styles: `
    .project {
      padding: 8px 0;
      border-top: 1px solid var(--mat-sys-outline-variant);
    }
    .project:first-of-type {
      border-top: none;
    }
    .head {
      display: flex;
      align-items: baseline;
      gap: 8px;
    }
    .head .sub {
      flex: 1;
    }
    .types {
      display: grid;
      grid-template-columns: repeat(auto-fill, minmax(130px, 1fr));
      gap: 4px 12px;
      margin-top: 4px;
      font: var(--mat-sys-body-medium);
    }
    .types div {
      display: flex;
      flex-direction: column;
    }
  `,
})
export class ProjectUsage {
  readonly projects = input.required<ProjectStats[]>();
  protected readonly SENT = SENT;
  protected readonly money = money;
  protected readonly count = count;
  protected readonly compact = compact;
  protected readonly projectName = projectName;
  protected readonly usageTypes = usageTypes;
  protected readonly unpriced = unpriced;
}
