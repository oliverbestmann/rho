import { Component, computed, input } from '@angular/core';
import { MatIconModule } from '@angular/material/icon';

/** A folder in a list, in the colour its sessions have in the overview. */
@Component({
  selector: 'button[appFolderRow]',
  imports: [MatIconModule],
  template: `
    <span class="avatar" [class.plain]="hue() === undefined" [style.--hue]="hue()">
      <mat-icon>{{ icon() }}</mat-icon>
    </span>
    <span class="text">
      <span class="name"
        >{{ parts()[0] }}<mark>{{ parts()[1] }}</mark
        >{{ parts()[2] }}</span
      >
      @if (detail(); as detail) {
        <span class="detail">{{ detail }}</span>
      }
    </span>
    <ng-content />
  `,
  styles: `
    :host {
      display: flex;
      align-items: center;
      gap: 12px;
      width: 100%;
      min-height: 56px;
      padding: 6px 12px;
      border: none;
      background: none;
      color: inherit;
      font: inherit;
      text-align: start;
      cursor: pointer;
    }
    :host(:not(:first-child)) {
      border-top: 1px solid var(--mat-sys-outline-variant);
    }
    :host(:disabled) {
      opacity: 0.5;
      cursor: default;
    }
    @media (hover: hover) {
      :host(:hover:enabled) {
        background: var(--mat-sys-surface-container-high);
      }
    }
    :host(:focus-visible) {
      outline: 2px solid var(--mat-sys-primary);
      outline-offset: -2px;
    }
    .avatar {
      flex: none;
      display: grid;
      place-items: center;
      width: 36px;
      height: 36px;
      border-radius: 12px;
      background: light-dark(oklch(90% 0.06 var(--hue)), oklch(38% 0.07 var(--hue)));
      color: light-dark(oklch(30% 0.08 var(--hue)), oklch(92% 0.04 var(--hue)));
    }
    .avatar.plain {
      background: var(--mat-sys-surface-container-highest);
      color: var(--mat-sys-on-surface-variant);
    }
    .text {
      flex: 1;
      min-width: 0;
      display: flex;
      flex-direction: column;
    }
    .name,
    .detail {
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: pre;
    }
    .name {
      font: var(--mat-sys-body-large);
      font-weight: 500;
    }
    .detail {
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-small);
    }
    mark {
      background: none;
      color: var(--mat-sys-primary);
      font-weight: 700;
    }
  `,
})
export class FolderRow {
  readonly name = input.required<string>();
  readonly detail = input<string>();
  readonly icon = input('folder');
  /** Undefined for a folder without sessions of its own. */
  readonly hue = input<number>();
  /** The part of the name to mark. */
  readonly match = input('');

  protected readonly parts = computed(() => {
    const [name, match] = [this.name(), this.match()];
    const i = name.toLowerCase().indexOf(match.toLowerCase());
    const [from, to] = i < 0 ? [name.length, name.length] : [i, i + match.length];
    return [name.slice(0, from), name.slice(from, to), name.slice(to)];
  });
}
