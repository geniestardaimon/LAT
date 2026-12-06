# ADR 0003 - Only interleaved repeated A/B counts as evidence

Status: accepted (2.4.0)

A single 10 s run varies by more than 30 % between runs on the same binary, so any
single-run comparison is noise. The reference protocol is `scripts/bench.ps1`: fresh echo
server per side, 5 s warmup discarded, 5 x 30 s alternating order, median and IQR for rps,
p50, p99 and client CPU.

A performance change is accepted only when the median improves and p99 does not regress;
otherwise it is reverted.
