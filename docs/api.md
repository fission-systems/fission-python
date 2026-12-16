# Python API Reference

All public types are importable from the `fission` package. Every result
object provides `to_dict()` and `to_json(indent: int | None = None)`.

## Loading

### `fission.load(path, options=None, load_options=None) -> Binary`

Read `path` and create an analysis session. Packed binaries that can be
unpacked statically (for example UPX) are analysed using the unpacked image,
matching the CLI; set `LoadOptions(no_unpack=True)` to disable this. Missing
or damaged SLEIGH/Ghidra resources raise `BinaryLoadError`.

### `fission.load_bytes(data, name="memory.bin", options=None, load_options=None) -> Binary`

Create a session from `bytes`, `bytearray`, or `memoryview`.

### `Binary.from_file(path, options=None, load_options=None)` / `Binary.from_bytes(data, name=..., options=None, load_options=None)`

Equivalent static constructors.

### `LoadOptions`

Load-time settings that cannot be changed after a session exists:

```python
LoadOptions(no_unpack=False)
```

`no_unpack` disables static unpacking of packed images. The options used to
open a session are available through `Binary.load_options` read-only metadata.
Runtime settings live on `AnalysisOptions`.

### `AnalysisSession`

Alias of `Binary`. A `Binary` object is the loaded binary, its options and its
caches — the analysis session. Handles can be shared across threads.

## `Binary`

| Method/property | Return | Description |
|---|---|---|
| `path` | `str` | Load name/path |
| `size` | `int` | Original input size |
| `format` | `str` | `ELF`, `PE`, `Mach-O`, etc. |
| `arch` | `str` | `x86_64`, `x86`, `arm64`, `arm`, etc. |
| `entry_point` | `int` | Entry-point VA |
| `image_base` | `int` | Image base |
| `options` | `AnalysisOptions` | Copy of current options (replace with `set_options`) |
| `set_options(options)` | | Replace options and clear derived caches |
| `is_closed` | `bool` | Whether `close()` or context exit closed the session |
| `load_options` | `LoadOptions` | Load-time options used for this session |
| `clear_cache()` | | Drop derived caches, keep the session open |
| `close()` | | Release caches/metadata/binary reference and reject new work |
| `cache_info()` | `CacheInfo` | Cache counts, hit/miss stats, limits and release state |
| `info()` | `BinaryInfo` | Binary/architecture metadata |
| `sections()` | `list[Section]` | Sections |
| `functions()` | `list[Function]` | Functions in address order |
| `iter_functions()` | `FunctionIterator` | Lazy function iterator |
| `function(address=None, name=None)` | `Function` | Look up by address or exact name |
| `function_at(address)` | `Function \| None` | Function containing address |
| `function_at_exact(address)` | `Function \| None` | Function starting at address |
| `imports()` / `exports()` | `list[Function]` | Imported/exported functions |
| `symbols()` | `list[Symbol]` | Loader/global/IAT symbols |
| `disassemble(address, count=None)` | `list[Instruction]` | Decode `count` instructions |
| `disassemble_function(address)` | `list[Instruction]` | Disassemble a whole function |
| `decompile(address=None, name=None, cancellation_token=None)` | `Decompilation` | Decompile one function |
| `decompile_many(addresses, parallel=None, cancellation_token=None)` | `list[Decompilation]` | Order-preserving batch decompile |
| `decompile_all(limit=None, parallel=None, cancellation_token=None)` | `list[Decompilation]` | Decompile discovered functions |
| `ir(address)` | `FunctionIR` | P-code IR |
| `cfg(address, model=None)` | `ControlFlowGraph` | CFG (`structuring` default, `builder` supported) |

Every address argument accepts `int`, a `"0x..."` hex string, a decimal string,
or an object with `.address`. `decompile` on an address inside a mapped
section but not starting a known function renders a synthetic `sub_<addr>`
function like the CLI. Unmapped addresses raise `InvalidAddressError`.

`Binary` is a context manager. `__exit__` calls `close()`.

### Close / in-flight operation policy

- `close()` marks the session closed immediately, clears all derived caches
  and cached metadata, and drops the session's reference to `LoadedBinary`.
  Once no in-flight operation holds a temporary binary snapshot, the binary
  memory is released; Python handles to a closed session retain only small
  path/size/load-option metadata.
- New operations on any Python handle to a closed session raise
  `BinaryClosedError`.
- An operation that already captured its `(binary, generation, options)`
  snapshot when `close()` was called is allowed to finish normally. Its result
  is valid but is not inserted into caches, because closing bumps the cache
  generation.
