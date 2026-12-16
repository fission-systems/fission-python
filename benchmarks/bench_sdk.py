#!/usr/bin/env python3
"""Benchmark the Fission Python SDK.

Measures FFI overhead, cold/warm analysis latency, serialization and allocation
cost, peak RSS, same-session thread scaling, and optional CLI-vs-SDK overhead.

Usage:
    python benchmarks/bench_sdk.py <binary> [--iterations N] [--limit N]
        [--threads 1,2,4] [--cli /path/to/fission_cli] [--json]
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import pathlib
import platform
import shutil
import statistics
import subprocess
import sys
import time
import tracemalloc
from typing import Any, Callable

import fission


def measure(
    name: str,
    iterations: int,
    fn: Callable[[], Any],
    result_of: Callable[[Any], Any] | None = None,
) -> dict[str, Any]:
    samples: list[float] = []
    value: Any = None
    for _ in range(iterations):
        started = time.perf_counter()
        value = fn()
        samples.append(time.perf_counter() - started)
    result = result_of(value) if result_of is not None else value
    if not isinstance(result, (int, float, str, bool, type(None))):
        result = None
    return {
        "name": name,
        "iterations": iterations,
        "first_sec": round(samples[0], 6),
        "min_sec": round(min(samples), 6),
        "median_sec": round(statistics.median(samples), 6),
        "max_sec": round(max(samples), 6),
        "result": result,
    }


def measure_ffi_calls(calls: int) -> dict[str, Any]:
    started = time.perf_counter()
    value = 0
    for index in range(calls):
        value ^= fission.parse_address(index)
    elapsed = time.perf_counter() - started
    return {
        "name": "ffi_overhead",
        "iterations": calls,
        "min_sec": None,
        "median_sec": round(elapsed, 6),
        "max_sec": None,
        "ns_per_call": round(elapsed * 1e9 / calls, 1),
        "result": value != 0,
    }


def measure_allocation(name: str, fn: Callable[[], Any]) -> dict[str, Any]:
    tracemalloc.start()
    value = fn()
    _current, peak = tracemalloc.get_traced_memory()
    tracemalloc.stop()
    return {
        "name": name,
        "iterations": 1,
        "min_sec": None,
        "median_sec": None,
        "max_sec": None,
        "peak_bytes": peak,
        "result": len(value) if hasattr(value, "__len__") else None,
    }


def peak_rss_bytes() -> int | None:
    try:
        import resource
    except ImportError:
        return None
    usage = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    if sys.platform == "darwin":
        return int(usage)
    return int(usage) * 1024


def measure_thread_scaling(
    binary: fission.Binary,
    addresses: list[int],
    thread_counts: list[int],
) -> list[dict[str, Any]]:
    if not addresses:
        return []
    rows: list[dict[str, Any]] = []
    for threads in thread_counts:
        total_tasks = max(len(addresses), threads) * 2
        tasks = [addresses[index % len(addresses)] for index in range(total_tasks)]
        limit = threads // 2
        for _ in range(limit):
            binary.decompile(tasks[0])
        started = time.perf_counter()
        with concurrent.futures.ThreadPoolExecutor(max_workers=threads) as pool:
            results = list(pool.map(binary.decompile, tasks))
        elapsed = time.perf_counter() - started
        assert all(result.code for result in results)
        rows.append(
            {
                "name": f"thread_scaling_{threads}",
                "threads": threads,
                "tasks": total_tasks,
                "elapsed_sec": round(elapsed, 6),
                "tasks_per_sec": round(total_tasks / elapsed, 2) if elapsed > 0 else None,
            }
        )
    return rows


def cpu_model() -> str:
    if sys.platform.startswith("linux"):
        try:
            for line in pathlib.Path("/proc/cpuinfo").read_text(encoding="utf-8").splitlines():
                if line.lower().startswith("model name"):
                    return line.split(":", 1)[1].strip()
        except OSError:
            pass
    if sys.platform == "darwin":
        try:
            completed = subprocess.run(
                ["sysctl", "-n", "machdep.cpu.brand_string"],
                capture_output=True,
                text=True,
                check=True,
            )
            if completed.stdout.strip():
                return completed.stdout.strip()
        except (OSError, subprocess.CalledProcessError):
            pass
    return platform.processor() or platform.machine()


def environment_info() -> dict[str, Any]:
    return {
        "os": platform.platform(),
        "machine": platform.machine(),
        "processor": platform.processor(),
        "cpu_model": cpu_model(),
        "cpu_count": os.cpu_count(),
        "python_version": platform.python_version(),
        "python_implementation": platform.python_implementation(),
        "ci": os.environ.get("CI", "false"),
        "github_sha": os.environ.get("GITHUB_SHA"),
        "github_run_id": os.environ.get("GITHUB_RUN_ID"),
        "runner_os": os.environ.get("RUNNER_OS"),
        "runner_arch": os.environ.get("RUNNER_ARCH"),
    }


def find_cli(explicit: str | None) -> str | None:
    if explicit:
        return explicit
    env = os.environ.get("FISSION_CLI")
    if env:
        return env
    return shutil.which("fission_cli")


def measure_cli_vs_sdk(
    cli: str,
    binary_path: pathlib.Path,
    sdk_binary: fission.Binary,
    iterations: int,
) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    info = sdk_binary.info()
    commands = {
        "info": [cli, "info", str(binary_path), "--json"],
        "list": [cli, "list", str(binary_path), "--json"],
    }
    sdk_functions = {
        "info": lambda: sdk_binary.info().to_dict(),
        "list": lambda: [fn.to_dict() for fn in sdk_binary.functions()],
    }
    for name, command in commands.items():
        samples: list[float] = []
        cli_payload: Any = None
        for _ in range(iterations):
            started = time.perf_counter()
            completed = subprocess.run(command, capture_output=True, text=True, check=True)
            samples.append(time.perf_counter() - started)
            cli_payload = json.loads(completed.stdout)
        sdk_row = measure(f"sdk_{name}_for_cli_compare", iterations, sdk_functions[name])
        if name == "info":
            match = (
                cli_payload.get("format") == info.format
                and cli_payload.get("arch") == info.arch
                and cli_payload.get("bits") == info.bits
                and cli_payload.get("entry") == info.entry
                and cli_payload.get("functions") == info.function_count
            )
        else:
            sdk_names = [fn.name for fn in sdk_binary.functions()]
            cli_names = [row["name"] for row in cli_payload]
            match = sdk_names == cli_names
        rows.append(
            {
                "name": f"cli_vs_sdk_{name}",
                "cli_median_sec": round(statistics.median(samples), 6),
                "sdk_median_sec": sdk_row["median_sec"],
                "overhead_ratio": round(sdk_row["median_sec"] / statistics.median(samples), 3)
                if statistics.median(samples) > 0
                else None,
                "match": match,
            }
        )
    return rows


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=pathlib.Path)
    parser.add_argument("--iterations", type=int, default=3)
    parser.add_argument("--limit", type=int, default=4)
    parser.add_argument("--threads", default="1,2,4,8")
    parser.add_argument("--cli", help="path to fission_cli for CLI/SDK comparison")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()

    binary_path = args.binary.resolve()
    raw = binary_path.read_bytes()
    thread_counts = [int(value) for value in args.threads.split(",") if value.strip()]
    thread_counts = [value for value in thread_counts if value > 0]

    rss_before = peak_rss_bytes()
    loaded = fission.load(binary_path)
    functions = loaded.functions()
    if not functions:
        print("No functions discovered.", file=sys.stderr)
        return 1
    target = functions[0].address
    addresses = [fn.address for fn in functions[: max(args.limit, 1)]]

    cold_options = fission.AnalysisOptions(
        cache_ir=False,
        cache_facts=False,
        cache_decompilation=False,
        parallel_decompilation=True,
    )
    cold = fission.load(binary_path, options=cold_options)

    rows: list[dict[str, Any]] = []
    rows.append(measure_ffi_calls(max(1000, args.iterations * 2000)))
    rows.append(
        measure(
            "load_cold",
            args.iterations,
            lambda: fission.Binary.from_bytes(raw, "bench.bin").info().function_count,
        )
    )
    rows.append(
        measure(
            "load_warm_file",
            args.iterations,
            lambda: fission.load(binary_path).info().function_count,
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
    rows.append(
        measure(
            "ir_cold",
            args.iterations,
            lambda: cold.ir(target).op_count,
        )
    )
    rows.append(
        measure(
            "ir_warm",
            args.iterations,
            lambda: loaded.ir(target).op_count,
        )
    )
    rows.append(
        measure(
            "cfg",
            args.iterations,
            lambda: loaded.cfg(target).edge_count,
        )
    )
    rows.append(
        measure(
            "decompile_cold",
            args.iterations,
            lambda: len(cold.decompile(target).code),
        )
    )
    rows.append(
        measure(
            "decompile_warm",
            args.iterations,
            lambda: len(loaded.decompile(target).code),
        )
    )
    rows.append(
        measure(
            "decompile_many_serial",
            args.iterations,
            lambda: len(cold.decompile_many(addresses, parallel=False)),
        )
    )
    rows.append(
        measure(
            "decompile_many_parallel",
            args.iterations,
            lambda: len(cold.decompile_many(addresses, parallel=True)),
        )
    )

    result = loaded.decompile(target)
    rows.append(measure("serialize_to_dict", args.iterations, result.to_dict))
    rows.append(
        measure("serialize_to_json", args.iterations, lambda: len(result.to_json(indent=2)))
    )
    rows.append(measure_allocation("alloc_to_dict", result.to_dict))
    rows.append(measure_allocation("alloc_to_json", result.to_json))

    scaling = measure_thread_scaling(cold, addresses, thread_counts)
    cli_path = find_cli(args.cli)
    cli_rows = (
        measure_cli_vs_sdk(cli_path, binary_path, loaded, args.iterations) if cli_path else []
    )
    rss_after = peak_rss_bytes()
    rss_summary = {
        "peak_rss_before_mb": round(rss_before / (1024 * 1024), 2) if rss_before else None,
        "peak_rss_after_mb": round(rss_after / (1024 * 1024), 2) if rss_after else None,
        "peak_rss_delta_mb": round((rss_after - rss_before) / (1024 * 1024), 2)
        if rss_before and rss_after
        else None,
    }

    payload = {
        "binary": str(binary_path),
        "hash": loaded.info().hash,
        "size": loaded.info().size,
        "format": loaded.info().format,
        "arch": loaded.info().arch,
        "engine_version": loaded.info().engine_version,
        "engine_commit": loaded.info().engine_commit,
        "environment": environment_info(),
        "rows": rows,
        "thread_scaling": scaling,
        "cli_vs_sdk": cli_rows,
        "memory": rss_summary,
    }

    if args.json:
        print(json.dumps(payload, indent=2))
        return 0

    print(f"binary: {binary_path} ({loaded.info().format} {loaded.info().arch})")
    print(f"{'benchmark':<26} {'median_s':>10} {'min_s':>10} {'max_s':>10} {'result':>14}")
    for row in rows:
        if row.get("ns_per_call") is not None:
            print(
                f"{row['name']:<26} {'-':>10} {'-':>10} {'-':>10} "
                f"{str(row['ns_per_call']) + ' ns/call':>14}"
            )
        elif row.get("peak_bytes") is not None:
            print(
                f"{row['name']:<26} {'-':>10} {'-':>10} {'-':>10} "
                f"{str(row['peak_bytes']) + ' B':>14}"
            )
        else:
            print(
                f"{row['name']:<26} {row['median_sec']:>10.5f} {row['min_sec']:>10.5f} "
                f"{row['max_sec']:>10.5f} {row.get('result')!s:>14}"
            )
    if scaling:
        print("\nThread scaling (same session, uncached):")
        for row in scaling:
            print(
                f"  threads={row['threads']:<2} tasks={row['tasks']:<3} "
                f"elapsed={row['elapsed_sec']:.4f}s throughput={row['tasks_per_sec']}/s"
            )
    if cli_rows:
        print("\nCLI vs SDK:")
        for row in cli_rows:
            print(
                f"  {row['name']}: cli={row['cli_median_sec']:.4f}s "
                f"sdk={row['sdk_median_sec']:.4f}s ratio={row['overhead_ratio']} "
                f"match={row['match']}"
            )
    elif cli_path is None:
        print("\nCLI vs SDK: skipped (fission_cli not found; pass --cli)")
    if rss_after:
        print(
            f"\nPeak RSS: {rss_summary['peak_rss_after_mb']} MiB "
            f"(delta {rss_summary['peak_rss_delta_mb']} MiB)"
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
