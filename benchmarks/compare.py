#!/usr/bin/env python3
"""Compare two bench_sdk.py JSON outputs and report regressions."""

from __future__ import annotations

import argparse
import json
import pathlib
from typing import Any


def _rows(payload: dict[str, Any]) -> dict[str, dict[str, Any]]:
    return {row["name"]: row for row in payload.get("rows", [])}


def _thread_rows(payload: dict[str, Any]) -> dict[str, dict[str, Any]]:
    return {row["name"]: row for row in payload.get("thread_scaling", [])}


_ENVIRONMENT_KEYS = (
    "os",
    "machine",
    "cpu_model",
    "cpu_count",
    "python_version",
    "python_implementation",
)


def _environment_compatible(
    base_env: dict[str, Any], current_env: dict[str, Any]
) -> tuple[bool, list[str]]:
    if not base_env or not current_env:
        return False, ["missing environment metadata"]
    changed = [key for key in _ENVIRONMENT_KEYS if base_env.get(key) != current_env.get(key)]
    return not changed, changed


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("baseline", type=pathlib.Path)
    parser.add_argument("current", type=pathlib.Path)
    parser.add_argument("--threshold", type=float, default=0.25)
    parser.add_argument("--no-fail", action="store_true")
    parser.add_argument(
        "--allow-environment-mismatch",
        action="store_true",
        help="enforce the regression threshold even when execution environments differ",
    )
    args = parser.parse_args()

    baseline = json.loads(args.baseline.read_text(encoding="utf-8"))
    current = json.loads(args.current.read_text(encoding="utf-8"))
    print(f"baseline: {baseline.get('binary')} @ {baseline.get('hash')}")
    print(f"current:  {current.get('binary')} @ {current.get('hash')}")
    print(
        f"engine:   {baseline.get('engine_version')} {baseline.get('engine_commit')} -> "
        f"{current.get('engine_version')} {current.get('engine_commit')}"
    )
    base_env = baseline.get("environment") or {}
    current_env = current.get("environment") or {}
    if base_env or current_env:
        print(
            "env baseline: "
            f"{base_env.get('os')} | {base_env.get('cpu_model')} | "
            f"{base_env.get('cpu_count')} cpus | Python {base_env.get('python_version')}"
        )
        print(
            "env current:  "
            f"{current_env.get('os')} | {current_env.get('cpu_model')} | "
            f"{current_env.get('cpu_count')} cpus | Python {current_env.get('python_version')}"
        )
    compatible, differences = _environment_compatible(base_env, current_env)
    if not compatible:
        print(f"warning: environments are not comparable: {', '.join(differences)}")
    comparable = compatible or args.allow_environment_mismatch
    regressions: list[str] = []
    base_rows = _rows(baseline)
    for name, row in _rows(current).items():
        base = base_rows.get(name)
        if not base or row.get("median_sec") is None or base.get("median_sec") is None:
            continue
        before = base["median_sec"]
        after = row["median_sec"]
        if before <= 0:
            continue
        delta = (after - before) / before
        if not comparable:
            marker = "not comparable"
        else:
            marker = "REGRESSION" if delta > args.threshold else "ok"
        print(f"{name:<28} {before:>10.5f}s -> {after:>10.5f}s ({delta * 100:+6.1f}%) {marker}")
        if comparable and delta > args.threshold:
            regressions.append(name)

    base_threads = _thread_rows(baseline)
    for name, row in _thread_rows(current).items():
        base = base_threads.get(name)
        if not base or not base.get("tasks_per_sec") or not row.get("tasks_per_sec"):
            continue
        before = base["tasks_per_sec"]
        after = row["tasks_per_sec"]
        delta = (after - before) / before
        if not comparable:
            marker = "not comparable"
        else:
            marker = "REGRESSION" if delta < -args.threshold else "ok"
        print(f"{name:<28} {before:>10.2f}/s -> {after:>10.2f}/s ({delta * 100:+6.1f}%) {marker}")
        if comparable and delta < -args.threshold:
            regressions.append(name)

    if not comparable:
        print(
            "\nRegression gate skipped because execution environments differ or lack "
            "metadata; pass --allow-environment-mismatch to enforce it."
        )
        return 0
    if regressions:
        print(f"\n{len(regressions)} regression(s) over threshold {args.threshold:.0%}:")
        for name in regressions:
            print(f"  - {name}")
        return 0 if args.no_fail else 1
    print(f"\nNo regressions over threshold {args.threshold:.0%}.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
