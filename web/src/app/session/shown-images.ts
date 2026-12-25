import { Component, input } from '@angular/core';
import type * as acp from '@agentclientprotocol/sdk';
import { MatIconModule } from '@angular/material/icon';
import { LazyImage } from './lazy-image';
import type { ImageRef } from './session-state';

/** A finished ShowImage call: its images hugged by an outline, the title under them. */
@Component({
  selector: 'app-shown-images',
  imports: [LazyImage, MatIconModule],
  template: `
    <figure>
      @for (ref of refs(); track ref.uri) {
        <app-lazy-image zoom [alt]="call().title" [sessionId]="sessionId()" [image]="ref" />
      }
      <figcaption><mat-icon>image</mat-icon>{{ call().title }}</figcaption>
    </figure>
  `,
  styles: `
    :host {
      display: block;
    }
    figure {
      margin: 0;
      display: flex;
      flex-direction: column;
      align-items: flex-start;
      gap: 6px;
    }
    app-lazy-image {
      margin: 0;
      width: fit-content;
      max-width: 100%;
      border: 1px solid var(--mat-sys-outline-variant);
      border-radius: var(--mat-sys-corner-large);
      overflow: hidden;
    }
    figcaption {
      display: flex;
      align-items: center;
      gap: 6px;
      font: var(--mat-sys-body-small);
      color: var(--mat-sys-on-surface-variant);
      mat-icon {
        flex: none;
        font-size: 16px;
        width: 16px;
        height: 16px;
      }
    }
  `,
})
export class ShownImages {
  readonly call = input.required<acp.ToolCall>();
  readonly refs = input.required<ImageRef[]>();
  /** For fetching the images. */
  readonly sessionId = input.required<string>();
}
