//! Template expression parsing helpers.
//!
//! WHAT: parses template expressions and handles compile-time folding where applicable.
//! WHY: template expressions have distinct constant/runtime behavior and should not be buried in general token dispatch.

use super::error::{ExpressionParseError, NumericDeferral};
use super::expression_rpn::ExpressionRpnItem;
use super::expression_store::{AstExpressionBuilder, OwnedExpr};
use crate::ast_log;
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_eval::ConstantFoldError;
use crate::compiler_frontend::ast::const_values::const_execution::publish_eager_ordered;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringValue, ConstValueMetadata, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::expressions::failure_classification::pending_authored_expression_failure_facts;
use crate::compiler_frontend::ast::fixed_capacity::{construct_fixed_chars, fixed_char_receiver};
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredExpression, DeferredExpressionServices, DeferredExpressionSuffix,
};
use crate::compiler_frontend::ast::statements::numeric_body_completion::complete_numeric_initializer;
use crate::compiler_frontend::ast::templates::create_template_node::{
    TemplatePosition, is_moth_template_content_constant_path,
};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::Template;
use crate::compiler_frontend::ast::templates::template::{TemplateConstValueKind, TemplateType};
use crate::compiler_frontend::ast::templates::template_folding::{
    OrderedTemplateItems, TemplateEmission,
};
use crate::compiler_frontend::ast::templates::tir::{
    TemplatePreparation, TemplatePreparationMode, TemplatePreparationOutcome,
    TemplateReceivingEvidence, TemplateTirPhase, TirView, fold_prepared_template,
    prepare_tir_view_with_source_scope,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidTemplateSlotReason;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::keywords::PRESENCE_GUARD_SPELLING;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::value_mode::ValueMode;

// Parses a structural bracket expression and folds it to text or a collection where possible.
// WHY: templates appear in expression positions but have their own grammar (slots and
//      definitions). Every template in expression position yields a value, so the function
//      decides whether it stays a runtime value or folds at compile time.
#[allow(
    clippy::too_many_arguments,
    reason = "template expression parsing keeps the token stream, scope, type interner, expression builder, const store, closing-parenthesis policy, value mode, string table, and path fork as separate borrows"
)]
pub(super) fn parse_template_expression(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    consume_closing_parenthesis: bool,
    value_mode: &ValueMode,
    receiving: TemplateReceivingEvidence,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<OwnedExpr, ExpressionParseError> {
    let template_span = Some(token_stream.current_span());
    // A single inline text token does not need structural composition or layout.
    // Keep formatted content, non-character receivers and multi-piece bodies on
    // their normal path, with the same retained-source payload owner.
    let tag = |offset| {
        token_stream
            .token_ref_at_offset(offset)
            .map(|token| token.tag())
    };
    if tag(1) == Some(TokenTag::START_TEMPLATE_BODY)
        && matches!(
            tag(2),
            Some(TokenTag::RAW_STRING_LITERAL | TokenTag::STRING_SLICE_LITERAL)
        )
        && tag(3) == Some(TokenTag::TEMPLATE_CLOSE)
        && !is_moth_template_content_constant_path(context.scope, string_table, path_fork)
        && let Some(text) =
            token_stream.token_string_id_at_in(token_stream.position() + 2, string_table)?
        && !string_table.resolve(text).contains('\n')
        && !string_table.resolve(text).contains('\r')
        && !crate::compiler_frontend::ast::templates::tir::is_layout_text(
            string_table.resolve(text),
        )
        && let Ok(Some(output)) =
            crate::compiler_frontend::ast::templates::tir::resolve_construction_output(
                &TemplateReceivingEvidence {
                    text_receiver: true,
                    ..receiving.clone()
                },
                type_interner.environment(),
                token_stream,
                string_table,
                crate::compiler_frontend::ast::templates::template_head_parser::TemplateHeadLookup { context, expression_builder, const_values, path_fork, environment: type_interner.environment() },
            )
        && output.is_text()
    {
        token_stream.set_position(token_stream.position() + 4)?;
        maybe_consume_closing_parenthesis(token_stream, consume_closing_parenthesis);
        if let Some(receiver) = fixed_char_receiver(output.result_type(), type_interner.environment()) {
            return construct_fixed_chars(
                string_table.resolve(text),
                receiver,
                template_span,
                *value_mode,
                type_interner.environment_mut_for_derived_types(),
                expression_builder,
                const_values,
            );
        }
        let value = const_values.insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Text(text)),
            template_span,
        )?;
        return Ok(expression_builder.constant(
            value,
            builtin_type_ids::STRING,
            template_span,
            *value_mode,
        )?);
    }
    // Numeric replay has already consumed the whole template when it suspends.
    if let Some(DirectiveFrame::NumericInitializer(saved, position)) =
        context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::NumericInitializer(..)))
    {
        token_stream.set_position(position)?;
        return finish_inferred_const_template(
            None,
            token_stream,
            consume_closing_parenthesis,
            DeferredExpressionServices {
                context: &saved.resume(context),
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            },
        );
    }
    // The initializer owns its numeric positions across mandatory directive waits.
    let template_context = if let Some(DirectiveFrame::InitializerTemplate(saved)) =
        context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::InitializerTemplate(_)))
    {
        saved.resume(context)
    } else {
        context.new_template_parsing_context()
    };
    let expected = receiving.expected;
    let required = context.kind.is_constant_context()
        || context.retains_required_calls() && !context.in_discarded_payload();
    let construction = if required {
        Template::new_const_required_with_type_interner(
            token_stream,
            context.scope,
            &template_context,
            type_interner,
            expression_builder,
            const_values,
            TemplatePosition::Value,
            receiving,
            string_table,
            path_fork,
        )
        // Const-required preparation proves a distinct semantic mode. This
        // expression path intentionally prepares the resulting template again
        // in `Value` mode below because runtime dependence is valid here.
    } else {
        Template::new_with_type_interner(
            token_stream,
            context.scope,
            &template_context,
            type_interner,
            expression_builder,
            const_values,
            TemplatePosition::Value,
            receiving,
            string_table,
            path_fork,
        )
        .and_then(|construction| {
            construction.into_expression(&template_context, expression_builder)
        })
    };
    let construction = match construction {
        Ok(construction) => construction,
        Err(TemplateError::DeferredConstruction(template)) => {
            let deferral = NumericDeferral {
                items: vec![ExpressionRpnItem::PendingNumericExpression {
                    expression: Box::new(DeferredExpression::Template(template)),
                    span: template_span,
                }],
                expected,
                value_mode: *value_mode,
                span: template_span,
                suffix: DeferredExpressionSuffix::None,
                complete_fragment: true,
            };
            if !template_context.is_numeric_body_root() {
                return Err(ExpressionParseError::NumericDeferral(Box::new(deferral)));
            }
            return finish_inferred_const_template(
                Some(deferral),
                token_stream,
                consume_closing_parenthesis,
                DeferredExpressionServices {
                    context: &template_context,
                    type_interner,
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                },
            );
        }
        Err(TemplateError::DirectiveOperand(mut wait))
            if template_context.is_numeric_body_root() =>
        {
            wait.frames
                .push(DirectiveFrame::InitializerTemplate(Box::new(
                    template_context.suspend(),
                )));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        Err(error) => return Err(error.into()),
    };

    let template = construction.template;
    let (template_kind, output) = {
        let store = template_context.template_ir_store.borrow();
        store
            .get_template(template.tir_reference.root)
            .map(|template_ir| (template_ir.kind.clone(), template_ir.output))
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Parsed template kind was missing from its module-local TIR store.",
                )
            })?
    };
    let result_type = output.result_type();
    // Only ordinary const-body values execute the construction against live operands.
    // A # initializer uses the same folded publication as a literal or a module constant.
    if context.in_const_initializer_body()
        && matches!(
            template_kind,
            TemplateType::String | TemplateType::StringFunction
        )
        || context.is_const_body()
            && !context.kind.is_constant_context()
            && output.constructs_collection()
    {
        maybe_consume_closing_parenthesis(token_stream, consume_closing_parenthesis);
        return retain_template_expression(
            expression_builder,
            template,
            result_type,
            *value_mode,
            context,
        );
    }

    match template_kind {
        TemplateType::StringFunction => {
            // In a constant context, return as Template rather than erroring immediately.
            // WHY: constant dependency ordering resolves referenced constants before parsing;
            // if the template is still runtime-only here, constant-header validation emits the
            // permanent "not compile-time resolvable" error.
            maybe_consume_closing_parenthesis(token_stream, consume_closing_parenthesis);
            retain_template_expression(
                expression_builder,
                template,
                result_type,
                *value_mode,
                context,
            )
        }

        TemplateType::String => {
            maybe_consume_closing_parenthesis(token_stream, consume_closing_parenthesis);

            if let Some(folded) = try_fold_template_expression(
                &template,
                template_span,
                *value_mode,
                &template_context,
                (!required).then_some(&construction.preparation),
                !required && context.has_const_functions() && !context.is_const_body(),
                expression_builder,
                const_values,
                string_table,
                type_interner.environment(),
            )
            .map_err(super::eval_expression::ExpressionTypingError::from)?
            {
                return Ok(folded);
            }
            retain_template_expression(
                expression_builder,
                template,
                result_type,
                *value_mode,
                context,
            )
        }

        // An `[if from ...]` guard is a body child, never a value: its presence belongs to the
        // receiving application, which an expression position never provides.
        TemplateType::Supplied(_) => Err(templates::presence_guard_outside_template_body(
            string_table.intern(PRESENCE_GUARD_SPELLING),
            template
                .body_only_directive_span
                .unwrap_or_else(|| template_span.into()),
        )
        .into()),

        TemplateType::SlotInsert(_) => {
            maybe_consume_closing_parenthesis(token_stream, consume_closing_parenthesis);
            retain_template_expression(
                expression_builder,
                template,
                result_type,
                *value_mode,
                context,
            )
        }

        TemplateType::SlotDefinition(_) => {
            let diagnostic = templates::invalid_template_slot(
                InvalidTemplateSlotReason::SlotDefinitionOutsideTemplateBody,
                None,
                None,
                Some(token_stream.current_span()),
            );

            Err(diagnostic.into())
        }
    }
}

