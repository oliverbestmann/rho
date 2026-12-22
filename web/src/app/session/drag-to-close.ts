import { Directive, ElementRef, inject } from '@angular/core';
import { MatBottomSheetRef } from '@angular/material/bottom-sheet';

/** The grip of a bottom sheet: dragged down, it closes the sheet. */
@Directive({
  selector: '[appDragToClose]',
  host: {
    '(pointerdown)': 'start($event)',
    '(pointermove)': 'move($event)',
    '(pointerup)': 'end($event)',
    '(pointercancel)': 'end($event, true)',
  },
})
export class DragToClose {
  private readonly ref = inject(MatBottomSheetRef, { optional: true });
  private readonly el = inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
  private drag?: { id: number; y: number; dy: number; t: number; v: number };

  /**
   * The sheet follows the pointer down with `translate`, which Material's
   * own `transform` animations leave alone, so closing slides on from there.
   */
  private get sheet() {
    return this.el.closest<HTMLElement>('.mat-bottom-sheet-container') ?? this.el.parentElement!;
  }

  protected start(e: PointerEvent) {
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    this.drag = { id: e.pointerId, y: e.clientY, dy: 0, t: e.timeStamp, v: 0 };
    this.sheet.style.transition = 'none';
  }

  protected move(e: PointerEvent) {
    const drag = this.drag;
    if (drag?.id !== e.pointerId) return;
    const dy = Math.max(0, e.clientY - drag.y);
    // px per ms of the last move, for a flick.
    drag.v = (dy - drag.dy) / Math.max(1, e.timeStamp - drag.t);
    Object.assign(drag, { dy, t: e.timeStamp });
    this.sheet.style.translate = `0 ${dy}px`;
  }

  /** Closes the sheet when pulled down a quarter of its height or flicked; else it springs back. */
  protected end(e: PointerEvent, cancelled = false) {
    const drag = this.drag;
    if (drag?.id !== e.pointerId) return;
    this.drag = undefined;
    const sheet = this.sheet;
    sheet.style.transition = '';
    if (!cancelled && (drag.dy > sheet.offsetHeight / 4 || (drag.v > 0.5 && drag.dy > 16))) {
      this.ref?.dismiss();
      return;
    }
    sheet.animate?.([{ translate: `0 ${drag.dy}px` }, { translate: '0 0' }], {
      duration: 200,
      easing: 'cubic-bezier(0.2, 0, 0, 1)',
    });
    sheet.style.translate = '';
  }
}