- `close()` does not cancel running work; it is safe to call repeatedly.
- `cache_info()` and `load_options` remain inspectable after close;
  `cache_info().binary_released` reports whether the session dropped its
  `LoadedBinary` reference.

## `CacheInfo`

`closed`, `binary_released`, `functions_cached`, `facts_cached`, `ir_entries`,
`ir_bytes`, `ir_hits`, `ir_misses`, `decompilation_entries`,
`decompilation_bytes`, `decompilation_hits`, `decompilation_misses`,
`estimated_bytes`, `max_entries`, `max_bytes`, `option_generation`,
`active_decompilations`, `peak_active_decompilations`. Provides `to_dict()`
and `to_json(indent=None)`.

`option_generation` increments atomically with every `set_options`,
`clear_cache`, and `close`. `active_decompilations` is the number of
decompilation jobs currently executing on the session (including concurrent
Python calls); `peak_active_decompilations` is the highest simultaneous count
observed in the session.

## `CancellationToken`

A thread-safe cooperative cancellation token that can be shared between Python
threads and passed to `decompile()`, `decompile_many()`, or `decompile_all()`:

```python
import threading
import fission

token = fission.CancellationToken()
binary = fission.load("sample.elf")

def cancel_later() -> None:
    token.cancel()

threading.Thread(target=cancel_later).start()
result = binary.decompile(address, cancellation_token=token)
```

- `cancel()` requests cancellation; it is idempotent and may be called from
  another Python thread while analysis is running with the GIL released.
- `is_cancelled()` returns whether cancellation has been requested.
- Cancellation reaches Fission's Rust decompilation stages through the linked
  cancellation scope; a cancelled operation raises `CancelledError`.
- A pre-cancelled token raises `CancelledError` before consulting or populating
  caches. Cancelled results are never inserted into the decompilation cache.
- Batch cancellation policy: pending batch results are validated together
  before cache insertion. If cancellation or any decompilation error occurs,
  the call raises and caches none of the newly computed batch results; entries
  cached by earlier successful calls remain available.
- Cancellation and timeout are distinct: cancellation raises `CancelledError`
  (`AnalysisError` subclass), while `decompile_timeout_ms` raises
  `AnalysisTimeoutError` (`DecompilationError` subclass).
- Cancellation does not close the session; the same `Binary` remains usable
  for subsequent operations. `close()` remains independent and does not cancel
  in-flight work.

## `AnalysisOptions`

```python
AnalysisOptions(
    include_nonuser_functions=False,
    decompile_timeout_ms=None,      # None/0 = no watchdog
    output_language="c",            # "c" | "go" | "rust"
    prehir=False,
    max_function_size=None,
    max_instructions=None,
    disassembly_count=16,
    parallel_decompilation=True,
    cache_ir=True,
    cache_facts=True,
    cache_decompilation=True,
    timeout_ms=None,                # alias for decompile_timeout_ms
    language=None,                  # alias for output_language
    max_cache_entries=256,          # None = unlimited entries
    max_cache_bytes=67_108_864,     # approximate combined byte budget; None = unlimited
    max_parallel_decompilations=None,  # None = dedicated pool size
)
```

- `max_parallel_decompilations` caps concurrent decompilation jobs across the
  whole session: individual `decompile()` calls from multiple Python threads,
  `decompile_many()`, and `decompile_all()` all share the session gate. It does
  not limit `ir()`, `cfg()`, or disassembly calls. `None` uses the dedicated
  worker pool size (available CPU parallelism or
  `FISSION_RUST_DECOMP_WORKERS`).
  - Limit-change policy: `set_options()` updates the gate limit together with
    the config generation. New permit acquisitions use the new limit
    immediately; permits already held are allowed to finish (so lowering the
    limit can leave `active_decompilations` above it briefly until in-flight
    jobs complete). A job carrying an older snapshot never changes the gate
    limit.

- `timeout_ms` aliases `decompile_timeout_ms` and `language` aliases
  `output_language`, both in the constructor and as properties.
- `max_cache_entries` bounds each derived-result cache; `max_cache_bytes`
  bounds the approximate combined estimated size of IR and decompilation
  caches. Oldest entries are evicted first.
- `validate_py()` raises `InvalidOptionError` for invalid values.
- Use `Binary.set_options()` to update options on a loaded session; this
  increments the session generation and clears caches so concurrent in-flight
  results cannot populate a stale cache.
- Each operation captures one `(binary, generation, options)` snapshot at
  start. Runtime options and their generation are stored in one locked config
  record, so an operation can never observe new options with an old generation
  or old options with a new generation. Its result reflects exactly that
  snapshot; if options change while it runs, its result is returned but not
  cached. Cache lookups for function inventory, facts, IR, and decompilation
  are keyed by the captured generation as well as the address/selector, so an
  older snapshot cannot read an entry produced for a newer generation.

