import { Location } from '@angular/common';
import { Component } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { MatBottomSheet } from '@angular/material/bottom-sheet';
import { provideRouter, Router, withRouterConfig } from '@angular/router';
import { RouterTestingHarness } from '@angular/router/testing';
import { closeFirst } from './close-first';

@Component({ template: '' })
class Page {}

it('closes an open sheet on Back, and leaves the page on the next one', async () => {
  const sheet = {
    _openedBottomSheetRef: {} as object | null,
    dismiss: () => (sheet._openedBottomSheetRef = null),
  };
  TestBed.configureTestingModule({
    providers: [
      { provide: MatBottomSheet, useValue: sheet },
      provideRouter(
        [
          { path: 'list', component: Page },
          { path: 'page', component: Page, canDeactivate: [closeFirst] },
        ],
        withRouterConfig({ canceledNavigationResolution: 'computed' }),
      ),
    ],
  });
  const harness = await RouterTestingHarness.create('/list');
  await harness.navigateByUrl('/page');
  TestBed.inject(Router).setUpLocationChangeListener();
  const location = TestBed.inject(Location);

  location.back();
  await vi.waitFor(() => expect(sheet._openedBottomSheetRef).toBeNull());
  expect(location.path()).toBe('/page');
  // The page was not left, so nothing went back to `/list`.
  location.back();
  await vi.waitFor(() => expect(location.path()).toBe('/list'));
});
