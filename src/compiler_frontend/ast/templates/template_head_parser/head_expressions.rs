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
use crate::compiler_frontend::ast::const_values::binding::resolve_const_expression_content;
use crate::compiler_frontend::ast::const_values::required_calls::has_deferred_required_call;
use crate::compiler_frontend::ast::const_values::resolver::classify_template_from_effective_tir;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::const_values::store::{ConstStringValue, ConstValuePayload};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_rpn::single_operand;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExpressionOperationView, ExpressionView, OwnedExpr,
};
use crate::compiler_frontend::ast::field_access::{RetainedOperandResult, retained_operand_result};
use crate::compiler_frontend::ast::file_value_resolution::resolve_file_value;
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeDeclarationRef;
use crate::compiler_frontend::ast::numeric_construction::DeferredExpressionServices;
use crate::compiler_frontend::ast::numeric_known_shape::KnownShape;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template::Template;
use crate::compiler_frontend::ast::templates::template::{TemplateSegmentOrigin, TemplateType};
use crate::compiler_frontend::ast::templates::template_renderability::validate_text_body_value;
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionOutput, ContributionEvidence, ContributionPosition, HeadReceiver, MemberEvidence,
    SiteLabel, SlotContributionPart, TemplateConstructionContext, TemplateIrNodeId, TemplateSite,
    TirSlotSchema, collect_tir_slot_schema, open_receiver_schema, spread_operand_error,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    templates, types_borrows_targets,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    InvalidTemplateSlotReason, InvalidTemplateStructureReason, OrderedConstructionRestriction,
    TypeMismatchContext, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::source::{SourceSpan, SourceSpanCover};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::value_mode::ValueMode;
use std::rc::Rc;

pub(super) struct TemplateHeadExpressionContext<'a> {
    pub(super) context: &'a ScopeContext,
    pub(super) type_environment: &'a mut TypeEnvironment,
    pub(super) expression_builder: &'a mut AstExpressionBuilder,
    pub(super) const_values: &'a ConstValueStore,
    pub(super) construction_context: &'a mut TemplateConstructionContext,
    pub(super) path_fork: &'a PathInternerFork,
    /// Value mode the head intake parsed this expression with.
    ///
    /// WHY: a retained numeric intake resumes the ordinary typed expression intake with the
    ///      same access classification the head used, so the metadata must travel with it.
    pub(super) value_mode: ValueMode,
}

impl TemplateHeadExpressionContext<'_> {
    // A formatter can run before call completion. Read only an existing character
    // collection result, never resolve a numeric origin from the text receiver.
    fn is_text_splice(&self, result: RetainedOperandResult) -> bool {
        let ty = match result {
            RetainedOperandResult::Type(ty) => ty,
            RetainedOperandResult::Shape(shape) => {
                let state = self.context.numeric_state();
                match state.shape(shape) {
                    KnownShape::Concrete { type_id, .. } => type_id,
                    KnownShape::Collection { element, .. } => {
                        return matches!(state.shape(element), KnownShape::Concrete { type_id, .. }
                            if type_id == self.type_environment.builtins().char);
                    }
                    _ => return false,
                }
            }
        };
        self.type_environment.collection_element_type(ty)
            == Some(self.type_environment.builtins().char)
    }
}

/// Typed result shared by head-expression insertion helpers.
type HeadExpressionResult<T> = Result<T, TemplateError>;

pub(super) fn validate_constant_head_value(
    expression: ExpressionView<'_>,
    span: Option<SourceSpan>,
    context: &ScopeContext,
    expression_builder: &AstExpressionBuilder,
    const_values: &ConstValueStore,
) -> HeadExpressionResult<()> {
    if !context.kind.is_constant_context() {
        return Ok(());
    }
    let source_kind =
        expression.const_value_kind_with_template_classifier(const_values, &mut |template| {
            classify_template_from_effective_tir(
                template,
                &context.template_ir_store,
                expression_builder,
                const_values,
                Some(context.external_package_registry.as_ref()),
            )
        })?;
    if !source_kind.is_compile_time_value()
        && !has_deferred_required_call(expression.id(), expression_builder, context)?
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
    Ok(())
}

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

