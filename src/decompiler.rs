//! Decompilation and decompilation result objects.

use std::sync::{Arc, OnceLock};
#[cfg(feature = "test-hooks")]
use std::sync::{Condvar, Mutex};
#[cfg(feature = "test-hooks")]
use std::time::{Duration, Instant};

use pyo3::prelude::*;
use rayon::prelude::*;
use rayon::{ThreadPool, ThreadPoolBuilder};

use crate::binary::{BinaryInner, OperationSnapshot};
use crate::cancellation::{check_cancellation, with_optional_cancellation_scope};
use crate::engine::{
    EngineCancellationToken, FactStore, FunctionInfo, LoadedBinary, RecoveredLineMapping,
    RecoveredVariable, RustSleighDecompileConfig, canonical_functions_sorted,
    decompile_with_rust_sleigh_with_facts, is_runtime_wrapper_zero_size, output_language_available,
    print_prehir_function,
};
use crate::error::{SdkError, SdkResult};
use crate::types::{AnalysisOptions, json_to_py, serialize_json, value_to_py};

/// A variable recovered for a decompiled function.
#[pyclass(name = "Variable", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Variable {
    #[pyo3(get)]
    pub name: String,
    #[pyo3(get)]
    pub type_name: String,
    #[pyo3(get)]
    pub stack_offset: Option<i64>,
    #[pyo3(get)]
    pub size: Option<u32>,
    #[pyo3(get)]
    pub kind: String,
    #[pyo3(get)]
    pub arg_index: Option<usize>,
    #[pyo3(get)]
    pub addresses: Vec<u64>,
}

impl From<RecoveredVariable> for Variable {
    fn from(variable: RecoveredVariable) -> Self {
        Self {
            name: variable.name,
            type_name: variable.type_name,
            stack_offset: variable.stack_offset,
            size: variable.size,
            kind: variable.kind.to_string(),
            arg_index: variable.arg_index,
            addresses: variable.addresses,
        }
    }
}

#[pymethods]
impl Variable {
    fn to_dict(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        value_to_py(py, self)
    }

    #[pyo3(signature = (indent=None))]
    fn to_json(&self, indent: Option<usize>) -> PyResult<String> {
        serialize_json(self, indent).map_err(SdkError::into_pyerr)
    }

    fn __repr__(&self) -> String {
        format!(
            "Variable(name={:?}, type={:?}, kind={:?})",
            self.name, self.type_name, self.kind
        )
    }
}

/// A line of generated code mapped back to machine addresses.
#[pyclass(name = "LineMapping", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct LineMapping {
    #[pyo3(get)]
    pub line_number: usize,
    #[pyo3(get)]
    pub addresses: Vec<u64>,
    #[pyo3(get)]
    pub defined_variables: Vec<String>,
}

impl From<&RecoveredLineMapping> for LineMapping {
    fn from(mapping: &RecoveredLineMapping) -> Self {
        Self {
            line_number: mapping.line_number,
            addresses: mapping.addresses.clone(),
            defined_variables: mapping.defined_variables.clone(),
        }
    }
}

#[pymethods]
impl LineMapping {
    fn to_dict(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        value_to_py(py, self)
    }

    #[pyo3(signature = (indent=None))]
    fn to_json(&self, indent: Option<usize>) -> PyResult<String> {
        serialize_json(self, indent).map_err(SdkError::into_pyerr)
    }

    fn __repr__(&self) -> String {
        format!(
            "LineMapping(line_number={}, addresses={:?})",
            self.line_number, self.addresses
        )
    }
}

/// A file-scope global declaration emitted by the decompiler.
#[pyclass(name = "Global", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Global {
    #[pyo3(get)]
    pub name: String,
    #[pyo3(get)]
    pub type_name: String,
    #[pyo3(get)]
    pub address: Option<u64>,
}

#[pymethods]
impl Global {
    #[getter]
    fn address_hex(&self) -> Option<String> {
        self.address.map(|address| format!("0x{address:x}"))
    }

    fn to_dict(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        value_to_py(py, self)
    }

    #[pyo3(signature = (indent=None))]
    fn to_json(&self, indent: Option<usize>) -> PyResult<String> {
        serialize_json(self, indent).map_err(SdkError::into_pyerr)
    }

    fn __repr__(&self) -> String {
        format!(
            "Global(name={:?}, type={:?}, address={:?})",
            self.name, self.type_name, self.address
        )
    }
}

