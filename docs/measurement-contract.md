# LAT Measurement Contract v1

Frozen at 1.0.0. Anything described here is a compatibility promise for the
`1.x` line. Additions are allowed in minor releases; removals or meaning
changes require a new major version.

## Scope

LAT measures authorized HTTP load from one machine. The contract covers the
CLI surface, exit codes, report formats, on-disk state and the safety gates.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | run completed and every `--fail-on` check passed |
| 1 | validation, authorization, transport setup or IO error |
| 2 | at least one `--fail-on` threshold was breached |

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

`attempted`, `completed`, `transport_errors`, `ok`, `bytes`, `elapsed_s`,
`rps`, `throughput_mib_s`, `dropped`, `latency_ms`, `ttfb_ms`, `corrected_ms`,
`queue_ms`, `status_codes`, `timeline`, `steps`.

Each percentile block (`latency_ms`, `ttfb_ms`, `corrected_ms`, `queue_ms`) has
`p50`, `p90`, `p99`, `p999`, `min`, `max`, `mean`, `stdev` in milliseconds.

Each `timeline` row has `second`, `completed`, `rps`, `errors`, `p50_ms`,
`p99_ms`, `corrected_p50_ms`, `corrected_p99_ms`.

Each `steps` row has `name`, `attempted`, `completed`, `errors`, `ok`, `bytes`,
`rps`, `latency_ms`, `ttfb_ms`.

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

- Only `http` and `https` targets are accepted.
- Public targets require interactive confirmation or `--assume-authorized`.
- Unsafe addresses (`0.0.0.0`, broadcast, multicast, link-local) are refused.
- Default ceilings: 1000 rps, 50 connections, 256 workers, 600 seconds.
- Redirects are never followed; 3xx responses are counted as-is.
- `--prometheus` binds loopback only.
- No remote agents: sharding is local and spawns the same binary.

## Verification

`cargo test` must keep the golden fixtures green, and CI must stay green on
Windows, Linux and macOS with `cargo deny check`.

## 1.1 additions

- Exit code 130 reports an operator interrupt (Ctrl-C) with a partial summary.
- Exit code 64 reports a CLI usage error, distinct from a threshold breach (2).
- queue_ms is the coordinated-omission delay in open-loop runs and the scheduler delay in
  closed-loop runs. Percentiles are interval-based in both modes.
- Sharded runs merge interval histograms sample by sample; the timeline keeps one row per
  second of the slowest shard.
- Timeline `errors` counts transport failures in that interval, matching rps and percentiles.
