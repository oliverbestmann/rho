import { ClipboardModule } from '@angular/cdk/clipboard';
import {
  Component,
  computed,
  DestroyRef,
  effect,
  ElementRef,
  inject,
  input,
  linkedSignal,
  signal,
  TemplateRef,
  untracked,
  viewChild,
} from '@angular/core';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { Router } from '@angular/router';
import { Acp } from '../acp';
import { drafts, written } from '../review/drafts';
import { PlanComments, planBlocks, planMessage } from './plan-comments';
import { Diagram, HighlightCode } from '../highlight';
import { linkSessions, MarkdownPipe, SESSION_LINK } from '../markdown';
import { Settings } from '../settings';
import { Speech } from './speech';
import { FooterActions } from './footer-actions';
import { TurnUsage } from './session-state';

/** A chat bubble, right for the user and left for the agent; a note is plain text. */
@Component({
  selector: 'app-message',
  imports: [
    ClipboardModule,
    HighlightCode,
    MarkdownPipe,
    MatButtonModule,
    MatIconModule,
    PlanComments,
  ],
  host: {
    '[class]': "from() + ' ' + cls()",
    '[class.commenting]': 'commenting()',
    '(diagram)': 'commentable($any($event).detail)',
  },
  template: `
    @let html = linked() | markdown;
    <!-- Hidden, not removed: reading aloud takes its text. -->
    <div
      #body
      class="markdown"
      [hidden]="commenting()"
      [innerHTML]="html"
      [appHighlight]="html"
      (click)="follow($event)"
    ></div>
    @if (commenting()) {
      <div class="markdown">
        <app-plan-comments [plan]="text()" [(comments)]="comments" [(selected)]="selected" />
      </div>
    }
    <!-- In the composer's place while commenting, see FooterActions. -->
    <ng-template #actions>
      <button matButton="outlined" (click)="commenting.set(false)">Cancel</button>
      @let n = commented();
      <button matButton="filled" [disabled]="!n" (click)="sendComments()">
        <mat-icon>send</mat-icon>Send {{ n || '' }} {{ n === 1 ? 'comment' : 'comments' }}
      </button>
    </ng-template>
    @if (speech(); as s) {
      <div class="player">
        @if (s.error(); as error) {
          <span class="status">Cannot read aloud: {{ error }}</span>
        } @else if (s.url(); as url) {
          <audio
            controls
            [src]="url"
            (loadedmetadata)="takeOver($any($event.target), s)"
            (play)="s.stopStream()"
          ></audio>
        } @else if (!s.received()) {
          <span class="status">Preparing audio…</span>
        } @else {
          <span class="status">Streaming, {{ s.received().toFixed(0) }} s so far…</span>
        }
      </div>
    }
    @if (from() === 'agent' && !commenting() && (long() || turn())) {
      <div class="actions">
        @if (long()) {
          <button
            type="button"
            title="Copy"
            aria-label="Copy response"
            [cdkCopyToClipboard]="text()"
            (cdkCopyToClipboardCopied)="copied($event)"
          >
            <mat-icon>{{ done() ? 'check' : 'content_copy' }}</mat-icon>
          </button>
          <button
            class="edit"
            type="button"
            title="Comment"
            aria-label="Comment on response"
            (click)="commenting.set(true)"
          >
            <mat-icon>rate_review</mat-icon>
          </button>
          <!-- Hidden while the player shows; after an error it tries again. -->
          @if (!speech() || speech()?.error()) {
            <button
              type="button"
              title="Read aloud"
              aria-label="Read response aloud"
              (click)="speak()"
            >
              <mat-icon>volume_up</mat-icon>
            </button>
          }
        }
        @if (turn(); as t) {
          <span class="usage" [title]="usageDetail(t)">{{ usage(t) }}</span>
        }
      </div>
    }
  `,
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
    /* No bubble: the answer runs the full width (ADR 0093). */
    :host(.agent) {
      align-self: stretch;
      padding: 0;
      border-radius: 0;
      color: var(--mat-sys-on-surface);
    }
    /* Copy, comment and read aloud in a row under the answer. */
    .actions {
      display: flex;
      align-items: center;
      gap: 4px;
      margin: 0 -6px;
      color: var(--mat-sys-on-surface-variant);
    }
    .actions button {
      display: flex;
      padding: 6px;
      border: none;
      border-radius: var(--mat-sys-corner-full);
      background: none;
      color: inherit;
      cursor: pointer;
    }
    .actions button:hover {
      background: color-mix(in srgb, currentColor 8%, transparent);
    }
    .usage {
      margin-left: auto;
      padding-right: 6px;
      font-size: 12px;
      color: var(--mat-sys-outline);
      font-variant-numeric: tabular-nums;
    }
    .actions mat-icon {
      font-size: 18px;
      width: 18px;
      height: 18px;
    }
    .player {
      margin: 4px 0;
    }
    .player audio {
      display: block;
      width: 100%;
      margin-bottom: 6px;
    }
    .status {
      display: flex;
      align-items: center;
      min-height: 26px;
      font-size: 0.8em;
      opacity: 0.7;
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
  readonly from = input.required<'user' | 'agent' | 'note'>();
  /** Extra classes, e.g. `hint` for a note. */
  readonly cls = input('');
  readonly text = input.required<string>();
  /** The session of an agent response, which comments are sent to. */
  readonly sessionId = input('');
  /** What the turn used, on its answer. */
  readonly turn = input<TurnUsage>();
  protected readonly done = signal(false);
  /** 400+ characters in more than one paragraph; shorter answers get no copy, comment or read aloud. */
  protected readonly long = computed(() => {
    const text = this.text().trim();
    return text.length >= 400 && /\n\s*\n/.test(text);
  });
  /** Kept per session and text: a finished response does not change, entries have no id. */
  private readonly key = computed(() =>
    this.from() === 'agent' ? `rho.response-comments.${this.sessionId()}.${hash(this.text())}` : '',
  );
  protected readonly comments = drafts(this.key);
  protected readonly commented = computed(() => written(this.comments()).length);
  /** Comment mode; a response with drafts opens in it. */
  protected readonly commenting = linkedSignal(() => {
    this.key();
    return untracked(() => this.commented() > 0);
  });
  /** The block whose comment is open in comment mode. */
  protected readonly selected = signal<number | undefined>(undefined);
  private readonly acp = inject(Acp);
  private readonly router = inject(Router);
  /** The text with `@<session id>` mentions as links named by the session title. */
  protected readonly linked = computed(() => linkSessions(this.text(), (id) => this.acp.title(id)));
  protected readonly speech = signal<Speech | undefined>(undefined);
  private readonly settings = inject(Settings);
  private readonly body = viewChild.required<ElementRef<HTMLElement>>('body');
  private readonly actions = viewChild.required('actions', { read: TemplateRef });
  private readonly footer = inject(FooterActions);

  constructor() {
    inject(DestroyRef).onDestroy(() => this.speech()?.close());
    effect((cleanup) => {
      if (!this.commenting()) return;
      const actions = this.actions();
      untracked(() => this.footer.claim(actions, () => this.commenting.set(false)));
      cleanup(() => this.footer.release(actions));
    });
  }

  protected speak() {
    const server = this.settings.server();
    this.speech()?.close();
    if (!server) return;
    // The rendered text, with code blocks fenced: rho has them described.
    const text = this.body().nativeElement.cloneNode(true) as HTMLElement;
    text.querySelectorAll('.diagram').forEach((diagram) => diagram.remove());
    text
      .querySelectorAll('pre')
      .forEach((pre) => pre.replaceWith(`\n\`\`\`\n${pre.textContent}\n\`\`\`\n`));
    this.speech.set(new Speech(server, text.textContent?.trim() ?? ''));
  }

  /** The whole audio is there: the player goes on where the stream is. */
  protected takeOver(audio: HTMLAudioElement, speech: Speech) {
    const at = speech.position();
    // Played to the end already; starting would begin again from the top.
    if (at >= audio.duration - 0.1) return speech.stopStream();
    audio.currentTime = at;
    audio.play().catch(() => {});
  }

  /** Sends the comments as a prompt, queued in rho while a turn runs. */
  protected async sendComments() {
    const text = planMessage(
      planBlocks(this.text()),
      this.comments(),
      'Comments on your response:',
    );
    this.comments.set({});
    this.commenting.set(false);
    await this.acp.send(this.sessionId(), text);
  }

  /** A diagram opened full screen offers a comment on its block. */
  protected commentable(diagram: Diagram) {
    if (this.from() !== 'agent' || !diagram.source) return;
    const source = diagram.source.trim();
    const i = planBlocks(this.text()).findIndex((b) => b.raw.includes(source));
    if (i < 0) return;
    diagram.comment = () => {
      this.commenting.set(true);
      this.selected.set(i);
    };
  }

  /** Session links open in the app, not in a new tab; a tap on a diagram shows it full screen. */
  protected follow(e: MouseEvent) {
    const target = e.target as Element;
    if (!target.closest('button')) target.closest('.diagram')?.querySelector('button')?.click();
    const href = target.closest('a')?.getAttribute('href');
    if (!href?.startsWith(SESSION_LINK)) return;
    e.preventDefault();
    void this.router.navigateByUrl(href);
  }

  /** "12.4k tokens · $0.21". */
  protected usage(t: TurnUsage) {
    const cost = t.cost > 0 ? ` · $${t.cost < 0.01 ? '<0.01' : t.cost.toFixed(2)}` : '';
    return `${tokens(t.prompt + t.output)} tokens${cost}`;
  }

  protected usageDetail(t: TurnUsage) {
    const requests = `${t.requests} ${t.requests === 1 ? 'request' : 'requests'}`;
    return `${requests}, input ${t.prompt.toLocaleString()} (cache included), output ${t.output.toLocaleString()}`;
  }

  protected copied(ok: boolean) {
    if (!ok) return;
    this.done.set(true);
    setTimeout(() => this.done.set(false), 1500);
  }
}

/** FNV-1a over the UTF-16 code units, as hex: a short key for a text. */
function hash(text: string) {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 0x01000193);
  return (h >>> 0).toString(16);
}

/** A token count like "950", "12.4k" or "1.7M". */
export function tokens(n: number) {
  if (n < 1000) return `${n}`;
  if (n < 999_950) return `${(n / 1000).toFixed(1).replace(/\.0$/, '')}k`;
  return `${(n / 1_000_000).toFixed(1).replace(/\.0$/, '')}M`;
}
