import {
  afterRenderEffect,
  booleanAttribute,
  Component,
  ElementRef,
  inject,
  input,
  model,
  untracked,
  viewChild,
} from '@angular/core';
import { MarkdownPipe } from '../markdown';

/** The newest thought's last lines, under the steps' row or in the opened list (ADR 0093). */
@Component({
  selector: '[appThoughtTail]',
  imports: [MarkdownPipe],
  host: { '[class.held]': 'held()', '[class.in-row]': 'inRow()' },
  template: `
    @if (held()) {
      <div class="label">Last thought</div>
    }
    <div #lines class="lines">
      <div class="markdown" [innerHTML]="appThoughtTail() | markdown"></div>
    </div>
  `,
  styles: `
    /*
     * Grows to ten lines, newest at the bottom; then older lines fade out at the top.
     * The minimum height keeps it from shrinking during the turn.
     */
    :host {
      display: flex;
      flex-direction: column;
      justify-content: flex-end;
      max-height: calc(10 * 1.5em + 16px);
      margin: 0 12px 12px;
      padding: 8px 12px 8px 14px;
      box-sizing: border-box;
      overflow: hidden;
      border-radius: 12px;
      background: var(--mat-sys-surface-container-lowest);
      color: var(--mat-sys-on-surface-variant);
      font-size: 12.5px;
      line-height: 1.5;
      font-style: italic;
    }
    .label {
      flex: none;
      margin-bottom: 2px;
      font-style: normal;
      font-size: 11px;
      font-weight: 500;
      letter-spacing: 0.02em;
      text-transform: uppercase;
      color: var(--mat-sys-on-surface-variant);
    }
    .lines {
      display: flex;
      flex-direction: column;
      justify-content: flex-end;
      min-height: 0;
      overflow: hidden;
      &.full {
        mask-image: linear-gradient(transparent 0, #000 2.2em);
      }
    }
    :host(.held) .lines {
      opacity: 0.75;
    }
    :host(.in-row) {
      margin: 2px 12px 8px 44px;
    }
  `,
})
export class ThoughtTail {
  /** The thought's text. */
  readonly appThoughtTail = input.required<string>();
  /** A tool runs after the thought. */
  readonly held = input(false);
  /** Indented like the opened list's output. */
  readonly inRow = input(false, { transform: booleanAttribute });
  /** The tallest height so far; kept by the parent, as the panel moves when the list opens. */
  readonly tallest = model.required<number>();
  private readonly lines = viewChild.required<ElementRef<HTMLElement>>('lines');

  constructor() {
    const host = inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
    afterRenderEffect(() => {
      this.appThoughtTail();
      this.held();
      const lines = this.lines().nativeElement;
      // The top fades only once the text is cut off there.
      lines.classList.toggle('full', lines.firstElementChild!.clientHeight > lines.clientHeight);
      const tallest = Math.max(untracked(this.tallest), host.offsetHeight);
      host.style.minHeight = `${tallest}px`;
      this.tallest.set(tallest);
    });
  }
}
