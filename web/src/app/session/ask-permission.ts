import { Component, computed, input } from '@angular/core';
import { RouterLink } from '@angular/router';
import type * as acp from '@agentclientprotocol/sdk';
import { MatButtonModule } from '@angular/material/button';
import { MatCardModule } from '@angular/material/card';
import type { PermissionAsk } from '../acp';
import { MarkdownPipe } from '../markdown';
import { fence } from '../text';
import { DiffSummary } from '../review/diff-summary';
import { drafts, reviewKey, written } from '../review/drafts';
import { blockText, rhoTool } from './session-state';
import { toolBody } from './tool-body';

/** `command` with control and text direction characters as escapes, as they can hide a part of it. */
const visible = (command: string) =>
  command.replace(
    /[^\P{Cc}\n\t]|\p{Bidi_Control}/gu,
    (c) => `\\u{${c.charCodeAt(0).toString(16)}}`,
  );

/** A permission request as a card, e.g. for a command, or for a diff to review on its own page. */
@Component({
  selector: 'app-ask-permission',
  imports: [DiffSummary, MarkdownPipe, RouterLink, MatButtonModule, MatCardModule],
  template: `
    @let a = ask();
    <mat-card appearance="outlined">
      <mat-card-header>
        @if (review()) {
          <div class="heading">
            <mat-card-subtitle>Review requested</mat-card-subtitle>
            <mat-card-title>{{ call()?.title }}</mat-card-title>
          </div>
        } @else {
          <mat-card-title>{{ a.request.toolCall.title }}</mat-card-title>
        }
      </mat-card-header>
      @let callId = a.request.toolCall.toolCallId;
      @if (review()) {
        <mat-card-content><app-diff-summary [call]="call()" /></mat-card-content>
      } @else if (details(); as details) {
        <mat-card-content class="markdown" [innerHTML]="details | markdown" />
      }
      <mat-card-actions align="end">
        @let n = commented();
        @if (review()) {
          <a class="open" matButton="filled" [routerLink]="['review', callId]">
            Open review
            @if (n) {
              ({{ n }} {{ n === 1 ? 'comment' : 'comments' }})
            }
          </a>
        }
        <!-- An answer from here would leave out the comments. -->
        @for (o of n ? [] : a.request.options; track o.optionId) {
          <button
            [matButton]="o.kind.startsWith('allow') && !review() ? 'filled' : 'outlined'"
            (click)="a.answer({ outcome: { outcome: 'selected', optionId: o.optionId } })"
          >
            {{ o.name }}
          </button>
        }
      </mat-card-actions>
    </mat-card>
  `,
  styles: `
    :host {
      display: block;
      overflow-wrap: anywhere;
    }
    mat-card {
      border-color: var(--mat-sys-tertiary);
    }
    mat-card-actions {
      flex-wrap: wrap;
      gap: 8px;
    }
    .heading {
      display: flex;
      flex-direction: column;
      gap: 2px;
      min-width: 0;
    }
    /* Main action first; the answers follow on the right. */
    .open {
      margin-right: auto;
    }
  `,
})
export class AskPermission {
  readonly ask = input.required<PermissionAsk>();
  /** The tool call the request is about, if it is in the transcript. */
  readonly call = input<acp.ToolCall>();

  /** A `PresentDiff` call: the diff is reviewed on its own page. */
  protected readonly review = computed(() => {
    const call = this.call();
    return !!call && rhoTool(call) === 'PresentDiff';
  });

  private readonly comments = drafts(() => {
    const { sessionId, toolCall } = this.ask().request;
    return reviewKey(sessionId, toolCall.toolCallId);
  });
  /** The comments written on the review page and not sent yet. */
  protected readonly commented = computed(() => written(this.comments()).length);

  /**
   * The permission request's content, else the command or content of the call
   * it is about. The model writes the title, so the command itself has to show.
   */
  protected readonly details = computed(() => {
    const a = this.ask();
    const own = (a.request.toolCall.content ?? [])
      .map((c) => (c.type === 'content' ? blockText(c.content) : ''))
      .join('\n\n');
    if (own) return own;
    const call = this.call();
    const command = (call?.rawInput as { command?: unknown } | undefined)?.command;
    if (typeof command === 'string') return fence(visible(command), 'sh');
    return call ? toolBody(call) : '';
  });
}
