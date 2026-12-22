import { Component, input } from '@angular/core';
import { MessageText } from './message-text';

/** A chat bubble: the user's prompt on the right, or a note from rho. */
@Component({
  selector: 'app-message',
  imports: [MessageText],
  host: { '[class]': "from() + ' ' + cls()" },
  template: `<app-message-text [text]="text()" />`,
  styles: `
    :host {
      display: block;
      box-sizing: border-box;
      padding: 2px 16px;
      border-radius: var(--mat-sys-corner-large);
    }
    :host(.user) {
      align-self: flex-end;
      max-width: 85%;
      background: var(--mat-sys-primary-container);
      color: var(--mat-sys-on-primary-container);
    }
    /* A notice from rho, e.g. a slash command's reply: not a chat bubble. */
    :host(.note) {
      align-self: flex-start;
      max-width: 100%;
      font-style: italic;
      background: var(--mat-sys-surface-container);
      color: var(--mat-sys-on-surface-variant);
    }
    /* A message from another session: placed like a prompt, outlined in its colour. */
    :host(.note.message) {
      align-self: flex-end;
      max-width: 85%;
      font-style: normal;
      background: var(--mat-sys-surface-container-low);
      color: var(--mat-sys-on-surface);
      outline: 2px solid var(--mat-sys-primary-container);
      outline-offset: -2px;
    }
    /* A suggestion from rho, e.g. which project to join. */
    :host(.note.hint) {
      font-style: normal;
      background: var(--mat-sys-secondary-container);
      color: var(--mat-sys-on-secondary-container);
    }
  `,
})
export class ChatMessage {
  readonly from = input.required<'user' | 'note'>();
  /** Extra classes, e.g. `hint` for a note. */
  readonly cls = input('');
  readonly text = input.required<string>();
}
