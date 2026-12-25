import { DOCUMENT, inject } from '@angular/core';
import { MatSnackBar } from '@angular/material/snack-bar';
import { NavigationError, Router } from '@angular/router';

/**
 * Opens a page whose code did not load. After an update of rho the files an open tab knows
 * are gone, so the page loads anew. Offline, or if a fresh page fails too, it says so.
 */
export async function reloadForPage(e: NavigationError) {
  const { location } = inject(DOCUMENT);
  const snackBar = inject(MatSnackBar);
  // Otherwise a page that cannot load would reload forever.
  if (inject(Router).navigated) {
    const reachable = await fetch(e.url, { method: 'HEAD' }).then(
      (r) => r.ok,
      () => false,
    );
    if (reachable) return location.assign(e.url);
  }
  snackBar
    .open('Could not load this page', 'Reload', { duration: 10_000 })
    .onAction()
    .subscribe(() => location.assign(e.url));
}
