//! Binds owner-local generic slots from retained declaration contracts and completed file visibility.
//!
//! Functions use first signature occurrence. Custom Types use their explicit `of` order;
//! descendant annotations only validate membership and use, never establish position.

use super::binding_environment::{FileVisibility, HeaderBindingEnvironment};
use super::module_symbols::{GenericDeclarationKind, ModuleSymbols};
use super::parse_file_headers::HeaderPreparationFailure;
use super::reusable_generics::{ReusableGenericDeclaration, is_visible_trait};
use super::types::{Header, HeaderKind};
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    names_declarations, token_lexical,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, DiagnosticDraft, InvalidDeclarationReason,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::generic_parameters::{
    GenericLimit, GenericParameter, GenericParameterList, TypeParameterId,
};
use crate::compiler_frontend::datatypes::parsed::ParsedTypeRef;
use crate::compiler_frontend::declaration_syntax::custom_type::CustomTypeSyntax;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    FunctionSignatureSyntax, SignatureDependency, SignatureMemberKind,
};
use crate::compiler_frontend::declaration_syntax::type_syntax::{
    ParsedNamedTypeReference, for_each_named_type_in_parsed_ref,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use rustc_hash::{FxHashMap, FxHashSet};
use std::convert::Infallible;

pub(super) fn bind_header_generic_parameters(
    headers: &mut [Header],
    symbols: &mut ModuleSymbols,
    bindings: &HeaderBindingEnvironment,
    paths: &PathInternerFork,
    strings: &StringTable,
) -> Result<usize, HeaderPreparationFailure> {
    let mut function_slot_count = 0;
    for header in headers {
        if !matches!(
            header.kind,
            HeaderKind::Function { .. } | HeaderKind::Custom { .. }
        ) {
            continue;
        }
        // Symbol collection indexes every prepared header's source before binding begins.
        let file = symbols.source_paths_by_source_id[&header.tokens.source()];
        let visibility = bindings
            .visibility_for(&file)
            .map_err(|error| HeaderPreparationFailure::Infrastructure(error.into()))?;

        match &mut header.kind {
            HeaderKind::Function {
                generic_parameters,
                signature,
            } => {
                let allows_direct_trait_inputs = signature.evaluation
                    == CallableEvaluation::Runtime
                    && !symbols
                        .receiver_method_paths
                        .contains(&header.declaration_path);
                *generic_parameters = bind_function_parameters(
                    signature,
                    visibility,
                    paths,
                    strings,
                    allows_direct_trait_inputs,
                );
                if !generic_parameters.is_empty() {
                    function_slot_count += generic_parameters.parameters.len();
                    symbols
                        .generic_declarations_by_path
                        .insert(header.declaration_path, GenericDeclarationKind::Function);
                }
            }
            HeaderKind::Custom {
                generic_parameters,
                members,
            } => {
                bind_nominal_parameters(generic_parameters, members, visibility, strings)
                    .map_err(DiagnosticBag::from)?;
            }
            _ => {}
        }
    }
    Ok(function_slot_count)
}

fn bind_function_parameters(
    signature: &FunctionSignatureSyntax,
    visibility: &FileVisibility,
    paths: &PathInternerFork,
    strings: &StringTable,
    allows_direct_trait_inputs: bool,
) -> GenericParameterList {
    let mut parameters = Vec::new();
    let mut seen_names = FxHashSet::default();
    let has_named_generics = !visibility.reusable_generics.is_empty();
    for member in &signature.parameters {
        if allows_direct_trait_inputs
            && member.default.is_none()
            && let SignatureMemberKind::DeclaredType(ParsedTypeRef::Named {
                name,
                span: Some(span),
                ..
            }) = &member.kind
            && is_visible_trait(*name, visibility, strings)
        {
            // The authored occurrence identifies a direct slot. Repeating a trait spelling
            // never links inputs or introduces a type name in scope.
            parameters.push(GenericParameter {
                id: TypeParameterId(parameters.len() as u32),
                name: paths.component(member.id).expect("declared parameter path"),
                span: Some(*span),
                limit: GenericLimit::Trait {
                    identity: *name,
                    direct: true,
                },
                limit_span: Some(*span),
            });
        } else if has_named_generics {
            match member.visit_dependencies(&mut |dependency| {
                if let SignatureDependency::Type(annotation) = dependency {
                    collect_named_function_parameters(
                        annotation,
                        visibility,
                        &mut seen_names,
                        &mut parameters,
                    );
                }
                Ok::<_, Infallible>(())
            }) {
                Ok(()) => {}
                Err(impossible) => match impossible {},
            }
        }
    }
    if has_named_generics {
        // The retained ordinary contract already puts the optional error channel last.
        for slot in signature.ordinary_return_slots() {
            collect_named_function_parameters(
                &slot.value.type_annotation,
                visibility,
                &mut seen_names,
                &mut parameters,
            );
        }
    }
    GenericParameterList { parameters }
}

fn collect_named_function_parameters(
    annotation: &ParsedTypeRef,
    visibility: &FileVisibility,
    seen_names: &mut FxHashSet<StringId>,
    parameters: &mut Vec<GenericParameter>,
) {
    visit_reusable_generics(annotation, visibility, |declaration, span| {
        if seen_names.insert(declaration.name) {
            // There cannot be more slots than source tokens, which have u32 indexes.
            parameters.push(GenericParameter {
                id: TypeParameterId(parameters.len() as u32),
                name: declaration.name,
                span,
                limit: declaration.limit,
                limit_span: Some(declaration.limit_span),
            });
        }
    });
}

fn bind_nominal_parameters(
    generic_parameters: &mut GenericParameterList,
    members: &CustomTypeSyntax,
    visibility: &FileVisibility,
    strings: &StringTable,
) -> Result<(), DiagnosticDraft> {
    if let Some(field) = &members.untyped_field_reference {
        if is_visible_trait(field.reference.string_id(), visibility, strings) {
            return Err(names_declarations::invalid_declaration(
                InvalidDeclarationReason::GenericRequiresFileScope,
                Some(field.name),
                field.name_span,
            ));
        }
        validate_identifier_naming(
            field.name,
            field.name_span,
            IdentifierNamingKind::ValueLike,
            strings,
        )?;
        return Err(token_lexical::unexpected_token_from_tag(
            field.reference,
            field.reference_span,
        ));
    }

    if generic_parameters.is_empty() && visibility.reusable_generics.is_empty() {
        return Ok(());
    }

    let mut listed_and_used = FxHashMap::default();
    for parameter in &mut generic_parameters.parameters {
        let Some(declaration) = visibility.reusable_generics.get(&parameter.name) else {
            return Err(names_declarations::invalid_declaration(
                InvalidDeclarationReason::ExpectedReusableGenericParameter {
                    parameter_name: parameter.name,
                },
                None,
                parameter.span,
            ));
        };
        parameter.limit = declaration.limit;
        parameter.limit_span = Some(declaration.limit_span);
        listed_and_used.insert(parameter.name, false);
    }

    for field in members.all_fields() {
        field.visit_dependencies(&mut |dependency| {
            let SignatureDependency::Type(annotation) = dependency else {
                return Ok(());
            };
            let mut unlisted = None;
            visit_reusable_generics(annotation, visibility, |declaration, span| {
                if let Some(used) = listed_and_used.get_mut(&declaration.name) {
                    *used = true;
                } else if unlisted.is_none() {
                    unlisted = Some((declaration, span));
                }
            });
            if let Some((declaration, span)) = unlisted {
                return Err(names_declarations::invalid_declaration(
                    InvalidDeclarationReason::UnlistedNominalGenericParameter {
                        parameter_name: declaration.name,
                    },
                    None,
                    span,
                )
                .with_label(
                    Some(declaration.span),
                    Some(LabelDraftMessage::PreviousDeclaration),
                ));
            }
            Ok(())
        })?;
    }

    for parameter in &generic_parameters.parameters {
        if !listed_and_used[&parameter.name] {
            return Err(names_declarations::invalid_declaration(
                InvalidDeclarationReason::UnusedGenericParameter {
                    parameter_name: parameter.name,
                },
                None,
                parameter.span,
            ));
        }
    }
    Ok(())
}

fn visit_reusable_generics<'a>(
    annotation: &ParsedTypeRef,
    visibility: &'a FileVisibility,
    mut visit: impl FnMut(&'a ReusableGenericDeclaration, Option<SourceSpan>),
) {
    for_each_named_type_in_parsed_ref(annotation, &mut |reference| {
        if let ParsedNamedTypeReference::Bare { name, span, .. } = reference
            && let Some(declaration) = visibility.reusable_generics.get(&name)
        {
            visit(declaration, span);
        }
    });
}
