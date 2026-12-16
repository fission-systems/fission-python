//! Single adapter layer between the Python SDK and Fission's Rust crates.
//!
//! All Fission imports in this crate go through this module. The long-term
//! upstream plan is a dedicated public `fission-api` facade crate inside the
//! Fission repository; until that exists, this module keeps the dependency
//! surface small and makes swapping in that facade a one-file change.

/// Pinned upstream Fission commit (must match the git `rev` in Cargo.toml).
pub(crate) const ENGINE_COMMIT: &str = "bfcb9488ccfb412b793997202ea73814d2d739b5";

pub(crate) use fission_core::CancellationToken as EngineCancellationToken;
pub(crate) use fission_core::cancellation::{CancellationReason, with_cancellation_scope};
pub(crate) use fission_core::resource_roots::require_runtime_resources;
pub(crate) use fission_core::{
    DISASM_MAX_INSTRUCTION_BYTES, DISASM_MAX_READ_WINDOW, DISASM_READ_WINDOW, FISSION_VERSION,
};
pub(crate) use fission_decompiler::cfg::{AddressCfgSnapshot, AddressEdge};
pub(crate) use fission_decompiler::disasm::{
    decode_context_for_address, disassemble_function as engine_disassemble_function,
    raw_pcode_function,
};
pub(crate) use fission_decompiler::{
    OutputLanguage, PcodeFunction, RecoveredLineMapping, RecoveredVariable,
    RustSleighDecompileConfig, Varnode, decompile_with_rust_sleigh_with_facts,
    output_language_available, print_prehir_function,
};
pub(crate) use fission_loader::loader::function_view::{
    canonical_functions_sorted, canonical_view_counts, discovered_functions_sorted,
    is_runtime_wrapper_zero_size,
};
pub(crate) use fission_loader::loader::packers::unpack_static;
pub(crate) use fission_loader::loader::{FunctionInfo, LoadedBinary, LoaderSymbolKind};
pub(crate) use fission_sleigh::runtime::{DecodedInstruction, RuntimeSleighFrontend};
pub(crate) use fission_static::analysis::decomp::facts::FactStore;
pub(crate) use fission_static::analysis::discover_functions_with_runtime;
