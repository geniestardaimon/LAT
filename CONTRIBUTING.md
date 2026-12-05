# Contributing

Thanks for helping. Keep changes small, focused and test-covered.

## Setup

```bash
cargo build
cargo test
```

Before a pull request:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Rules

- English for code, comments, commits, docs and UI text.
- No comments unless a reader cannot understand the code without one; then use one short line
  starting with `sade /`.
- Do not weaken the authorization gate, DNS pinning, secret redaction or size limits.
- Add a test for every behaviour change, including guard and threshold parsing changes.
- Commits use an imperative subject: `fix: ...`, `feat: ...`, `docs: ...`.
- By contributing you agree to publish your work under `MIT OR Apache-2.0`.
