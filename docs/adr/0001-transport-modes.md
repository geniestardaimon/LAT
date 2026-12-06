# ADR 0001 - Separate transports instead of one configurable client

Status: accepted (2.0, revisited in 3.0)

The default hyper client carries HTTP/2, TLS, proxies, cookies and scenarios, but its
per-request bookkeeping costs throughput. `--raw` (counters only) and `--fast` (full
analytics) use a hand-written HTTP/1.1 keep-alive loop that removes that bookkeeping, at
the price of a narrower feature set: plain http, closed loop, no scenarios or proxy.

Consequence: three request paths to maintain. 3.0 collapses `--raw`/`--fast` into
`--transport hyper|raw|fast`; the loops keep sharing `finish_transport` until then.
