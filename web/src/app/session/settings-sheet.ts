import { Component, computed, inject, Signal } from '@angular/core';
import { MAT_BOTTOM_SHEET_DATA } from '@angular/material/bottom-sheet';
import { MatIconModule } from '@angular/material/icon';
import { DragToClose } from './drag-to-close';
import { ModelPicker } from './model-picker';
import { choices, SelectOption } from './options';

export interface SettingsData {
  title: Signal<string>;
  cwd: Signal<string>;
  project: Signal<string | undefined>;
  options: Signal<SelectOption[]>;
  /** Sets the option on rho; the sheet shows it once `options` has it. */
  set(option: SelectOption, value: string): void;
}

const PROFILE_ICONS: Record<string, string> = {
  write: 'edit_document',
  'read-only': 'visibility',
};

const rank = (o: SelectOption) => {
  const i = ['model', 'thought_level'].indexOf(o.category ?? '');
  return i < 0 ? 2 : i;
};

/** The session's title, directory and settings: models, thinking and profile. */
@Component({
  selector: 'app-settings-sheet',
  imports: [DragToClose, MatIconModule, ModelPicker],
  template: `
    <header appDragToClose>
      <div class="handle"></div>
      <h2 class="title">{{ data.title() }}</h2>
      <div class="where">
        <mat-icon>folder</mat-icon>
        <span class="cwd">{{ data.cwd() }}</span>
        @if (data.project(); as project) {
          <span class="project">project {{ project }}</span>
        }
      </div>
    </header>
    @for (option of options(); track option.id) {
      <h3 [id]="'opt-' + option.id">{{ option.name }}</h3>
      @switch (option.category) {
        @case ('model') {
          <app-model-picker
            [attr.aria-labelledby]="'opt-' + option.id"
            [option]="option"
            (picked)="data.set(option, $event)"
          />
        }
        @case ('thought_level') {
          <div class="segments" role="radiogroup" [attr.aria-labelledby]="'opt-' + option.id">
            @for (c of choices(option); track c.value) {
              <button
                role="radio"
                [attr.aria-checked]="c.value === option.currentValue"
                (click)="data.set(option, c.value)"
              >
                {{ c.name }}
              </button>
            }
          </div>
        }
        @default {
          <div class="tiles" role="radiogroup" [attr.aria-labelledby]="'opt-' + option.id">
            @for (c of choices(option); track c.value) {
              <button
                role="radio"
                [attr.aria-checked]="c.value === option.currentValue"
                (click)="data.set(option, c.value)"
              >
                <mat-icon>{{ icons[c.value] ?? 'tune' }}</mat-icon>
                <span class="name">{{ c.name }}</span>
                @if (c.description) {
                  <span class="detail">{{ c.description }}</span>
                }
              </button>
            }
          </div>
        }
      }
    }
  `,
  styles: `
    :host {
      display: flex;
      flex-direction: column;
      gap: 8px;
      padding: 0 2px 16px;
      font: var(--mat-sys-body-medium);
    }
    header {
      display: flex;
      flex-direction: column;
      gap: 8px;
      /* The whole top of the sheet, up to its edges, is the grip. */
      margin: -8px -18px 0;
      padding: 8px 18px 4px;
      touch-action: none;
      cursor: grab;
      user-select: none;
    }
    .handle {
      width: 32px;
      height: 4px;
      margin: 6px auto 8px;
      border-radius: 2px;
      background: var(--mat-sys-on-surface-variant);
      opacity: 0.4;
    }
    .title {
      margin: 0;
      font: var(--mat-sys-title-medium);
      font-size: 18px;
      font-weight: 600;
    }
    .where {
      display: flex;
      align-items: center;
      gap: 6px;
      margin-top: -4px;
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-small);
      mat-icon {
        flex: none;
        font-size: 16px;
        width: 16px;
        height: 16px;
      }
    }
    .cwd {
      overflow-wrap: anywhere;
    }
    .project {
      flex: none;
      margin-left: 6px;
      padding: 2px 8px;
      border-radius: 999px;
      background: var(--mat-sys-secondary-container);
      color: var(--mat-sys-on-secondary-container);
    }
    h3 {
      margin: 8px 0 0;
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-label-medium);
      font-weight: 600;
      letter-spacing: 0.05em;
      text-transform: uppercase;
    }
    button {
      border: none;
      background: none;
      color: inherit;
      font: inherit;
      text-align: start;
      cursor: pointer;
    }
    .tiles button {
      display: flex;
      flex-direction: column;
      min-width: 0;
    }
    .name {
      font: var(--mat-sys-body-large);
      font-weight: 500;
    }
    .detail {
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-small);
    }
    .segments {
      display: flex;
      height: 40px;
      border: 1px solid var(--mat-sys-outline);
      border-radius: 20px;
      overflow: hidden;
      button {
        flex: 1;
        min-width: 0;
        text-align: center;
        text-transform: capitalize;
        font: var(--mat-sys-label-large);
      }
      button + button {
        border-left: 1px solid var(--mat-sys-outline);
      }
      [aria-checked='true'] {
        background: var(--mat-sys-secondary-container);
        color: var(--mat-sys-on-secondary-container);
      }
    }
    .tiles {
      display: grid;
      grid-template-columns: 1fr 1fr;
      gap: 8px;
      button {
        padding: 12px;
        border: 2px solid transparent;
        border-radius: 16px;
        background: var(--mat-sys-surface-container);
      }
      mat-icon {
        color: var(--mat-sys-on-surface-variant);
      }
      .name {
        margin-top: 6px;
      }
      [aria-checked='true'] {
        border-color: var(--mat-sys-primary);
        background: var(--mat-sys-secondary-container);
        mat-icon {
          color: var(--mat-sys-primary);
        }
      }
    }
  `,
})
export class SettingsSheet {
  protected readonly data = inject<SettingsData>(MAT_BOTTOM_SHEET_DATA);
  protected readonly choices = choices;
  protected readonly icons = PROFILE_ICONS;

  /** Model and thinking first, the profile last. */
  protected readonly options = computed(() =>
    [...this.data.options()].sort((a, b) => rank(a) - rank(b)),
  );
}
