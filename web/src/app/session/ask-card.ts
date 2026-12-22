import {
  Component,
  computed,
  effect,
  ElementRef,
  inject,
  input,
  resource,
  signal,
  TemplateRef,
  untracked,
  viewChild,
} from '@angular/core';
import { RouterLink } from '@angular/router';
import type * as acp from '@agentclientprotocol/sdk';
import { TextFieldModule } from '@angular/cdk/text-field';
import { MatButtonModule } from '@angular/material/button';
import { MatCardModule } from '@angular/material/card';
import { MatCheckboxModule } from '@angular/material/checkbox';
import { MatFormFieldModule } from '@angular/material/form-field';
import { MatIconModule } from '@angular/material/icon';
import { MatInputModule } from '@angular/material/input';
import { Acp, Ask } from '../acp';
import type { Diagram } from '../highlight';
import { MarkdownPipe } from '../markdown';
import { valueOf } from '../resource';
import { drafts, written } from '../review/drafts';
import { diffLink, Diffs, totals } from '../review/diffs';
import { PlanComments, planBlocks, planMessage } from './plan-comments';
import { FooterActions } from './footer-actions';
import { blockText, rhoTool } from './session-state';
import { toolBody } from './tool-body';
import { Autofocus } from '../autofocus';

type Value = string | string[] | boolean;

/** One form field from an elicitation schema property. */
interface Field {
  key: string;
  title: string;
  description?: string;
  required: boolean;
  type: 'text' | 'number' | 'choice' | 'multi' | 'boolean';
  options: { value: string; title: string; description?: string }[];
}

