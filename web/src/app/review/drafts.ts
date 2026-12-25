import { DestroyRef, effect, inject, linkedSignal } from '@angular/core';

/** Comment text by what it is about. */
export type Comments = Record<string, string>;

/**
 * Comments or other input kept in localStorage under `key()`, so a reload on
 * the phone does not lose them. Call in an injection context.
 */
export function drafts<T = string>(key: () => string) {
  const values = linkedSignal<Record<string, T>>(() => load(key()));
  let saved = '';
  const save = () => {
    const [k, v] = [key(), values()];
    // Unchanged: another tab may have changed or sent them.
    if (saved === (saved = k + JSON.stringify(v))) return;
    const filled = Object.values(v).some((t) => (typeof t === 'string' ? t.trim() : t));
    if (filled) localStorage.setItem(k, JSON.stringify(v));
    else localStorage.removeItem(k);
  };
  effect(save);
  // Values cleared with the answer: the component goes before its effect runs.
  inject(DestroyRef).onDestroy(save);
  return values;
}

function load<T>(key: string): Record<string, T> {
  try {
    return JSON.parse(localStorage.getItem(key) ?? '{}') as Record<string, T>;
  } catch {
    return {};
  }
}

/** The drafts' key for the comments on a `PresentDiff` call. */
export function reviewKey(sessionId: string, callId: string) {
  return `rho.review-comments.${sessionId}.${callId}`;
}

/** `comments` without the empty ones. */
export function written(comments: Comments) {
  return Object.entries(comments).filter(([, t]) => t.trim());
}