fn with_source_span(mut diagnostic: DiagnosticDraft, span: Option<SourceSpan>) -> DiagnosticDraft {
    if diagnostic.primary_span().is_none() {
        diagnostic.set_primary_span(span);
    }
    diagnostic
}

/// Records an effective open wrapper or insert. Completed templates are ordinary values.
pub(super) fn try_handle_template_value_in_template_head(
    value: &Template,
    context: &ScopeContext,
    construction_context: &mut TemplateConstructionContext,
    authored_name: Option<StringId>,
    site: SourceSpanCover,
    retained_schema: Option<Rc<TirSlotSchema>>,
) -> HeadExpressionResult<bool> {
    let span = site.anchor;
    let (template_kind, output, declaration, has_insert_contributions) = {
        let store = context.template_ir_store.borrow();
        store
            .get_template(value.tir_reference.root)
            .map(|template_ir| {
                (
                    template_ir.kind.clone(),
                    template_ir.output,
                    template_ir.declaration_site.unwrap_or(TemplateSite {
                        span: template_ir.span,
                        owner: None,
                    }),
                    template_ir.summary.insert_contribution_count != 0,
                )
            })
            .ok_or_else(|| {
                TemplateError::from(
                    crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Template head value was missing from the module TIR store.",
                    ),
                )
            })?
    };

    if has_insert_contributions
        && (construction_context.head_receiver.is_some()
            || construction_context.is_slot_insert_head
                && (construction_context.slot_intake().is_some()
                    || construction_context.is_ordered()))
        && construction_context
            .record_insert_carrier(value.tir_reference.root, TemplateSegmentOrigin::Head)?
    {
        construction_context.has_head_insert = true;
        return Ok(true);
    }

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

    if matches!(template_kind, TemplateType::SlotInsert(_)) {
        construction_context.has_head_insert = true;
        construction_context.record_insert_contribution(
            value.tir_reference.root,
            authored_name,
            TemplateSegmentOrigin::Head,
            span,
        )?;
        return Ok(true);
    }

    let schema = match retained_schema {
        Some(schema) => Some(schema),
        None => open_receiver_schema(&context.template_ir_store.borrow(), value.tir_reference)?,
    };
    let Some(schema) = schema else {
        return Ok(false);
    };
    install_receiver(
        construction_context,
        output,
        context.template_site_owners.resolve(declaration),
        site,
        schema,
        |construction| {
            construction.record_child_template(
                &value.tir_reference,
                TemplateSegmentOrigin::Head,
                span,
                false,
            )
        },
    )?;
    Ok(true)
}

fn check_receiver_site(
    construction_context: &TemplateConstructionContext,
    site: SourceSpanCover,
) -> HeadExpressionResult<()> {
    if construction_context.single_expression_child {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::OpenHeadWrapperNotApplied,
            site.anchor,
        )
        .into());
    }
    if let Some(first) = construction_context.receiver_site() {
        return Err(HeadReceiver::second_receiver_error(first, site));
    }
    Ok(())
}

