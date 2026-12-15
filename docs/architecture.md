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
   `no_unpack` is set, recording provenance.
4. Parse with `LoadedBinary::from_bytes`.
5. Discover functions with `discover_functions_with_runtime`.
6. Store the `LoadedBinary`, options and caches in the session.

The session splits immutable data from mutable state:

- `LoadedBinary`, path, input size and unpacked provenance are immutable and
  read without locking, so independent analysis requests on the same session
  run concurrently once the GIL is released.
- `AnalysisOptions` is guarded by an `RwLock` and copied at the start of an
  operation; the lock is never held during analysis.
- Derived caches (`functions`, `FactStore`, p-code IR, decompilations) live in
  one `Mutex<Caches>` held only for map lookups/insertions, never during
  decoding or decompilation.
- A monotonic generation counter guards cache insertion: `set_options` and
  `clear_cache` bump the generation, so an in-flight result computed with old
  options cannot populate the new cache.
- `close()` sets an atomic closed flag, bumps the generation and clears all
  caches. `cache_info()` remains available to inspect the closed state.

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
- `decompile_all`/`decompile_many` use Rayon for independent functions, and
  each decompilation runs on a dedicated worker thread with a 32 MiB stack
  (`FISSION_RUST_DECOMP_STACK_MB`, clamped 8–256 MiB), matching the CLI.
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
`--locked` dependencies. The linked engine version is exposed at runtime via
`fission.engine_version()`, while the Python binding version is
`fission.version()`. Updating the engine is an explicit change: bump the pinned
`rev`, update compatibility tests/goldens, and verify the fixture and CLI
parity suites.
