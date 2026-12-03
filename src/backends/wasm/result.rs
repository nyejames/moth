//! Results produced by the Wasm backend.
//!
//! The backend always returns LIR for inspection/debugging. When emission is enabled it also
//! returns the encoded `.wasm` module bytes.

use crate::backends::wasm::lir::module::WasmLirModule;

#[derive(Debug, Clone)]
pub(crate) struct WasmLirBackendResult {
    /// Canonical lowered module used as the stable seam before byte emission.
    /// WHAT: this is always returned, even when emission is enabled.
    /// WHY: lowering tests inspect it and emission consumes it.
    pub lir_module: WasmLirModule,
    /// Emitted Wasm bytes when module emission is enabled.
    pub wasm_bytes: Option<Vec<u8>>,
}
