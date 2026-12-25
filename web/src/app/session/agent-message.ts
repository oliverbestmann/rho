import { ClipboardModule } from '@angular/cdk/clipboard';
import {
  Component,
  computed,
  DestroyRef,
  ElementRef,
  inject,
  input,
  linkedSignal,
  signal,
  untracked,
  viewChild,
} from '@angular/core';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { Acp } from '../acp';
import type { Diagram } from '../highlight';
import { drafts, written } from '../review/drafts';
import { Settings } from '../settings';
import { FooterActionsTemplate } from './footer-actions';
import { MessageText } from './message-text';
import { diagramBlock, PlanComments, planBlocks, planMessage } from './plan-comments';
import { TurnUsage } from './session-state';
import { Speech } from './speech';
import { SpeechPlayer } from './speech-player';

/** An answer of the agent over the full width (ADR 0093), to copy, comment on or hear. */
@Component({
  selector: 'app-agent-message',
  imports: [
    ClipboardModule,
    FooterActionsTemplate,
    MatButtonModule,
    MatIconModule,
    MessageText,
    PlanComments,
    SpeechPlayer,
  ],
  host: { '(diagram)': 'commentable($any($event).detail)' },
  template: `
    <!-- Hidden, not removed: reading aloud takes its text. -->
    <app-message-text #body [hidden]="commenting()" [text]="text()" />
    @if (commenting()) {
      <div class="markdown">
        <app-plan-comments [plan]="text()" [(comments)]="comments" [(selected)]="selected" />
      </div>
      <ng-template [appFooterActions]="endComments">
        <button matButton="outlined" (click)="endComments()">Cancel</button>
        @let n = commented();
        <button matButton="filled" [disabled]="!n || sending()" (click)="sendComments()">
          <mat-icon>send</mat-icon>Send {{ n || '' }} {{ n === 1 ? 'comment' : 'comments' }}
        </button>
      </ng-template>
    }
    @if (speech(); as s) {
      <app-speech-player [speech]="s" (stopped)="s.close(); speech.set(undefined)" />
    }
    @if (!commenting() && (long() || turn())) {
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
          @if (!streaming()) {
            <button
              class="edit"
              type="button"
              title="Comment"
              aria-label="Comment on response"
              (click)="commenting.set(true)"
            >
              <mat-icon>rate_review</mat-icon>
            </button>
          }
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
          <button class="usage" type="button" (click)="detailed.set(!detailed())">
            {{ detailed() ? usageDetail(t) : usage(t) }}
          </button>
        }
      </div>
    }
  `,
  styles: `
    :host {
      display: block;
      align-self: stretch;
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
      position: relative;
      display: flex;
      padding: 6px;
      border: none;
      border-radius: var(--mat-sys-corner-full);
      background: none;
      color: inherit;
      cursor: pointer;
    }
    .actions button::after {
      content: '';
      position: absolute;
      inset: -5px -2px;
    }
    .actions button:hover {
      background: color-mix(in srgb, currentColor 8%, transparent);
    }
    .actions .usage {
      margin-left: auto;
      font: inherit;
      font-size: 12px;
      text-align: end;
      font-variant-numeric: tabular-nums;
    }
    .actions mat-icon {
      font-size: 18px;
      width: 18px;
      height: 18px;
    }
  `,
})
export class AgentMessage {
  readonly text = input.required<string>();
  /** The session, which comments are sent to. */
  readonly sessionId = input.required<string>();
  /** What the turn used, on its answer. */
  readonly turn = input<TurnUsage>();
  /** The text may still grow. Its comments are kept by the text, so they have to wait. */
  readonly streaming = input(false);
  protected readonly done = signal(false);
  /** A tap on the turn's usage shows its parts. */
  protected readonly detailed = signal(false);
  /** 400+ characters in more than one paragraph; shorter answers get no copy, comment or read aloud. */
  protected readonly long = computed(() => {
    const text = this.text().trim();
    return text.length >= 400 && /\n\s*\n/.test(text);
  });
  /** Kept per session and text: a finished response does not change, entries have no id. */
  private readonly key = computed(
    () => `rho.response-comments.${this.sessionId()}.${hash(this.text())}`,
  );
  protected readonly comments = drafts(this.key);
  protected readonly commented = computed(() => written(this.comments()).length);
  /** Comment mode; a response with drafts opens in it. */
  protected readonly commenting = linkedSignal(() => {
    this.key();
    return untracked(() => this.commented() > 0);
  });
  protected readonly sending = signal(false);
  /** The block whose comment is open in comment mode. */
  protected readonly selected = signal<number | undefined>(undefined);
  protected readonly speech = signal<Speech | undefined>(undefined);
  private readonly acp = inject(Acp);
  private readonly settings = inject(Settings);
  private readonly body = viewChild.required('body', { read: ElementRef<HTMLElement> });
  /** An arrow function: the footer calls it without `this`. */
  protected readonly endComments = () => this.commenting.set(false);

  constructor() {
    inject(DestroyRef).onDestroy(() => this.speech()?.close());
  }

  protected speak() {
    const server = this.settings.server();
    this.speech()?.close();
    if (!server) return;
    // The rendered text, with code blocks fenced: rho has them described.
    const text = this.body().nativeElement.cloneNode(true) as HTMLElement;
    text.querySelectorAll('.diagram, .copy').forEach((el) => el.remove());
    text
      .querySelectorAll('pre')
      .forEach((pre) => pre.replaceWith(`\n\`\`\`\n${pre.textContent}\n\`\`\`\n`));
    this.speech.set(new Speech(server, text.textContent?.trim() ?? ''));
  }

  /** Sends the comments as a prompt, queued in rho while a turn runs. */
  protected async sendComments() {
    const text = planMessage(
      planBlocks(this.text()),
      this.comments(),
      'Comments on your response:',
    );
    this.sending.set(true);
    const sent = await this.acp.send(this.sessionId(), text);
    this.sending.set(false);
    // The drafts stay if rho did not take them.
    if (!sent) return;
    this.comments.set({});
    this.commenting.set(false);
  }

  /** A diagram opened full screen offers a comment on its block. */
  protected commentable(diagram: Diagram) {
    const i = diagramBlock(this.text(), diagram);
    if (i < 0 || this.streaming()) return;
    diagram.comment = () => {
      this.commenting.set(true);
      this.selected.set(i);
    };
  }

  /** "12.4k tokens · $0.21". */
  protected usage(t: TurnUsage) {
    const cost = t.cost > 0 ? ` · ${t.cost < 0.01 ? '<$0.01' : `$${t.cost.toFixed(2)}`}` : '';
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
