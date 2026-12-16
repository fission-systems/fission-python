//! Cooperative cancellation token exposed to Python.
//!
//! A Python `CancellationToken` wraps Fission Core's thread-safe token. Passing
//! it to a decompilation method binds it to Fission's thread-local cancellation
//! scope inside the worker, so explicit cancellation reaches the Rust pipeline
//! while the GIL is released.

use pyo3::prelude::*;

use crate::engine::{CancellationReason, EngineCancellationToken, with_cancellation_scope};
use crate::error::{SdkError, SdkResult};

/// A thread-safe cancellation token shared between Python threads.
#[pyclass(name = "CancellationToken", module = "fission._native")]
#[derive(Clone, Debug)]
pub struct CancellationToken {
    pub(crate) inner: EngineCancellationToken,
}

#[pymethods]
impl CancellationToken {
    #[new]
    fn new() -> Self {
        Self {
            inner: EngineCancellationToken::new(),
        }
    }

    /// Request cancellation of operations using this token. Idempotent and
    /// safe to call from another Python thread while analysis is running.
    fn cancel(&self) {
        self.inner.cancel();
    }

    /// Return `True` once cancellation has been requested.
    fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }

    fn __repr__(&self) -> String {
        format!("CancellationToken(cancelled={})", self.is_cancelled())
    }
}

pub(crate) fn cancellation_error(reason: CancellationReason) -> SdkError {
    match reason {
        CancellationReason::Cancelled => {
            SdkError::Cancelled("decompilation cancelled before it completed".to_string())
        }
        CancellationReason::TimedOut => {
            SdkError::Timeout("decompilation timed out before it completed".to_string())
        }
    }
}

pub(crate) fn check_cancellation(token: Option<&EngineCancellationToken>) -> SdkResult<()> {
    match token {
        Some(token) => token.check().map_err(cancellation_error),
        None => Ok(()),
    }
}

/// Run `f` with the token bound to Fission's thread-local cancellation scope
/// on the current thread. The caller must invoke this inside the worker thread
/// that performs the analysis.
pub(crate) fn with_optional_cancellation_scope<T>(
    token: Option<&EngineCancellationToken>,
    f: impl FnOnce() -> T,
) -> T {
    match token {
        Some(token) => with_cancellation_scope(token.clone(), f),
        None => f(),
    }
}
