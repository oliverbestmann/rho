import {
  afterNextRender,
  Component,
  DestroyRef,
  effect,
  ElementRef,
  inject,
  input,
} from '@angular/core';
import type { Terminal as Xterm } from '@xterm/xterm';

/** Terminal output rendered by xterm.js, which loads on first use. */
@Component({
  selector: 'app-terminal',
  template: '',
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
  `,
})
export class TerminalView {
  /** All output so far; only the new part is written on a change. */
  readonly data = input.required<string>();

  private term?: Xterm;
  private written = 0;
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;

  constructor() {
    const host = this.host;
    const destroyRef = inject(DestroyRef);
    afterNextRender(async () => {
      const [{ Terminal }] = await Promise.all([
        import('@xterm/xterm'),
        // xterm measures the cell size once, so the font must be there first.
        document.fonts.load('13px Iosevka').catch(() => undefined),
      ]);
      if (destroyRef.destroyed) return;
      // Resolved colours of the host, since xterm takes no CSS variables.
      const style = getComputedStyle(host);
      this.term = new Terminal({
        rows: 1,
        convertEol: true,
        disableStdin: true,
        cursorInactiveStyle: 'none',
        fontFamily: 'Iosevka, monospace',
        fontSize: 13,
        scrollback: 10_000,
        tabStopWidth: 2,
        theme: {
          background: style.backgroundColor,
          foreground: style.color,
          cursor: style.backgroundColor,
        },
      });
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
    const rows = Math.max(term.buffer.active.length, 1);
    if (cols !== term.cols || rows !== term.rows) term.resize(cols, rows);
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
