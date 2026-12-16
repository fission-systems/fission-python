//! Intermediate representation and control-flow graph APIs.

use std::sync::Arc;

use pyo3::prelude::*;

use crate::binary::BinaryInner;
use crate::engine::{AddressCfgSnapshot, AddressEdge, PcodeFunction, Varnode, raw_pcode_function};
use crate::error::{SdkError, SdkResult};
use crate::types::{serialize_json, value_to_py};

/// A p-code varnode (storage location or constant).
#[pyclass(name = "Varnode", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct PyVarnode {
    #[pyo3(get)]
    pub space_id: u64,
    #[pyo3(get)]
    pub offset: u64,
    #[pyo3(get)]
    pub size: u32,
    #[pyo3(get)]
    pub is_constant: bool,
    #[pyo3(get)]
    pub constant_value: i64,
}

impl From<&Varnode> for PyVarnode {
    fn from(varnode: &Varnode) -> Self {
        Self {
            space_id: varnode.space_id,
            offset: varnode.offset,
            size: varnode.size,
            is_constant: varnode.is_constant,
            constant_value: varnode.constant_val,
        }
    }
}

#[pymethods]
impl PyVarnode {
    fn to_dict(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        value_to_py(py, self)
    }

    #[pyo3(signature = (indent=None))]
    fn to_json(&self, indent: Option<usize>) -> PyResult<String> {
        serialize_json(self, indent).map_err(SdkError::into_pyerr)
    }

    fn __repr__(&self) -> String {
        if self.is_constant {
            format!(
                "Varnode(constant={}, size={})",
                self.constant_value, self.size
            )
        } else {
            format!(
                "Varnode(space={}, offset=0x{:x}, size={})",
                self.space_id, self.offset, self.size
            )
        }
    }
}

/// One lifted p-code operation.
#[pyclass(name = "PcodeOp", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct PyPcodeOp {
    #[pyo3(get)]
    pub seq_num: u32,
    #[pyo3(get)]
    pub opcode: String,
    #[pyo3(get)]
    pub address: u64,
    #[pyo3(get)]
    pub asm_mnemonic: Option<String>,
    pub output: Option<PyVarnode>,
    pub inputs: Vec<PyVarnode>,
}

#[pymethods]
impl PyPcodeOp {
    #[getter]
    fn output(&self, py: Python<'_>) -> PyResult<Option<Py<PyVarnode>>> {
        self.output
            .clone()
            .map(|value| Py::new(py, value))
            .transpose()
    }

    #[getter]
    fn inputs(&self, py: Python<'_>) -> PyResult<Vec<Py<PyVarnode>>> {
        self.inputs
            .iter()
            .cloned()
            .map(|value| Py::new(py, value))
            .collect()
    }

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
            "PcodeOp(opcode={:?}, address=0x{:x}, seq_num={})",
            self.opcode, self.address, self.seq_num
        )
    }
}

/// One basic block of lifted p-code.
#[pyclass(name = "BasicBlock", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct BasicBlock {
    #[pyo3(get)]
    pub index: u32,
    #[pyo3(get)]
    pub start_address: u64,
    #[pyo3(get)]
    pub successors: Vec<u32>,
    pub ops: Vec<PyPcodeOp>,
}

#[pymethods]
impl BasicBlock {
    #[getter]
    fn ops(&self, py: Python<'_>) -> PyResult<Vec<Py<PyPcodeOp>>> {
        self.ops.iter().cloned().map(|op| Py::new(py, op)).collect()
    }

    #[getter]
    fn start_address_hex(&self) -> String {
        format!("0x{:x}", self.start_address)
    }

    fn to_dict(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        value_to_py(py, self)
    }

    #[pyo3(signature = (indent=None))]
    fn to_json(&self, indent: Option<usize>) -> PyResult<String> {
        serialize_json(self, indent).map_err(SdkError::into_pyerr)
    }

    fn __len__(&self) -> usize {
        self.ops.len()
    }

    fn __repr__(&self) -> String {
        format!(
            "BasicBlock(index={}, start_address=0x{:x}, ops={}, successors={:?})",
            self.index,
            self.start_address,
            self.ops.len(),
            self.successors
        )
    }
}