/// A stack slot with a proven offset from the canonical frame address.
#[pyclass(name = "FrameSlot", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct FrameSlot {
    #[pyo3(get)]
    pub name: String,
    #[pyo3(get)]
    pub cfa_offset: i64,
}

#[pymethods]
impl FrameSlot {
    fn to_dict(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        value_to_py(py, self)
    }

    #[pyo3(signature = (indent=None))]
    fn to_json(&self, indent: Option<usize>) -> PyResult<String> {
        serialize_json(self, indent).map_err(SdkError::into_pyerr)
    }

    fn __repr__(&self) -> String {
        format!(
            "FrameSlot(name={:?}, cfa_offset={})",
            self.name, self.cfa_offset
        )
    }
}

/// Serializable payload of one decompilation result.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(crate) struct DecompilationData {
    address: u64,
    address_hex: String,
    name: String,
    size: u64,
    code: String,
    engine_used: String,
    fell_back: bool,
    fallback_reason: Option<String>,
    code_language: String,
    code_prehir: Option<String>,
    variables: Vec<Variable>,
    line_mappings: Vec<LineMapping>,
    globals: Vec<Global>,
    frame: Vec<FrameSlot>,
    declared_callees: Vec<String>,
    preview_build_stats: Option<serde_json::Value>,
    preview_hint_stats: Option<serde_json::Value>,
}

impl DecompilationData {
    pub(crate) fn estimated_bytes(&self) -> usize {
        self.code
            .len()
            .saturating_add(self.code_prehir.as_ref().map_or(0, String::len))
            .saturating_add(self.variables.len().saturating_mul(128))
            .saturating_add(self.line_mappings.len().saturating_mul(128))
            .saturating_add(self.globals.len().saturating_mul(96))
            .saturating_add(self.frame.len().saturating_mul(64))
            .saturating_add(self.declared_callees.len().saturating_mul(48))
            .saturating_add(
                self.preview_build_stats
                    .as_ref()
                    .map_or(0, |value| value.to_string().len()),
            )
            .saturating_add(
                self.preview_hint_stats
                    .as_ref()
                    .map_or(0, |value| value.to_string().len()),
            )
            .saturating_add(256)
    }
}

/// The decompiled output and its structured metadata for one function.
#[pyclass(name = "Decompilation", module = "fission._native")]
pub struct Decompilation {
    inner: Arc<DecompilationData>,
}

impl Decompilation {
    pub(crate) fn new(inner: Arc<DecompilationData>) -> Self {
        Self { inner }
    }
}

#[pymethods]
impl Decompilation {
    #[getter]
    fn address(&self) -> u64 {
        self.inner.address
    }

    #[getter]
    fn address_hex(&self) -> &str {
        &self.inner.address_hex
    }

    #[getter]
    fn name(&self) -> &str {
        &self.inner.name
    }

    #[getter]
    fn size(&self) -> u64 {
        self.inner.size
    }

    /// Decompiled source text.
    #[getter]
    fn code(&self) -> &str {
        &self.inner.code
    }

    #[getter]
    fn code_prehir(&self) -> Option<String> {
        self.inner.code_prehir.clone()
    }

    #[getter]
    fn engine_used(&self) -> &str {
        &self.inner.engine_used
    }

    #[getter]
    fn fell_back(&self) -> bool {
        self.inner.fell_back
    }

    #[getter]
    fn fallback_reason(&self) -> Option<String> {
        self.inner.fallback_reason.clone()
    }

    #[getter]
    fn code_language(&self) -> &str {
        &self.inner.code_language
    }

    #[getter]
    fn variables(&self, py: Python<'_>) -> PyResult<Vec<Py<Variable>>> {
        self.inner
            .variables
            .iter()
            .cloned()
            .map(|variable| Py::new(py, variable))
            .collect()
    }

    #[getter]
    fn line_mappings(&self, py: Python<'_>) -> PyResult<Vec<Py<LineMapping>>> {
        self.inner
            .line_mappings
            .iter()
            .cloned()
            .map(|mapping| Py::new(py, mapping))
            .collect()
    }

    #[getter]
    fn globals(&self, py: Python<'_>) -> PyResult<Vec<Py<Global>>> {
        self.inner
            .globals
            .iter()
            .cloned()
            .map(|global| Py::new(py, global))
            .collect()
    }

