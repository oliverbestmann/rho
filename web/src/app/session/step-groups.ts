import type { WritableSignal } from '@angular/core';
import type * as acp from '@agentclientprotocol/sdk';
import { Entry, rhoTool } from './session-state';
import { endsTurn, isNotice, toolIcon } from './tool-body';

/** A thinking block or a tool call: one step of a turn. */
export type Step =
  { kind: 'thought'; text: WritableSignal<string>; at?: number } | Extract<Entry, { kind: 'tool' }>;

/**
 * The entries of a session, with the steps between two messages as one group
 * (ADR 0093); `end`: when the entry after the group started.
 */
export type Item =
  | Entry
  | { kind: 'steps'; steps: Step[]; end?: number }
  /** A notice from rho between messages, shown as a thin line. */
  | { kind: 'event'; tool: Extract<Entry, { kind: 'tool' }> };

/**
 * Groups the steps between messages. ShowImage and ShareFile stay single
 * tool cards: they are there to be seen.
 */
export function groupSteps(entries: Entry[]): Item[] {
  const items: Item[] = [];
  for (const entry of entries) {
    // A notice during a turn stays in its group; between messages, or ending a turn, it is an event line.
    if (entry.kind === 'tool' && isNotice(entry.call())) {
      const last = items.at(-1);
      if (last?.kind === 'steps' && !endsTurn(entry.call())) last.steps.push(entry);
      else items.push({ kind: 'event', tool: entry });
      continue;
    }
    if (entry.kind !== 'thought' && (entry.kind !== 'tool' || shownAlone(entry.call()))) {
      const last = items.at(-1);
      if (last?.kind === 'steps' && 'at' in entry) last.end = entry.at;
      items.push(entry);
      continue;
    }
    const step = entry as Step;
    const last = items.at(-1);
    if (last?.kind === 'steps') last.steps.push(step);
    else items.push({ kind: 'steps', steps: [step] });
  }
  return items;
}

function shownAlone(call: acp.ToolCall) {
  const tool = rhoTool(call);
  return tool === 'ShowImage' || tool === 'ShareFile';
}

/** The Material icon of a step. */
export function stepIcon(step: Step) {
  return step.kind === 'thought' ? 'psychology' : toolIcon(step.call());
}

/** A step's line in the list. */
export function stepTitle(step: Step) {
  return step.kind === 'thought' ? 'Thinking' : step.call().title;
}