/// Lifted p-code IR for one function.
#[pyclass(name = "FunctionIR", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct FunctionIR {
    #[pyo3(get)]
    pub function_address: u64,
    #[pyo3(get)]
    pub name: String,
    pub blocks: Vec<BasicBlock>,
}

#[pymethods]
impl FunctionIR {
    #[getter]
    fn address(&self) -> u64 {
        self.function_address
    }

    #[getter]
    fn address_hex(&self) -> String {
        format!("0x{:x}", self.function_address)
    }

    #[getter]
    fn blocks(&self, py: Python<'_>) -> PyResult<Vec<Py<BasicBlock>>> {
        self.blocks
            .iter()
            .cloned()
            .map(|block| Py::new(py, block))
            .collect()
    }

    #[getter]
    fn block_count(&self) -> usize {
        self.blocks.len()
    }

    #[getter]
    fn op_count(&self) -> usize {
        self.blocks.iter().map(|block| block.ops.len()).sum()
    }

    fn to_dict(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        value_to_py(py, self)
    }

    #[pyo3(signature = (indent=None))]
    fn to_json(&self, indent: Option<usize>) -> PyResult<String> {
        serialize_json(self, indent).map_err(SdkError::into_pyerr)
    }

    fn __len__(&self) -> usize {
        self.blocks.len()
    }

    fn __repr__(&self) -> String {
        format!(
            "FunctionIR(name={:?}, address=0x{:x}, blocks={}, ops={})",
            self.name,
            self.function_address,
            self.blocks.len(),
            self.op_count()
        )
    }
}

/// A directed CFG edge between basic-block start addresses.
#[pyclass(name = "CFGEdge", module = "fission._native")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct PyCfgEdge {
    #[pyo3(get)]
    pub source: u64,
    #[pyo3(get)]
    pub target: u64,
}

impl From<AddressEdge> for PyCfgEdge {
    fn from(edge: AddressEdge) -> Self {
        Self {
            source: edge.from,
            target: edge.to,
        }
    }
}

#[allow(clippy::wrong_self_convention)]
#[pymethods]
impl PyCfgEdge {
    #[getter]
    fn from_address(&self) -> u64 {
        self.source
    }

    #[getter]
    fn to_address(&self) -> u64 {
        self.target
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
            "CFGEdge(source=0x{:x}, target=0x{:x})",
            self.source, self.target
        )
    }
}

/// Address-keyed control-flow graph of a function.
#[pyclass(name = "ControlFlowGraph", module = "fission._native")]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ControlFlowGraph {
    #[pyo3(get)]
    pub function_address: u64,
    #[pyo3(get)]
    pub model: String,
    #[pyo3(get)]
    pub block_starts: Vec<u64>,
    pub edges: Vec<PyCfgEdge>,
    #[pyo3(get)]
    pub exit_blocks: Vec<u64>,
}

#[pymethods]
impl ControlFlowGraph {
    #[getter]
    fn address(&self) -> u64 {
        self.function_address
    }

    #[getter]
    fn address_hex(&self) -> String {
        format!("0x{:x}", self.function_address)
    }

    #[getter]
    fn edges(&self, py: Python<'_>) -> PyResult<Vec<Py<PyCfgEdge>>> {
        self.edges
            .iter()
            .copied()
            .map(|edge| Py::new(py, edge))
            .collect()
    }

    #[getter]
    fn block_count(&self) -> usize {
        self.block_starts.len()
    }

    #[getter]
    fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// Successor block addresses of `block`.
    fn successors(&self, block: &Bound<'_, PyAny>) -> PyResult<Vec<u64>> {
        let source = crate::types::parse_address(block).map_err(SdkError::into_pyerr)?;
        Ok(self
            .edges
            .iter()
            .filter(|edge| edge.source == source)
            .map(|edge| edge.target)
            .collect())
    }