pub(in crate::compiler_frontend::ast::templates) fn install_receiver(
    construction_context: &mut TemplateConstructionContext,
    output: ConstructionOutput,
    declaration: SiteLabel,
    site: SourceSpanCover,
    schema: impl Into<Rc<TirSlotSchema>>,
    record: impl FnOnce(&mut TemplateConstructionContext) -> HeadExpressionResult<TemplateIrNodeId>,
) -> HeadExpressionResult<()> {
    let span = site.anchor;
    check_receiver_site(construction_context, site)?;
    if construction_context.is_ordered() && !output.is_ordered() {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::OrderedConstruction {
                restriction: OrderedConstructionRestriction::Wrapper,
            },
            span,
        )
        .into());
    }
    if let Some(caller) = construction_context.output()
        && match (caller, output) {
            (
                ConstructionOutput::Ordered {
                    element_type: expected,
                    ..
                },
                ConstructionOutput::Ordered {
                    element_type: actual,
                    ..
                },
            ) => expected != actual,
            _ => caller.is_text() != output.is_text(),
        }
    {
        let draft = templates::invalid_template_slot_with_types(
            InvalidTemplateSlotReason::ReceiverOutputMismatch,
            None,
            None,
            Some(caller.result_type()),
            Some(output.result_type()),
            span,
        )
        .with_local_primary_span_end(site.end);
        return Err(declaration
            .apply(draft, LabelDraftMessage::PreviousDeclaration)
            .into());
    }
    let node = record(construction_context)?;
    construction_context.head_receiver = Some(HeadReceiver::new(node, schema, site));
    if !construction_context.output_is_committed() {
        construction_context.set_output(output);
    }
    Ok(())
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
    site: SourceSpanCover,
    string_table: &StringTable,
) -> HeadExpressionResult<()> {
    match result {
        Ok(expression) => {
            push_template_head_expression(expression, target, spread_span, site, string_table)
        }
        Err(error) => retain_template_head_numeric_deferral(error, target, spread_span, site),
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
    site: SourceSpanCover,
) -> HeadExpressionResult<()> {
    let span = site.anchor;
    let deferral = error.take_numeric_deferral("a template head expression")?;
    if let Some(child) =
        super::super::create_template_node::take_structural_operand(&deferral.items)
    {
        let head = target.construction_context;
        let at = deferral.span.or(span);
        if child.is_insert() {
            head.retain_child(child, at, true, TemplateSegmentOrigin::Head);
            return Ok(());
        }
        let output = child.output()?;
        if let Some(schema) = child.intake_schema()? {
            return install_receiver(head, output, SiteLabel::local(at), site, schema, |head| {
                Ok(head.retain_child(child, at, false, TemplateSegmentOrigin::Head))
            });
        }
        let routed = head.slot_intake().is_some();
        let node = head.retain_child(child, at, false, TemplateSegmentOrigin::Head);
        if !routed {
            head.record_contribution(
                node,
                ContributionPosition::Head,
                at,
                ContributionEvidence::Ready(output.result_type()),
            );
        }
        return Ok(());
    }
    let pending = if let Some(template) =
        super::super::create_template_node::deferred_operand(&deferral.items)
        && matches!(
            deferral.suffix,
            crate::compiler_frontend::ast::numeric_construction::DeferredExpressionSuffix::None
        )
        && let Some(schema) = template.receiver_schema()?
    {
        if let Some(spread) = spread_span {
            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::SpreadRequiresCompletedValue,
                deferral.span.or(Some(spread)),
            )
            .into());
        }
        check_receiver_site(target.construction_context, site)?;
        Some((template.shape, schema))
    } else {
        None
    };
    let routed_argument = spread_span
        .is_none()
        .then(|| {
            target
                .construction_context
                .slot_argument(SlotContributionPart::Separate)
        })
        .flatten();

    let position = if spread_span.is_some() {
        ContributionPosition::Spread
    } else {
        ContributionPosition::Head
    };
    let authored_span = spread_span.or(span).or(deferral.span);
    let evidence = if let Some((element_shape, _)) = &pending {
        Some(ContributionEvidence::Retained {
            element_shape: *element_shape,
            exact_type: None,
            weak: None,
            needs_replay: true,
        })
    } else if target.construction_context.retains_contributions() {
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
    let head_text = spread_span.is_none()
        && target.construction_context.text_body_interpolation
        && target
            .construction_context
            .output()
            .is_some_and(ConstructionOutput::is_text)
        && single_operand(&deferral.items)
            .and_then(|item| {
                retained_operand_result(
                    item,
                    target.context,
                    target.type_environment,
                    false,
                    target.expression_builder,
                )
            })
            .is_some_and(|result| target.is_text_splice(result));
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
            routed_argument,
        )?;
    if head_text {
        target.construction_context.mark_head_text_operand(node)?;
    }
    if let Some((shape, schema)) = pending {
        let head = &mut *target.construction_context;
        head.head_receiver = Some(HeadReceiver::pending(
            node,
            schema,
            shape,
            head.contributions.len(),
            site,
        ));
    }
    if let Some(evidence) = evidence {
        target
            .construction_context
            .record_contribution(node, position, authored_span, evidence);
    }

    Ok(())
}

