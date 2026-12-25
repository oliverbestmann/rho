import { Component, computed, input, linkedSignal, model, resource, signal } from '@angular/core';
import { TextFieldModule } from '@angular/cdk/text-field';
import { MatButtonModule } from '@angular/material/button';
import { MatCheckboxModule } from '@angular/material/checkbox';
import { MatIconModule } from '@angular/material/icon';
import { Autofocus } from '../autofocus';
import { loadHighlighter } from '../highlight';
import { valueOf } from '../resource';
import { DiffFile, highlightFile, lineCount } from './diff';
import { Comments } from './drafts';

/** The key of a line's comment in the drafts, by the indexes of its file, hunk and line. */
export function lineKey(file: number, hunk: number, line: number) {
  return `${file}:${hunk}:${line}`;
}

/** One file of a diff: its hunks, where a tap on a line opens a comment. */
@Component({
  selector: 'app-review-file',
  imports: [Autofocus, MatButtonModule, MatCheckboxModule, MatIconModule, TextFieldModule],
  templateUrl: './review-file.html',
  styleUrl: './review-file.scss',
})
export class ReviewFile {
  readonly file = input.required<DiffFile>();
  /** Its place in the diff, for `lineKey`. */
  readonly index = input.required<number>();
  /** The comments of the whole diff, by `lineKey`. */
  readonly comments = model.required<Comments>();
  /** The line with the open comment box, over all files. */
  readonly selected = model.required<string | undefined>();

  /** So many lines that showing them blocks the page for a while. */
  protected readonly large = computed(() => lineCount(this.file()) > 2_000);
  protected readonly collapsed = linkedSignal(() => this.large());
  protected readonly viewed = signal(false);
  protected readonly lineKey = lineKey;

  private readonly hljs = resource({ loader: () => loadHighlighter() });
  /** The line HTML by hunk, made when the lines first show; plain until highlight.js is loaded. */
  protected readonly html = computed(() => highlightFile(valueOf(this.hljs), this.file()));

  /** About the height of the lines, held while they are not rendered yet. */
  protected readonly estimate = computed(
    () => (this.file().hunks.length + lineCount(this.file())) * 19,
  );

  /** A viewed file collapses, like on GitHub. */
  protected setViewed(on: boolean) {
    this.viewed.set(on);
    this.collapsed.set(on);
  }

  protected select(key: string) {
    this.selected.update((s) => (s === key ? undefined : key));
  }

  /** The lines are no tab stops, as there are too many: arrow keys move between them. */
  protected onKey(e: KeyboardEvent) {
    const at = e.target as HTMLElement;
    const box = e.currentTarget as HTMLElement;
    // Not in a comment.
    if (at !== box && !at.matches('.line')) return;
    const lines = [...box.querySelectorAll<HTMLElement>('.line')];
    const i = lines.indexOf(at);
    if (e.key === 'ArrowDown') lines[i + 1]?.focus();
    else if (e.key === 'ArrowUp') lines[i - 1]?.focus();
    else if (e.key === 'Enter') at.click();
    else return;
    e.preventDefault();
  }

  protected set(key: string, text: string) {
    this.comments.update((c) => ({ ...c, [key]: text }));
  }
}
