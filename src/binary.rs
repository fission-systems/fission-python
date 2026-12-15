//! Binary loading, session ownership, and binary/symbol inventory.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use fission_decompiler::PcodeFunction;
use fission_loader::loader::function_view::{
    canonical_functions_sorted, canonical_view_counts, discovered_functions_sorted,
};
use fission_loader::loader::packers::unpack_static;
use fission_loader::loader::{FunctionInfo, LoadedBinary, LoaderSymbolKind};
use fission_static::analysis::decomp::facts::FactStore;
use fission_static::analysis::discover_functions_with_runtime;
use pyo3::prelude::*;
use pyo3::types::{PyByteArray, PyBytes};

use crate::analysis::{ControlFlowGraph, FunctionIR, generate_cfg, generate_ir};
use crate::decompiler::{
    Decompilation, DecompilationData, decompile_all as decompile_all_impl, decompile_many,
    decompile_one,
};
use crate::disassembler::{disassemble_function as disassemble_function_impl, disassemble_window};
use crate::error::{SdkError, SdkResult, format_chain, guard};
use crate::types::{
    AnalysisOptions, BinaryInfo, Function, Instruction, Section, Symbol, architecture_name,
    parse_address,
};

/// Per-session cached analysis state shared by all Python handles to one binary.
pub(crate) struct SessionState {
    pub(crate) binary: LoadedBinary,
    pub(crate) options: AnalysisOptions,
    pub(crate) path: String,
    pub(crate) input_size: usize,
    pub(crate) unpacked_from: Option<String>,
    pub(crate) info_cache: Option<BinaryInfo>,
    functions_cache: Option<(bool, Arc<Vec<Function>>)>,
    facts: Option<(bool, Arc<FactStore>)>,
    ir_cache: HashMap<u64, Arc<PcodeFunction>>,
    decomp_cache: HashMap<u64, Arc<DecompilationData>>,
}

impl SessionState {
    pub(crate) fn info(&mut self) -> BinaryInfo {
        if let Some(info) = &self.info_cache {
            return info.clone();
        }
        let info = build_binary_info(
            &self.binary,
            &self.path,
            self.input_size,
            self.unpacked_from.clone(),
        );
        self.info_cache = Some(info.clone());
        info
    }

    pub(crate) fn functions(&mut self) -> Arc<Vec<Function>> {
        let include_nonuser = self.options.include_nonuser_functions;
        if let Some((cached_include, functions)) = &self.functions_cache
            && *cached_include == include_nonuser
        {
            return Arc::clone(functions);
        }
        let functions = Arc::new(list_functions(&self.binary, include_nonuser));
        self.functions_cache = Some((include_nonuser, Arc::clone(&functions)));
        functions
    }

    /// Return a cached `FactStore`, building it on first use.
    pub(crate) fn facts(&mut self, scan_signatures: bool) -> SdkResult<Arc<FactStore>> {
        if self.options.cache_facts
            && let Some((cached_scan, facts)) = &self.facts
            && *cached_scan == scan_signatures
        {
            return Ok(Arc::clone(facts));
        }
        let facts = if scan_signatures {
            FactStore::from_binary(&self.binary)
        } else {
            FactStore::from_binary_without_signature_matches(&self.binary)
        };
        let facts = Arc::new(facts);
        if self.options.cache_facts {
            self.facts = Some((scan_signatures, Arc::clone(&facts)));
        }
        Ok(facts)
    }

    pub(crate) fn cached_ir(&self, address: u64) -> Option<Arc<PcodeFunction>> {
        self.ir_cache.get(&address).cloned()
    }

    pub(crate) fn cache_ir(&mut self, address: u64, pcode: Arc<PcodeFunction>) {
        if self.options.cache_ir {
            self.ir_cache.insert(address, pcode);
        }
    }

    pub(crate) fn cached_decompilation(&self, address: u64) -> Option<Arc<DecompilationData>> {
        if self.options.cache_decompilation {
            self.decomp_cache.get(&address).cloned()
        } else {
            None
        }
    }

    pub(crate) fn cache_decompilation(&mut self, address: u64, data: Arc<DecompilationData>) {
        if self.options.cache_decompilation {
            self.decomp_cache.insert(address, data);
        }
    }

