# Changelog

## 3.2.2 - 2026-12-09

- Per-step scenario statistics now share one compact accumulator per step
  instead of keeping four histograms per step per worker, so memory no longer
  grows with the worker count.

## 3.2.1 - 2026-12-09

- Replaced `rustls-pemfile` with a small local PEM reader so the supply-chain
  job no longer reports the unmaintained crate.
- Added a regression test for loading agent certificates and PKCS#8 keys from
  PEM without an external parser.

## 3.2.0 - 2026-12-09

Closes the full 3.1.0 audit (174 findings, High/Medium/Low) and makes the
distributed protocol safe to run outside a trusted LAN.

Breaking changes:
- `--agents` now requires `--agent-fingerprint` and speaks TLS only. Agents from
  3.1 and earlier cannot connect to a 3.2 master.
- `--prometheus` requires `--prometheus-token`; `/metrics` no longer answers
  unauthenticated requests.
- `--proxy`, `--unlimited` and `--assume-authorized` each require
  `--acknowledge-risk`. `--rate-max` can no longer lift the default ceiling
  without `--unlimited`.
- A `--config` file cannot set proxy, headers, auth or TLS paths, and cannot
  choose JSON/CSV/HTML output paths.

Security:
- Agent TLS identity is generated under the LAT data directory (or supplied
  with `--tls-cert`/`--tls-key`) and pinned by SHA-256 fingerprint. Tokens are
  sent before the job, bounded to 4 KiB / 5 s, compared in constant time, and
  never included in the job body. Jobs carry a timestamp, nonce and
  HMAC-SHA256 signature; stale and replayed jobs are rejected.
- Raw/fast headers are parsed and validated instead of being written straight
  into the request; CRLF injection and user Transfer-Encoding are rejected.
- Targets are redacted in JSON reports, archives, profiles, banners and logs
  (query, userinfo and secret-looking path segments).
- Private, link-local and ULA targets now need the same confirmation as public
  ones; only loopback is exempt.
- State files are written atomically with owner-only permissions, refuse
  symlinks, and legacy migration never follows a link.
- HAR/OpenAPI imports strip credential headers and bodies by default
  (`--keep-headers`, `--keep-body` opt in).
- Release installers verify the build-provenance signer and exact asset names;
  SHA256SUMS is attested before upload.
- GitHub Actions are pinned to real 40-character commit SHAs, and a test keeps
  every pin honest.

Measurement and engine:
- Interim 1xx responses are consumed before the final response; ambiguous
  Content-Length/Transfer-Encoding framing is rejected, chunked wins, obs-text
  headers are accepted, and unframed bodies use close-delimited framing.
- Retries happen only for idempotent requests and clean idle closes; timeouts
  and partial responses are counted, never retried.
- Every request is bounded by the run window, including connect, TLS, body
  drain and WebSocket/SSE reconnects.
- Shard timelines merge by wall-clock second; histogram blobs are base64 on the
  wire, empty payloads are errors, and per-step stats stay exact.
- Reports gain `schema_version`, real `started_unix`, `capture_errors`,
  `agents_failed`, richer compare rows and JUnit transport failures; HTML
  marks truncated timelines; Prometheus exposes instantaneous rps and status
  HELP/TYPE lines.
- SLO control has a 2% deadband and a one-tick cooldown; a floor above the
  current rate can no longer raise the rate while the SLO is violated.
- Durations accept sub-millisecond units and up to seven days; profiles keep
  sub-second durations by rounding up.

CLI and TUI:
- `lat init` is a real subcommand; `--help` and `--man` work even with a broken
  config.
- Interactive setup rejects flags it cannot apply instead of silently dropping
  them, and its threshold failures now reach the exit code.
- `--json -` writes only JSON to stdout; `--html -`/`--junit -` are rejected
  with exit 64.
- Semantic flag errors exit 64; config-relative paths resolve against the
  config file; shard temp directories are removed on every exit path.
