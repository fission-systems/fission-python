#!/usr/bin/env python3
"""Batch decompile functions, optionally sequentially or in parallel.

Usage:
    python examples/batch_decompile.py <binary> [--limit N] [--parallel|--serial]
"""

from __future__ import annotations

import argparse
import sys
import time

import fission


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("binary")
    parser.add_argument("--limit", type=int, default=5)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--parallel", dest="parallel", action="store_true", default=True)
    group.add_argument("--serial", dest="parallel", action="store_false")
    args = parser.parse_args()

    options = fission.AnalysisOptions(cache_decompilation=False)
    binary = fission.load(args.binary, options=options)
    started = time.perf_counter()
    results = binary.decompile_all(limit=args.limit, parallel=args.parallel)
    elapsed = time.perf_counter() - started

    mode = "parallel" if args.parallel else "serial"
    print(f"Decompiled {len(results)} function(s) in {elapsed:.3f}s ({mode})")
    for result in results:
        status = "fallback" if result.fell_back else "ok"
        print(
            f"  0x{result.address:x}  {result.name:<32} "
            f"{len(result.code.splitlines()):>4} lines  {status}"
        )
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except fission.FissionError as error:
        print(f"error: {error}", file=sys.stderr)
        raise SystemExit(1)
