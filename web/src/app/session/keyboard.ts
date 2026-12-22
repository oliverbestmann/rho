import { DestroyRef, inject, signal } from '@angular/core';

/**
 * Whether the on-screen keyboard is open. Call in an injection context.
 * shortcut: guesses from a focused field and a window much shorter than the screen
 * (the viewport resizes with the keyboard); use the VirtualKeyboard API if it misfires.
 */
export function screenKeyboard() {
  const open = signal(false);
  // focusout comes before the next field's focusin, so look once focus has settled.
  const check = () =>
    setTimeout(() => {
      const field = !!document.activeElement?.matches('textarea, input:not([type=checkbox])');
      const touch = matchMedia('(pointer: coarse)').matches;
      open.set(field && touch && innerHeight < screen.height * 0.75);
    });
  const done = new AbortController();
  inject(DestroyRef).onDestroy(() => done.abort());
  window.addEventListener('resize', check, { signal: done.signal });
  document.addEventListener('focusin', check, { signal: done.signal });
  document.addEventListener('focusout', check, { signal: done.signal });
  return open.asReadonly();
}