- TUI profile deletion and duplicates ask for confirmation, list selection is
  clamped, secret fields are masked, and engine chatter no longer corrupts the
  dashboard.

## 3.1.0 - 2026-12-06

- Server-sent events reconnect with exponential backoff (100 ms to 5 s), so a
  refusing or flapping endpoint no longer spins the CPU.
- `--transport raw` and `--transport fast` stop cleanly on Ctrl-C: the workers
  return their counters, the partial summary is printed and the run exits 130.
- `lat agent` answers a job with a clear failure when no job slot frees up within
  the handshake timeout instead of waiting forever.
- `queue_ms` stays in the report for schema compatibility and is documented as
  deprecated; the field is removed in the next major version.

## 3.0.0 - 2026-12-06

Breaking: `--raw` and `--fast` are gone; use `--transport hyper|raw|fast`, default `hyper`.
`--transport raw|fast` keeps its closed-loop, plain-http, no-scenario constraints and now
also rejects `--cookie-jar`, `--prometheus` and `--ndjson`. Codename moves to `sentinel`.

Security and correctness from the unified evaluation report:

- The agent refuses to start without a token, gates public targets behind `--allow-public`,
  applies its own ceilings and logs the accepted target; shard children authorize through
  the stdin handshake instead of an environment variable.
- DNS pinning now fails closed: unresolvable hosts, empty answers, mixed local/public
  answers and any unsafe address are rejected, `--ws` pins its connection and carries
  headers, auth and TLS, and `--ws`/`--sse` reject `--proxy` and `--cookie-jar`.
- Histogram payload lengths are validated before deserialization, so a crafted agent or
  shard message can no longer trigger a multi-gigabyte allocation.
- Persisted artifacts redact query strings and fragments, write through the 0600 helper,
  sanitize step names and cover twelve common secret headers; `install.sh` refuses archives
  containing links and CI actions are pinned to full SHAs.
- Shard merges keep http, server and check counters; per-step http-error-rate thresholds
  measure the real value; sharded runs honour `--junit`; a failing agent no longer discards
  the results of the agents that answered.
- Agent jobs carry method, headers, body, auth, TLS and HTTP/2, so distributed runs match a
  local run; shard children inherit transport, rate, poisson, ws and sse flags.

## 2.5.1 - 2026-12-06

- HTTP/2 closed-loop runs give every worker its own connection pool. Sharing one
  pooled connection starved the streams: h2c loopback throughput fell to 14k req/s
  at `-c 4` with 14 ms p99.9 tails. Per-worker connections scale linearly (26k at
  `-c 1`, 50k at `-c 2`, 88k at `-c 8`) and keep p99.9 under 0.5 ms.
- `SHA256SUMS` now covers the debug tarball, so every published file is verified by
  the same checksum manifest that `install.ps1` and `install.sh` check.
- Reports stop showing data that no longer exists: the HTML latency table dropped
  the always-zero `queue` row, and the text summary prints `corrected` for
  closed-loop runs again instead of hiding it behind a zero queue wait.

## 2.5.0 - 2026-12-06

- Every ceiling lives in `src/limits.rs`; the guard re-exports them so one edit
  moves the CLI, the docs and the transports together.
- Flag conflicts are a single table in `guard::EXCLUSIVE` with a reachability
  test, replacing two dozen ad-hoc checks.
- `--help` and `--version` print to stdout and exit 0 again; real usage errors
  keep exit 64. Exit codes 0/1/2/64 are pinned by `tests/cli_exit.rs`.
- `run_raw`, `run_fast`, `run_ws` and `run_sse` share `finish_transport`, and
  `--fast` now rejects `--rate` instead of silently starting zero workers.
- Repository hygiene: `.gitattributes`, `.editorconfig`, `rustfmt.toml`,
  `clippy.toml`, `CODEOWNERS`, `CITATION.cff`, `SUPPORT.md`, an audit and a
  documentation job in CI.