/** A permission request or form from the agent. */
@Component({
  selector: 'app-ask-card',
  host: { '(diagram)': 'commentable($any($event).detail)' },
  imports: [
    Autofocus,
    MarkdownPipe,
    PlanComments,
    RouterLink,
    TextFieldModule,
    MatButtonModule,
    MatCardModule,
    MatCheckboxModule,
    MatFormFieldModule,
    MatIconModule,
    MatInputModule,
  ],
  template: `
    @let a = ask();
    @if (plan(); as plan) {
      <!-- A plan reads like an answer; its buttons take the composer's place (ADR 0093). -->
      <div class="head">
        <span class="avatar"><mat-icon>checklist</mat-icon></span>
        <span><b>Plan</b> · waiting for your approval</span>
      </div>
      <div class="markdown">
        <app-plan-comments [plan]="plan" [(comments)]="planComments" [(selected)]="planSelected" />
      </div>
      <ng-template #planActions>
        @let n = planCount();
        @if (a.kind === 'permission') {
          @for (o of a.request.options; track o.optionId) {
            @if (!o.kind.startsWith('allow')) {
              <button
                matButton="outlined"
                (click)="
                  n
                    ? sendPlanComments()
                    : a.answer({ outcome: { outcome: 'selected', optionId: o.optionId } })
                "
              >
                Request changes{{ n ? ' (' + n + ')' : '' }}
              </button>
            }
          }
          @for (o of a.request.options; track o.optionId) {
            @if (o.kind.startsWith('allow')) {
              <button matButton="filled" (click)="approvePlan(o.optionId)">
                <mat-icon>check</mat-icon>{{ o.name }}
              </button>
            }
          }
        }
      </ng-template>
    } @else if (a.kind === 'permission') {
      <mat-card appearance="outlined">
        <mat-card-header>
          @if (review()) {
            <div class="heading">
              <mat-card-subtitle>Review requested</mat-card-subtitle>
              <mat-card-title>{{ call()?.title }}</mat-card-title>
            </div>
          } @else {
            <mat-card-title>{{ a.request.toolCall.title }}</mat-card-title>
          }
        </mat-card-header>
        @let callId = a.request.toolCall.toolCallId;
        @if (review()) {
          <mat-card-content class="review">
            @if (files(); as files) {
              @let t = totals(files);
              <div class="summary">
                {{ files.length }} {{ files.length === 1 ? 'file' : 'files' }} ·
                <span class="adds">+{{ t.adds }}</span>
                <span class="dels">−{{ t.dels }}</span>
              </div>
              @for (f of files.slice(0, 5); track $index) {
                <div class="file">
                  <span class="path">{{ f.path }}</span>
                  <span class="adds">+{{ f.adds }}</span>
                  <span class="dels">−{{ f.dels }}</span>
                </div>
              }
              @if (files.length > 5) {
                <div class="more">and {{ files.length - 5 }} more</div>
              }
            } @else if (diff.error()) {
              <div class="more">Diff not available</div>
            }
          </mat-card-content>
        } @else if (details(); as details) {
          <mat-card-content class="markdown" [innerHTML]="details | markdown" />
        }
        <mat-card-actions align="end">
          @if (review()) {
            <a class="open" matButton="filled" [routerLink]="['review', callId]"> Open review </a>
          }
          @for (o of a.request.options; track o.optionId) {
            <button
              [matButton]="o.kind.startsWith('allow') && !review() ? 'filled' : 'outlined'"
              (click)="a.answer({ outcome: { outcome: 'selected', optionId: o.optionId } })"
            >
              {{ o.name }}
            </button>
          }
        </mat-card-actions>
      </mat-card>
    } @else {
      <!-- Questions are part of the conversation; Decline and Submit take the composer's place. -->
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
          <b>{{ a.request.message }}</b>
        }
      </div>
      @if (qs.length && f.message) {
        <div class="markdown" [innerHTML]="f.message | markdown"></div>
      }
      @for (q of qs; track q.field.key; let i = $index) {
        <section class="question" [attr.data-question]="i">
          @if (q.label) {
            <div class="label">{{ q.label }}</div>
          }
          <div class="title">{{ q.field.title }}{{ q.field.required ? ' *' : '' }}</div>
          @if (q.more) {
            <div class="hint more">{{ q.more }}</div>
          }
          @for (o of q.field.options; track o.value) {
            @let on = picked(q.field.key, o.value);
            @let t = recommended(o.title);
            <button
              type="button"
              class="option"
              [class.on]="on"
              [attr.aria-pressed]="on"
              (click)="pick(q.field, o.value)"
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
            @if (writing().includes(t.key)) {
              <textarea
                class="own-input"
                cdkTextareaAutosize
                appAutofocus
                placeholder="Own answer or a note"
                [attr.aria-label]="t.title"
                [value]="values()[t.key] ?? ''"
                (input)="set(t.key, $any($event.target).value)"
              ></textarea>
            } @else {
              <button type="button" class="own" (click)="write(t.key)">
                <mat-icon>edit_note</mat-icon>Own answer or a note…
              </button>
            }
          }
        </section>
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
      <ng-template #formActions>
        <button matButton (click)="a.answer({ action: 'decline' })">Decline</button>
        @let open = qs.length - answered();
        <button matButton="filled" [disabled]="!valid() || open > 0" (click)="submit()">
          <mat-icon>send</mat-icon>Submit{{
            open ? ' (' + answered() + ' of ' + qs.length + ')' : ''
          }}
        </button>
      </ng-template>
    }
  `,
  styles: `
    :host {
      display: flex;
      flex-direction: column;
      gap: 10px;
    }
    .head {
      display: flex;
      align-items: center;
      gap: 10px;
      font: var(--mat-sys-body-small);
      color: var(--mat-sys-on-surface-variant);
    }
    .head b {
      color: var(--mat-sys-on-surface);
      font-weight: 600;
    }
    .avatar {
      display: grid;
      place-items: center;
      width: 28px;
      height: 28px;
      border-radius: 50%;
      background: var(--mat-sys-primary-container);
      color: var(--mat-sys-on-primary-container);
    }
    .avatar mat-icon {
      font-size: 17px;
      width: 17px;
      height: 17px;
    }
    mat-card {
      border-color: var(--mat-sys-tertiary);
    }
    mat-card-actions {
      flex-wrap: wrap;
      gap: 8px;
    }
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
    .question {
      display: flex;
      flex-direction: column;
      gap: 10px;
      scroll-margin-top: 8px;
    }
    .question + .question {
      padding-top: 14px;
      border-top: 1px solid var(--mat-sys-outline-variant);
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
      font: var(--mat-sys-body-medium);
    }
    .hint {
      color: var(--mat-sys-on-surface-variant);
      font: var(--mat-sys-body-small);
    }
    .review {
      display: flex;
      flex-direction: column;
      gap: 2px;
      padding-top: 8px;
      font: var(--mat-sys-body-medium);
    }
    .heading {
      display: flex;
      flex-direction: column;
      gap: 2px;
      min-width: 0;
    }
    .summary {
      font: var(--mat-sys-title-small);
      margin-bottom: 4px;
    }
    .summary .adds {
      margin-right: 6px;
    }
    .file {
      display: flex;
      gap: 8px;
    }
    .path {
      flex: 1;
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
      font-family: Iosevka, ui-monospace, monospace;
    }
    .adds {
      color: light-dark(#1a7f37, #3fb950);
    }
    .dels {
      color: var(--mat-sys-error);
    }
    .more {
      color: var(--mat-sys-on-surface-variant);
    }
    /* Main action first; the answers follow on the right. */
    .open {
      margin-right: auto;
    }
  `,
})
export class AskCard {
  readonly ask = input.required<Ask>();
  /** The tool call the permission request is about, if it is in the transcript. */
  readonly call = input<acp.ToolCall>();
  protected readonly values = signal<Record<string, Value>>({});
  private readonly acp = inject(Acp);
  /** Comments on the plan's blocks, by block index. */
  protected readonly planComments = drafts(
    () => `rho.plan-comments.${this.ask().sessionId}.${this.askedId()}`,
  );
  protected readonly planCount = computed(() => written(this.planComments()).length);
  protected readonly planSelected = signal<number | undefined>(undefined);
  private readonly planActions = viewChild('planActions', { read: TemplateRef });
  private readonly formActions = viewChild('formActions', { read: TemplateRef });
  private readonly footer = inject(FooterActions);

