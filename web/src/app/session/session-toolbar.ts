import { Component, computed, input, output } from '@angular/core';
import { RouterLink } from '@angular/router';
import type * as acp from '@agentclientprotocol/sdk';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { MatToolbarModule } from '@angular/material/toolbar';
import { ContextUsage } from './context-usage';
import { SessionSwitcher } from './session-switcher';

/** The open session's title bar: title, project and model, context used, and the switcher. */
@Component({
  selector: 'app-session-toolbar',
  imports: [
    ContextUsage,
    MatButtonModule,
    MatIconModule,
    MatToolbarModule,
    RouterLink,
    SessionSwitcher,
  ],
  template: `
    <mat-toolbar>
      <a matIconButton routerLink="/" aria-label="Back">
        <mat-icon>arrow_back</mat-icon>
      </a>
      <div class="heading">
        @if (origin(); as from) {
          <!-- Back to the session it came from. -->
          <a class="eyebrow" [routerLink]="['/session', from.id]"
            ><mat-icon>{{ from.icon }}</mat-icon
            ><span>{{ from.label }} {{ from.title }}</span
            ><mat-icon>chevron_right</mat-icon></a
          >
        }
        <button class="title" aria-haspopup="dialog" (click)="settings.emit()">
          <span class="name">{{ title() }}</span>
          <span class="summary">
            @if (where()) {
              <span class="where"
                ><mat-icon>folder</mat-icon><span>{{ where() }}</span></span
              >
            }
            @if (model()) {
              <span class="model">
                @if (where()) {
                  &nbsp;·&nbsp;
                }
                {{ model() }}</span
              >
            }
            <mat-icon>arrow_drop_down</mat-icon>
          </span>
        </button>
      </div>
      @if (usage(); as usage) {
        <app-context-usage [usage]="usage" [sessionId]="sessionId()" />
      }
      <app-session-switcher
        [sessions]="recent()"
        [current]="sessionId()"
        [loading]="loading()"
        (opened)="switcherOpened.emit()"
      />
    </mat-toolbar>
  `,
  styles: `
    :host {
      display: block;
    }
    :host([hidden]) {
      display: none;
    }
    mat-toolbar {
      gap: 8px;
    }
    /* The third line does not fit the usual height. */
    mat-toolbar:has(.eyebrow) {
      height: 72px;
    }
    .heading {
      flex: 1;
      min-width: 0;
      display: flex;
      flex-direction: column;
      align-items: flex-start;
    }
    /* Above the title of a sub agent, a fork or an earlier task: the session it came from. */
    .eyebrow {
      position: relative;
      display: flex;
      align-items: center;
      gap: 3px;
      max-width: 100%;
      color: var(--mat-sys-tertiary);
      font: var(--mat-sys-label-small);
      text-decoration: none;
      span {
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
      }
      mat-icon {
        flex: none;
        font-size: 14px;
        width: 14px;
        height: 14px;
      }
    }
    .eyebrow::after {
      content: '';
      position: absolute;
      inset: -12px 0 -2px;
    }
    .title {
      max-width: 100%;
      display: flex;
      flex-direction: column;
      align-items: flex-start;
      padding: 0;
      border: none;
      background: none;
      color: inherit;
      font: inherit;
      line-height: 1.25;
      text-align: start;
      cursor: pointer;
      > * {
        max-width: 100%;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
      }
    }
    .summary {
      display: flex;
      align-items: center;
      font: var(--mat-sys-label-medium);
      color: var(--mat-sys-primary);
      mat-icon {
        flex: none;
        font-size: 18px;
        width: 18px;
        height: 18px;
      }
    }
    /* The project gives way first, so the model always shows whole. */
    .where {
      display: flex;
      align-items: center;
      gap: 3px;
      min-width: 0;
      color: var(--mat-sys-on-surface-variant);
      mat-icon {
        font-size: 14px;
        width: 14px;
        height: 14px;
      }
      span {
        overflow: hidden;
        text-overflow: ellipsis;
      }
    }
    .model {
      flex: none;
    }
  `,
})
export class SessionToolbar {
  readonly sessionId = input.required<string>();
  readonly title = input.required<string>();
  /** The session this is an earlier task of (ADR 0099). */
  readonly earlierIn = input<{ id: string; title: string }>();
  /** The session that started this sub agent (ADR 0095). */
  readonly parent = input<{ id: string; title: string }>();
  /** The session this one is a fork of (ADR 0098). */
  readonly forkedFrom = input<{ id: string; title: string }>();
  protected readonly origin = computed(() => {
    const [earlier, parent, fork] = [this.earlierIn(), this.parent(), this.forkedFrom()];
    if (earlier) return { ...earlier, icon: 'history', label: 'Earlier in' };
    if (parent) return { ...parent, icon: 'smart_toy', label: 'Agent of' };
    return fork && { ...fork, icon: 'call_split', label: 'Fork of' };
  });
  /** The project, else the directory (ADR 0093). */
  readonly where = input('');
  readonly model = input('');
  readonly usage = input<acp.UsageUpdate>();
  /** The sessions to switch to. */
  readonly recent = input<acp.SessionInfo[]>([]);
  /** `recent` is loading. */
  readonly loading = input(false);
  /** The title was tapped. */
  readonly settings = output();
  /** The switcher opened, so the list can be reloaded. */
  readonly switcherOpened = output();
}
