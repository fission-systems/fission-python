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
layer.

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
6. Store the `LoadedBinary` plus caches in a `Mutex<SessionState>`.

The loaded binary and its `Arc`-based data are retained for the lifetime of the
session. Cloning a Python `Binary` handle shares the same `Arc<BinaryInner>`
and therefore the same caches and options.

### Caches

| Cache | Key | Controlled by |
|---|---|---|
| Function inventory | `include_nonuser_functions` | automatic; invalidated on option change |
| `FactStore` | whether FID signature scans are wanted | `cache_facts` |
| P-code IR | function start address | `cache_ir` |
| Decompilation | function start address | `cache_decompilation` |

Caches are only reused inside one session. `set_options` clears function,
decompilation and disallowed caches so changing output language or filters
cannot return stale results.

## Concurrency, GIL, and panics

- Long-running operations (`from_file`, `from_bytes`, `disassemble`,
  `disassemble_function`, `decompile`, `decompile_many`, `decompile_all`, `ir`,
  `cfg`, bulk function/symbol queries) run inside `Python::detach`, releasing the
  GIL. Other Python threads can run while Rust decodes or decompiles.
- The session is protected by `std::sync::Mutex`. Public `Binary` methods lock
  it only for the duration of the Rust operation. Parallel `decompile_all` /
  `decompile_one` paths use Rayon and share cloned `LoadedBinary` +
  `Arc<FactStore>` handles.
- Every Python entry point goes through `error::guard`, which wraps the Rust
  call in `catch_unwind`. A panic is converted to `InternalError` with the panic
  message; it is never propagated into the Python interpreter.
- Rust errors are converted to the Python exception hierarchy in `error.rs`.
  Timeouts/cancellations are detected from Fission's structured error strings
  and mapped to `AnalysisTimeoutError`/`CancelledError`.

## Memory and copying

- `LoadedBinary` uses copy-on-write `Arc` storage; cloning the binary for a
  parallel batch does not copy the file bytes.
- Function inventory, IR and decompilation results are shared internally via
  `Arc`. Result model objects are created on demand from cached Rust data.
- `iter_functions()` returns a lazy iterator over a snapshot of the function
  list instead of constructing Python `Function` objects for every function up
  front.
- `FunctionIR`, `ControlFlowGraph`, and `Decompilation` expose structured getters;
  `to_dict()`/`to_json()` are explicit serialization points.

## Error mapping

| Rust origin | Python exception |
|---|---|
| file read / parse / resource check | `BinaryLoadError` |
| unmapped or invalid address | `InvalidAddressError` |
| function lookup / ambiguous name | `FunctionNotFoundError` |
| SLEIGH decode failure | `DisassemblyError` |
| p-code lift failure | `IRGenerationError` |
| decompiler failure | `DecompilationError` |
| timeout / cancellation strings | `AnalysisTimeoutError` / `CancelledError` |
| option/argument validation | `InvalidOptionError` |
| JSON serialization failure | `SerializationError` |
| caught Rust panic | `InternalError` |

## Engine versioning

`Cargo.toml` pins Fission crates to a specific commit (`rev`). The linked
engine version is exposed at runtime via `fission.engine_version()`, while the
Python binding version is `fission.version()`. Updating the engine is an
explicit change: bump the pinned `rev`, update the compatibility notes/tests,
and verify the fixture-based integration suite.