  constructor() {
    effect((cleanup) => {
      const actions = this.planActions() ?? this.formActions();
      if (!actions) return;
      untracked(() => this.footer.claim(actions));
      cleanup(() => this.footer.release(actions));
    });
  }
  private readonly askedId = computed(() => {
    const a = this.ask();
    return a.kind === 'permission' ? a.request.toolCall.toolCallId : '';
  });

  /** The plan of a `PresentPlan` call, which gets comments per block. */
  protected readonly plan = computed(() => {
    const call = this.call();
    const plan = (call?.rawInput as { plan?: unknown } | undefined)?.plan;
    return call && rhoTool(call) === 'PresentPlan' && typeof plan === 'string' ? plan : '';
  });

  /** A `PresentDiff` call: the diff is reviewed on its own page. */
  protected readonly review = computed(() => {
    const call = this.call();
    return !!call && rhoTool(call) === 'PresentDiff';
  });

  private readonly diffs = inject(Diffs);
  /** The review's files, for the summary. */
  protected readonly diff = resource({
    params: () => (this.review() ? diffLink(this.call()) : undefined),
    loader: ({ params: link }) => this.diffs.get(link),
  });
  protected readonly files = computed(() => valueOf(this.diff));
  protected readonly totals = totals;

  /** Approves; the comments reach the model with the approval, as small additions. */
  protected async approvePlan(optionId: string) {
    const a = this.ask();
    if (a.kind !== 'permission') return;
    if (!this.planCount()) return a.answer({ outcome: { outcome: 'selected', optionId } });
    const text = planMessage(
      planBlocks(this.plan()),
      this.planComments(),
      'I approved the plan. Take these comments into account while implementing it:',
    );
    this.planComments.set({});
    // Sent first, so they are in the inbox when the approved call ends.
    await this.acp.steer(a.sessionId, text);
    a.answer({ outcome: { outcome: 'selected', optionId } });
  }

  /** A diagram of the plan opened full screen offers a comment on its block. */
  protected commentable(diagram: Diagram) {
    if (!diagram.source) return;
    const source = diagram.source.trim();
    const i = planBlocks(this.plan()).findIndex((b) => b.raw.includes(source));
    if (i >= 0) diagram.comment = () => this.planSelected.set(i);
  }

  protected sendPlanComments() {
    const a = this.ask();
    if (a.kind !== 'permission') return;
    const text = planMessage(planBlocks(this.plan()), this.planComments());
    this.planComments.set({});
    void this.acp.rejectWith(a, text);
  }

  /** The permission request's tool call content, else that of the call it is about. */
  protected readonly details = computed(() => {
    const a = this.ask();
    if (a.kind !== 'permission') return '';
    const own = (a.request.toolCall.content ?? [])
      .map((c) => (c.type === 'content' ? blockText(c.content) : ''))
      .join('\n\n');
    const call = this.call();
    return own || (call ? toolBody(call) : '');
  });

