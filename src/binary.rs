//! Binary loading, session ownership, caching, and binary/symbol inventory.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock};

use pyo3::prelude::*;
use pyo3::types::{PyByteArray, PyBytes};

use crate::analysis::{ControlFlowGraph, FunctionIR, generate_cfg, generate_ir};
use crate::cancellation::{CancellationToken as PyCancellationToken, check_cancellation};
use crate::decompiler::{
    Decompilation, DecompilationData, decompile_all as decompile_all_impl, decompile_many,
    decompile_one,
};
use crate::disassembler::{disassemble_function as disassemble_function_impl, disassemble_window};
use crate::engine::{
    EngineCancellationToken, FactStore, FunctionInfo, LoadedBinary, LoaderSymbolKind,
    PcodeFunction, canonical_functions_sorted, canonical_view_counts,
    discover_functions_with_runtime, discovered_functions_sorted, require_runtime_resources,
    unpack_static,
};
use crate::error::{SdkError, SdkResult, format_chain, guard};
use crate::types::{
    AnalysisOptions, BinaryInfo, CacheInfo, Function, Instruction, LoadOptions, Section, Symbol,
    architecture_name, parse_address,
};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn read_lock<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn write_lock<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct CacheEntry<T> {
    value: Arc<T>,
    bytes: usize,
}

struct BoundedCache<T> {
    /// Keyed by `(config_generation, address)` so a snapshot can only read
    /// entries produced under its own runtime-option generation.
    entries: HashMap<(u64, u64), CacheEntry<T>>,
    order: VecDeque<(u64, u64)>,
    bytes: usize,
    hits: u64,
    misses: u64,
}

impl<T> Default for BoundedCache<T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            hits: 0,
            misses: 0,
        }
    }
}

impl<T> BoundedCache<T> {
    fn get(&mut self, address: u64, generation: u64) -> Option<Arc<T>> {
        let key = (generation, address);
        if let Some(entry) = self.entries.get(&key) {
            self.hits += 1;
            Some(Arc::clone(&entry.value))
        } else {
            self.misses += 1;
            None
        }
    }

    fn insert(
        &mut self,
        address: u64,
        generation: u64,
        value: Arc<T>,
        bytes: usize,
        max_entries: Option<usize>,
        max_bytes: Option<usize>,
    ) {
        if max_entries == Some(0) || max_bytes == Some(0) {
            return;
        }
        let key = (generation, address);
        if let Some(previous) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(previous.bytes);
            self.order.retain(|existing| *existing != key);
        }
        if let Some(limit) = max_bytes
            && bytes > limit
        {
            return;
        }
        while !self.entries.is_empty()
            && (max_entries.is_some_and(|limit| self.entries.len() >= limit)
                || max_bytes.is_some_and(|limit| self.bytes.saturating_add(bytes) > limit))
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(removed.bytes);
            }
        }
        self.entries.insert(key, CacheEntry { value, bytes });
        self.order.push_back(key);
        self.bytes = self.bytes.saturating_add(bytes);
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
        self.hits = 0;
        self.misses = 0;
    }
}

struct FunctionsCache {
    generation: u64,
    include_nonuser: bool,
    functions: Arc<Vec<Function>>,
}

struct FactsCache {
    generation: u64,
    scan_signatures: bool,
    facts: Arc<FactStore>,
}

#[derive(Default)]
struct Caches {
    functions: Option<FunctionsCache>,
    facts: Option<FactsCache>,
    ir: BoundedCache<PcodeFunction>,
    decomp: BoundedCache<DecompilationData>,
}

impl Caches {
    fn clear(&mut self) {
        self.functions = None;
        self.facts = None;
        self.ir.clear();
        self.decomp.clear();
    }

    fn total_bytes(&self) -> usize {
        self.ir.bytes.saturating_add(self.decomp.bytes)
    }

    fn cached_functions(
        &self,
        generation: u64,
        include_nonuser: bool,
    ) -> Option<Arc<Vec<Function>>> {
        self.functions
            .as_ref()
            .filter(|cache| {
                cache.generation == generation && cache.include_nonuser == include_nonuser
            })
            .map(|cache| Arc::clone(&cache.functions))
    }

    fn cached_facts(&self, generation: u64, scan_signatures: bool) -> Option<Arc<FactStore>> {
        self.facts
            .as_ref()
            .filter(|cache| {
                cache.generation == generation && cache.scan_signatures == scan_signatures
            })
            .map(|cache| Arc::clone(&cache.facts))
    }
}

