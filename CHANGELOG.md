# Changelog

## 0.1.0 — 2026-12-05

- Initial release: closed-loop (`-c`) and open-loop (`--rate`) HTTP/1.1 + TLS load engine.
- HDR histogram statistics: p50/p90/p99/p99.9, min/mean/stdev/max, TTFB split from total latency.
- Guardrails: local targets run directly; public hosts require typing the host name back;
  unsafe addresses and non-HTTP schemes are refused; default ceilings on rate, connections,
  workers and duration.
- Text report, JSON report, append-only run log at `~/.ldost/runs.log`.
