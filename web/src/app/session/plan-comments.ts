import { Component, computed, input, model, signal } from '@angular/core';
import { TextFieldModule } from '@angular/cdk/text-field';
import { MatButtonModule } from '@angular/material/button';
import { lexer, Tokens } from 'marked';
import { MarkdownPipe } from '../markdown';
import { Comments, written } from '../review/drafts';
import { Autofocus } from '../autofocus';

/** A top-level block of the plan, or one item of a list, nested ones included. */
export interface Block {
  raw: string;
  /**
   * A list item: `first` and `last` of a top-level list keep the list's spacing,
   * `depth` counts the lists it is nested in.
   */
  item?: { first: boolean; last: boolean; depth: number };
}

/**
 * A plan as markdown, block by block: tapping a block highlights it and
 * opens a comment box under it (ADR 0076).
 */
@Component({
  selector: 'app-plan-comments',
  imports: [MarkdownPipe, TextFieldModule, MatButtonModule, Autofocus],
  template: `
    @for (b of blocks(); track $index; let i = $index) {
      <div
        class="block"
        [class.item]="b.item"
        [class.first]="b.item?.first"
        [class.last]="b.item?.last"
        [class.selected]="selected() === i"
        [class.commented]="!!comments()[i]?.trim()"
        [style.--depth]="b.item?.depth"
        [innerHTML]="b.raw | markdown"
        (click)="select(i, $event)"
      ></div>
      @if (selected() === i) {
        <div class="thread" [style.--depth]="b.item?.depth">
          <textarea
            class="comment-input"
            placeholder="Comment"
            aria-label="Comment"
            cdkTextareaAutosize
            cdkAutosizeMinRows="2"
            appAutofocus
            [value]="comments()[i] ?? ''"
            (input)="set(i, $any($event.target).value)"
            (keydown.control.enter)="selected.set(undefined)"
          ></textarea>
          <div class="comment-actions">
            <button matButton (click)="set(i, ''); selected.set(undefined)">Delete</button>
            <button matButton="tonal" (click)="selected.set(undefined)">Done</button>
          </div>
        </div>
      } @else if (comments()[i]?.trim()) {
        <div class="thread" [style.--depth]="b.item?.depth">
          <div class="comment-text" (click)="selected.set(i)">{{ comments()[i] }}</div>
        </div>
      }
    }
  `,
  styles: `
    :host {
      display: block;
    }
    /* The spacing is padding, so the highlight covers it and the comment joins it. */
    /* A nested item starts where the browser indents a nested list. */
    .block {
      cursor: pointer;
      margin-inline: calc(var(--depth, 0) * 40px - 8px) -8px;
      padding: 0.5em 8px;
      border-radius: var(--mat-sys-corner-small);
      transition: background 0.15s;
    }
    /* Items sit as close as in the rendered response; a highlighted one gets room around its text. */
    .item {
      padding-block: 0;
    }
    .item.selected,
    .item.commented {
      padding-block: 0.25em;
    }
    .item.first {
      padding-top: 0.5em;
    }
    .item.last {
      padding-bottom: 0.5em;
    }
    .commented,
    .commented + .thread {
      background: color-mix(in srgb, var(--mat-sys-tertiary) 10%, transparent);
    }
    .selected,
    .selected + .thread {
      background: color-mix(in srgb, var(--mat-sys-tertiary) 22%, transparent);
    }
    .block:has(+ .thread) {
      border-bottom-left-radius: 0;
      border-bottom-right-radius: 0;
    }
    .thread {
      margin: 0 -8px 0.5em calc(var(--depth, 0) * 40px - 8px);
      padding: 0 8px 8px;
      border-radius: 0 0 var(--mat-sys-corner-small) var(--mat-sys-corner-small);
    }
    .comment-text {
      padding: 8px 12px;
      border-radius: var(--mat-sys-corner-small);
      background: var(--mat-sys-surface);
    }
  `,
})
export class PlanComments {
  readonly plan = input.required<string>();
  /** By block index. */
  readonly comments = model.required<Comments>();

  protected readonly blocks = computed(() => planBlocks(this.plan()));
  protected readonly selected = signal<number | undefined>(undefined);

  protected select(i: number, event: MouseEvent) {
    // Links still open.
    if ((event.target as HTMLElement).closest('a')) return;
    this.selected.update((s) => (s === i ? undefined : i));
  }

  protected set(i: number, text: string) {
    this.comments.update((c) => ({ ...c, [i]: text }));
  }
}

export function planBlocks(plan: string): Block[] {
  const out: Block[] = [];
  for (const t of lexer(plan)) {
    if (t.type === 'space') continue;
    if (t.type !== 'list') {
      out.push({ raw: t.raw.trimEnd() });
      continue;
    }
    const start = out.length;
    listItems(t as Tokens.List, 0, out);
    out[start].item!.first = true;
    out[out.length - 1].item!.last = true;
  }
  return out;
}

/** The items of `list` as blocks; an item with a nested list keeps only its own text. */
function listItems(list: Tokens.List, depth: number, out: Block[]) {
  const block = (raw: string, depth: number) =>
    out.push({ raw: raw.trimEnd(), item: { first: false, last: false, depth } });
  for (const item of list.items) {
    const nested = item.tokens.findIndex((t) => t.type === 'list');
    if (nested < 0) {
      // Its own number, so an ordered list still counts on: marked sets `start`.
      block(item.raw, depth);
      continue;
    }
    const marker = /^\s*(?:[-*+]|\d+[.)])[ \t]*/.exec(item.raw)?.[0] ?? '- ';
    block(
      marker +
        item.tokens
          .slice(0, nested)
          .map((t) => t.raw)
          .join(''),
      depth,
    );
    for (const t of item.tokens.slice(nested)) {
      if (t.type === 'list') listItems(t as Tokens.List, depth + 1, out);
      else if (t.type !== 'space') block(t.raw, depth + 1);
    }
  }
}

export function planMessage(
  blocks: Block[],
  comments: Comments,
  heading = 'Comments on the plan:',
) {
  const parts = written(comments)
    .sort(([a], [b]) => +a - +b)
    .map(([i, text]) => `${quote(blocks[+i]?.raw ?? '')}\n\n${text.trim()}`);
  return `${heading}\n\n${parts.join('\n\n')}`;
}

const quote = (text: string) =>
  text
    .split('\n')
    .map((l) => `> ${l}`)
    .join('\n');