- Documentation system: `docs/README.md` index, `architecture.md`,
  `operations.md`, three ADRs, a generated `cli-reference.md` with a CI drift
  check, and `docs/scenario.schema.json` validated by `tests/docs.rs`.
- Benchmarks are stored under `bench/results/` with a written acceptance
  protocol, and fuzz targets for the HAR importer and capture specs live under
  `fuzz/`.
- Release archives stay symbol-stripped; a separate `-debug.tar.gz` with line
  tables is published next to them.

## 2.4.0 - 2026-12-06

- Build the release profile with fat LTO and stripped symbols on top of the
  existing single codegen unit.
- Document the profile-guided optimisation and `target-cpu=native` runbooks in
  `docs/release.md`, including why the default build stays portable.

## 2.3.0 - 2026-12-06

- Add `--fast`: the hand-written HTTP/1.1 keep-alive transport with full
  analytics (latency, time to first byte, status codes and bytes) instead of
  the counters-only `--raw` mode. Plain `http://` targets, closed loop.
- Reject `--fast` combined with `--raw`, `--rate`, `--scenario`, `--proxy`,
  `--http2`/`--no-http2` or TLS flags so the mode cannot silently change
  semantics.
- Reuse the incremental response parser, so chunked and until-close bodies
  are handled the same way as in `--raw`.

## 2.2.0 - 2026-12-06

- Rewrite `scripts/bench.ps1` as an interleaved A/B harness: fresh server per side,
  5 s warmup, 5 rounds of 30 s, median and IQR for rate, p50, p99 and client CPU.
- Precompute the request headers and the Authorization header once per run instead
  of rebuilding them for every request.
- Remove the `queue_us` window histogram that was recorded but never read.
- Read raw-mode responses straight into a reusable buffer, dropping the per-read
  stack copy.
- Cancel raw, WebSocket and SSE workers on abort through the shared task group.
- Pick weighted scenario steps with cumulative bounds and a binary search.
- Add an optional `mimalloc` allocator behind the `mimalloc` Cargo feature.

## 2.1.2 - 2026-12-06

- Precompute the scenario base URL and send the static body as bytes, so a run
  no longer parses the target URI or re-encodes the body per request.
- Build the cookie context only when a cookie jar is configured.
- Parse a response body once per response when several captures read JSON.
- Publish live samples on a blocking worker instead of the async sampler.
- Move TUI completion work (archiving, reports, baseline comparison) off the
  event loop.

## 2.1.1 - 2026-12-06

- Agent runs apply their own ceilings (concurrency, duration, timeout) even with
  `--unlimited`, cap concurrent connections and jobs, and time out a silent agent.
- SSE parsing keeps a bounded buffer and resumes the line scan instead of restarting it.
- Raw mode parses chunked bodies incrementally with checked arithmetic.
- WebSocket frames and messages are limited to 256 KiB and 1 MiB.
- Cancelling a run aborts workers, the sampler and the metrics listener; interrupting a
  sharded run kills the sibling shards.
- Imports stop materialising after 10,000 entries; ramps are capped at 1,000 stages and
  looked up in O(log n).
- The adaptive controller measures corrected latency and backs off whenever arrivals are
  dropped.
- Archives are pruned to the newest 50 and `runs.log` rotates at 1 MiB.
- `--timeout` is capped at one hour and deadline arithmetic uses checked additions.

## 2.1.0 - 2026-12-06

- Documentation sweep: the roadmap lists every shipped release through 2.0.1, the security
  policy covers distributed agents and build attestations, and the measurement contract now
  documents exit codes 64 and 130 plus `http_errors`, `server_errors` and `checks_failed`.
- Benchmarks record the default and `--raw` transports side by side, report the completed
  one-hour soak, and document the POSIX soak harness and Poisson arrivals.
- The composite GitHub Action writes and uploads `lat-report.xml`, and the release runbook
  covers the locked-build check and attestation verification.

