//! Instantiate a validated Custom Type application after generic base and arity lookup.

use crate::compiler_frontend::ast::generic_bounds::{
    GenericBoundEvidenceContext, validate_nominal_generic_bound_evidence,
};
use crate::compiler_frontend::ast::type_resolution::{
    TypeResolutionResult, context::TypeResolutionContext,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

/// Intern only after all argument identities are known. Bounds apply to that exact instance,
/// even when its declaration's field defaults have not been completed yet.
pub(super) fn instantiate_generic_nominal(
    base_path: &PathId,
    arguments: Box<[TypeId]>,
    instance_name: StringId,
    span: Option<SourceSpan>,
    context: &mut TypeResolutionContext<'_>,
    strings: &StringTable,
) -> TypeResolutionResult<TypeId> {
    let nominal_id = context
        .type_environment
        .nominal_id_for_path(base_path)
        .expect("generic nominal registration must include a nominal identity");
    let type_id = context
        .type_environment
        .intern_generic_instance(nominal_id, arguments);
    let evidence = GenericBoundEvidenceContext {
        type_environment: context.type_environment,
        trait_environment: context.trait_environment,
        lookup: context.trait_evidence_environment,
        strings,
    };
    validate_nominal_generic_bound_evidence(type_id, Some(instance_name), span, &evidence)?;
    Ok(type_id)
}
