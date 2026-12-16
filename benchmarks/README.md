# Benchmarks

`bench_sdk.py` measures:

| Benchmark | Purpose |
|---|---|
| `ffi_overhead` | Python ↔ Rust call cost (`parse_address` loop, ns/call) |
| `load_cold`, `load_warm_file` | Session creation from bytes vs a cached file path |
| `functions`, `disassemble`, `cfg` | Inventory and decode latency |
| `ir_cold`, `ir_warm`, `decompile_cold`, `decompile_warm` | Cache-on vs cache-off latency |
| `decompile_many_serial`, `decompile_many_parallel` | Batch parallelism |
| `serialize_to_dict`, `serialize_to_json` | Result conversion cost |
| `alloc_to_dict`, `alloc_to_json` | Python object/string allocation peak via `tracemalloc` |
| `thread_scaling_1..N` | Same-session uncached throughput per thread count |
| `cli_vs_sdk_*` | CLI subprocess wall time vs SDK structured call, with result match check |
| Peak RSS | Process peak resident memory before/after workload |

Usage:

```bash
python benchmarks/bench_sdk.py tests/fixtures/elf_x64_ground_truth.elf \
    --iterations 3 --limit 4 --threads 1,2,4,8
python benchmarks/bench_sdk.py tests/fixtures/elf_x64_ground_truth.elf \
    --cli /path/to/fission_cli --json > before.json
# ... change engine pin / binding ...
python benchmarks/bench_sdk.py tests/fixtures/elf_x64_ground_truth.elf \
    --cli /path/to/fission_cli --json > after.json
```

Each JSON row includes `first_sec` alongside min/median/max: the first
uncached decompile also includes lazy creation of the reusable decompiler
worker pool, so a high first value that drops to the median demonstrates pool
startup cost without per-task thread creation.

The payload also records an `environment` object (OS/platform, machine, CPU
model, CPU count, Python version/implementation, CI/GitHub run metadata) in
addition to binary hash and engine version/commit. `compare.py` prints both
environments and reports per-benchmark deltas for reference, but skips the
regression gate when CPU/OS/Python differ or environment metadata is missing,
since cross-environment latency deltas are not directly comparable. Pass
`--allow-environment-mismatch` to enforce the threshold across environments
explicitly.

Run with `maturin develop --release` so Python uses an optimized native build.
CLI comparison uses `--cli`, `FISSION_CLI`, or `fission_cli` on `PATH`; it is
reported as skipped if no CLI binary is available. Results depend on binary
size, CPU and load; record `hash`, `engine_version`, `engine_commit`, machine
and the binary path alongside outputs for reproducibility.

## History and regression comparison

Compare a baseline and current JSON result:

```bash
python benchmarks/compare.py before.json after.json --threshold 0.25
```

`compare.py` prints per-benchmark median latency deltas and thread-throughput
deltas, exits non-zero when a comparable run has a regression over the
threshold (unless `--no-fail` is passed), and includes engine version/commit in
its header. A run whose environment differs or lacks environment metadata is
reported without failing the gate unless `--allow-environment-mismatch` is
passed.
`.github/workflows/benchmark.yml` runs weekly/manually, restores the previous
history from the Actions cache, compares against it, and uploads JSON/text
artifacts; the first scheduled run establishes the baseline.
