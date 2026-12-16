from __future__ import annotations

import concurrent.futures
import pathlib
import threading

import fission
import pytest
from fission.exceptions import AnalysisTimeoutError, CancelledError


def test_cancellation_token_cancel_is_idempotent_and_cross_thread() -> None:
    token = fission.CancellationToken()
    assert token.is_cancelled() is False

    started = threading.Event()
    proceed = threading.Event()

    def cancel_from_another_thread() -> None:
        started.set()
        assert proceed.wait(timeout=5)
        token.cancel()

    thread = threading.Thread(target=cancel_from_another_thread)
    thread.start()
    try:
        assert started.wait(timeout=5)
        proceed.set()
        thread.join(timeout=5)
    finally:
        proceed.set()
        thread.join(timeout=5)

    assert token.is_cancelled() is True
    token.cancel()
    assert token.is_cancelled() is True
    assert "cancelled=true" in repr(token)
    assert not issubclass(CancelledError, AnalysisTimeoutError)


def test_pre_cancelled_token_raises_cancelled_error_without_caching(
    sample_binary: pathlib.Path,
) -> None:
    binary = fission.load(
        sample_binary,
        options=fission.AnalysisOptions(cache_facts=False),
    )
    target = binary.function(name="sum_bytes")
    token = fission.CancellationToken()
    token.cancel()

    calls = [
        lambda: binary.decompile(target.address, cancellation_token=token),
        lambda: binary.decompile(name=target.name, cancellation_token=token),
        lambda: binary.decompile_many(
            [target.address],
            parallel=False,
            cancellation_token=token,
        ),
        lambda: binary.decompile_all(limit=2, cancellation_token=token),
    ]
    for call in calls:
        with pytest.raises(CancelledError) as error:
            call()
        assert "cancel" in str(error.value).lower()

    info = binary.cache_info()
    assert info.decompilation_entries == 0
    assert info.estimated_bytes == 0

    # A fresh token still works normally.
    result = binary.decompile(
        target.address,
        cancellation_token=fission.CancellationToken(),
    )
    assert result.code
    assert binary.cache_info().decompilation_entries == 1


@pytest.mark.requires_test_hooks
def test_cancel_inflight_decompile_from_other_thread_skips_cache(
    sample_binary: pathlib.Path,
) -> None:
    from fission import _native

    options = fission.AnalysisOptions(
        cache_facts=False,
        cache_decompilation=True,
        parallel_decompilation=False,
    )
    binary = fission.load(sample_binary, options=options)
    target = binary.function(name="sum_bytes")
    token = fission.CancellationToken()

    _native._test_arm_decompilation_block()
    executor = concurrent.futures.ThreadPoolExecutor(max_workers=1)
    try:
        future = executor.submit(lambda: binary.decompile(target.address, cancellation_token=token))
        try:
            assert _native._test_wait_for_decompilation_entry(1, 10_000)
            assert binary.cache_info().active_decompilations == 1
            token.cancel()
            assert token.is_cancelled() is True
        finally:
            _native._test_release_decompilation_block()
        with pytest.raises(CancelledError):
            future.result(timeout=60)
    finally:
        _native._test_release_decompilation_block()
        executor.shutdown(wait=True, cancel_futures=True)

    info = binary.cache_info()
    assert info.decompilation_entries == 0
    assert info.active_decompilations == 0
    assert info.facts_cached is False

    # The session remains usable after a cancelled operation.
    result = binary.decompile(target.address)
    assert result.code
    assert binary.cache_info().decompilation_entries == 1


@pytest.mark.requires_test_hooks
def test_cancel_inflight_batch_does_not_cache_new_results(
    sample_binary: pathlib.Path,
) -> None:
    from fission import _native

    options = fission.AnalysisOptions(
        cache_facts=False,
        cache_decompilation=True,
        parallel_decompilation=True,
        max_parallel_decompilations=2,
    )
    binary = fission.load(sample_binary, options=options)
    addresses = [function.address for function in binary.functions()[:3]]
    assert len(addresses) == 3

    # Pre-cache one result so the cancelled batch mixes cached and pending jobs.
    cached = binary.decompile(addresses[0])
    assert cached.code
    assert binary.cache_info().decompilation_entries == 1

    token = fission.CancellationToken()
    _native._test_arm_decompilation_block()
    executor = concurrent.futures.ThreadPoolExecutor(max_workers=1)
    try:
        future = executor.submit(
            lambda: binary.decompile_many(
                addresses,
                parallel=True,
                cancellation_token=token,
            )
        )
        try:
            assert _native._test_wait_for_decompilation_entry(1, 10_000)
            token.cancel()
        finally:
            _native._test_release_decompilation_block()
        with pytest.raises(CancelledError):
            future.result(timeout=60)
    finally:
        _native._test_release_decompilation_block()
        executor.shutdown(wait=True, cancel_futures=True)

    info = binary.cache_info()
    assert info.decompilation_entries == 1
    assert info.active_decompilations == 0

    # Pending results from the cancelled batch were not cached.
    results = binary.decompile_many(addresses, parallel=False)
    assert [result.address for result in results] == addresses
    assert binary.cache_info().decompilation_entries == 3
