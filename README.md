# fission-python

[![PyPI](https://img.shields.io/pypi/v/fission-python.svg)](https://pypi.org/project/fission-python/)
[![CI](https://github.com/fission-systems/fission-python/actions/workflows/ci.yml/badge.svg)](https://github.com/fission-systems/fission-python/actions/workflows/ci.yml)
[![Python](https://img.shields.io/pypi/pyversions/fission-python.svg)](https://pypi.org/project/fission-python/)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

Official Python bindings and SDK for using Fission's Rust analysis engine from
Python. Loading, parsing, function discovery, instruction decoding, p-code IR,
CFG construction and decompilation of ELF, PE and Mach-O binaries all run in
Rust; Python receives structured objects.

> This repository is maintained independently from the
> `fission-systems/Fission` core repository. Python packaging, platform
> compatibility, distribution and SDK API changes are managed here.

## Installation

Install the published package from PyPI:

```bash
pip install fission-python
```

Published wheels are `abi3` for Python 3.9+ on Linux x86-64/AArch64, macOS
Intel/Apple Silicon, and Windows x64; a source distribution is also available.

### Development install from source

```bash
python -m venv .venv
source .venv/bin/activate
pip install maturin pytest
maturin develop --release
```

### Build a wheel

```bash
maturin build --release
pip install target/wheels/fission_python-*.whl
```

The Rust dependencies are pinned to a specific Fission commit in `Cargo.toml`.
The SDK is released independently of Fission core; when updating the engine,
update the commit hash and engine-version tests together.

## Highlights

- **No CLI output parsing** — the SDK calls Fission's public Rust libraries
  through one internal adapter module (`src/engine.rs`) instead of parsing
  `fission_cli` text output.
- **Same engine as the CLI** — instruction decoding, function discovery,
  p-code lifting, NIR/HIR translation and the Rust-Sleigh decompiler pipeline
  are the same Rust code the CLI uses; checked-in CLI goldens verify parity.
- **Thin PyO3 binding** — all algorithms and computation live in Rust.
- **GIL release** — binary loading, disassembly, IR/CFG construction and
  decompilation run with the GIL released via `Python::detach`.
- **Concurrent session** — binary data is immutable and lock-free; options use
  a short-lived `RwLock` and caches a short-lived `Mutex`, so independent
  analysis requests on the same session run concurrently.
- **Lifecycle and bounded caches** — `close()`, `clear_cache()`, `cache_info()`
  and entry/byte cache limits are available; context manager exit closes the
  session and `close()` releases the session's binary reference. Load-only
  options (`LoadOptions.no_unpack`) are separated from runtime
  `AnalysisOptions`. Rust panics never unwind into Python and are converted to
  `FissionError` subclasses.
- **Reusable decompiler worker pool** — a lazily created large-stack pool
  avoids per-function thread creation, enforces
  `AnalysisOptions.max_parallel_decompilations` across the whole session
  (concurrent single calls and batches), and preserves the CLI's stack budget.
- **Cooperative cancellation** — pass a thread-safe `CancellationToken` to
  `decompile()`, `decompile_many()`, or `decompile_all()`. Cancellation reaches
  the Rust pipeline while the GIL is released, raises `CancelledError`, and
  never inserts cancelled results into the cache.
- **Reproducible research metadata** — `engine_version()`, `engine_commit()`
  and `BinaryInfo` engine fields identify the exact pinned Fission engine.
- **Typing support** — includes `py.typed` and `_native.pyi` stubs.
- **Serialization** — every result object provides `to_dict()` and
  `to_json(indent=...)`.
- **Cross-format fixtures** — ELF, PE and Mach-O fixtures and CLI golden
  outputs run on every platform without requiring a C compiler.

## Quick start

```python
import fission

with fission.load("/bin/ls") as binary:
    info = binary.info()
    print(info.format, info.arch, info.bits, hex(info.entry_point))

    # Function inventory
    functions = binary.functions()
    names = {fn.name for fn in functions}
    target = binary.function(name="main") if "main" in names else functions[0]

    # Disassembly
    for insn in binary.disassemble(target.address, count=5):
        print(f"{insn.address:#x}: {insn.bytes_hex:<20} {insn.text}")

    # P-code IR and CFG
    ir = binary.ir(target.address)
    cfg = binary.cfg(target.address)
    print(ir.block_count, ir.op_count, cfg.edge_count)

    # Decompilation
    result = binary.decompile(target.address)
    print(result.code)
    print(result.to_json(indent=2))
```

### Loading bytes from memory

```python
import fission

data = open("sample.elf", "rb").read()
binary = fission.Binary.from_bytes(data, name="sample.elf")
print(binary.info().to_dict())
```

### Analysis options

```python
import fission

options = fission.AnalysisOptions(
    include_nonuser_functions=False,
    decompile_timeout_ms=30_000,
    output_language="c",          # "c" | "go" | "rust"
    prehir=True,
    disassembly_count=32,
    parallel_decompilation=True,
)
binary = fission.load("sample.elf", options=options)

# Change options during a session (derived caches are invalidated)
new_options = binary.options
new_options.output_language = "rust"
binary.set_options(new_options)
```

### Batch decompilation

```python
import fission

binary = fission.load("sample.elf")
results = binary.decompile_all(limit=10, parallel=True)
for result in results:
    print(result.name, len(result.code), result.fell_back)
```

### Lazy function iteration

```python
binary = fission.load("sample.elf")
for fn in binary.iter_functions():
    print(fn)
```

### Exception handling

```python
import fission
from fission.exceptions import (
    BinaryLoadError,
    FunctionNotFoundError,
    DecompilationError,
    AnalysisTimeoutError,
)

try:
    binary = fission.load("missing.bin")
except BinaryLoadError as error:
    print(error)

binary = fission.load("sample.elf")
try:
    binary.decompile("does_not_exist")
except FunctionNotFoundError:
    pass
finally:
    binary.close()
```

Session lifecycle and cache inspection:

```python
import fission

binary = fission.load(
    "sample.elf",
    options=fission.AnalysisOptions(
        max_cache_entries=128,
        max_cache_bytes=32 * 1024 * 1024,
        max_parallel_decompilations=4,
    ),
    load_options=fission.LoadOptions(no_unpack=False),
)
binary.decompile("main")
print(binary.cache_info().to_dict())
binary.clear_cache()
binary.close()
```

Exception hierarchy:

```text
FissionError
├── BinaryLoadError
├── BinaryClosedError
├── AnalysisError
│   ├── InvalidAddressError
│   ├── FunctionNotFoundError
│   ├── DisassemblyError
│   ├── IRGenerationError
│   ├── DecompilationError
│   │   └── AnalysisTimeoutError
│   └── CancelledError
├── SerializationError
├── InvalidOptionError
└── InternalError
```

## API overview

| Object/function | Description |
|---|---|
| `fission.load(path, options=None)` | Load a binary from disk |
| `fission.load_bytes(data, name=...)` | Load a binary from memory |
| `Binary` / `AnalysisSession` | Loaded binary and analysis session (same type) |
| `Binary.close()` / `clear_cache()` / `cache_info()` | Session lifecycle and cache inspection |
| `Binary.info()` | `BinaryInfo` (format, architecture, entry, image base, sections, counts) |
| `Binary.sections()` | List of `Section` objects |
| `Binary.functions()` / `iter_functions()` | List of `Function` / lazy iterator |
| `Binary.function(address=..., name=...)` | Look up a function by address or name |
| `Binary.imports()` / `exports()` | Import/export functions |
| `Binary.symbols()` | Loader/global/IAT symbols |
| `Binary.disassemble(address, count=None)` | Decode N instructions at an address |
| `Binary.disassemble_function(address)` | Disassemble a whole function |
| `Binary.ir(address)` | `FunctionIR` (p-code basic blocks/operations) |
| `Binary.cfg(address, model=None)` | `ControlFlowGraph` (`structuring`/`builder`) |
| `Binary.decompile(address=None, name=None, cancellation_token=None)` | `Decompilation` |
| `Binary.decompile_many(addresses, parallel=None, cancellation_token=None)` | Decompile a list of addresses/names |
| `Binary.decompile_all(limit=None, parallel=None, cancellation_token=None)` | Decompile all discovered functions |
| `CancellationToken` | Thread-safe cooperative cancellation token |
| `AnalysisOptions` | Runtime analysis options |
| `LoadOptions` | Load-time options (`no_unpack`) |
| `fission.engine_version()` / `engine_commit()` | Linked engine version and pinned commit |
| `fission.parse_address(value)` | Parse an `int`/`"0x..."` address |

Every method that accepts an address supports `int`, a `"0x401000"` string,
and objects with an `.address` attribute (`Function`, `Instruction`, etc.).

See [`docs/api.md`](docs/api.md) for the full API reference,
[`docs/architecture.md`](docs/architecture.md) for session, caching, worker-pool
and thread-safety design, [`docs/development.md`](docs/development.md) for the
development workflow, and [`docs/releasing.md`](docs/releasing.md) for the
TestPyPI/PyPI Trusted Publishing release process.

## Examples and benchmarks

```bash
python examples/basic_analysis.py ./sample.elf
python examples/decompile_function.py ./sample.elf main
python examples/batch_decompile.py ./sample.elf --limit 5
python examples/ir_cfg.py ./sample.elf
python examples/serialize_results.py ./sample.elf
python benchmarks/bench_sdk.py ./sample.elf --iterations 5
```

Examples live in [`examples/`](examples/) and benchmark scripts in
[`benchmarks/`](benchmarks/).

## Tests

```bash
maturin develop
pytest
```

Rust unit tests:

```bash
cargo test
```

The test suite uses checked-in ELF, PE and Mach-O fixtures (no C compiler is
required) plus CLI-generated golden outputs. It verifies loading,
disassembly, IR/CFG, decompilation, serialization, exception mapping, session
lifecycle, bounded caches, GIL release, thread safety and CLI/SDK parity.
Rust 1.95+ is required (verified by the CI MSRV job).

## Repository layout

```text
fission-python/
├── Cargo.toml
├── pyproject.toml
├── README.md
├── LICENSE
├── src/
│   ├── lib.rs          # PyO3 module registration and public functions
│   ├── analysis.rs     # IR/CFG generation and models
│   ├── decompiler.rs   # Decompilation and result models
│   ├── disassembler.rs # Instruction decoding/disassembly
│   ├── binary.rs       # Loading, sessions, concurrent caches, inventory
│   ├── engine.rs       # Single adapter layer over Fission's Rust crates
│   ├── types.rs        # Shared result types, options, serialization/address parsing
│   └── error.rs        # Rust error -> Python exception mapping, panic isolation
├── python/fission/
│   ├── __init__.py
│   ├── _native.pyi
│   ├── exceptions.py
│   └── py.typed
├── tests/
├── examples/
├── benchmarks/
├── docs/
└── .github/workflows/
```

## License

Apache-2.0. See [`LICENSE`](LICENSE).
