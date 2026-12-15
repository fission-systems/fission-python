from __future__ import annotations

import concurrent.futures
import pathlib
import threading
import time

import pytest

import fission
from fission.exceptions import BinaryClosedError, InvalidOptionError


def _target(binary: fission.Binary) -> fission.Function:
    return binary.function(name="sum_bytes")


def test_context_manager_closes_session(sample_binary: pathlib.Path) -> None:
    with fission.load(sample_binary) as binary:
        assert binary.is_closed is False
        assert binary.cache_info().closed is False
        assert binary.info().function_count == 21
        binary.ir(_target(binary).address)

    assert binary.is_closed is True
    cache = binary.cache_info()
    assert cache.closed is True
    assert cache.binary_released is True
    assert cache.functions_cached is False
    assert cache.facts_cached is False
    assert cache.ir_entries == 0
    assert cache.decompilation_entries == 0
    assert cache.estimated_bytes == 0

    with pytest.raises(BinaryClosedError):
        binary.info()
    with pytest.raises(BinaryClosedError):
        binary.functions()
    with pytest.raises(BinaryClosedError):
        binary.disassemble(0x201470)
    with pytest.raises(BinaryClosedError):
        binary.ir(0x201470)
    with pytest.raises(BinaryClosedError):
        binary.decompile(0x201470)
    with pytest.raises(BinaryClosedError):
        binary.clear_cache()
    with pytest.raises(BinaryClosedError):
        binary.__enter__()
    with pytest.raises(BinaryClosedError):
        _ = binary.format
    with pytest.raises(BinaryClosedError):
        binary.functions()

    # Immutable load-time metadata stays inspectable after close.
    assert binary.load_options == fission.LoadOptions(no_unpack=False)

    binary.close()
    assert binary.is_closed is True
    assert binary.cache_info().binary_released is True


def test_manual_close_and_cache_cleanup(sample_binary: pathlib.Path) -> None:
    binary = fission.load(sample_binary)
    target = _target(binary)
    binary.info()
    binary.functions()
    binary.ir(target.address)
    binary.decompile(target.address)

    info = binary.cache_info()
    assert info.closed is False
    assert info.binary_released is False
    assert info.functions_cached is True
    assert info.facts_cached is True
    assert info.ir_entries == 1
    assert info.decompilation_entries == 1
    assert info.ir_bytes > 0
    assert info.decompilation_bytes > 0
    assert info.estimated_bytes == info.ir_bytes + info.decompilation_bytes

    binary.close()
    closed_info = binary.cache_info()
    assert closed_info.estimated_bytes == 0
    assert closed_info.binary_released is True
    assert closed_info.functions_cached is False
    assert closed_info.facts_cached is False


def test_load_options_are_separate_from_runtime_options(sample_binary: pathlib.Path) -> None:
    load_options = fission.LoadOptions(no_unpack=True)
    binary = fission.load(sample_binary, load_options=load_options)
    assert binary.load_options == load_options
    assert binary.load_options.no_unpack is True
    assert not hasattr(binary.options, "no_unpack")
    assert not hasattr(binary.options, "load_options")

    # Mutating the caller's object does not change the session's recorded options.
    load_options.no_unpack = False
    assert binary.load_options.no_unpack is True


def test_close_during_inflight_analysis(sample_binary: pathlib.Path) -> None:
    options = fission.AnalysisOptions(cache_facts=False, cache_decompilation=False)
    binary = fission.load(sample_binary, options=options)
    functions = binary.functions()[:4]
    addresses = [function.address for function in functions]

    started = threading.Event()

    def analyze() -> list[str]:
        started.set()
        return [result.code for result in binary.decompile_many(addresses, parallel=False)]

    with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
        future = pool.submit(analyze)
        started.wait(timeout=2)
        binary.close()
        try:
            result = future.result(timeout=30)
        except BinaryClosedError:
            result = []
    if result:
        assert all(result)
    assert binary.cache_info().binary_released is True
    with pytest.raises(BinaryClosedError):
        binary.info()


def test_max_parallel_decompilations_limits_and_works(sample_binary: pathlib.Path) -> None:
    options = fission.AnalysisOptions(
        max_parallel_decompilations=1,
        cache_facts=False,
        cache_decompilation=False,
        parallel_decompilation=True,
    )
    binary = fission.load(sample_binary, options=options)
    addresses = [function.address for function in binary.functions()[:3]]
    results = binary.decompile_many(addresses, parallel=True)
    assert [r.address for r in results] == addresses
    assert all(r.code for r in results)
    with pytest.raises(InvalidOptionError):
        fission.AnalysisOptions(max_parallel_decompilations=0).validate_py()