/// One consistent view of the immutable binary and runtime options for an
/// operation. The binary is cloned by cheap `Arc` handles so an in-flight
/// operation can continue even if the session is closed concurrently.
pub(crate) struct OperationSnapshot {
    pub(crate) generation: u64,
    pub(crate) options: AnalysisOptions,
    pub(crate) binary: LoadedBinary,
}

/// Runtime options and their generation live under one lock so a snapshot can
/// never observe a new option set with an old generation (or vice versa).
struct ConfigState {
    generation: u64,
    options: AnalysisOptions,
}

struct GateState {
    generation: u64,
    limit: usize,
    active: usize,
    peak_active: usize,
}

/// Session-wide decompilation concurrency gate. `AnalysisOptions::
/// max_parallel_decompilations` applies to every decompilation job on the
/// session (individual calls and parallel batches), not just one batch call.
///
/// Policy: `set_options` updates the gate limit together with the config
/// generation. New permit acquisitions immediately use the new limit; permits
/// already held are not revoked, so lowering the limit can leave active jobs
/// above the new limit until they finish. Older snapshots never change the
/// gate limit.
struct DecompileGate {
    state: Mutex<GateState>,
    wake: Condvar,
}

impl DecompileGate {
    fn new(generation: u64, limit: usize) -> Self {
        Self {
            state: Mutex::new(GateState {
                generation,
                limit: limit.max(1),
                active: 0,
                peak_active: 0,
            }),
            wake: Condvar::new(),
        }
    }

    fn set_limit(&self, generation: u64, limit: usize) {
        let mut state = lock(&self.state);
        if generation < state.generation {
            return;
        }
        state.generation = generation;
        let limit = limit.max(1);
        if state.limit != limit {
            state.limit = limit;
            self.wake.notify_all();
        }
    }

    #[cfg(test)]
    fn acquire(&self) -> DecompilePermit<'_> {
        self.acquire_cancellable(None)
            .expect("uncancellable gate acquisition cannot fail")
    }

    fn acquire_cancellable(
        &self,
        cancellation_token: Option<&EngineCancellationToken>,
    ) -> SdkResult<DecompilePermit<'_>> {
        let mut state = lock(&self.state);
        loop {
            check_cancellation(cancellation_token)?;
            if state.active < state.limit {
                state.active += 1;
                if state.active > state.peak_active {
                    state.peak_active = state.active;
                }
                return Ok(DecompilePermit { gate: self });
            }
            if cancellation_token.is_some() {
                let (next, _) = self
                    .wake
                    .wait_timeout(state, std::time::Duration::from_millis(25))
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state = next;
            } else {
                state = self
                    .wake
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        }
    }

    fn active(&self) -> usize {
        lock(&self.state).active
    }

    fn peak_active(&self) -> usize {
        lock(&self.state).peak_active
    }
}

pub(crate) struct DecompilePermit<'a> {
    gate: &'a DecompileGate,
}

impl Drop for DecompilePermit<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.gate.state);
        state.active = state.active.saturating_sub(1);
        self.gate.wake.notify_all();
    }
}

/// Immutable binary data plus independently synchronized options and caches.
pub(crate) struct BinaryInner {
    /// `None` once `close()` has released the session's reference. In-flight
    /// operations keep their own cheap clones until they finish.
    binary: RwLock<Option<LoadedBinary>>,
    pub(crate) path: String,
    pub(crate) input_size: usize,
    pub(crate) load_options: LoadOptions,
    closed: AtomicBool,
    info_cache: Mutex<Option<BinaryInfo>>,
    config: RwLock<ConfigState>,
    caches: Mutex<Caches>,
    decompile_gate: DecompileGate,
}

impl BinaryInner {
    pub(crate) fn ensure_open(&self) -> SdkResult<()> {
        if self.closed.load(Ordering::Acquire) {
            Err(SdkError::Closed(format!(
                "analysis session for `{}` has been closed",
                self.path
            )))
        } else {
            Ok(())
        }
    }

    /// Capture one `(binary, generation, options)` view at operation start.
    /// Options and generation are read from the same `ConfigState` lock, so
    /// their observation is atomic.
    pub(crate) fn snapshot(&self) -> SdkResult<OperationSnapshot> {
        self.ensure_open()?;
        let binary = read_lock(&self.binary).clone().ok_or_else(|| {
            SdkError::Closed(format!(
                "analysis session for `{}` has been closed",
                self.path
            ))
        })?;
        let (generation, options) = {
            let config = read_lock(&self.config);
            (config.generation, config.options.clone())
        };
        Ok(OperationSnapshot {
            generation,
            options,
            binary,
        })
    }