## 2.0.1 - 2026-12-06

- `lat agent --bind ADDR --token TOKEN` serves distributed jobs; `--agents ADDR,...` splits a
  closed-loop run across them and merges their latency histograms, so percentiles cover the
  whole fleet.
- The agent protocol is newline-delimited JSON over TCP and carries only target, concurrency,
  duration and timeout; tokens are compared in constant time and a non-loopback bind requires
  one.
- Distributed runs reject `--rate`, `--scenario`, `--shards`, `--slo`, `--prometheus`, `--raw`,
  `--ws` and `--sse`, and document the plaintext transport caveat.

## 2.0.0 - 2026-12-06

- `--ws` WebSocket load mode: one connection per worker, `--ws-message` payload, round-trip
  latency per message, control frames skipped and automatic reconnect; `ws://` and `wss://`
  targets are accepted.
- `--sse` Server-Sent Events mode: consumes `text/event-stream` and measures event
  inter-arrival latency, with reconnects when the server closes the stream.
- Both modes refuse `--rate`, `--raw`, `--scenario` and each other, and reuse the existing
  reports, thresholds and exit codes.

## 1.3.0 - 2026-12-06

- `--slo METRIC=LIMIT` turns an open-loop run adaptive: a controller re-tunes the offered
  rate every second, adding 10% while the metric sits under 85% of the limit and cutting 15%
  when it is exceeded. `--rate-min`/`--rate-max` bound the search, and the settled and peak
  rates are reported when the run ends.
- Adaptive mode supports `p50`, `p90`, `p99`, `p99.9` and `error-rate`; it requires
  `-r/--rate`, rejects `--raw`, and owns pacing so scenario ramps do not apply.
- The controller measures each interval from cumulative counters (histogram subtraction),
  so a sampler tick cannot hide a window; README documents the workflow.

## 1.2.1 - 2026-12-06

- `--poisson` draws open-loop arrivals from an exponential distribution around the target
  rate, so ramp stages emit bursty traffic instead of a perfectly even cadence. It requires
  `-r/--rate` and is rejected for closed-loop runs.
- Documented that HTTP/2 workers multiplex a single connection: `-c` sizes the stream count
  without extra handshakes.
- README notes both behaviours; the open-loop feed gained a unit test that checks the drawn
  gaps average the configured rate and stay capped at ten intervals.

## 1.2.0 - 2026-12-06

- `lat import har FILE [--out PATH] [--with-checks] [--keep-headers]` turns a recorded HAR
  session into a scenario: methods, paths with query strings, headers and bodies are kept,
  identical requests merge into weighted steps, credential headers are dropped by default
  and `--with-checks` replays the recorded status as an expectation.
- `lat import openapi FILE [--out PATH]` turns an OpenAPI 3 document into a scenario, filling
  path parameters from examples and using recorded JSON request bodies.
- Both importers cap the input at 32 MiB and the scenario at 1,000 steps.

## 1.1.9 - 2026-12-06

- Scenario steps accept a `capture` map that stores response values as `${name}` variables:
  `json:<path>`, `regex:<pattern>` (first group) and `header:<name>`.
- Captured variables expand in later step paths, bodies and headers, per worker, so a login
  token can chain into authenticated requests.
- A failed extraction counts as a check failure and therefore trips `check-failure-rate`
  gates; example and rules documented in `docs/scenarios.md`.

## 1.1.8 - 2026-12-06

- Scenario steps accept `expect` blocks: accepted status codes, `contains`, `regex` and JSON
  path/value pairs. Mismatches are counted as check failures; only the first 1 MiB of a body
  is captured and only for steps that declare expectations.
- New `check-failure-rate` threshold (global `--fail-on` and per-step), plus per-step
  `thresholds` inside a scenario that are evaluated after the run and exit with code 2.
