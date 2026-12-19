import {
  booleanAttribute,
  Component,
  computed,
  ElementRef,
  inject,
  input,
  resource,
} from '@angular/core';
import { MatProgressSpinnerModule } from '@angular/material/progress-spinner';
import { Acp } from '../acp';
import type { Diagram } from '../highlight';
import type { ImageRef } from './session-state';

/**
 * A tool call image that rho sent as a `rho-image:` uri: fetched when shown,
 * a box of the image's size with a spinner until then. With `zoom`, a tap opens it
 * full screen in the diagram viewer, through the same `diagram` event as a diagram.
 */
@Component({
  selector: 'app-lazy-image',
  imports: [MatProgressSpinnerModule],
  template: `
    @if (loaded.hasValue()) {
      @let img = loaded.value();
      @if (zoom()) {
        <button
          type="button"
          class="open"
          [attr.aria-label]="alt() + ', full screen'"
          (click)="open(shown)"
        >
          <img #shown [src]="'data:' + img.mimeType + ';base64,' + img.data" [alt]="alt()" />
        </button>
      } @else {
        <img [src]="'data:' + img.mimeType + ';base64,' + img.data" [alt]="alt()" />
      }
    } @else {
      <div class="placeholder" [style.width]="box().width" [style.aspect-ratio]="box().ratio">
        @if (loaded.error()) {
          <span>Image not available</span>
        } @else {
          <mat-spinner diameter="32" aria-label="Loading image" />
        }
      </div>
    }
  `,
  styles: `
    :host {
      display: block;
      margin: 8px 0;
    }
    .open {
      all: unset;
      display: block;
      cursor: zoom-in;
    }
    .open:focus-visible {
      outline: 2px solid var(--mat-sys-primary);
      outline-offset: -2px;
    }
    img {
      display: block;
      max-width: 100%;
      max-height: 60vh;
    }
    .placeholder {
      display: flex;
      align-items: center;
      justify-content: center;
      border-radius: var(--mat-sys-corner-small);
      background: var(--mat-sys-surface-container-high);
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-small);
    }
  `,
})
export class LazyImage {
  private readonly acp = inject(Acp);
  readonly sessionId = input.required<string>();
  readonly image = input.required<ImageRef>();
  readonly alt = input('Tool image');
  readonly zoom = input(false, { transform: booleanAttribute });
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef);

  /** The size the image will show at, like the `img` rules above; 4:3 if unknown. */
  protected readonly box = computed(() => {
    const { width, height } = this.image();
    if (!width || !height) return { width: 'min(100%, 320px)', ratio: '4 / 3' };
    return {
      width: `min(100%, ${width}px, calc(60vh * ${width / height}))`,
      ratio: `${width} / ${height}`,
    };
  });

  /** Callers build new refs on every change detection; an equal uri must not fetch again. */
  private readonly uri = computed(() => this.image().uri);

  /** Waits for a connection; fetches again after a reconnect if it failed. */
  protected readonly loaded = resource({
    params: () => (this.acp.agent() ? { sessionId: this.sessionId(), uri: this.uri() } : undefined),
    loader: ({ params }) => this.acp.image(params.sessionId, params.uri),
  });

  /** Built with DOM calls, so the viewer's innerHTML gets escaped attributes only. */
  protected open(img: HTMLImageElement) {
    const width = `${img.naturalWidth || this.image().width || 1}`;
    const height = `${img.naturalHeight || this.image().height || 1}`;
    const ns = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(ns, 'svg');
    svg.setAttribute('viewBox', `0 0 ${width} ${height}`);
    const image = svg.appendChild(document.createElementNS(ns, 'image'));
    image.setAttribute('href', img.src);
    image.setAttribute('width', width);
    image.setAttribute('height', height);
    const detail: Diagram = { svg: svg.outerHTML, title: this.alt() };
    this.host.nativeElement.dispatchEvent(new CustomEvent('diagram', { bubbles: true, detail }));
  }
}
