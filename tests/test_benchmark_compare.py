from __future__ import annotations

import json
import pathlib
import subprocess
import sys
from typing import Any

ROOT = pathlib.Path(__file__).resolve().parents[1]
COMPARE_SCRIPT = ROOT / "benchmarks" / "compare.py"


def _payload(environment: dict[str, Any] | None, median_sec: float) -> dict[str, Any]:
    payload: dict[str, Any] = {
        "binary": "sample.elf",
        "hash": "abc",
        "engine_version": "1.2.0",
        "engine_commit": "0" * 40,
        "rows": [
            {
                "name": "decompile_cold",
                "median_sec": median_sec,
            }
        ],
        "thread_scaling": [],
    }
    if environment is not None:
        payload["environment"] = environment
    return payload


def _run_compare(
    tmp_path: pathlib.Path,
    baseline: dict[str, Any],
    current: dict[str, Any],
    *extra_args: str,
) -> subprocess.CompletedProcess[str]:
    baseline_path = tmp_path / "baseline.json"
    current_path = tmp_path / "current.json"
    baseline_path.write_text(json.dumps(baseline), encoding="utf-8")
    current_path.write_text(json.dumps(current), encoding="utf-8")
    return subprocess.run(
        [
            sys.executable,
            str(COMPARE_SCRIPT),
            str(baseline_path),
            str(current_path),
            *extra_args,
        ],
        capture_output=True,
        text=True,
        check=False,
    )


ENVIRONMENT = {
    "os": "Linux-test",
    "machine": "x86_64",
    "cpu_model": "Test CPU",
    "cpu_count": 4,
    "python_version": "3.12.0",
    "python_implementation": "CPython",
}


def test_benchmark_compare_fails_on_regression_in_same_environment(
    tmp_path: pathlib.Path,
) -> None:
    completed = _run_compare(
        tmp_path,
        _payload(ENVIRONMENT, 1.0),
        _payload(ENVIRONMENT, 2.0),
    )
    assert completed.returncode == 1
    assert "REGRESSION" in completed.stdout


def test_benchmark_compare_skips_gate_when_environment_differs(
    tmp_path: pathlib.Path,
) -> None:
    other_environment = {**ENVIRONMENT, "cpu_model": "Other CPU"}
    completed = _run_compare(
        tmp_path,
        _payload(ENVIRONMENT, 1.0),
        _payload(other_environment, 2.0),
    )
    assert completed.returncode == 0
    assert "not comparable" in completed.stdout
    assert "Regression gate skipped" in completed.stdout

    forced = _run_compare(
        tmp_path,
        _payload(ENVIRONMENT, 1.0),
        _payload(other_environment, 2.0),
        "--allow-environment-mismatch",
    )
    assert forced.returncode == 1
    assert "REGRESSION" in forced.stdout


def test_benchmark_compare_skips_gate_without_environment_metadata(
    tmp_path: pathlib.Path,
) -> None:
    completed = _run_compare(
        tmp_path,
        _payload(None, 1.0),
        _payload(ENVIRONMENT, 2.0),
    )
    assert completed.returncode == 0
    assert "missing environment metadata" in completed.stdout
