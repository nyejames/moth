//! HTML's memory-independent scalar WebAssembly provider and shipped Math assets.
//! Both paths validate annotations against the assembly before publishing bindings or assets.

pub(crate) mod math;
mod prepare;
mod provider;
#[cfg(test)]
mod tests;

use crate::compiler_frontend::compiler_messages::diagnostics::families::imports::InvalidWatModuleCode;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
pub(crate) use provider::WatExternalImportProvider;
use std::ops::Range;

const MAX_WAT_BYTES: usize = 1024 * 1024;

#[derive(Debug)]
struct WatError {
    reason: InvalidWatModuleCode,
    message: String,
    primary: Range<usize>,
    related: Option<Range<usize>>,
}

#[derive(Debug)]
struct WatFunction {
    name: String,
    export: String,
    parameters: Vec<FixedScalar>,
    result: Option<FixedScalar>,
    annotation: Range<usize>,
    declaration: Range<usize>,
}

#[derive(Debug)]
struct PreparedModule {
    bytes: Vec<u8>,
    functions: Vec<WatFunction>,
    export_count: usize,
    uses_helper: bool,
}

#[derive(Debug)]
pub(crate) struct HelperImport {
    pub(crate) module: &'static str,
    pub(crate) export: &'static str,
    parameters: &'static [FixedScalar],
    result: Option<FixedScalar>,
}

/// A closed leaf, never a URL or a lookup relative to a user's file.
pub(crate) const SCALAR_HELPER: HelperImport = HelperImport {
    module: "@moth/scalar",
    export: "min_i32",
    parameters: &[FixedScalar::I32, FixedScalar::I32],
    result: Some(FixedScalar::I32),
};
