//! Python-facing result types and analysis options.
//!
//! Every model object is a small `#[pyclass]` value object backed by plain
//! Rust data. All analysis happens in Rust; Python only receives these
//! structured objects (never strings that need to be parsed back).

use pyo3::IntoPyObjectExt;
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyBytes, PyDict, PyList};
use serde::Serialize;
use serde_json::Value;
use serde_json::ser::{PrettyFormatter, Serializer as JsonSerializer};

use crate::engine::{LoadedBinary, OutputLanguage};
use crate::error::{SdkError, SdkResult};

/// Recursively convert a `serde_json::Value` into Python objects.
pub(crate) fn json_to_py(py: Python<'_>, value: &Value) -> PyResult<Py<PyAny>> {
    match value {
        Value::Null => Ok(py.None()),
        Value::Bool(v) => (*v).into_py_any(py),
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                value.into_py_any(py)
            } else if let Some(value) = number.as_u64() {
                value.into_py_any(py)
            } else {
                number.as_f64().unwrap_or(f64::NAN).into_py_any(py)
            }
        }
        Value::String(value) => value.as_str().into_py_any(py),
        Value::Array(items) => {
            let list = PyList::empty(py);
            for item in items {
                list.append(json_to_py(py, item)?)?;
            }
            Ok(list.into_any().unbind())
        }
        Value::Object(map) => {
            let dict = PyDict::new(py);
            for (key, value) in map {
                dict.set_item(key.as_str(), json_to_py(py, value)?)?;
            }
            Ok(dict.into_any().unbind())
        }
    }
}

/// Serialize a model object into Python `dict`/`list`/scalar objects.
pub(crate) fn value_to_py<T: Serialize>(py: Python<'_>, value: &T) -> PyResult<Py<PyAny>> {
    let json = serde_json::to_value(value)
        .map_err(|error| SdkError::Serialization(error.to_string()).into_pyerr())?;
    json_to_py(py, &json)
}

/// Serialize a model object to JSON text, optionally pretty-printed.
pub(crate) fn serialize_json<T: Serialize + ?Sized>(
    value: &T,
    indent: Option<usize>,
) -> SdkResult<String> {
    match indent {
        None => {
            serde_json::to_string(value).map_err(|error| SdkError::Serialization(error.to_string()))
        }
        Some(width) if width > 0 => {
            let spaces = vec![b' '; width];
            let formatter = PrettyFormatter::with_indent(&spaces);
            let mut buffer = Vec::new();
            let mut serializer = JsonSerializer::with_formatter(&mut buffer, formatter);
            value
                .serialize(&mut serializer)
                .map_err(|error| SdkError::Serialization(error.to_string()))?;
            String::from_utf8(buffer).map_err(|error| SdkError::Serialization(error.to_string()))
        }
        Some(_) => {
            serde_json::to_string(value).map_err(|error| SdkError::Serialization(error.to_string()))
        }
    }
}

/// Parse an address supplied as an integer, a `0x` hex string, a decimal
/// string, or an object with an integer `.address` attribute.
pub(crate) fn parse_address(value: &Bound<'_, PyAny>) -> SdkResult<u64> {
    if let Ok(address) = value.extract::<u64>() {
        return Ok(address);
    }
    if let Ok(text) = value.extract::<String>() {
        let trimmed = text.trim();
        let parsed = if let Some(hex) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
        {
            u64::from_str_radix(hex, 16)
        } else {
            trimmed.parse::<u64>()
        };
        return parsed.map_err(|_| {
            SdkError::InvalidAddress(format!(
                "`{text}` is not a valid address (expected an integer or a hexadecimal string)"
            ))
        });
    }
    if let Ok(address_attr) = value.getattr("address")
        && let Ok(address) = address_attr.extract::<u64>()
    {
        return Ok(address);
    }
    Err(SdkError::InvalidAddress(
        "expected an address as an integer, a string such as \"0x401000\", or an object with .address".to_string(),
    ))
}

/// Options that affect loading only and cannot be changed after a session starts.
#[pyclass(name = "LoadOptions", module = "fission._native")]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LoadOptions {
    /// Analyse packed files as-is instead of statically unpacking them.
    #[pyo3(get, set)]
    pub no_unpack: bool,
}

