# Fuzzing

Targets are scaffolding only; they are not built by CI.

```
cargo install cargo-fuzz
cargo +nightly fuzz run import_har
cargo +nightly fuzz run capture_spec
```

- `import_har` feeds arbitrary bytes to the HAR importer.
- `capture_spec` feeds arbitrary strings to the capture-spec compiler.

A crash is a bug: file it, add the input under `fuzz/corpus/<target>/` and fix the parser.
