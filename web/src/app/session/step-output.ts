import { Component, input } from '@angular/core';
import { HighlightCode } from '../highlight';
import { MarkdownPipe } from '../markdown';
import { AgentLink } from './agent-link';
import { LazyImage } from './lazy-image';
import { agentResult, imageRefs } from './session-state';
import type { Step } from './step-groups';
import { TerminalView } from './terminal';
import { ToolBodyPipe } from './tool-body';

/** What an opened step shows: the thought, terminal output, or the call's content and images. */
@Component({
  selector: 'app-step-output',
  imports: [AgentLink, HighlightCode, LazyImage, MarkdownPipe, TerminalView, ToolBodyPipe],
  template: `
    @let step = this.step();
    @if (step.kind === 'thought') {
      <div class="markdown thought" [innerHTML]="step.text() | markdown"></div>
    } @else if (step.terminal() !== undefined) {
      <app-terminal [data]="step.terminal()!" />
    } @else {
      @let c = step.call();
      @let html = c | toolBody | markdown;
      <div class="markdown" [innerHTML]="html" [appHighlight]="html"></div>
      @for (ref of imageRefs(c); track ref.uri) {
        <app-lazy-image [sessionId]="sessionId()" [image]="ref" />
      }
      @if (agentResult(c); as r) {
        <div class="agent-foot">
          @if (r.steps !== undefined) {
            <span
              >{{ r.steps }} {{ r.steps === 1 ? 'step' : 'steps' }} ·
              {{ r.cost!.toFixed(2) }} USD</span
            >
          }
          <app-agent-link [session]="r.session" />
        </div>
      }
    }
  `,
  styles: `
    :host {
      display: block;
    }
    /* The same dark panel as the running step's last lines. */
    :host > .markdown,
    app-terminal {
      padding: 8px 12px;
      border-radius: 12px;
      background: var(--mat-sys-surface-container-lowest);
    }
    .markdown {
      color: var(--mat-sys-on-surface);
      overflow-x: auto;
    }

    .thought {
      color: var(--mat-sys-on-surface-variant);
      font-style: italic;
    }
    .agent-foot {
      display: flex;
      align-items: center;
      padding: 6px 4px 0;
      font-size: 12px;
      color: var(--mat-sys-on-surface-variant);
    }
  `,
})
export class StepOutput {
  readonly step = input.required<Step>();
  /** For fetching images. */
  readonly sessionId = input.required<string>();
  protected readonly agentResult = agentResult;
  protected readonly imageRefs = imageRefs;
}
