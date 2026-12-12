# 86. Request metrics to InfluxDB 2

- Status: Accepted
- Date: 2026-12-11

## Context

The `requests` table (ADR 0075) and the stats page show tokens and cost per
request, but only inside rho. The user wants the same numbers, and the
Anthropic subscription limits, in an InfluxDB 2 bucket for Grafana. Sending
must never slow down or break a model request.

## Decision

rho writes line protocol by hand and posts it with `reqwest` to
`/api/v2/write`. It uses no metrics or Influx library. The `metrics` crate
and OpenTelemetry aggregate into counters and histograms, but each request
is one point with several fields. The Influx client crates are either stale
(`influxdb2` 0.5.2, July 2024) or bring their own HTTP stack (`influxdb`
0.8.0).

- `config.d` key `metrics` with `url`, `org`, `bucket` and `token`. Without it
  nothing is measured or sent.
- One static bounded channel (10,000 lines). Callers use `try_send`, so a
  full queue drops the point instead of waiting. One task sends every 10 s or
  at 500 waiting lines, and keeps a failed batch for the next tick.
- The hook is `store::recorded`, the one place every model request ends:
  sessions, the model API and TTS. It now runs without a store too.
- `rho_request` per request: tags `model`, `provider` and `source` (project,
  else directory, `proxy` or `tts`), and fields for the four token counts,
  `cost_usd`, `duration_ms` and `request_bytes`. The size is counted in
  `before_send` without building the text, and only with metrics on.
- `rho_limits` when a response has the unified limit headers: `five_hour` and
  `seven_day` utilization and their reset times. Grafana shows the last
  value, so this works as a gauge.

## Consequences

- Points of the last 10 s are lost when rho stops, and a one-shot CLI run
  ends before its first send.
- The token sits in a `config.d` file. Keep it in a local file, not one
  linked into a dotfiles repository.
- A directory as `source` adds one series per directory; that is a few
  dozen here.