/// Completes a stored `[in key, value]` operand at its definition.
///
/// WHAT: folds the operand to one constant of its own type and records only that constant.
/// WHY: each later use, local or imported, replays the checked value. No receiver exists yet
///      to give the operand another type.
pub(super) fn record_stored_insert_operand(
    expression: OwnedExpr,
    construction_context: &mut TemplateConstructionContext,
    services: DeferredExpressionServices<'_, '_>,
    site: SourceSpanCover,
) -> HeadExpressionResult<()> {
    let DeferredExpressionServices {
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        ..
    } = services;
    let expression = expression.id();
    let type_id = expression_builder
        .view(expression)?
        .require_single(ValueReceiverContext::TemplateInterpolation)?;
    // An annotated insert declares its operand's type, as it does for a body.
    let role = match construction_context.output() {
        Some(output) if output.is_ordered() => Some(output.contribution_role(
            type_id,
            MemberEvidence::Value,
            ContributionPosition::Body,
            type_interner.environment(),
            context,
            site.anchor,
        )?),
        Some(_) => {
            validate_text_body_value(type_id, site.anchor, type_interner.environment())?;
            None
        }
        None => None,
    };
    validate_constant_head_value(
        expression_builder.view(expression)?,
        site.anchor,
        context,
        expression_builder,
        const_values,
    )?;
    let value = resolve_const_expression_content(
        expression,
        expression_builder,
        const_values,
        type_interner.environment(),
        context,
        string_table,
    )?;
    if let Some(reason) = const_values.stored_template_escape(value, true) {
        return Err(templates::invalid_template_structure(reason, site.anchor)
            .with_local_primary_span_end(site.end)
            .into());
    }
    let value =
        const_values.with_occurrence_provenance(expression_builder.view(expression)?, value)?;
    let operand =
        expression_builder.constant(value, type_id, site.anchor, ValueMode::ImmutableOwned)?;
    construction_context.record_dynamic_expression(
        operand.id(),
        TemplateSegmentOrigin::Head,
        role,
        site.anchor,
        false,
    );
    Ok(())
}

