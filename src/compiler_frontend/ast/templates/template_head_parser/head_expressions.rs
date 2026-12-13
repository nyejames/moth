//! Head expression insertion helpers.
//!
//! WHAT:
//! - Normalizes values inserted from template heads into parser TIR.
//! - Handles template-valued expressions, non-template expressions, and compile-time
//!   path resolution.
//!
//! WHY:
//! - Head parsing needs one place for const-context checks so the orchestration
//!   loop remains readable and consistent.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::required_calls::has_deferred_required_call;
use crate::compiler_frontend::ast::const_values::resolver::classify_template_from_effective_tir;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::const_values::store::{ConstStringValue, ConstValuePayload};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExpressionOperationView, ExpressionView, OwnedExpr,
};
use crate::compiler_frontend::ast::file_value_resolution::resolve_file_value;
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeDeclarationRef;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template::Template;
use crate::compiler_frontend::ast::templates::template::{TemplateSegmentOrigin, TemplateType};
use crate::compiler_frontend::ast::templates::template_renderability::is_template_renderable_type;
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionOutput, ContributionPosition, TemplateConstructionContext,
    collect_tir_slot_layout_with_context, spread_operand_error,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    templates, types_borrows_targets,
};
use crate::compiler_frontend::compiler_messages::{
    InvalidTemplateStructureReason, OrderedConstructionRestriction, TypeMismatchContext,
    ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::folded_value::{
    PublicConstTemplate, PublicConstTemplateKind, PublicConstTemplatePiece,
};
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::value_mode::ValueMode;

pub(super) struct TemplateHeadExpressionContext<'a> {
    pub(super) context: &'a ScopeContext,
    pub(super) type_environment: &'a mut TypeEnvironment,
    pub(super) expression_builder: &'a AstExpressionBuilder,
    pub(super) const_values: &'a ConstValueStore,
    pub(super) construction_context: &'a mut TemplateConstructionContext,
    pub(super) path_fork: &'a PathInternerFork,
    /// Value mode the head intake parsed this expression with.
    ///
    /// WHY: a retained numeric intake resumes the ordinary typed expression intake with the
    ///      same access classification the head used, so the metadata must travel with it.
    pub(super) value_mode: ValueMode,
}

/// Typed result shared by head-expression insertion helpers.
type HeadExpressionResult<T> = Result<T, TemplateError>;

fn is_unresolved_constant_placeholder_reference(
    expression: ExpressionView<'_>,
    context: &ScopeContext,
    path_fork: &PathInternerFork,
) -> bool {
    let ExpressionOperationView::Reference(path) = expression.operation() else {
        return false;
    };

    path_fork
        .component(path)
        .and_then(|name| context.get_reference(&name))
        .is_some_and(|reference| match reference {
            ScopeDeclarationRef::Local { declaration, .. } => {
                context.is_unresolved_constant_placeholder(&declaration)
            }
            ScopeDeclarationRef::Shared(declaration) => {
                context.is_unresolved_constant_placeholder(declaration)
            }
            ScopeDeclarationRef::PendingNumeric { .. } => false,
        })
}

fn validate_template_head_value_type(
    type_id: TypeId,
    span: Option<SourceSpan>,
    type_environment: &TypeEnvironment,
    body_interpolation: bool,
) -> HeadExpressionResult<()> {
    let builtins = type_environment.builtins();
    if type_id == builtins.char
        || type_id == builtins.string
        || body_interpolation
            && (is_template_renderable_type(type_id, type_environment)
                || type_environment.collection_element_type(type_id) == Some(builtins.char))
    {
        return Ok(());
    }

    Err(with_source_span(
        templates::invalid_template_structure(
            InvalidTemplateStructureReason::UnsupportedTypeInTemplateHead { type_id },
            span,
        ),
        span,
    )
    .into())
}

fn with_source_span(mut diagnostic: DiagnosticDraft, span: Option<SourceSpan>) -> DiagnosticDraft {
    if diagnostic.primary_span().is_none() {
        diagnostic.set_primary_span(span);
    }
    diagnostic
}

