import { TestBed } from '@angular/core/testing';
import { MatSnackBar } from '@angular/material/snack-bar';
import { provideRouter, Router, withNavigationErrorHandler } from '@angular/router';
import { reloadForPage } from './reload-for-page';

describe('reloadForPage', () => {
  it('says so when a page cannot load while offline', async () => {
    const fetched = vi.fn().mockRejectedValue(new TypeError('Failed to fetch'));
    vi.stubGlobal('fetch', fetched);
    TestBed.configureTestingModule({
      providers: [
        provideRouter(
          [
            { path: '', children: [] },
            { path: 'stats', loadComponent: () => Promise.reject(new TypeError('gone')) },
          ],
          withNavigationErrorHandler(reloadForPage),
        ),
      ],
    });
    const open = vi.spyOn(TestBed.inject(MatSnackBar), 'open');
    const router = TestBed.inject(Router);
    // The first page: no request, as a reload would fail the same way.
    await router.navigateByUrl('/stats').catch(() => {});
    expect(open).toHaveBeenCalledTimes(1);
    expect(fetched).not.toHaveBeenCalled();

    await router.navigateByUrl('/');
    await router.navigateByUrl('/stats').catch(() => {});
    await vi.waitFor(() => expect(open).toHaveBeenCalledTimes(2));
    expect(fetched).toHaveBeenCalledWith('/stats', { method: 'HEAD' });
    vi.unstubAllGlobals();
  });
});
