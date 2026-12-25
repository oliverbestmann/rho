import {
  afterNextRender,
  Component,
  DestroyRef,
  effect,
  ElementRef,
  inject,
  input,
  signal,
} from '@angular/core';
import type { Terminal as Xterm } from '@xterm/xterm';

/** The lines xterm keeps above the visible ones. */
const SCROLLBACK = 10_000;

/** Terminal output rendered by xterm.js, which loads on first use. */
@Component({
  selector: 'app-terminal',
  template: `@if (failed()) {
      <span role="alert">
        Could not load the terminal view. Reload the page to see the output.
      </span>
    }
    @if (cut()) {
      <p>Long output: only the last lines are shown.</p>
    }`,
  host: {
    // xterm's touch handling (on document) blocks page scrolling over it.
    '(touchstart)': '$event.stopPropagation()',
    '(touchmove)': '$event.stopPropagation()',
    '(touchend)': '$event.stopPropagation()',
  },
  styles: `
    :host {
      display: block;
      padding: 8px;
      border-radius: var(--mat-sys-corner-small);
      background: var(--mat-sys-surface-container-highest);
      color: var(--mat-sys-on-surface);
    }
    p {
      margin: 0 0 8px;
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-small);
    }
  `,
})
export class TerminalView {
  /** All output so far; only the new part is written on a change. */
  readonly data = input.required<string>();

  protected readonly failed = signal(false);
  /** The output is longer than what xterm keeps. */
  protected readonly cut = signal(false);
  private term?: Xterm;
  private written = 0;
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;

  constructor() {
    const host = this.host;
    const destroyRef = inject(DestroyRef);
    afterNextRender(async () => {
      const [xterm] = await Promise.all([
        import('@xterm/xterm').catch(() => undefined),
        // xterm measures the cell size once, so the font must be there first.
        document.fonts.load('13px Iosevka').catch(() => undefined),
      ]);
      if (destroyRef.destroyed) return;
      if (!xterm) return this.failed.set(true);
      // Resolved colours of the host, since xterm takes no CSS variables.
      const style = getComputedStyle(host);
      this.term = new xterm.Terminal({
        rows: 1,
        convertEol: true,
        disableStdin: true,
        cursorInactiveStyle: 'none',
        fontFamily: 'Iosevka, monospace',
        fontSize: 13,
        scrollback: SCROLLBACK,
        minimumContrastRatio: 4.5,
        tabStopWidth: 2,
        theme: {
          background: style.backgroundColor,
          foreground: style.color,
          cursor: style.backgroundColor,
        },
      });
      // Output only: keys like Tab and Ctrl+K belong to the page.
      this.term.attachCustomKeyEventHandler(() => false);
      this.term.open(host);
      const resize = new ResizeObserver(() => this.resize());
      resize.observe(host);
      destroyRef.onDestroy(() => {
        resize.disconnect();
        this.term?.dispose();
      });
      this.write();
    });
    effect(() => {
      this.data();
      this.write();
    });
  }

  private write() {
    const data = this.data();
    if (!this.term || this.written === data.length) return;
    this.term.write(data.slice(this.written), () => this.resize());
    this.written = data.length;
  }

  /**
   * As many columns as fit the host; height grows with the output, so it never scrolls.
   * Not xterm's fit addon: it keeps 14px free for a scrollbar this terminal never shows.
   */
  private resize() {
    const term = this.term;
    if (!term) return;
    const style = getComputedStyle(this.host);
    const width =
      this.host.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
    const cell = cellWidth(term);
    const cols = cell ? Math.floor(width / cell) : 0;
    if (cols < 1) return;
    if (term.buffer.active.length >= term.rows + SCROLLBACK) this.cut.set(true);
    // The width first: it wraps the lines anew.
    if (cols !== term.cols) term.resize(cols, term.rows);
    const { active } = term.buffer;
    const cursor = active.baseY + active.cursorY + 1;
    let rows = active.length;
    // Empty rows from a time when the lines wrapped more.
    while (rows > cursor && !active.getLine(rows - 1)?.translateToString(true)) rows--;
    if (rows !== term.rows) term.resize(cols, rows);
  }
}

/**
 * The CSS width of one character cell, 0 before xterm measured it.
 * shortcut: xterm has no public API for it (the fit addon reads the same field); check it on xterm upgrades.
 */
function cellWidth(term: Xterm): number {
  const core = (
    term as unknown as {
      _core?: { _renderService?: { dimensions?: { css?: { cell?: { width?: number } } } } };
    }
  )._core;
  return core?._renderService?.dimensions?.css?.cell?.width ?? 0;
}
