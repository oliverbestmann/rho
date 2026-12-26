import { Component, DestroyRef, inject, output, signal } from '@angular/core';
import { MatButtonModule } from '@angular/material/button';

/** How long stop must be held, matching the fill transition. */
const HOLD_MS = 500;

/** Stops the turn. Held, not tapped: it sits where send was, so taps meant for send hit it. */
@Component({
  selector: 'app-stop-button',
  imports: [MatButtonModule],
  template: `
    <button
      matIconButton
      class="stop"
      aria-label="Stop"
      title="Hold to stop"
      [class.holding]="holding()"
      (pointerdown)="holdStart($event)"
      (pointerup)="holdEnd()"
      (pointerleave)="holdEnd()"
      (pointercancel)="holdEnd()"
      (contextmenu)="$event.preventDefault()"
      (click)="keyStop($event)"
    >
      <span class="square"></span>
    </button>
    @if (holdHint()) {
      <span class="hint" role="status">Hold to stop</span>
    }
  `,
  styles: `
    :host {
      position: relative;
    }
    .stop {
      display: grid;
      place-items: center;
      background: var(--mat-sys-secondary-container);
      color: var(--mat-sys-on-secondary-container);
      touch-action: none;
      user-select: none;
      -webkit-touch-callout: none;
      transition: background-color 100ms;
    }
    /* The icon font has only the outlined, smaller one. */
    .square {
      width: 16px;
      height: 16px;
      border-radius: 3px;
      background: currentColor;
    }
    /* Fills while held; stops when the colour is reached. */
    .stop.holding {
      background: var(--mat-sys-error);
      color: var(--mat-sys-on-error);
      transition: background-color 500ms linear;
    }
    .hint {
      position: absolute;
      right: 0;
      bottom: calc(100% + 6px);
      padding: 4px 8px;
      white-space: nowrap;
      border-radius: var(--mat-sys-corner-small);
      background: var(--mat-sys-inverse-surface);
      color: var(--mat-sys-inverse-on-surface);
      font: var(--mat-sys-body-small);
      pointer-events: none;
    }
  `,
})
export class StopButton {
  readonly stop = output();
  protected readonly holding = signal(false);
  /** "Hold to stop", shown for a moment after a short tap. */
  protected readonly holdHint = signal(false);
  private holdTimer?: ReturnType<typeof setTimeout>;
  private hintTimer?: ReturnType<typeof setTimeout>;

  constructor() {
    // The turn may end while the button is held.
    inject(DestroyRef).onDestroy(() => clearTimeout(this.holdTimer));
  }

  protected holdStart(e: PointerEvent) {
    if (e.button !== 0) return;
    clearTimeout(this.holdTimer);
    this.holding.set(true);
    this.holdTimer = setTimeout(() => {
      this.holdTimer = undefined;
      this.holding.set(false);
      this.stop.emit();
    }, HOLD_MS);
  }

  /** Let go too early: nothing stops, the hint shows. */
  protected holdEnd() {
    if (!this.holdTimer) return;
    clearTimeout(this.holdTimer);
    this.holdTimer = undefined;
    this.holding.set(false);
    this.holdHint.set(true);
    clearTimeout(this.hintTimer);
    this.hintTimer = setTimeout(() => this.holdHint.set(false), 1500);
  }

  /** Enter or Space on the focused button stops at once: that is no stray tap. */
  protected keyStop(e: MouseEvent) {
    if (e.detail === 0) this.stop.emit();
  }
}
