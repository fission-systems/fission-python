# Development

## Prerequisites

- Rust 1.85+ (Fission crates use the 2024 edition)
- Python 3.9–3.13
- `maturin` (1.7+)
- a C compiler (`cc`/`clang`/`gcc`) for integration test fixtures

Fission's SLEIGH specs and Ghidra data are compiled into the dependency
crates; on first analysis the embedded specs are verified and materialized in
the user cache directory. If the cache directory is not writable, a private
temporary directory is used.

## Local loop

```bash
pip install maturin pytest
maturin develop --release
pytest
```

For quick iterative Rust checks:

```bash
cargo check
cargo test
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
```

Note: `maturin develop` passes the `extension-module` feature to PyO3. Plain
`cargo test` uses the default feature set so test binaries link against the
active Python interpreter.

## Updating the Fission engine

1. Change the `rev` in all Fission dependencies in `Cargo.toml`.
2. Run `cargo update` so `Cargo.lock` pins the new resolution.
3. Run `cargo test` and the Python integration tests.
4. Run `python benchmarks/bench_sdk.py <binary>` before/after to check
   sequential and parallel regression.
5. Update README/compatibility notes and commit `Cargo.lock` with `Cargo.toml`.

The SDK does not modify the Fission core repository, does not add Python
dependencies to Fission core crates, and only uses their public library APIs.

## Packaging and CI

`.github/workflows/ci.yml` covers:

- `cargo fmt --check`, `cargo clippy`, Rust tests
- `maturin build --release` on Linux/macOS/Windows for supported Python versions
- wheel build verification with `maturin build --release`
- Python tests via `maturin develop` + `pytest`
- optional sdist build (`maturin sdist`)

Wheels are built as `abi3` for Python 3.9+, matching `pyo3` features in
`Cargo.toml`.
