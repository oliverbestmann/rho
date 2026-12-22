import { Component, computed, inject, input, resource } from '@angular/core';
import type * as acp from '@agentclientprotocol/sdk';
import { valueOf } from '../resource';
import { diffLink, Diffs, totals } from './diffs';

/** The files of a `PresentDiff` call's diff with their added and removed lines, the first five by name. */
@Component({
  selector: 'app-diff-summary',
  template: `
    @if (files(); as files) {
      @let t = totals(files);
      <div class="summary">
        {{ files.length }} {{ files.length === 1 ? 'file' : 'files' }} ·
        <span class="adds">+{{ t.adds }}</span>
        <span class="dels">−{{ t.dels }}</span>
      </div>
      @for (f of files.slice(0, 5); track $index) {
        <div class="file">
          <span class="path">{{ f.path }}</span>
          <span class="adds">+{{ f.adds }}</span>
          <span class="dels">−{{ f.dels }}</span>
        </div>
      }
      @if (files.length > 5) {
        <div class="more">and {{ files.length - 5 }} more</div>
      }
    } @else if (diff.error()) {
      <div class="more">Diff not available</div>
    }
  `,
  styles: `
    :host {
      display: flex;
      flex-direction: column;
      gap: 2px;
      padding-top: 8px;
      font: var(--mat-sys-body-medium);
    }
    .summary {
      font: var(--mat-sys-title-small);
      margin-bottom: 4px;
    }
    .summary .adds {
      margin-right: 6px;
    }
    .file {
      display: flex;
      gap: 8px;
    }
    .path {
      flex: 1;
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
      font-family: Iosevka, ui-monospace, monospace;
    }
    .adds {
      color: light-dark(#1a7f37, #3fb950);
    }
    .dels {
      color: var(--mat-sys-error);
    }
    .more {
      color: var(--mat-sys-on-surface-variant);
    }
  `,
})
export class DiffSummary {
  readonly call = input<acp.ToolCall>();
  private readonly diffs = inject(Diffs);
  protected readonly diff = resource({
    params: () => diffLink(this.call()),
    loader: ({ params: link }) => this.diffs.get(link),
  });
  protected readonly files = computed(() => valueOf(this.diff));
  protected readonly totals = totals;
}
