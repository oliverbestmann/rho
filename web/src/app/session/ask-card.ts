import { Component, computed, input } from '@angular/core';
import type * as acp from '@agentclientprotocol/sdk';
import type { Ask } from '../acp';
import { AskForm } from './ask-form';
import { AskPermission } from './ask-permission';
import { AskPlan } from './ask-plan';
import { rhoTool } from './session-state';

/** A question from the agent: a plan to approve, another permission request, or a form. */
@Component({
  selector: 'app-ask-card',
  imports: [AskForm, AskPermission, AskPlan],
  template: `
    @let a = ask();
    @if (a.kind === 'form') {
      <app-ask-form [ask]="a" />
    } @else if (plan(); as plan) {
      <app-ask-plan [ask]="a" [plan]="plan" />
    } @else {
      <app-ask-permission [ask]="a" [call]="call()" />
    }
  `,
  styles: `
    :host {
      display: block;
    }
  `,
})
export class AskCard {
  readonly ask = input.required<Ask>();
  /** The tool call the permission request is about, if it is in the transcript. */
  readonly call = input<acp.ToolCall>();

  /** The plan of a `PresentPlan` call, which gets comments per block. */
  protected readonly plan = computed(() => {
    const call = this.call();
    const plan = (call?.rawInput as { plan?: unknown } | undefined)?.plan;
    return call && rhoTool(call) === 'PresentPlan' && typeof plan === 'string' ? plan : '';
  });
}