    pub(crate) fn clear_derived_caches(&mut self) {
        self.functions_cache = None;
        self.decomp_cache.clear();
        if !self.options.cache_ir {
            self.ir_cache.clear();
        }
        if !self.options.cache_facts {
            self.facts = None;
        }
    }
}

pub(crate) struct BinaryInner {
    pub(crate) state: Mutex<SessionState>,
}

/// A loaded binary and its analysis session.
///
/// The same Rust session backs every method and can be shared safely across
/// Python threads: long operations release the GIL, and access to the session
/// is synchronized. Cloning a `Binary` in Python (`copy.copy`) returns another
/// handle to the same session rather than reloading the file.
#[pyclass(name = "Binary", module = "fission._native")]
#[derive(Clone)]
pub struct Binary {
    inner: Arc<BinaryInner>,
}

impl Binary {
    pub(crate) fn lock_state(&self) -> SdkResult<MutexGuard<'_, SessionState>> {
        self.inner
            .state
            .lock()
            .map_err(|_| SdkError::Internal("binary session lock was poisoned".to_string()))
    }

    pub(crate) fn with_state<T>(
        &self,
        f: impl FnOnce(&mut SessionState) -> SdkResult<T>,
    ) -> SdkResult<T> {
        let mut state = self.lock_state()?;
        f(&mut state)
    }

    fn from_loaded(
        binary: LoadedBinary,
        path: String,
        input_size: usize,
        unpacked_from: Option<String>,
        options: AnalysisOptions,
    ) -> Self {
        Self {
            inner: Arc::new(BinaryInner {
                state: Mutex::new(SessionState {
                    binary,
                    options,
                    path,
                    input_size,
                    unpacked_from,
                    info_cache: None,
                    functions_cache: None,
                    facts: None,
                    ir_cache: HashMap::new(),
                    decomp_cache: HashMap::new(),
                }),
            }),
        }
    }

    pub(crate) fn load_bytes(
        bytes: Vec<u8>,
        name: String,
        options: AnalysisOptions,
    ) -> SdkResult<Self> {
        options.validate()?;
        fission_core::resource_roots::require_runtime_resources()
            .map_err(|error| SdkError::Load(error.to_string()))?;

        let input_size = bytes.len();
        let (analysed_bytes, provenance, unpacked_from) = if options.no_unpack {
            (bytes, None, None)
        } else {
            match unpack_static(&bytes) {
                Ok(Some(derived)) => {
                    let provenance = derived.provenance;
                    let description = format!(
                        "{} {} ({} -> {} bytes)",
                        provenance.packer,
                        provenance.method,
                        provenance.packed_size,
                        provenance.derived_size
                    );
                    (derived.bytes, Some(provenance), Some(description))
                }
                Ok(None) | Err(_) => (bytes, None, None),
            }
        };

        let mut binary =
            LoadedBinary::from_bytes(analysed_bytes, name.clone()).map_err(|error| {
                SdkError::Load(format!(
                    "failed to parse binary `{name}`: {}",
                    format_chain(&error)
                ))
            })?;
        binary.unpacked_from = provenance;
        discover_functions_with_runtime(&mut binary);
        Ok(Self::from_loaded(
            binary,
            name,
            input_size,
            unpacked_from,
            options,
        ))
    }

    pub(crate) fn load_file(path: PathBuf, options: AnalysisOptions) -> SdkResult<Self> {
        let display = path.to_string_lossy().to_string();
        let bytes = std::fs::read(&path).map_err(|error| {
            SdkError::Load(format!("failed to read binary `{display}`: {error}"))
        })?;
        Self::load_bytes(bytes, display, options)
    }
}

