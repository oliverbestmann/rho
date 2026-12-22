import { Component, computed, ElementRef, inject, Signal, signal } from '@angular/core';
import { MAT_BOTTOM_SHEET_DATA, MatBottomSheetRef } from '@angular/material/bottom-sheet';
import { MatIconModule } from '@angular/material/icon';
import { choices, SelectOption, splitModel } from './options';

export interface SettingsData {
  title: Signal<string>;
  cwd: Signal<string>;
  project: Signal<string | undefined>;
  options: Signal<SelectOption[]>;
  /** Sets the option on rho; the sheet shows it once `options` has it. */
  set(option: SelectOption, value: string): void;
}

const RECENT_KEY = 'rho.recent-models';
/** Models in the short list: the current one and the last ones picked in this browser. */
const SHORT = 3;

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
  imports: [MatIconModule],
  template: `
    <!-- Dragged down, it closes the sheet. -->
    <header
      (pointerdown)="dragStart($event)"
      (pointermove)="dragMove($event)"
      (pointerup)="dragEnd($event)"
      (pointercancel)="dragEnd($event, true)"
    >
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
          <div class="models" role="radiogroup" [attr.aria-labelledby]="'opt-' + option.id">
            @for (m of models(); track m.value) {
              <button
                role="radio"
                [attr.aria-checked]="m.value === option.currentValue"
                (click)="pickModel(option, m.value)"
              >
                <span class="logo">{{ m.provider.charAt(0).toUpperCase() }}</span>
                <span class="text">
                  <span class="name">{{ m.name }}</span>
                  <span class="detail">{{ m.detail }}</span>
                </span>
                @if (m.value === option.currentValue) {
                  <mat-icon class="check">check_circle</mat-icon>
                }
              </button>
            }
            @if (!showAll() && models().length < choices(option).length) {
              <button class="more" (click)="showAll.set(true)">
                All {{ choices(option).length }} models
                <mat-icon>expand_more</mat-icon>
              </button>
            }
          </div>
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
    .models {
      display: flex;
      flex-direction: column;
      border-radius: 18px;
      background: var(--mat-sys-surface-container);
      overflow: hidden;
      button {
        display: flex;
        align-items: center;
        gap: 12px;
        min-height: 52px;
        padding: 8px 14px;
      }
      button + button {
        border-top: 1px solid var(--mat-sys-outline-variant);
      }
      [aria-checked='true'] {
        background: var(--mat-sys-secondary-container);
        color: var(--mat-sys-on-secondary-container);
      }
    }
    .logo {
      flex: none;
      display: grid;
      place-items: center;
      width: 30px;
      height: 30px;
      border-radius: 9px;
      background: var(--mat-sys-tertiary-container);
      color: var(--mat-sys-on-tertiary-container);
      font-weight: 700;
    }
    .text,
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
    .check {
      margin-left: auto;
      flex: none;
      color: var(--mat-sys-primary);
    }
    .models .more {
      justify-content: space-between;
      min-height: 44px;
      color: var(--mat-sys-primary);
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
  private readonly ref = inject(MatBottomSheetRef, { optional: true });
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef);
  private drag?: { id: number; y: number; dy: number; t: number; v: number };
  protected readonly choices = choices;
  protected readonly icons = PROFILE_ICONS;
  protected readonly showAll = signal(false);
  private readonly recent = signal<string[]>(JSON.parse(localStorage.getItem(RECENT_KEY) ?? '[]'));

  /** Model and thinking first, the profile last. */
  protected readonly options = computed(() =>
    [...this.data.options()].sort((a, b) => rank(a) - rank(b)),
  );

  /**
   * The short list, or once asked for all models by name and provider,
   * with name, provider and details.
   */
  protected readonly models = computed(() => {
    const option = this.data.options().find((o) => o.category === 'model');
    if (!option) return [];
    let list = choices(option);
    if (!this.showAll()) {
      const order = [option.currentValue, ...this.recent()];
      list = order
        .map((v) => list.find((c) => c.value === v))
        .filter((c, i, all) => c && all.indexOf(c) === i)
        .slice(0, SHORT) as typeof list;
    }
    const models = list.map((c) => {
      const { name, provider } = splitModel(c.name);
      // rho's description: `spec, 1M context, $15/$75 per MTok`.
      const rest = (c.description ?? '').split(', ').slice(1);
      return { value: c.value, name, provider, detail: [provider, ...rest].join(' · ') };
    });
    if (!this.showAll()) return models;
    return models.sort(
      (a, b) =>
        a.name.localeCompare(b.name, 'en', { numeric: true }) ||
        a.provider.localeCompare(b.provider, 'en'),
    );
  });

  protected pickModel(option: SelectOption, value: string) {
    const recent = [option.currentValue, ...this.recent().filter((v) => v !== option.currentValue)];
    this.recent.set(recent.slice(0, SHORT));
    localStorage.setItem(RECENT_KEY, JSON.stringify(this.recent()));
    this.data.set(option, value);
  }

  /**
   * The sheet follows the pointer down with `translate`, which Material's
   * own `transform` animations leave alone, so closing slides on from there.
   */
  private get sheet() {
    const el = this.host.nativeElement;
    return el.closest<HTMLElement>('.mat-bottom-sheet-container') ?? el;
  }

  protected dragStart(e: PointerEvent) {
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    this.drag = { id: e.pointerId, y: e.clientY, dy: 0, t: e.timeStamp, v: 0 };
    this.sheet.style.transition = 'none';
  }

  protected dragMove(e: PointerEvent) {
    const drag = this.drag;
    if (drag?.id !== e.pointerId) return;
    const dy = Math.max(0, e.clientY - drag.y);
    // px per ms of the last move, for a flick.
    drag.v = (dy - drag.dy) / Math.max(1, e.timeStamp - drag.t);
    Object.assign(drag, { dy, t: e.timeStamp });
    this.sheet.style.translate = `0 ${dy}px`;
  }

  /** Closes the sheet when pulled down a quarter of its height or flicked; else it springs back. */
  protected dragEnd(e: PointerEvent, cancelled = false) {
    const drag = this.drag;
    if (drag?.id !== e.pointerId) return;
    this.drag = undefined;
    const sheet = this.sheet;
    sheet.style.transition = '';
    if (!cancelled && (drag.dy > sheet.offsetHeight / 4 || (drag.v > 0.5 && drag.dy > 16))) {
      this.ref?.dismiss();
      return;
    }
    sheet.animate?.([{ translate: `0 ${drag.dy}px` }, { translate: '0 0' }], {
      duration: 200,
      easing: 'cubic-bezier(0.2, 0, 0, 1)',
    });
    sheet.style.translate = '';
  }
}
