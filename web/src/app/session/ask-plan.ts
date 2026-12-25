import { Component, computed, inject, input, signal } from '@angular/core';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { Acp, PermissionAsk } from '../acp';
import type { Diagram } from '../highlight';
import { drafts, written } from '../review/drafts';
import { FooterActionsTemplate } from './footer-actions';
import { diagramBlock, PlanComments, planBlocks, planMessage } from './plan-comments';

/** A plan to approve; it reads like an answer, its buttons take the composer's place (ADR 0093). */
@Component({
  selector: 'app-ask-plan',
  host: { '(diagram)': 'commentable($any($event).detail)' },
  imports: [FooterActionsTemplate, PlanComments, MatButtonModule, MatIconModule],
  template: `
    <div class="head">
      <span class="avatar"><mat-icon>checklist</mat-icon></span>
      <span><b>Plan</b> · waiting for your approval</span>
    </div>
    <div class="markdown">
      <app-plan-comments [plan]="plan()" [(comments)]="comments" [(selected)]="selected" />
    </div>
    <ng-template appFooterActions>
      @let n = count();
      @for (o of ask().request.options; track o.optionId) {
        @if (!o.kind.startsWith('allow')) {
          <button
            matButton="outlined"
            [disabled]="sending()"
            (click)="
              n
                ? sendComments()
                : ask().answer({ outcome: { outcome: 'selected', optionId: o.optionId } })
            "
          >
            Request changes{{ n ? ' (' + n + ')' : '' }}
          </button>
        }
      }
      @for (o of ask().request.options; track o.optionId) {
        @if (o.kind.startsWith('allow')) {
          <button matButton="filled" [disabled]="sending()" (click)="approve(o.optionId)">
            <mat-icon>check</mat-icon>{{ o.name }}
          </button>
        }
      }
    </ng-template>
  `,
  styleUrl: './ask-head.scss',
})
export class AskPlan {
  readonly ask = input.required<PermissionAsk>();
  readonly plan = input.required<string>();
  private readonly acp = inject(Acp);
  /** Comments on the plan's blocks, by block index. */
  protected readonly comments = drafts(
    () => `rho.plan-comments.${this.ask().sessionId}.${this.ask().request.toolCall.toolCallId}`,
  );
  protected readonly sending = signal(false);
  protected readonly count = computed(() => written(this.comments()).length);
  /** The block whose comment is open. */
  protected readonly selected = signal<number | undefined>(undefined);

  /** Approves; the comments reach the model with the approval, as small additions. */
  protected async approve(optionId: string) {
    const a = this.ask();
    if (!this.count()) return a.answer({ outcome: { outcome: 'selected', optionId } });
    const text = planMessage(
      planBlocks(this.plan()),
      this.comments(),
      'I approved the plan. Take these comments into account while implementing it:',
    );
    // Sent first, so they are in the inbox when the approved call ends.
    if (!(await this.sent(this.acp.send(a.sessionId, text, { steer: true })))) return;
    a.answer({ outcome: { outcome: 'selected', optionId } });
  }

  /** A diagram of the plan opened full screen offers a comment on its block. */
  protected commentable(diagram: Diagram) {
    const i = diagramBlock(this.plan(), diagram);
    if (i >= 0) diagram.comment = () => this.selected.set(i);
  }

  protected sendComments() {
    const a = this.ask();
    const text = planMessage(planBlocks(this.plan()), this.comments());
    void this.sent(this.acp.rejectWith(a, text));
  }

  /** Whether rho took the comments; they stay if not. */
  private async sent(sending: Promise<boolean>) {
    this.sending.set(true);
    const sent = await sending;
    this.sending.set(false);
    if (sent) this.comments.set({});
    return sent;
  }
}