fn build_binary_info(
    binary: &LoadedBinary,
    path: &str,
    input_size: usize,
    unpacked_from: Option<String>,
) -> BinaryInfo {
    let (arch, processor, bits) = architecture_name(binary);
    let counts = canonical_view_counts(binary);
    let architecture = binary.architecture.as_ref();
    let language = binary.sleigh_language_id().map(str::to_string);
    let compiler = binary.get_ghidra_compiler_id();
    let sections = binary
        .sections
        .iter()
        .map(|section| Section {
            name: section.name.clone(),
            virtual_address: section.virtual_address,
            virtual_size: section.virtual_size,
            file_offset: section.file_offset,
            file_size: section.file_size,
            is_executable: section.is_executable,
            is_readable: section.is_readable,
            is_writable: section.is_writable,
        })
        .collect::<Vec<_>>();
    BinaryInfo {
        path: path.to_string(),
        format: binary.format.clone(),
        arch,
        processor,
        bits,
        endian: architecture.map(|arch| arch.endian.clone()),
        variant: architecture.map(|arch| arch.variant.clone()),
        abi: architecture.and_then(|arch| arch.abi.clone()),
        entry_point: binary.entry_point,
        image_base: binary.image_base,
        entry: format!("0x{:x}", binary.entry_point),
        image_base_hex: format!("0x{:x}", binary.image_base),
        section_count: sections.len(),
        function_count: counts.functions,
        import_count: counts.imports,
        export_count: counts.exports,
        hash: binary.hash.clone(),
        size: input_size,
        language,
        compiler,
        unpacked_from,
        sections,
    }
}

fn low_bit_mode_name(binary: &LoadedBinary) -> &'static str {
    match binary
        .architecture
        .as_ref()
        .map(|arch| arch.processor.as_str())
    {
        Some("ARM") => "thumb",
        _ => "alternate",
    }
}

pub(crate) fn function_from_info(binary: &LoadedBinary, info: &FunctionInfo) -> Function {
    let isa_mode = binary
        .runs_in_low_bit_mode(info.address)
        .then(|| low_bit_mode_name(binary).to_string());
    Function {
        address: info.address,
        name: info.display_name().into_owned(),
        size: info.size,
        is_import: info.is_import,
        is_export: info.is_export,
        is_thunk: info.is_thunk_like,
        is_generic_name: info.name_is_generic(),
        origin: info.origin.clone(),
        kind: info.kind.clone(),
        source_section: info.source_section.clone(),
        external_library: info.external_library.clone(),
        thunk_target: info.thunk_target,
        isa_mode,
    }
}

fn list_functions(binary: &LoadedBinary, include_nonuser: bool) -> Vec<Function> {
    let functions = if include_nonuser {
        discovered_functions_sorted(binary)
    } else {
        canonical_functions_sorted(binary)
    };
    functions
        .into_iter()
        .map(|info| function_from_info(binary, info))
        .collect()
}

fn symbol_kind_name(kind: LoaderSymbolKind) -> &'static str {
    match kind {
        LoaderSymbolKind::CodeLabel => "code_label",
        LoaderSymbolKind::Data => "data",
        LoaderSymbolKind::ExportForwarder => "export_forwarder",
        LoaderSymbolKind::FunctionAlias { .. } => "function_alias",
    }
}

fn collect_symbols(binary: &LoadedBinary) -> Vec<Symbol> {
    let mut symbols = Vec::new();
    for symbol in &binary.loader_symbols {
        symbols.push(Symbol {
            address: symbol.address,
            name: symbol.name.clone(),
            kind: symbol_kind_name(symbol.kind).to_string(),
            origin: Some(symbol.origin.clone()),
        });
    }
    for (address, name) in &binary.iat_symbols {
        symbols.push(Symbol {
            address: *address,
            name: name.clone(),
            kind: "import".to_string(),
            origin: Some("iat".to_string()),
        });
    }
    for (address, name) in &binary.global_symbols {
        symbols.push(Symbol {
            address: *address,
            name: name.clone(),
            kind: "global".to_string(),
            origin: Some("global".to_string()),
        });
    }
    symbols.sort_by(|a, b| {
        a.address
            .cmp(&b.address)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.kind.cmp(&b.kind))
    });
    symbols.dedup_by(|a, b| a.address == b.address && a.name == b.name && a.kind == b.kind);
    symbols
}

/// Lazy iterator over a snapshot of the binary's function inventory.
#[pyclass(name = "FunctionIterator", module = "fission._native")]
pub struct FunctionIterator {
    functions: Arc<Vec<Function>>,
    index: usize,
}

#[pymethods]
impl FunctionIterator {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __next__(&mut self, py: Python<'_>) -> PyResult<Option<Py<Function>>> {
        let Some(function) = self.functions.get(self.index).cloned() else {
            return Ok(None);
        };
        self.index += 1;
        Ok(Some(Py::new(py, function)?))
    }

    fn __length_hint__(&self) -> usize {
        self.functions.len().saturating_sub(self.index)
    }
}

