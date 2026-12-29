import { Component, computed, ElementRef, inject, input, model } from '@angular/core';
import { TextFieldModule } from '@angular/cdk/text-field';
import { MatIconModule } from '@angular/material/icon';
import { lexer, Tokens } from 'marked';
import { MarkdownPipe } from '../markdown';
import { Comments, written } from '../review/drafts';
import { Autofocus } from '../autofocus';
import { Diagram, HighlightCode } from '../highlight';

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
 * opens a comment bubble under it (ADR 0076, 0093). A tap elsewhere closes it;
 * a cleared comment is gone.
 */
@Component({
  selector: 'app-plan-comments',
  imports: [MarkdownPipe, TextFieldModule, MatIconModule, Autofocus, HighlightCode],
  host: { '(document:click)': 'outside($event)' },
  template: `
    <div class="hint"><mat-icon>touch_app</mat-icon>Tap a paragraph to comment on it</div>
    @for (b of blocks(); track $index; let i = $index) {
      @let html = b.raw | markdown;
      <div
        #block
        class="block"
        tabindex="0"
        [class.item]="b.item"
        [class.first]="b.item?.first"
        [class.last]="b.item?.last"
        [class.selected]="selected() === i"
        [class.commented]="!!comments()[i]?.trim()"
        [style.--depth]="b.item?.depth"
        [innerHTML]="html"
        [appHighlight]="html"
        (click)="select(i, $event)"
        (keydown.enter)="select(i, $event)"
      ></div>
      @if (selected() === i) {
        <div class="thread" [style.--depth]="b.item?.depth">
          <textarea
            class="comment-input"
            placeholder="Comment"
            aria-label="Comment"
            cdkTextareaAutosize
            appAutofocus
            [value]="comments()[i] ?? ''"
            (input)="set(i, $any($event.target).value)"
            (keydown.control.enter)="selected.set(undefined); block.focus()"
            (keydown.escape)="selected.set(undefined); block.focus()"
          ></textarea>
        </div>
      } @else if (comments()[i]?.trim()) {
        <div class="thread" [style.--depth]="b.item?.depth">
          <button
            type="button"
            class="comment-text"
            [textContent]="comments()[i]"
            (click)="selected.set(i)"
          ></button>
        </div>
      }
    }
  `,
  styles: `
    :host {
      display: block;
    }
    .hint {
      display: flex;
      align-items: center;
      gap: 8px;
      margin: 8px 0 4px;
      font: var(--mat-sys-body-small);
      color: var(--mat-sys-on-surface-variant);
    }
    .hint mat-icon {
      font-size: 16px;
      width: 16px;
      height: 16px;
    }
    /* The spacing is padding, so the highlight covers it and the comment joins it. */
    /* A nested item starts where a nested list indents. */
    .block {
      cursor: pointer;
      margin-inline: calc(var(--depth, 0) * var(--list-indent, 1.75em) - 8px) -8px;
      padding: 0.5em 8px;
      border-radius: 14px;
      transition: background 0.15s;
    }
    /* Items match the rendered list's gap, split across top and bottom padding so the highlight does not jump. */
    .item {
      padding-block: calc(var(--list-gap, 0.5em) / 2);
    }
    .item.first {
      margin-top: calc(0.5em - var(--list-gap, 0.5em) / 2);
    }
    .item.last:not(:has(+ .thread)) {
      margin-bottom: calc(0.5em - var(--list-gap, 0.5em) / 2);
    }
    .commented,
    .commented + .thread {
      background: color-mix(in srgb, var(--mat-sys-tertiary) 10%, transparent);
    }
    .selected,
    .selected + .thread {
      background: color-mix(in srgb, var(--mat-sys-tertiary) 18%, transparent);
    }
    .block:has(+ .thread) {
      border-bottom-left-radius: 0;
      border-bottom-right-radius: 0;
    }
    .thread {
      margin: 0 -8px 0.5em calc(var(--depth, 0) * var(--list-indent, 1.75em) - 8px);
      padding: 0 8px 8px;
      border-radius: 0 0 14px 14px;
    }
    /* Comments are chat bubbles, indented under their block. */
    .comment-text,
    .comment-input {
      margin-left: 24px;
      padding: 8px 12px;
      border-radius: 14px 14px 14px 4px;
    }
    .comment-text {
      width: fit-content;
      max-width: calc(100% - 24px);
      box-sizing: border-box;
      background: var(--mat-sys-tertiary-container);
      color: var(--mat-sys-on-tertiary-container);
    }
    .comment-input {
      width: calc(100% - 24px - 28px);
      border: 2px solid var(--mat-sys-tertiary);
    }
    /* The tertiary border shows the focus. */
    .comment-input:focus {
      outline: none;
    }
  `,
})
export class PlanComments {
  readonly plan = input.required<string>();
  /** By block index. */
  readonly comments = model.required<Comments>();

  protected readonly blocks = computed(() => planBlocks(this.plan()));
  /** The block whose comment is open. */
  readonly selected = model<number | undefined>(undefined);
  private readonly el = inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;

  /** A tap outside the plan closes the comment; one on a block is handled there. */
  protected outside(event: MouseEvent) {
    if (!this.el.contains(event.target as Node)) this.selected.set(undefined);
  }

  protected select(i: number, event: Event) {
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

/** The index of the block of `plan` that holds the diagram, to comment on it; -1 if none does. */
export function diagramBlock(plan: string, diagram: Diagram) {
  const source = diagram.source?.trim();
  return source ? planBlocks(plan).findIndex((b) => b.raw.includes(source)) : -1;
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
    const lead = item.tokens
      .slice(0, nested)
      .map((t) => t.raw)
      .join('')
      .trimEnd();
    block(marker + lead.replace(/\n(?!\n)/g, `\n${' '.repeat(marker.length)}`), depth);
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