/// Routes Text templates and slot helpers through composition. Returns `false` for an ordered
/// value, which the caller must validate and record as an ordinary head operand.
pub(super) fn try_handle_template_value_in_template_head(
    value: &Template,
    context: &ScopeContext,
    construction_context: &mut TemplateConstructionContext,
    authored_name: Option<StringId>,
    span: Option<SourceSpan>,
    mut known_receiver: Option<bool>,
) -> HeadExpressionResult<bool> {
    let (template_kind, output) = {
        let store = context.template_ir_store.borrow();
        store
            .get_template(value.tir_reference.root)
            .map(|template_ir| (template_ir.kind.clone(), template_ir.output))
            .ok_or_else(|| {
                TemplateError::from(
                    crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Template head value was missing from the module TIR store.",
                    ),
                )
            })?
    };

    if context.kind.is_constant_context() && matches!(&template_kind, TemplateType::StringFunction)
    {
        return Err(with_source_span(
            templates::invalid_template_structure(
                InvalidTemplateStructureReason::RuntimeTemplateInConst,
                span,
            ),
            span,
        )
        .into());
    }

    if matches!(&template_kind, TemplateType::SlotDefinition(_)) {
        return Err(with_source_span(
            templates::invalid_template_structure(InvalidTemplateStructureReason::SlotInHead, span),
            span,
        )
        .into());
    }

    let ordered = construction_context.is_ordered();
    if output.is_ordered() && !matches!(template_kind, TemplateType::SlotInsert(_)) {
        return Ok(false);
    }
    if (ordered || !construction_context.output_is_committed())
        && !matches!(template_kind, TemplateType::SlotInsert(_))
    {
        if known_receiver.is_none() {
            let reference = value.tir_reference;
            let store = context.template_ir_store.borrow();
            let layout =
                crate::compiler_frontend::ast::templates::tir::collect_tir_slot_layout_with_context(
                    &store,
                    reference.root,
                    reference.context,
                )?;
            known_receiver = Some(layout.schema.has_any_slots());
        }
        if known_receiver == Some(false) {
            // A slotless template stores one value in an ordinary head.
            return Ok(false);
        }
        if ordered {
            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::OrderedConstruction {
                    restriction: OrderedConstructionRestriction::Wrapper,
                },
                span,
            )
            .into());
        }
    }

    let child_reference = &value.tir_reference;
    // `$in name: ...` helpers are slot contributions, not ordinary child
    // template output. Recording them as `InsertContribution` nodes lets
    // TIR-native slot routing bucket them by the helper's target slot key
    // rather than treating them as loose fill content.
    if matches!(&template_kind, TemplateType::SlotInsert(_)) {
        construction_context.record_insert_contribution(
            child_reference.root,
            authored_name,
            TemplateSegmentOrigin::Head,
            span,
        );
    } else {
        construction_context.record_child_template(
            child_reference,
            TemplateSegmentOrigin::Head,
            span,
            known_receiver,
        )?;
    }

    Ok(true)
}

/// Pushes one parsed head expression, retaining a numeric deferral in TIR.
///
/// WHAT: a completed expression takes the ordinary head path; an owner-marked numeric deferral
///       records a payload-free TIR position plus one retained intake under the owning body
///       domain, so body-root completion installs the completed value there.
/// WHY: the head is a formatting consumer, so it must not select a pending value's type. The
///      deferral is the producer's actual retained result, and only the position (routing) and
///      the intake metadata stay behind until completion.
pub(super) fn push_parsed_template_head_expression(
    result: Result<OwnedExpr, ExpressionParseError>,
    target: TemplateHeadExpressionContext<'_>,
    spread_span: Option<SourceSpan>,
    span: Option<SourceSpan>,
    string_table: &StringTable,
) -> HeadExpressionResult<()> {
    match result {
        Ok(expression) => {
            push_template_head_expression(expression, target, spread_span, span, string_table)
        }
        Err(error) => retain_template_head_numeric_deferral(error, target, spread_span, span),
    }
}