/// Pushes a non-template expression into the head content after validation.
pub(super) fn push_template_head_expression(
    expression: OwnedExpr,
    target: TemplateHeadExpressionContext<'_>,
    spread_span: Option<SourceSpan>,
    site: SourceSpanCover,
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
            site,
            None,
        )?
    {
        return Ok(());
    }
    let span = site.anchor;

    let unresolved_constant =
        is_unresolved_constant_placeholder_reference(expression, target.context, target.path_fork);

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
    let witness = target.construction_context.first_spread_witness;
    let routed_argument = target.construction_context.slot_intake().is_some();
    let text_body_value = target.construction_context.text_body_interpolation
        || target.construction_context.head_routes_to_text_slot();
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
    } else if let Some(output @ ConstructionOutput::Ordered { .. }) = output
        && !routed_argument
    {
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
    // The one expression of a direct body child contributes its present payload to text.
    let present_payload = match (
        target.construction_context.interpolation_binding,
        output.filter(|output| output.is_text()),
        expression.success_types(),
    ) {
        (Some(_), Some(output), [type_id]) => {
            output.present_payload(*type_id, target.type_environment)
        }
        _ => None,
    };
    if spread_span.is_none()
        && output.is_some_and(ConstructionOutput::is_text)
        && !routed_argument
        && !unresolved_constant
    {
        let type_id = present_payload.map_or_else(
            || expression.require_single(ValueReceiverContext::TemplateInterpolation),
            Ok,
        )?;
        if text_body_value {
            validate_text_body_value(type_id, span, target.type_environment)?;
        } else if type_id != target.type_environment.builtins().char {
            if witness.is_some() {
                validate_text_head_element(type_id, span, target.type_environment, witness)?;
            }
            // Diagnose malformed or redundant colons before reporting a value type error.
            target
                .construction_context
                .unrouted_head_scalar
                .get_or_insert((type_id, span));
        }
    }

    if !unresolved_constant {
        validate_constant_head_value(
            expression,
            span,
            target.context,
            target.expression_builder,
            target.const_values,
        )?;
    }

    // A value slot keeps its operand as a value, even when the caller builds text.
    let ordered_argument = target
        .construction_context
        .slot_argument(SlotContributionPart::Separate)
        .is_some_and(|argument| argument.output().is_ordered());
    let head_text = spread_span.is_none()
        && text_body_value
        && !ordered_argument
        && output.is_some_and(ConstructionOutput::is_text)
        && matches!(expression.success_types(), [ty]
            if target.is_text_splice(RetainedOperandResult::Type(present_payload.unwrap_or(*ty))))
        && !target
            .construction_context
            .store()
            .is_skipped_inline_fold(expression.id());
    // Text nodes cannot carry selected-value provenance. Keep such constants
    // dynamic without changing their inline formatting boundary.
    let plain_text = match expression.operation() {
        ExpressionOperationView::Constant(value)
            if head_text
                && !target.construction_context.retain_body_operand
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
        if head_text {
            target.construction_context.mark_head_text_operand(node)?;
        }
        // A whole operand belongs to its key's slot, so it can't choose this insert's output.
        if output.is_none()
            && !unresolved_constant
            && !target.construction_context.insert_whole_operand
        {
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
                ContributionEvidence::Ready(type_id),
            );
        }
        // A retained operand has no receiver yet, so routing decides for it.
        if let Some(payload) = present_payload
            && !target.construction_context.retain_body_operand
        {
            target
                .construction_context
                .store_handle()
                .borrow_mut()
                .contribute_present_payload(node, payload, target.expression_builder)?;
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
            MemberEvidence::Value,
            ContributionPosition::Head,
            environment,
            context,
            span,
        )
        .map_err(|error| with_spread_witness(error, witness))
}

pub(crate) fn validate_text_head_element(
    type_id: TypeId,
    span: Option<SourceSpan>,
    environment: &TypeEnvironment,
    witness: Option<SourceSpan>,
) -> HeadExpressionResult<()> {
    let element = environment.builtins().char;
    if type_id == element {
        return Ok(());
    }
    if witness.is_some() {
        return Err(spread_witness_mismatch(element, type_id, span, witness));
    }
    Err(templates::invalid_template_structure(
        InvalidTemplateStructureReason::UnsupportedTypeInTemplateHead { type_id },
        span,
    )
    .into())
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
                MemberEvidence::Value,
                ContributionPosition::Spread,
                environment,
                context,
                span,
            )
            .map(Some)
            .map_err(|error| with_spread_witness(error, witness)),
        ConstructionOutput::Text | ConstructionOutput::FixedText(_)
            if environment.collection_element_type(type_id)
                == Some(environment.builtins().char) =>
        {
            Ok(None)
        }
        ConstructionOutput::Text | ConstructionOutput::FixedText(_) => {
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
        Some(ConstValuePayload::Template { template, .. })
            if template.pattern().needs_application()
    ))
}

pub(super) fn authored_template_needs_application(
    context: &ScopeContext,
    template: &Template,
) -> Result<bool, InfrastructureFailure> {
    let reference = template.tir_reference;
    let store = context.template_ir_store.borrow();
    let has_slots =
        if let Some(schema) = store.completed_slot_schema(reference.root, reference.context) {
            schema.has_any_slots()
        } else {
            collect_tir_slot_schema(&store, reference.root)?.has_any_slots()
        };
    Ok(has_slots
        || store
            .get_template(reference.root)
            .is_some_and(|root| matches!(root.kind, TemplateType::SlotInsert(_))))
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
        type_interner.environment_mut_for_derived_types(),
        expression_builder,
        const_values,
        &value_mode,
        crate::compiler_frontend::ast::field_access::StoredTemplateUse::TEMPLATE_HEAD,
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
        source_span.into(),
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
