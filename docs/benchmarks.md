# Benchmarks

The reproducibility harness and the machine-specific numbers live in
[`bench/README.md`](../bench/README.md). This page records what the numbers mean and what the
project targets.

## Targets

| Dimension | Target |
|---|---|
| Open-loop rate accuracy | within 0.5% over 10 s |
| Closed-loop loopback throughput | at least 50,000 req/s on a modern desktop |
| One-hour soak | under 5% RSS drift after a 5-minute warmup |
| Percentile merge with sharding | exact, from merged HDR histograms |

## Measured (2026-12-05, Windows 11, loopback, bundled echo server)

| Test | Result |
|---|---|
| Closed loop, `-c 64 -d 10s` | 1,258,877 requests, 125,860 req/s, p99 1.01 ms |
| Open loop, `--rate 5000 --unlimited -d 10s` | 50,000 requests, 4,985 req/s (-0.3%) |
| Sharded, `--rate 20000 --unlimited --shards 4 -d 10s` | 200,000 requests, 19,971 req/s |

These are local reproducibility numbers, not comparisons with third-party tools and not claims
about remote targets. The closed-loop figure is bound by client and server sharing one host.

## Reproduce

```powershell
cargo build --release
cargo run --release --example echo_server
.\scripts\bench.ps1 -Concurrency 64 -Duration 10s -Out bench/closed.json
```

See [`scripts/soak.ps1`](../scripts/soak.ps1) for the long-run memory check.
