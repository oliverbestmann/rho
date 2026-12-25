import { Component, computed, inject, input, linkedSignal, resource, signal } from '@angular/core';
import { Router, RouterLink } from '@angular/router';
import { MatButtonModule } from '@angular/material/button';
import { MatIconModule } from '@angular/material/icon';
import { MatInputModule } from '@angular/material/input';
import { MatProgressBarModule } from '@angular/material/progress-bar';
import { MatToolbarModule } from '@angular/material/toolbar';
import { Acp, errorText } from '../acp';
import { valueOf } from '../resource';
import { ago } from '../time';
import { FolderRow } from './folder-row';
import { Folders, listDirs } from './folders';
import { absolute, hue, sessionsByFolder, tilde } from './list';

/** Browses the folders under ~ and /tmp and starts a session in one. */
@Component({
  selector: 'app-new-session',
  imports: [
    FolderRow,
    RouterLink,
    MatButtonModule,
    MatIconModule,
    MatInputModule,
    MatProgressBarModule,
    MatToolbarModule,
  ],
  providers: [Folders],
  template: `
    <mat-toolbar>
      <a matIconButton routerLink="/" aria-label="Back"><mat-icon>arrow_back</mat-icon></a>
      <span class="title">Choose a folder</span>
      <button
        matIconButton
        aria-label="New folder"
        (click)="naming.set(true); text.set(''); box.focus()"
      >
        <mat-icon>create_new_folder</mat-icon>
      </button>
    </mat-toolbar>
    @if (loading()) {
      <mat-progress-bar mode="indeterminate" />
    }
    <form (submit)="$event.preventDefault(); openFirst()">
      <mat-form-field subscriptSizing="dynamic">
        <mat-icon matPrefix>{{ naming() ? 'create_new_folder' : 'search' }}</mat-icon>
        <input
          #box
          matInput
          autocapitalize="off"
          autocomplete="off"
          spellcheck="false"
          enterkeyhint="go"
          aria-label="Filter folders, or type a path"
          [placeholder]="naming() ? 'Name of the new folder' : 'Filter, or type a path'"
          [value]="text()"
          (input)="text.set(box.value); folders.failed.set(undefined)"
          (blur)="naming.set(false)"
        />
        @if (text()) {
          <button matIconButton matSuffix type="button" aria-label="Clear" (click)="text.set('')">
            <mat-icon>close</mat-icon>
          </button>
        }
      </mat-form-field>
    </form>
    <nav aria-label="Path">
      @for (part of crumbs(); track part.path; let last = $last) {
        @if (!$first) {
          <mat-icon>chevron_right</mat-icon>
        }
        <button [attr.aria-current]="last ? 'location' : null" (click)="open(part.path)">
          {{ part.name }}
        </button>
      }
    </nav>
    <main>
      @if (!loading() && (rows().length || newFolder())) {
        <div class="folders">
          @for (row of rows(); track row.path) {
            <button
              appFolderRow
              [name]="row.name"
              [detail]="row.detail"
              [hue]="row.hue"
              [match]="name()"
              (click)="open(row.path)"
            >
              <mat-icon class="chevron">chevron_right</mat-icon>
            </button>
          }
          @if (newFolder(); as path) {
            <button
              appFolderRow
              class="create"
              icon="create_new_folder"
              [name]="'Create “' + name() + '”'"
              [detail]="'in ' + here()"
              [disabled]="folders.busy()"
              (click)="create(path)"
            ></button>
          }
        </div>
      } @else if (listing.error(); as error) {
        <p class="error" role="alert">{{ errorText(error) }}</p>
      } @else if (!loading()) {
        <p>{{ message() }}</p>
      }
    </main>
    <footer>
      @if (folders.failed(); as error) {
        <p class="error" role="alert">{{ error }}</p>
      }
      <button
        matButton="filled"
        [disabled]="!target() || folders.busy()"
        (click)="folders.start(target()!)"
      >
        <span class="where">Start in {{ target() ?? here() }}</span>
      </button>
    </footer>
  `,
  styles: `
    :host {
      position: relative;
      display: flex;
      flex-direction: column;
    }
    mat-toolbar {
      flex: none;
      background: var(--mat-sys-surface);
    }
    /* Over the toolbar's edge, so nothing moves when it comes and goes. */
    mat-progress-bar {
      position: absolute;
      top: 60px;
    }
    .title {
      flex: 1;
      font: var(--mat-sys-title-large);
    }
    form,
    nav,
    main,
    footer {
      box-sizing: border-box;
      width: 100%;
      max-width: 760px;
      margin: 0 auto;
      padding: 0 16px;
    }
    form {
      flex: none;
      padding-top: 6px;
    }
    mat-form-field {
      width: 100%;
    }
    nav {
      flex: none;
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      padding: 6px 12px;
      color: var(--mat-sys-outline);
    }
    nav mat-icon {
      font-size: 18px;
      width: 18px;
      height: 18px;
    }
    nav button {
      min-width: 40px;
      max-width: 100%;
      min-height: 36px;
      padding: 0 12px;
      border: none;
      border-radius: 18px;
      background: none;
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-medium);
      overflow-wrap: anywhere;
      cursor: pointer;
    }
    nav [aria-current] {
      background: var(--mat-sys-secondary-container);
      color: var(--mat-sys-on-secondary-container);
      font-weight: 600;
    }
    main {
      flex: 1;
      min-height: 0;
      overflow-y: auto;
      padding-bottom: 16px;
      color: var(--mat-sys-on-surface-variant);
    }
    .folders {
      border-radius: 16px;
      overflow: hidden;
      background: var(--mat-sys-surface-container-low);
      color: var(--mat-sys-on-surface);
    }
    .chevron {
      color: var(--mat-sys-outline);
    }
    .create {
      color: var(--mat-sys-primary);
    }
    footer {
      flex: none;
      padding-block: 10px;
      border-top: 1px solid var(--mat-sys-outline-variant);
    }
    footer button {
      width: 100%;
      height: 48px;
    }
    .where {
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    footer .error {
      margin: 0 0 8px;
    }
    .error {
      color: var(--mat-sys-error);
    }
  `,
})
export class NewSession {
  private readonly acp = inject(Acp);
  private readonly router = inject(Router);
  protected readonly folders = inject(Folders);
  protected readonly errorText = errorText;

