import { Component, computed, input, output } from '@angular/core';
import { NgTemplateOutlet } from '@angular/common';
import type * as acp from '@agentclientprotocol/sdk';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { AgentMessage } from './agent-message';
import { EventLine } from './event';
import { ChatMessage } from './message';
import { Entry, imageRefs, rhoTool } from './session-state';
import { ShownImages } from './shown-images';
import type { Item } from './step-groups';
import { Steps } from './steps';
import type { Title } from './titles';
import { ToolCard } from './tool-card';

/** Items per chunk, see `Transcript.chunks`. */
const CHUNK = 20;

/** A sub agent's first prompt, with the text to show for it. */
export interface Brief {
  entry: Entry;
  text: string;
}

/** A session's messages, steps and events, as items of the list around it. */
@Component({
  selector: 'app-transcript',
  imports: [
    NgTemplateOutlet,
    AgentMessage,
    ChatMessage,
    EventLine,
    MatButtonModule,
    MatIconModule,
    ShownImages,
    Steps,
    ToolCard,
  ],
  template: `
    <ng-template #titleLine let-t>
      <h2 class="title-line" [attr.data-title]="t.seq">
        <mat-icon>title</mat-icon><span>{{ t.title }}</span>
      </h2>
    </ng-template>
    @for (chunk of chunks(); track chunk.key) {
      @defer (on viewport; when chunk.eager || chunk.titles.includes($any(jumpedTo()))) {
        @for (entry of chunk.items; track $index) {
          @if (titles().get($any(entry)); as t) {
            <ng-container
              [ngTemplateOutlet]="titleLine"
              [ngTemplateOutletContext]="{ $implicit: t }"
            />
          }
          @switch (entry.kind) {
            @case ('user') {
              @if (entry === brief()?.entry) {
                <!-- A sub agent's brief from its parent, outlined like a message. -->
                <app-message from="note" cls="message" [text]="brief()!.text" />
              } @else {
                <app-message from="user" [text]="entry.text()" />
              }
            }
            @case ('agent') {
              <app-agent-message
                [text]="entry.text()"
                [sessionId]="sessionId()"
                [turn]="entry.turn?.()"
                [streaming]="running() && entry === items().at(-1)"
              />
            }
            @case ('note') {
              <app-message from="note" [text]="entry.text()" [cls]="entry.cls ?? ''" />
            }
            @case ('steps') {
              <app-steps
                [steps]="entry.steps"
                [sessionId]="sessionId()"
                [live]="entry === live()"
                [end]="entry.end"
              />
            }
            @case ('event') {
              <app-event [call]="entry.tool.call()" />
              @if (entry === stopped()) {
                <button matButton="outlined" class="continue" (click)="continued.emit()">
                  <mat-icon>play_arrow</mat-icon>Continue
                </button>
              }
            }
            @case ('tool') {
              <!-- Only ShowImage and ShareFile, see groupSteps. -->
              @if (shownImages(entry.call()); as refs) {
                <app-shown-images [call]="entry.call()" [refs]="refs" [sessionId]="sessionId()" />
              } @else {
                <app-tool-card [call]="entry.call()" [sessionId]="sessionId()" />
              }
            }
          }
        }
      } @placeholder {
        <div class="chunk-placeholder">
          <!-- The title pill reads these lines, and a jump goes to them. -->
          @for (t of chunk.titles; track t.seq) {
            <ng-container
              [ngTemplateOutlet]="titleLine"
              [ngTemplateOutletContext]="{ $implicit: t }"
            />
          }
        </div>
      }
    }
  `,
  styles: `
    :host {
      display: contents;
    }
    /* A new or animating entry does not lay out the others. Not paint: it would clip focus rings. */
    :host > * {
      contain: layout;
    }
    /* Stands in for a chunk of older entries until it is scrolled to. */
    .chunk-placeholder {
      height: 500px;
    }
    /* A new title, above the prompt that led to it (ADR 0098). */
    .title-line {
      display: flex;
      align-items: center;
      gap: 8px;
      margin: 0;
      /* Under the title pill after a jump. */
      scroll-margin-top: 56px;
      color: var(--mat-sys-primary);
      font: var(--mat-sys-label-large);
      &::before,
      &::after {
        content: '';
        flex: 1 0 16px;
        height: 1px;
        background: var(--mat-sys-outline-variant);
      }
      mat-icon {
        flex: none;
        font-size: 16px;
        width: 16px;
        height: 16px;
      }
      span {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
      }
    }
    /* Under the line of a turn that ended early. */
    .continue {
      align-self: center;
    }
  `,
})
export class Transcript {
  readonly sessionId = input.required<string>();
  readonly items = input.required<Item[]>();
  /** A turn runs, so the last entry may still grow. */
  readonly running = input(false);
  /** The steps the running turn works on. */
  readonly live = input<Item>();
  /** The line of a turn that ended early, which offers Continue. */
  readonly stopped = input<Item>();
  readonly brief = input<Brief>();
  /** The titles, by the prompt their line goes above. */
  readonly titles = input<ReadonlyMap<Entry, Title>>(new Map());
  /** The title the user jumped to: its chunk renders at once. */
  readonly jumpedTo = input<Title>();
  /** How many items each load of older messages put in front, the last load first. */
  readonly older = input<number[]>([]);
  /** Continue was tapped. */
  readonly continued = output();

  /**
   * The items in chunks of `CHUNK`, keyed per session so the switcher does not reuse a
   * rendered chunk. Only the chunks with the last `CHUNK` items render at once, the older
   * ones when scrolled to: `@defer` keeps them once shown. Older items get chunks of their
   * own, so the others keep their key and their elements.
   */
  protected readonly chunks = computed(() => {
    const items = this.items();
    const id = this.sessionId();
    const titles = this.titles();
    const older = this.older();
    const first = older.reduce((sum, n) => sum + n, 0);
    const chunks = [];
    let start = 0;
    for (const size of [...older, items.length]) {
      const last = Math.min(start + size, items.length);
      while (start < last) {
        const end = Math.min(start + CHUNK, last);
        const part = items.slice(start, end);
        chunks.push({
          key: `${id}:${start - first}`,
          items: part,
          titles: part.flatMap((item) => titles.get(item as Entry) ?? []),
          eager: end > items.length - CHUNK,
        });
        start = end;
      }
    }
    return chunks;
  });

  /** The images of a finished ShowImage call, shown without a card; undefined for a card. */
  protected shownImages(call: acp.ToolCall) {
    if (rhoTool(call) !== 'ShowImage' || call.status !== 'completed') return undefined;
    const refs = imageRefs(call);
    return refs.length ? refs : undefined;
  }
}
