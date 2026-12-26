import {
  Component,
  computed,
  Directive,
  effect,
  ElementRef,
  inject,
  input,
  model,
  output,
} from '@angular/core';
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

/** A file to send, by its path in rho's cache (ADR 0101); none while it uploads. */
export interface Upload {
  file: File;
  path?: string;
}

/** Shows a local image file. */
@Directive({ selector: 'img[appFile]' })
export class FileImage {
  readonly appFile = input.required<File>();

  constructor() {
    const img = inject<ElementRef<HTMLImageElement>>(ElementRef).nativeElement;
    effect((onCleanup) => {
      img.src = URL.createObjectURL(this.appFile());
      onCleanup(() => URL.revokeObjectURL(img.src));
    });
  }
}

/** The message field with slash command and `@` session suggestions, send and stop. */
@Component({
  selector: 'app-composer',
  imports: [
    FileImage,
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
    @if (files().length) {
      <ul aria-label="Attached files">
        @for (f of files(); track $index) {
          <li>
            @if (!f.path) {
              <mat-spinner diameter="20" aria-label="Uploading" />
            }
            @if (isImage(f.file)) {
              <img [appFile]="f.file" [alt]="f.file.name" />
            } @else {
              @if (f.path) {
                <mat-icon>draft</mat-icon>
              }
              <!-- A long name is cut before its extension. -->
              @let dot = extension(f.file.name);
              <span class="name">
                <span class="stem">{{ f.file.name.slice(0, dot) }}</span>{{
                  f.file.name.slice(dot)
                }}
              </span>
            }
            <button matIconButton [attr.aria-label]="'Remove ' + f.file.name" (click)="remove(f)">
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
      (change)="upload.emit([...$any($event.target).files]); file.value = ''"
    />
    @if (running()) {
      <app-stop-button (stop)="stop.emit()" />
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
    /* One row that scrolls, so many files leave room for the conversation. */
    ul {
      flex-basis: 100%;
      min-width: 0;
      display: flex;
      gap: 8px;
      margin: 0;
      padding: 0 0 4px;
      overflow-x: auto;
      scrollbar-width: thin;
      list-style: none;
    }
    li {
      flex: none;
      display: flex;
      align-items: center;
      gap: 8px;
      max-width: 220px;
      height: 40px;
      overflow: hidden;
      border-radius: var(--mat-sys-corner-small);
      background: var(--mat-sys-surface-container-high);
      font: var(--mat-sys-body-medium);
    }
    li > :first-child:not(img) {
      margin-left: 12px;
    }
    li > * {
      flex: none;
    }
    li img {
      width: 56px;
      height: 100%;
      object-fit: cover;
    }
    li .name {
      flex: 0 1 auto;
      min-width: 0;
      display: flex;
      white-space: pre;
    }
    .stem {
      overflow: hidden;
      text-overflow: ellipsis;
    }
    .field {
      flex: 1;
      --mat-form-field-filled-container-color: var(--mat-sys-surface-container);
    }
    /* Material centres it in its line, which makes the field taller and the text sit low. */
    textarea {
      vertical-align: top;
    }
    /* Centred on a one-line field (56 px), and stays at the bottom as it grows. */
    :host > button,
    app-stop-button {
      --mat-icon-button-state-layer-size: 48px;
      margin-bottom: 4px;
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
  /** Files sent with the draft. */
  readonly files = model<Upload[]>([]);
  /** Files to upload and put into `files`. */
  readonly upload = output<File[]>();
  readonly send = output();
  /** Not `cancel`: a closed file picker fires a DOM event of that name, which would arrive here too. */
  readonly stop = output();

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

  protected readonly canSend = computed(
    () =>
      this.ready() &&
      !this.locked() &&
      this.files().every((f) => f.path) &&
      (this.hasText() || !!this.files().length),
  );

  /** Text that comes along, e.g. with copied table cells, is pasted as always. */
  protected onPaste(e: ClipboardEvent) {
    const files = [...(e.clipboardData?.files ?? [])];
    if (files.length) this.upload.emit(files);
  }

  protected remove(file: Upload) {
    this.files.update((files) => files.filter((f) => f !== file));
  }

  /** Browsers show these; not every one shows a HEIC. */
  protected isImage(file: File) {
    return /^image\/(png|jpeg|gif|webp)$/.test(file.type);
  }

  /** Where the extension of `name` starts; its end if it has none. */
  protected extension(name: string) {
    const dot = name.lastIndexOf('.');
    return dot > 0 && name.length - dot <= 6 ? dot : name.length;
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
