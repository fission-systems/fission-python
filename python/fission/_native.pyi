import builtins
import os
from collections.abc import Iterator
from types import TracebackType
from typing import Any

from typing_extensions import Self

__version__: str
ENGINE_VERSION: str
ENGINE_COMMIT: str

class FissionError(Exception): ...
class BinaryLoadError(FissionError): ...
class BinaryClosedError(FissionError): ...
class AnalysisError(FissionError): ...
class InvalidAddressError(AnalysisError): ...
class FunctionNotFoundError(AnalysisError): ...
class DisassemblyError(AnalysisError): ...
class IRGenerationError(AnalysisError): ...
class DecompilationError(AnalysisError): ...
class AnalysisTimeoutError(DecompilationError): ...
class CancelledError(AnalysisError): ...
class SerializationError(FissionError): ...
class InvalidOptionError(FissionError): ...
class InternalError(FissionError): ...

def load_binary(
    path: str | os.PathLike[str],
    options: AnalysisOptions | None = None,
    load_options: LoadOptions | None = None,
) -> Binary: ...
def parse_address_py(value: int | str | Any) -> int: ...
def version() -> str: ...
def engine_version() -> str: ...
def engine_commit() -> str: ...

class CancellationToken:
    def __init__(self) -> None: ...
    def cancel(self) -> None: ...
    def is_cancelled(self) -> bool: ...

class LoadOptions:
    no_unpack: bool
    def __init__(self, no_unpack: bool = False) -> None: ...
    def copy(self) -> LoadOptions: ...
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class AnalysisOptions:
    include_nonuser_functions: bool
    decompile_timeout_ms: int | None
    timeout_ms: int | None
    output_language: str
    language: str
    prehir: bool
    max_function_size: int | None
    max_instructions: int | None
    disassembly_count: int
    parallel_decompilation: bool
    cache_ir: bool
    cache_facts: bool
    cache_decompilation: bool
    max_parallel_decompilations: int | None
    max_cache_entries: int | None
    max_cache_bytes: int | None

    def __init__(
        self,
        include_nonuser_functions: bool = False,
        decompile_timeout_ms: int | None = None,
        output_language: str = "c",
        prehir: bool = False,
        max_function_size: int | None = None,
        max_instructions: int | None = None,
        disassembly_count: int = 16,
        parallel_decompilation: bool = True,
        cache_ir: bool = True,
        cache_facts: bool = True,
        cache_decompilation: bool = True,
        timeout_ms: int | None = None,
        language: str | None = None,
        max_cache_entries: int | None = 256,
        max_cache_bytes: int | None = 67_108_864,
        max_parallel_decompilations: int | None = None,
    ) -> None: ...
    def validate_py(self) -> None: ...
    def copy(self) -> AnalysisOptions: ...
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class Binary:
    @staticmethod
    def from_file(
        path: str | os.PathLike[str],
        options: AnalysisOptions | None = None,
        load_options: LoadOptions | None = None,
    ) -> Binary: ...
    @staticmethod
    def from_bytes(
        data: bytes | bytearray | memoryview,
        name: str = "memory.bin",
        options: AnalysisOptions | None = None,
        load_options: LoadOptions | None = None,
    ) -> Binary: ...
    @property
    def path(self) -> str: ...
    @property
    def size(self) -> int: ...
    @property
    def format(self) -> str: ...
    @property
    def arch(self) -> str: ...
    @property
    def entry_point(self) -> int: ...
    @property
    def image_base(self) -> int: ...
    @property
    def options(self) -> AnalysisOptions: ...
    @property
    def is_closed(self) -> bool: ...
    @property
    def load_options(self) -> LoadOptions: ...
    def set_options(self, options: AnalysisOptions) -> None: ...
    def clear_cache(self) -> None: ...
    def close(self) -> None: ...
    def cache_info(self) -> CacheInfo: ...
    def info(self) -> BinaryInfo: ...
    def sections(self) -> list[Section]: ...
    def functions(self) -> list[Function]: ...
    def iter_functions(self) -> FunctionIterator: ...
    def function(
        self,
        address: int | str | Any | None = None,
        name: str | None = None,
    ) -> Function: ...
    def function_at(self, address: int | str | Any) -> Function | None: ...
    def function_at_exact(self, address: int | str | Any) -> Function | None: ...
    def imports(self) -> list[Function]: ...
    def exports(self) -> list[Function]: ...
    def symbols(self) -> list[Symbol]: ...
    def disassemble(
        self, address: int | str | Any, count: int | None = None
    ) -> list[Instruction]: ...
    def disassemble_function(self, address: int | str | Any) -> list[Instruction]: ...
    def decompile(
        self,
        address: int | str | Any | None = None,
        name: str | None = None,
        cancellation_token: CancellationToken | None = None,
    ) -> Decompilation: ...
    def decompile_many(
        self,
        addresses: list[int | str | Any],
        parallel: bool | None = None,
        cancellation_token: CancellationToken | None = None,
    ) -> list[Decompilation]: ...
    def decompile_all(
        self,
        limit: int | None = None,
        parallel: bool | None = None,
        cancellation_token: CancellationToken | None = None,
    ) -> list[Decompilation]: ...
    def ir(self, address: int | str | Any) -> FunctionIR: ...
    def cfg(self, address: int | str | Any, model: str | None = None) -> ControlFlowGraph: ...
    def __enter__(self) -> Self: ...
    def __exit__(
        self,
        exc_type: type[BaseException] | None,
        exc_value: BaseException | None,
        traceback: TracebackType | None,
    ) -> bool: ...

