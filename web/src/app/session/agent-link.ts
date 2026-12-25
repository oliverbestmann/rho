import { Component, input } from '@angular/core';
import { RouterLink } from '@angular/router';
import { MatIconModule } from '@angular/material/icon';

/** Opens the session of a sub agent (ADR 0095). */
@Component({
  selector: 'app-agent-link',
  imports: [MatIconModule, RouterLink],
  template: `<a [routerLink]="['/session', session()]">Open<mat-icon>open_in_new</mat-icon></a>`,
  styles: `
    :host {
      margin-left: auto;
    }
    a {
      display: inline-flex;
      align-items: center;
      gap: 2px;
      /* A larger target in the same place. */
      margin: -12px;
      padding: 12px;
      color: var(--mat-sys-primary);
      font: var(--mat-sys-label-medium);
      text-decoration: none;
      mat-icon {
        font-size: 14px;
        width: 14px;
        height: 14px;
      }
    }
  `,
})
export class AgentLink {
  readonly session = input.required<string>();
}