fn resolve_function_name(state: &mut SessionState, name: &str) -> SdkResult<u64> {
    let functions = state.functions();
    let matches = functions
        .iter()
        .filter(|function| function.name == name)
        .map(|function| function.address)
        .collect::<Vec<_>>();
    let matches = if matches.is_empty() {
        state
            .binary
            .functions
            .iter()
            .filter(|function| function.display_name() == name)
            .map(|function| function.address)
            .collect::<Vec<_>>()
    } else {
        matches
    };
    match matches.as_slice() {
        [] => Err(SdkError::FunctionNotFound(format!(
            "no discovered function is named `{name}`"
        ))),
        [address] => Ok(*address),
        many => {
            let addresses = many
                .iter()
                .map(|address| format!("0x{address:x}"))
                .collect::<Vec<_>>()
                .join(", ");
            Err(SdkError::FunctionNotFound(format!(
                "`{name}` names several functions ({addresses}); pass an address instead"
            )))
        }
    }
}

fn extract_bytes(data: &Bound<'_, PyAny>) -> SdkResult<Vec<u8>> {
    if let Ok(bytes) = data.cast::<PyBytes>() {
        return Ok(bytes.as_bytes().to_vec());
    }
    if let Ok(bytearray) = data.cast::<PyByteArray>() {
        return Ok(bytearray.to_vec());
    }
    if let Ok(buffer) = data.extract::<Vec<u8>>() {
        return Ok(buffer);
    }
    Err(SdkError::Load(
        "binary data must be bytes, bytearray, or a memoryview-like buffer".to_string(),
    ))
}

#[pymethods]
impl Binary {
    /// Load a binary from disk.
    #[staticmethod]
    #[pyo3(signature = (path, options=None))]
    fn from_file(
        py: Python<'_>,
        path: PathBuf,
        options: Option<AnalysisOptions>,
    ) -> PyResult<Self> {
        let options = options.unwrap_or_default();
        py.detach(|| guard("Binary.from_file", || Self::load_file(path, options)))
    }

    /// Load a binary already in memory. `name` is used as its display path.
    #[staticmethod]
    #[pyo3(signature = (data, name = "memory.bin".to_string(), options=None))]
    fn from_bytes(
        py: Python<'_>,
        data: &Bound<'_, PyAny>,
        name: String,
        options: Option<AnalysisOptions>,
    ) -> PyResult<Self> {
        let bytes = extract_bytes(data).map_err(SdkError::into_pyerr)?;
        let options = options.unwrap_or_default();
        py.detach(|| {
            guard("Binary.from_bytes", || {
                Self::load_bytes(bytes, name, options)
            })
        })
    }

    /// Path/name the binary was loaded under.
    #[getter]
    fn path(&self) -> PyResult<String> {
        self.with_state(|state| Ok(state.path.clone()))
            .map_err(SdkError::into_pyerr)
    }

    /// Size in bytes of the original input file/buffer.
    #[getter]
    fn size(&self) -> PyResult<usize> {
        self.with_state(|state| Ok(state.input_size))
            .map_err(SdkError::into_pyerr)
    }

    /// Loaded format (`ELF`, `PE`, `Mach-O`, ...).
    #[getter]
    fn format(&self) -> PyResult<String> {
        self.with_state(|state| Ok(state.binary.format.clone()))
            .map_err(SdkError::into_pyerr)
    }

    /// Short architecture name (`x86_64`, `x86`, `arm64`, `arm`, ...).
    #[getter]
    fn arch(&self) -> PyResult<String> {
        self.with_state(|state| Ok(architecture_name(&state.binary).0))
            .map_err(SdkError::into_pyerr)
    }

    /// Entry point virtual address.
    #[getter]
    fn entry_point(&self) -> PyResult<u64> {
        self.with_state(|state| Ok(state.binary.entry_point))
            .map_err(SdkError::into_pyerr)
    }

    /// Image base virtual address.
    #[getter]
    fn image_base(&self) -> PyResult<u64> {
        self.with_state(|state| Ok(state.binary.image_base))
            .map_err(SdkError::into_pyerr)
    }

    /// Binary and architecture metadata.
    fn info(&self, py: Python<'_>) -> PyResult<BinaryInfo> {
        py.detach(|| guard("Binary.info", || self.with_state(|state| Ok(state.info()))))
    }