class FunctionIterator(Iterator[Function]):
    def __iter__(self) -> FunctionIterator: ...
    def __next__(self) -> Function: ...
    def __length_hint__(self) -> int: ...

class BinaryInfo:
    path: str
    format: str
    arch: str
    processor: str
    bits: int
    endian: str | None
    variant: str | None
    abi: str | None
    entry_point: int
    image_base: int
    entry: str
    entry_hex: str
    image_base_hex: str
    section_count: int
    function_count: int
    import_count: int
    export_count: int
    hash: str
    size: int
    language: str | None
    compiler: str | None
    unpacked_from: str | None
    engine_version: str
    engine_commit: str
    is_64bit: bool
    def sections(self) -> list[Section]: ...
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class CacheInfo:
    closed: bool
    binary_released: bool
    functions_cached: bool
    facts_cached: bool
    ir_entries: int
    ir_bytes: int
    ir_hits: int
    ir_misses: int
    decompilation_entries: int
    decompilation_bytes: int
    decompilation_hits: int
    decompilation_misses: int
    estimated_bytes: int
    max_entries: int | None
    max_bytes: int | None
    option_generation: int
    active_decompilations: int
    peak_active_decompilations: int
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class Section:
    name: str
    virtual_address: int
    virtual_size: int
    file_offset: int
    file_size: int
    is_executable: bool
    is_readable: bool
    is_writable: bool
    address: int
    size: int
    end_address: int
    permissions: str
    def contains(self, address: int | str | Any) -> bool: ...
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class Function:
    address: int
    name: str
    size: int
    is_import: bool
    is_export: bool
    is_thunk: bool
    is_generic_name: bool
    origin: str | None
    kind: str | None
    source_section: str | None
    external_library: str | None
    thunk_target: int | None
    isa_mode: str | None
    address_hex: str
    end_address: int
    def contains(self, address: int | str | Any) -> bool: ...
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class Symbol:
    address: int
    name: str
    kind: str
    origin: str | None
    address_hex: str
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class Instruction:
    address: int
    bytes_hex: str
    text: str
    size: int
    target_address: int | None
    refers_to: str | None
    source: str | None
    address_hex: str
    bytes: builtins.bytes
    raw_bytes: builtins.bytes
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class Varnode:
    space_id: int
    offset: int
    size: int
    is_constant: bool
    constant_value: int
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class PcodeOp:
    seq_num: int
    opcode: str
    address: int
    asm_mnemonic: str | None
    output: Varnode | None
    inputs: list[Varnode]
    address_hex: str
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class BasicBlock:
    index: int
    start_address: int
    successors: list[int]
    ops: list[PcodeOp]
    start_address_hex: str
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...
    def __len__(self) -> int: ...

class FunctionIR:
    function_address: int
    name: str
    address: int
    address_hex: str
    blocks: list[BasicBlock]
    block_count: int
    op_count: int
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...
    def __len__(self) -> int: ...

class CFGEdge:
    source: int
    target: int
    from_address: int
    to_address: int
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class ControlFlowGraph:
    function_address: int
    model: str
    block_starts: list[int]
    edges: list[CFGEdge]
    exit_blocks: list[int]
    address: int
    address_hex: str
    block_count: int
    edge_count: int
    def successors(self, block: int | str | Any) -> list[int]: ...
    def predecessors(self, block: int | str | Any) -> list[int]: ...
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class Variable:
    name: str
    type_name: str
    stack_offset: int | None
    size: int | None
    kind: str
    arg_index: int | None
    addresses: list[int]
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class LineMapping:
    line_number: int
    addresses: list[int]
    defined_variables: list[str]
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class Global:
    name: str
    type_name: str
    address: int | None
    address_hex: str | None
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class FrameSlot:
    name: str
    cfa_offset: int
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...

class Decompilation:
    address: int
    address_hex: str
    name: str
    size: int
    code: str
    code_prehir: str | None
    engine_used: str
    fell_back: bool
    fallback_reason: str | None
    code_language: str
    variables: list[Variable]
    line_mappings: list[LineMapping]
    globals: list[Global]
    frame: list[FrameSlot]
    declared_callees: list[str]
    preview_build_stats: dict[str, Any] | None
    preview_hint_stats: dict[str, Any] | None
    def to_dict(self) -> dict[str, Any]: ...
    def to_json(self, indent: int | None = None) -> str: ...
