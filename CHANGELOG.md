# Changelog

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
