import { Component, computed, inject, input, linkedSignal, resource, signal } from '@angular/core';
import { ActivatedRoute, Router, RouterLink } from '@angular/router';
import { TextFieldModule } from '@angular/cdk/text-field';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { MatProgressSpinnerModule } from '@angular/material/progress-spinner';
import { MatToolbarModule } from '@angular/material/toolbar';
import { Acp, PermissionAsk } from '../acp';
import { valueOf } from '../resource';
import { fence } from '../text';
import type { DiffFile } from './diff';
import { diffLink, Diffs, totals } from './diffs';
import { Comments, drafts, reviewKey, written } from './drafts';
import { lineKey, ReviewFile } from './review-file';

/** The key of the overall comment in the drafts. */
const OVERALL = 'overall';

/**
 * The diff of a `PresentDiff` call, GitHub style: tap a line to comment on
 * it, then approve or request changes (ADR 0076).
 */
@Component({
  selector: 'app-review',
  imports: [
    RouterLink,
    TextFieldModule,
    MatButtonModule,
    MatIconModule,
    MatProgressSpinnerModule,
    MatToolbarModule,
    ReviewFile,
  ],
  templateUrl: './review.html',
  styleUrl: './review.scss',
})
export class Review {
  /** Route parameters. */
  readonly id = input.required<string>();
  readonly callId = input.required<string>();

  protected readonly acp = inject(Acp);
  private readonly router = inject(Router);
  private readonly route = inject(ActivatedRoute);
  private readonly diffs = inject(Diffs);

  private readonly opened = computed(() => {
    const agent = this.acp.agent();
    return agent && this.acp.session(agent, this.id());
  });

  /**
   * The share link to the diff file, from the call's content. The last one stays while
   * offline, so the page keeps its place and its Viewed marks.
   */
  protected readonly link = linkedSignal<
    { callId: string; link: string | undefined },
    string | undefined
  >({
    source: () => {
      const state = this.opened()?.state;
      // `call` reads a map: new entries are what changes it.
      state?.entries();
      return { callId: this.callId(), link: diffLink(state?.call(this.callId())) };
    },
    computation: ({ callId, link }, prev) =>
      link ?? (prev?.source.callId === callId ? prev.value : undefined),
  });

  /** Offline, or the session is not loaded yet: whether the review was answered is not known. */
  protected readonly loading = computed(() => this.opened()?.loading() ?? true);

  protected readonly diff = resource({
    params: () => this.link(),
    loader: ({ params: link }) => this.diffs.get(link),
  });

  protected readonly files = computed(() => valueOf(this.diff) ?? []);

  protected readonly totals = computed(() => totals(this.files()));

  /** The permission request on the call, while it waits. */
  protected readonly ask = computed(() =>
    this.acp
      .asks()
      .find(
        (a): a is PermissionAsk =>
          a.kind === 'permission' && a.request.toolCall.toolCallId === this.callId(),
      ),
  );

  protected readonly comments = drafts(() => reviewKey(this.id(), this.callId()));
  protected readonly count = computed(() => written(this.comments()).length);
  protected readonly sending = signal(false);
  /** The line with the open comment box, by `lineKey`. */
  protected readonly selected = signal<string | undefined>(undefined);
  protected readonly OVERALL = OVERALL;

  protected setOverall(text: string) {
    this.comments.update((c) => ({ ...c, [OVERALL]: text }));
  }

  protected async approve() {
    const ask = this.ask();
    const allow = ask?.request.options.find((o) => o.kind.startsWith('allow'));
    if (!ask || !allow) return;
    // Sent first, so the model gets them with the approval.
    if (this.count()) {
      const text = `I approved the changes, with comments:\n\n${this.message()}`;
      if (!(await this.sent(this.acp.send(this.id(), text, { steer: true })))) return;
    }
    ask.answer({ outcome: { outcome: 'selected', optionId: allow.optionId } });
    this.done();
  }

  /** Request changes while the call waits, else send the comments as a prompt. */
  protected async send() {
    const ask = this.ask();
    if (this.count()) {
      const text = this.message();
      const sending = ask ? this.acp.rejectWith(ask, text) : this.acp.send(this.id(), text);
      if (!(await this.sent(sending))) return;
    } else if (ask) {
      const reject = ask.request.options.find((o) => o.kind.startsWith('reject'));
      if (!reject) return;
      ask.answer({ outcome: { outcome: 'selected', optionId: reject.optionId } });
    }
    this.done();
  }

  /** Whether rho took the comments; they stay if not. */
  private async sent(sending: Promise<boolean>) {
    this.sending.set(true);
    const sent = await sending;
    this.sending.set(false);
    if (sent) this.comments.set({});
    return sent;
  }

  private message() {
    return reviewMessage(this.files(), this.comments());
  }

  private done() {
    void this.router.navigate(['../..'], { relativeTo: this.route });
  }
}

/** The prompt with the line comments in diff order, the overall comment last. */
export function reviewMessage(files: DiffFile[], comments: Comments) {
  const parts: string[] = [];
  files.forEach((f, fi) =>
    f.hunks.forEach((h, hi) =>
      h.lines.forEach((l, li) => {
        const text = comments[lineKey(fi, hi, li)]?.trim();
        if (!text) return;
        const where = l.new !== undefined ? `${f.path}:${l.new}` : `${f.path} (old line ${l.old})`;
        const sign = { add: '+', del: '-', ctx: ' ' }[l.kind];
        parts.push(`**${where}**\n${fence(`${sign}${l.text}`, 'diff')}\n\n${text}`);
      }),
    ),
  );
  const overall = comments[OVERALL]?.trim();
  if (overall) parts.push(overall);
  return `Review comments:\n\n${parts.join('\n\n')}`;
}
