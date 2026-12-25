import { Component, ElementRef, afterRenderEffect, computed, inject, signal } from '@angular/core';
import { Router } from '@angular/router';
import type * as acp from '@agentclientprotocol/sdk';
import { Acp, errorText } from '../acp';
import { Autofocus } from '../autofocus';
import { dir, earlierIn, earlierLine, hidden, tagsOf, withEarlier } from './list';

/** The query's characters appear in this order in `text`, like `q.*u.*e.*r.*y`; spaces are ignored. */
export function fuzzyMatch(query: string, text: string) {
  const q = query.toLowerCase().replace(/\s+/g, '');
  const t = text.toLowerCase();
  let at = 0;
  for (const c of q) {
    at = t.indexOf(c, at) + 1;
    if (at === 0) return false;
  }
  return true;
}

/**
 * The sessions whose title, directory or tags `fuzzyMatch` the query. Sessions
 * of the API (ADR 0089) and sub agents (ADR 0095) show only when a word of
 * the query is `api` or `agent`.
 */
export function searchSessions(sessions: acp.SessionInfo[], query: string) {
  const words = query.toLowerCase().split(/\s+/);
  return sessions.filter(
    (s) =>
      !hidden(s, words) && fuzzyMatch(query, `${s.title ?? ''} ${s.cwd} ${tagsOf(s).join(' ')}`),
  );
}

/** Ctrl-K opens a search over the titles, directories and tags of all sessions and their earlier tasks; Enter opens the selected one. */
@Component({
  selector: 'app-quick-switch',
  imports: [Autofocus],
  host: { '(document:keydown.control.k)': 'toggle($event)' },
  template: `
    @if (open()) {
      <div class="backdrop" (click)="close()"></div>
      <div class="panel" role="dialog" aria-label="Switch session">
        <input
          appAutofocus
          placeholder="Search sessions"
          aria-label="Search sessions"
          role="combobox"
          aria-expanded="true"
          aria-controls="quick-switch-list"
          [attr.aria-activedescendant]="results().length ? 'quick-switch-' + selected() : null"
          [value]="query()"
          (input)="search($any($event.target).value)"
          (keydown)="onKey($event)"
        />
        <ul role="listbox" id="quick-switch-list">
          @for (s of results(); track s.sessionId; let i = $index) {
            <li
              role="option"
              [id]="'quick-switch-' + i"
              [attr.aria-selected]="i === selected()"
              [class.selected]="i === selected()"
              (mousedown)="go(s)"
            >
              <span>{{ s.title || 'Untitled' }}</span>
              <span class="dir" [title]="s.cwd">{{
                earlierIn(s) ? earlierLine(s) : dir(s.cwd)
              }}</span>
            </li>
          } @empty {
            <li class="empty">{{ failed() ?? (sessions() ? 'No match' : 'Loading…') }}</li>
          }
        </ul>
      </div>
    }
  `,
  styles: `
    .backdrop {
      position: fixed;
      inset: 0;
      z-index: 1000;
    }
    .panel {
      position: fixed;
      top: 64px;
      left: 50%;
      transform: translateX(-50%);
      z-index: 1001;
      width: min(560px, calc(100vw - 32px));
      border-radius: var(--mat-sys-corner-large);
      background: var(--mat-sys-surface-container-high);
      box-shadow: var(--mat-sys-level3);
      overflow: hidden;
    }
    input {
      box-sizing: border-box;
      width: 100%;
      padding: 14px 16px;
      border: none;
      border-bottom: 1px solid var(--mat-sys-outline-variant);
      outline: none;
      background: transparent;
      color: var(--mat-sys-on-surface);
      font: var(--mat-sys-body-large);
    }
    ul {
      margin: 0;
      padding: 4px 0;
      list-style: none;
      max-height: 60vh;
      overflow-y: auto;
    }
    li {
      display: flex;
      gap: 12px;
      justify-content: space-between;
      padding: 8px 16px;
      cursor: pointer;
      font: var(--mat-sys-body-medium);
    }
    li.selected {
      background: var(--mat-sys-secondary-container);
      color: var(--mat-sys-on-secondary-container);
    }
    .dir,
    .empty {
      color: var(--mat-sys-on-surface-variant);
    }
    .dir {
      flex-shrink: 0;
      font: var(--mat-sys-body-small);
      align-self: center;
    }
  `,
})
export class QuickSwitch {
  private readonly acp = inject(Acp);
  private readonly router = inject(Router);
  protected readonly dir = dir;
  protected readonly earlierIn = earlierIn;
  protected readonly earlierLine = earlierLine;

  protected readonly open = signal(false);
  protected readonly query = signal('');
  protected readonly selected = signal(0);
  /** Loaded each time the search opens; undefined while loading. */
  protected readonly sessions = signal<acp.SessionInfo[] | undefined>(undefined);
  /** Why the sessions could not be loaded. */
  protected readonly failed = signal<string | undefined>(undefined);
  /** What had the focus before the search, to give it back. */
  private before: Element | null = null;
  protected readonly results = computed(() =>
    searchSessions(this.sessions() ?? [], this.query()).slice(0, 50),
  );

  constructor() {
    const host = inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
    afterRenderEffect(() => {
      this.selected();
      this.results();
      host.querySelector('li.selected')?.scrollIntoView({ block: 'nearest' });
    });
  }

  protected toggle(e: Event) {
    const agent = this.acp.agent();
    if (!agent && !this.open()) return;
    e.preventDefault();
    if (!agent || this.open()) return this.close();
    this.before = document.activeElement;
    this.query.set('');
    this.selected.set(0);
    this.sessions.set(undefined);
    this.failed.set(undefined);
    this.open.set(true);
    this.acp.listSessions(agent).then(
      (all) => this.sessions.set(withEarlier(all)),
      (e: unknown) => this.failed.set(errorText(e)),
    );
  }

  protected close() {
    this.open.set(false);
    if (this.before instanceof HTMLElement) this.before.focus();
  }

  protected search(query: string) {
    this.query.set(query);
    this.selected.set(0);
  }

  protected onKey(e: KeyboardEvent) {
    // Enter and the arrows belong to the input method, e.g. for Japanese.
    if (e.isComposing) return;
    const n = this.results().length;
    // The field is the only thing to focus here; Tab would go to the page behind.
    if (e.key === 'Tab') {
      // Stays.
    } else if (e.key === 'Escape') {
      this.close();
    } else if (e.key === 'ArrowDown' && n) {
      this.selected.update((i) => (i + 1) % n);
    } else if (e.key === 'ArrowUp' && n) {
      this.selected.update((i) => (i - 1 + n) % n);
    } else if (e.key === 'Enter') {
      const s = this.results()[this.selected()];
      if (s) this.go(s);
    } else {
      return;
    }
    e.preventDefault();
  }

  protected go(s: acp.SessionInfo) {
    this.open.set(false);
    this.router.navigate(['/session', s.sessionId]);
  }
}
