import {
  booleanAttribute,
  Directive,
  ElementRef,
  afterNextRender,
  inject,
  input,
} from '@angular/core';

/** Focuses the element once it is rendered; `autofocus` only works on page load. */
@Directive({ selector: '[appAutofocus]' })
export class Autofocus {
  readonly appAutofocus = input(true, { transform: booleanAttribute });

  constructor() {
    const el = inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
    afterNextRender(() => {
      if (this.appAutofocus()) el.focus();
    });
  }
}
