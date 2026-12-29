//! Semantic resolution of authored type syntax into canonical `TypeId`s.
//!
//! WHAT: resolves retained `ParsedTypeRef` syntax directly against visible declarations,
//!       aliases, generic parameters, and the active `TypeEnvironment`.
//! WHY: semantic AST nodes carry canonical type identity, while authored syntax stays with its
//!      declaration or signature.

use crate::compiler_frontend::ast::module_ast::scope_context::ScopeContext;
use crate::compiler_frontend::ast::type_resolution::{
    TypeResolutionResult,
    collections::fold_collection_capacity,
    context::{ResolvedTypeAnnotation, TypeResolutionContext, TypeResolutionFailureKind},
    generics::instantiate_generic_nominal,
    lookup::{
        resolve_bound_local_type, resolve_generic_base_type, resolve_named_type_from_context,
        resolve_namespaced_type_from_context,
    },
    maps::{map_nesting_depth, validate_map_key_type},
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    calls_data, generics_traits_api, names_declarations,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    GenericApplicationErrorReason, InvalidDeclarationReason, InvalidMapTypeReason,
    InvalidTypeAnnotationReason,
};
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::datatypes::parsed::{ParsedCollectionCapacity, ParsedTypeRef};
use crate::compiler_frontend::declaration_syntax::type_syntax::TypeAnnotationContext;
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

/// Resolve a source-authored annotation directly to canonical identity.
///
/// `None` means the syntax is inferred or cannot yet resolve because its declaration has not
/// completed registration. The caller retains the `ParsedTypeRef` and can resolve it again at
/// the correct phase boundary.
pub(crate) fn resolve_parsed_type_annotation(
    source_ref: &ParsedTypeRef,
    span: Option<SourceSpan>,
    context: &mut TypeResolutionContext<'_>,
    string_table: &mut StringTable,
    scope_context: Option<&ScopeContext>,
) -> TypeResolutionResult<ResolvedTypeAnnotation> {
    let mut failure_kind = TypeResolutionFailureKind::Other;
    resolve_parsed_type_annotation_with_failure_kind(
        source_ref,
        span,
        context,
        string_table,
        scope_context,
        &mut failure_kind,
    )
}

pub(crate) fn resolve_parsed_type_annotation_with_failure_kind(
    source_ref: &ParsedTypeRef,
    span: Option<SourceSpan>,
    context: &mut TypeResolutionContext<'_>,
    string_table: &mut StringTable,
    scope_context: Option<&ScopeContext>,
    failure_kind: &mut TypeResolutionFailureKind,
) -> TypeResolutionResult<ResolvedTypeAnnotation> {
    let type_id = resolve_parsed_type_ref(
        source_ref,
        span,
        context,
        string_table,
        scope_context,
        failure_kind,
    )?;
    Ok(ResolvedTypeAnnotation { type_id })
}

/// Reuse a parser-resolved identity when the later phase has no additional resolution work.
///
/// WHAT: returns a retained `TypeId` only when its parsed syntax needs neither generic-context
///       resolution, generic-bound validation, nor deferred constant-capacity folding.
/// WHY: signature and member parsing already resolves ordinary annotations; resolving the same
///      retained names again during environment registration repeats visible type lookups.
pub(crate) fn reusable_type_id_for_parsed_ref(
    source_ref: &ParsedTypeRef,
    candidate: Option<TypeId>,
    context: &TypeResolutionContext<'_>,
) -> Option<TypeId> {
    let type_id = candidate?;
    if type_id == context.type_environment.builtins().none
        || context.type_environment.get(type_id).is_none()
        || parsed_type_ref_needs_late_resolution(source_ref, context)
    {
        return None;
    }

    Some(type_id)
}

fn parsed_type_ref_needs_late_resolution(
    source_ref: &ParsedTypeRef,
    context: &TypeResolutionContext<'_>,
) -> bool {
    match source_ref {
        ParsedTypeRef::Inferred | ParsedTypeRef::This { .. } => true,
        ParsedTypeRef::Named { name, .. } => context
            .generic_parameters
            .is_some_and(|scope| scope.contains_name(*name)),
        ParsedTypeRef::Qualified { .. } => false,
        ParsedTypeRef::Applied { .. } => true,
        ParsedTypeRef::BuiltinBool { .. }
        | ParsedTypeRef::BuiltinChar { .. }
        | ParsedTypeRef::BuiltinFixedScalar { .. }
        | ParsedTypeRef::BuiltinNumber { .. } => false,
        ParsedTypeRef::Collection {
            element,
            fixed_capacity,
            ..
        } => {
            matches!(
                fixed_capacity,
                Some(ParsedCollectionCapacity::BareConstant { .. })
            ) || parsed_type_ref_needs_late_resolution(element, context)
        }
        ParsedTypeRef::Map { key, value, .. } => {
            parsed_type_ref_needs_late_resolution(key, context)
                || parsed_type_ref_needs_late_resolution(value, context)
        }
        ParsedTypeRef::Optional { inner, .. } => {
            parsed_type_ref_needs_late_resolution(inner, context)
        }
    }
}

