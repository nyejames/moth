//! LIR -> Wasm emission subsystem.
//!
//! This layer encodes validated LIR without reinterpreting frontend semantics. `module` first
//! builds a deterministic plan through `sections::build_emit_plan` (indices, helper selection and
//! static layout), then writes core type, import, function, memory, global, export, code and data
//! sections. The optional name section and validation run only when requested.
//!
//! `instructions`, `checked_integer`, `checked_float` and `binary16` encode operations
//! and numeric boundaries.
//!
//! `helpers`, `text_helpers`, `vec_helpers`, `float_format`, `float_power` and
//! `float_remainder` synthesise helper function bodies. The `runtime` modules hold shared
//! helper identifiers and layout metadata, not a separate runtime library. `types` maps
//! ABI values and `names` emits an optional empty name-section envelope.
//!
//! String and vector helpers use the Wasm bulk-memory instruction `memory.copy`.

mod binary16;
mod checked_float;
mod checked_integer;
pub(crate) mod data;
pub(crate) mod exports;
mod float_format;
mod float_power;
mod float_remainder;
pub(crate) mod functions;
pub(crate) mod helpers;
pub(crate) mod imports;
pub(crate) mod instructions;
pub(crate) mod module;
pub(crate) mod names;
pub(crate) mod sections;
mod text_helpers;
pub(crate) mod types;
pub(crate) mod validate;
pub(crate) mod vec_helpers;

#[derive(Debug, Clone)]
pub(crate) struct WasmEmitResult {
    /// Final `.wasm` bytes ready for host/runtime consumption.
    pub wasm_bytes: Vec<u8>,
}
