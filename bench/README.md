# Benchmarks

All numbers are produced locally with the release build and the bundled
`echo_server` example. They are reproducibility evidence, not a claim about
any third-party service.

## Setup

```powershell
cargo build --release
cargo run --release --example echo_server
```

The server binds `127.0.0.1:8099`.

## Closed loop throughput

```powershell
.\scripts\bench.ps1 -Concurrency 64 -Duration 10s -Out bench/closed.json
```

## Open loop rate accuracy

```powershell
.\scripts\bench.ps1 -Rate 5000 -Duration 10s -Out bench/open.json
```

Rate accuracy is `completed / (rate * seconds)`; the scorecard target is
within 0.5% over ten seconds.

## Local sharding

```powershell
lat http://127.0.0.1:8099/ --rate 20000 --unlimited --shards 4 -d 10s --no-tui --json bench/sharded.json
```

Each child reports counters and HDR histograms, and the parent merges them, so
percentiles stay exact. Timeline rows are merged sample by sample.

## Soak

```powershell
.\scripts\soak.ps1 -Rate 500 -Duration 1h -Out bench/soak.csv
```

The script samples the working set every ten seconds and prints the first to
last drift. The scorecard target is under 5% drift over one hour.

## Measured on this machine (2026-12-05)

Windows 11, release build, bundled `echo_server`, loopback, same host:

| Test | Command | Result |
|---|---|---|
| Closed loop | `-c 64 -d 10s` | 1,258,877 requests, 125,860 req/s, 0 errors, p50 0.49 ms, p99 1.01 ms |
| Open loop | `--rate 5000 --unlimited -d 10s` | 50,000 requests, 4,985 req/s (-0.3%), 0 errors |
| Sharded | `--rate 20000 --unlimited --shards 4 -d 10s` | 200,000 requests, 19,971 req/s, 0 errors |
| Soak | `--rate 500 -d 1h` | `bench/soak.csv` (RSS sampled every 10 s) |

The closed-loop figure is bound by the client and server on one machine; it is
not a statement about remote targets. Rate error is measured against wall-clock
elapsed time, so the 0.3% undershoot includes process start-up.

