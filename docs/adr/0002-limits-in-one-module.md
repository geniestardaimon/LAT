# ADR 0002 - Every ceiling lives in limits.rs

Status: accepted (2.5.0)

Ceilings used to be declared next to their consumer (scenario, import, sse, wsio, agent,
paths). Docs drifted and tests could not enumerate them.

Now `src/limits.rs` is the only source; consumers import the constants and `guard`
re-exports the ones the CLI needs. A new limit must be added there, referenced from
`docs/measurement-contract.md` when it affects the contract.