    /// Current analysis options (a copy; use `set_options` to change them).
    #[getter]
    fn options(&self) -> PyResult<AnalysisOptions> {
        self.with_state(|state| Ok(state.options.clone()))
            .map_err(SdkError::into_pyerr)
    }

    /// Replace the session's analysis options and drop affected caches.
    fn set_options(&self, options: AnalysisOptions) -> PyResult<()> {
        options.validate().map_err(SdkError::into_pyerr)?;
        self.with_state(|state| {
            state.options = options;
            state.clear_derived_caches();
            Ok(())
        })
        .map_err(SdkError::into_pyerr)
    }

    /// All mapped sections.
    fn sections(&self, py: Python<'_>) -> PyResult<Vec<Py<Section>>> {
        let info = self.info(py)?;
        info.sections
            .into_iter()
            .map(|section| Py::new(py, section))
            .collect()
    }

    /// Discovered functions in address order.
    fn functions(&self, py: Python<'_>) -> PyResult<Vec<Py<Function>>> {
        let functions = py.detach(|| {
            guard("Binary.functions", || {
                self.with_state(|state| Ok(state.functions()))
            })
        })?;
        functions
            .iter()
            .cloned()
            .map(|function| Py::new(py, function))
            .collect()
    }

    /// Lazy iterator over the function inventory.
    fn iter_functions(&self, py: Python<'_>) -> PyResult<FunctionIterator> {
        let functions = py.detach(|| {
            guard("Binary.iter_functions", || {
                self.with_state(|state| Ok(state.functions()))
            })
        })?;
        Ok(FunctionIterator {
            functions,
            index: 0,
        })
    }

    /// Look up one function by address or exact name.
    #[pyo3(signature = (address=None, name=None))]
    fn function(
        &self,
        py: Python<'_>,
        address: Option<&Bound<'_, PyAny>>,
        name: Option<String>,
    ) -> PyResult<Function> {
        let mut parsed = None;
        let mut name = name;
        if let Some(value) = address {
            match parse_address(value) {
                Ok(parsed_address) => parsed = Some(parsed_address),
                Err(error) => {
                    if name.is_none()
                        && let Ok(text) = value.extract::<String>()
                    {
                        name = Some(text);
                    } else {
                        return Err(error.into_pyerr());
                    }
                }
            }
        }
        py.detach(|| {
            guard("Binary.function", || {
                self.with_state(|state| {
                    match (parsed, name.as_deref()) {
                        (None, None) => Err(SdkError::InvalidOption(
                            "function() requires an address or a name".to_string(),
                        )),
                        (Some(address), None) => {
                            if let Some(info) = state.binary.function_at_exact(address) {
                                return Ok(function_from_info(&state.binary, info));
                            }
                            if let Some(info) = state.binary.function_at(address) {
                                return Ok(function_from_info(&state.binary, info));
                            }
                            Err(SdkError::FunctionNotFound(format!(
                                "no function found at address 0x{address:x}"
                            )))
                        }
                        (Some(address), Some(name)) => {
                            if let Some(info) = state.binary.function_at_exact(address) {
                                let function = function_from_info(&state.binary, info);
                                if function.name == name {
                                    return Ok(function);
                                }
                                return Err(SdkError::FunctionNotFound(format!(
                                    "function at 0x{address:x} is named `{}`, not `{name}`",
                                    function.name
                                )));
                            }
                            Err(SdkError::FunctionNotFound(format!(
                                "no function found at address 0x{address:x}"
                            )))
                        }
                        (None, Some(name)) => {
                            let functions = state.functions();
                            let matches = functions
                                .iter()
                                .filter(|function| function.name == name)
                                .cloned()
                                .collect::<Vec<_>>();
                            match matches.len() {
                                0 => Err(SdkError::FunctionNotFound(format!(
                                    "no discovered function is named `{name}`"
                                ))),
                                1 => Ok(matches.into_iter().next().expect("checked one match")),
                                _ => {
                                    let addresses = matches
                                        .iter()
                                        .map(|f| format!("0x{:x}", f.address))
                                        .collect::<Vec<_>>()
                                        .join(", ");
                                    Err(SdkError::FunctionNotFound(format!(
                                        "`{name}` names several functions ({addresses}); pass an address instead"
                                    )))
                                }
                            }
                        }
                    }
                })
            })
        })
    }

