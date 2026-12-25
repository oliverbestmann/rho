import { Component, computed, ElementRef, input, viewChildren } from '@angular/core';
import type * as acp from '@agentclientprotocol/sdk';
import { TextFieldModule } from '@angular/cdk/text-field';
import { MatButtonModule } from '@angular/material/button';
import { MatCheckboxModule } from '@angular/material/checkbox';
import { MatFormFieldModule } from '@angular/material/form-field';
import { MatIconModule } from '@angular/material/icon';
import { MatInputModule } from '@angular/material/input';
import type { FormAsk } from '../acp';
import { MarkdownPipe } from '../markdown';
import { drafts } from '../review/drafts';
import { AskQuestion } from './ask-question';
import { smooth } from './follow-end';
import { FooterActionsTemplate } from './footer-actions';
import { formFields, Question, splitQuestions, Value } from './form-fields';

/** Questions or a form; they are part of the conversation, Decline and Submit take the composer's place. */
@Component({
  selector: 'app-ask-form',
  imports: [
    AskQuestion,
    FooterActionsTemplate,
    MarkdownPipe,
    TextFieldModule,
    MatButtonModule,
    MatCheckboxModule,
    MatFormFieldModule,
    MatIconModule,
    MatInputModule,
  ],
  template: `
    @let f = form();
    @let qs = f.questions;
    <div class="head">
      <span class="avatar"><mat-icon>help</mat-icon></span>
      @if (qs.length) {
        <span>
          <b>{{ qs.length }} {{ qs.length === 1 ? 'question' : 'questions' }}</b>
          · {{ answered() }} answered
        </span>
        @if (qs.length > 1) {
          <span class="chips">
            @for (q of qs; track q.field.key; let i = $index) {
              <button
                type="button"
                class="chip"
                [class.done]="isAnswered(q)"
                [attr.aria-label]="'Go to question ' + (i + 1)"
                (click)="scrollTo(i)"
              >
                @if (isAnswered(q)) {
                  <mat-icon>check</mat-icon>
                }
                {{ i + 1 }}
              </button>
            }
          </span>
        }
      } @else {
        <b>{{ ask().request.message }}</b>
      }
    </div>
    @if (qs.length && f.message) {
      <div class="markdown" [innerHTML]="f.message | markdown"></div>
    }
    @for (q of qs; track q.field.key) {
      <app-ask-question
        [question]="q"
        [value]="values()[q.field.key]"
        (valueChange)="set(q.field.key, $event)"
        [text]="q.text && values()[q.text.key]"
        (textChange)="set(q.text!.key, $event)"
      />
    }
    @if (f.others.length) {
      <div class="fields">
        @for (o of f.others; track o.key) {
          @if (o.type === 'boolean') {
            <mat-checkbox [checked]="!!values()[o.key]" (change)="set(o.key, $event.checked)">
              {{ o.title }}
            </mat-checkbox>
          } @else {
            <mat-form-field subscriptSizing="dynamic">
              <mat-label>{{ o.title }}</mat-label>
              @if (o.type === 'number') {
                <input
                  matInput
                  type="number"
                  [required]="o.required"
                  [value]="values()[o.key] ?? ''"
                  (input)="set(o.key, $any($event.target).value)"
                />
              } @else {
                <textarea
                  matInput
                  cdkTextareaAutosize
                  [required]="o.required"
                  [value]="values()[o.key] ?? ''"
                  (input)="set(o.key, $any($event.target).value)"
                ></textarea>
              }
              @if (o.description) {
                <mat-hint>{{ o.description }}</mat-hint>
              }
            </mat-form-field>
          }
        }
      </div>
    }
    <ng-template appFooterActions>
      <button matButton (click)="answer({ action: 'decline' })">Decline</button>
      @let open = qs.length - answered();
      <button matButton="filled" [disabled]="!valid() || open > 0" (click)="submit()">
        <mat-icon>send</mat-icon>Submit{{
          open ? ' (' + answered() + ' of ' + qs.length + ')' : ''
        }}
      </button>
    </ng-template>
  `,
  styleUrl: './ask-head.scss',
  styles: `
    .fields {
      display: flex;
      flex-direction: column;
      gap: 16px;
      padding-top: 16px;
    }
    .chips {
      display: flex;
      gap: 4px;
      margin-left: auto;
    }
    .chip {
      position: relative;
      display: flex;
      align-items: center;
      gap: 2px;
      height: 24px;
      padding: 0 8px;
      border: 1px solid var(--mat-sys-outline-variant);
      border-radius: var(--mat-sys-corner-full);
      background: none;
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-label-medium);
      cursor: pointer;
    }
    .chip::after {
      content: '';
      position: absolute;
      inset: -9px -2px;
    }
    .chip.done {
      border-color: transparent;
      background: var(--mat-sys-secondary-container);
      color: var(--mat-sys-on-secondary-container);
    }
    .chip mat-icon {
      font-size: 14px;
      width: 14px;
      height: 14px;
    }
    app-ask-question + app-ask-question {
      padding-top: 14px;
      border-top: 1px solid var(--mat-sys-outline-variant);
    }
  `,
})
export class AskForm {
  readonly ask = input.required<FormAsk>();
  private readonly questions = viewChildren(AskQuestion, { read: ElementRef<HTMLElement> });
  private readonly fields = computed(() => formFields(this.ask().request));
  /** By the questions: the same request has another id after a reconnect. */
  protected readonly values = drafts<Value | undefined>(
    () => `rho.answers.${this.ask().sessionId}.${JSON.stringify(this.fields())}`,
  );

  protected readonly form = computed(() => {
    const { message } = this.ask().request;
    return {
      ...splitQuestions(this.fields()),
      // rho's own message only counts the questions, as the header does.
      message: /^(Question|\d+ questions) from the assistant$/.test(message) ? '' : message,
    };
  });

  protected readonly valid = computed(() =>
    this.fields().every((f) => {
      const v = this.values()[f.key];
      return (
        !f.required ||
        (Array.isArray(v) ? v.length > 0 : typeof v === 'string' ? v.trim() !== '' : v != null)
      );
    }),
  );

  protected set(key: string, value: Value | undefined) {
    this.values.update((v) => ({ ...v, [key]: value }));
  }

  protected isAnswered(q: Question) {
    const v = this.values()[q.field.key];
    const text = this.values()[q.text?.key ?? ''];
    return (Array.isArray(v) ? v.length > 0 : !!v) || (typeof text === 'string' && !!text.trim());
  }

  protected readonly answered = computed(
    () => this.form().questions.filter((q) => this.isAnswered(q)).length,
  );

  protected scrollTo(i: number) {
    this.questions()[i].nativeElement.scrollIntoView({ behavior: smooth(), block: 'start' });
  }

  protected submit() {
    const content: Record<string, acp.ElicitationContentValue> = {};
    for (const f of this.fields()) {
      const v = this.values()[f.key];
      if (v == null) continue;
      if (f.type !== 'number') content[f.key] = v;
      // An empty or partial number input has the value ''.
      else if (v !== '') content[f.key] = Number(v);
    }
    this.answer({ action: 'accept', content });
  }

  protected answer(response: acp.CreateElicitationResponse) {
    this.values.set({});
    this.ask().answer(response);
  }
}