    #[getter]
    fn frame(&self, py: Python<'_>) -> PyResult<Vec<Py<FrameSlot>>> {
        self.inner
            .frame
            .iter()
            .cloned()
            .map(|slot| Py::new(py, slot))
            .collect()
    }

    #[getter]
    fn declared_callees(&self) -> Vec<String> {
        self.inner.declared_callees.clone()
    }

    #[getter]
    fn preview_build_stats(&self, py: Python<'_>) -> PyResult<Option<Py<PyAny>>> {
        self.inner
            .preview_build_stats
            .as_ref()
            .map(|value| json_to_py(py, value))
            .transpose()
    }

    #[getter]
    fn preview_hint_stats(&self, py: Python<'_>) -> PyResult<Option<Py<PyAny>>> {
        self.inner
            .preview_hint_stats
            .as_ref()
            .map(|value| json_to_py(py, value))
            .transpose()
    }

    fn to_dict(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        value_to_py(py, self.inner.as_ref())
    }

    #[pyo3(signature = (indent=None))]
    fn to_json(&self, indent: Option<usize>) -> PyResult<String> {
        serialize_json(self.inner.as_ref(), indent).map_err(SdkError::into_pyerr)
    }

    fn __str__(&self) -> &str {
        &self.inner.code
    }

    fn __repr__(&self) -> String {
        format!(
            "Decompilation(name={:?}, address=0x{:x}, lines={}, fell_back={})",
            self.inner.name,
            self.inner.address,
            self.inner.code.lines().count(),
            self.inner.fell_back
        )
    }
}

fn map_decompilation_error(message: String, timeout_ms: Option<u64>) -> SdkError {
    let lower = message.to_ascii_lowercase();
    if lower.contains("nir_timeout")
        || lower.contains("preview_timeout")
        || lower.contains("timed out")
    {
        let detail = match timeout_ms.filter(|ms| *ms > 0) {
            Some(ms) => format!("decompilation timed out after {ms}ms: {message}"),
            None => format!("decompilation timed out: {message}"),
        };
        SdkError::Timeout(detail)
    } else if lower.contains("nir_cancelled") || lower.contains("cancelled") {
        SdkError::Cancelled(format!("decompilation cancelled: {message}"))
    } else {
        SdkError::Decompilation(message)
    }
}

fn decompile_stack_size() -> usize {
    const DEFAULT_MB: usize = 32;
    std::env::var("FISSION_RUST_DECOMP_STACK_MB")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(DEFAULT_MB)
        .clamp(8, 256)
        * 1024
        * 1024
}

pub(crate) fn decompile_worker_count() -> usize {
    std::env::var("FISSION_RUST_DECOMP_WORKERS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|count| count.get())
                .unwrap_or(4)
        })
        .clamp(1, 64)
}

/// Lazily created reusable decompiler worker pool with large worker stacks.
/// Keeping the pool alive avoids spawning a fresh native thread for each
/// function; the 32 MiB default matches the CLI stack budget.
fn decompile_pool() -> SdkResult<&'static ThreadPool> {
    static POOL: OnceLock<Result<ThreadPool, String>> = OnceLock::new();
    POOL.get_or_init(|| {
        ThreadPoolBuilder::new()
            .num_threads(decompile_worker_count())
            .stack_size(decompile_stack_size())
            .thread_name(|index| format!("fission-decompile-{index}"))
            .build()
            .map_err(|error| format!("could not start decompiler worker pool: {error}"))
    })
    .as_ref()
    .map_err(|message| SdkError::Internal(message.clone()))
}

/// Run one decompilation job on the current pool worker thread. The session
/// permit is acquired before entering the cancellation scope; waiters check
/// the token while blocked on the session gate.
#[allow(clippy::too_many_arguments)]
fn decompile_target_job(
    inner: &BinaryInner,
    binary: &LoadedBinary,
    facts: &FactStore,
    options: &AnalysisOptions,
    cancellation_token: Option<&EngineCancellationToken>,
    target_address: u64,
    function_name: &str,
    size: u64,
) -> SdkResult<DecompilationData> {
    let _permit = inner.acquire_decompile_permit(cancellation_token)?;
    check_cancellation(cancellation_token)?;
    with_optional_cancellation_scope(cancellation_token, || {
        decompile_target_inner(binary, facts, options, target_address, function_name, size)
    })
}

