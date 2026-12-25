import { Component } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { FollowEnd } from './follow-end';

@Component({
  imports: [FollowEnd],
  template: `<div [appFollowEnd]="1" #f="followEnd"><p></p></div>
    <i>{{ f.atEnd() }}</i>`,
})
class List {}

describe('FollowEnd', () => {
  it('stops for a scroll up, not when the content gets shorter', async () => {
    let resized = () => {};
    vi.stubGlobal(
      'ResizeObserver',
      class {
        constructor(callback: () => void) {
          resized = callback;
        }
        observe() {}
        disconnect() {}
      },
    );
    const fixture = TestBed.createComponent(List);
    const list = fixture.nativeElement.querySelector('div') as HTMLElement;
    // A browser's layout: 100 px visible, `scrollTop` never beyond the content.
    let [height, top] = [500, 0];
    Object.defineProperties(list, {
      clientHeight: { get: () => 100 },
      scrollHeight: { get: () => height },
      scrollTop: { get: () => top, set: (v: number) => (top = Math.min(v, height - 100)) },
    });
    const atEnd = () => fixture.nativeElement.querySelector('i').textContent;
    const scrolled = async () => {
      list.dispatchEvent(new Event('scroll'));
      await fixture.whenStable();
    };
    await fixture.whenStable();
    expect(top).toBe(400);

    height = 300;
    top = 200;
    resized();
    height = 400; // output arrives before the scroll event
    await scrolled();
    expect(atEnd()).toBe('true');

    resized();
    top = 250;
    await scrolled();
    expect(atEnd()).toBe('false');
    vi.unstubAllGlobals();
  });
});
