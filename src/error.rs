//! Error translation between Rust and Python.
//!
//! All fallible SDK operations return [`SdkError`]. At the PyO3 boundary the
//! error is converted to one of the Python exception types declared below.
//! Analysis calls are additionally wrapped in [`guard`] so a Rust panic can
//! never unwind into the Python interpreter.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};

use pyo3::create_exception;
use pyo3::exceptions::PyException;
use pyo3::prelude::*;

create_exception!(
    _native,
    FissionError,
    PyException,
    "Base class for every error raised by the Fission Python SDK."
);
create_exception!(
    _native,
    BinaryLoadError,
    FissionError,
    "A binary could not be read or parsed."
);
create_exception!(
    _native,
    BinaryClosedError,
    FissionError,
    "The analysis session has been closed."
);
create_exception!(
    _native,
    AnalysisError,
    FissionError,
    "Base class for errors raised while analysing a loaded binary."
);
create_exception!(
    _native,
    InvalidAddressError,
    AnalysisError,
    "An address could not be parsed or does not map to the loaded image."
);
create_exception!(
    _native,
    FunctionNotFoundError,
    AnalysisError,
    "No discovered function matches the requested address or name."
);
create_exception!(
    _native,
    DisassemblyError,
    AnalysisError,
    "An instruction window could not be decoded."
);
create_exception!(
    _native,
    IRGenerationError,
    AnalysisError,
    "The function's intermediate representation could not be built."
);
create_exception!(
    _native,
    DecompilationError,
    AnalysisError,
    "The function could not be decompiled."
);
create_exception!(
    _native,
    AnalysisTimeoutError,
    DecompilationError,
    "The analysis exceeded its configured timeout."
);
create_exception!(
    _native,
    CancelledError,
    AnalysisError,
    "The analysis was cancelled before it completed."
);
create_exception!(
    _native,
    SerializationError,
    FissionError,
    "An analysis result could not be serialized."
);
create_exception!(
    _native,
    InvalidOptionError,
    FissionError,
    "An analysis option or argument is invalid."
);
create_exception!(
    _native,
    InternalError,
    FissionError,
    "An unexpected internal error occurred in the Rust analysis engine."
);

/// Internal error type used by every Rust module in the crate.
#[derive(Debug, thiserror::Error)]
pub enum SdkError {
    #[error("{0}")]
    Load(String),
    #[error("{0}")]
    Closed(String),
    #[error("{0}")]
    InvalidAddress(String),
    #[error("{0}")]
    FunctionNotFound(String),
    #[error("{0}")]
    Disassembly(String),
    #[error("{0}")]
    IR(String),
    #[error("{0}")]
    Decompilation(String),
    #[error("{0}")]
    Analysis(String),
    #[error("{0}")]
    Timeout(String),
    #[error("{0}")]
    Cancelled(String),
    #[error("{0}")]
    Serialization(String),
    #[error("{0}")]
    InvalidOption(String),
    #[error("{0}")]
    Internal(String),
}

impl SdkError {
    /// Stable machine-readable category, useful in logs and tests.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Load(_) => "load_error",
            Self::Closed(_) => "closed",
            Self::InvalidAddress(_) => "invalid_address",
            Self::FunctionNotFound(_) => "function_not_found",
            Self::Disassembly(_) => "disassembly_error",
            Self::IR(_) => "ir_generation_error",
            Self::Decompilation(_) => "decompilation_error",
            Self::Analysis(_) => "analysis_error",
            Self::Timeout(_) => "timeout",
            Self::Cancelled(_) => "cancelled",
            Self::Serialization(_) => "serialization_error",
            Self::InvalidOption(_) => "invalid_option",
            Self::Internal(_) => "internal_error",
        }
    }

    /// Convert to the matching Python exception.
    pub fn into_pyerr(self) -> PyErr {
        let message = self.to_string();
        match self {
            Self::Load(_) => BinaryLoadError::new_err(message),
            Self::Closed(_) => BinaryClosedError::new_err(message),
            Self::InvalidAddress(_) => InvalidAddressError::new_err(message),
            Self::FunctionNotFound(_) => FunctionNotFoundError::new_err(message),
            Self::Disassembly(_) => DisassemblyError::new_err(message),
            Self::IR(_) => IRGenerationError::new_err(message),
            Self::Decompilation(_) => DecompilationError::new_err(message),
            Self::Analysis(_) => AnalysisError::new_err(message),
            Self::Timeout(_) => AnalysisTimeoutError::new_err(message),
            Self::Cancelled(_) => CancelledError::new_err(message),
            Self::Serialization(_) => SerializationError::new_err(message),
            Self::InvalidOption(_) => InvalidOptionError::new_err(message),
            Self::Internal(_) => InternalError::new_err(message),
        }
    }
}

pub type SdkResult<T> = Result<T, SdkError>;

/// Extract a readable message from a Rust panic payload.
fn panic_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_string()
    }
}

/// Run `f` at the PyO3 boundary, catching panics and converting both panics
/// and [`SdkError`] values into Python exceptions.
///
/// The closure must be safe to run without the GIL (the usual way to call
/// this helper is inside `Python::detach`) and must own everything it reads.
pub fn guard<T, F>(context: &'static str, f: F) -> PyResult<T>
where
    F: FnOnce() -> SdkResult<T>,
{
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(error.into_pyerr()),
        Err(payload) => Err(SdkError::Internal(format!(
            "panic during {context}: {}",
            panic_message(payload)
        ))
        .into_pyerr()),
    }
}

/// Convert an `anyhow`-style error chain into a single readable line.
pub fn format_chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !message.contains(&cause_text) {
            message.push_str(": ");
            message.push_str(&cause_text);
        }
        source = cause.source();
    }
    message
}

/// Register the exception classes on the `_native` module.
pub fn register_exceptions(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add("FissionError", py.get_type::<FissionError>())?;
    m.add("BinaryLoadError", py.get_type::<BinaryLoadError>())?;
    m.add("BinaryClosedError", py.get_type::<BinaryClosedError>())?;
    m.add("AnalysisError", py.get_type::<AnalysisError>())?;
    m.add("InvalidAddressError", py.get_type::<InvalidAddressError>())?;
    m.add(
        "FunctionNotFoundError",
        py.get_type::<FunctionNotFoundError>(),
    )?;
    m.add("DisassemblyError", py.get_type::<DisassemblyError>())?;
    m.add("IRGenerationError", py.get_type::<IRGenerationError>())?;
    m.add("DecompilationError", py.get_type::<DecompilationError>())?;
    m.add(
        "AnalysisTimeoutError",
        py.get_type::<AnalysisTimeoutError>(),
    )?;
    m.add("CancelledError", py.get_type::<CancelledError>())?;
    m.add("SerializationError", py.get_type::<SerializationError>())?;
    m.add("InvalidOptionError", py.get_type::<InvalidOptionError>())?;
    m.add("InternalError", py.get_type::<InternalError>())?;
    Ok(())
}