/// The initializer's template scope owns the loop bindings and their numeric
/// origins. Completing in the enclosing declaration would use a different domain.
fn finish_inferred_const_template(
    deferral: Option<NumericDeferral>,
    token_stream: &mut AstCursor,
    consume_closing_parenthesis: bool,
    services: DeferredExpressionServices<'_, '_>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let scope = services.context;
    let value = DirectiveFrame::retain(complete_numeric_initializer(deferral, services), || {
        DirectiveFrame::NumericInitializer(Box::new(scope.suspend()), token_stream.position())
    })?;
    maybe_consume_closing_parenthesis(token_stream, consume_closing_parenthesis);
    Ok(value)
}

/// Both immediate values and staged site replacements use the same publication
/// rules. Refusal leaves the typed template live, including its inline boundary.
#[allow(
    clippy::too_many_arguments,
    reason = "the expression occurrence, preparation mode and fold services have separate owners"
)]
pub(crate) fn try_fold_template_expression(
    template: &Template,
    template_span: Option<SourceSpan>,
    value_mode: ValueMode,
    context: &ScopeContext,
    prepared_value: Option<&TemplatePreparation>,
    retain_for_argument_validation: bool,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    types: &TypeEnvironment,
) -> Result<Option<OwnedExpr>, ConstantFoldError> {
    let store = context.template_ir_store.borrow();
    let reference = template.tir_reference;
    let view = TirView::with_minimum_phase(
        &store,
        reference.root,
        reference.phase,
        TemplateTirPhase::Composed,
        reference.context,
    )?;
    let prepared;
    let preparation = if let Some(value) = prepared_value {
        value
    } else {
        prepared = prepare_tir_view_with_source_scope(
            &view,
            expression_builder,
            const_values,
            TemplatePreparationMode::Value,
            context,
        )?;
        &prepared
    };
    if !matches!(preparation.outcome, TemplatePreparationOutcome::Foldable)
        // A discarded call still validates its arguments. Keep the original
        // sites only until the enclosing expression has checked eligibility.
        || (retain_for_argument_validation && preparation.facts.needs_const_validation)
        || matches!(
            preparation.facts.final_value_kind,
            TemplateConstValueKind::WrapperTemplate
        )
    {
        return Ok(None);
    }

    let root = view.root_template()?;
    let output = root.output;
    let application = root.is_receiver_application;
    ast_log!("Template is foldable now. Folding...");

    let mut fold_result = {
        let mut fold_context =
            context.new_tir_fold_context(string_table, expression_builder, const_values);
        // A text root can still own an ordered site, such as a slot-loop source whose
        // elements are typed aggregates.
        fold_context.eager_ordered_types = Some(types);
        fold_prepared_template(preparation, view, &mut fold_context)?
    };
    if output.is_ordered()
        && context.kind.is_constant_context()
        && let Some(diagnostic) = fold_result.take_required_diagnostic()
    {
        return Err(diagnostic.into());
    }
    if fold_result.refusal.is_some() {
        // The value still exists at runtime: structural text anchored to a resource or
        // site root has no characters until the owning output boundary supplies them.
        return Ok(None);
    }
    let skipped = !fold_result.emission.emitted_output();
    let (value, type_id) = match fold_result.emission {
        TemplateEmission::Output(value) => (
            const_values.insert_resolved(
                builtin_type_ids::STRING,
                ConstValuePayload::String(value),
                template_span,
            )?,
            builtin_type_ids::STRING,
        ),
        TemplateEmission::NoOutput => (
            const_values.insert_resolved(
                builtin_type_ids::STRING,
                ConstValuePayload::String(ConstStringValue::Text(string_table.intern(""))),
                template_span,
            )?,
            builtin_type_ids::STRING,
        ),
        TemplateEmission::Collection {
            items: OrderedTemplateItems::Folded(items),
            collection_type,
            ..
        } => (
            publish_eager_ordered(
                const_values,
                string_table,
                ConstValueMetadata::resolved(collection_type, template_span, value_mode),
                items,
            )?,
            collection_type,
        ),
        TemplateEmission::Collection { .. } => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Live ordered members reached an AST expression fold.",
            )
            .into());
        }
    };
    let folded_expression =
        expression_builder.constant(value, type_id, template_span, value_mode)?;
    let folded_expression = expression_builder
        .with_synthetic_interface_provenance(folded_expression, fold_result.provenance)?;
    if skipped {
        drop(store);
        let mut store = context.template_ir_store.borrow_mut();
        store.record_skipped_inline_fold(folded_expression.id());
        if application {
            store.record_inline_template_root(folded_expression.id(), reference.root);
        }
    }
    Ok(Some(folded_expression))
}

pub(crate) fn retain_template_expression(
    builder: &mut AstExpressionBuilder,
    template: Template,
    type_id: TypeId,
    mode: ValueMode,
    context: &ScopeContext,
) -> Result<OwnedExpr, ExpressionParseError> {
    let root = template.tir_reference.root;
    let expression = builder.typed_template(template, type_id, mode)?;
    let (facts, retain_root) = {
        let store = context.template_ir_store.borrow();
        let facts = pending_authored_expression_failure_facts(
            builder.view_owned(expression)?,
            &store,
            &*builder,
        )?;
        let retain_root = store
            .get_template(root)
            .is_some_and(|template| template.is_receiver_application);
        (facts, retain_root)
    };
    let expression = if facts == Default::default() {
        expression
    } else {
        builder.with_failure_facts(expression, facts)?
    };
    if retain_root {
        context
            .template_ir_store
            .borrow_mut()
            .record_inline_template_root(expression.id(), root);
    }
    Ok(expression)
}

// Consume a trailing `)` when requested and one is present.
fn maybe_consume_closing_parenthesis(token_stream: &mut AstCursor, should_consume: bool) {
    if should_consume && token_stream.current_tag() == TokenTag::CLOSE_PARENTHESIS {
        token_stream.advance();
    }
}
