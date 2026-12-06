# Release process

1. Update `VERSION`, `Cargo.toml` and `CHANGELOG.md`; run `cargo fmt`, `cargo clippy
   --all-targets -- -D warnings` and `cargo test`.
2. Refresh the lock file, then prove a locked build: `cargo build --release` followed by
   `cargo build --release --locked`. A stale `lat` version in `Cargo.lock` fails the CI build
   step with "cannot update the lock file because --locked was passed".
3. Verify the soak and benchmark evidence under `bench/`.
4. Commit, then tag: `git tag -a vX.Y.Z -m "LAT X.Y.Z"` and push the tag.
5. The `release` workflow runs the verify job (fmt, clippy, tests, tag against `VERSION`), then
   builds five targets, attaches archives, `SHA256SUMS`, build-provenance attestations and notes
   to the GitHub release.
6. Check the release page, download one archive, verify its checksum, run
   `gh attestation verify <archive> --repo geniestardaimon/LAT` and check `--version`.
7. Install from the published release with both install scripts; confirm the checksum and, when
   `gh` is available, the attestation step.

The publish job only runs on tags; `workflow_dispatch` builds artifacts without publishing.
Tags and `main` are protected by rulesets, so moving a tag after a failed run needs an admin
bypass and a re-run.
## Build tuning

The release profile enables fat LTO, a single codegen unit and symbol
stripping. These are portable defaults; do not add machine-specific flags to
`Cargo.toml`.

Two opt-in exercises are worth running before a performance release:

- **Profile-guided optimisation.** Build with `-Cprofile-generate`, run the
  benchmark harness (`scripts/bench.ps1`), then rebuild with
  `-Cprofile-use` and compare medians with the same protocol.
- **Native tuning.** `RUSTFLAGS="-C target-cpu=native"` improves local
  numbers, but the shipped archives must stay portable, so never bake it into
  the workflow.

Both are measurements, not guarantees: keep a change only when the interleaved
A/B median improves and p99 does not regress.

## Debug symbols

The published archives are stripped. A separate
`lat-<version>-x86_64-unknown-linux-gnu-debug.tar.gz` is built from the `dist`
profile (same optimisations, symbols and line tables kept) and attached to every
release. Its SHA-256 line is part of `SHA256SUMS`, so the debug tarball is covered
by the same checksum and attestation check as the platform archives. Use it to
symbolize a crash report or a `perf`/`samply` profile:

```
tar -xzf lat-<version>-x86_64-unknown-linux-gnu-debug.tar.gz
samply record ./lat https://example.com -c 64 -d 30s
```
