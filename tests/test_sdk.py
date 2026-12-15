from __future__ import annotations

import concurrent.futures
import json
import pathlib
import shutil
import subprocess

import pytest

import fission
from fission.exceptions import (
    AnalysisError,
    AnalysisTimeoutError,
    BinaryLoadError,
    DecompilationError,
    FissionError,
    FunctionNotFoundError,
    InvalidAddressError,
    InvalidOptionError,
)

SOURCE = r"""
#include <stdio.h>

__attribute__((noinline)) int add_values(int a, int b) {
    return a + b;
}

__attribute__((noinline)) int sum_to(int n) {
    int total = 0;
    for (int i = 0; i <= n; i++) {
        total += i;
    }
    return total;
}

int main(int argc, char **argv) {
    int value = argc > 1 ? argc : 10;
    printf("%d\n", add_values(sum_to(value), value));
    return 0;
}
"""


@pytest.fixture(scope="session")
def sample_binary(tmp_path_factory: pytest.TempPathFactory) -> pathlib.Path:
    compiler = shutil.which("cc") or shutil.which("clang") or shutil.which("gcc")
    if compiler is None:
        pytest.skip("no C compiler available to build the fixture binary")
    directory = tmp_path_factory.mktemp("fission-fixture")
    source = directory / "sample.c"
    output = directory / "sample"
    source.write_text(SOURCE, encoding="utf-8")
    command = [compiler, "-O0", "-fno-inline", "-g", str(source), "-o", str(output)]
    result = subprocess.run(command, capture_output=True, text=True)
    if result.returncode != 0:
        pytest.skip(f"could not compile fixture: {result.stderr}")
    return output


@pytest.fixture()
def binary(sample_binary: pathlib.Path) -> fission.Binary:
    with fission.load(sample_binary) as loaded:
        yield loaded


def pick_function(binary: fission.Binary) -> fission.Function:
    functions = binary.functions()
    assert functions
    for function in functions:
        if "add" in function.name:
            return function
    return functions[0]


def test_versions() -> None:
    assert fission.version() == fission.__version__
    assert fission.engine_version() == fission.ENGINE_VERSION
    assert fission.version()


def test_load_info_and_bytes(sample_binary: pathlib.Path) -> None:
    binary = fission.load(sample_binary)
    info = binary.info()
    assert info.format
    assert info.arch in {"x86_64", "x86", "arm64", "arm"} or info.arch
    assert info.bits in (32, 64)
    assert info.is_64bit == (info.bits == 64)
    assert info.path == str(sample_binary)
    assert info.section_count == len(info.sections()) > 0
    assert info.function_count == len(binary.functions()) > 0
    assert info.size == sample_binary.stat().st_size
    assert info.hash
    assert isinstance(binary.entry_point, int)
    assert isinstance(binary.image_base, int)

    from_bytes = fission.Binary.from_bytes(sample_binary.read_bytes(), "copy.bin")
    assert from_bytes.info().hash == info.hash
    assert from_bytes.info().path == "copy.bin"
    assert from_bytes.arch == info.arch
    assert from_bytes.format == info.format
    assert from_bytes.size == info.size

    with pytest.raises(BinaryLoadError):
        fission.load(sample_binary.parent / "does-not-exist.bin")


def test_functions_symbols_and_iteration(binary: fission.Binary) -> None:
    functions = binary.functions()
    assert functions
    assert all(isinstance(fn.address, int) for fn in functions)
    assert [fn.address for fn in functions] == sorted(fn.address for fn in functions)

    lazy = list(binary.iter_functions())
    assert [fn.address for fn in lazy] == [fn.address for fn in functions]

    target = pick_function(binary)
    assert binary.function(target.address).name == target.name
    assert binary.function(name=target.name).address == target.address
    assert binary.function_at(target.address) is not None
    assert binary.function_at_exact(target.address) is not None
    assert target.contains(target.address) is True
    assert "0x" in target.address_hex
    assert isinstance(target.to_dict(), dict)
    assert json.loads(target.to_json())["name"] == target.name

    assert isinstance(binary.imports(), list)
    assert isinstance(binary.exports(), list)
    symbols = binary.symbols()
    assert isinstance(symbols, list)
    if symbols:
        assert symbols[0].kind
        assert json.loads(symbols[0].to_json())["name"] == symbols[0].name

    with pytest.raises(FunctionNotFoundError):
        binary.function(name="__definitely_not_a_function__")


