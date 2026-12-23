import {
  afterNextRender,
  afterRenderEffect,
  DestroyRef,
  Directive,
  ElementRef,
  inject,
  input,
  signal,
} from '@angular/core';

/**
 * Keeps a scrolling list at its end. While `atEnd`, a ResizeObserver scrolls down when
 * output arrives or the list shrinks; scrolled up, the browser's scroll anchoring holds
 * the reading position. Not `column-reverse`: it re-runs pre-paint for the whole list
 * every frame. The content is the first child.
 */
@Directive({ selector: '[appFollowEnd]', exportAs: 'followEnd' })
export class FollowEnd {
  /** What the list shows, e.g. a session's id: another one starts at its end. */
  readonly appFollowEnd = input.required<unknown>();
  /** The list follows new output: scrolling up clears it, reaching the end sets it again. */
  readonly atEnd = signal(true);
  private readonly el = inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;

  constructor() {
    const el = this.el;
    const destroyRef = inject(DestroyRef);
    afterRenderEffect(() => {
      this.appFollowEnd();
      this.atEnd.set(true);
      el.scrollTop = el.scrollHeight;
    });
    afterNextRender(() => {
      let last = el.scrollTop;
      const onScroll = () => {
        if (el.scrollHeight - el.clientHeight - el.scrollTop < 2) this.atEnd.set(true);
        // Only the user scrolls up: following output and the jump button scroll down.
        else if (el.scrollTop < last) this.atEnd.set(false);
        last = el.scrollTop;
      };
      const follow = new ResizeObserver(() => {
        if (this.atEnd()) el.scrollTop = el.scrollHeight;
      });
      follow.observe(el); // the keyboard or the composer resize the list
      follow.observe(el.firstElementChild!); // grows with output
      el.addEventListener('scroll', onScroll, { passive: true });
      destroyRef.onDestroy(() => {
        el.removeEventListener('scroll', onScroll);
        follow.disconnect();
      });
    });
  }

  /** Scrolls the first element that matches `selector` to the top. */
  show(selector: string) {
    this.atEnd.set(false);
    // A few frames: the entries around it may only render, and grow, once in view.
    const scroll = (frames: number) => {
      this.el.querySelector(selector)?.scrollIntoView({ block: 'start' });
      if (frames) requestAnimationFrame(() => scroll(frames - 1));
    };
    scroll(10);
  }

  /** Jumps to the end, which then follows new output by itself. */
  toEnd() {
    this.atEnd.set(true);
    // Wait a few frames so a closing keyboard has resized the list first.
    const wait = (frames: number) =>
      frames
        ? requestAnimationFrame(() => wait(frames - 1))
        : this.el.scrollTo({ top: this.el.scrollHeight, behavior: 'smooth' });
    wait(3);
  }
}