/// Run one render on the reusable large-stack worker pool.
#[allow(clippy::too_many_arguments)]
fn decompile_target(
    inner: &BinaryInner,
    binary: &LoadedBinary,
    facts: &FactStore,
    options: &AnalysisOptions,
    cancellation_token: Option<&EngineCancellationToken>,
    target_address: u64,
    function_name: &str,
    size: u64,
) -> SdkResult<DecompilationData> {
    let cancellation_token = cancellation_token.cloned();
    decompile_pool()?.install(|| {
        decompile_target_job(
            inner,
            binary,
            facts,
            options,
            cancellation_token.as_ref(),
            target_address,
            function_name,
            size,
        )
    })
}

#[cfg(not(feature = "test-hooks"))]
fn test_block_enter() {}

#[cfg(feature = "test-hooks")]
struct TestBlockState {
    blocking: bool,
    released: bool,
    entered: usize,
}

#[cfg(feature = "test-hooks")]
static TEST_BLOCK: Mutex<TestBlockState> = Mutex::new(TestBlockState {
    blocking: false,
    released: true,
    entered: 0,
});
#[cfg(feature = "test-hooks")]
static TEST_BLOCK_WAKE: Condvar = Condvar::new();

#[cfg(feature = "test-hooks")]
fn lock_test_block() -> std::sync::MutexGuard<'static, TestBlockState> {
    TEST_BLOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(feature = "test-hooks")]
fn test_block_enter() {
    let mut state = lock_test_block();
    if !state.blocking {
        return;
    }
    state.entered += 1;
    TEST_BLOCK_WAKE.notify_all();
    while state.blocking && !state.released {
        state = TEST_BLOCK_WAKE
            .wait(state)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }
}

/// Internal test hook: block decompilation jobs after they hold a session
/// permit. Not part of the public Python API.
#[cfg(feature = "test-hooks")]
pub(crate) fn test_arm_block() {
    let mut state = lock_test_block();
    state.blocking = true;
    state.released = false;
    state.entered = 0;
    TEST_BLOCK_WAKE.notify_all();
}

/// Internal test hook: release blocked decompilation jobs.
#[cfg(feature = "test-hooks")]
pub(crate) fn test_release_block() {
    let mut state = lock_test_block();
    state.blocking = false;
    state.released = true;
    TEST_BLOCK_WAKE.notify_all();
}