def test_sections(binary: fission.Binary) -> None:
    sections = binary.sections()
    assert sections
    assert sections[0].permissions in {"r-x", "rwx", "rw-", "r--", "---", "--x", "-w-", "-wx"}
    text = next((section for section in sections if section.is_executable), sections[0])
    assert text.contains(text.virtual_address) is True
    assert isinstance(text.to_dict(), dict)


def test_disassembly(binary: fission.Binary) -> None:
    target = pick_function(binary)
    rows = binary.disassemble(target.address, count=4)
    assert 1 <= len(rows) <= 4
    first = rows[0]
    assert first.address == target.address
    assert first.text
    assert isinstance(first.bytes, bytes)
    assert len(first.bytes) == first.size
    assert first.to_dict()["text"] == first.text

    full = binary.disassemble_function(target.address)
    assert len(full) >= len(rows)
    assert full[0].address == target.address

    # Addresses as hex strings and Function objects are accepted too.
    assert binary.disassemble(target.address_hex, count=1)[0].address == target.address
    assert binary.disassemble(target, count=1)[0].address == target.address

    with pytest.raises(InvalidAddressError):
        binary.disassemble(0xDEAD_BEEF_DEAD_BEEF, count=1)
    with pytest.raises(FunctionNotFoundError):
        binary.disassemble_function(0xDEAD_BEEF_DEAD_BEEF)


def test_ir_and_cfg(binary: fission.Binary) -> None:
    target = pick_function(binary)
    ir = binary.ir(target.address)
    assert ir.function_address == target.address
    assert ir.block_count == len(ir.blocks) > 0
    assert ir.op_count > 0
    first_block = ir.blocks[0]
    assert len(first_block.ops) > 0
    assert all(op.opcode for op in first_block.ops)
    assert json.loads(ir.to_json())["blocks"]

    cfg = binary.cfg(target.address)
    assert cfg.function_address == target.address
    assert cfg.block_count == len(cfg.block_starts) > 0
    assert cfg.edge_count == len(cfg.edges)
    for edge in cfg.edges:
        assert edge.source in cfg.block_starts
        assert edge.target in cfg.block_starts
        assert edge.target in cfg.successors(edge.source)
        assert edge.source in cfg.predecessors(edge.target)

    builder_cfg = binary.cfg(target.address, model="builder")
    assert builder_cfg.model
    with pytest.raises(InvalidOptionError):
        binary.cfg(target.address, model="not-a-model")


def test_decompile_and_serialization(binary: fission.Binary) -> None:
    target = pick_function(binary)
    result = binary.decompile(target.address)
    assert result.address == target.address
    assert result.name == target.name
    assert result.code
    assert result.engine_used == "rust_sleigh"
    assert result.code_language == "c"
    assert isinstance(result.variables, list)
    assert isinstance(result.line_mappings, list)
    assert isinstance(result.globals, list)
    assert isinstance(result.frame, list)
    assert str(result) == result.code

    by_name = binary.decompile(name=target.name)
    assert by_name.code == result.code
    by_address_string = binary.decompile(target.address_hex)
    assert by_address_string.code == result.code
    by_string_name = binary.decompile(target.name)
    assert by_string_name.code == result.code

    data = result.to_dict()
    assert data["code"] == result.code
    assert data["address_hex"] == result.address_hex
    parsed = json.loads(result.to_json(indent=2))
    assert parsed["name"] == result.name
    assert "code" in parsed

    with pytest.raises(FunctionNotFoundError):
        binary.decompile("__missing_function__")
    with pytest.raises(FunctionNotFoundError):
        binary.decompile(name="__missing_function__")
    with pytest.raises(InvalidAddressError):
        binary.decompile(0xDEAD_BEEF_DEAD_BEEF)

    with pytest.raises(InvalidOptionError):
        fission.AnalysisOptions(output_language="not-a-language").validate_py()


