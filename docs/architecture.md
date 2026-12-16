# Architecture

## Layering

```text
Python user code
      │
python/fission/__init__.py, exceptions.py, _native.pyi
      │  (typed facade, convenience functions, exceptions re-export)
PyO3 extension module _native (src/*.rs)
      │  (thin conversion: Python objects ↔ Rust structs, error mapping,
      │   GIL release, panic isolation)
src/engine.rs — single adapter layer
      │
Fission Rust public libraries (pinned commit in Cargo.toml)
      ├── fission-loader      binary parse, sections, symbols, static unpack
      ├── fission-static      function discovery, FactStore, analysis facts
      ├── fission-sleigh      SLEIGH decode/lift runtime
      ├── fission-decompiler  disasm, p-code lifting, NIR/HIR decompile
      └── fission-core        runtime resources, errors, constants
```

The binding crate depends on Fission's library crates directly. It does not
invoke `fission_cli`, does not read CLI text output, and does not duplicate
decoding, lifting, CFG or decompilation algorithms in Python or in the binding
layer. All Fission imports are confined to `src/engine.rs`; the long-term plan
is an upstream public `fission-api` facade crate in the Fission repository, at
which point only this adapter module and `Cargo.toml` need to change.

## Loading and session lifecycle

`Binary::load_bytes` mirrors the CLI's loading pipeline:

1. Validate `AnalysisOptions`.
2. Check runtime resources with `require_runtime_resources` (SLEIGH specs and
   Ghidra data are compiled into the Rust engine and verified/unpacked on first
   use).
3. Statically unpack packed images (`packers::unpack_static`) unless
   `LoadOptions.no_unpack` is set, recording provenance.
4. Parse with `LoadedBinary::from_bytes`.
5. Discover functions with `discover_functions_with_runtime`.
6. Store the `LoadedBinary`, runtime options, load options and caches in the
   session.

Load-time settings (`LoadOptions.no_unpack`) are fixed at construction and
recorded in the session as read-only metadata; runtime `AnalysisOptions` are
the only settings `set_options()` can replace.

The session splits immutable data from mutable state:

- The `LoadedBinary` is held in `RwLock<Option<LoadedBinary>>`; operations take
  a cheap `Arc`-backed clone (`OperationSnapshot`) at start and then read the
  binary without holding any session lock. Independent requests on the same
  session therefore run concurrently after the GIL is released.
- Runtime options and their monotonic generation share one `ConfigState` under
  an `RwLock`; an operation copies both together once at start. A reader can
  never pair options from one generation with a generation from another.
  Unit tests exercise concurrent readers/writers of this boundary.
- Derived caches (`functions`, `FactStore`, p-code IR, decompilations) live in
  one `Mutex<Caches>` held only for map lookups/insertions, never during
  decoding or decompilation. `set_options`, `clear_cache` and `close` take the
  cache lock and then the config write lock (fixed lock order), update the
  generation/options together, and clear caches. Cache insertion holds the
  cache lock while checking the captured generation, so an in-flight result
  computed with old options cannot populate the new cache. Cache lookup is also
  generation-scoped: IR/decompilation maps are keyed by `(generation, address)`
  and function/facts cache entries require an exact generation match, so an old
  snapshot cannot read a newer generation's entry after a clear. Every
  operation reflects the single `(generation, options)` snapshot it captured.
- `close()` sets an atomic closed flag, clears caches and cached metadata,
  bumps the generation, and drops the session's `LoadedBinary` reference.
  In-flight operations keep their temporary cheap binary clone and finish
  normally (without caching); new operations raise `BinaryClosedError`.
  `cache_info()` reports `binary_released` and remains available after close.

## Decompiler worker pool

Decompilation runs on a lazily initialized reusable Rayon thread pool with a
32 MiB stack per worker (`FISSION_RUST_DECOMP_STACK_MB`, clamped 8–256 MiB) and
a worker count from `FISSION_RUST_DECOMP_WORKERS` or available CPU parallelism
(clamped 1–64). This avoids creating a fresh native thread per function while
keeping the CLI's stack budget. Parallel batch decompilation is submitted to
the same pool, and `AnalysisOptions.max_parallel_decompilations` caps concurrent
jobs via a session-wide condvar permit gate for memory- or CPU-constrained
workloads. The gate is shared by single `decompile()` calls from concurrent
Python threads and by batch decompilation; `ir()`, `cfg()` and disassembly are
not limited by this option. Permits are acquired inside pool workers to avoid
pool-saturation deadlocks. `set_options` updates the gate limit together with
the config generation; new permit acquisitions immediately use the new limit,
already-held permits finish (lowering the limit may briefly leave active jobs
above it), and older snapshots cannot change the gate limit.
`CacheInfo.active_decompilations` and `peak_active_decompilations` report
current and peak executing jobs, and `CacheInfo.option_generation` reports the
config generation. The pool is built without holding the GIL; worker panics are
caught by the run/join boundary or the PyO3 guard and mapped to
`InternalError`. Deterministic in-flight concurrency tests use private
`_native._test_*` hooks compiled only with the Cargo `test-hooks` feature; the
feature is off by default and is never enabled for release wheels or sdists.