#[pymethods]
impl LoadOptions {
    #[new]
    #[pyo3(signature = (no_unpack = false))]
    fn new(no_unpack: bool) -> Self {
        Self { no_unpack }
    }

    fn copy(&self) -> Self {
        self.clone()
    }

    fn to_dict(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        value_to_py(py, self)
    }

    #[pyo3(signature = (indent=None))]
    fn to_json(&self, indent: Option<usize>) -> PyResult<String> {
        serialize_json(self, indent).map_err(SdkError::into_pyerr)
    }

    fn __repr__(&self) -> String {
        format!("LoadOptions(no_unpack={})", self.no_unpack)
    }

    fn __eq__(&self, other: &Self) -> bool {
        self == other
    }
}

/// Runtime options controlling decompilation, IR/CFG queries and caching.
///
/// Loading-only settings such as `no_unpack` live on [`LoadOptions`].
#[pyclass(name = "AnalysisOptions", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AnalysisOptions {
    /// Include import stubs and thunks in function listings.
    #[pyo3(get, set)]
    pub include_nonuser_functions: bool,
    /// Wall-clock watchdog for one decompilation, in milliseconds. `None` or
    /// `0` disables the watchdog; deterministic work limits still apply.
    #[pyo3(get, set)]
    pub decompile_timeout_ms: Option<u64>,
    /// Decompiler output syntax: `"c"`, `"go"`, or `"rust"`.
    #[pyo3(get, set)]
    pub output_language: String,
    /// Also capture and return the flattened PreHIR body.
    #[pyo3(get, set)]
    pub prehir: bool,
    /// Optional decode window cap in bytes for decompilation.
    #[pyo3(get, set)]
    pub max_function_size: Option<u32>,
    /// Optional instruction budget for decompilation.
    #[pyo3(get, set)]
    pub max_instructions: Option<u32>,
    /// Default instruction count for `Binary.disassemble`.
    #[pyo3(get, set)]
    pub disassembly_count: usize,
    /// Run `decompile_all` across worker threads.
    #[pyo3(get, set)]
    pub parallel_decompilation: bool,
    /// Keep built p-code IR in the session cache.
    #[pyo3(get, set)]
    pub cache_ir: bool,
    /// Keep the per-binary `FactStore` in the session cache.
    #[pyo3(get, set)]
    pub cache_facts: bool,
    /// Keep decompilation results in the session cache.
    #[pyo3(get, set)]
    pub cache_decompilation: bool,
    /// Maximum number of concurrent decompilation jobs; `None` uses the
    /// dedicated worker pool size (normally available CPU parallelism).
    #[pyo3(get, set)]
    pub max_parallel_decompilations: Option<usize>,
    /// Maximum number of entries kept in each derived-result cache.
    #[pyo3(get, set)]
    pub max_cache_entries: Option<usize>,
    /// Approximate maximum byte budget shared by derived-result caches.
    #[pyo3(get, set)]
    pub max_cache_bytes: Option<usize>,
}

impl Default for AnalysisOptions {
    fn default() -> Self {
        Self {
            include_nonuser_functions: false,
            decompile_timeout_ms: None,
            output_language: "c".to_string(),
            prehir: false,
            max_function_size: None,
            max_instructions: None,
            disassembly_count: 16,
            parallel_decompilation: true,
            cache_ir: true,
            cache_facts: true,
            cache_decompilation: true,
            max_parallel_decompilations: None,
            max_cache_entries: Some(256),
            max_cache_bytes: Some(64 * 1024 * 1024),
        }
    }
}

