# 106. Multiple provider accounts with aliases

- Status: Accepted
- Date: 2026-12-29

## Context

rho registered one `anthropic` and one `github-copilot` provider in the
registry, each tied to a fixed key in `auth.json`. Users with two
subscriptions for the same provider (for example a work and a private
Anthropic account) could not keep both signed in, route directories to each
account with `models` rules, or track their costs and rate limits
separately.

## Decision

- Add a startup-only `"accounts"` section to `config.d`:
  `{ "accounts": { "work": { "provider": "anthropic" }, "private": { "provider": "anthropic" } } }`.
  Allowed providers are `"anthropic"` and `"github-copilot"`.
- Treat the default `anthropic` and `github-copilot` accounts as ordinary
  entries whose alias equals their provider name (`accounts::with_builtin`).
  No separate code paths handle them; users who want only their own aliases
  in the model picker filter with `"models"` `allow` rules.
- Alias names must be non-empty, cannot contain `/`, parentheses or
  whitespace, cannot reassign a built-in name to a different provider, and
  cannot collide with `"remotes"`.
- Store each account's OAuth credentials under its alias key in `auth.json`
  with the existing `AuthStore`. `Anthropic` and `Copilot` prefix HTTP
  errors with `auth.key()`, so rate-limit and auth errors name the account.
- Require an explicit account name in `rho login <account>`; the
  no-argument default is removed.
- Renew all accounts from `accounts::with_builtin` in `renew_logins` (after
  `make_agent` starts metrics). On a renewal failure, log a warning to
  stderr and send an InfluxDB `rho_login_renewal_failed` point tagged with
  `provider=<alias>` and `count=1i`.
- Add an optional `"account"` field to `"images"` Copilot configs (default
  `"github-copilot"`), checked against `accounts::with_builtin`.
- Request logging (`requests.provider`), InfluxDB `rho_request` and
  `rho_limits` metrics, and the web stats page already key on the model's
  provider name, so each alias gets its own cost and rate-limit series.

## Consequences

- Adding or removing an account requires a restart of rho, like `"remotes"`.
- `rho login` without an argument is now an error; callers must pass the
  account name (`rho login anthropic`, `rho login work`, etc.).
- Built-in `anthropic` and `github-copilot` stay in the registry for
  compatibility with existing logins, saved sessions and the default model.
