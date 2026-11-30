# 80. System bars of the installed web app

- Status: Accepted
- Date: 2026-11-30

## Context

On Android, the installed web client showed a dark status bar and a dark
navigation bar in both light and dark mode. On start, the composer sat
behind the navigation bar until the first tap.

Chrome colours the status bar with the page's `theme-color` meta tag. For an
installed app (a WebAPK), it colours the three-button navigation bar with the
manifest's `theme_color`, if one is set (`WebappIntentDataProvider.
getNavigationBarColor` in Chromium). A manifest has only one `theme_color`,
and Chrome ignored `user_preferences.color_scheme_dark`. Drawing behind the
navigation bar needs an experimental Chrome flag.

## Decision

- `index.html` sets `theme-color` per colour scheme to `--mat-sys-surface`
  (`#fef8fc` light, `#151316` dark), so the status bar matches the top bar.
- The manifest has no `theme_color`. Chrome then leaves the navigation bar to
  Android, which follows light and dark mode once the page declares
  `<meta name="color-scheme" content="light dark">`.
- The viewport uses `viewport-fit=cover`. Chrome then reports the bottom
  inset from the start, and the composer stays above the navigation bar.
  Views without a footer pad their bottom by `env(safe-area-inset-bottom)`.

## Consequences

- If the surface colours change, the two `theme-color` values in
  `index.html` must change with them.
- The navigation bar uses Android's colours, not the footer's exact colour.
- Manifest changes reach an installed app only after Chrome updates the
  WebAPK.
