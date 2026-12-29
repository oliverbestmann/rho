import { Component, computed, input, output, signal } from '@angular/core';
import { MatIconModule } from '@angular/material/icon';
import { choiceAccount, choices, modelAccounts, SelectOption, splitModel } from './options';

const RECENT_KEY = 'rho.recent-models';
/** Accounts with more models than this collapse to a short list. */
const COLLAPSE_OVER = 4;
/** Models shown before the "All N models" button when an account collapses. */
const SHORT = 3;
const MAX_RECENT = 12;

/** Account switcher and per-account model list. */
@Component({
  selector: 'app-model-picker',
  imports: [MatIconModule],
  template: `
    @if (accounts().length > 1) {
      <div class="accounts" role="tablist" aria-label="Account">
        @for (a of accounts(); track a) {
          <button
            type="button"
            role="tab"
            class="account"
            [attr.aria-selected]="a === selectedAccount()"
            (click)="browse(a)"
          >
            @if (a === activeAccount()) {
              <span class="dot" aria-hidden="true"></span>
            }
            {{ a }}
          </button>
        }
      </div>
    }
    <div class="list" role="radiogroup" [attr.aria-labelledby]="labelledBy()">
      @for (m of models(); track m.value) {
        <button
          type="button"
          role="radio"
          [attr.aria-checked]="m.value === option().currentValue"
          (click)="pick(m.value)"
        >
          <span class="text">
            <span class="name">{{ m.name }}</span>
            @if (m.detail) {
              <span class="detail">{{ m.detail }}</span>
            }
          </span>
          @if (m.value === option().currentValue) {
            <mat-icon class="check">check_circle</mat-icon>
          }
        </button>
      }
      @if (collapsed()) {
        <button type="button" class="more" (click)="showAll.set(true)">
          All {{ accountModels().length }} models
          <mat-icon>expand_more</mat-icon>
        </button>
      }
    </div>
  `,
  styles: `
    :host {
      display: flex;
      flex-direction: column;
      gap: 8px;
    }
    .accounts {
      display: flex;
      gap: 6px;
      overflow-x: auto;
      scrollbar-width: none;
      &::-webkit-scrollbar {
        display: none;
      }
    }
    .account {
      flex: none;
      display: inline-flex;
      align-items: center;
      gap: 6px;
      height: 34px;
      padding: 0 12px;
      border-radius: 17px;
      border: 1px solid var(--mat-sys-outline-variant);
      background: var(--mat-sys-surface-container);
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-label-large);
      font-weight: 500;
      cursor: pointer;
    }
    .account[aria-selected='true'] {
      background: var(--mat-sys-secondary-container);
      color: var(--mat-sys-on-secondary-container);
      border-color: transparent;
      font-weight: 600;
    }
    .dot {
      width: 6px;
      height: 6px;
      border-radius: 50%;
      background: var(--mat-sys-primary);
    }
    .list {
      display: flex;
      flex-direction: column;
      border-radius: 18px;
      background: var(--mat-sys-surface-container);
      overflow: hidden;
    }
    .list button {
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
    .list button + button {
      border-top: 1px solid var(--mat-sys-outline-variant);
    }
    .list [aria-checked='true'] {
      background: var(--mat-sys-secondary-container);
      color: var(--mat-sys-on-secondary-container);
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
  readonly labelledBy = input<string>();
  /** The value of the picked model. */
  readonly picked = output<string>();

  protected readonly all = computed(() => choices(this.option()));
  protected readonly accounts = computed(() => modelAccounts(this.option()));
  protected readonly showAll = signal(false);
  /** The account the user tapped to preview; null follows the session's active account. */
  private readonly browsed = signal<string | null>(null);
  private readonly recent = signal<string[]>(JSON.parse(localStorage.getItem(RECENT_KEY) ?? '[]'));

  /** The account of the session's active model. */
  protected readonly activeAccount = computed(() => {
    const current = this.all().find((c) => c.value === this.option().currentValue);
    return (current ? choiceAccount(current) : '') || (this.accounts()[0] ?? '');
  });

  /** The account whose models are shown below. */
  protected readonly selectedAccount = computed(() => {
    const b = this.browsed();
    return b && this.accounts().includes(b) ? b : this.activeAccount();
  });

  /** All models of the selected account. */
  protected readonly accountModels = computed(() => {
    const account = this.selectedAccount();
    const list = this.all();
    return account ? list.filter((c) => choiceAccount(c) === account) : list;
  });

  protected readonly collapsed = computed(
    () => !this.showAll() && this.accountModels().length > COLLAPSE_OVER,
  );

  /** Models shown for the selected account: all if <= 4 or expanded, else a short list. */
  protected readonly models = computed(() => {
    const all = this.accountModels();
    let list = all;
    if (this.collapsed()) {
      const preferred = [this.option().currentValue, ...this.recent()]
        .map((v) => all.find((c) => c.value === v))
        .filter((c): c is (typeof all)[number] => Boolean(c));
      const picked: typeof all = [];
      for (const c of [...preferred, ...all]) {
        if (!picked.includes(c)) picked.push(c);
        if (picked.length === SHORT) break;
      }
      list = picked;
    }
    const items = list.map((c) => {
      const { name } = splitModel(c.name);
      // rho's description: `spec, 1M context, $15/$75 per MTok`.
      const rest = (c.description ?? '').split(', ').slice(1);
      return { value: c.value, name, detail: rest.join(' · ') };
    });
    if (this.showAll() && all.length > COLLAPSE_OVER) {
      return items.sort((a, b) => a.name.localeCompare(b.name, 'en', { numeric: true }));
    }
    return items;
  });

  protected browse(account: string) {
    this.browsed.set(account);
    this.showAll.set(false);
  }

  protected pick(value: string) {
    const current = this.option().currentValue;
    const recent = [value, current, ...this.recent()]
      .filter((v, i, a) => Boolean(v) && a.indexOf(v) === i)
      .slice(0, MAX_RECENT);
    this.recent.set(recent);
    localStorage.setItem(RECENT_KEY, JSON.stringify(recent));
    this.picked.emit(value);
  }
}
