#!/usr/bin/env python3
"""Micro-benchmark for load/functions/disasm/IR/CFG/decompile throughput.

Usage:
    python benchmarks/bench_sdk.py <binary> [--iterations N] [--limit N] [--json]
"""

from __future__ import annotations

import argparse
import json
import statistics
import sys
import time
from typing import Callable

import fission


def measure(label: str, iterations: int, fn: Callable[[], object]) -> dict[str, object]:
    samples = []
    value = None
    for _ in range(iterations):
        started = time.perf_counter()
        value = fn()
        samples.append(time.perf_counter() - started)
    return {
        "name": label,
        "iterations": iterations,
        "min_sec": round(min(samples), 6),
        "median_sec": round(statistics.median(samples), 6),
        "max_sec": round(max(samples), 6),
        "result": value if isinstance(value, (int, str)) else None,
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("binary")
    parser.add_argument("--iterations", type=int, default=3)
    parser.add_argument("--limit", type=int, default=3)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()

    loaded = fission.load(args.binary)
    functions = loaded.functions()
    if not functions:
        print("No functions discovered.", file=sys.stderr)
        return 1
    target = functions[0].address

    options = fission.AnalysisOptions(cache_ir=False, cache_facts=False, cache_decompilation=False)
    uncached = fission.load(args.binary, options=options)

    rows = []
    rows.append(
        measure(
            "load",
            args.iterations,
            lambda: fission.load(args.binary).info().function_count,
        )
    )
    rows.append(measure("functions", args.iterations, lambda: len(loaded.functions())))
    rows.append(
        measure(
            "disassemble",
            args.iterations,
            lambda: len(loaded.disassemble(target, count=64)),
        )
    )
    rows.append(measure("ir", args.iterations, lambda: loaded.ir(target).op_count))
    rows.append(measure("cfg", args.iterations, lambda: loaded.cfg(target).edge_count))
    rows.append(
        measure(
            "decompile_cached",
            args.iterations,
            lambda: len(loaded.decompile(target).code),
        )
    )
    rows.append(
        measure(
            "decompile_uncached",
            args.iterations,
            lambda: len(uncached.decompile(target).code),
        )
    )
    rows.append(
        measure(
            "decompile_all_serial",
            args.iterations,
            lambda: len(uncached.decompile_many(functions[: args.limit], parallel=False)),
        )
    )
    rows.append(
        measure(
            "decompile_all_parallel",
            args.iterations,
            lambda: len(uncached.decompile_many(functions[: args.limit], parallel=True)),
        )
    )

    if args.json:
        print(json.dumps(rows, indent=2))
    else:
        print(f"{'benchmark':<26} {'iterations':>10} {'min':>10} {'median':>10} {'max':>10}")
        for row in rows:
            print(
                f"{row['name']:<26} {row['iterations']:>10} "
                f"{row['min_sec']:>10.4f} {row['median_sec']:>10.4f} {row['max_sec']:>10.4f}"
            )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
