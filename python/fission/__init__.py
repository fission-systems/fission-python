"""Fission Python SDK.

The package exposes the Rust-powered Fission analysis engine through a small,
Python-friendly API. All decoding, lifting, CFG construction and decompilation
happen in Rust; results are returned as typed Python objects.
"""

from __future__ import annotations

from os import PathLike
from typing import Any

from . import _native
from ._native import (
    AnalysisOptions,
    BasicBlock,
    Binary,
    BinaryInfo,
    CacheInfo,
    CancellationToken,
    CFGEdge,
    ControlFlowGraph,
    Decompilation,
    FrameSlot,
    Function,
    FunctionIR,
    FunctionIterator,
    Global,
    Instruction,
    LineMapping,
    LoadOptions,
    PcodeOp,
    Section,
    Symbol,
    Variable,
    Varnode,
)
from .exceptions import (
    AnalysisError,
    AnalysisTimeoutError,
    BinaryClosedError,
    BinaryLoadError,
    CancelledError,
    DecompilationError,
    DisassemblyError,
    FissionError,
    FunctionNotFoundError,
    InternalError,
    InvalidAddressError,
    InvalidOptionError,
    IRGenerationError,
    SerializationError,
)

__version__: str = _native.__version__
ENGINE_VERSION: str = _native.ENGINE_VERSION
__engine_version__: str = _native.ENGINE_VERSION
ENGINE_COMMIT: str = _native.ENGINE_COMMIT
__engine_commit__: str = _native.ENGINE_COMMIT

# An analysis session is a loaded Binary with its caches, options and handles.
AnalysisSession = Binary


def load(
    path: str | PathLike[str],
    options: AnalysisOptions | None = None,
    load_options: LoadOptions | None = None,
) -> Binary:
    """Load and analyse a binary from *path*."""
    return _native.load_binary(path, options, load_options)


def load_binary(
    path: str | PathLike[str],
    options: AnalysisOptions | None = None,
    load_options: LoadOptions | None = None,
) -> Binary:
    """Load and analyse a binary from *path* (alias of :func:`load`)."""
    return _native.load_binary(path, options, load_options)


def load_bytes(
    data: bytes | bytearray | memoryview,
    name: str = "memory.bin",
    options: AnalysisOptions | None = None,
    load_options: LoadOptions | None = None,
) -> Binary:
    """Load and analyse a binary already held in memory."""
    return Binary.from_bytes(bytes(data), name, options, load_options)


def parse_address(value: int | str | Any) -> int:
    """Parse an integer address or a string such as ``"0x401000"``."""
    return _native.parse_address_py(value)


def version() -> str:
    """Return the Python binding version."""
    return _native.version()


def engine_version() -> str:
    """Return the linked Fission Rust engine version."""
    return _native.engine_version()


def engine_commit() -> str:
    """Return the pinned git commit of the linked Fission Rust engine."""
    return _native.engine_commit()


__all__ = [
    "ENGINE_COMMIT",
    "ENGINE_VERSION",
    "AnalysisError",
    "AnalysisOptions",
    "AnalysisSession",
    "AnalysisTimeoutError",
    "BasicBlock",
    "Binary",
    "BinaryClosedError",
    "BinaryInfo",
    "BinaryLoadError",
    "CFGEdge",
    "CacheInfo",
    "CancellationToken",
    "CancelledError",
    "ControlFlowGraph",
    "Decompilation",
    "DecompilationError",
    "DisassemblyError",
    "FissionError",
    "FrameSlot",
    "Function",
    "FunctionIR",
    "FunctionIterator",
    "FunctionNotFoundError",
    "Global",
    "IRGenerationError",
    "Instruction",
    "InternalError",
    "InvalidAddressError",
    "InvalidOptionError",
    "LineMapping",
    "LoadOptions",
    "PcodeOp",
    "Section",
    "SerializationError",
    "Symbol",
    "Variable",
    "Varnode",
    "__engine_commit__",
    "__engine_version__",
    "__version__",
    "engine_commit",
    "engine_version",
    "load",
    "load_binary",
    "load_bytes",
    "parse_address",
    "version",
]
