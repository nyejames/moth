//! In-process validation for emitted Wasm bytes.

use crate::compiler_frontend::compiler_messages::compiler_errors::InfrastructureFailure;

pub(crate) fn validate_emitted_module(wasm_bytes: &[u8]) -> Result<(), InfrastructureFailure> {
    // WHAT: run an in-process validator pass in debug/test workflows.
    // WHY: this provides immediate structural/type feedback without requiring external tools.
    let mut validator = wasmparser::Validator::new();

    validator.validate_all(wasm_bytes).map_err(|error| {
        InfrastructureFailure::wasm_generation(format!("Wasm validation failed: {error}"))
    })?;

    Ok(())
}