  protected readonly fields = computed<Field[]>(() => {
    const a = this.ask();
    if (a.kind !== 'form' || a.request.mode !== 'form') return [];
    const schema = (a.request as acp.ElicitationFormMode).requestedSchema;
    const required = new Set(schema.required ?? []);
    return Object.entries(schema.properties ?? {}).map(([key, p]) =>
      toField(key, p, required.has(key)),
    );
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

  protected set(key: string, value: Value) {
    this.values.update((v) => ({ ...v, [key]: value }));
  }

  protected picked(key: string, value: string) {
    const v = this.values()[key];
    return Array.isArray(v) ? v.includes(value) : v === value;
  }

  /** Picks an option, or drops it when it was picked. */
  protected pick(field: Field, value: string) {
    const v = this.values()[field.key];
    if (field.type === 'multi') {
      const list = Array.isArray(v) ? v : [];
      this.set(
        field.key,
        list.includes(value) ? list.filter((x) => x !== value) : [...list, value],
      );
    } else if (v === value) {
      this.values.update(({ [field.key]: _, ...rest }) => rest);
    } else this.set(field.key, value);
  }

  protected readonly recommended = recommended;

  /** The own-answer fields opened for writing. */
  protected readonly writing = signal<string[]>([]);

  protected write(key: string) {
    this.writing.update((w) => [...w, key]);
  }

  /**
   * The choice fields as questions, each with the text field rho pairs with it
   * (`q0` and `q0_text`), and the other fields. The first paragraph of a choice's
   * description is rho's short header.
   */
  protected readonly form = computed(() => {
    const a = this.ask();
    const fields = this.fields();
    const byKey = new Map(fields.map((f) => [f.key, f]));
    const questions = fields
      .filter((f) => f.type === 'choice' || f.type === 'multi')
      .map((field) => {
        const [label, ...more] = (field.description ?? '').split('\n\n');
        const text = byKey.get(`${field.key}_text`);
        return {
          field,
          label,
          more: more.join('\n\n'),
          text: text?.type === 'text' ? text : undefined,
        };
      });
    const used = new Set(questions.flatMap((q) => [q.field, q.text]));
    const message = a.kind === 'form' ? a.request.message : '';
    return {
      questions,
      others: fields.filter((f) => !used.has(f)),
      // rho's own message only counts the questions, as the header does.
      message: /^(Question|\d+ questions) from the assistant$/.test(message) ? '' : message,
    };
  });

  protected isAnswered(q: { field: Field; text?: Field }) {
    const v = this.values()[q.field.key];
    const text = this.values()[q.text?.key ?? ''];
    return (Array.isArray(v) ? v.length > 0 : !!v) || (typeof text === 'string' && !!text.trim());
  }

  protected readonly answered = computed(
    () => this.form().questions.filter((q) => this.isAnswered(q)).length,
  );

  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;

  protected scrollTo(i: number) {
    this.host
      .querySelector(`[data-question="${i}"]`)
      ?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  }

  protected submit() {
    const a = this.ask();
    if (a.kind !== 'form') return;
    const content: Record<string, acp.ElicitationContentValue> = {};
    for (const f of this.fields()) {
      const v = this.values()[f.key];
      if (v == null) continue;
      if (f.type !== 'number') content[f.key] = v;
      // An empty or partial number input has the value ''.
      else if (v !== '') content[f.key] = Number(v);
    }
    a.answer({ action: 'accept', content });
  }
}

function toField(key: string, p: acp.ElicitationPropertySchema, required: boolean): Field {
  const s = p as Record<string, unknown>;
  const field: Field = {
    key,
    title: (s['title'] as string) ?? key,
    description: (s['description'] as string) ?? undefined,
    required,
    type: 'text',
    options: [],
  };
  const titled = (list: unknown) =>
    ((list as acp.EnumOption[] | undefined) ?? []).map((o) => ({
      value: o.const,
      title: o.title,
      description: o.description ?? undefined,
    }));
  const plain = (list: unknown) =>
    ((list as string[] | undefined) ?? []).map((v) => ({ value: v, title: v }));
  switch (p.type) {
    case 'boolean':
      return { ...field, type: 'boolean' };
    case 'number':
    case 'integer':
      return { ...field, type: 'number' };
    case 'array': {
      const items = (s['items'] ?? {}) as Record<string, unknown>;
      return {
        ...field,
        type: 'multi',
        options: items['anyOf'] ? titled(items['anyOf']) : plain(items['enum']),
      };
    }
    case 'string':
      if (s['oneOf']) return { ...field, type: 'choice', options: titled(s['oneOf']) };
      if (s['enum']) return { ...field, type: 'choice', options: plain(s['enum']) };
      return field;
    default:
      return field;
  }
}

/** An option title without rho's "(Recommended)" suffix, which shows as a label. */
export function recommended(title: string) {
  const name = title.replace(/\s*\(Recommended\)$/, '');
  return { name, recommended: name !== title };
}
