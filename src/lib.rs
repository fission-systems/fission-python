//! Fission Python bindings.
//!
//! This crate is the thin PyO3 layer over Fission's Rust analysis libraries.
//! Loading, parsing, function discovery, instruction decoding, p-code lifting,
//! CFG construction and decompilation are all performed by the Fission crates;
//! this layer converts inputs/results and maps Rust errors and panics to
//! Python exceptions.

use std::path::PathBuf;

use pyo3::prelude::*;

pub mod analysis;
pub mod binary;
pub mod cancellation;
pub mod decompiler;
pub mod disassembler;
mod engine;
pub mod error;
pub mod types;

use binary::Binary;
use error::{SdkError, guard, register_exceptions};
use types::{AnalysisOptions, LoadOptions, parse_address};

/// Load a binary from a file path.
#[pyfunction]
#[pyo3(signature = (path, options=None, load_options=None))]
fn load_binary(
    py: Python<'_>,
    path: PathBuf,
    options: Option<AnalysisOptions>,
    load_options: Option<LoadOptions>,
) -> PyResult<Binary> {
    let options = options.unwrap_or_default();
    let load_options = load_options.unwrap_or_default();
    py.detach(|| {
        guard("load_binary", || {
            Binary::load_file(path, options, load_options)
        })
    })
}

/// Parse an address supplied as an integer, `0x`-prefixed hex string, or
/// decimal string.
#[pyfunction]
fn parse_address_py(value: &Bound<'_, PyAny>) -> PyResult<u64> {
    parse_address(value).map_err(SdkError::into_pyerr)
}

/// Internal test hook: arm a deterministic block inside decompilation jobs.
#[cfg(feature = "test-hooks")]
#[pyfunction]
fn _test_arm_decompilation_block() {
    decompiler::test_arm_block();
}

/// Internal test hook: release blocked decompilation jobs.
#[cfg(feature = "test-hooks")]
#[pyfunction]
fn _test_release_decompilation_block() {
    decompiler::test_release_block();
}

/// Internal test hook: wait until `count` jobs reach the decompilation block.
#[cfg(feature = "test-hooks")]
#[pyfunction]
fn _test_wait_for_decompilation_entry(py: Python<'_>, count: usize, timeout_ms: u64) -> bool {
    py.detach(|| decompiler::test_wait_for_entry(count, timeout_ms))
}

/// Version of the Python binding crate.
#[pyfunction]
fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Version of the linked Fission Rust engine.
#[pyfunction]
fn engine_version() -> &'static str {
    engine::FISSION_VERSION
}

/// Full pinned git commit of the linked Fission Rust engine.
#[pyfunction]
fn engine_commit() -> &'static str {
    engine::ENGINE_COMMIT
}

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    register_exceptions(m)?;

    m.add_class::<Binary>()?;
    m.add_class::<binary::FunctionIterator>()?;
    m.add_class::<LoadOptions>()?;
    m.add_class::<AnalysisOptions>()?;
    m.add_class::<cancellation::CancellationToken>()?;
    m.add_class::<types::BinaryInfo>()?;
    m.add_class::<types::Section>()?;
    m.add_class::<types::Function>()?;
    m.add_class::<types::Symbol>()?;
    m.add_class::<types::Instruction>()?;
    m.add_class::<types::CacheInfo>()?;
    m.add_class::<analysis::PyVarnode>()?;
    m.add_class::<analysis::PyPcodeOp>()?;
    m.add_class::<analysis::BasicBlock>()?;
    m.add_class::<analysis::FunctionIR>()?;
    m.add_class::<analysis::PyCfgEdge>()?;
    m.add_class::<analysis::ControlFlowGraph>()?;
    m.add_class::<decompiler::Variable>()?;
    m.add_class::<decompiler::LineMapping>()?;
    m.add_class::<decompiler::Global>()?;
    m.add_class::<decompiler::FrameSlot>()?;
    m.add_class::<decompiler::Decompilation>()?;

    m.add_function(wrap_pyfunction!(load_binary, m)?)?;
    m.add_function(wrap_pyfunction!(parse_address_py, m)?)?;
    #[cfg(feature = "test-hooks")]
    {
        m.add_function(wrap_pyfunction!(_test_arm_decompilation_block, m)?)?;
        m.add_function(wrap_pyfunction!(_test_release_decompilation_block, m)?)?;
        m.add_function(wrap_pyfunction!(_test_wait_for_decompilation_entry, m)?)?;
    }
    m.add_function(wrap_pyfunction!(version, m)?)?;
    m.add_function(wrap_pyfunction!(engine_version, m)?)?;
    m.add_function(wrap_pyfunction!(engine_commit, m)?)?;

    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add("ENGINE_VERSION", engine::FISSION_VERSION)?;
    m.add("ENGINE_COMMIT", engine::ENGINE_COMMIT)?;

    Ok(())
}