    /// Function at an exact address, or `None`.
    fn function_at(&self, address: &Bound<'_, PyAny>) -> PyResult<Option<Function>> {
        let address = parse_address(address).map_err(SdkError::into_pyerr)?;
        let result = self
            .with_state(|state| {
                Ok(state
                    .binary
                    .function_at(address)
                    .map(|info| function_from_info(&state.binary, info)))
            })
            .map_err(SdkError::into_pyerr)?;
        // `.function_at` also finds containing functions; callers asking for
        // an exact start use `function_at_exact`.
        Ok(result)
    }

    /// Function whose entry address is exactly `address`, or `None`.
    fn function_at_exact(&self, address: &Bound<'_, PyAny>) -> PyResult<Option<Function>> {
        let address = parse_address(address).map_err(SdkError::into_pyerr)?;
        let result = self
            .with_state(|state| {
                Ok(state
                    .binary
                    .function_at_exact(address)
                    .map(|info| function_from_info(&state.binary, info)))
            })
            .map_err(SdkError::into_pyerr)?;
        Ok(result)
    }

    /// Imported functions.
    fn imports(&self, py: Python<'_>) -> PyResult<Vec<Py<Function>>> {
        let functions = py.detach(|| {
            guard("Binary.imports", || {
                self.with_state(|state| {
                    Ok(state
                        .binary
                        .imports()
                        .map(|info| function_from_info(&state.binary, info))
                        .collect::<Vec<_>>())
                })
            })
        })?;
        functions
            .into_iter()
            .map(|function| Py::new(py, function))
            .collect()
    }

    /// Exported functions.
    fn exports(&self, py: Python<'_>) -> PyResult<Vec<Py<Function>>> {
        let functions = py.detach(|| {
            guard("Binary.exports", || {
                self.with_state(|state| {
                    Ok(state
                        .binary
                        .exports()
                        .map(|info| function_from_info(&state.binary, info))
                        .collect::<Vec<_>>())
                })
            })
        })?;
        functions
            .into_iter()
            .map(|function| Py::new(py, function))
            .collect()
    }

    /// Loader, import-table and global symbols.
    fn symbols(&self, py: Python<'_>) -> PyResult<Vec<Py<Symbol>>> {
        let symbols = py.detach(|| {
            guard("Binary.symbols", || {
                self.with_state(|state| Ok(collect_symbols(&state.binary)))
            })
        })?;
        symbols
            .into_iter()
            .map(|symbol| Py::new(py, symbol))
            .collect()
    }

    /// Decode up to `count` instructions at `address`.
    #[pyo3(signature = (address, count=None))]
    fn disassemble(
        &self,
        py: Python<'_>,
        address: &Bound<'_, PyAny>,
        count: Option<usize>,
    ) -> PyResult<Vec<Instruction>> {
        let address = parse_address(address).map_err(SdkError::into_pyerr)?;
        py.detach(|| {
            guard("Binary.disassemble", || {
                self.with_state(|state| {
                    let count = count.unwrap_or(state.options.disassembly_count);
                    disassemble_window(state, address, count)
                })
            })
        })
    }

    /// Disassemble the complete function containing `address`.
    fn disassemble_function(
        &self,
        py: Python<'_>,
        address: &Bound<'_, PyAny>,
    ) -> PyResult<Vec<Instruction>> {
        let address = parse_address(address).map_err(SdkError::into_pyerr)?;
        py.detach(|| {
            guard("Binary.disassemble_function", || {
                self.with_state(|state| disassemble_function_impl(state, address))
            })
        })
    }

    /// Decompile one function, by address or exact function name.
    #[pyo3(signature = (address=None, name=None))]
    fn decompile(
        &self,
        py: Python<'_>,
        address: Option<&Bound<'_, PyAny>>,
        name: Option<String>,
    ) -> PyResult<Decompilation> {
        let mut address_value: Option<u64> = None;
        let mut name = name;
        if let Some(value) = address {
            match parse_address(value) {
                Ok(parsed) => address_value = Some(parsed),
                Err(error) => {
                    // Allow `binary.decompile("main")`: a non-address string is
                    // treated as a function name selector.
                    if name.is_none()
                        && let Ok(text) = value.extract::<String>()
                    {
                        name = Some(text);
                    } else {
                        return Err(error.into_pyerr());
                    }
                }
            }
        }
        if address_value.is_none() && name.is_none() {
            return Err(SdkError::InvalidOption(
                "decompile() requires an address or a function name".to_string(),
            )
            .into_pyerr());
        }
        let data = py.detach(|| {
            guard("Binary.decompile", || {
                self.with_state(|state| {
                    if address_value.is_none()
                        && let Some(function_name) = name.as_deref()
                    {
                        address_value = Some(resolve_function_name(state, function_name)?);
                    }
                    decompile_one(state, address_value.expect("resolved above"))
                })
            })
        })?;
        Ok(Decompilation::new(data))
    }