- `--junit PATH` writes a JUnit XML report: one test case per step plus a `thresholds` case,
  with failures for breached rules, check failures and transport errors.
- `lat compare BASE.json CURRENT.json [--tolerance 5]` diffs two reports (rps, p50, p99,
  p99.9, error rate, check failures) and exits with code 2 on a regression.
- The text report prints a `checks` line when a step rejected responses; JSON reports carry
  `checks_failed` per run and per step.

## 1.1.7 - 2026-12-06

- New `--raw` mode: hand-written HTTP/1.1 keep-alive transport that skips per-request
  analytics in favour of throughput. Loopback, 10 s, 64 workers: ~179k req/s against
  ~118k req/s in the default mode, p50 0.34 ms against 0.52 ms, zero errors.
- `scripts/soak.sh`: POSIX soak harness that mirrors `scripts/soak.ps1` for Linux, macOS
  and Termux.
- README: cookie jar now documents the implemented `Domain`/`Path`/`Secure` rules.

## 1.1.6 - 2026-12-06

Second security review round (LAT-15, LAT-17 to LAT-28):

- Cookie jar honours `Domain`, `Path` and `Secure`, drops expired cookies and refuses values
  that contain control bytes; `Secure` cookies are never sent over `http://`.
- Control characters are stripped from the plain text report, the TUI, the run log and the
  HTML context (encoded as numeric entities).
- `runs.log` redacts query strings, fragments and userinfo; request bodies are redacted in
  profiles and run archives; state files are created with mode 0600 on Unix.
- Baseline comparison includes HTTP errors, requires `tool`/`version` fields and caps the file
  at 8 MiB; every local state reader is capped at 16 MiB (config, profiles, runs, shard
  reports).
- Install scripts validate archive entry paths, extract into a fresh directory, select the
  expected binary by name and verify the GitHub build attestation when `gh` is available.
- Prometheus bearer token comparison is constant-time and falls back to
  `LAT_PROMETHEUS_TOKEN` when `--prometheus-token` is absent.
- `#![forbid(unsafe_code)]` on the crate root.
- Open-loop pacing sleeps to the scheduled slot instead of polling every millisecond, timeline
  errors are per interval, the run deadline is honoured, `--csv -` writes to stdout and
  `--shards 0` is rejected.
- CLI usage errors exit 64; `q`/Esc/Ctrl-C in the dashboard reports the partial run and exits
  130.
- Release publishes build provenance attestations and the install scripts can verify them.
- Tags `v0.0.0` and `v1.0.0` and their releases were retracted: both pointed at the 1.1.0
  commit, so their archives never contained the version their names implied. Every remaining
  tag matches `VERSION`.
- Docs: the scenario ramp example uses the array form, benchmark commands pass `--unlimited`,
  the CSV wording matches the code, and the changelog is ordered newest first.

## 1.1.5 - 2026-12-06

- Release workflow: top-level `contents: read`, the publish job keeps `contents: write`,
  checkouts no longer persist credentials, and a `verify` job runs fmt, clippy, tests and a
  tag<->VERSION check before assets are uploaded.
- Reject targets whose hostname resolves to a link-local address.
- Archive CLI, headless and sharded runs through the shared finalizer with secret redaction.
- Cap scenario data feeds at 16 MiB and 100,000 rows.
- Shard authorization travels in the stdin payload; removed the environment-variable bypass.
- Enforce a single per-request deadline covering headers and body.
- Surface Prometheus bind failures instead of running without metrics.
- Require `--client-cert` and `--client-key` together.
- Enforce the warmup ceiling even when a scenario has no ramp.

## 1.1.4 - 2026-12-06

- Thresholds count HTTP responses with status >= 400 as errors: `error-rate` now covers
  transport and HTTP errors, with separate `transport-error-rate` and `http-error-rate`
  metrics. Latency gates fail when a run produced no completed requests.