    pub(crate) fn binary_snapshot(&self) -> SdkResult<LoadedBinary> {
        self.ensure_open()?;
        read_lock(&self.binary).clone().ok_or_else(|| {
            SdkError::Closed(format!(
                "analysis session for `{}` has been closed",
                self.path
            ))
        })
    }

    pub(crate) fn current_options(&self) -> AnalysisOptions {
        read_lock(&self.config).options.clone()
    }

    pub(crate) fn is_current(&self, generation: u64) -> bool {
        !self.closed.load(Ordering::Acquire) && read_lock(&self.config).generation == generation
    }

    /// Acquire the session-wide decompilation gate at the config's current
    /// limit (updated atomically with options by `replace_options`).
    pub(crate) fn acquire_decompile_permit(
        &self,
        cancellation_token: Option<&EngineCancellationToken>,
    ) -> SdkResult<DecompilePermit<'_>> {
        self.decompile_gate.acquire_cancellable(cancellation_token)
    }

    pub(crate) fn active_decompilations(&self) -> usize {
        self.decompile_gate.active()
    }

    pub(crate) fn peak_decompilations(&self) -> usize {
        self.decompile_gate.peak_active()
    }

    fn info(&self) -> SdkResult<BinaryInfo> {
        self.ensure_open()?;
        lock(&self.info_cache).clone().ok_or_else(|| {
            SdkError::Closed(format!("analysis session for `{}` is closed", self.path))
        })
    }

    pub(crate) fn functions(&self) -> SdkResult<Arc<Vec<Function>>> {
        let snapshot = self.snapshot()?;
        let include_nonuser = snapshot.options.include_nonuser_functions;
        if let Some(cached) =
            lock(&self.caches).cached_functions(snapshot.generation, include_nonuser)
        {
            return Ok(cached);
        }
        let functions = Arc::new(list_functions(&snapshot.binary, include_nonuser));
        let mut caches = lock(&self.caches);
        if self.is_current(snapshot.generation) {
            caches.functions = Some(FunctionsCache {
                generation: snapshot.generation,
                include_nonuser,
                functions: Arc::clone(&functions),
            });
        }
        Ok(functions)
    }

    pub(crate) fn facts(
        &self,
        binary: &LoadedBinary,
        scan_signatures: bool,
        generation: u64,
        options: &AnalysisOptions,
        cancellation_token: Option<&EngineCancellationToken>,
    ) -> Arc<FactStore> {
        if options.cache_facts
            && let Some(cached) = lock(&self.caches).cached_facts(generation, scan_signatures)
        {
            return cached;
        }
        let facts = Arc::new(if scan_signatures {
            FactStore::from_binary(binary)
        } else {
            FactStore::from_binary_without_signature_matches(binary)
        });
        let cancelled = cancellation_token.is_some_and(EngineCancellationToken::is_cancelled);
        if options.cache_facts && !cancelled {
            let mut caches = lock(&self.caches);
            if self.is_current(generation)
                && !cancellation_token.is_some_and(EngineCancellationToken::is_cancelled)
            {
                caches.facts = Some(FactsCache {
                    generation,
                    scan_signatures,
                    facts: Arc::clone(&facts),
                });
            }
        }
        facts
    }

    pub(crate) fn cached_ir(&self, address: u64, generation: u64) -> Option<Arc<PcodeFunction>> {
        lock(&self.caches).ir.get(address, generation)
    }

    pub(crate) fn store_ir(
        &self,
        address: u64,
        pcode: Arc<PcodeFunction>,
        generation: u64,
        options: &AnalysisOptions,
    ) {
        if !options.cache_ir {
            return;
        }
        let bytes = estimate_ir_bytes(&pcode);
        let mut caches = lock(&self.caches);
        if !self.is_current(generation) {
            return;
        }
        let remaining = options
            .max_cache_bytes
            .map(|limit| limit.saturating_sub(caches.decomp.bytes));
        caches.ir.insert(
            address,
            generation,
            pcode,
            bytes,
            options.max_cache_entries,
            remaining,
        );
    }

    pub(crate) fn cached_decompilation(
        &self,
        address: u64,
        generation: u64,
    ) -> Option<Arc<DecompilationData>> {
        lock(&self.caches).decomp.get(address, generation)
    }

    pub(crate) fn store_decompilation(
        &self,
        address: u64,
        data: Arc<DecompilationData>,
        generation: u64,
        options: &AnalysisOptions,
        cancellation_token: Option<&EngineCancellationToken>,
    ) {
        if !options.cache_decompilation
            || cancellation_token.is_some_and(EngineCancellationToken::is_cancelled)
        {
            return;
        }
        let bytes = data.estimated_bytes();
        let mut caches = lock(&self.caches);
        if !self.is_current(generation)
            || cancellation_token.is_some_and(EngineCancellationToken::is_cancelled)
        {
            return;
        }
        let remaining = options
            .max_cache_bytes
            .map(|limit| limit.saturating_sub(caches.ir.bytes));
        caches.decomp.insert(
            address,
            generation,
            data,
            bytes,
            options.max_cache_entries,
            remaining,
        );
    }

    fn clear_caches(&self) {
        // Lock order is always caches -> config to avoid deadlocks with cache
        // insertion, which also holds the cache lock while checking generation.
        let mut caches = lock(&self.caches);
        let mut config = write_lock(&self.config);
        config.generation = config.generation.saturating_add(1);
        caches.clear();
    }

    fn replace_options(&self, options: AnalysisOptions) {
        let decompile_limit = options
            .max_parallel_decompilations
            .unwrap_or_else(crate::decompiler::decompile_worker_count);
        let mut caches = lock(&self.caches);
        let mut config = write_lock(&self.config);
        config.options = options;
        config.generation = config.generation.saturating_add(1);
        let generation = config.generation;
        self.decompile_gate.set_limit(generation, decompile_limit);
        caches.clear();
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.clear_caches();
        lock(&self.info_cache).take();
        *write_lock(&self.binary) = None;
    }

    fn cache_info(&self) -> CacheInfo {
        let caches = lock(&self.caches);
        let config = read_lock(&self.config);
        let active_decompilations = self.active_decompilations();
        let peak_active_decompilations = self.peak_decompilations();
        CacheInfo {
            closed: self.closed.load(Ordering::Acquire),
            binary_released: read_lock(&self.binary).is_none(),
            functions_cached: caches.functions.is_some(),
            facts_cached: caches.facts.is_some(),
            ir_entries: caches.ir.entries.len(),
            ir_bytes: caches.ir.bytes,
            ir_hits: caches.ir.hits,
            ir_misses: caches.ir.misses,
            decompilation_entries: caches.decomp.entries.len(),
            decompilation_bytes: caches.decomp.bytes,
            decompilation_hits: caches.decomp.hits,
            decompilation_misses: caches.decomp.misses,
            estimated_bytes: caches.total_bytes(),
            max_entries: config.options.max_cache_entries,
            max_bytes: config.options.max_cache_bytes,
            option_generation: config.generation,
            active_decompilations,
            peak_active_decompilations,
        }
    }
}

