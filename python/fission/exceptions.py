"""Exception hierarchy raised by the Fission Python SDK.

The concrete exception classes are created in Rust so that errors raised by
native analysis code and Python code share the exact same types.
"""

from ._native import (
    AnalysisError,
    AnalysisTimeoutError,
    BinaryClosedError,
    BinaryLoadError,
    CancelledError,
    DecompilationError,
    DisassemblyError,
    FissionError,
    FunctionNotFoundError,
    IRGenerationError,
    InternalError,
    InvalidAddressError,
    InvalidOptionError,
    SerializationError,
)

__all__ = [
    "FissionError",
    "BinaryLoadError",
    "BinaryClosedError",
    "AnalysisError",
    "InvalidAddressError",
    "FunctionNotFoundError",
    "DisassemblyError",
    "IRGenerationError",
    "DecompilationError",
    "AnalysisTimeoutError",
    "CancelledError",
    "SerializationError",
    "InvalidOptionError",
    "InternalError",
]
