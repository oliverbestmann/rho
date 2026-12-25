import { ApplicationConfig, provideBrowserGlobalErrorListeners } from '@angular/core';
import {
  provideRouter,
  withComponentInputBinding,
  withNavigationErrorHandler,
  withRouterConfig,
} from '@angular/router';
import { routes } from './app.routes';
import { reloadForPage } from './reload-for-page';

export const appConfig: ApplicationConfig = {
  providers: [
    provideBrowserGlobalErrorListeners(),
    provideRouter(
      routes,
      withComponentInputBinding(),
      withNavigationErrorHandler(reloadForPage),
      // A Back that `closeFirst` refuses moves the history forward again, instead of replacing an entry.
      withRouterConfig({ canceledNavigationResolution: 'computed' }),
    ),
  ],
};
