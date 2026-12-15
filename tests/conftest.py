from __future__ import annotations

import pathlib

import pytest

FIXTURE_DIR = pathlib.Path(__file__).parent / "fixtures"
EXPECTED_DIR = FIXTURE_DIR / "expected"

FIXTURES = {
    "elf": FIXTURE_DIR / "elf_x64_ground_truth.elf",
    "pe": FIXTURE_DIR / "pe_x64_planted.exe",
    "macho": FIXTURE_DIR / "macho_x64_calls",
}

TARGET_ADDRESSES = {
    "elf": 0x201470,
    "pe": 0x140001000,
    "macho": 0x1000005A0,
}


@pytest.fixture(scope="session")
def sample_binary() -> pathlib.Path:
    return FIXTURES["elf"]


@pytest.fixture(params=sorted(FIXTURES))
def format_fixture(request: pytest.FixtureRequest) -> tuple[str, pathlib.Path]:
    name = request.param
    return name, FIXTURES[name]
