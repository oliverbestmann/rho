import { Component, computed, input, model, output, signal } from '@angular/core';
import type * as acp from '@agentclientprotocol/sdk';
import { hidden } from '../sessions/list';
import { TextFieldModule } from '@angular/cdk/text-field';
import {
  MatAutocompleteModule,
  MatAutocompleteSelectedEvent,
} from '@angular/material/autocomplete';
import { MatButtonModule } from '@angular/material/button';
import { MatFormFieldModule } from '@angular/material/form-field';
import { MatIconModule } from '@angular/material/icon';
import { MatInputModule } from '@angular/material/input';

/** An image to send, as in an ACP image block. */
export interface Image {
  mimeType: string;
  data: string;
}

/** A file as base64; rho scales it down. */
export function readImage(file: File): Promise<Image> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const url = reader.result as string;
      resolve({ mimeType: file.type, data: url.slice(url.indexOf(',') + 1) });
    };
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(file);
  });
}

/** How long stop must be held, matching the fill transition. */
const HOLD_MS = 500;

/** The message field with slash command and `@` session suggestions, send and stop. */
@Component({
  selector: 'app-composer',
  imports: [
    TextFieldModule,
    MatAutocompleteModule,
    MatButtonModule,
    MatFormFieldModule,
    MatIconModule,
    MatInputModule,
  ],
  template: `
    @if (images().length) {
      <ul class="images" aria-label="Attached images">
        @for (img of images(); track $index) {
          <li>
            <img [src]="'data:' + img.mimeType + ';base64,' + img.data" alt="Attached image" />
            <button matIconButton aria-label="Remove image" (click)="removeImage($index)">
              <mat-icon>close</mat-icon>
            </button>
          </li>
        }
      </ul>
    }
    @if (!(running() && hasText())) {
      <button matIconButton aria-label="Attach image" (click)="file.click()">
        <mat-icon>add_photo_alternate</mat-icon>
      </button>
    }
    <mat-form-field subscriptSizing="dynamic" class="field">
      <textarea
        matInput
        cdkTextareaAutosize
        cdkAutosizeMaxRows="8"
        [placeholder]="locked() ?? 'Message'"
        aria-label="Message"
        [disabled]="!!locked()"
        [matAutocomplete]="slash"
        [value]="draft()"
        (input)="draft.set($any($event.target).value)"
        (keydown)="onKey($event)"
        (paste)="onPaste($event)"
      ></textarea>
      <mat-autocomplete #slash autoActiveFirstOption (optionSelected)="pick($event)">
        @for (c of suggestions(); track c.name) {
          <mat-option [value]="c">
            <span class="slash-name">/{{ c.name }}</span>
            <span class="slash-description">{{
              c.description.length > 120 ? c.description.slice(0, 120) + '…' : c.description
            }}</span>
          </mat-option>
        }
        @for (s of mentions(); track s.sessionId) {
          <mat-option [value]="s">
            <span class="slash-name">@{{ s.title || s.sessionId.slice(0, 8) }}</span>
            <span class="slash-description">{{ s.cwd }}</span>
          </mat-option>
        }
      </mat-autocomplete>
    </mat-form-field>
    <input
      #file
      type="file"
      accept="image/*"
      multiple
      hidden
      (change)="attach($any($event.target).files); file.value = ''"
    />
    @if (running()) {
      <!-- Held, not tapped: it sits where send was, so taps meant for send hit it. -->
      <span class="stop-wrap">
        <button
          matIconButton
          class="stop"
          aria-label="Stop"
          title="Hold to stop"
          [class.holding]="holding()"
          (pointerdown)="holdStart($event)"
          (pointerup)="holdEnd()"
          (pointerleave)="holdEnd()"
          (pointercancel)="holdEnd()"
          (contextmenu)="$event.preventDefault()"
          (click)="keyStop($event)"
        >
          <mat-icon>stop</mat-icon>
        </button>
        @if (holdHint()) {
          <span class="hint" role="status">Hold to stop</span>
        }
      </span>
      @if (hasText()) {
        <button
          matIconButton
          class="fill"
          aria-label="Queue"
          [disabled]="!canSend()"
          (click)="send.emit()"
        >
          <mat-icon>schedule_send</mat-icon>
        </button>
      }
    } @else {
      <button
        matIconButton
        aria-label="Send"
        [class.fill]="canSend()"
        [disabled]="!canSend()"
        (click)="send.emit()"
      >
        <mat-icon>send</mat-icon>
      </button>
    }
  `,
  styles: `
    :host {
      display: flex;
      flex-wrap: wrap;
      align-items: flex-end;
      gap: 4px;
    }
    .images {
      flex-basis: 100%;
      display: flex;
      flex-wrap: wrap;
      gap: 8px;
      margin: 0;
      padding: 0 0 4px;
      list-style: none;
    }
    .images li {
      position: relative;
    }
    .images img {
      display: block;
      height: 64px;
      max-width: 128px;
      object-fit: cover;
      border-radius: var(--mat-sys-corner-small);
    }
    .images button {
      position: absolute;
      top: -8px;
      right: -8px;
      transform: scale(0.75);
      background: var(--mat-sys-surface-container-high);
    }
    .field {
      flex: 1;
      --mat-form-field-filled-container-color: var(--mat-sys-surface-container);
    }
    /* Centred on a one-line field (57.6 px), and stays at the bottom as it grows. */
    :host > button,
    .stop-wrap {
      margin-bottom: 9px;
    }
    .stop-wrap {
      position: relative;
    }
    .stop {
      display: block;
      background: var(--mat-sys-secondary-container);
      color: var(--mat-sys-on-secondary-container);
      touch-action: none;
      user-select: none;
      -webkit-touch-callout: none;
      transition: background-color 100ms;
    }
    /* Fills while held; stops when the colour is reached. */
    .stop.holding {
      background: var(--mat-sys-error);
      color: var(--mat-sys-on-error);
      transition: background-color 500ms linear;
    }
    .hint {
      position: absolute;
      right: 0;
      bottom: calc(100% + 6px);
      padding: 4px 8px;
      white-space: nowrap;
      border-radius: var(--mat-sys-corner-small);
      background: var(--mat-sys-inverse-surface);
      color: var(--mat-sys-inverse-on-surface);
      font: var(--mat-sys-body-small);
      pointer-events: none;
    }
    .fill {
      background: var(--mat-sys-primary);
      color: var(--mat-sys-on-primary);
    }
    .slash-name {
      font: var(--mat-sys-body-small);
      font-weight: bold;
      margin-right: 12px;
    }
    .slash-description {
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-small);
    }
  `,
})
export class Composer {
  readonly draft = model.required<string>();
  readonly commands = input<acp.AvailableCommand[]>([]);
  /** Sessions to mention with `@`, newest first. */
  readonly sessions = input<acp.SessionInfo[]>([]);
  /** A turn runs: sending queues, and stop shows. */
  readonly running = input(false);
  /** The session takes prompts. */
  readonly ready = input(false);
  /** Why the session takes no prompts now, shown in the disabled field. */
  readonly locked = input<string>();
  /** Images sent with the draft. */
  readonly images = model<Image[]>([]);
  readonly send = output();
  readonly cancel = output();
  protected readonly holding = signal(false);
  /** "Hold to stop", shown for a moment after a short tap. */
  protected readonly holdHint = signal(false);
  private holdTimer?: ReturnType<typeof setTimeout>;
  private hintTimer?: ReturnType<typeof setTimeout>;

