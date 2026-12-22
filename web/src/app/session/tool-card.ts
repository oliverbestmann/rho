import { Component, input } from '@angular/core';
import type * as acp from '@agentclientprotocol/sdk';
import { MatExpansionModule } from '@angular/material/expansion';
import { MatIconModule } from '@angular/material/icon';
import { MatProgressSpinnerModule } from '@angular/material/progress-spinner';
import { HighlightCode } from '../highlight';
import { MarkdownPipe } from '../markdown';
import { LazyImage } from './lazy-image';
import { imageRefs } from './session-state';
import { callRuns, hasBody, toolIcon, toolLogo, ToolBodyPipe } from './tool-body';

/** A ShowImage or ShareFile call (see `groupSteps`), open once it has the image or link. */
@Component({
  selector: 'app-tool-card',
  imports: [
    HighlightCode,
    LazyImage,
    MarkdownPipe,
    ToolBodyPipe,
    MatExpansionModule,
    MatIconModule,
    MatProgressSpinnerModule,
  ],
  template: `
    @let c = call();
    <mat-expansion-panel
      class="tool"
      hideToggle
      [disabled]="!hasBody(c)"
      [expanded]="c.status === 'completed'"
      [class.failed]="c.status === 'failed'"
    >
      <mat-expansion-panel-header>
        <mat-panel-title>
          @if (callRuns(c)) {
            <mat-spinner class="status" diameter="20" />
          } @else if (c.status === 'failed') {
            <mat-icon class="status">error</mat-icon>
          } @else if (logo(c); as path) {
            <svg class="status" viewBox="0 0 24 24" aria-hidden="true">
              <path [attr.d]="path" />
            </svg>
          } @else {
            <mat-icon class="status">{{ icon(c) }}</mat-icon>
          }
          <span class="tool-title">{{ c.title }}</span>
        </mat-panel-title>
      </mat-expansion-panel-header>
      <ng-template matExpansionPanelContent>
        @let html = c | toolBody | markdown;
        <div class="markdown" [innerHTML]="html" [appHighlight]="html"></div>
        @for (ref of imageRefs(c); track ref.uri) {
          <app-lazy-image [sessionId]="sessionId()" [image]="ref" />
        }
      </ng-template>
    </mat-expansion-panel>
  `,
  styleUrl: './tool-card.scss',
})
export class ToolCard {
  readonly call = input.required<acp.ToolCall>();
  /** For fetching the call's images. */
  readonly sessionId = input.required<string>();
  protected readonly icon = toolIcon;
  protected readonly logo = toolLogo;
  protected readonly callRuns = callRuns;
  protected readonly hasBody = hasBody;
  protected readonly imageRefs = imageRefs;
}
