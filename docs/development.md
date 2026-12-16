# Development

## Prerequisites

- Rust 1.95+ (declared in `Cargo.toml` and verified by the CI MSRV job)
- Python 3.9–3.13
- `maturin` (1.7+)

Fission's SLEIGH specs and Ghidra data are compiled into the dependency
crates; on first analysis the embedded specs are verified and materialized in
the user cache directory. If the cache directory is not writable, a private
temporary directory is used.

## Local loop

```bash
python -m venv .venv
source .venv/bin/activate
pip install maturin pytest
maturin develop --release --features test-hooks
pytest
```

Deterministic concurrency tests use private `_native._test_*` hooks that are
compiled only when the Cargo `test-hooks` feature is enabled. The feature is
not part of the default build, `[tool.maturin]` features, or release wheels;
when it is absent those tests are skipped. Plain `maturin develop --release`
builds the production-feature extension used by published artifacts.

For iterative Rust checks:

```bash
cargo check --locked
cargo test --locked
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo +1.95.0 check --locked --all-targets
```

Note: `maturin develop` passes the `extension-module` feature to PyO3. Plain
`cargo test` uses the default feature set so test binaries link against the
active Python interpreter.

## Tests and fixtures

`tests/fixtures/` contains checked-in ELF, PE and Mach-O binaries copied from
Fission's Apache-2.0 testdata, plus JSON snapshots produced by Fission CLI
1.2.0 under `tests/fixtures/expected/`. The suite therefore runs on every
platform without a C compiler and checks:

- all three binary formats through the public SDK,
- CLI/SDK parity for info, function list, disassembly and decompilation,
- session lifecycle (`close`, context manager, `BinaryClosedError`),
- cache hit/miss stats, invalidation, entry/byte limits and concurrency,
- GIL release and same-session multi-thread behavior.

To refresh CLI goldens after changing the pinned Fission engine:

```bash
python tests/fixtures/refresh_expected.py /path/to/fission_cli
```

## Updating the Fission engine

1. Change the `rev` in all Fission dependencies in `Cargo.toml`.
2. Update `Cargo.lock` so the new resolution is pinned.
3. Update `tests/fixtures/expected/` using a matching `fission_cli` build.
4. Run `cargo test --locked`, the Python integration/parity tests, and the MSRV
   check.
5. Run `python benchmarks/bench_sdk.py <binary>` before/after to check
   sequential, parallel, thread-scaling and CLI/SDK overhead regressions.
6. Update README/architecture notes and commit `Cargo.lock` with `Cargo.toml`.

All Fission imports are confined to `src/engine.rs`, so moving to an upstream
`fission-api` facade only requires changing that adapter and the dependency
list.

## Python API quality checks

The CI `python-quality` job runs:

```bash
ruff check python tests examples benchmarks
ruff format --check python tests examples benchmarks
mypy python/fission
pytest -q tests/test_native_api.py tests/test_public_api.py
```

`tests/test_native_api.py` locates `_native.pyi` and `py.typed` inside the
imported/installed `fission` package and compares the stub with the runtime
extension module and its classes. `tests/test_public_api.py` compares public
exports, class members, full stub signature text (arguments, defaults,
annotations, return types) and facade signatures against
`tests/api_manifest.json`, and checks runtime parameter kinds, names, and
default values/presence against the stub and facade definitions (with explicit
behavior tests for PyO3 deferred string/int defaults). An intentional API
change updates the stub/facade and refreshes the manifest with:

```bash
python tests/refresh_api_manifest.py
```

## Packaging and CI

`.github/workflows/ci.yml` covers:

- `rust`: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test --locked`
- `msrv`: `cargo check --locked --all-targets` on Rust 1.95.0
- `python-quality`: `ruff check`, `ruff format --check`, `mypy` strict, and
  native stub/public API contract tests
- `test-hooks`: builds the extension with `--features test-hooks` and runs the
  full Python suite, including deterministic in-flight close/option/gate tests
- `python`: builds a release wheel with `maturin build --locked`, installs it
  with `pip` into a clean virtual environment, verifies `import fission` and
  that no `_test_*` hook is exposed, and runs `pytest` against the installed
  wheel on Linux, macOS and Windows for Python 3.9–3.13; uploads the built
  wheels
- `sdist` / `sdist-install`: builds the source distribution and installs it
  into a clean virtual environment to run the test suite against a source build

`.github/workflows/release.yml` provides TestPyPI/PyPI Trusted Publishing and
the release wheel matrix (Linux x86-64/AArch64, macOS Intel/Apple Silicon,
Windows x64) plus sdist. Every release wheel is installed and tested on its
target runner, and the sdist is installed and tested in a clean venv before any
publish job runs. See [`releasing.md`](releasing.md) for the one-time Trusted
Publisher configuration and release procedure.
`.github/workflows/benchmark.yml` runs a weekly/manual benchmark, keeps a
cached previous result, compares it with `benchmarks/compare.py`, and uploads
the result artifacts for release-to-release history.

Wheels are built as `abi3` for Python 3.9+, matching the `pyo3` features in
`Cargo.toml`.