impl AnalysisOptions {
    /// Validate values that are only checked when an operation uses them.
    pub(crate) fn validate(&self) -> SdkResult<()> {
        let language = self.output_language.trim().to_ascii_lowercase();
        if !matches!(language.as_str(), "c" | "go" | "rust") {
            return Err(SdkError::InvalidOption(format!(
                "output_language must be one of 'c', 'go', or 'rust' (got '{}')",
                self.output_language
            )));
        }
        if self.disassembly_count == 0 {
            return Err(SdkError::InvalidOption(
                "disassembly_count must be greater than zero".to_string(),
            ));
        }
        if let Some(limit) = self.max_function_size
            && limit == 0
        {
            return Err(SdkError::InvalidOption(
                "max_function_size must be greater than zero when set".to_string(),
            ));
        }
        if let Some(limit) = self.max_instructions
            && limit == 0
        {
            return Err(SdkError::InvalidOption(
                "max_instructions must be greater than zero when set".to_string(),
            ));
        }
        if self.max_parallel_decompilations == Some(0) {
            return Err(SdkError::InvalidOption(
                "max_parallel_decompilations must be greater than zero when set".to_string(),
            ));
        }
        if self.max_cache_entries == Some(0) {
            return Err(SdkError::InvalidOption(
                "max_cache_entries must be greater than zero when set".to_string(),
            ));
        }
        if self.max_cache_bytes == Some(0) {
            return Err(SdkError::InvalidOption(
                "max_cache_bytes must be greater than zero when set".to_string(),
            ));
        }
        Ok(())
    }

    pub(crate) fn parsed_language(&self) -> SdkResult<OutputLanguage> {
        let language = self.output_language.trim().to_ascii_lowercase();
        OutputLanguage::parse(&language).ok_or_else(|| {
            SdkError::InvalidOption(format!(
                "output_language must be one of 'c', 'go', or 'rust' (got '{}')",
                self.output_language
            ))
        })
    }
}

#[pymethods]
impl AnalysisOptions {
    #[new]
    #[pyo3(signature = (
        include_nonuser_functions = false,
        decompile_timeout_ms = None,
        output_language = "c".to_string(),
        prehir = false,
        max_function_size = None,
        max_instructions = None,
        disassembly_count = 16,
        parallel_decompilation = true,
        cache_ir = true,
        cache_facts = true,
        cache_decompilation = true,
        timeout_ms = None,
        language = None,
        max_cache_entries = Some(256),
        max_cache_bytes = Some(67_108_864),
        max_parallel_decompilations = None,
    ))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        include_nonuser_functions: bool,
        decompile_timeout_ms: Option<u64>,
        output_language: String,
        prehir: bool,
        max_function_size: Option<u32>,
        max_instructions: Option<u32>,
        disassembly_count: usize,
        parallel_decompilation: bool,
        cache_ir: bool,
        cache_facts: bool,
        cache_decompilation: bool,
        timeout_ms: Option<u64>,
        language: Option<String>,
        max_cache_entries: Option<usize>,
        max_cache_bytes: Option<usize>,
        max_parallel_decompilations: Option<usize>,
    ) -> Self {
        Self {
            include_nonuser_functions,
            decompile_timeout_ms: timeout_ms.or(decompile_timeout_ms),
            output_language: language.unwrap_or(output_language),
            prehir,
            max_function_size,
            max_instructions,
            disassembly_count,
            parallel_decompilation,
            cache_ir,
            cache_facts,
            cache_decompilation,
            max_parallel_decompilations,
            max_cache_entries,
            max_cache_bytes,
        }
    }

    /// Alias for `decompile_timeout_ms` matching the CLI flag name.
    #[getter]
    fn timeout_ms(&self) -> Option<u64> {
        self.decompile_timeout_ms
    }

    #[setter]
    fn set_timeout_ms(&mut self, value: Option<u64>) {
        self.decompile_timeout_ms = value;
    }

    /// Alias for `output_language`.
    #[getter]
    fn language(&self) -> &str {
        &self.output_language
    }

    #[setter]
    fn set_language(&mut self, value: String) {
        self.output_language = value;
    }

    /// Validate the options, raising `InvalidOptionError` when invalid.
    fn validate_py(&self) -> PyResult<()> {
        self.validate().map_err(SdkError::into_pyerr)
    }

    /// Return an independent copy of these options.
    fn copy(&self) -> Self {
        self.clone()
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
            "AnalysisOptions(include_nonuser_functions={}, decompile_timeout_ms={:?}, output_language={:?}, prehir={}, parallel_decompilation={})",
            self.include_nonuser_functions,
            self.decompile_timeout_ms,
            self.output_language,
            self.prehir,
            self.parallel_decompilation
        )
    }

    fn __eq__(&self, other: &Self) -> bool {
        self == other
    }
}