  /** The `at` query parameter: the open folder, kept in the URL so that going back leaves it. */
  readonly at = input<string>();

  /** A filter for the open folder, or a path if it starts with `~/` or `/`. */
  protected readonly text = linkedSignal({ source: this.at, computation: () => '' });
  /** The field asks for the name of a new folder. */
  protected readonly naming = signal(false);

  private readonly path = computed(() => {
    // Keyboards add a space after a suggested word.
    const text = this.text().trimEnd();
    if (text === '~') return '~/';
    return /^~?\//.test(text) ? text : (this.at() || '~').replace(/\/*$/, '/') + text;
  });
  /** The path up to its last `/`: the shown folder. */
  private readonly level = computed(() => this.path().slice(0, this.path().lastIndexOf('/') + 1));
  /** What comes after it filters the entries. */
  protected readonly name = computed(() => this.path().slice(this.level().length));

  /** rho lists hidden folders only for a leading `.`. */
  private readonly listed = computed(() => this.level() + (this.name().startsWith('.') ? '.' : ''));
  protected readonly listing = resource({
    params: () => {
      const agent = this.acp.agent();
      return agent && { agent, path: this.listed() };
    },
    loader: ({ params: { agent, path } }) => listDirs(agent, path),
  });
  private readonly found = computed(() => valueOf(this.listing));

  private readonly sessions = resource({
    params: () => this.acp.agent(),
    loader: ({ params: agent }) => this.acp.listSessions(agent),
  });

  /** Also while the sessions load, as they change the order of the folders. */
  protected readonly loading = computed(
    () => this.listing.isLoading() || this.sessions.isLoading(),
  );

  /** The shown folder without the last `/`. */
  protected readonly here = computed(() =>
    tilde(this.level().replace(/(.)\/+$/, '$1'), this.folders.home()),
  );

  protected readonly crumbs = computed(() => {
    const here = this.here();
    const [root, ...names] = here.split('/');
    const crumbs = [{ name: root || '/', path: root || '/' }];
    for (const name of names.filter(Boolean))
      crumbs.push({ name, path: `${crumbs.at(-1)!.path.replace(/\/$/, '')}/${name}` });
    return crumbs;
  });

  /** The sessions in the folders of the shown level. */
  private readonly used = computed(() =>
    sessionsByFolder(valueOf(this.sessions) ?? [], absolute(this.level(), this.folders.home())),
  );

  /** The folders that match, those with sessions first and by last use, the others by name. */
  protected readonly rows = computed(() => {
    const name = this.name().toLowerCase();
    const used = this.used();
    return (this.found()?.entries ?? [])
      .filter((n) => n.toLowerCase().includes(name))
      .map((n) => {
        const path = this.level() + n;
        const cwd = absolute(path, this.folders.home());
        const inside = used.get(n) ?? [];
        const last = inside[0]?.updatedAt ?? '';
        const count = inside.length === 1 ? '1 session' : `${inside.length} sessions`;
        return {
          name: n,
          path,
          last,
          detail: inside.length ? `${count} · ${ago(last)}` : undefined,
          hue: inside.some((s) => s.cwd === cwd) ? hue(cwd) : undefined,
        };
      })
      .sort((a, b) => b.last.localeCompare(a.last));
  });

  private readonly exact = computed(() => !!this.found()?.entries.includes(this.name()));

  /** Where a session starts: the folder with exactly the typed name, else the shown one. */
  protected readonly target = computed(() => {
    if (this.exact()) return tilde(this.path(), this.folders.home());
    return this.found()?.dir ? this.here() : undefined;
  });

  /** The path of the typed name, if it can be created. */
  protected readonly newFolder = computed(() => {
    const free = this.found()?.dir && !this.exact() && !/^\.*$/.test(this.name());
    return free ? this.path() : undefined;
  });

  protected readonly message = computed(() => {
    if (!this.acp.agent()) return this.acp.reconnectText();
    if (this.name()) return 'No matching folders.';
    return this.found()?.dir ? 'No folders in here.' : 'No such folder under ~ or /tmp.';
  });

  protected open(path: string) {
    this.text.set('');
    this.folders.failed.set(undefined);
    void this.router.navigate([], { queryParams: { at: tilde(path, this.folders.home()) } });
  }

  /** Enter opens the folder with the typed name, else creates it if asked for one, else opens the first match. */
  protected openFirst() {
    if (!this.name()) return;
    const missing = this.naming() && this.newFolder();
    if (missing) return void this.create(missing);
    const path = this.exact() ? this.path() : this.rows()[0]?.path;
    if (path) this.open(path);
  }

  protected async create(path: string) {
    const dir = await this.folders.create(path);
    if (dir) this.open(dir);
  }
}