fn estimate_ir_bytes(pcode: &PcodeFunction) -> usize {
    let ops = pcode
        .blocks
        .iter()
        .map(|block| block.ops.len())
        .sum::<usize>();
    128usize
        .saturating_add(pcode.blocks.len().saturating_mul(192))
        .saturating_add(ops.saturating_mul(128))
}

/// A loaded binary and its analysis session.
///
/// Immutable binary data is read concurrently without locking. Options use a
/// short-lived `RwLock` and derived caches use one mutex held only around cache
/// lookups/inserts, never around decoding or decompilation. Handles cloned in
/// Python share the same session and caches.
#[pyclass(name = "Binary", module = "fission._native")]
#[derive(Clone)]
pub struct Binary {
    inner: Arc<BinaryInner>,
}

impl Binary {
    fn from_loaded(
        binary: LoadedBinary,
        path: String,
        input_size: usize,
        unpacked_from: Option<String>,
        options: AnalysisOptions,
        load_options: LoadOptions,
    ) -> Self {
        let info = build_binary_info(&binary, &path, input_size, unpacked_from.clone());
        let decompile_limit = options
            .max_parallel_decompilations
            .unwrap_or_else(crate::decompiler::decompile_worker_count);
        Self {
            inner: Arc::new(BinaryInner {
                binary: RwLock::new(Some(binary)),
                path,
                input_size,
                load_options,
                closed: AtomicBool::new(false),
                info_cache: Mutex::new(Some(info)),
                config: RwLock::new(ConfigState {
                    generation: 0,
                    options,
                }),
                caches: Mutex::new(Caches::default()),
                decompile_gate: DecompileGate::new(0, decompile_limit),
            }),
        }
    }

