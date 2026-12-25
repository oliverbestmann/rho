import { Component, computed, input } from '@angular/core';
import { MatIconModule } from '@angular/material/icon';
import { AgentLink } from './agent-link';
import { Pulse } from './pulse';
import type { AgentProgress } from './session-state';

/** Icons for the tools of a sub agent's steps, which come as names only. */
const ICONS: Record<string, string> = {
  Read: 'description',
  ReadImage: 'image',
  ReadPdf: 'picture_as_pdf',
  Grep: 'search',
  Glob: 'search',
  Bash: 'terminal',
  SubmitResult: 'data_object',
};

/** A running sub agent's last steps (ADR 0095): four lines that do not grow. */
@Component({
  selector: 'app-agent-steps',
  imports: [AgentLink, MatIconModule, Pulse],
  template: `
    <div class="kid more">
      <span class="n">{{ earlier() }}</span>
      <app-agent-link [session]="progress().session" />
    </div>
    @for (k of progress().recent; track $index) {
      <div class="kid" [class.now]="$last">
        <mat-icon>{{ icon(k.tool) }}</mat-icon>
        <span class="n">{{ k.tool }} {{ short(k.title) }}</span>
        @if ($last) {
          <app-pulse small />
        }
      </div>
    }
  `,
  styles: `
    :host {
      display: block;
      padding: 2px 0 2px 10px;
      border-left: 2px solid var(--mat-sys-outline-variant);
      font-size: 12.5px;
    }
    .kid {
      display: flex;
      align-items: center;
      gap: 8px;
      height: 22px;
      color: var(--mat-sys-on-surface-variant);
      mat-icon {
        flex: none;
        font-size: 14px;
        width: 14px;
        height: 14px;
      }
      .n {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
      }
      &.more {
        color: var(--mat-sys-on-surface-variant);
      }
      &.now {
        color: var(--mat-sys-on-surface);
        font-weight: 600;
      }
    }
  `,
})
export class AgentSteps {
  readonly progress = input.required<AgentProgress>();

  /** The line above the last steps. */
  protected readonly earlier = computed(() => {
    const { steps, recent } = this.progress();
    const n = steps - recent.length;
    if (!steps) return 'Starting…';
    return n > 0 ? `${n} earlier ${n === 1 ? 'step' : 'steps'}` : '';
  });

  protected icon(tool: string) {
    return ICONS[tool] ?? 'build';
  }

  /** A path as its last part, so a step's file shows; other titles as they are. */
  protected short(title: string) {
    return /^\S*\/\S+$/.test(title) ? title.slice(title.lastIndexOf('/') + 1) : title;
  }
}