/// A section of the loaded image.
#[pyclass(name = "Section", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Section {
    #[pyo3(get)]
    pub name: String,
    #[pyo3(get)]
    pub virtual_address: u64,
    #[pyo3(get)]
    pub virtual_size: u64,
    #[pyo3(get)]
    pub file_offset: u64,
    #[pyo3(get)]
    pub file_size: u64,
    #[pyo3(get)]
    pub is_executable: bool,
    #[pyo3(get)]
    pub is_readable: bool,
    #[pyo3(get)]
    pub is_writable: bool,
}

#[pymethods]
impl Section {
    #[getter]
    fn address(&self) -> u64 {
        self.virtual_address
    }

    #[getter]
    fn size(&self) -> u64 {
        self.virtual_size
    }

    #[getter]
    fn end_address(&self) -> u64 {
        self.virtual_address.saturating_add(self.virtual_size)
    }

    /// Permissions as an `rwx`-style string.
    #[getter]
    fn permissions(&self) -> String {
        let mut out = String::with_capacity(3);
        out.push(if self.is_readable { 'r' } else { '-' });
        out.push(if self.is_writable { 'w' } else { '-' });
        out.push(if self.is_executable { 'x' } else { '-' });
        out
    }

    /// Whether this section maps `address`.
    fn contains(&self, address: &Bound<'_, PyAny>) -> PyResult<bool> {
        let address = parse_address(address).map_err(SdkError::into_pyerr)?;
        let size = if self.virtual_size > 0 {
            self.virtual_size
        } else {
            self.file_size
        };
        Ok(size > 0 && address >= self.virtual_address && address - self.virtual_address < size)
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
            "Section(name={:?}, address=0x{:x}, size=0x{:x}, permissions={:?})",
            self.name,
            self.virtual_address,
            self.virtual_size,
            self.permissions()
        )
    }
}

/// A discovered function or imported symbol.
#[pyclass(name = "Function", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Function {
    #[pyo3(get)]
    pub address: u64,
    #[pyo3(get)]
    pub name: String,
    #[pyo3(get)]
    pub size: u64,
    #[pyo3(get)]
    pub is_import: bool,
    #[pyo3(get)]
    pub is_export: bool,
    #[pyo3(get)]
    pub is_thunk: bool,
    #[pyo3(get)]
    pub is_generic_name: bool,
    #[pyo3(get)]
    pub origin: Option<String>,
    #[pyo3(get)]
    pub kind: Option<String>,
    #[pyo3(get)]
    pub source_section: Option<String>,
    #[pyo3(get)]
    pub external_library: Option<String>,
    #[pyo3(get)]
    pub thunk_target: Option<u64>,
    #[pyo3(get)]
    pub isa_mode: Option<String>,
}

#[pymethods]
impl Function {
    #[getter]
    fn address_hex(&self) -> String {
        format!("0x{:x}", self.address)
    }

    #[getter]
    fn end_address(&self) -> u64 {
        self.address.saturating_add(self.size)
    }

    /// Whether `address` lies inside this function's recorded range.
    fn contains(&self, address: &Bound<'_, PyAny>) -> PyResult<bool> {
        let address = parse_address(address).map_err(SdkError::into_pyerr)?;
        Ok(self.size > 0 && address >= self.address && address - self.address < self.size)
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
            "Function(name={:?}, address=0x{:x}, size={}, is_import={}, is_export={})",
            self.name, self.address, self.size, self.is_import, self.is_export
        )
    }

    fn __str__(&self) -> String {
        self.name.clone()
    }
}

/// A loader symbol (code label, data symbol, import slot, global, or alias).
#[pyclass(name = "Symbol", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Symbol {
    #[pyo3(get)]
    pub address: u64,
    #[pyo3(get)]
    pub name: String,
    #[pyo3(get)]
    pub kind: String,
    #[pyo3(get)]
    pub origin: Option<String>,
}

#[pymethods]
impl Symbol {
    #[getter]
    fn address_hex(&self) -> String {
        format!("0x{:x}", self.address)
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
            "Symbol(name={:?}, address=0x{:x}, kind={:?})",
            self.name, self.address, self.kind
        )
    }
}

