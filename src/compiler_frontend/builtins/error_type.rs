//! Builtin `Error` names and lookup.
//!
//! [`super::record_types`] owns the type's fields and registration.

use super::record_types::builtin_record_path;
use crate::compiler_frontend::ast::{ScopeContext, ScopeDeclarationRef};
use crate::compiler_frontend::canonical_type_identity::CanonicalBuiltinType;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;

pub(crate) const ERROR_TYPE_NAME: &str = "Error";

pub(crate) const ERROR_FIELD_MESSAGE: &str = "message";
pub(crate) const ERROR_FIELD_CODE: &str = "code";

/// Builtin type lookup result carrying its canonical semantic identity.
///
/// WHAT: builtin parsers need the canonical `TypeId` for call validation and constructed result
///      types.
/// WHY: keeping the semantic type at the lookup boundary avoids later reverse bridges from
///      display-only representations back into type identity.
#[derive(Clone)]
pub(crate) struct ResolvedBuiltinType {
    pub(crate) type_id: TypeId,
}

pub(crate) fn builtin_error_type_path(
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> PathId {
    builtin_record_path(CanonicalBuiltinType::Error, path_fork, string_table)
}

pub(crate) fn resolve_builtin_error_type_typed(
    context: &ScopeContext,
    span: Option<SourceSpan>,
    string_table: &mut StringTable,
) -> Result<ResolvedBuiltinType, InfrastructureFailure> {
    resolve_builtin_named_type(context, ERROR_TYPE_NAME, span, string_table)
}

fn resolve_builtin_named_type(
    context: &ScopeContext,
    type_name: &str,
    span: Option<SourceSpan>,
    string_table: &mut StringTable,
) -> Result<ResolvedBuiltinType, InfrastructureFailure> {
    let symbol = string_table.intern(type_name);
    let Some(reference) = context.get_reference(&symbol) else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!("Builtin type '{type_name}' is missing from this compilation context."),
        ));
    };
    let type_id = match reference {
        ScopeDeclarationRef::Local { declaration, .. } => declaration.type_id,
        ScopeDeclarationRef::Shared(declaration) => declaration.type_id,
        ScopeDeclarationRef::PendingNumeric { .. } => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "Builtin type '{type_name}' resolved to a pending numeric binding at {span:?}."
                ),
            ));
        }
    };

    // Header preparation declares the builtin error before its nominal type identity
    // exists, so a placeholder id here means this symbol resolved before registration. The
    // display spelling cannot express that: a struct shell still spells `runtime_struct(NONE)`.
    if type_id == builtin_type_ids::NONE {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "Builtin type '{type_name}' resolved to a declaration without a canonical type identity at {span:?}.",
            ),
        ));
    }

    Ok(ResolvedBuiltinType { type_id })
}
