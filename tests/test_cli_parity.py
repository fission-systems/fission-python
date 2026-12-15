"""CLI/SDK parity against checked-in outputs from Fission CLI 1.2.0."""

from __future__ import annotations

import json
from typing import Any

import pytest

import fission
from conftest import EXPECTED_DIR, FIXTURES, TARGET_ADDRESSES


def _load_expected(fixture: str, kind: str) -> Any:
    path = EXPECTED_DIR / f"{FIXTURES[fixture].name}.{kind}.json"
    return json.loads(path.read_text(encoding="utf-8"))


@pytest.mark.parametrize("fixture", sorted(FIXTURES))
def test_info_matches_cli(fixture: str) -> None:
    expected = _load_expected(fixture, "info")
    binary = fission.load(FIXTURES[fixture])
    info = binary.info()
    assert info.format == expected["format"]
    assert info.arch == expected["arch"]
    assert info.bits == expected["bits"]
    assert info.entry == expected["entry"]
    assert info.image_base_hex == expected["image_base"]
    assert info.section_count == expected["sections"]
    assert info.function_count == expected["functions"]
    assert info.import_count == expected["imports"]
    assert info.export_count == expected["exports"]


@pytest.mark.parametrize("fixture", sorted(FIXTURES))
def test_function_list_matches_cli(fixture: str) -> None:
    expected = _load_expected(fixture, "list")
    binary = fission.load(FIXTURES[fixture])
    actual = binary.functions()
    assert len(actual) == len(expected)
    for cli_row, sdk_row in zip(expected, actual):
        assert sdk_row.address_hex == cli_row["address"]
        assert sdk_row.name == cli_row["name"]
        assert sdk_row.is_generic_name == cli_row["name_is_generic"]
        assert sdk_row.size == cli_row["size"]
        assert sdk_row.is_import == cli_row["is_import"]
        assert sdk_row.is_export == cli_row["is_export"]
        assert sdk_row.origin == cli_row["origin"]
        assert sdk_row.kind == cli_row["kind"]
        assert sdk_row.source_section == cli_row["source_section"]
        assert sdk_row.external_library == cli_row["external_library"]
        assert sdk_row.is_thunk == cli_row["is_thunk_like"]
        cli_target = cli_row["thunk_target"]
        assert (None if sdk_row.thunk_target is None else f"0x{sdk_row.thunk_target:x}") == cli_target


@pytest.mark.parametrize("fixture", sorted(FIXTURES))
def test_disassembly_matches_cli(fixture: str) -> None:
    expected = _load_expected(fixture, "disasm")
    binary = fission.load(FIXTURES[fixture])
    actual = binary.disassemble(TARGET_ADDRESSES[fixture], count=5)
    assert len(actual) == len(expected)
    for cli_row, sdk_row in zip(expected, actual):
        assert sdk_row.address_hex == cli_row["address"]
        assert sdk_row.bytes_hex == cli_row["bytes"]
        assert sdk_row.text == cli_row["instruction"]


@pytest.mark.parametrize("fixture", sorted(FIXTURES))
def test_decompilation_matches_cli(fixture: str) -> None:
    expected = _load_expected(fixture, "decomp")[0]
    binary = fission.load(FIXTURES[fixture])
    actual = binary.decompile(TARGET_ADDRESSES[fixture])
    data = actual.to_dict()

    assert data["address_hex"] == expected["address"]
    assert data["name"] == expected["name"]
    assert data["size"] == expected["size"]
    assert data["code"] == expected["code"]
    assert data["engine_used"] == expected["engine_used"]
    assert data["fell_back"] == expected["fell_back"]
    assert data["fallback_reason"] == expected["fallback_reason"]
    assert data["declared_callees"] == expected["declared_callees"]
    assert data["frame"] == expected["frame"]
    assert data["line_mappings"] == expected["line_mappings"]
    assert [v["name"] for v in data["variables"]] == [
        v["name"] for v in expected["variables"]
    ]
    assert [g["name"] for g in data["globals"]] == [
        g["name"] for g in expected["globals"]
    ]