def test_decompile_options_and_prehir(sample_binary: pathlib.Path) -> None:
    options = fission.AnalysisOptions(
        prehir=True,
        output_language="rust",
        disassembly_count=2,
        decompile_timeout_ms=60_000,
    )
    binary = fission.load(sample_binary, options=options)
    assert binary.options.output_language == "rust"
    assert binary.options.timeout_ms == 60_000
    assert binary.options.language == "rust"

    target = pick_function(binary)
    result = binary.decompile(target.address)
    assert result.code_language == "rust"
    assert result.code_prehir

    new_options = binary.options.copy()
    new_options.output_language = "go"
    new_options.prehir = False
    binary.set_options(new_options)
    result_go = binary.decompile(target.address)
    assert result_go.code_language == "go"
    assert result_go.code_prehir is None
    assert len(binary.disassemble(target.address)) <= 2

    with pytest.raises(InvalidOptionError):
        binary.set_options(fission.AnalysisOptions(output_language="kotlin"))


def test_exception_hierarchy() -> None:
    assert issubclass(BinaryLoadError, FissionError)
    assert issubclass(AnalysisError, FissionError)
    assert issubclass(InvalidAddressError, AnalysisError)
    assert issubclass(FunctionNotFoundError, AnalysisError)
    assert issubclass(DecompilationError, AnalysisError)
    assert issubclass(AnalysisTimeoutError, DecompilationError)


def test_batch_and_parallel(binary: fission.Binary) -> None:
    target = pick_function(binary)
    serial = binary.decompile_many([target.address], parallel=False)
    parallel = binary.decompile_many([target.address], parallel=True)
    assert len(serial) == len(parallel) == 1
    assert serial[0].code == parallel[0].code

    all_serial = binary.decompile_all(limit=2, parallel=False)
    all_parallel = binary.decompile_all(limit=2, parallel=True)
    assert len(all_serial) == len(all_parallel) <= 2
    assert [r.address for r in all_serial] == [r.address for r in all_parallel]
    assert [r.code for r in all_serial] == [r.code for r in all_parallel]

    # Names are accepted as selectors by decompile_many.
    mixed = binary.decompile_many([target.address, target.name], parallel=False)
    assert len(mixed) == 2


def test_thread_safety_and_shared_session(binary: fission.Binary) -> None:
    target = pick_function(binary)
    expected = binary.decompile(target.address).code

    def work(_: int) -> str:
        assert binary.ir(target.address).op_count > 0
        assert binary.cfg(target.address).block_count > 0
        return binary.decompile(target.address).code

    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        codes = list(pool.map(work, range(8)))
    assert all(code == expected for code in codes)


def test_address_parsing_and_options_serialization() -> None:
    assert fission.parse_address(0x401000) == 0x401000
    assert fission.parse_address("0x401000") == 0x401000
    assert fission.parse_address("4198400") == 0x401000
    with pytest.raises(InvalidAddressError):
        fission.parse_address("not-an-address")

    options = fission.AnalysisOptions(
        include_nonuser_functions=True,
        decompile_timeout_ms=1000,
        output_language="c",
        prehir=True,
        max_function_size=1024,
        max_instructions=128,
        disassembly_count=8,
        parallel_decompilation=False,
        cache_ir=False,
        cache_facts=False,
        cache_decompilation=False,
        no_unpack=True,
    )
    assert json.loads(options.to_json())["output_language"] == "c"
    assert options.to_dict()["no_unpack"] is True
    assert options.copy() == options