fn parsed_type_ref_span(source_ref: &ParsedTypeRef) -> Option<SourceSpan> {
    match source_ref {
        ParsedTypeRef::Inferred => None,
        ParsedTypeRef::Named { span, .. }
        | ParsedTypeRef::Qualified { span, .. }
        | ParsedTypeRef::Applied { span, .. }
        | ParsedTypeRef::BuiltinBool { span, .. }
        | ParsedTypeRef::BuiltinChar { span, .. }
        | ParsedTypeRef::BuiltinFixedScalar { span, .. }
        | ParsedTypeRef::BuiltinNumber { span, .. }
        | ParsedTypeRef::This { span, .. }
        | ParsedTypeRef::Collection { span, .. }
        | ParsedTypeRef::Map { span, .. }
        | ParsedTypeRef::Optional { span, .. } => *span,
    }
}

fn resolve_parsed_type_ref(
    source_ref: &ParsedTypeRef,
    span: Option<SourceSpan>,
    context: &mut TypeResolutionContext<'_>,
    string_table: &mut StringTable,
    scope_context: Option<&ScopeContext>,
    failure_kind: &mut TypeResolutionFailureKind,
) -> TypeResolutionResult<Option<TypeId>> {
    increment_ast_counter(AstCounter::TypeResolutionCalls);
    let span = parsed_type_ref_span(source_ref).or(span);
    match source_ref {
        ParsedTypeRef::Inferred | ParsedTypeRef::This { .. } => Ok(None),
        ParsedTypeRef::BuiltinBool { .. } => Ok(Some(context.type_environment.builtins().bool)),
        ParsedTypeRef::BuiltinChar { .. } => Ok(Some(context.type_environment.builtins().char)),
        ParsedTypeRef::BuiltinFixedScalar { scalar, .. } => {
            Ok(Some(builtin_type_ids::fixed_scalar(*scalar)))
        }
        ParsedTypeRef::BuiltinNumber { scale, .. } => {
            Ok(Some(context.type_environment.intern_number(*scale)))
        }
        ParsedTypeRef::Named {
            local_binding: Some(path),
            ..
        }
        | ParsedTypeRef::Qualified {
            local_binding: Some(path),
            ..
        } if let Some(type_id) = resolve_bound_local_type(*path, context) => Ok(Some(type_id)),
        ParsedTypeRef::Named { name, .. } => {
            reject_reusable_generic_outside_owner(*name, span, context, scope_context)?;
            resolve_named_type_from_context(*name, span, context, string_table, failure_kind)
        }
        ParsedTypeRef::Qualified { path, .. } => {
            resolve_namespaced_type_from_context(path, span, context, string_table, failure_kind)
        }
        ParsedTypeRef::Applied {
            base, arguments, ..
        } => resolve_applied_type(
            base,
            arguments,
            span,
            context,
            string_table,
            scope_context,
            failure_kind,
        ),
        ParsedTypeRef::Collection {
            element,
            fixed_capacity,
            ..
        } => {
            // Resolve the element before folding capacity, matching the source diagnostic order.
            let element_type_id = resolve_parsed_type_ref(
                element,
                span,
                context,
                string_table,
                scope_context,
                failure_kind,
            )?;
            let fixed_capacity = match fixed_capacity {
                Some(ParsedCollectionCapacity::BareConstant { .. }) if scope_context.is_none() => {
                    // Header-only generic bounds can be resolved before a value scope exists.
                    // Preserve their old unsized-collection fallback and retained syntax.
                    *failure_kind = TypeResolutionFailureKind::CapacityNotConstant;
                    None
                }
                Some(capacity) => Some(fold_collection_capacity(
                    capacity,
                    scope_context,
                    context.type_environment,
                    context.const_values,
                    failure_kind,
                    string_table,
                )?),
                None => None,
            };

            let Some(element_type_id) = element_type_id else {
                return Ok(None);
            };
            Ok(Some(
                context
                    .type_environment
                    .intern_collection(element_type_id, fixed_capacity),
            ))
        }
        ParsedTypeRef::Map { key, value, .. } => {
            // Validate inline nesting before resolving either member.
            let nesting_depth = map_nesting_depth(source_ref);
            if nesting_depth > 2 {
                return Err(calls_data::invalid_map_type(
                    InvalidMapTypeReason::ExcessiveInlineNesting {
                        depth: nesting_depth,
                    },
                    span,
                ));
            }

            let key_type_id = resolve_parsed_type_ref(
                key,
                span,
                context,
                string_table,
                scope_context,
                failure_kind,
            )?;
            let value_type_id = resolve_parsed_type_ref(
                value,
                span,
                context,
                string_table,
                scope_context,
                failure_kind,
            )?;
            let (Some(key_type_id), Some(value_type_id)) = (key_type_id, value_type_id) else {
                return Ok(None);
            };

            validate_map_key_type(key_type_id, context.type_environment, span)?;
            Ok(Some(
                context
                    .type_environment
                    .intern_map(key_type_id, value_type_id),
            ))
        }
        ParsedTypeRef::Optional { inner, .. } => {
            let Some(inner_type_id) = resolve_parsed_type_ref(
                inner,
                span,
                context,
                string_table,
                scope_context,
                failure_kind,
            )?
            else {
                return Ok(None);
            };

            if context
                .type_environment
                .option_inner_type(inner_type_id)
                .is_some()
            {
                return Err(names_declarations::invalid_type_annotation(
                    TypeAnnotationContext::DeclarationTarget,
                    InvalidTypeAnnotationReason::NestedOptional,
                    span,
                ));
            }

            Ok(Some(context.type_environment.intern_option(inner_type_id)))
        }
    }
}

