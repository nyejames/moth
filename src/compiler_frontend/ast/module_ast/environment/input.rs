//! Header-stage input contract for AST environment construction.
//!
//! AST environment building consumes the header-built symbol package and dependency visibility as one
//! named value so later phases do not receive loose pieces of header-stage state.

use crate::compiler_frontend::ast::generic_functions::ModuleMaterialisationContext;
use crate::compiler_frontend::headers::SourceTokenOwners;
use crate::compiler_frontend::headers::binding_environment::HeaderBindingEnvironment;
use crate::compiler_frontend::headers::module_symbols::ModuleSymbols;
use crate::compiler_frontend::symbols::path_interner::PathId;

/// Header-stage outputs consumed by AST environment construction.
///
/// WHAT: bundles module symbols, source token owners and the header-built binding environment into
/// one named contract. WHY: AST should receive header/dependency-sort output as a single type,
/// not as loose arguments split across `new` and `build`.
pub(crate) struct AstEnvironmentInput<'a> {
    /// Private const callable rows the declaring generic template carries into a generated body.
    pub(crate) declaring_const_callables:
        Option<(&'a ModuleMaterialisationContext, &'a [(PathId, usize)])>,
    pub(crate) module_symbols: ModuleSymbols,
    pub(crate) binding_environment: HeaderBindingEnvironment,
    pub(crate) source_token_owners: SourceTokenOwners,
}
