import { Component, computed, inject, Signal } from '@angular/core';
import { RouterLink } from '@angular/router';
import type { SessionInfo } from '@agentclientprotocol/sdk';
import { MAT_BOTTOM_SHEET_DATA, MatBottomSheetRef } from '@angular/material/bottom-sheet';
import { MatIconModule } from '@angular/material/icon';
import { DragToClose } from '../session/drag-to-close';
import { ago } from '../time';
import { FolderRow } from './folder-row';
import { Folders } from './folders';
import { dir, hue, parentOf, recentFolders, tilde } from './list';

/** Starts a session in `/tmp` or a recent folder, or leads to the folder browser. */
@Component({
  selector: 'app-new-session-sheet',
  imports: [DragToClose, FolderRow, MatIconModule, RouterLink],
  providers: [Folders],
  template: `
    <header appDragToClose>
      <div class="handle"></div>
      <h2 class="title">New session</h2>
    </header>
    <button class="temporary" [disabled]="folders.busy()" (click)="start('/tmp')">
      <mat-icon>timer</mat-icon>
      <span class="text">
        <span class="name">Temporary session</span>
        <span class="detail">Starts in /tmp</span>
      </span>
      <mat-icon>arrow_forward</mat-icon>
    </button>
    @if (folders.failed(); as error) {
      <p class="error" role="alert">{{ error }}</p>
    }
    @if (recent().length) {
      <h3>Recent folders</h3>
      <div class="folders">
        @for (s of recent(); track s.cwd) {
          <button
            appFolderRow
            [name]="dir(s.cwd)"
            [detail]="tilde(s.cwd, folders.home()) + ' · ' + ago(s.updatedAt)"
            [hue]="hue(s.cwd)"
            [disabled]="folders.busy()"
            (click)="start(s.cwd)"
          ></button>
        }
      </div>
    }
    <a class="other" routerLink="/new" [queryParams]="{ at: near() }" (click)="ref.dismiss()">
      <mat-icon>folder_open</mat-icon>
      <span class="text">Choose another folder</span>
      <mat-icon>chevron_right</mat-icon>
    </a>
  `,
  styleUrl: '../session/sheet.scss',
  styles: `
    .temporary,
    .other {
      display: flex;
      align-items: center;
      gap: 14px;
      padding: 8px 16px;
      border: none;
      border-radius: 16px;
      text-align: start;
      text-decoration: none;
      cursor: pointer;
    }
    .temporary {
      min-height: 60px;
      background: var(--mat-sys-primary-container);
      color: var(--mat-sys-on-primary-container);
    }
    .temporary:disabled {
      opacity: 0.5;
      cursor: default;
    }
    .other {
      min-height: 52px;
      margin-top: 4px;
      background: var(--mat-sys-surface-container);
      color: var(--mat-sys-on-surface);
      font: var(--mat-sys-body-large);
    }
    .temporary:focus-visible,
    .other:focus-visible {
      outline: 2px solid var(--mat-sys-primary);
      outline-offset: 2px;
    }
    .text {
      flex: 1;
      min-width: 0;
      display: flex;
      flex-direction: column;
    }
    .name {
      font: var(--mat-sys-body-large);
      font-weight: 500;
    }
    .detail {
      font: var(--mat-sys-body-small);
    }
    .folders {
      border-radius: 16px;
      overflow: hidden;
      background: var(--mat-sys-surface-container);
    }
    .error {
      margin: 0;
      color: var(--mat-sys-error);
    }
  `,
})
export class NewSessionSheet {
  private readonly sessions = inject<Signal<SessionInfo[]>>(MAT_BOTTOM_SHEET_DATA);
  protected readonly ref = inject(MatBottomSheetRef);
  protected readonly folders = inject(Folders);
  protected readonly ago = ago;
  protected readonly dir = dir;
  protected readonly hue = hue;
  protected readonly tilde = tilde;

  protected readonly recent = computed(() => recentFolders(this.sessions(), this.folders.home()));

  /** The level of the last used folder, where the browser opens. */
  protected readonly near = computed(() => {
    const last = this.recent()[0];
    return last ? parentOf(tilde(last.cwd, this.folders.home())) : '~';
  });

  protected async start(path: string) {
    if (await this.folders.start(path)) this.ref.dismiss();
  }
}
