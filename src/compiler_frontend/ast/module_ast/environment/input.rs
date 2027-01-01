//! Header-stage input contract for AST environment construction.
//!
//! AST environment building consumes the header-built symbol package and dependency visibility as one
//! named value so later phases do not receive loose pieces of header-stage state.

use crate::compiler_frontend::ast::generic_functions::ModuleMaterialisationContext;
use crate::compiler_frontend::headers::SourceTokenOwners;
use crate::compiler_frontend::headers::binding_environment::HeaderBindingEnvironment;
use crate::compiler_frontend::headers::module_symbols::ModuleSymbols;
use crate::compiler_frontend::semantic_identity::OriginFunctionId;
use crate::compiler_frontend::symbols::path_interner::PathId;
use rustc_hash::FxHashSet;

/// A generated body's local name for one const row in the same declaring context.
#[derive(Clone)]
pub(in crate::compiler_frontend::ast) struct RetainedConstCallable {
    pub local_path: PathId,
    /// In this path's own domain. The const row keeps a separately mounted copy.
    pub source_file: PathId,
    pub row_index: usize,
}

/// A generated body replays local const rows from its declaring context. Only
/// methods retained as provider calls need to cross the registry boundary.
pub(in crate::compiler_frontend::ast) struct RetainedConstCallables<'a> {
    pub context: &'a ModuleMaterialisationContext,
    pub rows: &'a [RetainedConstCallable],
    pub provider_methods: FxHashSet<&'a OriginFunctionId>,
}

/// Header-stage outputs consumed by AST environment construction.
///
/// WHAT: bundles module symbols, source token owners and the header-built binding environment into
/// one named contract. WHY: AST should receive header/dependency-sort output as a single type,
/// not as loose arguments split across `new` and `build`.
pub(crate) struct AstEnvironmentInput<'a> {
    /// Retained const-callable evidence for a generated body, separate from provider surfaces.
    pub(crate) declaring_const_callables: Option<RetainedConstCallables<'a>>,
    pub(crate) module_symbols: ModuleSymbols,
    pub(crate) binding_environment: HeaderBindingEnvironment,
    pub(crate) source_token_owners: SourceTokenOwners,
}
