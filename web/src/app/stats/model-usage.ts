import { Component, input } from '@angular/core';
import { compact, count, money } from './format';
import type { ModelStats } from './usage';

/** The models of the month as a table. */
@Component({
  selector: 'app-model-usage',
  template: `
    <h2>Models</h2>
    <table>
      <tr>
        <th>Model</th>
        <th>Requests</th>
        <th>Output</th>
        <th>Cost</th>
      </tr>
      @for (m of models(); track m.provider + m.model) {
        <tr>
          <td>
            {{ m.model }}<br /><span class="sub">{{ m.provider }}</span>
          </td>
          <td>{{ count.format(m.requests) }}</td>
          <td>{{ compact.format(m.outputTokens) }}</td>
          <td>{{ money.format(m.cost) }}</td>
        </tr>
      }
    </table>
  `,
  styleUrl: './section.scss',
  styles: `
    table {
      width: 100%;
      border-collapse: collapse;
    }
    th,
    td {
      padding: 6px 4px;
      text-align: right;
      font: var(--mat-sys-body-medium);
    }
    th:first-child,
    td:first-child {
      text-align: left;
      overflow-wrap: anywhere;
    }
    th {
      color: var(--mat-sys-on-surface-variant);
    }
  `,
})
export class ModelUsage {
  readonly models = input.required<ModelStats[]>();
  protected readonly money = money;
  protected readonly count = count;
  protected readonly compact = compact;
}
