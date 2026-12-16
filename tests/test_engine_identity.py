"""Engine identity/reproducibility metadata checks."""

from __future__ import annotations

import pathlib
import re

import fission


def test_engine_commit_and_version_api() -> None:
    assert fission.ENGINE_COMMIT == fission.__engine_commit__
    assert fission.engine_commit() == fission.ENGINE_COMMIT
    assert re.fullmatch(r"[0-9a-f]{40}", fission.engine_commit())
    assert fission.ENGINE_VERSION == fission.engine_version()
    assert fission.__engine_version__ == fission.ENGINE_VERSION


def test_engine_commit_matches_cargo_pin() -> None:
    cargo = pathlib.Path(__file__).resolve().parents[1] / "Cargo.toml"
    text = cargo.read_text(encoding="utf-8")
    revisions = set(re.findall(r'rev\s*=\s*"([0-9a-f]{40})"', text))
    assert revisions == {fission.engine_commit()}


def test_binary_info_carries_engine_identity(sample_binary: pathlib.Path) -> None:
    binary = fission.load(sample_binary)
    info = binary.info()
    assert info.engine_version == fission.engine_version()
    assert info.engine_commit == fission.engine_commit()
    assert info.to_dict()["engine_commit"] == fission.engine_commit()
