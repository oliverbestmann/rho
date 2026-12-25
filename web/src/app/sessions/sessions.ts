import {
  Component,
  computed,
  effect,
  inject,
  input,
  resource,
  signal,
  untracked,
} from '@angular/core';
import { Params, Router, RouterLink } from '@angular/router';
import { MatBottomSheet } from '@angular/material/bottom-sheet';
import { MatButtonModule } from '@angular/material/button';
import { MatChipListboxChange, MatChipsModule } from '@angular/material/chips';
import { MatIconModule } from '@angular/material/icon';
import { MatInputModule } from '@angular/material/input';
import { MatListModule } from '@angular/material/list';
import { MatProgressBarModule } from '@angular/material/progress-bar';
import { MatProgressSpinnerModule } from '@angular/material/progress-spinner';
import { MatToolbarModule } from '@angular/material/toolbar';
import { Acp, errorText } from '../acp';
import { Working } from '../session/working';
import { lastValueOf } from '../resource';
import { ago } from '../time';
import {
  allTags,
  dir,
  earlierIn,
  earlierLine,
  hue,
  isRunning,
  isUnread,
  isWaiting,
  matches,
  tagKind,
  tagsOf,
  withEarlier,
  withTags,
} from './list';
import { NewSessionSheet } from './new-session-sheet';

/** How often the list loads again while a session in it runs or waits. */
const POLL_MS = 10_000;

@Component({
  selector: 'app-sessions',
  imports: [
    RouterLink,
    MatButtonModule,
    MatChipsModule,
    MatIconModule,
    MatInputModule,
    MatListModule,
    MatProgressBarModule,
    MatProgressSpinnerModule,
    MatToolbarModule,
    Working,
  ],
  template: `
    <mat-toolbar>
      <span class="title">Sessions</span>
      <button matIconButton aria-label="New session" (click)="openNew()">
        <mat-icon>add</mat-icon>
      </button>
      <a matIconButton routerLink="/stats" aria-label="Stats"><mat-icon>bar_chart</mat-icon></a>
      <button matIconButton aria-label="Refresh" (click)="refresh()">
        <mat-icon>refresh</mat-icon>
      </button>
      <button matIconButton aria-label="Change server" (click)="logout()">
        <mat-icon>logout</mat-icon>
      </button>
    </mat-toolbar>
    @if (sessions.status() === 'loading' || (refreshing() && sessions.isLoading())) {
      <mat-progress-bar mode="indeterminate" />
    }
    @if (acp.status() !== 'online') {
      <app-working class="message"
        >Reconnecting…<span aria-hidden="true">{{ acp.offlineFor() }}</span></app-working
      >
    }
    @if (sessions.error(); as error) {
      <p class="message error">{{ errorText(error) }}</p>
    }
    <mat-form-field class="search" subscriptSizing="dynamic">
      <mat-icon matPrefix>search</mat-icon>
      <input
        matInput
        type="search"
        placeholder="Search sessions and tags"
        aria-label="Search sessions and tags"
        [value]="q() ?? ''"
        (input)="search($any($event.target).value)"
      />
      @if (q()) {
        <button matIconButton matSuffix aria-label="Clear search" (click)="search('')">
          <mat-icon>close</mat-icon>
        </button>
      }
    </mat-form-field>
    @if (tags().length) {
      <mat-chip-listbox
        class="tag-filter"
        multiple
        aria-label="Filter by tags"
        (change)="filter($event)"
      >
        @for (t of tags(); track t) {
          @if (tagKind(t); as k) {
            <!-- The avatar must be a direct child to be projected. -->
            <mat-chip-option class="derived" [value]="t" [selected]="selected().includes(t)">
              <mat-icon matChipAvatar>{{ k.icon }}</mat-icon>{{ k.label }}
            </mat-chip-option>
          } @else {
            <mat-chip-option [value]="t" [selected]="selected().includes(t)">{{
              t
            }}</mat-chip-option>
          }
        }
      </mat-chip-listbox>
    }
    <mat-nav-list>
      @for (s of shown(); track s.sessionId) {
        @let sTags = tagsOf(s);
        @let earlier = earlierIn(s);
        <a mat-list-item [routerLink]="['/session', s.sessionId]" [style.--hue]="hue(s.cwd)">
          @if (waiting().has(s.sessionId)) {
            <span matListItemAvatar class="avatar waiting" aria-label="Waiting for an answer">
              <mat-icon>help</mat-icon>
            </span>
          } @else if (isRunning(s)) {
            <span matListItemAvatar class="avatar" aria-label="Running">
              <mat-spinner diameter="20" />
            </span>
          } @else if (isUnread(s)) {
            <span matListItemAvatar class="avatar unread" aria-label="Unread">
              <mat-icon>mark_chat_unread</mat-icon>
            </span>
          } @else {
            <span matListItemAvatar class="avatar"
              ><mat-icon>{{ earlier ? 'history' : 'chat_bubble' }}</mat-icon></span
            >
          }
          <span matListItemTitle [class.unread]="isUnread(s)">{{ s.title || 'Untitled' }}</span>
          <!-- No space before the text: the line would show it. -->
          <span matListItemLine [title]="s.cwd"
            >{{ earlier ? earlierLine(s) : dir(s.cwd) }}
            @if (!earlier && sTags.length) {
              · {{ sTags.join(', ') }}
            }
          </span>
          <span matListItemMeta class="time">{{ ago(s.updatedAt) }}</span>
        </a>
      } @empty {
        @if (list()) {
          <div class="empty">
            <mat-icon>forum</mat-icon>
            <p>{{ q() || selected().length ? 'No matching sessions.' : 'No sessions yet.' }}</p>
          </div>
        }
      }
    </mat-nav-list>
  `,
  styles: `
    mat-toolbar {
      background: var(--mat-sys-surface);
    }
    .title {
      flex: 1;
      font: var(--mat-sys-headline-small);
    }
    .search {
      display: block;
      max-width: 760px;
      margin: 8px auto;
      padding: 0 16px;
    }
    .tag-filter .derived {
      --mat-chip-container-shape-radius: var(--mat-sys-corner-full);
    }
    .tag-filter {
      display: block;
      max-width: 760px;
      margin: 0 auto;
      padding: 0 16px;
    }
    mat-nav-list {
      display: flex;
      flex-direction: column;
      gap: 8px;
      max-width: 760px;
      margin: 0 auto;
      padding: 8px 16px 24px;
    }
    a.mat-mdc-list-item {
      border-radius: var(--mat-sys-corner-large);
      background: var(--mat-sys-surface-container-low);
    }
    .avatar {
      display: flex;
      align-items: center;
      justify-content: center;
      --mat-list-list-item-leading-avatar-color: light-dark(
        oklch(90% 0.06 var(--hue)),
        oklch(38% 0.07 var(--hue))
      );
      color: light-dark(oklch(30% 0.08 var(--hue)), oklch(92% 0.04 var(--hue)));
      --mat-progress-spinner-active-indicator-color: currentColor;
    }
    .avatar.waiting {
      --mat-list-list-item-leading-avatar-color: var(--mat-sys-tertiary-container);
      color: var(--mat-sys-on-tertiary-container);
    }
    .avatar.unread {
      --mat-list-list-item-leading-avatar-color: var(--mat-sys-primary);
      color: var(--mat-sys-on-primary);
    }
    a .unread {
      font-weight: 700;
    }
    .time {
      font: var(--mat-sys-label-medium);
      color: var(--mat-sys-on-surface-variant);
    }
    .empty {
      display: flex;
      flex-direction: column;
      align-items: center;
      padding: 48px 16px;
      color: var(--mat-sys-on-surface-variant);
    }
    .empty mat-icon {
      width: 48px;
      height: 48px;
      font-size: 48px;
    }
    .message {
      padding: 16px;
      color: var(--mat-sys-on-surface-variant);
    }
    .error {
      color: var(--mat-sys-error);
    }
  `,
})
export class Sessions {
  protected readonly acp = inject(Acp);
  private readonly router = inject(Router);
  private readonly sheet = inject(MatBottomSheet);
  protected readonly ago = ago;
  protected readonly dir = dir;
  protected readonly earlierIn = earlierIn;
  protected readonly earlierLine = earlierLine;
  protected readonly hue = hue;
  protected readonly isRunning = isRunning;
  protected readonly isUnread = isUnread;
  protected readonly tagsOf = tagsOf;
  protected readonly tagKind = tagKind;
  protected readonly errorText = errorText;

