import { inject } from '@angular/core';
import { MatBottomSheet } from '@angular/material/bottom-sheet';
import { MatDialog } from '@angular/material/dialog';
import { CanDeactivateFn, Router } from '@angular/router';

/**
 * The browser's Back closes an open sheet or dialog and stays on the page. They have to be
 * opened with `closeOnNavigation: false`, else they are gone before this runs.
 */
export const closeFirst: CanDeactivateFn<unknown> = () => {
  const dialog = inject(MatDialog);
  const sheet = inject(MatBottomSheet);
  const back = inject(Router).currentNavigation()?.trigger === 'popstate';
  if (!back || !(dialog.openDialogs.length || sheet._openedBottomSheetRef)) return true;
  dialog.closeAll();
  sheet.dismiss();
  return false;
};
