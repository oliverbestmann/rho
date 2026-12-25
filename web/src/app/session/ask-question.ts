import { Component, input, model, signal } from '@angular/core';
import { TextFieldModule } from '@angular/cdk/text-field';
import { MatIconModule } from '@angular/material/icon';
import { Autofocus } from '../autofocus';
import { Question, recommended, Value } from './form-fields';

/** One question of a form: its options as tiles, and a field for an own answer or a note. */
@Component({
  selector: 'app-ask-question',
  imports: [Autofocus, TextFieldModule, MatIconModule],
  template: `
    @let q = question();
    @if (q.label) {
      <div class="label">{{ q.label }}</div>
    }
    <div class="title">{{ q.field.title }}{{ q.field.required ? ' *' : '' }}</div>
    @if (q.more) {
      <div class="hint more">{{ q.more }}</div>
    }
    @for (o of q.field.options; track o.value) {
      @let on = picked(o.value);
      @let t = recommended(o.title);
      <button
        type="button"
        class="option"
        [class.on]="on"
        [attr.aria-pressed]="on"
        (click)="pick(o.value)"
      >
        <span class="name"
          >{{ t.name }}
          @if (t.recommended) {
            <span class="rec">Recommended</span>
          }
        </span>
        @if (o.description) {
          <span class="hint">{{ o.description }}</span>
        }
        <span class="check">
          @if (on) {
            <mat-icon>check</mat-icon>
          }
        </span>
      </button>
    }
    @if (q.text; as t) {
      @if (writing() || text()) {
        <textarea
          class="own-input"
          cdkTextareaAutosize
          [appAutofocus]="writing()"
          placeholder="Own answer or a note"
          [attr.aria-label]="t.title"
          [value]="text() ?? ''"
          (input)="writing.set(true); text.set($any($event.target).value)"
        ></textarea>
      } @else {
        <button type="button" class="own" (click)="writing.set(true)">
          <mat-icon>edit_note</mat-icon>Own answer or a note…
        </button>
      }
    }
  `,
  styles: `
    :host {
      display: flex;
      flex-direction: column;
      gap: 10px;
      scroll-margin-top: 8px;
      overflow-wrap: anywhere;
    }
    .label {
      margin-top: 4px;
      color: var(--mat-sys-primary);
      font: var(--mat-sys-label-medium);
      font-weight: 600;
      letter-spacing: 0.04em;
      text-transform: uppercase;
    }
    .title {
      margin-top: -4px;
      font-size: 17px;
      font-weight: 600;
      line-height: 1.35;
    }
    .more {
      white-space: pre-wrap;
    }
    /* Options are tiles: the whole tile is the tap target, the text gets the width. */
    .option {
      position: relative;
      display: flex;
      flex-direction: column;
      gap: 3px;
      padding: 12px 44px 12px 14px;
      border: 2px solid transparent;
      border-radius: 16px;
      background: var(--mat-sys-surface-container);
      color: var(--mat-sys-on-surface);
      text-align: left;
      font: inherit;
      cursor: pointer;
    }
    .option.on {
      border-color: var(--mat-sys-primary);
      background: var(--mat-sys-secondary-container);
      color: var(--mat-sys-on-secondary-container);
    }
    .name {
      font-size: 15px;
      font-weight: 500;
      line-height: 1.35;
    }
    .rec {
      margin-left: 6px;
      padding: 2px 8px;
      border-radius: var(--mat-sys-corner-full);
      background: var(--mat-sys-tertiary-container);
      color: var(--mat-sys-on-tertiary-container);
      font-size: 11px;
      font-weight: 600;
      vertical-align: 2px;
    }
    .check {
      position: absolute;
      top: 12px;
      right: 12px;
      display: grid;
      place-items: center;
      box-sizing: border-box;
      width: 22px;
      height: 22px;
      border: 2px solid var(--mat-sys-outline);
      border-radius: 50%;
    }
    .on .check {
      border-color: var(--mat-sys-primary);
      background: var(--mat-sys-primary);
      color: var(--mat-sys-on-primary);
    }
    .check mat-icon {
      font-size: 16px;
      width: 16px;
      height: 16px;
    }
    .own {
      display: flex;
      align-items: center;
      gap: 8px;
      padding: 10px 14px;
      border: 1px dashed var(--mat-sys-outline);
      border-radius: 16px;
      background: none;
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-medium);
      cursor: pointer;
    }
    .own-input {
      resize: none;
      padding: 10px 14px;
      border: 2px solid var(--mat-sys-primary);
      border-radius: 16px;
      outline: none;
      background: var(--mat-sys-surface);
      color: var(--mat-sys-on-surface);
      /* 16 px: iOS zooms in on smaller fields. */
      font: var(--mat-sys-body-large);
    }
    .hint {
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-small);
    }
  `,
})
export class AskQuestion {
  readonly question = input.required<Question>();
  /** The picked option, or a list of them for a `multi` field. */
  readonly value = model<Value>();
  /** The own answer. */
  readonly text = model<Value>();
  /** The user opened the own answer's field; it is also open with a kept answer. */
  protected readonly writing = signal(false);
  protected readonly recommended = recommended;

  protected picked(value: string) {
    const v = this.value();
    return Array.isArray(v) ? v.includes(value) : v === value;
  }

  /** Picks an option, or drops it when it was picked. */
  protected pick(value: string) {
    const v = this.value();
    if (this.question().field.type === 'multi') {
      const list = Array.isArray(v) ? v : [];
      this.value.set(list.includes(value) ? list.filter((x) => x !== value) : [...list, value]);
    } else this.value.set(v === value ? undefined : value);
  }
}