fn resolve_applied_type(
    base: &ParsedTypeRef,
    arguments: &[ParsedTypeRef],
    span: Option<SourceSpan>,
    context: &mut TypeResolutionContext<'_>,
    string_table: &mut StringTable,
    scope_context: Option<&ScopeContext>,
    failure_kind: &mut TypeResolutionFailureKind,
) -> TypeResolutionResult<Option<TypeId>> {
    let ParsedTypeRef::Named {
        name,
        span: base_span,
        ..
    } = base
    else {
        return Err(generics_traits_api::invalid_generic_application(
            GenericApplicationErrorReason::OnNonNamedType,
            span,
        ));
    };

    reject_reusable_generic_outside_owner(*name, base_span.or(span), context, scope_context)?;
    let base_path = resolve_generic_base_type(
        *name,
        arguments.len(),
        span,
        context,
        string_table,
        failure_kind,
    )?;

    let mut argument_type_ids = Vec::with_capacity(arguments.len());
    for argument in arguments {
        let Some(type_id) = resolve_parsed_type_ref(
            argument,
            span,
            context,
            string_table,
            scope_context,
            failure_kind,
        )?
        else {
            return Ok(None);
        };
        argument_type_ids.push(type_id);
    }

    instantiate_generic_nominal(
        &base_path,
        argument_type_ids.into_boxed_slice(),
        *name,
        span,
        context,
        string_table,
    )
    .map(Some)
}

/// File visibility identifies reusable declarations, but only the owner can establish parameters.
fn reject_reusable_generic_outside_owner(
    name: StringId,
    span: Option<SourceSpan>,
    context: &TypeResolutionContext<'_>,
    scope_context: Option<&ScopeContext>,
) -> TypeResolutionResult<()> {
    // Preliminary signature/member lowering deliberately retains unresolved names for
    // the pass that has the owner's parameter scope.
    if context.skip_unknown_type_name_candidates {
        return Ok(());
    }
    let Some(declaration) = scope_context
        .and_then(|scope| scope.file_visibility.as_deref())
        .and_then(|visibility| visibility.reusable_generics.get(&name))
    else {
        return Ok(());
    };
    if context
        .generic_parameters
        .is_some_and(|scope| scope.contains_name(name))
    {
        return Ok(());
    }

    Err(names_declarations::invalid_declaration(
        InvalidDeclarationReason::GenericParameterOutsideOwner {
            parameter_name: name,
        },
        None,
        span,
    )
    .with_label(
        Some(declaration.span),
        Some(LabelDraftMessage::PreviousDeclaration),
    ))
}
