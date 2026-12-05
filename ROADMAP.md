# Roadmap

LAoST 1.x keeps the measurement contract additive. Anything that breaks the CLI, JSON, CSV,
NDJSON, exit codes or on-disk schemas waits for a major version.

## Next

- Independent benchmark harness against other local load generators, published with method
  and limits.
- One-hour soak gate in CI on a fixed runner, with the RSS plateau recorded.
- TUI help overlay and themes; scenario picker backed by the runs directory.
- Config includes (`"extends"`), environment expansion for secrets supplied at runtime.
- More transports: HTTP/3 evaluation, WebSocket and gRPC are not promised.

## Not planned

- Remote agents or distributed cloud load. The safety model depends on a single authorized
  operator and a local binary.
- Arbitrary scripting (JS/Lua). Scenarios stay declarative and same-origin.
- A hosted service.

## Shipped

- 1.1.0: config files, advanced setup page, partial summaries, closed-loop correction.
- 1.0.0: measurement contract, scenarios, sharding, evidence outputs, TUI, guardrails.
