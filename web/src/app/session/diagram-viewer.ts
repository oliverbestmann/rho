import { ClipboardModule } from '@angular/cdk/clipboard';
import {
  afterNextRender,
  Component,
  computed,
  ElementRef,
  inject,
  signal,
  viewChild,
} from '@angular/core';
import { MatButtonModule } from '@angular/material/button';
import { MAT_DIALOG_DATA, MatDialogModule, MatDialogRef } from '@angular/material/dialog';
import { MatIconModule } from '@angular/material/icon';
import type { Diagram } from '../highlight';

/** Where the diagram's centre sits relative to the canvas centre, its scale and rotation. */
export interface View {
  x: number;
  y: number;
  scale: number;
  turn: 0 | 90;
}

/**
 * A diagram full screen (ADR 0093): it starts fitted, zooms with two fingers, the wheel or
 * the buttons, and moves with a drag. Rotate turns it a quarter, so a wide flowchart
 * gets the phone's height.
 */
@Component({
  selector: 'app-diagram-viewer',
  imports: [ClipboardModule, MatButtonModule, MatDialogModule, MatIconModule],
  template: `
    <div class="bar">
      <button matIconButton mat-dialog-close aria-label="Close"><mat-icon>close</mat-icon></button>
      <span class="title">{{ data.title ?? 'Diagram' }}</span>
      @if (data.source) {
        <button
          matIconButton
          [attr.aria-pressed]="code()"
          [attr.aria-label]="code() ? 'Show diagram' : 'Show source'"
          (click)="code.set(!code())"
        >
          <mat-icon>{{ code() ? 'account_tree' : 'code' }}</mat-icon>
        </button>
      }
    </div>
    <pre class="source" [hidden]="!code()">{{ data.source }}</pre>
    <div
      #canvas
      class="canvas"
      [hidden]="code()"
      (pointerdown)="down($event)"
      (pointermove)="move($event)"
      (pointerup)="up($event)"
      (pointercancel)="up($event)"
      (wheel)="wheel($event)"
    >
      <div #content class="content" [style.transform]="transform()"></div>
      @if (hint()) {
        <div class="hint"><mat-icon>pinch</mat-icon>Pinch to zoom, drag to move</div>
      }
      <div class="zoom">
        <button matIconButton aria-label="Zoom out" (click)="zoomBy(1 / 1.25)">
          <mat-icon>remove</mat-icon>
        </button>
        <span class="percent">{{ percent() }}%</span>
        <button matIconButton aria-label="Zoom in" (click)="zoomBy(1.25)">
          <mat-icon>add</mat-icon>
        </button>
        <span class="separator"></span>
        <button matIconButton aria-label="Fit" (click)="fit()">
          <mat-icon>fit_screen</mat-icon>
        </button>
      </div>
    </div>
    <div class="actions">
      @if (data.comment) {
        <button matButton="tonal" (click)="comment()">
          <mat-icon>rate_review</mat-icon>Comment
        </button>
      }
      @if (data.source) {
        <button matButton="outlined" [cdkCopyToClipboard]="data.source">
          <mat-icon>content_copy</mat-icon>Copy source
        </button>
      }
      <button matButton="outlined" (click)="rotate()">
        <mat-icon>screen_rotation</mat-icon>Rotate
      </button>
    </div>
  `,
  styles: `
    :host {
      display: flex;
      flex-direction: column;
      height: 100%;
      box-sizing: border-box;
      padding-inline: env(safe-area-inset-left) env(safe-area-inset-right);
      background: var(--mat-sys-surface-container-lowest);
      color: var(--mat-sys-on-surface);
    }
    .bar {
      display: flex;
      align-items: center;
      gap: 4px;
      padding: calc(4px + env(safe-area-inset-top)) 4px 4px;
    }
    .title {
      flex: 1;
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
      font: var(--mat-sys-title-large);
    }
    .canvas {
      position: relative;
      flex: 1;
      overflow: hidden;
      touch-action: none;
      cursor: grab;
      background-image: radial-gradient(
        circle,
        color-mix(in srgb, var(--mat-sys-outline) 35%, transparent) 1px,
        transparent 1.2px
      );
      background-size: 22px 22px;
    }
    .content {
      position: absolute;
      top: 50%;
      left: 50%;
    }
    .hint {
      position: absolute;
      top: 16px;
      left: 50%;
      transform: translateX(-50%);
      display: flex;
      align-items: center;
      gap: 8px;
      padding: 8px 14px;
      border-radius: var(--mat-sys-corner-full);
      background: var(--mat-sys-surface-container-high);
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-small);
      white-space: nowrap;
      pointer-events: none;
    }
    .hint mat-icon {
      font-size: 16px;
      width: 16px;
      height: 16px;
    }
    .zoom {
      position: absolute;
      bottom: 20px;
      left: 50%;
      transform: translateX(-50%);
      display: flex;
      align-items: center;
      gap: 2px;
      padding: 4px;
      border-radius: var(--mat-sys-corner-full);
      background: var(--mat-sys-surface-container-high);
      box-shadow: var(--mat-sys-level2);
    }
    .percent {
      min-width: 56px;
      text-align: center;
      font: var(--mat-sys-label-large);
      font-variant-numeric: tabular-nums;
    }
    .separator {
      width: 1px;
      height: 24px;
      margin: 0 4px;
      background: var(--mat-sys-outline-variant);
    }
    .source {
      flex: 1;
      margin: 0;
      padding: 16px;
      overflow: auto;
      font:
        14px/1.5 Iosevka,
        ui-monospace,
        monospace;
    }
    .actions {
      display: flex;
      flex-wrap: wrap;
      gap: 8px;
      --mat-button-outlined-horizontal-padding: 14px;
      --mat-button-tonal-horizontal-padding: 14px;
      padding: 12px 16px calc(12px + env(safe-area-inset-bottom));
    }
  `,
})
export class DiagramViewer {
  protected readonly data = inject<Diagram>(MAT_DIALOG_DATA);
  private readonly ref = inject(MatDialogRef);
  protected readonly code = signal(false);
  protected readonly hint = signal(true);
  protected readonly view = signal<View>({ x: 0, y: 0, scale: 1, turn: 0 });
  protected readonly percent = computed(() => Math.round(this.view().scale * 100));
  protected readonly transform = computed(() => {
    const v = this.view();
    return `translate(-50%, -50%) translate(${v.x}px, ${v.y}px) scale(${v.scale}) rotate(${v.turn}deg)`;
  });
  private readonly canvas = viewChild.required<ElementRef<HTMLElement>>('canvas');
  private readonly content = viewChild.required<ElementRef<HTMLElement>>('content');
  /** The diagram's own size, from its viewBox. */
  private size = { width: 1, height: 1 };
  private readonly pointers = new Map<number, { x: number; y: number }>();

