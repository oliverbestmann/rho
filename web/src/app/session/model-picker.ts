import { Component, computed, input, output, signal } from '@angular/core';
import { MatIconModule } from '@angular/material/icon';
import { choices, SelectOption, splitModel } from './options';

const RECENT_KEY = 'rho.recent-models';
/** Models in the short list: the current one and the last ones picked in this browser. */
const SHORT = 3;

/** The model to use: the current and recent ones, or once asked for all. */
@Component({
  selector: 'app-model-picker',
  imports: [MatIconModule],
  host: { role: 'radiogroup' },
  template: `
    @for (m of models(); track m.value) {
      <button
        role="radio"
        [attr.aria-checked]="m.value === option().currentValue"
        (click)="pick(m.value)"
      >
        <span class="logo">{{ m.provider.charAt(0).toUpperCase() }}</span>
        <span class="text">
          <span class="name">{{ m.name }}</span>
          <span class="detail">{{ m.detail }}</span>
        </span>
        @if (m.value === option().currentValue) {
          <mat-icon class="check">check_circle</mat-icon>
        }
      </button>
    }
    @if (!showAll() && models().length < all().length) {
      <button class="more" (click)="showAll.set(true)">
        All {{ all().length }} models
        <mat-icon>expand_more</mat-icon>
      </button>
    }
  `,
  styles: `
    :host {
      display: flex;
      flex-direction: column;
      border-radius: 18px;
      background: var(--mat-sys-surface-container);
      overflow: hidden;
    }
    button {
      display: flex;
      align-items: center;
      gap: 12px;
      min-height: 52px;
      padding: 8px 14px;
      border: none;
      background: none;
      color: inherit;
      font: inherit;
      text-align: start;
      cursor: pointer;
    }
    button + button {
      border-top: 1px solid var(--mat-sys-outline-variant);
    }
    [aria-checked='true'] {
      background: var(--mat-sys-secondary-container);
      color: var(--mat-sys-on-secondary-container);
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
    .text {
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
    button.more {
      justify-content: space-between;
      min-height: 44px;
      color: var(--mat-sys-primary);
    }
  `,
})
export class ModelPicker {
  readonly option = input.required<SelectOption>();
  /** The value of the picked model. */
  readonly picked = output<string>();
  protected readonly all = computed(() => choices(this.option()));
  protected readonly showAll = signal(false);
  private readonly recent = signal<string[]>(JSON.parse(localStorage.getItem(RECENT_KEY) ?? '[]'));

  /**
   * The short list, or once asked for all models by name and provider,
   * with name, provider and details.
   */
  protected readonly models = computed(() => {
    let list = this.all();
    if (!this.showAll()) {
      const order = [this.option().currentValue, ...this.recent()];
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

  protected pick(value: string) {
    const current = this.option().currentValue;
    const recent = [current, ...this.recent().filter((v) => v !== current)];
    this.recent.set(recent.slice(0, SHORT));
    localStorage.setItem(RECENT_KEY, JSON.stringify(this.recent()));
    this.picked.emit(value);
  }
}
