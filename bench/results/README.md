# Benchmark results

Store every accepted A/B run here as `bench-<stamp>.json` (the file `scripts/bench.ps1`
writes) next to a short markdown note that states the host, the round count and the
median/IQR per side.

A result is only evidence when it comes from the interleaved protocol:

- same host, same server, server restarted before every side
- 5 s warm-up discarded, then at least 5 x 30 s alternating rounds
- median and IQR reported for rps, p50 and p99
- acceptance: median improves and p99 does not regress

Single-run numbers are noise and are never quoted in the release notes.
