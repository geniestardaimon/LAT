# Architecture

## Layers

```
cli.rs        argument surface and subcommands
guard.rs      authorization gate, DNS pinning, ceilings, flag matrix
form.rs       profiles, archives, config and header handling
scenario.rs   plan loading: steps, ramp, data feeds, captures, expectations
engine.rs     run orchestration: modes, workers, sampling, summaries
metrics.rs    histograms, counters, summaries
```

Transport and analysis modules sit beside the engine and are selected by `engine::run_data`:

| Module | Mode | Transport |
| --- | --- | --- |
| `engine` (hyper) | default | HTTP/1.1 + HTTP/2, TLS, proxy, cookies, scenarios |
| `rawio` | `--transport raw` / `--transport fast` | hand-written HTTP/1.1 keep-alive, plain http |
| `wsio` | `--ws` | WebSocket over tokio-tungstenite |
| `sse` (in engine) | `--sse` | Server-sent events over the hyper client |
| `agent` | `--agents` / `lat agent` | newline-delimited JSON over TCP, one job per connection |

Support modules: `check` (expectations), `capture` (variable extraction), `threshold`,
`slo` (adaptive rate), `import` (HAR/OpenAPI), `shard`, `prometheus`, `paths` (private
files), `limits` (every ceiling in one place), `report` (text/JSON/CSV/HTML/JUnit),
`tui`.

## Run flow

1. `main` parses arguments, calls `guard::enforce_caps` (ceilings, flag matrix), then
   `guard::validate` (scheme, DNS resolution and pinning).
2. `engine::Config::from_cli` precomputes the request envelope: base URI, headers,
   authorization value, TLS and proxy settings.
3. `engine::run_data` picks a branch: `run_raw` / `run_fast` / `run_ws` / `run_sse` /
   `agent::run` / the hyper path.
4. Workers record into per-worker `WorkerStats` behind a `Mutex`; a sampler merges them
   once per second into the live sink (TUI and Prometheus).
5. Teardown merges workers, summarizes, publishes and returns `RunData`; the finalizer
   writes artifacts, compares the baseline and evaluates thresholds.

## Invariants

- Authorization gate, DNS pinning, secret redaction and every limit in `limits.rs` are not
  negotiable; a change that weakens one is a breaking change.
- Exit codes: 0 success, 1 runtime error, 2 threshold breach, 64 usage error, 130
  interrupt.
- Artifacts are written through `paths::write_private` (mode 0600 on unix).