### Cooperative cancellation

`CancellationToken` wraps Fission Core's thread-safe cancellation token. A
Python caller passes it to `decompile()`, `decompile_many()`, or
`decompile_all()`. Inside each pool worker, `src/decompiler.rs` binds the token
to Fission's thread-local cancellation scope before invoking the Rust
decompiler; Fission's decode, NIR, worker-poll and render checkpoints observe
the signal and return a `nir_cancelled` failure that maps to
`CancelledError`. Timeout deadlines use the same scope as a separate
`CancellationReason::TimedOut` and map to `AnalysisTimeoutError`.

Python threads can call `token.cancel()` while a worker is running because the
PyO3 boundary releases the GIL during analysis. A cancellation token is
checked before work starts, before cache lookup/insertion and while waiting for
the session decompilation gate. Single results and batch results from a
cancelled or failed call are not inserted into caches; batch calls validate all
pending results before committing any new cache entries, preserving entries
from earlier successful calls. Cancellation does not close the session and is
separate from `close()`'s in-flight completion policy.

### Caches and limits

| Cache | Key | Controlled by |
|---|---|---|
| Function inventory | `include_nonuser_functions` | automatic; cleared on option change/`clear_cache()` |
| `FactStore` | whether FID signature scans are wanted | `cache_facts` |
| P-code IR | function start address | `cache_ir`, bounded |
| Decompilation | function start address | `cache_decompilation`, bounded |

IR and decompilation caches are bounded by `max_cache_entries` (per cache) and
`max_cache_bytes` (approximate combined byte budget). They evict oldest entries
first. `CacheInfo` reports entries, estimated bytes, hit/miss counts and limits.

## Concurrency, GIL, and panics

- Long-running operations (`from_file`, `from_bytes`, `disassemble`,
  `disassemble_function`, `decompile`, `decompile_many`, `decompile_all`, `ir`,
  `cfg`, `clear_cache`, `close`, bulk function/symbol queries) run inside
  `Python::detach`, releasing the GIL.
- `decompile_all`/`decompile_many` use the reusable worker pool described
  above for independent functions; `max_parallel_decompilations` bounds
  concurrent jobs.
- Every Python entry point goes through `error::guard`, which wraps the Rust
  call in `catch_unwind`. Panics are converted to `InternalError`; they never
  propagate into the Python interpreter. Worker-thread panics in decompilation
  are caught at thread join and also mapped to `InternalError`.
- Rust errors map to the Python exception hierarchy in `error.rs`; timeouts and
  cancellations detected from Fission's structured errors map to
  `AnalysisTimeoutError`/`CancelledError`.

## Memory and copying

- `LoadedBinary` uses copy-on-write `Arc` storage; cloning the binary for a
  parallel batch does not copy the file bytes.
- Function inventory, IR and decompilation results are shared internally via
  `Arc`. Result model objects are created on demand from cached Rust data.
- `iter_functions()` returns a lazy iterator over a snapshot of the function
  list instead of constructing Python `Function` objects up front.
- `FunctionIR`, `ControlFlowGraph` and `Decompilation` expose structured getters;
  `to_dict()`/`to_json()` are explicit serialization points.

## Error mapping

| Rust origin | Python exception |
|---|---|
| file read / parse / resource check | `BinaryLoadError` |
| closed session | `BinaryClosedError` |
| unmapped or invalid address | `InvalidAddressError` |
| function lookup / ambiguous name | `FunctionNotFoundError` |
| SLEIGH decode failure | `DisassemblyError` |
| p-code lift failure | `IRGenerationError` |
| decompiler failure | `DecompilationError` |
| timeout / cancellation strings | `AnalysisTimeoutError` / `CancelledError` |
| option/argument validation | `InvalidOptionError` |
| JSON serialization failure | `SerializationError` |
| caught Rust panic | `InternalError` |

## Engine versioning and MSRV

`Cargo.toml` pins Fission crates to a specific commit (`rev`) and declares
`rust-version = "1.95"`; CI runs a dedicated MSRV check with Rust 1.95.0 on
`--locked` dependencies. The linked engine version and full commit are exposed
at runtime via `fission.engine_version()`/`fission.engine_commit()` and carried
in `BinaryInfo`; `src/engine.rs` holds the pinned commit constant and a test
verifies it matches every `rev` in `Cargo.toml`. The Python binding version is
`fission.version()`. Updating the engine is an explicit change: bump the pinned
`rev`, update the engine commit constant, update compatibility tests/goldens,
and verify the fixture and CLI parity suites.