- The text report, JSON, HTML cards and Prometheus expose `http_errors` and `server_errors`.
- Config files can no longer override explicit CLI flags, cannot enable `--unlimited` or
  `--insecure`, and gain `--no-http2`/`--no-cookie-jar` off switches. Oversized configured
  durations fail cleanly instead of panicking.
- Shard children receive request headers and bodies over the stdin payload rather than argv.
- Scenario step URLs reject placeholders in the authority; rendered URLs are percent-encoded
  and validated against the target origin before every request.
- The interactive setup honours fail-on thresholds, HTML exports and baseline comparisons.

## 1.1.3 - 2026-12-05

- Shard credentials travel to child processes over a stdin pipe instead of environment
  variables, so they no longer appear in the process environment.
- `--unlimited` combined with `--assume-authorized` now requires `--acknowledge-risk`.
- `--prometheus-token TOKEN` optionally protects the loopback metrics endpoint with a bearer
  token.

## 1.1.2 - 2026-12-05

- Bound the accumulated parsed duration to 24 hours and guard the sum against overflow, so a
  crafted unit sequence can no longer panic the parser.
- Document the remaining trust boundaries: shard credentials via environment variables,
  loopback-only unauthenticated metrics, and the unlimited/assume-authorized combination.

## 1.1.1 - 2026-12-05

Security hardening from an independent review:

- Reject target URLs that embed credentials, so userinfo can never reach reports, logs or archives.
- Shard children now inherit authorization, pinned addresses and credentials through the environment
  instead of argv; the parent gate is no longer hardcoded open.
- Confine scenario data files to the scenario directory (no absolute paths, .. or symlink escapes).
- Bound duration parsing and shard counters, reject oversized histogram blobs, and recover poisoned
  locks instead of panicking.
- Write profile updates through an unpredictable create-new temporary file; skip symlinked legacy
  data directories during migration.
- Warn when --unlimited is combined with --assume-authorized.
- Pin GitHub Actions to commit SHAs and publish releases as drafts, then flip them live.

## 1.1.0 - 2026-12-05

- Renamed the project to LAT (Load Analysis Tool): crate, binary and data directory use
  `lat` and `.lat`; existing `.laost` or `.ldost` data migrates automatically on first run.
- Configuration files: lat init [path] writes a starter lat.json; --config PATH loads
  it with CLI > file > defaults precedence.
- Interactive setup gained a second page (pgup/pgdn) for scenario, HTTP/2, TLS, proxy, auth,
  cookie jar, HTML/baseline outputs and fail-on limits; profiles moved to schema v2 and strip
  bearer/basic credentials and proxy userinfo on save.
- Ctrl-C in plain mode prints the partial measurement and exits with code 130.
- Closed-loop latency now records scheduler delay in queue_ms (coordinated-omission correction
  equivalent); per-second histogram buffers are reused instead of reallocated.
- Per-second histograms are serialized only for sharded children, so long unsharded runs keep a
  flat memory profile.
- Measurement contract 1.1 additions: exit 130, queue_ms semantics, sharded timeline merge.

## 1.0.0 - 2026-12-05

First public release (codename koala).

- HTTP/1.1 and HTTP/2 load analysis with TLS/CA/mTLS, CONNECT proxy, Bearer/Basic auth,
  cookie jar and DNS pinning.
- Closed-loop, open-loop and multi-process sharded runs with HDR percentiles, interval and
  cumulative latency, TTFB, coordinated-omission correction and queue wait.
- Declarative scenarios: weighted steps, think time, CSV data feeds, stage ramps, warmup and
  per-step statistics.
- Evidence outputs: JSON, CSV, NDJSON, self-contained HTML, Prometheus endpoint, baseline
  comparison and manifest hash.
- Interactive terminal setup with profiles, run history and a live dashboard; headless mode
  for CI.
- Thresholds with exit code 2, secret redaction, public-target authorization gate and
  loopback-only metrics.
- Measurement Contract v1 covering report schemas, exit codes and on-disk paths.