/// Retains one numeric deferral raised by a template head expression position.
///
/// WHAT: consumes the retained fragment from the expression producer and records it against a
///       payload-free head position.
/// WHY: the head states no numeric expectation and offers no cast channel, so it never fabricates
///      a typed payload: the fragment waits in the store's intake table until body completion
///      selects the binding's single static type.
fn retain_template_head_numeric_deferral(
    error: ExpressionParseError,
    target: TemplateHeadExpressionContext<'_>,
    spread_span: Option<SourceSpan>,
    span: Option<SourceSpan>,
) -> HeadExpressionResult<()> {
    let deferral = error.take_numeric_deferral("a template head expression")?;
    let routed_to_text_slot = spread_span.is_none()
        && !target.construction_context.is_ordered()
        && target.construction_context.head_routes_to_text_slot();

    let position = if spread_span.is_some() {
        ContributionPosition::Spread
    } else {
        ContributionPosition::Head
    };
    let authored_span = spread_span.or(span).or(deferral.span);
    let evidence = if target.construction_context.output().is_none() {
        let evidence = super::super::template_body_parser::retain_contribution_evidence(
            target.context,
            target.type_environment,
            target.expression_builder,
            &deferral.items,
            position,
        )?;
        if let Some(spread) = spread_span {
            let exact_type = evidence.known_result_type();
            target
                .construction_context
                .note_spread(spread, exact_type, target.type_environment);
        }
        Some(evidence)
    } else {
        None
    };
    let node = target
        .construction_context
        .record_numeric_expression_intake(
            target.context.numeric_domain_id(),
            crate::compiler_frontend::ast::numeric_construction::DeferredNumericExpression {
                items: deferral.items,
                expected: deferral.expected,
                value_mode: target.value_mode,
                suffix: deferral.suffix,
                span: authored_span,
            },
            TemplateSegmentOrigin::Head,
            spread_span,
            routed_to_text_slot,
        )?;
    if let Some(evidence) = evidence {
        target
            .construction_context
            .record_contribution(node, position, authored_span, evidence);
    }

    Ok(())
}

/// Pushes a non-template expression into the head content after validation.
pub(super) fn push_template_head_expression(
    expression: OwnedExpr,
    target: TemplateHeadExpressionContext<'_>,
    spread_span: Option<SourceSpan>,
    span: Option<SourceSpan>,
    string_table: &StringTable,
) -> HeadExpressionResult<()> {
    let expression = target.expression_builder.view_owned(expression)?;
    if spread_span.is_none()
        && let ExpressionOperationView::Template(template_value) = expression.operation()
        && try_handle_template_value_in_template_head(
            template_value,
            target.context,
            target.construction_context,
            None,
            span,
            None,
        )?
    {
        return Ok(());
    }

    let unresolved_constant =
        is_unresolved_constant_placeholder_reference(expression, target.context, target.path_fork);

    let source_kind = expression.const_value_kind_with_template_classifier(
        target.const_values,
        &mut |template| {
            classify_template_from_effective_tir(
                template,
                &target.context.template_ir_store,
                target.expression_builder,
                target.const_values,
                Some(target.context.external_package_registry.as_ref()),
            )
        },
    )?;
    if let Some(spread) = spread_span
        && spread_source_needs_application(expression, &target)?
    {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::SpreadRequiresCompletedValue,
            expression.span().or(Some(spread)),
        )
        .into());
    }

    let output = target.construction_context.output();
    let waiting_for_spread = target.construction_context.waiting_for_head_spread;
    let witness = target.construction_context.first_spread_witness;
    // The first spread may give earlier operands an Ordered receiver. Until then, keep them
    // available for type checking instead of validating or lowering them as Text.
    let ordinary_text_item =
        spread_span.is_none() && output == Some(ConstructionOutput::Text) && !waiting_for_spread;
    let role = if spread_span.is_some()
        && let Some(output) = output
    {
        validate_head_spread(
            expression.require_single(ValueReceiverContext::TemplateInterpolation)?,
            output,
            target.type_environment,
            target.context,
            spread_span,
            witness,
        )?
    } else if let Some(output @ ConstructionOutput::Ordered { .. }) = output {
        Some(validate_ordered_head_item(
            expression,
            output,
            target.type_environment,
            target.context,
            span,
            witness,
        )?)
    } else {
        None
    };
    if ordinary_text_item && !unresolved_constant {
        let type_id = expression.require_single(ValueReceiverContext::TemplateInterpolation)?;
        let body_interpolation = target.construction_context.text_body_interpolation;
        let unformatted_scalar = !body_interpolation
            && ![
                target.type_environment.builtins().char,
                target.type_environment.builtins().string,
            ]
            .contains(&type_id)
            && is_template_renderable_type(type_id, target.type_environment);
        let fixed_character_buffer = !body_interpolation
            && target
                .type_environment
                .collection_shape(type_id)
                .is_some_and(|shape| {
                    shape.fixed_capacity.is_some()
                        && shape.element_type == target.type_environment.builtins().char
                });
        let routed_to_text_slot = (unformatted_scalar || fixed_character_buffer)
            && witness.is_none()
            && target.construction_context.head_routes_to_text_slot();
        if witness.is_none() && unformatted_scalar && !routed_to_text_slot {
            // Close the structural head before rejecting a scalar. Empty-body repairs can route
            // this value into the surrounding body, and malformed delimiters own their errors.
            target
                .construction_context
                .unrouted_head_scalar
                .get_or_insert((type_id, span));
        } else {
            validate_inferred_text_head_item(
                type_id,
                span,
                target.type_environment,
                witness,
                body_interpolation || routed_to_text_slot,
            )?;
        }
    }

    if target.context.kind.is_constant_context()
        && !source_kind.is_compile_time_value()
        && !has_deferred_required_call(expression.id(), target.expression_builder, target.context)?
        && !unresolved_constant
    {
        return Err(with_source_span(
            templates::invalid_template_structure(
                InvalidTemplateStructureReason::RuntimeValueInConstTemplateHead,
                span,
            ),
            span,
        )
        .into());
    }

    // Text nodes carry no provenance, so a constant reference that already folded to a
    // `StringSlice` must stay a dynamic expression when it bears provenance. The dynamic
    // fold path merges the selected payload's provenance into the template output, while
    // ordinary provenance-free literals keep the text fast path.
    let plain_text = match expression.operation() {
        ExpressionOperationView::Constant(value)
            if ordinary_text_item
                && expression
                    .occurrence_facts()
                    .is_none_or(|facts| facts.provenance.is_empty()) =>
        {
            match target.const_values.payload(value).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "template expression references an absent constant value",
                )
            })? {
                ConstValuePayload::String(ConstStringValue::Text(text)) => Some(*text),
                _ => None,
            }
        }
        _ => None,
    };
    if let Some(text) = plain_text {
        let byte_len = string_table.resolve(text).len();
        target
            .construction_context
            .record_head_text(text, byte_len, span);
    } else {
        let authored_span = spread_span.or(span);
        let node = target.construction_context.record_dynamic_expression(
            expression.id(),
            TemplateSegmentOrigin::Head,
            role,
            authored_span,
            spread_span.is_some(),
        );
        if output.is_none() && !unresolved_constant {
            let type_id = expression.require_single(ValueReceiverContext::TemplateInterpolation)?;
            if let Some(spread) = spread_span {
                target.construction_context.note_spread(
                    spread,
                    Some(type_id),
                    target.type_environment,
                );
            }
            target.construction_context.record_contribution(
                node,
                if spread_span.is_some() {
                    ContributionPosition::Spread
                } else {
                    ContributionPosition::Head
                },
                authored_span,
                crate::compiler_frontend::ast::templates::tir::ContributionEvidence::Ready(type_id),
            );
        }
    }

    Ok(())
}

