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

/** How to scroll for a tap: at once if the user wants less motion. */
export function smooth(): ScrollBehavior {
  return matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth';
}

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
  /** The position the last scroll event or the list itself left, to tell a scroll up. */
  private last = 0;

  constructor() {
    const el = this.el;
    const destroyRef = inject(DestroyRef);
    afterRenderEffect(() => {
      this.appFollowEnd();
      this.atEnd.set(true);
      this.follow();
    });
    afterNextRender(() => {
      const onScroll = () => {
        if (el.scrollHeight - el.clientHeight - el.scrollTop < 2) this.atEnd.set(true);
        // Only the user scrolls up: following output and the jump button scroll down.
        else if (el.scrollTop < this.last) this.atEnd.set(false);
        this.last = el.scrollTop;
      };
      const follow = new ResizeObserver(() => {
        if (this.atEnd()) this.follow();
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

  /**
   * Shorter content moves the list up by itself, so `last` moves along. Its scroll event may
   * come after more output, and would look like the user scrolled up.
   */
  private follow() {
    this.el.scrollTop = this.el.scrollHeight;
    this.last = this.el.scrollTop;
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

  /** Moves the list by `px`, unless it follows its end. */
  by(px: number) {
    if (!this.atEnd()) this.el.scrollTop += px;
  }

  /** Jumps to the end, which then follows new output by itself. */
  toEnd() {
    this.atEnd.set(true);
    // Wait a few frames so a closing keyboard has resized the list first.
    const wait = (frames: number) =>
      frames
        ? requestAnimationFrame(() => wait(frames - 1))
        : this.el.scrollTo({ top: this.el.scrollHeight, behavior: smooth() });
    wait(3);
  }
}