    /// Decompile a list of addresses (or names), preserving request order.
    #[pyo3(signature = (addresses, parallel=None))]
    fn decompile_many(
        &self,
        py: Python<'_>,
        addresses: Vec<Py<PyAny>>,
        parallel: Option<bool>,
    ) -> PyResult<Vec<Py<Decompilation>>> {
        let mut resolved = Vec::with_capacity(addresses.len());
        let mut names = Vec::new();
        for item in &addresses {
            let bound = item.bind(py);
            match parse_address(bound) {
                Ok(address) => resolved.push(Some(address)),
                Err(_) => {
                    let name = bound.extract::<String>().map_err(|_| {
                        SdkError::InvalidAddress(
                            "each entry must be an address or a function name".to_string(),
                        )
                        .into_pyerr()
                    })?;
                    resolved.push(None);
                    names.push(name);
                }
            }
        }
        let data = py.detach(|| {
            guard("Binary.decompile_many", || {
                self.with_state(|state| {
                    let mut address_list = Vec::with_capacity(resolved.len());
                    let mut name_iter = names.iter();
                    for entry in resolved {
                        match entry {
                            Some(address) => address_list.push(address),
                            None => {
                                let name = name_iter.next().expect("name accounting");
                                address_list.push(resolve_function_name(state, name)?);
                            }
                        }
                    }
                    decompile_many(state, &address_list, parallel)
                })
            })
        })?;
        data.into_iter()
            .map(|item| Py::new(py, Decompilation::new(item)))
            .collect()
    }

    /// Decompile every discovered function, optionally limited and serial.
    #[pyo3(signature = (limit=None, parallel=None))]
    fn decompile_all(
        &self,
        py: Python<'_>,
        limit: Option<usize>,
        parallel: Option<bool>,
    ) -> PyResult<Vec<Py<Decompilation>>> {
        let data = py.detach(|| {
            guard("Binary.decompile_all", || {
                self.with_state(|state| decompile_all_impl(state, limit, parallel))
            })
        })?;
        data.into_iter()
            .map(|item| Py::new(py, Decompilation::new(item)))
            .collect()
    }

    /// Lift the function containing `address` to p-code IR.
    fn ir(&self, py: Python<'_>, address: &Bound<'_, PyAny>) -> PyResult<FunctionIR> {
        let address = parse_address(address).map_err(SdkError::into_pyerr)?;
        py.detach(|| {
            guard("Binary.ir", || {
                self.with_state(|state| generate_ir(state, address))
            })
        })
    }

    /// Build the control-flow graph for the function containing `address`.
    #[pyo3(signature = (address, model=None))]
    fn cfg(
        &self,
        py: Python<'_>,
        address: &Bound<'_, PyAny>,
        model: Option<&str>,
    ) -> PyResult<ControlFlowGraph> {
        let address = parse_address(address).map_err(SdkError::into_pyerr)?;
        let model = model.map(str::to_string);
        py.detach(|| {
            guard("Binary.cfg", || {
                self.with_state(|state| generate_cfg(state, address, model.as_deref()))
            })
        })
    }

    fn __enter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __exit__(
        &self,
        _exc_type: Option<&Bound<'_, PyAny>>,
        _exc_value: Option<&Bound<'_, PyAny>>,
        _traceback: Option<&Bound<'_, PyAny>>,
    ) -> bool {
        false
    }

    fn __repr__(&self) -> PyResult<String> {
        self.with_state(|state| {
            Ok(format!(
                "Binary(path={:?}, format={:?}, arch={:?}, functions={})",
                state.path,
                state.binary.format,
                architecture_name(&state.binary).0,
                canonical_view_counts(&state.binary).functions
            ))
        })
        .map_err(SdkError::into_pyerr)
    }
}