/// One decoded instruction.
#[pyclass(name = "Instruction", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Instruction {
    #[pyo3(get)]
    pub address: u64,
    #[pyo3(get)]
    pub bytes_hex: String,
    #[pyo3(get)]
    pub text: String,
    #[pyo3(get)]
    pub size: usize,
    #[pyo3(get)]
    pub target_address: Option<u64>,
    #[pyo3(get)]
    pub refers_to: Option<String>,
    #[pyo3(get)]
    pub source: Option<String>,
}

impl Instruction {
    pub(crate) fn from_decoded(decoded: &crate::engine::DecodedInstruction) -> Self {
        let bytes_hex = decoded
            .bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<Vec<_>>()
            .join(" ");
        Self {
            address: decoded.address,
            size: decoded.bytes.len(),
            bytes_hex,
            text: decoded.instruction_text(),
            target_address: decoded.direct_target,
            refers_to: None,
            source: None,
        }
    }
}

#[pymethods]
impl Instruction {
    #[getter]
    fn address_hex(&self) -> String {
        format!("0x{:x}", self.address)
    }

    /// Raw instruction bytes.
    #[getter]
    fn bytes(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let raw = self
            .bytes_hex
            .split_whitespace()
            .filter_map(|byte| u8::from_str_radix(byte, 16).ok())
            .collect::<Vec<_>>();
        Ok(PyBytes::new(py, &raw).into_any().unbind())
    }

    #[getter]
    fn raw_bytes(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        self.bytes(py)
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
            "Instruction(address=0x{:x}, bytes={:?}, text={:?})",
            self.address, self.bytes_hex, self.text
        )
    }
}

/// Loaded-binary and architecture metadata.
#[pyclass(name = "BinaryInfo", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BinaryInfo {
    #[pyo3(get)]
    pub path: String,
    #[pyo3(get)]
    pub format: String,
    #[pyo3(get)]
    pub arch: String,
    #[pyo3(get)]
    pub processor: String,
    #[pyo3(get)]
    pub bits: u8,
    #[pyo3(get)]
    pub endian: Option<String>,
    #[pyo3(get)]
    pub variant: Option<String>,
    #[pyo3(get)]
    pub abi: Option<String>,
    #[pyo3(get)]
    pub entry_point: u64,
    #[pyo3(get)]
    pub image_base: u64,
    #[pyo3(get)]
    pub entry: String,
    #[pyo3(get)]
    pub image_base_hex: String,
    #[pyo3(get)]
    pub section_count: usize,
    #[pyo3(get)]
    pub function_count: usize,
    #[pyo3(get)]
    pub import_count: usize,
    #[pyo3(get)]
    pub export_count: usize,
    #[pyo3(get)]
    pub hash: String,
    #[pyo3(get)]
    pub size: usize,
    #[pyo3(get)]
    pub language: Option<String>,
    #[pyo3(get)]
    pub compiler: Option<String>,
    #[pyo3(get)]
    pub unpacked_from: Option<String>,
    #[pyo3(get)]
    pub engine_version: String,
    #[pyo3(get)]
    pub engine_commit: String,
    pub sections: Vec<Section>,
}

#[pymethods]
impl BinaryInfo {
    /// All mapped sections, in image order.
    fn sections(&self, py: Python<'_>) -> PyResult<Vec<Py<Section>>> {
        self.sections
            .iter()
            .cloned()
            .map(|section| Py::new(py, section))
            .collect()
    }

    #[getter]
    fn is_64bit(&self) -> bool {
        self.bits == 64
    }

    #[getter]
    fn entry_hex(&self) -> &str {
        &self.entry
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
            "BinaryInfo(path={:?}, format={:?}, arch={:?}, bits={}, entry=0x{:x}, functions={})",
            self.path, self.format, self.arch, self.bits, self.entry_point, self.function_count
        )
    }
}