  constructor() {
    afterNextRender(() => {
      const content = this.content().nativeElement;
      // mermaid's SVG under securityLevel strict, or one LazyImage built with DOM calls
      content.innerHTML = this.data.svg;
      const svg = content.querySelector('svg');
      const box = svg?.viewBox.baseVal;
      if (svg && box?.width) {
        this.size = { width: box.width, height: box.height };
        svg.setAttribute('width', `${box.width}`);
        svg.setAttribute('height', `${box.height}`);
        svg.style.maxWidth = 'none';
        svg.style.display = 'block';
      }
      this.fit();
    });
  }

  /** Fitted above the zoom buttons. */
  protected fit() {
    const { clientWidth, clientHeight } = this.canvas().nativeElement;
    const bar = 80;
    this.view.update((v) => ({
      ...v,
      x: 0,
      y: -bar / 2,
      scale: fitScale(this.size, v.turn, clientWidth, clientHeight - bar),
    }));
  }

  protected rotate() {
    this.view.update((v) => ({ ...v, turn: v.turn ? 0 : 90 }));
    this.fit();
  }

  protected zoomBy(factor: number) {
    this.view.update((v) => zoom(v, factor, 0, 0));
  }

  protected comment() {
    this.ref.close();
    this.data.comment?.();
  }

  protected down(e: PointerEvent) {
    // The zoom buttons take their own taps.
    if ((e.target as Element).closest('button')) return;
    this.hint.set(false);
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
    this.pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
  }

  /** One finger moves the diagram; two zoom it around their middle and move it with it. */
  protected move(e: PointerEvent) {
    const last = this.pointers.get(e.pointerId);
    if (!last) return;
    const before = [...this.pointers.values()];
    this.pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    const after = [...this.pointers.values()];
    if (after.length === 1) {
      this.view.update((v) => ({ ...v, x: v.x + e.clientX - last.x, y: v.y + e.clientY - last.y }));
      return;
    }
    const [a0, b0] = before;
    const [a1, b1] = after;
    const factor = Math.hypot(a1.x - b1.x, a1.y - b1.y) / Math.hypot(a0.x - b0.x, a0.y - b0.y) || 1;
    const mid = this.fromCentre((a1.x + b1.x) / 2, (a1.y + b1.y) / 2);
    const shift = { x: (a1.x + b1.x - a0.x - b0.x) / 2, y: (a1.y + b1.y - a0.y - b0.y) / 2 };
    this.view.update((v) => {
      const z = zoom(v, factor, mid.x, mid.y);
      return { ...z, x: z.x + shift.x, y: z.y + shift.y };
    });
  }

  protected up(e: PointerEvent) {
    this.pointers.delete(e.pointerId);
  }

  protected wheel(e: WheelEvent) {
    e.preventDefault();
    const at = this.fromCentre(e.clientX, e.clientY);
    this.view.update((v) => zoom(v, Math.exp(-e.deltaY * 0.002), at.x, at.y));
  }

  /** A point on the screen relative to the canvas centre. */
  private fromCentre(x: number, y: number) {
    const r = this.canvas().nativeElement.getBoundingClientRect();
    return { x: x - r.left - r.width / 2, y: y - r.top - r.height / 2 };
  }
}

/** The scale that fits a diagram of `size`, turned by `turn`, into the canvas with a margin. */
export function fitScale(
  size: { width: number; height: number },
  turn: 0 | 90,
  width: number,
  height: number,
) {
  const [w, h] = turn ? [size.height, size.width] : [size.width, size.height];
  return Math.min((width - 32) / w, (height - 32) / h);
}

/** `v` zoomed by `factor` around the point (`x`, `y`) relative to the canvas centre, which stays put. */
export function zoom(v: View, factor: number, x: number, y: number): View {
  const scale = Math.min(Math.max(v.scale * factor, 0.1), 10);
  const k = scale / v.scale;
  return { ...v, scale, x: x - (x - v.x) * k, y: y - (y - v.y) * k };
}
