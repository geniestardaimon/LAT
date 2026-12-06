# Benchmarks

The reproducibility harness and the machine-specific numbers live in
[`bench/README.md`](../bench/README.md). This page records what the numbers mean and what the
project targets.

## Targets

| Dimension | Target |
|---|---|
| Open-loop rate accuracy | within 0.5% over 10 s |
| Closed-loop loopback throughput | at least 50,000 req/s on a modern desktop |
| Raw-mode loopback throughput | above the default transport on the same host |
| One-hour soak | under 5% RSS drift after warmup |
| Percentile merge with sharding | exact, from merged HDR histograms |

## Measured (2026-12-06, Windows desktop, loopback, bundled echo server)

| Test | Result |
|---|---|
| Closed loop, `-c 64 -d 10s` | 116,100 to 118,200 req/s, p50 0.52 ms, p99 1.22 to 1.26 ms |
| Closed loop, `-c 64 -d 10s --transport raw` | 176,900 to 178,700 req/s, p50 0.34 ms, p99 0.74 to 0.76 ms |
| Open loop, `--rate 5000 --unlimited -d 10s` | 50,000 requests, 4,985 req/s (-0.3%) |
| Sharded, `--rate 20000 --unlimited --shards 4 -d 10s` | 200,000 requests, 19,971 req/s |

These are local reproducibility numbers, not comparisons with third-party tools and not claims
about remote targets. The closed-loop figure is bound by client and server sharing one host.
The raw-mode row is counters-only: no TTFB, corrected latency, timeline or per-step statistics.

## Long run

A one-hour soak at 500 req/s on an Android phone (SM-A155F, Termux, native `aarch64` build)
completed 1,799,480 requests with 0.03% transport errors and 0.34% RSS drift over the final five
minutes; see [`bench/RESULTS.md`](../bench/RESULTS.md) for the full profile. The 2.0.x soak is
pending operator approval.

## Reproduce

```powershell
cargo build --release
cargo run --release --example echo_server
 .\scripts\bench.ps1 -Baseline C:\path\to\lat-2.1.2.exe -Candidate .\target\release\lat.exe
```

See [`scripts/soak.ps1`](../scripts/soak.ps1) for the long-run memory check.