/// Snapshot of a session's cache state and limits.
#[pyclass(name = "CacheInfo", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CacheInfo {
    #[pyo3(get)]
    pub closed: bool,
    #[pyo3(get)]
    pub binary_released: bool,
    #[pyo3(get)]
    pub functions_cached: bool,
    #[pyo3(get)]
    pub facts_cached: bool,
    #[pyo3(get)]
    pub ir_entries: usize,
    #[pyo3(get)]
    pub ir_bytes: usize,
    #[pyo3(get)]
    pub ir_hits: u64,
    #[pyo3(get)]
    pub ir_misses: u64,
    #[pyo3(get)]
    pub decompilation_entries: usize,
    #[pyo3(get)]
    pub decompilation_bytes: usize,
    #[pyo3(get)]
    pub decompilation_hits: u64,
    #[pyo3(get)]
    pub decompilation_misses: u64,
    #[pyo3(get)]
    pub estimated_bytes: usize,
    #[pyo3(get)]
    pub max_entries: Option<usize>,
    #[pyo3(get)]
    pub max_bytes: Option<usize>,
    /// Generation of the `(options, generation)` config snapshot.
    #[pyo3(get)]
    pub option_generation: u64,
    /// Decompilation jobs currently executing (including across concurrent
    /// Python calls on the same session).
    #[pyo3(get)]
    pub active_decompilations: usize,
    /// Highest simultaneous active decompilation count observed in this session.
    #[pyo3(get)]
    pub peak_active_decompilations: usize,
}

#[pymethods]
impl CacheInfo {
    fn to_dict(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        value_to_py(py, self)
    }

    #[pyo3(signature = (indent=None))]
    fn to_json(&self, indent: Option<usize>) -> PyResult<String> {
        serialize_json(self, indent).map_err(SdkError::into_pyerr)
    }

    fn __repr__(&self) -> String {
        format!(
            "CacheInfo(ir_entries={}, decompilation_entries={}, estimated_bytes={}, closed={}, binary_released={}, option_generation={}, active_decompilations={}, peak_active_decompilations={})",
            self.ir_entries,
            self.decompilation_entries,
            self.estimated_bytes,
            self.closed,
            self.binary_released,
            self.option_generation,
            self.active_decompilations,
            self.peak_active_decompilations
        )
    }
}

/// Convert the binary's architecture descriptor to the short SDK name.
pub(crate) fn architecture_name(binary: &LoadedBinary) -> (String, String, u8) {
    if let Some(arch) = &binary.architecture {
        let name = match arch.processor.as_str() {
            "AARCH64" => "arm64".to_string(),
            "ARM" => "arm".to_string(),
            "x86" if arch.bitness == 64 => "x86_64".to_string(),
            "x86" => "x86".to_string(),
            other => other.to_ascii_lowercase(),
        };
        (name, arch.processor.clone(), arch.bitness)
    } else {
        (
            "unknown".to_string(),
            "unknown".to_string(),
            if binary.is_64bit { 64 } else { 32 },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_options_are_valid() {
        assert!(AnalysisOptions::default().validate().is_ok());
    }

    #[test]
    fn invalid_output_language_is_rejected() {
        let options = AnalysisOptions {
            output_language: "brainfuck".to_string(),
            ..AnalysisOptions::default()
        };
        assert!(matches!(
            options.validate(),
            Err(SdkError::InvalidOption(_))
        ));
    }

    #[test]
    fn zero_limits_are_rejected() {
        let zero_disasm = AnalysisOptions {
            disassembly_count: 0,
            ..AnalysisOptions::default()
        };
        assert!(zero_disasm.validate().is_err());

        let zero_bytes = AnalysisOptions {
            max_function_size: Some(0),
            ..AnalysisOptions::default()
        };
        assert!(zero_bytes.validate().is_err());

        let zero_parallel = AnalysisOptions {
            max_parallel_decompilations: Some(0),
            ..AnalysisOptions::default()
        };
        assert!(zero_parallel.validate().is_err());
    }

    #[test]
    fn serialization_indent_matches_requested_width() {
        let options = AnalysisOptions::default();
        let compact = serialize_json(&options, None).expect("compact json");
        let pretty = serialize_json(&options, Some(2)).expect("pretty json");
        assert!(!compact.contains('\n'));
        assert!(pretty.contains("\n  \"include_nonuser_functions\""));
    }
}
