import { untracked } from '@angular/core';
import type { Entry } from './session-state';

/** A title the model set, from `_rho/titles`; oldest first (ADR 0098). */
export interface Title {
  /** Where its turn starts in rho; `_rho/fork` takes it. */
  seq: number;
  title: string;
  /** When its turn started, in ms since the epoch. */
  at: number;
  /** How many prompts there were until the next title. */
  prompts: number;
  /** A tool call of its turn. */
  call: string | null;
}

/**
 * The prompt that led to each title; its line goes above it. Titles whose
 * turn is not in `entries` are missing.
 * shortcut: a prompt steered into the turn counts as its start; rho cuts a
 * fork before the first one.
 */
export function placeTitles(entries: Entry[], titles: Title[]): ReadonlyMap<Entry, Title> {
  const byCall = new Map(titles.map((t) => [t.call, t]));
  const places = new Map<Entry, Title>();
  let prompt: Entry | undefined;
  for (const entry of entries) {
    if (entry.kind === 'user') prompt = entry;
    if (entry.kind !== 'tool' || !prompt) continue;
    // The id never changes, so a call's updates do not run this again.
    const title = byCall.get(untracked(entry.call).toolCallId);
    if (title) places.set(prompt, title);
  }
  return places;
}

/**
 * The title of what is in view, from the lines in the feed: `above`, the last
 * one above the top, else the one before `below`, the first line under it.
 */
export function titleInView(titles: Title[], above?: number, below?: number) {
  if (above !== undefined) return titles.find((t) => t.seq === above);
  if (below === undefined) return titles.at(-1);
  return titles[titles.findIndex((t) => t.seq === below) - 1];
}
