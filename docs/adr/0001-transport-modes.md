# ADR 0001 - Separate transports instead of one configurable client

Status: accepted (2.0), implemented in 3.0

The default hyper client carries HTTP/2, TLS, proxies, cookies and scenarios, but its
per-request bookkeeping costs throughput. The hand-written HTTP/1.1 keep-alive loop
(`--transport raw` for counters only, `--transport fast` for full analytics) removes that
bookkeeping, at the price of a narrower feature set: plain http, closed loop, no scenarios,
proxy, cookies or TLS.

3.0 replaced the separate `--raw` and `--fast` switches with a single
`--transport hyper|raw|fast` flag, so the transport is one explicit choice and the flag
conflict matrix no longer has to describe two incompatible switches. The three request
paths still share `finish_transport` for teardown.