pub(crate) fn validate_ordered_head_item(
    expression: ExpressionView<'_>,
    output: ConstructionOutput,
    environment: &TypeEnvironment,
    context: &ScopeContext,
    span: Option<SourceSpan>,
    witness: Option<SourceSpan>,
) -> HeadExpressionResult<OrderedContributionRole> {
    let type_id = expression.require_single(ValueReceiverContext::TemplateInterpolation)?;
    output
        .contribution_role(
            type_id,
            ContributionPosition::Head,
            environment,
            context,
            span,
        )
        .map_err(|error| with_spread_witness(error, witness))
}

pub(crate) fn validate_inferred_text_head_item(
    type_id: TypeId,
    span: Option<SourceSpan>,
    environment: &TypeEnvironment,
    witness: Option<SourceSpan>,
    body_interpolation: bool,
) -> HeadExpressionResult<()> {
    if witness.is_some()
        && ![environment.builtins().char, environment.builtins().string].contains(&type_id)
    {
        return Err(spread_witness_mismatch(
            environment.builtins().char,
            type_id,
            span,
            witness,
        ));
    }
    validate_template_head_value_type(type_id, span, environment, body_interpolation)
}

pub(crate) fn validate_head_spread(
    type_id: TypeId,
    output: ConstructionOutput,
    environment: &TypeEnvironment,
    context: &ScopeContext,
    span: Option<SourceSpan>,
    witness: Option<SourceSpan>,
) -> HeadExpressionResult<Option<OrderedContributionRole>> {
    match output {
        ConstructionOutput::Ordered { .. } => output
            .contribution_role(
                type_id,
                ContributionPosition::Spread,
                environment,
                context,
                span,
            )
            .map(Some)
            .map_err(|error| with_spread_witness(error, witness)),
        ConstructionOutput::Text
            if environment.collection_element_type(type_id)
                == Some(environment.builtins().char) =>
        {
            Ok(None)
        }
        ConstructionOutput::Text => {
            if environment.collection_element_type(type_id).is_some() && witness.is_some() {
                return Err(spread_witness_mismatch(
                    environment.builtins().string,
                    type_id,
                    span,
                    witness,
                ));
            }
            Err(spread_operand_error(
                type_id,
                !environment.is_option(type_id),
                span,
            ))
        }
    }
}

