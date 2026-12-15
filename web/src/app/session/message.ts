import { ClipboardModule } from '@angular/cdk/clipboard';
import {
  afterNextRender,
  Component,
  computed,
  DestroyRef,
  ElementRef,
  inject,
  Injector,
  input,
  linkedSignal,
  signal,
  untracked,
  viewChild,
} from '@angular/core';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { Router } from '@angular/router';
import { Acp } from '../acp';
import { drafts, written } from '../review/drafts';
import { PlanComments, planBlocks, planMessage } from './plan-comments';
import { HighlightCode } from '../highlight';
import { linkSessions, MarkdownPipe, SESSION_LINK } from '../markdown';
import { Settings } from '../settings';
import { Speech } from './speech';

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
    '[class.speakable]': 'speakable()',
    '[class.commenting]': 'commenting()',
    '(pointerdown)': 'press($event)',
    '(pointermove)': 'moved($event)',
    '(pointerup)': 'release($event)',
    '(pointercancel)': 'release()',
  },
  template: `
    @let html = linked() | markdown;
    @if (from() === 'agent') {
      <!-- Floated, so the text runs full width below the buttons. -->
      <div class="actions">
        <button
          class="copy"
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
          (click)="commenting.set(!commenting())"
        >
          <mat-icon>rate_review</mat-icon>
        </button>
      </div>
    }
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
      <div class="markdown comments">
        <app-plan-comments [plan]="text()" [(comments)]="comments" />
      </div>
      <div class="comment-actions">
        <button matButton (click)="commenting.set(false)">Cancel</button>
        @if (commented(); as n) {
          <button matButton="filled" (click)="sendComments()">Send comments ({{ n }})</button>
        }
      </div>
    }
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
    <!-- Hidden while the player shows; after an error it tries again. -->
    @if (speakable() || speech()?.error()) {
      <button
        class="speak"
        type="button"
        title="Read aloud"
        aria-label="Read response aloud"
        (click)="speak()"
      >
        <mat-icon>volume_up</mat-icon>
      </button>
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
    :host(.agent) {
      /* No double-tap zoom: a double tap opens comment mode. */
      touch-action: manipulation;
      position: relative;
      /* Contains the floated buttons. */
      display: flow-root;
      /* Room for the copy, comment and speaker buttons. */
      min-height: 92px;
      align-self: flex-start;
      max-width: 100%;
      background: var(--mat-sys-tertiary-container);
      color: var(--mat-sys-on-tertiary-container);
    }
    /* Inside the bubble, so the layout does not move when comment mode opens. */
    :host(.agent.commenting) {
      outline: 2px solid var(--mat-sys-tertiary);
      outline-offset: -2px;
    }
    /* Text keeps the usual 16px from the edge; the buttons sit 4px from it. */
    .actions {
      float: right;
      display: flex;
      flex-direction: column;
      gap: 2px;
      margin: 2px -12px 0 4px;
    }
    /* The last line ends above the speaker button. */
    :host(.agent.speakable) {
      padding-bottom: 16px;
    }
    .copy,
    .edit,
    .speak {
      display: flex;
      padding: 4px;
      border: none;
      border-radius: var(--mat-sys-corner-small);
      background: none;
      color: inherit;
      opacity: 0.5;
      cursor: pointer;
    }
    .speak {
      position: absolute;
      right: 4px;
      bottom: 4px;
    }
    .copy:hover,
    .edit:hover,
    .speak:hover {
      opacity: 1;
    }
    .copy mat-icon,
    .edit mat-icon,
    .speak mat-icon {
      font-size: 18px;
      width: 18px;
      height: 18px;
    }
    /* The blocks drop their paragraph margins: as much room above and below as beside them. */
    .comments {
      padding-top: 8px;
    }
    .comment-actions {
      margin-bottom: 8px;
    }
    /* Ends 4px above the bubble's edge, like the speaker button. */
    .player {
      margin: 4px 0 2px;
    }
    .player audio {
      display: block;
      width: 100%;
      margin-bottom: 6px;
    }
    /* As tall as the speaker button, so the text sits where it was. */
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
  protected readonly done = signal(false);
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
  private readonly acp = inject(Acp);
  private readonly router = inject(Router);
  private readonly host = inject(ElementRef);
  private readonly injector = inject(Injector);
  /** The text with `@<session id>` mentions as links named by the session title. */
  protected readonly linked = computed(() => linkSessions(this.text(), (id) => this.acp.title(id)));
  protected readonly speech = signal<Speech | undefined>(undefined);
  /** Shows the speaker button at the bottom; after an error it shows again beside the status. */
  protected readonly speakable = computed(() => this.from() === 'agent' && !this.speech());
  private readonly settings = inject(Settings);
  private readonly body = viewChild.required<ElementRef<HTMLElement>>('body');

  constructor() {
    inject(DestroyRef).onDestroy(() => this.speech()?.close());
  }

  protected speak() {
    const server = this.settings.server();
    this.speech()?.close();
    if (!server) return;
    // The rendered text, with code blocks fenced: rho has them described.
    const text = this.body().nativeElement.cloneNode(true) as HTMLElement;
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

  /** A mouse button held down on the response. */
  private pressed?: { x: number; y: number; timer: ReturnType<typeof setTimeout> };
  /** The last tap, to tell a double tap. */
  private tapped?: { x: number; y: number; at: number };

  /**
   * Holding the mouse still on a response opens comment mode; dragging selects text.
   * Touch uses a double tap (`release`), since a long touch selects text.
   */
  protected press(e: PointerEvent) {
    this.release();
    if (!this.canComment(e) || e.pointerType !== 'mouse' || e.button !== 0) return;
    const timer = setTimeout(() => this.startCommenting(e.clientY), LONG_PRESS_MS);
    this.pressed = { x: e.clientX, y: e.clientY, timer };
  }

  protected moved(e: PointerEvent) {
    const p = this.pressed;
    if (p && Math.hypot(e.clientX - p.x, e.clientY - p.y) > 5) this.release();
  }

  protected release(e?: PointerEvent) {
    clearTimeout(this.pressed?.timer);
    this.pressed = undefined;
    if (!e || e.pointerType === 'mouse' || !this.canComment(e)) return;
    const t = this.tapped;
    const at = Date.now();
    if (t && at - t.at < DOUBLE_TAP_MS && Math.hypot(e.clientX - t.x, e.clientY - t.y) < 30) {
      this.tapped = undefined;
      this.startCommenting(e.clientY);
    } else {
      this.tapped = { x: e.clientX, y: e.clientY, at };
    }
  }

  /** An agent response, not already commented, and not a press on its buttons or links. */
  private canComment(e: Event) {
    const target = e.target as Element | null;
    return this.from() === 'agent' && !this.commenting() && !target?.closest?.('a, button');
  }

  /** Opens comment mode with the comment box of the block at height `y`. */
  private startCommenting(y: number) {
    this.pressed = undefined;
    // Holding or tapping may have selected a word.
    window.getSelection()?.removeAllRanges();
    this.commenting.set(true);
    afterNextRender(() => this.selectAt(y), { injector: this.injector });
  }

  /** Selects the block at height `y`, or the closest one if `y` is between blocks. */
  private selectAt(y: number) {
    const host = this.host.nativeElement as HTMLElement;
    const blocks = [...host.querySelectorAll<HTMLElement>('app-plan-comments .block')];
    const distance = (b: HTMLElement) => {
      const r = b.getBoundingClientRect();
      return Math.max(0, r.top - y, y - r.bottom);
    };
    const closest = blocks.reduce<HTMLElement | undefined>(
      (best, b) => (!best || distance(b) < distance(best) ? b : best),
      undefined,
    );
    closest?.click();
  }

  /** Session links open in the app, not in a new tab. */
  protected follow(e: MouseEvent) {
    const href = (e.target as Element).closest('a')?.getAttribute('href');
    if (!href?.startsWith(SESSION_LINK)) return;
    e.preventDefault();
    void this.router.navigateByUrl(href);
  }

  protected copied(ok: boolean) {
    if (!ok) return;
    this.done.set(true);
    setTimeout(() => this.done.set(false), 1500);
  }
}

const LONG_PRESS_MS = 500;
const DOUBLE_TAP_MS = 300;

/** FNV-1a over the UTF-16 code units, as hex: a short key for a text. */
function hash(text: string) {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 0x01000193);
  return (h >>> 0).toString(16);
}
