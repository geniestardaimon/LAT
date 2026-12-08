# LAT Measurement Contract v1

Frozen at 1.0.0. Anything described here is a compatibility promise for the
`3.x` line. Additions are allowed in minor releases; removals or
meaning changes require a new major version.

## Scope

LAT measures authorized HTTP load from one machine. The contract covers the
CLI surface, exit codes, report formats, on-disk state and the safety gates.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | run completed and every `--fail-on` check passed |
| 1 | validation, authorization, transport setup or IO error |
| 2 | at least one `--fail-on` threshold was breached |
| 64 | CLI usage error |
| 130 | operator interrupt (Ctrl-C) with a partial summary |

## Report JSON

Top level:

| Field | Type | Notes |
|---|---|---|
| `tool` | string | always `lat` |
| `version` | string | semantic version |
| `target` | string | normalized URL |
| `mode` | string | e.g. `open-loop, 100 rps, 16 workers` |
| `started_unix` | integer | seconds since the epoch |
| `manifest` | object | `tool`, `version`, `config_sha256`, `started_unix` |
| `summary` | object | see below |

Summary fields:

`attempted`, `completed`, `transport_errors`, `http_errors`, `server_errors`, `ok`,
`checks_failed`, `bytes`, `elapsed_s`, `rps`, `throughput_mib_s`, `dropped`, `latency_ms`,
`ttfb_ms`, `corrected_ms`, `queue_ms`, `status_codes`, `timeline`, `steps`. The JSON
report carries `schema_version: 1` next to `tool` and `version`.

Each percentile block (`latency_ms`, `ttfb_ms`, `corrected_ms`, `queue_ms`) has
`p50`, `p90`, `p99`, `p999`, `min`, `max`, `mean`, `stdev` in milliseconds.

Each `timeline` row has `second`, `completed`, `rps`, `errors`, `p50_ms`,
`p99_ms`, `corrected_p50_ms`, `corrected_p99_ms`.

Each `steps` row has `name`, `attempted`, `completed`, `errors`, `ok`,
`checks_failed`, `bytes`, `rps`, `latency_ms`, `ttfb_ms`.

The golden fixture `tests/fixtures/summary_v1.json` pins this schema; changing
it is a contract break.

## CSV

Header, exactly:

```
second,completed,rps,errors,p50_ms,p99_ms,corrected_p50_ms,corrected_p99_ms
```

One row per sampled second, ascending `second`.

## NDJSON

One JSON object per line. `{"type":"sample", ...}` carries a timeline row;
the final line is `{"type":"summary", ...}` with the full summary.

## On-disk state

| Path | Contents |
|---|---|
| `~/.lat/profiles.json` | `{version, profiles: {name: FormData}}` |
| `~/.lat/runs/<unix millis>.json` | archived `RunRecord` |
| `~/.lat/runs.log` | append-only audit lines |
| `~/.lat/shards/<pid>/` | transient shard reports, removed after merge |

Sensitive headers (`authorization`, `cookie`, `set-cookie`, `x-api-key`) are
stripped from profiles and archives. The manifest hashes header names only.

## Safety invariants

- Only `http`, `https`, `ws` and `wss` targets are accepted; `ws`/`wss` require `--ws`.
- Non-loopback targets require interactive confirmation, or `--assume-authorized`
  together with `--acknowledge-risk`.
- Unsafe addresses (`0.0.0.0`, broadcast, multicast, link-local) are refused.
- Default ceilings: 1000 rps, 50 connections, 256 workers, 600 seconds.
- Redirects are never followed; 3xx responses are counted as-is.
- `--prometheus` binds loopback only and requires `--prometheus-token`; `/metrics` accepts
  only that bearer token.
- Sharding is local and spawns the same binary. Distributed runs are opt-in, use one TLS
  connection per agent job, require a token and a pinned certificate fingerprint, and merge
  dropped counts, timelines and per-step histograms. A failed agent makes the run exit 2 (see
  `SECURITY.md`).

## Verification

`cargo test` must keep the golden fixtures green, and CI must stay green on
Windows, Linux and macOS with `cargo deny check`.

## 1.1 additions

- Exit code 130 reports an operator interrupt (Ctrl-C) with a partial summary.
- Exit code 64 reports a CLI usage error, distinct from a threshold breach (2).
- queue_ms is deprecated: closed-loop runs publish zero, open-loop runs publish the scheduler lag
  at dispatch. It is kept for schema compatibility until the next major version removes it; new
  consumers must not rely on it. The queue histogram was
  removed, so closed-loop corrected latency equals request latency. Percentiles are
  interval-based in both modes.
- Sharded runs merge interval histograms sample by sample; the timeline keeps one row per
  second of the slowest shard.
- Timeline `errors` counts transport failures in that interval, matching rps and percentiles.

## 1.1.8 to 2.0 additions

- `summary.http_errors` counts responses with status 400 and above; `summary.server_errors`
  counts 500 and above. `error-rate` is transport errors plus HTTP errors over attempted.
- `summary.checks_failed` and `steps[].checks_failed` count responses whose `expect` block did
  not match. A failed check is still a completed request, so it appears in latency percentiles.
- `--junit PATH` writes one testcase per step plus a `thresholds` case; exit code 2 covers both
  global and per-step breaches. `lat compare BASE CURRENT` reads two reports and exits 2 when a
  metric regresses beyond `--tolerance`.
- `--agents` runs report the merged counters of every agent. WS/SSE and `--transport raw` runs report
  message or request latency in `latency_ms` and leave `ttfb_ms`, `corrected_ms` and `queue_ms`
  empty because no first-byte or scheduling sample exists.
- Adaptive runs (`--slo`) report the settled rate on stderr; the JSON schema is unchanged.
