import { DeferBlockBehavior, DeferBlockState, TestBed } from '@angular/core/testing';
import { parseDiff } from './diff';
import { ReviewFile } from './review-file';

it('opens a comment with the keyboard', async () => {
  TestBed.configureTestingModule({ deferBlockBehavior: DeferBlockBehavior.Manual });
  const fixture = TestBed.createComponent(ReviewFile);
  const diff = '--- a/x.ts\n+++ b/x.ts\n@@ -1,2 +1,2 @@\n one\n-two\n+three\n';
  fixture.componentRef.setInput('file', parseDiff(diff)[0]);
  fixture.componentRef.setInput('index', 0);
  fixture.componentRef.setInput('comments', {});
  fixture.componentRef.setInput('selected', undefined);
  document.body.append(fixture.nativeElement);
  await fixture.whenStable();
  const [lines] = await fixture.getDeferBlocks();
  await lines.render(DeferBlockState.Complete);
  const el = fixture.nativeElement as HTMLElement;
  const key = (key: string) =>
    document.activeElement!.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true }));

  el.querySelector<HTMLElement>('.code')!.focus();
  key('ArrowDown');
  key('ArrowDown');
  expect(document.activeElement?.textContent).toContain('two');
  key('Enter');
  await fixture.whenStable();
  expect(el.querySelector('textarea')).toBe(document.activeElement);

  const toggle = el.querySelector<HTMLElement>('button[aria-expanded]')!;
  toggle.click();
  await fixture.whenStable();
  expect(toggle.ariaExpanded ?? toggle.getAttribute('aria-expanded')).toBe('false');
  fixture.nativeElement.remove();
});
