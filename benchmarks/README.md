# Benchmarks

`bench_sdk.py` measures load, function inventory, disassembly, IR/CFG,
cached/uncached decompilation, and serial/parallel batch decompilation.

```bash
python benchmarks/bench_sdk.py ./sample.elf --iterations 5 --limit 4
python benchmarks/bench_sdk.py ./sample.elf --iterations 3 --json > before.json
# ... change engine pin / binding ...
python benchmarks/bench_sdk.py ./sample.elf --iterations 3 --json > after.json
```

The script should be run with `maturin develop --release` so Python always uses
an optimized native build. Compare `decompile_all_serial` and
`decompile_all_parallel` medians to catch regressions in sequential or parallel
analysis paths. Results depend on binary size and CPU; record the binary hash
(`BinaryInfo.hash`) alongside benchmark output for reproducibility.
