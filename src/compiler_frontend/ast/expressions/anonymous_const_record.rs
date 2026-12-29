//! Field-only literal sites without an established receiving type.
//!
//! The argument owner completes the values first. Only then can the site publish a closed
//! nominal definition, shared by constant folding, projection and runtime materialisation.

use crate::compiler_frontend::ast::const_values::binding::resolve_const_expression_content;
use crate::compiler_frontend::ast::const_values::store::{
    ConstValueField, ConstValueMetadata, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::call_argument::CallAccessMode;
use crate::compiler_frontend::ast::expressions::call_arguments::{
    CallArgumentSyntax, parse_call_arguments_ready,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ConstructorField, OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::{LiteralDomain, ScopeContext};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::DiagnosticToken;
use crate::compiler_frontend::compiler_messages::ValueReceiverContext;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::datatypes::definitions::{CustomTypeDefinition, FieldDefinition};
use crate::compiler_frontend::datatypes::ids::NominalTypeId;
use crate::compiler_frontend::semantic_identity::{
    ConstSiteOrigin, ConstSiteOwner, OriginConstantId, OriginDeclarationId, OriginTypeId,
};
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, ensure_not_keyword_shadow_identifier, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::value_mode::ValueMode;

/// Parse a parenthesised anonymous const record through the shared argument owner.
///
/// The shared parser owns the opening delimiter, separators, named-entry lookahead and recursive
/// value expressions. This helper commits field content directly to the constant graph.
pub(super) fn parse_parenthesized_anonymous_const_record_expression(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<OwnedExpr, ExpressionParseError> {
    let record_span = token_stream.current_span();

    let arguments = parse_call_arguments_ready(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        None,
        CallArgumentSyntax::AnonymousConstRecord,
        path_fork,
    )?;

    // A projection must not discard another field's pending call. Keep the
    // typed constructor until the ordinary required-call rewrite has run.
    let mut retain = context.in_discarded_payload();
    if !retain {
        for argument in &arguments {
            if crate::compiler_frontend::ast::const_values::required_calls::has_deferred_required_call(
                argument.value.id(),
                expression_builder,
                context,
            )? {
                retain = true;
                break;
            }
        }
    }
    let (constant_owner, ordinal) = context.arena.borrow_mut().literal_site(record_span);
    let path = path_fork
        .try_intern_child(
            constant_owner.unwrap_or(context.scope),
            string_table.intern(&format!("<literal:{ordinal}>")),
        )
        .ok_or_else(token_lexical::logical_path_capacity)?;
    let mut definitions = Vec::with_capacity(arguments.len());
    let mut fields = Vec::new();
    let mut operands = Vec::new();
    if retain {
        operands.reserve_exact(arguments.len());
    } else {
        fields.reserve_exact(arguments.len());
    }
    for argument in arguments {
        let field_name = argument.target_param.ok_or_else(|| {
            crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "named-only anonymous record argument had no field name",
            )
        })?;
        let binding_span = argument.target_span;
        ensure_not_keyword_shadow_identifier(field_name, binding_span, string_table)
            .map_err(ExpressionParseError::from)?;
        validate_identifier_naming(
            field_name,
            binding_span,
            IdentifierNamingKind::Field,
            string_table,
        )?;

        if argument.access_mode != CallAccessMode::Shared {
            return Err(token_lexical::unexpected_token_from_tag(
                DiagnosticToken::from_static_tag(TokenTag::MUTABLE),
                argument.marker_span.or(argument.span),
            )
            .into());
        }

        let field_id = path_fork
            .try_intern_child(path, field_name)
            .ok_or_else(token_lexical::logical_path_capacity)?;
        let type_id = expression_builder
            .view_owned(argument.value)?
            .require_single(ValueReceiverContext::ConstructorArgument)?;
        let source = context.source_file_scope.ok_or_else(|| {
            crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "anonymous constant field has no authored scope",
            )
        })?;
        type_interner
            .environment_mut_for_derived_types()
            .register_authored_field(field_id, string_table.resolve(field_name), source);
        definitions.push(FieldDefinition {
            name: field_id,
            type_id,
            span: binding_span,
        });
        if retain {
            operands.push(ConstructorField {
                name: field_id,
                authored_ordinal: argument.authored_ordinal,
                slot: u32::try_from(operands.len()).map_err(|_| {
                    crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "constructor field slot exceeds u32",
                    )
                })?,
                value: argument.value,
            });
            continue;
        }
        let value = resolve_const_expression_content(
            argument.value.id(),
            expression_builder,
            const_values,
            type_interner.environment(),
            context,
            string_table,
        )?;
        fields.push(ConstValueField {
            name: field_id,
            value,
        });
    }
    let types = type_interner.environment_mut_for_derived_types();
    let record_type_id = if let Some(id) = types.nominal_id_for_path(&path) {
        types.type_id_for_nominal_id(id).ok_or_else(|| {
            crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "literal site lost its registered type",
            )
        })?
    } else {
        let id = types.register_literal_type(
            CustomTypeDefinition {
                id: NominalTypeId(0),
                path,
                generic_parameters: None,
                fields: definitions.into_boxed_slice(),
                variants: Box::new([]),
            },
            record_span,
        );
        let owner = match context
            .file_value_resolution
            .as_ref()
            .and_then(|services| services.literal_domain.as_ref())
        {
            Some(LiteralDomain::Source {
                origins,
                public_paths,
            }) => {
                let module = origins.origin_for(record_span.source())?;
                let source = origins.owned_source_for(record_span.source())?;
                constant_owner
                    .and_then(|owner| path_fork.component(owner).map(|name| (owner, name)))
                    .zip(module)
                    .map(|((path, name), module)| {
                        let name = string_table.resolve(name).to_owned();
                        if let Some(source) = source.filter(|_| !public_paths.contains(&path)) {
                            ConstSiteOwner::PrivateConstant {
                                source: source.clone(),
                                name,
                            }
                        } else {
                            ConstSiteOwner::Declaration(OriginDeclarationId::Constant(
                                OriginConstantId::new(module.clone(), name),
                            ))
                        }
                    })
            }
            Some(LiteralDomain::Generated(identity)) => {
                Some(ConstSiteOwner::GeneratedFunction(identity.as_ref().clone()))
            }
            None => None,
        };
        if let Some(owner) = owner {
            let origin = OriginTypeId::from_const_site(ConstSiteOrigin { owner, ordinal });
            types.register_canonical_identity(CanonicalTypeIdentity::SourceNominal(origin), id)?;
        }
        id
    };
    let span = Some(record_span);
    if retain {
        return Ok(expression_builder.struct_instance(
            operands,
            record_type_id,
            span,
            ValueMode::ImmutableOwned,
        )?);
    }
    let mut metadata =
        ConstValueMetadata::resolved(record_type_id, span, ValueMode::ImmutableOwned);
    metadata.value_kind = ConstValueKind::Composite;
    let value = const_values.insert_value(metadata, ConstValuePayload::Record(fields))?;
    Ok(expression_builder.constant(value, record_type_id, span, ValueMode::ImmutableOwned)?)
}