    /// Predecessor block addresses of `block`.
    fn predecessors(&self, block: &Bound<'_, PyAny>) -> PyResult<Vec<u64>> {
        let target = crate::types::parse_address(block).map_err(SdkError::into_pyerr)?;
        Ok(self
            .edges
            .iter()
            .filter(|edge| edge.target == target)
            .map(|edge| edge.source)
            .collect())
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
            "ControlFlowGraph(address=0x{:x}, model={:?}, blocks={}, edges={})",
            self.function_address,
            self.model,
            self.block_starts.len(),
            self.edges.len()
        )
    }
}

fn convert_pcode(function_address: u64, name: String, pcode: &PcodeFunction) -> FunctionIR {
    let blocks = pcode
        .blocks
        .iter()
        .map(|block| BasicBlock {
            index: block.index,
            start_address: block.start_address,
            successors: block.successors.clone(),
            ops: block
                .ops
                .iter()
                .map(|op| {
                    let opcode = serde_json::to_value(op.opcode)
                        .ok()
                        .and_then(|value| value.as_str().map(str::to_string))
                        .unwrap_or_else(|| format!("{:?}", op.opcode));
                    PyPcodeOp {
                        seq_num: op.seq_num,
                        opcode,
                        address: op.address,
                        asm_mnemonic: op.asm_mnemonic.clone(),
                        output: op.output.as_ref().map(PyVarnode::from),
                        inputs: op.inputs.iter().map(PyVarnode::from).collect(),
                    }
                })
                .collect(),
        })
        .collect();
    FunctionIR {
        function_address,
        name,
        blocks,
    }
}

/// Get or lazily lift the function containing `address` into p-code.
pub(crate) fn load_pcode(
    inner: &BinaryInner,
    address: u64,
) -> SdkResult<(u64, String, Arc<PcodeFunction>)> {
    let snapshot = inner.snapshot()?;
    let function = snapshot.binary.function_at(address).ok_or_else(|| {
        SdkError::FunctionNotFound(format!("no function found at address 0x{address:x}"))
    })?;
    let function_address = function.address;
    let name = function.display_name().into_owned();
    if let Some(cached) = inner.cached_ir(function_address, snapshot.generation) {
        return Ok((function_address, name, cached));
    }
    let pcode =
        Arc::new(raw_pcode_function(&snapshot.binary, function_address).map_err(SdkError::IR)?);
    inner.store_ir(
        function_address,
        Arc::clone(&pcode),
        snapshot.generation,
        &snapshot.options,
    );
    Ok((function_address, name, pcode))
}

/// Build the lifted p-code IR for the function containing `address`.
pub(crate) fn generate_ir(inner: &BinaryInner, address: u64) -> SdkResult<FunctionIR> {
    let (function_address, name, pcode) = load_pcode(inner, address)?;
    Ok(convert_pcode(function_address, name, &pcode))
}

/// Build a CFG snapshot for the function containing `address`.
pub(crate) fn generate_cfg(
    inner: &BinaryInner,
    address: u64,
    model: Option<&str>,
) -> SdkResult<ControlFlowGraph> {
    let (function_address, _name, pcode) = load_pcode(inner, address)?;
    let selected = model.unwrap_or("structuring").trim().to_ascii_lowercase();
    let snapshot: AddressCfgSnapshot = match selected.as_str() {
        "structuring" | "pcode_structuring" => AddressCfgSnapshot::from_pcode_structuring(&pcode),
        "builder" | "pcode_builder" | "pcode_cfg_builder" => {
            AddressCfgSnapshot::from_pcode_cfg_builder(&pcode)
                .map_err(|error| SdkError::Analysis(error.to_string()))?
        }
        other => {
            return Err(SdkError::InvalidOption(format!(
                "unknown CFG model `{other}`; expected 'structuring' or 'builder'"
            )));
        }
    };
    Ok(ControlFlowGraph {
        function_address: if snapshot.function_address == 0 {
            function_address
        } else {
            snapshot.function_address
        },
        model: snapshot.model,
        block_starts: snapshot.block_starts,
        edges: snapshot.edges.into_iter().map(PyCfgEdge::from).collect(),
        exit_blocks: snapshot.exit_blocks,
    })
}
