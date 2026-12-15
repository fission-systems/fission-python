//! Instruction decoding and disassembly.

use fission_core::{DISASM_MAX_INSTRUCTION_BYTES, DISASM_MAX_READ_WINDOW, DISASM_READ_WINDOW};
use fission_decompiler::disasm::{
    decode_context_for_address, disassemble_function as decompile_disassemble_function,
};
use fission_sleigh::runtime::RuntimeSleighFrontend;

use crate::binary::SessionState;
use crate::error::{SdkError, SdkResult};
use crate::types::Instruction;

fn frontend_for_binary(
    binary: &fission_loader::loader::LoadedBinary,
) -> SdkResult<RuntimeSleighFrontend> {
    let load_spec = binary.load_spec().ok_or_else(|| {
        SdkError::Disassembly(format!("missing Ghidra load spec for `{}`", binary.path))
    })?;
    RuntimeSleighFrontend::new_for_load_spec(load_spec)
        .map_err(|error| SdkError::Disassembly(error.to_string()))
}

/// Decode up to `count` instructions starting at `address`.
pub(crate) fn disassemble_window(
    state: &SessionState,
    address: u64,
    count: usize,
) -> SdkResult<Vec<Instruction>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let binary = &state.binary;
    let data = binary.data.as_slice();
    let frontend = frontend_for_binary(binary)?;
    let address_state = frontend.normalize_low_bit_code_address(address);
    let decode_addr = address_state.address;

    let section = binary
        .section_containing_for_execution(decode_addr)
        .ok_or_else(|| {
            SdkError::InvalidAddress(format!("address 0x{decode_addr:x} is not in any section"))
        })?;

    let offset = decode_addr
        .checked_sub(section.virtual_address)
        .ok_or_else(|| {
            SdkError::InvalidAddress(format!(
                "address 0x{decode_addr:x} is before section `{}`",
                section.name
            ))
        })?;
    let file_offset = offset
        .checked_add(section.file_offset)
        .and_then(|value| usize::try_from(value).ok());
    let Some(file_offset) = file_offset else {
        return Err(SdkError::InvalidAddress(format!(
            "address 0x{decode_addr:x} is outside file bounds"
        )));
    };
    if file_offset > data.len() {
        return Err(SdkError::InvalidAddress(format!(
            "address 0x{decode_addr:x} is outside file bounds"
        )));
    }

    let remaining_virtual =
        usize::try_from(section.virtual_size.saturating_sub(offset)).unwrap_or(usize::MAX);
    let available = remaining_virtual.min(data.len() - file_offset);
    if available == 0 {
        return Err(SdkError::InvalidAddress(format!(
            "address 0x{decode_addr:x} has no backing bytes in section `{}`",
            section.name
        )));
    }

    let window_len = count
        .saturating_mul(DISASM_MAX_INSTRUCTION_BYTES)
        .clamp(DISASM_READ_WINDOW, DISASM_MAX_READ_WINDOW)
        .min(available);
    let bytes = &data[file_offset..file_offset + window_len];
    let context_override =
        decode_context_for_address(binary, &frontend, address, address_state.context_override);
    let decoded = frontend
        .decode_window_with_context_override(bytes, decode_addr, count, context_override)
        .map_err(|error| SdkError::Disassembly(error.to_string()))?;

    Ok(decoded.iter().map(Instruction::from_decoded).collect())
}

/// Disassemble the complete function containing `address`.
pub(crate) fn disassemble_function(
    state: &SessionState,
    address: u64,
) -> SdkResult<Vec<Instruction>> {
    let binary = &state.binary;
    if binary.function_at(address).is_none() {
        return Err(SdkError::FunctionNotFound(format!(
            "no function found at address 0x{address:x}"
        )));
    }
    let rows = decompile_disassemble_function(binary, address).map_err(SdkError::Disassembly)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let size = row.bytes_hex.split_whitespace().count();
            Instruction {
                address: row.address,
                bytes_hex: row.bytes_hex,
                text: row.text,
                size,
                target_address: row.target_addr,
                refers_to: row.refers_to,
                source: binary
                    .line_for_address(row.address)
                    .map(|line| format!("{}:{}", line.file, line.line)),
            }
        })
        .collect())
}
