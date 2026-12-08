# Roadmap

LAT keeps the measurement contract additive. Anything that breaks the CLI, JSON, CSV, NDJSON,
exit codes or on-disk schemas waits for a major version.

## Next

- One-hour soak gate in CI on a fixed runner, with the RSS plateau recorded.
- Independent benchmark harness against other local load generators, published with method
  and limits.
- TUI help overlay and themes; scenario picker backed by the runs directory.
- Config includes (`"extends"`), environment expansion for secrets supplied at runtime.
- HTTP/3 evaluation; gRPC is not promised.

## Not planned

- A hosted service or a cloud load fleet. Distributed runs are operator-driven: you start the
  agents yourself and hand the master their addresses.
- Arbitrary scripting (JS/Lua). Scenarios stay declarative and same-origin.

## Shipped

- 3.1.0: reconnect backoff for SSE, Ctrl-C partial summaries on every transport, agent job-slot
  timeout.
- 3.0.0: one `--transport hyper|raw|fast` switch, native TLS roots, stricter guards.
- 2.5.1: measurement-contract 1.1, bounded readers, archive redaction.
- 2.1.0: scenario data feeds, adaptive SLO controller, HTML/JUnit reports.
- 2.0.1: distributed agents (`lat agent`, `--agents`) with token authentication and merged HDR
  histograms.
- 2.0.0: WebSocket (`--ws`) and Server-Sent Events (`--sse`) load modes.
- 1.3.0: adaptive rate control (`--slo` with `--rate-min`/`--rate-max`).
- 1.2.1: Poisson arrivals (`--poisson`) and HTTP/2 stream multiplexing notes.
- 1.2.0: `lat import har` and `lat import openapi` scenario importers.
- 1.1.9: variable capture and `${name}` chaining in scenarios.
- 1.1.8: response expectations, per-step thresholds, `--junit` and `lat compare`.
- 1.1.7: `--transport raw` hand-written HTTP/1.1 transport and `scripts/soak.sh`.
- 1.1.1 to 1.1.6: security remediation, artifact attestations, tag provenance and release
  workflow hardening; see `CHANGELOG.md`.
- 1.1.0: config files, advanced setup page, partial summaries, closed-loop correction.
- 1.0.0: measurement contract, scenarios, sharding, evidence outputs, TUI, guardrails.