/// Application closes the exact source's callable slots, even when it keeps
/// structural output that cannot be flattened into an immediate String.
fn spread_source_needs_application(
    mut expression: ExpressionView<'_>,
    target: &TemplateHeadExpressionContext<'_>,
) -> HeadExpressionResult<bool> {
    let constant = loop {
        match expression.operation() {
            ExpressionOperationView::Template(template) => {
                return Ok(authored_template_needs_application(
                    target.context,
                    template,
                )?);
            }
            ExpressionOperationView::Constant(value) => break Some(value),
            ExpressionOperationView::Reference(path) => {
                break target.context.explicit_constant_value(
                    &path,
                    target.path_fork,
                    target.const_values,
                );
            }
            ExpressionOperationView::Coerce { value, .. } => expression = value,
            _ => return Ok(false),
        }
    };
    Ok(matches!(
        constant.and_then(|value| target.const_values.payload(value)),
        Some(ConstValuePayload::Template { template, .. }) if public_template_needs_application(template)
    ))
}

pub(super) fn authored_template_needs_application(
    context: &ScopeContext,
    template: &Template,
) -> Result<bool, InfrastructureFailure> {
    let reference = template.tir_reference;
    let store = context.template_ir_store.borrow();
    let layout = collect_tir_slot_layout_with_context(&store, reference.root, reference.context)?;
    Ok(layout.schema.has_any_slots()
        || store
            .get_template(reference.root)
            .is_some_and(|root| matches!(root.kind, TemplateType::SlotInsert(_))))
}

pub(super) fn public_template_needs_application(template: &PublicConstTemplate) -> bool {
    matches!(template.kind, PublicConstTemplateKind::SlotInsert(_))
        || template.pieces.iter().any(|piece| {
            matches!(
                piece,
                PublicConstTemplatePiece::Slot(_) | PublicConstTemplatePiece::SuppliedGuard { .. }
            )
        })
        || template
            .conditional_child_wrappers
            .iter()
            .any(public_template_needs_application)
}

fn spread_witness_mismatch(
    expected: TypeId,
    found: TypeId,
    span: Option<SourceSpan>,
    witness: Option<SourceSpan>,
) -> TemplateError {
    with_spread_witness(
        types_borrows_targets::type_mismatch(
            expected,
            found,
            TypeMismatchContext::CollectionElement,
            span,
        )
        .into(),
        witness,
    )
}

pub(crate) fn with_spread_witness(
    error: TemplateError,
    witness: Option<SourceSpan>,
) -> TemplateError {
    match (error, witness) {
        (TemplateError::Diagnostic(diagnostic), Some(witness)) => {
            TemplateError::Diagnostic(diagnostic.with_label(Some(witness), None))
        }
        (error, _) => error,
    }
}

/// Resolves a compile-time file value in template-head context and records its expression.
///
/// Stage 0 owns physical resolution for every authored path occurrence. Reusing the ordinary
/// file-value resolver keeps resource and site-root values structural while preserving the shared
/// extensionless and source-kind diagnostics.
#[allow(
    clippy::too_many_arguments,
    reason = "the path syntax and construction context are extra inputs beside the parser borrows"
)]
pub(super) fn push_template_head_path_expression(
    path_syntax: PathSyntaxId,
    token_stream: &AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    construction_context: &mut TemplateConstructionContext,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> HeadExpressionResult<()> {
    let value_mode = ValueMode::ImmutableOwned;
    let source_span = Some(token_stream.current_span());
    let expression = resolve_file_value(
        path_syntax,
        token_stream,
        context,
        expression_builder,
        const_values,
        &value_mode,
        string_table,
        path_fork,
    )
    .map_err(|error| with_source_span_error(source_span, TemplateError::from(error)))?;

    push_template_head_expression(
        expression,
        TemplateHeadExpressionContext {
            context,
            type_environment: type_interner.environment_mut_for_derived_types(),
            expression_builder,
            const_values,
            construction_context,
            path_fork: &*path_fork,
            value_mode,
        },
        None,
        source_span,
        string_table,
    )
}

fn with_source_span_error(source_span: Option<SourceSpan>, error: TemplateError) -> TemplateError {
    error.map_diagnostic(|mut diagnostic| {
        if diagnostic.primary_span().is_none() {
            diagnostic.set_primary_span(source_span);
        }
        diagnostic
    })
}