/// Internal test hook: wait until at least `count` decompilation jobs reached
/// the test block or the timeout expires.
#[cfg(feature = "test-hooks")]
pub(crate) fn test_wait_for_entry(count: usize, timeout_ms: u64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut state = lock_test_block();
    loop {
        if state.entered >= count {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let (next, _) = TEST_BLOCK_WAKE
            .wait_timeout(state, deadline.saturating_duration_since(now))
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state = next;
    }
}

fn decompile_target_inner(
    binary: &LoadedBinary,
    facts: &FactStore,
    options: &AnalysisOptions,
    target_address: u64,
    function_name: &str,
    size: u64,
) -> SdkResult<DecompilationData> {
    test_block_enter();
    let output_language = options.parsed_language()?;
    if !output_language_available(output_language) {
        return Err(SdkError::Decompilation(format!(
            "output language `{}` is not available in this build",
            output_language.as_str()
        )));
    }

    let mut config = RustSleighDecompileConfig::cli_defaults();
    config.output_language = output_language;
    config.nir_timeout_ms = options.decompile_timeout_ms.filter(|ms| *ms > 0);

    let result = decompile_with_rust_sleigh_with_facts(
        binary,
        facts,
        target_address,
        function_name,
        &config,
        options.max_function_size,
        options.max_instructions,
    )
    .map_err(|message| map_decompilation_error(message, options.decompile_timeout_ms))?;

    let (code_prehir, variables, line_mappings, globals, frame, declared_callees) =
        match &result.render_output {
            Some(output) => {
                let code_prehir = if options.prehir {
                    output.prehir.as_ref().map(print_prehir_function)
                } else {
                    None
                };
                let variables = output
                    .recovered_variables
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .map(Variable::from)
                    .collect();
                let line_mappings = output.line_mappings.iter().map(LineMapping::from).collect();
                let globals = output
                    .printed_globals
                    .iter()
                    .map(|global| Global {
                        name: global.name.clone(),
                        type_name: global.type_name(),
                        address: global.address,
                    })
                    .collect();
                let mut frame = output
                    .stack_slot_cfa_offsets
                    .iter()
                    .map(|(name, offset)| FrameSlot {
                        name: name.clone(),
                        cfa_offset: *offset,
                    })
                    .collect::<Vec<_>>();
                frame.sort_by(|a, b| {
                    a.cfa_offset
                        .cmp(&b.cfa_offset)
                        .then_with(|| a.name.cmp(&b.name))
                });
                let declared_callees = output.declared_callees.iter().cloned().collect();
                (
                    code_prehir,
                    variables,
                    line_mappings,
                    globals,
                    frame,
                    declared_callees,
                )
            }
            None => (
                None,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ),
        };

    let preview_build_stats = result
        .build_stats
        .as_ref()
        .and_then(|stats| serde_json::to_value(stats).ok());
    let preview_hint_stats = result
        .hint_stats
        .as_ref()
        .and_then(|stats| serde_json::to_value(stats).ok());

    Ok(DecompilationData {
        address: target_address,
        address_hex: format!("0x{target_address:x}"),
        name: function_name.to_string(),
        size,
        code: result.code,
        engine_used: "rust_sleigh".to_string(),
        fell_back: result.fell_back,
        fallback_reason: result.fallback_reason,
        code_language: output_language.as_str().to_string(),
        code_prehir,
        variables,
        line_mappings,
        globals,
        frame,
        declared_callees,
        preview_build_stats,
        preview_hint_stats,
    })
}

fn resolve_target(binary: &LoadedBinary, address: u64) -> SdkResult<(u64, String, u64)> {
    if let Some(function) = binary.function_at(address) {
        return Ok((
            function.address,
            function.display_name().into_owned(),
            function.size,
        ));
    }
    // Match the CLI: an address that names no known function is rendered as a
    // synthetic `sub_<addr>` function, provided it lies in a mapped section.
    if binary.section_containing_for_execution(address).is_none() {
        return Err(SdkError::InvalidAddress(format!(
            "address 0x{address:x} is not in any section"
        )));
    }
    Ok((address, FunctionInfo::generic_name(address), 0))
}

/// Decompile the function containing `address`, reusing session caches.
pub(crate) fn decompile_one(
    inner: &BinaryInner,
    address: u64,
    cancellation_token: Option<&EngineCancellationToken>,
) -> SdkResult<Arc<DecompilationData>> {
    let snapshot = inner.snapshot()?;
    snapshot.options.validate()?;
    check_cancellation(cancellation_token)?;
    let (target_address, name, size) = resolve_target(&snapshot.binary, address)?;
    if let Some(cached) = inner.cached_decompilation(target_address, snapshot.generation) {
        check_cancellation(cancellation_token)?;
        return Ok(cached);
    }
    let facts = inner.facts(
        &snapshot.binary,
        false,
        snapshot.generation,
        &snapshot.options,
        cancellation_token,
    );
    check_cancellation(cancellation_token)?;
    let data = Arc::new(decompile_target(
        inner,
        &snapshot.binary,
        facts.as_ref(),
        &snapshot.options,
        cancellation_token,
        target_address,
        &name,
        size,
    )?);
    check_cancellation(cancellation_token)?;
    inner.store_decompilation(
        target_address,
        Arc::clone(&data),
        snapshot.generation,
        &snapshot.options,
        cancellation_token,
    );
    Ok(data)
}

fn decompile_many_with_snapshot(
    inner: &BinaryInner,
    snapshot: &OperationSnapshot,
    addresses: &[u64],
    parallel: Option<bool>,
    cancellation_token: Option<&EngineCancellationToken>,
) -> SdkResult<Vec<Arc<DecompilationData>>> {
    snapshot.options.validate()?;
    check_cancellation(cancellation_token)?;
    let use_parallel = parallel.unwrap_or(snapshot.options.parallel_decompilation);

    enum Job {
        Cached(Arc<DecompilationData>),
        Pending(u64, String, u64),
    }

    let jobs = addresses
        .iter()
        .map(|&address| {
            let resolved = resolve_target(&snapshot.binary, address)?;
            if let Some(cached) = inner.cached_decompilation(resolved.0, snapshot.generation) {
                Ok(Job::Cached(cached))
            } else {
                Ok(Job::Pending(resolved.0, resolved.1, resolved.2))
            }
        })
        .collect::<SdkResult<Vec<_>>>()?;
    check_cancellation(cancellation_token)?;

    let pending = jobs
        .iter()
        .filter_map(|job| match job {
            Job::Pending(address, name, size) => Some((*address, name.clone(), *size)),
            Job::Cached(_) => None,
        })
        .collect::<Vec<_>>();

    let facts = if pending.is_empty() {
        None
    } else {
        Some(inner.facts(
            &snapshot.binary,
            pending.len() > 1,
            snapshot.generation,
            &snapshot.options,
            cancellation_token,
        ))
    };
    check_cancellation(cancellation_token)?;

    let computed = if let Some(facts) = &facts {
        if use_parallel && pending.len() > 1 {
            decompile_pool()?.install(|| {
                pending
                    .par_iter()
                    .map(|(address, name, size)| {
                        decompile_target_job(
                            inner,
                            &snapshot.binary,
                            facts.as_ref(),
                            &snapshot.options,
                            cancellation_token,
                            *address,
                            name,
                            *size,
                        )
                    })
                    .collect::<Vec<_>>()
            })
        } else {
            pending
                .iter()
                .map(|(address, name, size)| {
                    decompile_target(
                        inner,
                        &snapshot.binary,
                        facts.as_ref(),
                        &snapshot.options,
                        cancellation_token,
                        *address,
                        name,
                        *size,
                    )
                })
                .collect::<Vec<_>>()
        }
    } else {
        Vec::new()
    };

    // Batch policy: compute and validate every pending result before committing
    // any of them to the cache. A cancelled or failed batch caches nothing new.
    let mut pending_results = Vec::with_capacity(pending.len());
    for result in computed {
        pending_results.push(Arc::new(result?));
    }
    check_cancellation(cancellation_token)?;
    for data in &pending_results {
        inner.store_decompilation(
            data.address,
            Arc::clone(data),
            snapshot.generation,
            &snapshot.options,
            cancellation_token,
        );
    }

    let mut pending_results = pending_results.into_iter();
    let mut results = Vec::with_capacity(jobs.len());
    for job in jobs {
        match job {
            Job::Cached(cached) => results.push(cached),
            Job::Pending(..) => {
                let data = pending_results.next().ok_or_else(|| {
                    SdkError::Internal("decompilation result accounting mismatch".to_string())
                })?;
                results.push(data);
            }
        }
    }
    Ok(results)
}

/// Decompile a selection of functions, optionally in parallel.
pub(crate) fn decompile_many(
    inner: &BinaryInner,
    addresses: &[u64],
    parallel: Option<bool>,
    cancellation_token: Option<&EngineCancellationToken>,
) -> SdkResult<Vec<Arc<DecompilationData>>> {
    let snapshot = inner.snapshot()?;
    decompile_many_with_snapshot(inner, &snapshot, addresses, parallel, cancellation_token)
}

/// Decompile every discovered function (or up to `limit`).
pub(crate) fn decompile_all(
    inner: &BinaryInner,
    limit: Option<usize>,
    parallel: Option<bool>,
    cancellation_token: Option<&EngineCancellationToken>,
) -> SdkResult<Vec<Arc<DecompilationData>>> {
    let snapshot = inner.snapshot()?;
    check_cancellation(cancellation_token)?;
    let include_nonuser = snapshot.options.include_nonuser_functions;
    let addresses = canonical_functions_sorted(&snapshot.binary)
        .into_iter()
        .filter(|function| {
            include_nonuser
                || (!function.is_import
                    && !function.is_thunk_like
                    && !is_runtime_wrapper_zero_size(function))
        })
        .map(|function| function.address)
        .take(limit.unwrap_or(usize::MAX))
        .collect::<Vec<_>>();
    decompile_many_with_snapshot(inner, &snapshot, &addresses, parallel, cancellation_token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_and_cancellation_errors_are_distinct() {
        let timeout = map_decompilation_error(
            "nir_timeout: Fission NIR pipeline timed out (decode)".to_string(),
            Some(250),
        );
        assert_eq!(timeout.kind(), "timeout");
        assert!(matches!(timeout, SdkError::Timeout(_)));

        let cancelled = map_decompilation_error(
            "nir_cancelled: Fission NIR pipeline cancelled (decode)".to_string(),
            Some(250),
        );
        assert_eq!(cancelled.kind(), "cancelled");
        assert!(matches!(cancelled, SdkError::Cancelled(_)));

        assert!(matches!(
            map_decompilation_error("preview_timeout: worker timed out".to_string(), None),
            SdkError::Timeout(_)
        ));
        assert!(matches!(
            map_decompilation_error("worker cancelled: nir_cancelled".to_string(), None),
            SdkError::Cancelled(_)
        ));
    }
}
