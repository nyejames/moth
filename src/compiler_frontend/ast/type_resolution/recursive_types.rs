//! Recursive generic, runtime layout and non-generic payload self-reference checks.

use crate::compiler_frontend::ast::type_resolution::TypeResolutionResult;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::{
    InvalidChoiceVariantReason, InvalidDeclarationReason,
};
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{BuiltinTypeConstructor, TypeConstructor, TypeId};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use rustc_hash::{FxHashMap, FxHashSet};

pub(crate) fn validate_no_recursive_generic_type(
    declaration_path: &PathId,
    type_id: TypeId,
    type_environment: &TypeEnvironment,
    span: Option<SourceSpan>,
) -> TypeResolutionResult<()> {
    if !type_id_references_nominal_path(
        type_id,
        declaration_path,
        type_environment,
        RecursionReach::Generic,
    ) {
        return Ok(());
    }

    Err(names_declarations::invalid_declaration(
        InvalidDeclarationReason::RecursiveGenericType,
        None,
        span,
    ))
}

#[derive(Clone, Copy)]
enum RecursionReach {
    Generic,
    NonGenericPayload,
}

fn type_id_references_nominal_path(
    type_id: TypeId,
    declaration_path: &PathId,
    type_environment: &TypeEnvironment,
    reach: RecursionReach,
) -> bool {
    let mut pending = vec![type_id];
    let mut visited = FxHashSet::default();
    while let Some(type_id) = pending.pop() {
        if !visited.insert(type_id) {
            continue;
        }
        match type_environment.get(type_id) {
            Some(TypeDefinition::Custom(definition)) if definition.path == *declaration_path => {
                return true;
            }
            Some(TypeDefinition::GenericInstance(instance)) => {
                if matches!(reach, RecursionReach::Generic)
                    && type_environment.nominal_path_by_id(instance.base) == Some(declaration_path)
                {
                    return true;
                }
                pending.extend(instance.arguments.iter().copied());
            }
            Some(TypeDefinition::Constructed(constructed))
                if matches!(reach, RecursionReach::Generic)
                    || matches!(
                        constructed.constructor,
                        TypeConstructor::Builtin(
                            BuiltinTypeConstructor::Option
                                | BuiltinTypeConstructor::Collection { .. }
                        )
                    ) =>
            {
                pending.extend(constructed.arguments.iter().copied());
            }
            _ => {}
        }
    }
    false
}

// --------------------------------
//  Runtime struct cycle validation
// --------------------------------

fn collect_runtime_struct_dependencies(
    type_id: TypeId,
    type_environment: &TypeEnvironment,
    dependencies: &mut FxHashSet<PathId>,
) {
    let mut pending = vec![type_id];
    let mut visited = FxHashSet::default();
    while let Some(type_id) = pending.pop() {
        if !visited.insert(type_id) {
            continue;
        }
        match type_environment.get(type_id) {
            Some(TypeDefinition::Custom(definition)) => {
                dependencies.insert(definition.path);
            }
            Some(TypeDefinition::Constructed(constructed)) => {
                pending.extend(constructed.arguments.iter().copied());
            }
            Some(TypeDefinition::GenericInstance(instance)) => {
                if let Some(path) = type_environment.nominal_path_by_id(instance.base) {
                    dependencies.insert(*path);
                }
                pending.extend(instance.arguments.iter().copied());
            }
            _ => {}
        }
    }
}

/// Traverse common and payload members of each registered definition once, including inline types.
pub(crate) fn validate_no_recursive_custom_types(
    type_environment: &TypeEnvironment,
    path_fork: &PathInternerFork,
) -> TypeResolutionResult<()> {
    enum Visit {
        Enter(PathId),
        Leave,
    }

    let mut pending = Vec::new();
    let mut ancestors = Vec::new();
    let mut active = FxHashMap::default();
    let mut completed = FxHashSet::default();
    for (root, _) in type_environment.nominal_path_bindings() {
        pending.push(Visit::Enter(root));
        while let Some(visit) = pending.pop() {
            let Visit::Enter(current) = visit else {
                let finished = ancestors.pop().expect("each leave follows an enter");
                active.remove(&finished);
                completed.insert(finished);
                continue;
            };

            if completed.contains(&current) {
                continue;
            }
            let Some(id) = type_environment
                .nominal_id_for_path(&current)
                .and_then(|nominal| type_environment.type_id_for_nominal_id(nominal))
            else {
                crate::compiler_bug!(
                    crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                    "registered Custom Type has no type handle"
                );
            };
            let mut fields = type_environment.all_custom_fields(id);
            if let Some(&index) = active.get(&current) {
                let cycle = ancestors[index..]
                    .iter()
                    .map(|&path| {
                        path_fork
                            .component(path)
                            .expect("runtime struct cycle paths must have final components")
                    })
                    .collect();
                let cycle_span = fields.next().and_then(|field| field.span);
                return Err(names_declarations::invalid_declaration(
                    InvalidDeclarationReason::RecursiveRuntimeStruct { cycle },
                    None,
                    cycle_span,
                ));
            }

            active.insert(current, ancestors.len());
            ancestors.push(current);
            pending.push(Visit::Leave);
            let edge_start = pending.len();
            for field in fields {
                let mut dependencies = FxHashSet::default();
                collect_runtime_struct_dependencies(
                    field.type_id,
                    type_environment,
                    &mut dependencies,
                );
                pending.extend(dependencies.into_iter().map(Visit::Enter));
            }
            pending[edge_start..].reverse();
        }
    }

    Ok(())
}

/// Reject a non-generic variant payload that names the declaring nominal.
///
/// For non-generic declarations the reach matches the retired syntax walk: a direct nominal
/// reference, or the same reference through an option, a collection or the arguments of an
/// applied type. Maps and the applied head itself stay outside that reach. A generic declaration
/// that applies itself reports `RecursiveGenericType`. A bare self-reference without type
/// arguments fails earlier as missing type arguments, because resolution owns arity.
pub(crate) fn validate_no_non_generic_payload_self_reference(
    declaration_path: &PathId,
    field_type_id: TypeId,
    type_environment: &TypeEnvironment,
    span: Option<SourceSpan>,
) -> TypeResolutionResult<()> {
    if type_id_references_nominal_path(
        field_type_id,
        declaration_path,
        type_environment,
        RecursionReach::NonGenericPayload,
    ) {
        return Err(choices_control_flow::invalid_choice_variant(
            InvalidChoiceVariantReason::RecursiveDeclaration,
            None,
            None,
            vec![],
            span,
        ));
    }
    Ok(())
}