    pub(crate) fn load_bytes(
        bytes: Vec<u8>,
        name: String,
        options: AnalysisOptions,
        load_options: LoadOptions,
    ) -> SdkResult<Self> {
        options.validate()?;
        require_runtime_resources().map_err(|error| SdkError::Load(error.to_string()))?;

        let input_size = bytes.len();
        let (analysed_bytes, provenance, unpacked_from) = if load_options.no_unpack {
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
            load_options,
        ))
    }

    pub(crate) fn load_file(
        path: PathBuf,
        options: AnalysisOptions,
        load_options: LoadOptions,
    ) -> SdkResult<Self> {
        let display = path.to_string_lossy().to_string();
        let bytes = std::fs::read(&path).map_err(|error| {
            SdkError::Load(format!("failed to read binary `{display}`: {error}"))
        })?;
        let name = display;
        Self::load_bytes(bytes, name, options, load_options)
    }

    fn clear_cache_sync(&self) -> SdkResult<()> {
        self.inner.ensure_open()?;
        self.inner.clear_caches();
        Ok(())
    }

    fn close_sync(&self) {
        self.inner.close();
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
        engine_version: crate::engine::FISSION_VERSION.to_string(),
        engine_commit: crate::engine::ENGINE_COMMIT.to_string(),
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

fn resolve_function_name(inner: &BinaryInner, name: &str) -> SdkResult<u64> {
    let functions = inner.functions()?;
    let matches = functions
        .iter()
        .filter(|function| function.name == name)
        .map(|function| function.address)
        .collect::<Vec<_>>();
    let matches = if matches.is_empty() {
        let binary = inner.binary_snapshot()?;
        binary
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
    #[pyo3(signature = (path, options=None, load_options=None))]
    fn from_file(
        py: Python<'_>,
        path: PathBuf,
        options: Option<AnalysisOptions>,
        load_options: Option<LoadOptions>,
    ) -> PyResult<Self> {
        let options = options.unwrap_or_default();
        let load_options = load_options.unwrap_or_default();
        py.detach(|| {
            guard("Binary.from_file", || {
                Self::load_file(path, options, load_options)
            })
        })
    }

    /// Load a binary already in memory. `name` is used as its display path.
    #[staticmethod]
    #[pyo3(signature = (data, name = "memory.bin".to_string(), options=None, load_options=None))]
    fn from_bytes(
        py: Python<'_>,
        data: &Bound<'_, PyAny>,
        name: String,
        options: Option<AnalysisOptions>,
        load_options: Option<LoadOptions>,
    ) -> PyResult<Self> {
        let bytes = extract_bytes(data).map_err(SdkError::into_pyerr)?;
        let options = options.unwrap_or_default();
        let load_options = load_options.unwrap_or_default();
        py.detach(|| {
            guard("Binary.from_bytes", || {
                Self::load_bytes(bytes, name, options, load_options)
            })
        })
    }

    /// Path/name the binary was loaded under.
    #[getter]
    fn path(&self) -> PyResult<String> {
        self.inner
            .ensure_open()
            .map(|()| self.inner.path.clone())
            .map_err(SdkError::into_pyerr)
    }

    /// Size in bytes of the original input file/buffer.
    #[getter]
    fn size(&self) -> PyResult<usize> {
        self.inner
            .ensure_open()
            .map(|()| self.inner.input_size)
            .map_err(SdkError::into_pyerr)
    }

    /// Loaded format (`ELF`, `PE`, `Mach-O`, ...).
    #[getter]
    fn format(&self) -> PyResult<String> {
        self.inner
            .binary_snapshot()
            .map(|binary| binary.format.clone())
            .map_err(SdkError::into_pyerr)
    }

    /// Short architecture name (`x86_64`, `x86`, `arm64`, `arm`, ...).
    #[getter]
    fn arch(&self) -> PyResult<String> {
        self.inner
            .binary_snapshot()
            .map(|binary| architecture_name(&binary).0)
            .map_err(SdkError::into_pyerr)
    }

    /// Entry point virtual address.
    #[getter]
    fn entry_point(&self) -> PyResult<u64> {
        self.inner
            .binary_snapshot()
            .map(|binary| binary.entry_point)
            .map_err(SdkError::into_pyerr)
    }

    /// Image base virtual address.
    #[getter]
    fn image_base(&self) -> PyResult<u64> {
        self.inner
            .binary_snapshot()
            .map(|binary| binary.image_base)
            .map_err(SdkError::into_pyerr)
    }

    /// Whether `close()` has been called.
    #[getter]
    fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::Acquire)
    }

    /// Load-time options used when this session was created.
    #[getter]
    fn load_options(&self) -> LoadOptions {
        self.inner.load_options.clone()
    }

    /// Binary and architecture metadata.
    fn info(&self, py: Python<'_>) -> PyResult<BinaryInfo> {
        py.detach(|| guard("Binary.info", || self.inner.info()))
    }

    /// Current analysis options (a copy; use `set_options` to change them).
    #[getter]
    fn options(&self) -> PyResult<AnalysisOptions> {
        self.inner
            .ensure_open()
            .map(|()| self.inner.current_options())
            .map_err(SdkError::into_pyerr)
    }

    /// Replace the session's analysis options and drop affected caches.
    fn set_options(&self, options: AnalysisOptions) -> PyResult<()> {
        options.validate().map_err(SdkError::into_pyerr)?;
        self.inner.ensure_open().map_err(SdkError::into_pyerr)?;
        self.inner.replace_options(options);
        Ok(())
    }

    /// Drop all derived caches while keeping the loaded binary and session open.
    fn clear_cache(&self, py: Python<'_>) -> PyResult<()> {
        py.detach(|| guard("Binary.clear_cache", || self.clear_cache_sync()))
    }

    /// Close the session: release caches, metadata and this handle's reference
    /// to the loaded binary, and reject further operations. In-flight
    /// operations keep their own cheap binary clones and finish normally.
    fn close(&self, py: Python<'_>) -> PyResult<()> {
        py.detach(|| {
            guard("Binary.close", || {
                self.close_sync();
                Ok(())
            })
        })
    }

    /// Snapshot of cache counts, hit/miss statistics and configured limits.
    fn cache_info(&self) -> CacheInfo {
        self.inner.cache_info()
    }

    /// All mapped sections.
    fn sections(&self, py: Python<'_>) -> PyResult<Vec<Py<Section>>> {
        self.inner.ensure_open().map_err(SdkError::into_pyerr)?;
        let info = self.info(py)?;
        info.sections
            .into_iter()
            .map(|section| Py::new(py, section))
            .collect()
    }

    /// Discovered functions in address order.
    fn functions(&self, py: Python<'_>) -> PyResult<Vec<Py<Function>>> {
        let functions = py.detach(|| guard("Binary.functions", || self.inner.functions()))?;
        functions
            .iter()
            .cloned()
            .map(|function| Py::new(py, function))
            .collect()
    }

    /// Lazy iterator over the function inventory.
    fn iter_functions(&self, py: Python<'_>) -> PyResult<FunctionIterator> {
        let functions = py.detach(|| guard("Binary.iter_functions", || self.inner.functions()))?;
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
                let binary = self.inner.binary_snapshot()?;
                match (parsed, name.as_deref()) {
                    (None, None) => Err(SdkError::InvalidOption(
                        "function() requires an address or a name".to_string(),
                    )),
                    (Some(address), None) => {
                        if let Some(info) = binary.function_at_exact(address) {
                            return Ok(function_from_info(&binary, info));
                        }
                        if let Some(info) = binary.function_at(address) {
                            return Ok(function_from_info(&binary, info));
                        }
                        Err(SdkError::FunctionNotFound(format!(
                            "no function found at address 0x{address:x}"
                        )))
                    }
                    (Some(address), Some(name)) => {
                        if let Some(info) = binary.function_at_exact(address) {
                            let function = function_from_info(&binary, info);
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
                        let functions = self.inner.functions()?;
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
    }

    /// Function at an address or containing an address, or `None`.
    fn function_at(&self, address: &Bound<'_, PyAny>) -> PyResult<Option<Function>> {
        let address = parse_address(address).map_err(SdkError::into_pyerr)?;
        let binary = self.inner.binary_snapshot().map_err(SdkError::into_pyerr)?;
        Ok(binary
            .function_at(address)
            .map(|info| function_from_info(&binary, info)))
    }

    /// Function whose entry address is exactly `address`, or `None`.
    fn function_at_exact(&self, address: &Bound<'_, PyAny>) -> PyResult<Option<Function>> {
        let address = parse_address(address).map_err(SdkError::into_pyerr)?;
        let binary = self.inner.binary_snapshot().map_err(SdkError::into_pyerr)?;
        Ok(binary
            .function_at_exact(address)
            .map(|info| function_from_info(&binary, info)))
    }

    /// Imported functions.
    fn imports(&self, py: Python<'_>) -> PyResult<Vec<Py<Function>>> {
        let functions = py.detach(|| {
            guard("Binary.imports", || {
                let binary = self.inner.binary_snapshot()?;
                Ok(binary
                    .imports()
                    .map(|info| function_from_info(&binary, info))
                    .collect::<Vec<_>>())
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
                let binary = self.inner.binary_snapshot()?;
                Ok(binary
                    .exports()
                    .map(|info| function_from_info(&binary, info))
                    .collect::<Vec<_>>())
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
                let binary = self.inner.binary_snapshot()?;
                Ok(collect_symbols(&binary))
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
                let snapshot = self.inner.snapshot()?;
                let count = count.unwrap_or(snapshot.options.disassembly_count);
                disassemble_window(&snapshot.binary, address, count)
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
                let binary = self.inner.binary_snapshot()?;
                disassemble_function_impl(&binary, address)
            })
        })
    }

    /// Decompile one function, by address or exact function name.
    #[pyo3(signature = (address=None, name=None, cancellation_token=None))]
    fn decompile(
        &self,
        py: Python<'_>,
        address: Option<&Bound<'_, PyAny>>,
        name: Option<String>,
        cancellation_token: Option<PyRef<'_, PyCancellationToken>>,
    ) -> PyResult<Decompilation> {
        let cancellation_token = cancellation_token.map(|token| token.inner.clone());
        let mut address_value: Option<u64> = None;
        let mut name = name;
        if let Some(value) = address {
            match parse_address(value) {
                Ok(parsed) => address_value = Some(parsed),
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
        if address_value.is_none() && name.is_none() {
            return Err(SdkError::InvalidOption(
                "decompile() requires an address or a function name".to_string(),
            )
            .into_pyerr());
        }
        let data = py.detach(|| {
            guard("Binary.decompile", || {
                let address = match (address_value, name) {
                    (Some(address), _) => address,
                    (None, Some(name)) => resolve_function_name(&self.inner, &name)?,
                    (None, None) => unreachable!("validated above"),
                };
                decompile_one(&self.inner, address, cancellation_token.as_ref())
            })
        })?;
        Ok(Decompilation::new(data))
    }

    /// Decompile a list of addresses (or names), preserving request order.
    #[pyo3(signature = (addresses, parallel=None, cancellation_token=None))]
    fn decompile_many(
        &self,
        py: Python<'_>,
        addresses: Vec<Py<PyAny>>,
        parallel: Option<bool>,
        cancellation_token: Option<PyRef<'_, PyCancellationToken>>,
    ) -> PyResult<Vec<Py<Decompilation>>> {
        let cancellation_token = cancellation_token.map(|token| token.inner.clone());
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
                self.inner.ensure_open()?;
                let mut address_list = Vec::with_capacity(resolved.len());
                let mut name_iter = names.iter();
                for entry in resolved {
                    match entry {
                        Some(address) => address_list.push(address),
                        None => {
                            let name = name_iter.next().expect("name accounting");
                            address_list.push(resolve_function_name(&self.inner, name)?);
                        }
                    }
                }
                decompile_many(
                    &self.inner,
                    &address_list,
                    parallel,
                    cancellation_token.as_ref(),
                )
            })
        })?;
        data.into_iter()
            .map(|item| Py::new(py, Decompilation::new(item)))
            .collect()
    }

    /// Decompile every discovered function, optionally limited and serial.
    #[pyo3(signature = (limit=None, parallel=None, cancellation_token=None))]
    fn decompile_all(
        &self,
        py: Python<'_>,
        limit: Option<usize>,
        parallel: Option<bool>,
        cancellation_token: Option<PyRef<'_, PyCancellationToken>>,
    ) -> PyResult<Vec<Py<Decompilation>>> {
        let cancellation_token = cancellation_token.map(|token| token.inner.clone());
        let data = py.detach(|| {
            guard("Binary.decompile_all", || {
                decompile_all_impl(&self.inner, limit, parallel, cancellation_token.as_ref())
            })
        })?;
        data.into_iter()
            .map(|item| Py::new(py, Decompilation::new(item)))
            .collect()
    }

    /// Lift the function containing `address` to p-code IR.
    fn ir(&self, py: Python<'_>, address: &Bound<'_, PyAny>) -> PyResult<FunctionIR> {
        let address = parse_address(address).map_err(SdkError::into_pyerr)?;
        py.detach(|| guard("Binary.ir", || generate_ir(&self.inner, address)))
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
                generate_cfg(&self.inner, address, model.as_deref())
            })
        })
    }

    fn __enter__(slf: PyRef<'_, Self>) -> PyResult<PyRef<'_, Self>> {
        slf.inner.ensure_open().map_err(SdkError::into_pyerr)?;
        Ok(slf)
    }

    fn __exit__(
        &self,
        _exc_type: Option<&Bound<'_, PyAny>>,
        _exc_value: Option<&Bound<'_, PyAny>>,
        _traceback: Option<&Bound<'_, PyAny>>,
    ) -> bool {
        self.close_sync();
        false
    }

    fn __repr__(&self) -> PyResult<String> {
        let binary = self.inner.binary_snapshot().map_err(SdkError::into_pyerr)?;
        Ok(format!(
            "Binary(path={:?}, format={:?}, arch={:?}, functions={})",
            self.inner.path,
            binary.format,
            architecture_name(&binary).0,
            canonical_view_counts(&binary).functions
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    /// Options and generation share one lock: concurrent readers never observe
    /// a generation paired with the other generation's option value.
    #[test]
    fn config_snapshot_pairs_options_and_generation_atomically() {
        let initial_options = AnalysisOptions {
            output_language: "rust".to_string(),
            ..AnalysisOptions::default()
        };
        let config = Arc::new(RwLock::new(ConfigState {
            generation: 0,
            options: initial_options,
        }));
        let writer = {
            let config = Arc::clone(&config);
            thread::spawn(move || {
                for generation in 1..=50_000u64 {
                    let mut state = write_lock(&config);
                    state.generation = generation;
                    state.options.output_language = if generation.is_multiple_of(2) {
                        "rust".to_string()
                    } else {
                        "c".to_string()
                    };
                    drop(state);
                    thread::yield_now();
                }
            })
        };
        let reader = {
            let config = Arc::clone(&config);
            thread::spawn(move || {
                for _ in 0..100_000 {
                    let state = read_lock(&config);
                    let expected = if state.generation.is_multiple_of(2) {
                        "rust"
                    } else {
                        "c"
                    };
                    assert_eq!(state.options.output_language, expected);
                    drop(state);
                    thread::yield_now();
                }
            })
        };
        writer.join().expect("writer thread");
        reader.join().expect("reader thread");
    }

    #[test]
    fn cache_lookup_is_isolated_by_generation() {
        let mut cache: BoundedCache<u64> = BoundedCache::default();
        cache.insert(0x10, 2, Arc::new(42), 8, None, None);
        assert!(cache.get(0x10, 1).is_none());
        assert_eq!(cache.get(0x10, 2).as_deref(), Some(&42));

        let caches = Caches {
            functions: Some(FunctionsCache {
                generation: 2,
                include_nonuser: false,
                functions: Arc::new(Vec::new()),
            }),
            facts: Some(FactsCache {
                generation: 2,
                scan_signatures: false,
                facts: Arc::new(FactStore::default()),
            }),
            ..Caches::default()
        };
        assert!(caches.cached_functions(1, false).is_none());
        assert!(caches.cached_functions(2, false).is_some());
        assert!(caches.cached_functions(2, true).is_none());
        assert!(caches.cached_facts(1, false).is_none());
        assert!(caches.cached_facts(2, false).is_some());
        assert!(caches.cached_facts(2, true).is_none());
    }

    #[test]
    fn decompile_gate_ignores_older_generation_limit_changes() {
        let gate = DecompileGate::new(0, 2);
        gate.set_limit(2, 1);
        assert_eq!(lock(&gate.state).limit, 1);
        // A delayed task carrying an older snapshot cannot raise the limit.
        gate.set_limit(1, 8);
        assert_eq!(lock(&gate.state).limit, 1);
        gate.set_limit(3, 4);
        assert_eq!(lock(&gate.state).limit, 4);
    }

    #[test]
    fn decompile_gate_tracks_active_and_peak() {
        let gate = DecompileGate::new(0, 2);
        {
            let _first = gate.acquire();
            let _second = gate.acquire();
            assert_eq!(gate.active(), 2);
            assert_eq!(gate.peak_active(), 2);
        }
        assert_eq!(gate.active(), 0);
        assert_eq!(gate.peak_active(), 2);
    }
}
