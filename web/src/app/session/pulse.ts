import { booleanAttribute, Component, input } from '@angular/core';

/** The dot beside what runs now. */
@Component({
  selector: 'app-pulse',
  host: { role: 'img', 'aria-label': 'Running', '[class.small]': 'small()' },
  template: '',
  styles: `
    :host {
      flex: none;
      width: 8px;
      height: 8px;
      margin: 0 6px 0 auto;
      border-radius: 50%;
      background: var(--mat-sys-primary);
      box-shadow: 0 0 0 4px color-mix(in srgb, var(--mat-sys-primary) 22%, transparent);
      animation: pulse 1.4s ease-in-out infinite;
    }
    :host(.small) {
      width: 6px;
      height: 6px;
      margin-right: 2px;
      box-shadow: none;
    }
    @keyframes pulse {
      50% {
        opacity: 0.4;
      }
    }
    @media (prefers-reduced-motion: reduce) {
      :host {
        animation: none;
      }
    }
  `,
})
export class Pulse {
  readonly small = input(false, { transform: booleanAttribute });
}