  protected holdStart(e: PointerEvent) {
    if (e.button !== 0) return;
    clearTimeout(this.holdTimer);
    this.holding.set(true);
    this.holdTimer = setTimeout(() => {
      this.holdTimer = undefined;
      this.holding.set(false);
      if (this.running()) this.cancel.emit();
    }, HOLD_MS);
  }

  /** Let go too early: nothing stops, the hint shows. */
  protected holdEnd() {
    if (!this.holdTimer) return;
    clearTimeout(this.holdTimer);
    this.holdTimer = undefined;
    this.holding.set(false);
    this.holdHint.set(true);
    clearTimeout(this.hintTimer);
    this.hintTimer = setTimeout(() => this.holdHint.set(false), 1500);
  }

  /** Enter or Space on the focused button stops at once: that is no stray tap. */
  protected keyStop(e: MouseEvent) {
    if (e.detail === 0) this.cancel.emit();
  }

  /** Slash command suggestions for the first word, when it starts with `/`. */
  protected readonly suggestions = computed(() => {
    const match = /^\/(\S*)$/.exec(this.draft());
    if (!match) return [];
    const prefix = match[1].toLowerCase();
    return this.commands()
      .filter((c) => c.name.toLowerCase().startsWith(prefix))
      .slice(0, 8);
  });

  /**
   * Sessions whose title holds the `@word` that ends the draft, without sessions of the API (ADR 0089) and sub agents (ADR 0095).
   * shortcut: only at the end of the draft, not at the cursor; track the cursor if mentions mid-text are common.
   */
  protected readonly mentions = computed(() => {
    const match = /(?:^|\s)@([^\s@]*)$/.exec(this.draft());
    if (!match) return [];
    const word = match[1].toLowerCase();
    return this.sessions()
      .filter((s) => !hidden(s))
      .filter((s) => (s.title ?? s.sessionId).toLowerCase().includes(word))
      .slice(0, 8);
  });

  protected readonly hasText = computed(() => !!this.draft().trim());

  /** rho queues text only, so images wait until the turn ended. */
  protected readonly canSend = computed(
    () =>
      this.ready() && !this.locked() && (this.images().length ? !this.running() : this.hasText()),
  );

  protected onPaste(e: ClipboardEvent) {
    const files = [...(e.clipboardData?.files ?? [])].filter((f) => f.type.startsWith('image/'));
    if (!files.length) return;
    e.preventDefault();
    void this.attach(files);
  }

  protected async attach(files: Iterable<File>) {
    const images = await Promise.all(
      [...files].filter((f) => f.type.startsWith('image/')).map(readImage),
    );
    this.images.update((i) => [...i, ...images]);
  }

  protected removeImage(index: number) {
    this.images.update((i) => i.filter((_, j) => j !== index));
  }

  protected onKey(e: KeyboardEvent) {
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      this.send.emit();
    }
  }

  protected pick(e: MatAutocompleteSelectedEvent) {
    const value = e.option.value as acp.AvailableCommand | acp.SessionInfo;
    if ('sessionId' in value) {
      // Messages show the id as a link with the session title.
      this.draft.set(this.draft().replace(/@[^\s@]*$/, `@${value.sessionId} `));
      return;
    }
    const name = value.name;
    // A command without input gets a trailing space; one with input a space to type into.
    this.draft.set(`/${name} `);
  }
}
