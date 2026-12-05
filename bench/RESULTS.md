# LAoST benchmark results

Host: Intel Core i3-12100F, 16 GB RAM, Windows 10 Pro.
Target: `examples/echo_server` (axum) on `127.0.0.1:8099`.
Binary: release build, `--unlimited`, no TLS, no proxy.

| Scenario | Result | Notes |
|---|---|---|
| Closed loop, `-c 64`, 10 s | 1,258,877 requests, 125.9k req/s, p99 1.01 ms | loopback ceiling |
| Open loop, `--rate 5000`, 10 s | 50,000 requests, 4,985 req/s (-0.3%), 0 errors | scheduler accuracy |
| Sharded, `--rate 20000 --shards 4`, 10 s | 200,000 requests, 19,971 req/s | exact HDR merge |
| Soak, 500 req/s, 1.1.0 binary | **1-hour gate not completed for this release** | see below |

## Soak status

The 1-hour soak acceptance check is **not done** for 1.1.0. During the first attempt a linear
RSS growth was traced to per-second histogram blobs being retained for sharding; that is fixed
(blobs are only serialized for sharded children). A short 180 s run at 500 req/s showed +4.2%
drift after a 60 s warmup, and a 10-minute run was used as the follow-up check. The full
one-hour run is still outstanding and will be reported separately; do not read this file as
proof of a flat long-run memory profile.

Raw CSV/JSON samples are local artifacts under `bench/` and are not committed.