## Result models

### `BinaryInfo`

`path`, `format`, `arch`, `processor`, `bits`, `endian`, `variant`, `abi`,
`entry_point`, `image_base`, `entry`, `entry_hex`, `image_base_hex`,
`section_count`, `function_count`, `import_count`, `export_count`, `hash`,
`size`, `language`, `compiler`, `unpacked_from`, `engine_version`,
`engine_commit`, `is_64bit`, `sections()`.

## Engine identity

- `fission.engine_version() -> str` / `fission.ENGINE_VERSION` /
  `fission.__engine_version__`: linked Fission Rust engine version.
- `fission.engine_commit() -> str` / `fission.ENGINE_COMMIT` /
  `fission.__engine_commit__`: full 40-character commit pinned in `Cargo.toml`
  and `Cargo.lock`, for reproducible research records.
- `BinaryInfo.engine_version` and `BinaryInfo.engine_commit` carry the same
  identity in serialized analysis metadata.

### `Section`

`name`, `virtual_address`, `virtual_size`, `file_offset`, `file_size`,
`is_executable`, `is_readable`, `is_writable`, `address`, `size`,
`end_address`, `permissions`, `contains(address)`.

### `Function`

`address`, `address_hex`, `name`, `size`, `end_address`, `is_import`,
`is_export`, `is_thunk`, `is_generic_name`, `origin`, `kind`,
`source_section`, `external_library`, `thunk_target`, `isa_mode`,
`contains(address)`.

### `Symbol`

`address`, `address_hex`, `name`, `kind`, `origin`.

`kind` values: `code_label`, `data`, `export_forwarder`, `function_alias`,
`import`, `global`.

### `Instruction`

`address`, `address_hex`, `bytes_hex`, `bytes` (raw `bytes`), `raw_bytes`,
`text`, `size`, `target_address`, `refers_to`, `source`.

### `FunctionIR`

`function_address`, `address`, `address_hex`, `name`, `blocks`, `block_count`,
`op_count`.

- `BasicBlock`: `index`, `start_address`, `start_address_hex`, `successors`,
  `ops`.
- `PcodeOp`: `seq_num`, `opcode`, `address`, `address_hex`, `asm_mnemonic`,
  `output`, `inputs`.
- `Varnode`: `space_id`, `offset`, `size`, `is_constant`, `constant_value`.

### `ControlFlowGraph`

`function_address`, `address`, `address_hex`, `model`, `block_starts`, `edges`,
`exit_blocks`, `block_count`, `edge_count`, `successors(block)`,
`predecessors(block)`.

- `CFGEdge`: `source`, `target`, `from_address`, `to_address`.

### `Decompilation`

`address`, `address_hex`, `name`, `size`, `code`, `code_prehir`, `engine_used`,
`fell_back`, `fallback_reason`, `code_language`, `variables`, `line_mappings`,
`globals`, `frame`, `declared_callees`, `preview_build_stats`,
`preview_hint_stats`. `str(result)` returns `code`.

- `Variable`: `name`, `type_name`, `stack_offset`, `size`, `kind`,
  `arg_index`, `addresses`.
- `LineMapping`: `line_number`, `addresses`, `defined_variables`.
- `Global`: `name`, `type_name`, `address`, `address_hex`.
- `FrameSlot`: `name`, `cfa_offset`.

## Serialization

```python
result.to_dict()            # Python dict/list/primitive objects
result.to_json()            # compact JSON
result.to_json(indent=2)    # pretty JSON
```

`to_dict()` returns fresh Python objects; `to_json()` returns UTF-8 JSON text.
Serialization failures raise `SerializationError`.

## Exceptions

The exception classes in `fission.exceptions` are created by the Rust `_native`
module, so Python and Rust share the exact same classes.

| Exception | Condition |
|---|---|
| `BinaryLoadError` | File read, format parsing, or resource check failed |
| `BinaryClosedError` | Operation attempted after `close()`/context exit |
| `InvalidAddressError` | Address parse failure or unmapped address |
| `FunctionNotFoundError` | Function/name lookup failed or ambiguous |
| `DisassemblyError` | Instruction decoding failed |
| `IRGenerationError` | P-code lifting failed |
| `DecompilationError` | Decompilation failed |
| `AnalysisTimeoutError` | Decompilation timeout (subclass of `DecompilationError`) |
| `CancelledError` | Analysis cancelled |
| `InvalidOptionError` | Option/argument validation failed |
| `SerializationError` | JSON serialization failed |
| `InternalError` | Internal error such as a caught Rust panic |