def test_cache_stats_and_clear_cache(sample_binary: pathlib.Path) -> None:
    binary = fission.load(sample_binary)
    target = _target(binary)

    first = binary.ir(target.address)
    second = binary.ir(target.address)
    assert first.to_dict() == second.to_dict()
    info = binary.cache_info()
    assert info.ir_entries == 1
    assert info.ir_misses == 1
    assert info.ir_hits == 1

    d1 = binary.decompile(target.address)
    d2 = binary.decompile(target.address)
    assert d1.code == d2.code
    info = binary.cache_info()
    assert info.decompilation_entries == 1
    assert info.decompilation_misses == 1
    assert info.decompilation_hits == 1

    binary.clear_cache()
    info = binary.cache_info()
    assert info.ir_entries == 0
    assert info.decompilation_entries == 0
    assert info.estimated_bytes == 0
    assert info.ir_hits == 0
    assert info.decompilation_hits == 0
    assert info.functions_cached is False
    assert info.facts_cached is False

    # The session remains usable and returns the same results after clearing.
    assert binary.decompile(target.address).code == d1.code


def test_cache_entry_limit(sample_binary: pathlib.Path) -> None:
    options = fission.AnalysisOptions(
        max_cache_entries=1, cache_facts=False, cache_decompilation=False
    )
    binary = fission.load(sample_binary, options=options)
    functions = binary.functions()
    assert len(functions) >= 2
    binary.ir(functions[0].address)
    binary.ir(functions[1].address)
    info = binary.cache_info()
    assert info.ir_entries == 1
    assert info.max_entries == 1
    assert info.functions_cached is True
    assert info.facts_cached is False
    assert info.decompilation_entries == 0


def test_cache_byte_limit(sample_binary: pathlib.Path) -> None:
    options = fission.AnalysisOptions(max_cache_bytes=512, cache_facts=False)
    binary = fission.load(sample_binary, options=options)
    target = _target(binary)
    binary.ir(target.address)
    binary.decompile(target.address)
    info = binary.cache_info()
    assert info.estimated_bytes <= 512
    assert info.max_bytes == 512


def test_set_options_invalidates_caches(sample_binary: pathlib.Path) -> None:
    binary = fission.load(sample_binary)
    target = _target(binary)
    c_result = binary.decompile(target.address)
    assert c_result.code_language == "c"
    assert binary.cache_info().decompilation_entries == 1

    options = binary.options
    options.output_language = "rust"
    binary.set_options(options)
    info = binary.cache_info()
    assert info.decompilation_entries == 0
    assert info.ir_entries == 0
    assert info.facts_cached is False

    rust_result = binary.decompile(target.address)
    assert rust_result.code_language == "rust"
    assert rust_result.code != c_result.code


def test_concurrent_option_change_does_not_leave_stale_cache(sample_binary: pathlib.Path) -> None:
    binary = fission.load(sample_binary)
    target = _target(binary)

    def analyze(_: int) -> str:
        return binary.decompile(target.address).code_language

    def switch_options(index: int) -> None:
        options = binary.options
        options.output_language = "rust" if index % 2 == 0 else "c"
        binary.set_options(options)

    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        futures = []
        for index in range(8):
            futures.append(pool.submit(analyze, index))
            futures.append(pool.submit(switch_options, index))
        for future in futures:
            future.result()

    final_language = binary.options.output_language
    result = binary.decompile(target.address)
    assert result.code_language == final_language
    cached = binary.decompile(target.address)
    assert cached.code_language == final_language


def test_same_session_concurrent_uncached_operations(sample_binary: pathlib.Path) -> None:
    options = fission.AnalysisOptions(cache_ir=False, cache_facts=False, cache_decompilation=False)
    binary = fission.load(sample_binary, options=options)
    functions = binary.functions()[:4]
    addresses = [function.address for function in functions]

    serial = [binary.decompile(address).code for address in addresses]

    def work(address: int) -> tuple[int, str]:
        return address, binary.decompile(address).code

    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        parallel = dict(pool.map(work, addresses))
    assert [parallel[address] for address in addresses] == serial


def test_worker_progress_is_visible_while_analyzing(sample_binary: pathlib.Path) -> None:
    """The GIL is released during analysis, so another Python thread can run."""
    binary = fission.load(sample_binary, options=fission.AnalysisOptions(cache_ir=False))
    target = _target(binary)
    binary.ir(target.address)  # warm SLEIGH/compiler setup
    ticks = 0
    done = False

    def spin() -> int:
        count = 0
        deadline = time.perf_counter() + 0.5
        while time.perf_counter() < deadline:
            count += 1
            if done:
                break
        return count

    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        spin_future = pool.submit(spin)
        for _ in range(4):
            binary.cfg(target.address)
        done = True
        ticks = spin_future.result()
    assert ticks > 0
