import { Component, computed, input, model, output } from '@angular/core';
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
import { MatProgressSpinnerModule } from '@angular/material/progress-spinner';
import { StopButton } from './stop-button';

/** An image to send, as in an ACP image block. */
export interface Image {
  mimeType: string;
  data: string;
}

/** Another file to send, by its path in rho's cache (ADR 0101); none while it uploads. */
export interface Upload {
  name: string;
  path?: string;
}

/** The images models see in a prompt; other files are uploaded. */
const IMAGE = /^image\/(png|jpeg|gif|webp)$/;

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
    MatProgressSpinnerModule,
    StopButton,
  ],
  template: `
    @if (images().length || files().length) {
      <ul class="attached" aria-label="Attached files">
        @for (img of images(); track $index) {
          <li class="image">
            <img [src]="'data:' + img.mimeType + ';base64,' + img.data" alt="Attached image" />
            <button matIconButton aria-label="Remove image" (click)="removeImage($index)">
              <mat-icon>close</mat-icon>
            </button>
          </li>
        }
        @for (f of files(); track $index) {
          <li class="file">
            @if (f.path) {
              <mat-icon>draft</mat-icon>
            } @else {
              <mat-spinner diameter="20" aria-label="Uploading" />
            }
            <span class="name">{{ f.name }}</span>
            <button matIconButton [attr.aria-label]="'Remove ' + f.name" (click)="removeFile(f)">
              <mat-icon>close</mat-icon>
            </button>
          </li>
        }
      </ul>
    }
    @if (!(running() && hasText())) {
      <button matIconButton aria-label="Attach files" (click)="file.click()">
        <mat-icon>attach_file</mat-icon>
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
      multiple
      hidden
      (change)="attach($any($event.target).files); file.value = ''"
    />
    @if (running()) {
      <app-stop-button (stop)="cancel.emit()" />
      @if (hasText() || files().length) {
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
    .attached {
      flex-basis: 100%;
      min-width: 0;
      display: flex;
      flex-wrap: wrap;
      gap: 8px;
      margin: 0;
      padding: 0 0 4px;
      list-style: none;
    }
    .image {
      position: relative;
    }
    .image img {
      display: block;
      height: 64px;
      max-width: 128px;
      object-fit: cover;
      border-radius: var(--mat-sys-corner-small);
    }
    .image button {
      position: absolute;
      top: -8px;
      right: -8px;
      transform: scale(0.75);
      background: var(--mat-sys-surface-container-high);
    }
    .file {
      display: flex;
      align-items: center;
      gap: 8px;
      min-width: 0;
      max-width: 100%;
      box-sizing: border-box;
      padding-left: 12px;
      border-radius: var(--mat-sys-corner-small);
      background: var(--mat-sys-surface-container-high);
      font: var(--mat-sys-body-medium);
    }
    .file mat-icon,
    .file mat-spinner {
      flex: none;
    }
    .name {
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    .field {
      flex: 1;
      --mat-form-field-filled-container-color: var(--mat-sys-surface-container);
    }
    /* Centred on a one-line field (57.6 px), and stays at the bottom as it grows. */
    :host > button,
    app-stop-button {
      margin-bottom: 9px;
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
  /** Other files sent with the draft. */
  readonly files = model<Upload[]>([]);
  /** Files to upload and put into `files`. */
  readonly upload = output<File[]>();
  readonly send = output();
  readonly cancel = output();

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

  /** rho queues text only, which has the paths of files, so images wait until the turn ended. */
  protected readonly canSend = computed(
    () =>
      this.ready() &&
      !this.locked() &&
      this.files().every((f) => f.path) &&
      (this.images().length ? !this.running() : this.hasText() || !!this.files().length),
  );

  protected onPaste(e: ClipboardEvent) {
    const files = [...(e.clipboardData?.files ?? [])];
    if (!files.length) return;
    e.preventDefault();
    void this.attach(files);
  }

  protected async attach(list: Iterable<File>) {
    const files = [...list];
    const others = files.filter((f) => !IMAGE.test(f.type));
    if (others.length) this.upload.emit(others);
    const images = await Promise.all(files.filter((f) => IMAGE.test(f.type)).map(readImage));
    this.images.update((i) => [...i, ...images]);
  }

  protected removeImage(index: number) {
    this.images.update((i) => i.filter((_, j) => j !== index));
  }

  protected removeFile(file: Upload) {
    this.files.update((files) => files.filter((f) => f !== file));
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
