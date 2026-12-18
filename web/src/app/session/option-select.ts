import { Component, computed, input, output } from '@angular/core';
import type * as acp from '@agentclientprotocol/sdk';
import { MatFormFieldModule } from '@angular/material/form-field';
import { MatSelectChange, MatSelectModule } from '@angular/material/select';

type SelectOption = acp.SessionConfigOption & { type: 'select' };

/** The name of an option's current value, or the value itself if it is not a choice. */
export function currentName(option: SelectOption) {
  return (
    (option.options as (acp.SessionConfigSelectOption | acp.SessionConfigSelectGroup)[])
      .flatMap((o) => ('group' in o ? o.options : [o]))
      .find((o) => o.value === option.currentValue)?.name ?? option.currentValue
  );
}

/** The model with the thinking level, like `Opus 5.5 (anthropic, high)`; '' without a model. */
export function optionSummary(options: acp.SessionConfigOption[]) {
  const name = (category: string) => {
    const o = options.find((o) => o.type === 'select' && o.category === category);
    return o ? currentName(o as SelectOption) : '';
  };
  // Short enough to fit under the title on a phone.
  const model = name('model').replace(/^Claude /, '');
  const thinking = name('thought_level');
  if (!model || !thinking) return model;
  return model.endsWith(')') ? `${model.slice(0, -1)}, ${thinking})` : `${model} (${thinking})`;
}

/** A session config option with choices, such as the model. */
@Component({
  selector: 'app-option-select',
  imports: [MatFormFieldModule, MatSelectModule],
  template: `
    <mat-form-field subscriptSizing="dynamic">
      <mat-label>{{ option().name }}</mat-label>
      <mat-select [value]="option().currentValue" (selectionChange)="selected.emit($event)">
        @for (group of groups(); track group.group) {
          @if (group.name) {
            <mat-optgroup [label]="group.name">
              @for (o of group.options; track o.value) {
                <mat-option [value]="o.value" [title]="o.description ?? ''">{{
                  o.name
                }}</mat-option>
              }
            </mat-optgroup>
          } @else {
            @for (o of group.options; track o.value) {
              <mat-option [value]="o.value" [title]="o.description ?? ''">{{ o.name }}</mat-option>
            }
          }
        }
      </mat-select>
    </mat-form-field>
  `,
  styles: `
    :host {
      display: block;
    }
    mat-form-field {
      width: 100%;
    }
  `,
})
export class OptionSelect {
  readonly option = input.required<SelectOption>();
  /** The parent sets it on rho, and puts `source.value` back if that fails. */
  readonly selected = output<MatSelectChange<string>>();

  /** The choices, flat or grouped. */
  protected readonly groups = computed(() => {
    const o = this.option().options;
    return o.length && 'group' in o[0]
      ? (o as acp.SessionConfigSelectGroup[])
      : [{ group: '', name: '', options: o as acp.SessionConfigSelectOption[] }];
  });
}