  protected readonly sessions = resource({
    params: () => this.acp.agent(),
    loader: ({ params: agent }) => this.acp.listSessions(agent),
  });

  /** The list as last loaded, also while the connection is lost. */
  protected readonly list = lastValueOf(this.sessions);
  /** The user asked for the current load, so it shows. */
  protected readonly refreshing = signal(false);
  private readonly active = computed(
    () => !!this.list()?.some((s) => isRunning(s) || isWaiting(s)),
  );

  constructor() {
    // Shows the end of a turn in the open list; does nothing while the list loads.
    effect(() => {
      if (this.acp.turnsEnded()) untracked(() => this.reload());
    });
    // rho tells only the clients that have a session open about its turns and questions.
    effect((onCleanup) => {
      if (!this.active()) return;
      const timer = setInterval(() => {
        if (!document.hidden) this.reload();
      }, POLL_MS);
      onCleanup(() => clearInterval(timer));
    });
  }

  private reload() {
    if (this.sessions.reload()) this.refreshing.set(false);
  }

  protected refresh() {
    this.refreshing.set(true);
    this.sessions.reload();
  }

  /** The `tag` query parameter: the tags to filter by, kept in the URL. */
  readonly tag = input<string | string[]>();

  /** The `q` query parameter: the search text, kept in the URL. */
  readonly q = input<string>();

  protected readonly selected = computed(() => [this.tag() ?? []].flat());
  protected readonly tags = computed(() => allTags(this.list() ?? [], this.selected(), this.q()));
  protected readonly shown = computed(() =>
    withTags(withEarlier(this.list() ?? []), this.selected()).filter((s) =>
      matches(s, this.q() ?? ''),
    ),
  );

  protected openNew() {
    this.sheet.open(NewSessionSheet, {
      ariaLabel: 'New session',
      closeOnNavigation: false, // see `closeFirst`
      data: computed(() => this.list() ?? []),
    });
  }

  protected filter(change: MatChipListboxChange) {
    const tag = change.value as string[];
    this.setParams({ tag: tag.length ? tag : null });
  }

  protected search(q: string) {
    this.setParams({ q: q || null });
  }

  private setParams(queryParams: Params) {
    this.router.navigate([], { queryParams, queryParamsHandling: 'merge', replaceUrl: true });
  }

  /** Sessions with a question for the user. */
  protected readonly waiting = computed(() => {
    const listed = (this.list() ?? []).filter(isWaiting).map((s) => s.sessionId);
    return new Set([...listed, ...this.acp.asks().map((a) => a.sessionId)]);
  });

  protected logout() {
    this.router.navigate(['/login']);
  }
}
