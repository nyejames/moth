//! Template body intake and contribution completion.
//!
//! Intake records text, interpolations and nested values in authored order.
//! Plain controls share the surrounding receiver. Independent nested values
//! finish under their own contract. Once evidence selects the receiver,
//! completion assigns each contribution its role before TIR publication.
//! Body-root replay uses the same role checks for retained operands.
//!
//! Head parsing, slot composition and rendering remain separate owners.

use crate::ast_log;
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringValue, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::eval_expression::evaluate_expression;
use crate::compiler_frontend::ast::expressions::expression_rpn::{
    ExpressionRpnItem, single_operand,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::parse_expression::{
    create_expression_with_trailing_newline_policy, register_direct_receiver_witness,
};
use crate::compiler_frontend::ast::expressions::parse_expression_input::{
    ExpressionParseInput, ExpressionParseResources, NumericFragmentRetention,
    OrderedLiteralContext, OrderedLiteralReceiver,
};
use crate::compiler_frontend::ast::field_access::{
    StoredTemplateUse, materialize_constant_template_expression,
};
use crate::compiler_frontend::ast::numeric_construction::DeferredExpressionServices;
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredCollectionReceiver, DeferredExpression, DeferredLiteralValue,
    DeferredNumericExpression, item_is_literal_recipe_shape, items_contain_unresolvable_numeric,
    merged_receiver_type,
};
use crate::compiler_frontend::ast::numeric_known_shape::{
    KnownShape, exact_shape_type, fragment_shape, materialise_known_shape,
    register_open_literal_shape_hint,
};
use crate::compiler_frontend::ast::templates::create_template_node::{
    NestedTemplate, TemplateFinish, TemplatePathTables, TemplatePosition, finish_template,
};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template::{
    Style, Template, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_build_state::TemplateBuildState;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBodyParseMode, TemplateBranchSelectorDraft, TemplateControlFlowValidationMode,
    TemplateIfBodyParseInput, TemplateLoopBodyParseInput, TemplateLoopHeaderDraft,
};
use crate::compiler_frontend::ast::templates::template_head_parser::{
    TemplateHeadParseRequest, parse_template_head, with_spread_witness,
};
use crate::compiler_frontend::ast::templates::template_render_units::{
    ControlFlowRenderUnitRequest, prepare_control_flow_render_units,
};
use crate::compiler_frontend::ast::templates::template_renderability::validate_text_body_value;
use crate::compiler_frontend::ast::templates::tir::ContributionPosition;
use crate::compiler_frontend::ast::templates::tir::TirSlotLoopSource;
use crate::compiler_frontend::ast::templates::tir::prepare_rebuilt_slot_loop_aggregate_wrapper;
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionContribution, ConstructionOutput, ContributionEvidence, InferredStructuralChild,
    MemberEvidence, NumericTemplateIntakeSiteId, TemplateConstructionContext, TemplateIrNodeId,
    TemplatePreparationMode, TemplateReceivingEvidence, complete_structural_insert,
    construction_establishes_text, format_tir_body_root, interpolation_binding, is_layout_text,
    slot_item_binding, unwrap_option_layers,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::DiagnosticToken;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    templates, token_lexical, types_borrows_targets,
};
use crate::compiler_frontend::compiler_messages::{
    InvalidExpressionReason, InvalidTemplateSlotReason, InvalidTemplateStructureReason,
    OrderedConstructionRestriction, TypeMismatchContext, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::instrumentation::{AstCounter, add_ast_counter};
use crate::compiler_frontend::keywords::token_tag_for_source_word;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::type_coercion::parse_context::{CastDestination, CastTargetContext};
use crate::compiler_frontend::utilities::token_scan::{
    BodyChildViolation, TemplateBalance, TemplateBodyChildForm, classify_ast_bracket,
};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::words::SourceWord;

/// Template-body parsing owns recursive template construction, so it carries the template error
/// boundary rather than reducing an inner retained-data failure to a user diagnostic.
type BodyParseResult<T> = Result<T, TemplateError>;

// -------------------------
//  Body Parser Entry
// -------------------------

/// How an outer template body ends when its donor stream has no physical close token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TemplateBodyEndPolicy {
    RequireClose,
    DonorExhaustionIsClose,
}

/// A child lends its result or visible slots while its enclosing head
/// still might expose a receiver. Keep composition behind its declarations.
pub(super) struct PendingChild {
    pub(super) finish: TemplateFinish,
    scope: ScopeContext<(), ()>,
}

impl std::fmt::Debug for PendingChild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingChild")
            .field("span", &self.finish.construction_span)
            .finish_non_exhaustive()
    }
}

impl PendingChild {
    pub(super) fn new(mut finish: TemplateFinish, scope: &ScopeContext) -> Self {
        // The parent now owns the child. A borrowed prefix would retain its
        // own continuation once this child joins the declaration queue.
        finish.construction_context.head_declarations = None;
        Self {
            finish,
            scope: scope.retain_directive_scope(),
        }
    }

    pub(super) fn intake_schema(&self) -> BodyParseResult<Option<super::tir::TirSlotSchema>> {
        Ok(self
            .finish
            .construction_context
            .intake_schema(self.output()?)?)
    }

    pub(super) fn output(&self) -> Result<ConstructionOutput, InfrastructureFailure> {
        self.finish.construction_context.output().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "A waiting child did not establish its result shape.",
            )
        })
    }

    pub(super) fn is_head_member(&self) -> bool {
        !self.finish.structural_child
            && !self.is_insert()
            && !self.finish.construction_context.declares_receiver
    }

    pub(super) fn is_insert(&self) -> bool {
        matches!(self.finish.build_state.kind, TemplateType::SlotInsert(_))
            || self.finish.construction_context.carrier_insert.is_some()
    }

    pub(super) fn kind(&self) -> &TemplateType {
        &self.finish.build_state.kind
    }

    pub(super) fn prepare(
        &mut self,
        services: &mut DeferredExpressionServices<'_, '_>,
    ) -> BodyParseResult<()> {
        let context = self.scope.resume_directive(services.context);
        complete_inference(
            &mut self.finish.construction_context,
            DeferredExpressionServices {
                context: &context,
                type_interner: services.type_interner,
                expression_builder: services.expression_builder,
                const_values: services.const_values,
                string_table: services.string_table,
                path_fork: services.path_fork,
            },
        )
    }

    fn into_template(
        self,
        services: &mut DeferredExpressionServices<'_, '_>,
    ) -> BodyParseResult<Template> {
        let context = self.scope.resume_directive(services.context);
        let prepared = finish_template(
            self.finish,
            DeferredExpressionServices {
                context: &context,
                type_interner: services.type_interner,
                expression_builder: services.expression_builder,
                const_values: services.const_values,
                string_table: services.string_table,
                path_fork: services.path_fork,
            },
        )?;
        Ok(prepared.template)
    }

    pub(super) fn finish_value(
        self,
        services: &mut DeferredExpressionServices<'_, '_>,
    ) -> BodyParseResult<OwnedExpr> {
        let output = self.output()?;
        let template = self.into_template(services)?;
        Ok(crate::compiler_frontend::ast::expressions::parse_expression_templates::retain_template_expression(
            services.expression_builder, template, output.result_type(), ValueMode::ImmutableOwned, services.context,
        )?)
    }

    pub(super) fn finish(
        self,
        node: TemplateIrNodeId,
        services: &mut DeferredExpressionServices<'_, '_>,
    ) -> BodyParseResult<()> {
        if self.is_head_member() {
            let value = self.finish_value(services)?;
            return Ok(services
                .context
                .template_ir_store
                .borrow_mut()
                .install_expression(node, TemplateSegmentOrigin::Head, value.id())?);
        }
        let carrier = self.finish.construction_context.carrier_insert.is_some();
        let template = self.into_template(services)?;
        services
            .context
            .template_ir_store
            .borrow_mut()
            .install_child(node, &template.tir_reference, carrier)?;
        Ok(())
    }
}

pub(crate) enum BodyFrame {
    Content(usize, Option<ChildReceiver>),
    Child(Box<(TemplateConstructionContext, TemplateBuildState, ChildStage)>),
    Control(
        TemplateBodyParseMode<ScopeContext<()>>,
        Box<TemplateConstructionContext>,
    ),
    Inference(usize),
}

/// The body decides the nested receiver before the child takes ownership.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChildReceiver {
    Own,
    SharedControl,
    Text,
    Inherit,
}

#[derive(Clone, Copy)]
pub(crate) enum ChildStage {
    Head,
    Body,
    Finish(usize),
}

/// Parses the body section of a template, consuming tokens until the explicit
/// closing delimiter. Nested child templates are recursively parsed.
///
/// Truncated source is reported as a user-facing EOF diagnostic.
pub(crate) fn parse_template_body(
    token_stream: &mut AstCursor<'_>,
    build_state: &mut TemplateBuildState,
    construction_context: &mut TemplateConstructionContext,
    input: TemplateBodyParseRequest<'_, '_>,
) -> BodyParseResult<()> {
    let TemplateBodyParseRequest {
        context,
        head_receiver_output,
        type_interner,
        expression_builder,
        const_values,
        body_mode,
        control_flow_validation,
        string_table,
        default_style,
        source_path,
        path_fork,
        end_policy,
        opening_span,
    } = input;
    let outer_end_policy = end_policy;
    if let Some(DirectiveFrame::Body(frame)) = context.directive_frame_if(|saved| matches!(saved, DirectiveFrame::Body(frame) if matches!(**frame, BodyFrame::Inference(..))))
        && let BodyFrame::Inference(end) = *frame
    {
        token_stream.set_position(end)?;
        let services = DeferredExpressionServices {
            context,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        };
        return complete_inference(construction_context, services)
            .map_err(|error| save_inference(error, end));
    }

    // Pre-intern common single-character literals used on every newline and
    // bracket token. These IDs are stable for the lifetime of the string table,
    // so caching them once per body parse avoids repeated hash lookups.
    let newline_id = string_table.intern("\n");
    let open_bracket_id = string_table.intern("[");
    let close_bracket_id = string_table.intern("]");

    let mut parser = TemplateBodyParser {
        token_stream,
        type_interner,
        expression_builder,
        const_values,
        control_flow_validation,
        string_table,
        newline_id,
        open_bracket_id,
        close_bracket_id,
        default_style,
        source_path,
        path_fork,
        end_policy: outer_end_policy,
        opening_span,
    };

    let (body_mode, mut suspended) = parser.resume_control(body_mode, context);
    match body_mode {
        TemplateBodyParseMode::Normal => {
            let parse_input = BodyParseInput {
                context,
                build_state,
                unwrapped_control: None,
            };
            parser.parse_content(parse_input, construction_context, parser.end_policy)
        }

        TemplateBodyParseMode::If(input) => {
            parser.parse_if_body(build_state, construction_context, *input, suspended.take())
        }

        TemplateBodyParseMode::Loop(input) => {
            parser.parse_loop_body(build_state, construction_context, *input, suspended.take())
        }
    }?;
    construction_context.project_slots();
    if construction_context.pending_receiver().is_some()
        || construction_context.pending_payload_shape().is_some()
    {
        // The receiver, not a slot argument or a later use, owns this shape.
        return Ok(());
    }
    if let Some(member) = construction_context.pending_member.take()
        && construction_context.output().is_none()
    {
        let output = if construction_context.declares_receiver {
            head_receiver_output
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "A projected member lost the whole head receiver.",
                    )
                })?
                .unbounded(parser.type_interner.environment_mut_for_derived_types())
        } else {
            member
        };

        construction_context.set_output(output);
    }
    if construction_context.output().is_none() && construction_context.raw_body_text {
        construction_context.set_output(ConstructionOutput::Text);
    }
    if construction_context.output().is_none()
        && construction_context.contributions.is_empty()
        && matches!(build_state.kind, TemplateType::SlotInsert(_))
    {
        // Comments and layout alone still supply a key, not an untyped collection.
        construction_context.set_output(ConstructionOutput::Text);
    }
    if construction_context.output().is_none()
        && construction_context.contributions.iter().any(|entry| {
            matches!(
                entry.evidence,
                crate::compiler_frontend::ast::templates::tir::ContributionEvidence::Retained {
                    needs_replay: true,
                    ..
                }
            )
        })
    {
        // An unresolved numeric leaf must not turn an open head receiver into
        // an ordinary pending value. Use the parsed nodes, not slot tokens:
        // another application may already have consumed or discarded them.
        let Some(output) = head_receiver_output.filter(|_| construction_context.declares_receiver)
        else {
            return Ok(());
        };
        construction_context
            .set_output(output.unbounded(parser.type_interner.environment_mut_for_derived_types()));
    }
    let end = parser.token_stream.position();
    complete_inference(
        construction_context,
        crate::compiler_frontend::ast::numeric_construction::DeferredExpressionServices {
            context,
            type_interner: parser.type_interner,
            expression_builder: parser.expression_builder,
            const_values: parser.const_values,
            string_table: parser.string_table,
            path_fork: parser.path_fork,
        },
    )
    .map_err(|error| save_inference(error, end))
}

fn save_inference(mut error: TemplateError, end: usize) -> TemplateError {
    if let TemplateError::DirectiveOperand(wait) = &mut error {
        wait.frames
            .push(DirectiveFrame::Body(Box::new(BodyFrame::Inference(end))));
    }
    error
}

/// Shared input bundle for one template body parse.
///
/// WHAT: carries the context and parser services needed to consume one body.
/// WHY: keeps body parsing's mutable dependencies explicit at its entry point.
pub(crate) struct TemplateBodyParseRequest<'a, 'types> {
    pub(crate) context: &'a ScopeContext,
    pub(crate) head_receiver_output: Option<ConstructionOutput>,
    pub(crate) end_policy: TemplateBodyEndPolicy,
    pub(crate) type_interner: &'a mut AstTypeInterner<'types>,
    pub(crate) expression_builder: &'a mut AstExpressionBuilder,
    pub(crate) const_values: &'a mut ConstValueStore,
    pub(crate) body_mode: TemplateBodyParseMode,
    pub(crate) control_flow_validation: TemplateControlFlowValidationMode,
    pub(crate) string_table: &'a mut StringTable,
    /// Source-kind policy applied to child templates without an explicit formatter.
    pub(crate) default_style: Option<Style>,
    pub(crate) source_path: PathId,
    pub(crate) path_fork: &'a mut PathInternerFork,
    /// The opening `[` of this template, when the stream owns an authored one.
    pub(crate) opening_span: Option<SourceSpan>,
}

/// Options that stay stable for one template node while its head and body are parsed.
///
/// WHAT: groups control-flow validation, preparation and style defaults for recursive template
///        construction.
/// WHY: nested template construction preserves source-kind defaults and the owning validation
/// boundary without inheriting body-parser state.
#[derive(Clone)]
pub(crate) struct NestedTemplateParseOptions<'a> {
    pub(crate) control_flow_validation: TemplateControlFlowValidationMode,
    /// Preparation mode for this template node only. Nested nodes stay in value mode so a
    /// const-required parent performs the single authoritative const traversal over its complete
    /// composed view.
    pub(crate) preparation_mode: TemplatePreparationMode,
    pub(crate) default_style: Option<Style>,
    pub(crate) single_expression_child: bool,
    pub(crate) position: TemplatePosition,
    pub(crate) receiving: TemplateReceivingEvidence,
    pub(crate) parent_body: Option<&'a TemplateConstructionContext>,
    /// The wrapper whose earlier slot declarations a body child can see.
    pub(crate) wrapper: Option<u32>,
}

impl NestedTemplateParseOptions<'_> {
    pub(crate) fn runtime_capable() -> Self {
        Self {
            control_flow_validation: TemplateControlFlowValidationMode::RuntimeCapable,
            preparation_mode: TemplatePreparationMode::Value,
            default_style: None,
            single_expression_child: false,
            position: TemplatePosition::Value,
            receiving: TemplateReceivingEvidence::infer(),
            parent_body: None,
            wrapper: None,
        }
    }

    pub(crate) fn const_required() -> Self {
        Self {
            control_flow_validation: TemplateControlFlowValidationMode::ConstRequired,
            preparation_mode: TemplatePreparationMode::ConstRequired,
            default_style: None,
            single_expression_child: false,
            position: TemplatePosition::Value,
            receiving: TemplateReceivingEvidence::infer(),
            parent_body: None,
            wrapper: None,
        }
    }
}

#[derive(Clone, Copy)]
struct BodyParseInput<'context, 'build> {
    context: &'context ScopeContext,
    build_state: &'build TemplateBuildState,
    unwrapped_control: Option<SourceSpan>,
}

struct TemplateBodyParser<'a, 'cursor, 'types> {
    token_stream: &'a mut AstCursor<'cursor>,
    type_interner: &'a mut AstTypeInterner<'types>,
    expression_builder: &'a mut AstExpressionBuilder,
    const_values: &'a mut ConstValueStore,
    control_flow_validation: TemplateControlFlowValidationMode,
    string_table: &'a mut StringTable,
    // Cached interned IDs for common single-character literals that appear on
    // every newline and bracket token. Interning once per body parse avoids
    // repeated hash lookups in the hot parsing loop.
    newline_id: StringId,
    open_bracket_id: StringId,
    close_bracket_id: StringId,
    default_style: Option<Style>,
    source_path: PathId,
    path_fork: &'a mut PathInternerFork,
    end_policy: TemplateBodyEndPolicy,
    opening_span: Option<SourceSpan>,
}

impl<'a, 'cursor, 'types> TemplateBodyParser<'a, 'cursor, 'types> {
    fn resume_control(
        &mut self,
        mode: TemplateBodyParseMode,
        context: &ScopeContext,
    ) -> (TemplateBodyParseMode, Option<TemplateConstructionContext>) {
        if let Some(DirectiveFrame::Body(frame)) = context.directive_frame_if(|saved| matches!(saved, DirectiveFrame::Body(frame) if matches!(**frame, BodyFrame::Control(..))))
            && let BodyFrame::Control(mode, body) = *frame
        {
            (mode.map_scope(|saved| saved.resume(context)), Some(*body))
        } else {
            (mode, None)
        }
    }

    /// Emit body tokens directly into TIR up to the closer or donor boundary.
    fn parse_content(
        &mut self,
        input: BodyParseInput<'_, '_>,
        construction_context: &mut TemplateConstructionContext,
        end_policy: TemplateBodyEndPolicy,
    ) -> BodyParseResult<()> {
        let mut receiver = None;
        if let Some(saved) = input.context.directive_frame() {
            let DirectiveFrame::Body(frame) = saved else {
                return Err(DirectiveFrame::wrong_owner().into());
            };
            let BodyFrame::Content(position, saved_receiver) = *frame else {
                return Err(DirectiveFrame::wrong_owner().into());
            };
            receiver = saved_receiver;
            self.token_stream.set_position(position)?;
        }
        let mut last_known_span = Some(self.token_stream.current_span());
        while self.token_stream.position() < self.token_stream.length() {
            add_ast_counter(AstCounter::TemplateBodyTokenVisits, 1);
            last_known_span = Some(self.token_stream.current_span());

            match self.token_stream.current_tag() {
                TokenTag::EOF
                    if matches!(end_policy, TemplateBodyEndPolicy::DonorExhaustionIsClose) =>
                {
                    return Ok(());
                }
                TokenTag::EOF => {
                    return Err(templates::missing_closing_bracket(
                        Some(self.token_stream.current_span()),
                        self.opening_span,
                    )
                    .into());
                }
                TokenTag::TEMPLATE_CLOSE => {
                    ast_log!("Breaking out of template body. Found a template close.");
                    // Consume the closing bracket so the caller resumes after the template body.
                    self.token_stream.advance();
                    return Ok(());
                }

                TokenTag::TEMPLATE_HEAD => {
                    // When child templates are suppressed, brackets are treated as balanced
                    // literal text rather than parsed as nested templates.
                    if input.build_state.style.suppress_child_templates {
                        consume_balanced_brackets_as_literal_text(
                            self.token_stream,
                            construction_context,
                            self.string_table,
                            LiteralTemplateTextIds {
                                newline_id: self.newline_id,
                                open_bracket_id: self.open_bracket_id,
                                close_bracket_id: self.close_bracket_id,
                            },
                            self.opening_span,
                            end_policy,
                        )?;
                        continue;
                    }

                    let position = self.token_stream.position();
                    match self.parse_nested_template(input, construction_context, &mut receiver) {
                        Err(TemplateError::DirectiveOperand(mut wait)) => {
                            wait.frames
                                .push(DirectiveFrame::Body(Box::new(BodyFrame::Content(
                                    position, receiver,
                                ))));
                            return Err(TemplateError::DirectiveOperand(wait));
                        }
                        result => result?,
                    }
                    receiver = None;
                    continue;
                }

                TokenTag::RAW_STRING_LITERAL | TokenTag::STRING_SLICE_LITERAL => {
                    let content = self
                        .token_stream
                        .current_string_id_in(self.string_table)?
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::AstConstruction,
                                "template-body string token had no string payload",
                            )
                        })?;
                    let layout = is_layout_text(self.string_table.resolve(content));
                    if layout && construction_context.carrier_insert.is_some() {
                        // The complete carrier contributes only its insert.
                        self.token_stream.advance();
                        continue;
                    }
                    let routed = construction_context
                        .head_receiver
                        .as_mut()
                        .is_some_and(|receiver| receiver.route_body_text(layout));
                    let awaiting_route = construction_context.is_ordered()
                        && input.build_state.ordered_insert_has_restricted_directive();
                    if !layout
                        && !routed
                        && !awaiting_route
                        && let Some(argument) = construction_context
                            .slot_argument(super::tir::SlotContributionPart::Run)
                    {
                        if argument.takes_one_expression() {
                            return Err(argument
                                .value_error(
                                    InvalidTemplateSlotReason::ValueBodyNotOneExpression,
                                    last_known_span,
                                    &input.context.template_site_owners,
                                )
                                .into());
                        }
                        let environment = self.type_interner.environment();
                        argument.contribution_role(
                            environment.builtins().string,
                            environment,
                            input.context,
                            last_known_span,
                        )?;
                    }
                    if construction_context.is_ordered() && !routed && !awaiting_route {
                        if !layout {
                            return Err(raw_text_in_ordered_body(last_known_span));
                        }
                        self.token_stream.advance();
                        continue;
                    }
                    let text = self.string_table.resolve(content);
                    if !layout && !routed && !construction_context.raw_body_text {
                        if construction_context.pending_member.is_some() && !awaiting_route {
                            construction_context
                                .pending_declarations
                                .get_or_insert_default()
                                .retain_raw_text(self.token_stream.current_span());
                        }
                        construction_context.raw_body_text = true;
                    }
                    let byte_len = text.len();
                    #[cfg(feature = "detailed_timers")]
                    {
                        add_ast_counter(AstCounter::TemplateTextBytesParsed, byte_len);
                    }
                    construction_context.record_text(content, byte_len, last_known_span);
                }

                TokenTag::NEWLINE => {
                    if construction_context.carrier_insert.is_some()
                        || construction_context.is_ordered()
                            && !construction_context
                                .head_receiver
                                .as_mut()
                                .is_some_and(|receiver| receiver.route_body_text(true))
                    {
                        self.token_stream.advance();
                        continue;
                    }
                    add_ast_counter(AstCounter::TemplateTextBytesParsed, 1);
                    construction_context.record_text(self.newline_id, 1, last_known_span);
                }

                _ => {
                    let found_token = self
                        .token_stream
                        .current_diagnostic_token(self.string_table)
                        .map_err(|error| {
                            InfrastructureFailure::malformed_token_projection(
                                "template-body unexpected-token diagnostic",
                                error,
                            )
                        })?
                        .unwrap_or_else(|| {
                            DiagnosticToken::from_static_tag(self.token_stream.current_tag())
                        });
                    let diagnostic =
                        token_lexical::unexpected_token_from_tag(found_token, last_known_span);
                    return Err(diagnostic.into());
                }
            }

            self.token_stream.advance();
        }

        if matches!(end_policy, TemplateBodyEndPolicy::DonorExhaustionIsClose) {
            Ok(())
        } else {
            Err(templates::missing_closing_bracket(last_known_span, self.opening_span).into())
        }
    }

    /// Parses one selected body under the conditional's binding scope.
    fn parse_if_body(
        &mut self,
        build_state: &mut TemplateBuildState,
        construction_context: &mut TemplateConstructionContext,
        input: TemplateIfBodyParseInput,
        suspended: Option<TemplateConstructionContext>,
    ) -> BodyParseResult<()> {
        let conditional_span = input.span;
        let mut body_construction_context = suspended.unwrap_or_else(|| {
            let mut body_construction_context = tir_only_body_construction_context(
                construction_context.span(),
                &input.then_context,
            );
            inherit_control_body_output(construction_context, &mut body_construction_context);
            // An if prefix receives the selected body directly. A loop prefix,
            // by contrast, receives the aggregate rather than each iteration.
            body_construction_context.inherited_slot_intake =
                construction_context.inherited_slot_intake.clone();
            body_construction_context.head_receiver = construction_context.head_receiver.take();
            if body_construction_context.head_receiver.is_some() {
                body_construction_context.inherit_slots(construction_context);
            }
            body_construction_context
        });
        let parse_input = BodyParseInput {
            context: &input.then_context,
            build_state,
            unwrapped_control: conditional_span
                .filter(|_| body_construction_context.head_receiver.is_none()),
        };
        match self.parse_content(parse_input, &mut body_construction_context, self.end_policy) {
            Err(TemplateError::DirectiveOperand(mut wait)) => {
                wait.frames
                    .push(DirectiveFrame::Body(Box::new(BodyFrame::Control(
                        TemplateBodyParseMode::If(Box::new(input))
                            .map_scope(|scope| scope.suspend()),
                        Box::new(body_construction_context),
                    ))));
                return Err(TemplateError::DirectiveOperand(wait));
            }
            result => result?,
        }
        construction_context.head_receiver = body_construction_context.head_receiver.take();
        let body_node_id = body_construction_context.take_control_body();
        construction_context.inherit_slots(&mut body_construction_context);
        merge_control_evidence(construction_context, &mut body_construction_context);
        match input.selector {
            TemplateBranchSelectorDraft::Concrete(selector) => {
                if let Some(predicate) = input.slot_predicate {
                    construction_context.record_slot_predicate(
                        selector,
                        predicate.item,
                        predicate.source,
                        body_node_id,
                        conditional_span,
                    );
                } else {
                    construction_context.record_conditional(
                        selector,
                        body_node_id,
                        conditional_span,
                    );
                }
            }

            TemplateBranchSelectorDraft::RetainedBool { domain, deferred } => {
                construction_context.record_retained_conditional_selector(
                    domain,
                    *deferred,
                    None,
                    body_node_id,
                    conditional_span,
                )?;
            }

            TemplateBranchSelectorDraft::RetainedPattern {
                domain,
                deferred,
                pattern,
            } => {
                construction_context.record_retained_conditional_selector(
                    domain,
                    *deferred,
                    Some(pattern),
                    body_node_id,
                    conditional_span,
                )?;
            }
        }

        Ok(())
    }
    fn parse_loop_body(
        &mut self,
        build_state: &mut TemplateBuildState,
        construction_context: &mut TemplateConstructionContext,
        input: TemplateLoopBodyParseInput,
        suspended: Option<TemplateConstructionContext>,
    ) -> BodyParseResult<()> {
        let mut body_construction_context = suspended.unwrap_or_else(|| {
            let mut body_construction_context = tir_only_body_construction_context(
                construction_context.span(),
                &input.body_context,
            );
            inherit_control_body_output(construction_context, &mut body_construction_context);
            if let Some(receiver) = &mut construction_context.head_receiver {
                // The aggregate fills one argument. Every iteration borrows its shape,
                // not the receiver's remaining positional or named slots.
                body_construction_context.inherited_slot_intake = receiver
                    .intake
                    .for_loose_argument(super::tir::SlotContributionPart::Separate);
                receiver.loop_aggregate = body_construction_context
                    .output()
                    .or(body_construction_context.inherited_slot_output);
                if let Some(argument) = receiver
                    .intake
                    .argument(super::tir::SlotContributionPart::Separate)
                {
                    let environment = self.type_interner.environment_mut_for_derived_types();
                    body_construction_context.inherited_slot_output = Some(argument.output());
                    body_construction_context.set_output(argument.output().unbounded(environment));
                    receiver.loop_aggregate = Some(argument.loop_output(environment));
                }
            } else {
                body_construction_context.inherited_slot_intake =
                    construction_context.inherited_slot_intake.clone();
            }
            body_construction_context
        });
        let parse_input = BodyParseInput {
            context: &input.body_context,
            build_state,
            unwrapped_control: input.span,
        };

        match self.parse_content(
            parse_input,
            &mut body_construction_context,
            TemplateBodyEndPolicy::RequireClose,
        ) {
            Err(TemplateError::DirectiveOperand(mut wait)) => {
                wait.frames
                    .push(DirectiveFrame::Body(Box::new(BodyFrame::Control(
                        TemplateBodyParseMode::Loop(Box::new(input))
                            .map_scope(|scope| scope.suspend()),
                        Box::new(body_construction_context),
                    ))));
                return Err(TemplateError::DirectiveOperand(wait));
            }
            result => result?,
        }
        let body_node_id = body_construction_context.take_control_body();
        construction_context.record_loose_argument();
        construction_context.inherit_slots(&mut body_construction_context);
        merge_control_evidence(construction_context, &mut body_construction_context);

        match input.header {
            TemplateLoopHeaderDraft::Concrete(header) => {
                construction_context.record_loop(header, body_node_id, input.span);
            }

            TemplateLoopHeaderDraft::SlotCollection {
                bindings,
                key,
                source,
                output,
                step,
                step_provenance,
            } => {
                let ConstructionOutput::Ordered {
                    collection_type,
                    element_type,
                } = output
                else {
                    return Err(TemplateError::from(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "a slot-loop source child did not carry an ordered collection output",
                    )));
                };
                construction_context.record_slot_loop(
                    bindings,
                    TirSlotLoopSource {
                        key,
                        source,
                        collection_type,
                        element_type,
                        value_lane: false,
                        step,
                        step_provenance,
                    },
                    body_node_id,
                    input.span,
                );
            }

            TemplateLoopHeaderDraft::RetainedCondition { domain, deferred } => {
                construction_context.record_retained_loop_condition(
                    domain,
                    *deferred,
                    body_node_id,
                    input.span,
                )?;
            }

            TemplateLoopHeaderDraft::RetainedRange { domain, header } => {
                construction_context.record_retained_loop_range(
                    domain,
                    *header,
                    body_node_id,
                    input.span,
                )?;
            }

            TemplateLoopHeaderDraft::RetainedCollection {
                domain,
                bindings,
                pending_item,
                iterable,
                step,
                step_marker_span,
            } => {
                construction_context.record_retained_loop_collection(
                    domain,
                    bindings,
                    pending_item,
                    iterable,
                    step,
                    step_marker_span,
                    body_node_id,
                    input.span,
                )?;
            }
        }

        Ok(())
    }

    /// Handles a nested `[...]` template token encountered inside a parent body.
    /// Recursively parses the child, then records it as a parser TIR
    /// child-template, slot, or insert-contribution node.
    fn parse_nested_template(
        &mut self,
        input: BodyParseInput<'_, '_>,
        construction_context: &mut TemplateConstructionContext,
        receiver: &mut Option<ChildReceiver>,
    ) -> BodyParseResult<()> {
        add_ast_counter(AstCounter::TemplateNestedTemplateParses, 1);

        let mut head = classify_ast_bracket(self.token_stream);
        let pending = super::tir::resolve_wrapper_application(
            &mut head,
            self.token_stream,
            self.token_stream.position(),
            self.string_table,
            super::template_head_parser::TemplateHeadLookup {
                context: input.context,
                expression_builder: self.expression_builder,
                const_values: self.const_values,
                path_fork: self.path_fork,
                environment: self.type_interner.environment(),
            },
        )?;
        if let Some(wait) = pending {
            return Err(TemplateError::from(wait.into_error()));
        }
        let argument = construction_context.slot_argument(
            if head.body_child_form == TemplateBodyChildForm::Supplied {
                super::tir::SlotContributionPart::Run
            } else {
                super::tir::SlotContributionPart::Separate
            },
        );
        let receiving_output = if input.build_state.unbound_named_insert {
            None
        } else {
            argument
                .map(|slot| slot.output())
                .or_else(|| construction_context.output())
        };
        let routed_fixed_text = matches!(
            argument.map(|argument| argument.output()),
            Some(ConstructionOutput::FixedText(_))
        );
        let classified_head = (&head).into();
        let single_expression_child = !head.is_structural();
        // The child is a whole value, or the one expression of a body that needs one.
        let exact = argument.and_then(|argument| argument.exact_type());
        let retain_text_slot_operands = argument.is_none()
            && receiving_output == Some(ConstructionOutput::Text)
            && (construction_context.retain_text_slot_operands
                || matches!(input.build_state.kind, TemplateType::SlotInsert(_)));
        let retain_body_operand = single_expression_child && retain_text_slot_operands;
        let opening = self.token_stream.position();
        let intake = construction_context.slot_intake();
        let structural_insert = if let Some((insert, intake)) = &construction_context.carrier_insert
        {
            Some((*insert, intake.clone()))
        } else if let Some(close) = head.closing_position
            && (intake.is_some() || matches!(input.build_state.kind, TemplateType::SlotInsert(_)))
        {
            let (start, end) = if single_expression_child {
                (opening + 1, close)
            } else {
                (opening, close + 1)
            };
            complete_structural_insert(
                self.token_stream,
                start,
                Some(end),
                self.string_table,
                crate::compiler_frontend::ast::templates::template_head_parser::TemplateHeadLookup {
                    context: input.context,
                    expression_builder: self.expression_builder,
                    const_values: self.const_values,
                    path_fork: self.path_fork,
                    environment: self.type_interner.environment(),
                },
            )?
            .map(|insert| (insert, intake.cloned()))
        } else {
            None
        };
        // A complete fill cannot escape this control. Report that boundary
        // before parsing operands such as `cast` that need a real slot target.
        if structural_insert.is_some()
            && let Some(span) = input.unwrapped_control
        {
            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::RuntimeControlFlowUnresolvedInsert,
                Some(span),
            )
            .into());
        }
        if single_expression_child {
            if head.is_empty
                && !input.build_state.unbound_named_insert
                && (receiving_output.is_some_and(ConstructionOutput::is_text)
                    && !routed_fixed_text
                    && exact.is_none()
                    || construction_context.output().is_none() && head.map_arrow.is_some())
            {
                return Err(types_borrows_targets::empty_literal_error(
                    types_borrows_targets::EmptyLiteralProblem::MissingType,
                    Some(self.token_stream.current_span()),
                )
                .into());
            }
            if let Some(span) = head.spread_typo {
                return Err(token_lexical::invalid_expression(
                    InvalidExpressionReason::SpreadTypo,
                    Some(span),
                )
                .into());
            }
            if let Some((reason, span)) = head.operator_mistake
                && head.body_child_violation.is_none()
            {
                return Err(
                    crate::compiler_frontend::ast::statements::collections::bracket_operator_error(
                        self.token_stream,
                        input.context,
                        self.string_table,
                        reason,
                        span,
                    )?
                    .into(),
                );
            }
            if let Some(violation) = head.body_child_violation {
                let (reason, span) = match violation {
                    BodyChildViolation::MapEntry(span) => (
                        InvalidTemplateStructureReason::BodyChildMapMustBeOutsideText,
                        span,
                    ),
                    BodyChildViolation::SeparatorOrSpread(span) => (
                        InvalidTemplateStructureReason::BodyChildMustBeExpression,
                        span,
                    ),
                };
                return Err(templates::invalid_template_structure(reason, Some(span)).into());
            }
            if construction_context.pending_member.is_some()
                && receiving_output.is_none()
                && argument.is_none()
                && !input.build_state.unbound_named_insert
                && structural_insert.is_none()
                && let Some(close) = head.closing_position
                && !head.is_empty
                && self.needs_receiver(input.context, opening + 1)?
            {
                let source =
                    super::template_head_parser::core_directives::RetainedTemplateOperand::capture(
                        self.token_stream,
                        close,
                        input.context,
                    )?;
                construction_context.retain_operand(
                    source,
                    ContributionPosition::Body,
                    self.token_stream.current_span(),
                );
                self.token_stream.set_position(close)?;
                self.token_stream.advance();
                return Ok(());
            }
            if structural_insert.is_some()
                || input.build_state.unbound_named_insert
                || !receiving_output.is_some_and(ConstructionOutput::is_text)
                || routed_fixed_text
                || exact.is_some()
            {
                let result = self.parse_body_interpolation(
                    input,
                    construction_context,
                    head.is_empty,
                    argument.filter(|_| structural_insert.is_none()),
                    structural_insert,
                );
                // Continue only to the known child boundary. Later slots can
                // still determine which earlier draft is the first failure.
                if construction_context.pending_member.is_some()
                    && let Some(queue) = &construction_context.pending_declarations
                    && queue.has_pending()
                    && let Some(close) = head.closing_position
                    && let Err(
                        error @ (TemplateError::Diagnostic(_)
                        | TemplateError::Diagnostics(_)
                        | TemplateError::NonConstantReferenceInConstant(_)),
                    ) = result
                {
                    queue.retain_diagnostic(error);
                    self.token_stream.set_position(close)?;
                    self.token_stream.advance();
                    return Ok(());
                }
                return result;
            }
        }
        let slot_output = argument
            .map(|slot| slot.output())
            .or(construction_context.inherited_slot_output)
            .or(receiving_output);
        if construction_context.output().is_none() && self.default_style.is_none() {
            let shares_receiver = if let Some(control) = head.control_body {
                crate::compiler_frontend::ast::templates::tir::control_shares_receiver(
                    self.token_stream, self.token_stream.position(), control, self.string_table,
                    crate::compiler_frontend::ast::templates::template_head_parser::TemplateHeadLookup { context: input.context, expression_builder: self.expression_builder, const_values: self.const_values, path_fork: self.path_fork, environment: self.type_interner.environment() },
                )?
            } else {
                false
            };
            if head.body_child_form == TemplateBodyChildForm::Supplied && head.body_start.is_some()
                || shares_receiver
            {
                return self.parse_unresolved_structural_child(input, construction_context);
            }
        }
        let decision = if let Some(decision) = *receiver {
            decision
        } else {
            let lookup = super::template_head_parser::TemplateHeadLookup {
                context: input.context,
                expression_builder: self.expression_builder,
                const_values: self.const_values,
                path_fork: self.path_fork,
                environment: self.type_interner.environment(),
            };
            let needs_own_receiver = argument.is_some() || construction_context.is_ordered();
            let decision = if needs_own_receiver
                && (head.applies_wrapper
                    || if let Some(body_start) = head.body_start {
                        super::tir::head_opens_own_receiver(
                            self.token_stream,
                            opening,
                            head.control_body
                                .map_or(body_start - 1, |control| control.prefix_end),
                            self.string_table,
                            lookup,
                        )?
                    } else {
                        false
                    }) {
                ChildReceiver::Own
            } else if head.body_child_form == TemplateBodyChildForm::Control {
                ChildReceiver::SharedControl
            } else if construction_context.is_ordered()
                && construction_establishes_text(self.token_stream, self.string_table, lookup)?
            {
                ChildReceiver::Text
            } else {
                ChildReceiver::Inherit
            };
            *receiver = Some(decision);
            decision
        };
        let structural_control = decision == ChildReceiver::SharedControl;
        // Control in a named insert governs its payload, not the next loose argument.
        if structural_control
            && structural_insert.is_none()
            && let Some(argument) = argument.filter(|argument| argument.exact_type().is_some())
        {
            return Err(argument
                .value_error(
                    InvalidTemplateSlotReason::ControlledValue,
                    Some(self.token_stream.current_span()),
                    &input.context.template_site_owners,
                )
                .into());
        }

        let retained_role = input
            .context
            .generic_construction
            .as_ref()
            .and_then(|facts| facts.retained_role(Some(self.token_stream.current_span())));

        let (structural_insert, child_intake) = structural_insert.map_or_else(
            || (None, intake.cloned()),
            |(insert, intake)| (Some(insert), intake),
        );
        let shares_declared_rank = structural_insert.is_some() && child_intake.is_none();
        let wrapper = construction_context.wrapper();
        let parse_options = NestedTemplateParseOptions {
            wrapper: Some(wrapper),
            control_flow_validation: self.control_flow_validation,
            preparation_mode: TemplatePreparationMode::Value,
            default_style: self.default_style.clone(),
            single_expression_child,
            position: TemplatePosition::BodyChild {
                ordered_scalar: matches!(construction_context.output(), Some(ConstructionOutput::Ordered { element_type, .. })
                    if self.type_interner.environment().collection_shape(element_type).is_none()),
                text_body_interpolation: single_expression_child && head.closing_position.is_some(),
                retain_body_operand,
            },
            parent_body: (!structural_control && !input.build_state.unbound_named_insert)
                .then_some(&*construction_context),
            receiving: TemplateReceivingEvidence {
                classified_head: Some(classified_head),
                enclosing_output: slot_output,
                head_declarations: construction_context.child_declarations().map(|mut child| {
                    if structural_insert.is_none() {
                        child.carries_slots &= argument.is_none_or(|slot| slot.consumes_value());
                    }
                    child
                }),
                slot_intake: child_intake,
                structural_insert,
                retain_text_slot_operands: head.body_child_form.traverses_body()
                    && retain_text_slot_operands,
                inherited_slot_output: structural_control.then_some(slot_output).flatten(),
                retain_inferred_output: !construction_context
                    .output()
                    .is_some_and(ConstructionOutput::is_text)
                    && !structural_control,
                ..if decision == ChildReceiver::Own {
                    TemplateReceivingEvidence::infer()
                } else if let Some(exact) = exact {
                    // An independent construction builds the whole value.
                    TemplateReceivingEvidence::known(exact)
                } else if shares_declared_rank && let Some(output) = receiving_output {
                    // A transparent child of a stored fill shares its declared rank.
                    TemplateReceivingEvidence::known(
                        output
                            .unbounded(self.type_interner.environment_mut_for_derived_types())
                            .result_type(),
                    )
                } else {
                    nested_child_receiving(
                        receiving_output,
                        structural_control,
                        decision == ChildReceiver::Text,
                        retained_role,
                        self.type_interner.environment_mut_for_derived_types(),
                    )
                }
            },
        };

        let child_span = Some(self.token_stream.current_span());
        let child_construction = match Template::new_nested_template(
            self.token_stream,
            self.source_path,
            input.context,
            self.type_interner,
            self.expression_builder,
            self.const_values,
            parse_options,
            TemplatePathTables {
                string_table: self.string_table,
                path_fork: self.path_fork,
            },
        ) {
            Ok(construction) => construction,
            Err(TemplateError::DeferredConstruction(template)) => {
                use crate::compiler_frontend::ast::numeric_construction::{
                    DeferredExpression, DeferredExpressionSuffix,
                };
                use crate::compiler_frontend::type_coercion::parse_context::ExpectedType;
                let items = vec![ExpressionRpnItem::PendingNumericExpression {
                    expression: Box::new(DeferredExpression::Template(template)),
                    span: child_span,
                }];
                let evidence = if construction_context.retains_contributions() {
                    Some(retain_contribution_evidence(
                        input.context,
                        self.type_interner.environment_mut_for_derived_types(),
                        self.expression_builder,
                        &items,
                        ContributionPosition::Body,
                    )?)
                } else {
                    None
                };
                let node = construction_context.record_numeric_expression_intake(
                    input.context.numeric_domain_id(),
                    DeferredNumericExpression {
                        items,
                        expected: ExpectedType::Infer,
                        value_mode: ValueMode::ImmutableOwned,
                        suffix: DeferredExpressionSuffix::None,
                        span: child_span,
                    },
                    TemplateSegmentOrigin::Body,
                    None,
                    argument,
                )?;
                if let Some(evidence) = evidence {
                    construction_context.record_contribution(
                        node,
                        ContributionPosition::Body,
                        child_span,
                        evidence,
                    );
                }
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        let record_role = |construction_context: &mut TemplateConstructionContext,
                           node,
                           child_output: ConstructionOutput,
                           span|
         -> BodyParseResult<()> {
            let environment = self.type_interner.environment();
            let child_type = child_output.result_type();
            let parent_output = construction_context.output();
            if parent_output.is_none() {
                construction_context.record_contribution(
                    node,
                    ContributionPosition::Body,
                    span,
                    crate::compiler_frontend::ast::templates::tir::ContributionEvidence::Ready(
                        child_type,
                    ),
                );
            } else if !structural_control && !input.build_state.unbound_named_insert {
                let role = body_payload_role(
                    construction_context,
                    child_type,
                    MemberEvidence::Value,
                    environment,
                    input.context,
                    span,
                )?;
                if let Some(role) = role {
                    construction_context.set_ordered_role(node, role)?;
                }
            }
            Ok(())
        };
        let inherits_slot_contract = structural_control || retain_body_operand;
        let child_construction = match child_construction {
            NestedTemplate::Prepared(prepared) => prepared,
            NestedTemplate::Waiting(mut child) => {
                let span = child.finish.construction_span;
                let output = child.output()?;
                let structural =
                    child.is_insert() || matches!(child.kind(), TemplateType::Supplied(_));
                if !structural
                    && !inherits_slot_contract
                    && child.finish.construction_context.declares_receiver
                {
                    child.finish.construction_context.bind_slot_output(output);
                }
                let node = construction_context.retain_child(
                    child,
                    span,
                    inherits_slot_contract || structural,
                    TemplateSegmentOrigin::Body,
                );
                if structural {
                    return Ok(());
                }
                return record_role(construction_context, node, output, span);
            }
        };
        let child_template = child_construction.template;

        // The child was just constructed in this context's store. Read its
        // authoritative kind before mutating the construction context again.
        let (child_kind, child_output) = {
            let store = construction_context.store();
            store
                .get_template(child_template.tir_reference.root)
                .map(|template_ir| (template_ir.kind.clone(), template_ir.output))
                .ok_or_else(|| {
                    TemplateError::from(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Nested template kind was missing from the parser's owning TIR store.",
                    ))
                })?
        };

        if !construction_context.record_insert_carrier(
            child_template.tir_reference.root,
            TemplateSegmentOrigin::Body,
        )? {
            match &child_kind {
                TemplateType::SlotInsert(_) => {
                    construction_context.record_insert_contribution(
                        child_template.tir_reference.root,
                        None,
                        TemplateSegmentOrigin::Body,
                        child_template.span,
                    )?;
                }
                TemplateType::SlotDefinition(_) | TemplateType::Supplied(_) => {}
                _ => {
                    let node = construction_context.record_child_template(
                        &child_template.tir_reference,
                        TemplateSegmentOrigin::Body,
                        child_template.span,
                        inherits_slot_contract,
                    )?;
                    record_role(
                        construction_context,
                        node,
                        child_output,
                        child_template.span,
                    )?;
                }
            }
        }

        // The already-known child kind owns dispatch: control-flow children are
        // ordinary child templates recorded above, so no TIR search is needed.
        match &child_kind {
            TemplateType::String | TemplateType::StringFunction | TemplateType::SlotInsert(_) => {}

            TemplateType::Supplied(key) => {
                construction_context.record_supplied_guard(
                    *key,
                    &child_template.tir_reference,
                    child_template.span,
                )?;
                return Ok(());
            }

            TemplateType::SlotDefinition(slot_declaration) => {
                let slot =
                    construction_context.record_slot(slot_declaration, child_template.span)?;
                if let Some(parameter) = slot_declaration.parameter {
                    let binds_read = !input.build_state.unbound_named_insert
                        && self
                            .type_interner
                            .environment()
                            .is_option(parameter.type_id);
                    if binds_read {
                        let binding = interpolation_binding(
                            input.context,
                            self.string_table,
                            self.path_fork,
                        )?;
                        let item =
                            slot_item_binding(input.context, self.string_table, self.path_fork)?;
                        construction_context.mark_optional_read(slot, binding, item)?;
                    }
                    // An exact receiver keeps the option, and an unknown one decides later.
                    let present_payload = binds_read
                        .then(|| {
                            body_present_payload(
                                construction_context,
                                parameter.type_id,
                                self.type_interner.environment(),
                            )
                        })
                        .flatten();
                    if construction_context
                        .output()
                        .is_some_and(ConstructionOutput::is_text)
                        && construction_context.head_receiver.is_none()
                    {
                        validate_text_body_value(
                            present_payload.unwrap_or(parameter.type_id),
                            child_template.span,
                            self.type_interner.environment(),
                        )?;
                    }
                    if let Some(payload) = present_payload {
                        let role = body_payload_role(
                            construction_context,
                            payload,
                            MemberEvidence::Value,
                            self.type_interner.environment(),
                            input.context,
                            child_template.span,
                        )?;
                        let store = construction_context.store_handle();
                        if let Some(role) = role {
                            store.borrow_mut().set_ordered_role(slot, role)?;
                        }
                        store.borrow_mut().contribute_present_payload(
                            slot,
                            payload,
                            self.expression_builder,
                        )?;
                        let receiver = construction_context
                            .slot_argument(super::tir::SlotContributionPart::Separate)
                            .map(|argument| argument.output())
                            .or_else(|| construction_context.output());
                        if let Some(receiver) = receiver {
                            prepare_rebuilt_slot_loop_aggregate_wrapper(
                                &mut store.borrow_mut(),
                                &mut [slot],
                                receiver,
                            )?;
                        }
                        if construction_context.output().is_none() {
                            construction_context.record_contribution(
                                slot,
                                ContributionPosition::Body,
                                child_template.span,
                                ContributionEvidence::Ready(parameter.type_id),
                            );
                        }
                    } else if construction_context.keeps_read_boundary(parameter) {
                        record_role(
                            construction_context,
                            slot,
                            parameter.lane,
                            child_template.span,
                        )?;
                    } else {
                        self.check_expression_read(
                            input,
                            construction_context,
                            slot,
                            parameter.type_id,
                            child_template.span,
                        )?;
                    }
                }
                if let Some(default) = child_construction.retained_slot_default {
                    construction_context
                        .pending_declarations
                        .get_or_insert_default()
                        .retain_default(slot, slot_output, default);
                }
                return Ok(());
            }
        }

        // Ordinary nested child templates (String, SlotInsert) are fully
        // TIR-owned: `record_parser_tir_child_template` above recorded the
        // child reference in parser TIR, and the TIR fold/format/handoff
        // pipeline owns composition, folding, and runtime handoff.
        Ok(())
    }

    /// Checks that a value read directly in this body contributes its own type.
    ///
    /// WHY: the read stands for the one member its supply captured. That member already
    ///      carries its role, so the read only has to agree with what it joins.
    fn check_expression_read(
        &mut self,
        input: BodyParseInput<'_, '_>,
        construction: &mut TemplateConstructionContext,
        read: TemplateIrNodeId,
        type_id: TypeId,
        span: Option<SourceSpan>,
    ) -> BodyParseResult<()> {
        if input.build_state.unbound_named_insert {
            return Ok(());
        }
        let environment = self.type_interner.environment();
        match construction.output() {
            None => construction.record_contribution(
                read,
                ContributionPosition::Body,
                span,
                ContributionEvidence::Ready(type_id),
            ),
            Some(_) => {
                body_payload_role(
                    construction,
                    type_id,
                    MemberEvidence::Read,
                    environment,
                    input.context,
                    span,
                )?;
            }
        }
        Ok(())
    }

    /// A plain control's body belongs to the surrounding construction, so an
    /// earlier weak literal must not default before a later sibling is seen.
    fn parse_unresolved_structural_child(
        &mut self,
        parent_input: BodyParseInput<'_, '_>,
        parent: &mut TemplateConstructionContext,
    ) -> BodyParseResult<()> {
        let scope = parent_input.context;
        let span = Some(self.token_stream.current_span());
        let (mut child, mut build_state, mut stage) = if let Some(saved) = scope.directive_frame() {
            let DirectiveFrame::Body(frame) = saved else {
                return Err(DirectiveFrame::wrong_owner().into());
            };
            let BodyFrame::Child(saved) = *frame else {
                return Err(DirectiveFrame::wrong_owner().into());
            };
            *saved
        } else {
            let mut child = tir_only_body_construction_context(span, scope);
            child.inherited_slot_intake = parent.slot_intake().and_then(|cursor| {
                cursor.for_loose_argument(super::tir::SlotContributionPart::Separate)
            });
            child.join_wrapper(parent.wrapper());
            child.pending_member = parent.pending_member;
            child.pending_declarations = parent.pending_declarations.clone();
            child.head_declarations = parent.head_declarations.clone();
            (child, TemplateBuildState::new(), ChildStage::Head)
        };
        let parsed = (|| -> BodyParseResult<_> {
            let mode = if matches!(stage, ChildStage::Head) {
                let head = parse_template_head(
                    self.token_stream,
                    TemplateHeadParseRequest {
                        context: scope,
                        type_interner: self.type_interner,
                        expression_builder: self.expression_builder,
                        const_values: self.const_values,
                        build_state: &mut build_state,
                        construction_context: &mut child,
                        control_flow_validation: self.control_flow_validation,
                        string_table: self.string_table,
                        path_fork: self.path_fork,
                        opening_span: span,
                        single_expression_child: false,
                        position: TemplatePosition::BodyChild {
                            ordered_scalar: false,
                            text_body_interpolation: false,
                            retain_body_operand: false,
                        },
                    },
                )?;
                if matches!(build_state.kind, TemplateType::Supplied(_)) {
                    child.declares_receiver = true;
                }
                // Independent render scratch drains its own queue, never a
                // shared parent's queue. A suspended body resumes this cut.
                if (child.head_routes_to_text_slot()
                    || child.declares_receiver
                        && build_state.style.ordered_output_restriction().is_some())
                    && let Some(prefix) = parent.child_declarations()
                {
                    child.head_declarations = Some(prefix);
                    if parent.pending_declarations.is_some() {
                        child.pending_declarations = None;
                    }
                }
                stage = ChildStage::Body;
                head.body_mode
            } else {
                TemplateBodyParseMode::Normal
            };
            let guard = match build_state.kind {
                TemplateType::Supplied(key) => Some(key),
                _ => None,
            };
            let formatted_guard =
                guard.is_some() && build_state.style.ordered_output_restriction().is_some();
            let authored_empty =
                guard.is_some() && self.token_stream.current_tag() == TokenTag::TEMPLATE_CLOSE;
            if let ChildStage::Finish(end) = stage {
                self.token_stream.set_position(end)?;
            } else {
                let (mode, suspended) = self.resume_control(mode, scope);
                match mode {
                    TemplateBodyParseMode::If(input) => {
                        self.parse_if_body(&mut build_state, &mut child, *input, suspended)?
                    }
                    TemplateBodyParseMode::Loop(input) => {
                        self.parse_loop_body(&mut build_state, &mut child, *input, suspended)?
                    }
                    TemplateBodyParseMode::Normal if guard.is_some() => {
                        if formatted_guard {
                            child.set_output(ConstructionOutput::Text);
                            if authored_empty {
                                record_selected_empty(
                                    &mut child,
                                    ConstructionOutput::Text,
                                    self.type_interner.environment(),
                                    self.expression_builder,
                                    self.const_values,
                                    self.string_table,
                                )?;
                            }
                        }
                        self.parse_content(
                            BodyParseInput {
                                context: scope,
                                build_state: &build_state,
                                unwrapped_control: None,
                            },
                            &mut child,
                            TemplateBodyEndPolicy::RequireClose,
                        )?;
                    }
                    TemplateBodyParseMode::Normal => {
                        return Err(InfrastructureFailure::internal(
                    crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                    "classified template control parsed without a control suffix",
                )
                .into());
                    }
                }
            }
            let independent = child.head_routes_to_text_slot() || formatted_guard;
            if independent {
                stage = ChildStage::Finish(self.token_stream.position());
                complete_inference(
                    &mut child,
                    DeferredExpressionServices {
                        context: scope,
                        type_interner: self.type_interner,
                        expression_builder: self.expression_builder,
                        const_values: self.const_values,
                        string_table: self.string_table,
                        path_fork: self.path_fork,
                    },
                )?;
            }
            Ok((guard, authored_empty, independent))
        })();
        let (guard, authored_empty, independent) = match parsed {
            Err(TemplateError::DirectiveOperand(mut wait)) => {
                wait.frames
                    .push(DirectiveFrame::Body(Box::new(BodyFrame::Child(Box::new(
                        (child, build_state, stage),
                    )))));
                return Err(TemplateError::DirectiveOperand(wait));
            }
            result => result?,
        };
        if independent {
            let finish = TemplateFinish {
                construction_context: child,
                build_state,
                construction_span: span,
                control_flow_validation: self.control_flow_validation,
                preparation_mode: TemplatePreparationMode::Value,
                complete_independent_body: false,
                structural_child: true,
            };
            let node = if finish.construction_context.waits_for_head() {
                parent.retain_child(
                    Box::new(PendingChild::new(finish, scope)),
                    span,
                    guard.is_some(),
                    TemplateSegmentOrigin::Body,
                )
            } else {
                let prepared = finish_template(
                    finish,
                    DeferredExpressionServices {
                        context: scope,
                        type_interner: self.type_interner,
                        expression_builder: self.expression_builder,
                        const_values: self.const_values,
                        string_table: self.string_table,
                        path_fork: self.path_fork,
                    },
                )?;
                let template = prepared.template;
                if let Some(key) = guard {
                    return Ok(parent.record_supplied_guard(key, &template.tir_reference, span)?);
                }
                parent.record_child_template(
                    &template.tir_reference,
                    TemplateSegmentOrigin::Body,
                    span,
                    false,
                )?
            };
            parent.record_contribution(
                node,
                ContributionPosition::Body,
                span,
                crate::compiler_frontend::ast::templates::tir::ContributionEvidence::Ready(
                    self.type_interner.environment().builtins().string,
                ),
            );
        } else {
            parent.inherit_child_slots(&mut child, guard);
            merge_control_evidence(parent, &mut child);
            parent.append_inferred_structural_child(
                guard,
                child,
                authored_empty,
                (guard.is_none() && parent.head_receiver.is_some()).then_some(build_state.style),
            );
        }
        Ok(())
    }

    // Only fresh values can use a later receiver. References and structural
    // applications must expose their own type and slot facts during intake.
    fn needs_receiver(
        &mut self,
        context: &ScopeContext,
        mut start: usize,
    ) -> Result<bool, InfrastructureFailure> {
        loop {
            start = self.token_stream.after_newlines(start);
            let Some(token) = self.token_stream.token_ref_at(start) else {
                return Ok(false);
            };
            match token.tag() {
                TokenTag::OPEN_PARENTHESIS => start += 1,
                TokenTag::CAST | TokenTag::NONE_LITERAL | TokenTag::NUMERIC_LITERAL => {
                    return Ok(true);
                }
                TokenTag::TEMPLATE_HEAD => {
                    let mut head =
                        crate::compiler_frontend::utilities::token_scan::classify_ast_bracket_at(
                            self.token_stream,
                            start,
                        );
                    // A retained operand waits when its completion classifies it.
                    let _pending = super::tir::resolve_wrapper_application(
                        &mut head,
                        self.token_stream,
                        start,
                        self.string_table,
                        super::template_head_parser::TemplateHeadLookup {
                            context,
                            expression_builder: self.expression_builder,
                            const_values: self.const_values,
                            path_fork: self.path_fork,
                            environment: self.type_interner.environment(),
                        },
                    )?;
                    return Ok(!head.is_structural());
                }
                _ => return Ok(false),
            }
        }
    }

    fn parse_body_interpolation(
        &mut self,
        input: BodyParseInput<'_, '_>,
        construction: &mut TemplateConstructionContext,
        empty: bool,
        routed: Option<super::tir::RoutedSlotArgument>,
        structural_insert: Option<(
            super::tir::StructuralInsertOperand,
            Option<super::tir::SlotIntakeCursor>,
        )>,
    ) -> BodyParseResult<()> {
        let span = Some(self.token_stream.current_span());
        let output = construction.output();
        let retain_fixed_child = matches!(
            routed.map(|slot| slot.output()),
            Some(ConstructionOutput::FixedText(_))
        );
        let awaiting_route = input.build_state.unbound_named_insert
            || construction.is_ordered()
                && input.build_state.ordered_insert_has_restricted_directive();
        let receiver = if structural_insert.is_some() || awaiting_route && !empty {
            None
        } else {
            match routed {
                Some(argument) => argument
                    .literal_receiver(self.type_interner.environment_mut_for_derived_types()),
                None => match construction.output_hint().map(|output| {
                    output.unbounded(self.type_interner.environment_mut_for_derived_types())
                }) {
                    Some(ConstructionOutput::Ordered {
                        collection_type,
                        element_type,
                    }) => Some(OrderedLiteralReceiver {
                        store: element_type,
                        splice: collection_type,
                        named_slot: false,
                    }),
                    _ => None,
                },
            }
        };
        self.token_stream.advance();
        self.token_stream.skip_newlines();
        if empty && (output.is_none() || input.build_state.unbound_named_insert) {
            self.token_stream.advance();
            if output.is_none() {
                construction.record_unresolved_empty_child(TemplateSegmentOrigin::Body, span);
            }
            return Ok(());
        }
        let expression = if empty {
            // The caller rejects empty children in plain text. Without an
            // output the empty child was deferred above, so this receiver is typed.
            let environment = self.type_interner.environment();
            let empty_type = if let Some(exact) = routed.and_then(|argument| argument.exact_type())
            {
                unwrap_option_layers(exact, environment)
            } else {
                let receiver = receiver.expect("typed empty body child needs a literal receiver");
                if routed.is_some() {
                    receiver.empty_collection_target(environment)
                } else {
                    receiver.store
                }
            };
            Ok(empty_body_element(
                empty_type,
                span,
                environment,
                self.expression_builder,
                self.const_values,
                self.string_table,
            )?)
        } else {
            let environment = self.type_interner.environment();
            let mut expected = if structural_insert.is_some() || awaiting_route {
                crate::compiler_frontend::type_coercion::parse_context::ExpectedType::Infer
            } else {
                construction.interpolation_expected_type(environment)
            };
            let receiver = receiver.map(OrderedLiteralContext::Ready).or_else(|| {
                if structural_insert.is_some() || awaiting_route {
                    return None;
                }
                construction
                    .slot_intake()?
                    .pending_member(input.context)
                    .map(OrderedLiteralContext::PendingMember)
            });
            let mut cast_target = match receiver {
                Some(OrderedLiteralContext::Ready(receiver)) =>
                    crate::compiler_frontend::type_coercion::parse_context::cast_target_context_for_type_id(
                        receiver.store, environment, self.string_table, self.path_fork,
                    ),
                Some(OrderedLiteralContext::PendingMember(member) | OrderedLiteralContext::PendingScalar(member)) =>
                    CastTargetContext::Target(CastDestination::PendingOrderedEntry(member)),
                None => routed.map_or(CastTargetContext::None, |argument| {
                    argument.cast_target(environment, self.string_table, self.path_fork)
                }),
            };
            let mut parse = ExpressionParseInput::ordinary(
                ExpressionParseResources {
                    token_stream: self.token_stream,
                    scope_context: input.context,
                    type_interner: self.type_interner,
                    expression_builder: self.expression_builder,
                    const_values: self.const_values,
                    value_mode: &ValueMode::ImmutableOwned,
                    expected_type: &mut expected,
                    cast_target_context: &mut cast_target,
                    string_table: self.string_table,
                    path_fork: self.path_fork,
                },
                false,
            )
            .with_numeric_deferral_owner();
            parse.ordered_literal_receiver = receiver;
            parse.stored_template_use = StoredTemplateUse::BODY_INTERPOLATION;
            parse.structural_insert = structural_insert
                .as_ref()
                .map(|(insert, intake)| (*insert, intake.as_ref()));
            if parse.structural_insert.is_some() {
                parse.head_construction = Some(construction);
            }
            if matches!(parse.structural_insert, Some((_, None))) {
                parse.construction_receiver = output.map(|output| {
                    output
                        .unbounded(parse.type_interner.environment_mut_for_derived_types())
                        .result_type()
                });
            }
            if output.is_none() {
                parse.numeric_retention = NumericFragmentRetention::LiteralRecipe;
            }
            create_expression_with_trailing_newline_policy(parse).map_err(|error| {
                super::tir::RoutedSlotArgument::translate_literal_mismatch(
                    routed,
                    error,
                    input.context,
                )
            })
        };
        let expression = match expression {
            Ok(expression) => Ok(expression),
            Err(error) => Err(error.take_numeric_deferral("an ordered body contribution")?),
        };
        // A retained fragment leaves its trailing layout to the caller.
        self.token_stream.skip_newlines();
        if self.token_stream.current_tag() != TokenTag::TEMPLATE_CLOSE {
            return Err(templates::missing_closing_bracket(
                Some(self.token_stream.current_span()),
                span,
            )
            .into());
        }
        self.token_stream.advance();
        let expression = match expression {
            Ok(expression) => expression,
            Err(deferral) => {
                if let Some(child) =
                    super::create_template_node::take_structural_operand(&deferral.items)
                {
                    construction.retain_child(
                        child,
                        deferral.span.or(span),
                        true,
                        TemplateSegmentOrigin::Body,
                    );
                    return Ok(());
                }
                let evidence = if construction.retains_contributions() {
                    Some(retain_contribution_evidence(
                        input.context,
                        self.type_interner.environment_mut_for_derived_types(),
                        self.expression_builder,
                        &deferral.items,
                        ContributionPosition::Body,
                    )?)
                } else {
                    None
                };
                let contribution_span = deferral.span.or(span);
                let node = construction.record_numeric_expression_intake(
                    input.context.numeric_domain_id(),
                    DeferredNumericExpression {
                        items: deferral.items,
                        expected: deferral.expected,
                        value_mode: ValueMode::ImmutableOwned,
                        suffix: deferral.suffix,
                        span: deferral.span.or(span),
                    },
                    TemplateSegmentOrigin::Body,
                    None,
                    routed,
                )?;
                let binding =
                    interpolation_binding(input.context, self.string_table, self.path_fork)?;
                construction.mark_interpolation(node, binding)?;
                let node = if retain_fixed_child {
                    construction.retain_interpolation_child(node, span)?
                } else {
                    node
                };
                if let Some(evidence) = evidence {
                    construction.record_contribution(
                        node,
                        ContributionPosition::Body,
                        contribution_span,
                        evidence,
                    );
                }
                return Ok(());
            }
        };
        let expression = crate::compiler_frontend::ast::templates::template_head_parser::resolve_eager_ordered_constant_reference(
            expression, input.context, self.expression_builder, self.const_values, self.path_fork,
        )?;
        let expression = materialize_constant_template_expression(
            expression,
            input.context,
            self.expression_builder,
            self.const_values,
            self.string_table,
            self.path_fork,
            self.type_interner.environment(),
            span,
        )?;
        let expression = self.expression_builder.view_owned(expression)?;
        let contribution_span = expression.span().or(span);
        if let ExpressionOperationView::Template(template) = expression.operation()
            && matches!(
                construction
                    .store()
                    .stored_template_kind(template.tir_reference),
                Some(super::template::StoredTemplateKind::Insert)
            )
        {
            construction.record_insert_contribution(
                template.tir_reference.root,
                None,
                TemplateSegmentOrigin::Body,
                contribution_span,
            )?;
            return Ok(());
        }
        if structural_insert.is_some()
            && let ExpressionOperationView::Template(template) = expression.operation()
            && construction
                .record_insert_carrier(template.tir_reference.root, TemplateSegmentOrigin::Body)?
        {
            return Ok(());
        }
        let contributed = expression.require_single(ValueReceiverContext::TemplateInterpolation)?;
        let environment = self.type_interner.environment();
        let fixed_slot = routed.filter(|_| retain_fixed_child);
        let present_payload = if awaiting_route {
            None
        } else if let Some(argument) = fixed_slot {
            argument.present_payload(contributed, environment)
        } else {
            body_present_payload(construction, contributed, environment)
        };
        let accepted = present_payload.unwrap_or(contributed);
        let role = if awaiting_route {
            None
        } else if let Some(argument) = fixed_slot {
            // The retained boundary renders text, but the slot accepts or
            // rejects the selected operand, even if it only tests presence.
            argument.contribution_role(accepted, environment, input.context, contribution_span)?
        } else {
            body_payload_role(
                construction,
                accepted,
                MemberEvidence::Value,
                environment,
                input.context,
                contribution_span,
            )?
        };
        let node = construction.record_dynamic_expression(
            expression.id(),
            TemplateSegmentOrigin::Body,
            role,
            contribution_span,
            false,
        );
        let binding = interpolation_binding(input.context, self.string_table, self.path_fork)?;
        construction.mark_interpolation(node, binding)?;
        if let Some(payload) = present_payload {
            construction
                .store_handle()
                .borrow_mut()
                .contribute_present_payload(node, payload, self.expression_builder)?;
        }
        let node = if retain_fixed_child {
            construction.retain_interpolation_child(node, span)?
        } else {
            node
        };
        if output.is_none() {
            construction.record_contribution(
                node,
                ContributionPosition::Body,
                contribution_span,
                ContributionEvidence::Ready(contributed),
            );
        }
        Ok(())
    }
}

pub(super) fn raw_text_in_ordered_body(span: Option<SourceSpan>) -> TemplateError {
    templates::invalid_template_structure(
        InvalidTemplateStructureReason::OrderedConstruction {
            restriction: OrderedConstructionRestriction::RawText,
        },
        span,
    )
    .into()
}

/// The present payload of an optional body value, under the receiver `body_payload_role` asks.
fn body_present_payload(
    construction: &TemplateConstructionContext,
    type_id: TypeId,
    environment: &TypeEnvironment,
) -> Option<TypeId> {
    if construction.head_receiver.is_some() {
        return None;
    }
    match construction.slot_argument(super::tir::SlotContributionPart::Separate) {
        Some(argument) => argument.present_payload(type_id, environment),
        None => construction.output()?.present_payload(type_id, environment),
    }
}

pub(super) fn body_payload_role(
    construction: &TemplateConstructionContext,
    type_id: TypeId,
    evidence: MemberEvidence,
    environment: &TypeEnvironment,
    scope: &ScopeContext,
    span: Option<SourceSpan>,
) -> BodyParseResult<Option<OrderedContributionRole>> {
    if construction.head_receiver.is_some() {
        // Final routing owns the grouping and compatibility check for these nodes.
        return Ok(None);
    }
    if let Some(argument) = construction.slot_argument(super::tir::SlotContributionPart::Separate) {
        return argument.member_role(type_id, evidence, environment, scope, span);
    }
    if let Some(output @ ConstructionOutput::Ordered { .. }) = construction.output() {
        let role = output
            .contribution_role(
                type_id,
                evidence,
                ContributionPosition::Body,
                environment,
                scope,
                span,
            )
            .map_err(|error| with_spread_witness(error, construction.first_spread_witness))?;
        return Ok(Some(role));
    }
    Ok(None)
}

pub(super) fn empty_body_element(
    element_type: TypeId,
    span: Option<SourceSpan>,
    environment: &TypeEnvironment,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
) -> BodyParseResult<OwnedExpr> {
    if environment.collection_shape(element_type).is_none() {
        return Err(types_borrows_targets::empty_literal_error(
            types_borrows_targets::EmptyLiteralProblem::MissingType,
            span,
        )
        .into());
    }
    let payload = if element_type == builtin_type_ids::STRING {
        ConstValuePayload::String(ConstStringValue::Text(string_table.intern("")))
    } else {
        ConstValuePayload::Collection(Vec::new())
    };
    let constant = const_values.insert_resolved(element_type, payload, span)?;
    Ok(expression_builder.constant(constant, element_type, span, ValueMode::ImmutableOwned)?)
}

pub(super) fn complete_inference(
    construction: &mut TemplateConstructionContext,
    mut services: DeferredExpressionServices<'_, '_>,
) -> BodyParseResult<()> {
    let output = select_inferred_output(construction, &mut services, None)?;
    if construction.waits_for_head() {
        return Ok(());
    }
    complete_declarations(construction, Some(output), &mut services)?;
    for entry in std::mem::take(&mut construction.contributions) {
        hint_contribution(&entry, output, &mut services);
        complete_contribution(construction, output, entry, false, None, &mut services)?;
    }
    finish_inferred_structural_children(construction, output, services)
}

pub(super) fn select_inferred_output(
    construction: &mut TemplateConstructionContext,
    services: &mut DeferredExpressionServices<'_, '_>,
    mut retained_failure: Option<(usize, ExpressionParseError)>,
) -> BodyParseResult<ConstructionOutput> {
    let scope = services.context;
    let type_interner = &mut *services.type_interner;
    if construction.output().is_none() {
        construction.inferred_element = None;
        for index in 0..construction.contributions.len() {
            if let Some((_, error)) = retained_failure.take_if(|(failed, _)| *failed == index) {
                return Err(error.into());
            }
            let entry = construction.contributions[index];
            let exact = match entry.evidence {
                ContributionEvidence::Ready(type_id) => Some(type_id),
                ContributionEvidence::Retained {
                    exact_type, weak, ..
                } => {
                    if let Some(weak) = weak {
                        construction.weak_numeric_family = Some(
                            construction
                                .weak_numeric_family
                                .map_or(weak, |prior| prior.merge(weak)),
                        );
                    }
                    exact_type
                }
                ContributionEvidence::Empty => None,
            };
            if let Some(exact) = exact {
                let element = contribution_element_type(
                    entry.position,
                    exact,
                    entry.span,
                    type_interner.environment(),
                )?;
                if construction.first_spread_witness.is_some()
                    && let Some((prior, prior_span)) = construction.inferred_element
                    && prior != element
                {
                    let environment = type_interner.environment();
                    let (expected, found) = if prior == environment.builtins().char
                        && entry.position == ContributionPosition::Spread
                    {
                        (environment.builtins().string, exact)
                    } else if entry.position == ContributionPosition::Body {
                        (prior, exact)
                    } else {
                        (prior, element)
                    };
                    return Err(with_spread_witness(
                        types_borrows_targets::type_mismatch(
                            expected,
                            found,
                            TypeMismatchContext::CollectionElement,
                            entry.span,
                        )
                        .into(),
                        prior_span,
                    ));
                }
                construction.add_element_evidence(element, entry.span)?;
            }
        }
    }
    if construction.output().is_none() {
        let element_type = construction
            .inferred_element
            .map(|(element, _)| element)
            .or_else(|| {
                construction
                    .weak_numeric_family
                    .map(|family| family.default_type_id())
            });
        let Some(element_type) = element_type else {
            // Mandatory operands are still checked without lending them a guessed type.
            complete_declarations(construction, None, services)?;
            if let Some(entry) = construction
                .contributions
                .iter()
                .find(|entry| matches!(entry.evidence, ContributionEvidence::Empty))
            {
                return Err(types_borrows_targets::empty_literal_error(
                    types_borrows_targets::EmptyLiteralProblem::MissingType,
                    entry.span,
                )
                .into());
            }
            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::OrderedConstruction {
                    restriction: OrderedConstructionRestriction::MissingEvidence,
                },
                construction.span(),
            )
            .into());
        };
        let environment = type_interner.environment_mut_for_derived_types();
        if let Some(TypeDefinition::GenericParameter(parameter)) = environment.get(element_type)
            && let (Some(facts), Some(span)) = (&scope.generic_construction, construction.span())
        {
            facts.record_inferred_element(span, parameter.id, environment)?;
        }
        if element_type == environment.builtins().char
            && let Some(family) = construction.weak_numeric_family
        {
            if construction.first_spread_witness.is_some()
                && let Some((_, char_witness)) = construction.inferred_element
                && let Some((numeric_index, numeric)) = construction
                    .contributions
                    .iter()
                    .enumerate()
                    .find(|(_, entry)| {
                        matches!(
                            entry.evidence,
                            ContributionEvidence::Retained { weak: Some(_), .. }
                        )
                    })
            {
                let numeric_before_char = construction
                    .contributions
                    .iter()
                    .skip(numeric_index + 1)
                    .any(|entry| entry.span == char_witness);
                let numeric_type = family.default_type_id();
                let (expected, found, primary, related) = if numeric_before_char {
                    (numeric_type, element_type, char_witness, numeric.span)
                } else {
                    (element_type, numeric_type, numeric.span, char_witness)
                };
                return Err(with_spread_witness(
                    types_borrows_targets::type_mismatch(
                        expected,
                        found,
                        TypeMismatchContext::CollectionElement,
                        primary,
                    )
                    .into(),
                    related,
                ));
            }
            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::OrderedConstruction {
                    restriction: OrderedConstructionRestriction::ConflictingEvidence,
                },
                construction.span(),
            )
            .into());
        }
        construction.set_output(ConstructionOutput::from_inferred_element(
            element_type,
            environment,
        ));
    }

    construction.output().ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "construction completion left no receiver",
        )
        .into()
    })
}

pub(super) fn complete_declarations(
    construction: &TemplateConstructionContext,
    output: Option<ConstructionOutput>,
    services: &mut DeferredExpressionServices<'_, '_>,
) -> BodyParseResult<()> {
    // Head applications consume their receiver. Only slots that survive to
    // this operand's body establish an enclosing declaration prerequisite.
    if let Some(earlier) = &construction.head_declarations
        && earlier.carries_slots
        && construction.declares_receiver
    {
        earlier.complete(output, services)?;
    }
    if let Some(local) = &construction.pending_declarations {
        local.complete(output, services)?;
    }
    Ok(())
}

/// Raw aggregate leaves need the selected element before their operand resolves.
/// A numeric interpolation hint alone does not supply a collection destination.
pub(super) fn hint_contribution(
    entry: &ConstructionContribution,
    output: ConstructionOutput,
    services: &mut DeferredExpressionServices<'_, '_>,
) {
    let environment = services.type_interner.environment();
    if let ContributionEvidence::Retained {
        weak: Some(_),
        element_shape,
        ..
    } = entry.evidence
        && let Some(element) = output
            .interpolation_expected_type(environment)
            .literal_destination_type_id()
    {
        register_open_literal_shape_hint(
            &mut services.context.numeric_state_mut(),
            environment,
            element_shape,
            element,
            entry.span,
        );
    }
}

pub(super) fn complete_contribution(
    construction: &mut TemplateConstructionContext,
    output: ConstructionOutput,
    entry: ConstructionContribution,
    routed: bool,
    replayed: Option<(NumericTemplateIntakeSiteId, ExprId, bool)>,
    services: &mut DeferredExpressionServices<'_, '_>,
) -> BodyParseResult<()> {
    use crate::compiler_frontend::ast::statements::numeric_body_completion::{
        install_completed_template_expression, install_template_contribution_role,
        wrap_routed_operand,
    };
    let environment = services.type_interner.environment();
    let node = entry.node;
    let span = entry.span;
    if matches!(entry.evidence, ContributionEvidence::Empty) {
        let ConstructionOutput::Ordered {
            element_type,
            collection_type,
        } = output
        else {
            return Err(types_borrows_targets::empty_literal_error(
                types_borrows_targets::EmptyLiteralProblem::MissingType,
                span,
            )
            .into());
        };
        let target = if routed {
            OrderedLiteralReceiver {
                store: element_type,
                splice: collection_type,
                named_slot: false,
            }
            .empty_collection_target(environment)
        } else {
            element_type
        };
        let value = empty_body_element(
            target,
            span,
            environment,
            services.expression_builder,
            services.const_values,
            services.string_table,
        )?;
        let origin = if entry.position == ContributionPosition::Head {
            TemplateSegmentOrigin::Head
        } else {
            TemplateSegmentOrigin::Body
        };
        services
            .context
            .template_ir_store
            .borrow_mut()
            .install_expression(node, origin, value.id())?;
        if routed {
            return Ok(());
        }
        install_template_contribution_role(
            services.context,
            environment,
            node,
            element_type,
            output,
            entry.position,
            span,
            construction.first_spread_witness,
            false,
            services.expression_builder,
        )?;
        return Ok(());
    }
    if let Some((site, value, true)) = replayed {
        let expression = services.expression_builder.view(value)?;
        let ExpressionOperationView::Template(template) = expression.operation() else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a structural child did not complete to a template",
            )
            .into());
        };
        let mut store = services.context.template_ir_store.borrow_mut();
        store.install_completed_numeric_intake(site, value, None)?;
        store.install_child(node, &template.tir_reference, false)?;
        drop(store);
        if !routed {
            install_template_contribution_role(
                services.context,
                environment,
                node,
                expression.value_type_id()?,
                output,
                entry.position,
                span,
                construction.first_spread_witness,
                true,
                services.expression_builder,
            )?;
        }
        return Ok(());
    }
    if routed {
        // The completed slot schema owns compatibility and store/splice
        // selection, even for an unused presence-only argument.
        if let Some((site, value, _)) = replayed {
            services
                .context
                .template_ir_store
                .borrow_mut()
                .install_completed_numeric_intake(site, value, None)?;
        }
        return Ok(());
    }
    let witness = construction.first_spread_witness;
    // An unresolved head operand precedes any slot receiver discovered later in the head.
    let text_body_interpolation =
        entry.position == ContributionPosition::Body || construction.text_body_interpolation;
    if replayed.is_none()
        && let ContributionEvidence::Ready(type_id) = entry.evidence
    {
        install_template_contribution_role(
            services.context,
            environment,
            node,
            type_id,
            output,
            entry.position,
            span,
            witness,
            text_body_interpolation,
            services.expression_builder,
        )?;
        return Ok(());
    }
    let store = construction.store_handle();
    let expected = output.interpolation_expected_type(environment);
    // A receiver adopted after intake owes the same direct-origin constraint
    // as an explicitly typed interpolation. Updating the eventual replay type
    // alone is too late: the enclosing body defaults its bindings first.
    if replayed.is_none()
        && matches!(
            entry.evidence,
            ContributionEvidence::Retained {
                needs_replay: true,
                ..
            }
        )
        && let Some(receiver) = expected.literal_destination_type_id()
        && let Some(items) = store.borrow().retained_expression_operand(node)
    {
        register_direct_receiver_witness(
            services.context,
            environment,
            services.expression_builder,
            items,
            receiver,
            false,
        )?;
    }
    let intake = store.borrow_mut().resolve_expression_intake_receiver(
        node,
        expected,
        output,
        witness,
        text_body_interpolation,
    )?;
    let (site, expression) = if let Some((site, value, _)) = replayed {
        (site, value)
    } else if let Some(intake) = intake {
        let mut expression = intake.expression;
        let value = evaluate_expression(
            services.context,
            expression.items,
            services.type_interner,
            services.expression_builder,
            services.const_values,
            &mut expression.expected,
            TypeMismatchContext::CollectionElement,
            &expression.value_mode,
            services.string_table,
            services.path_fork,
        )
        .map_err(ExpressionParseError::from)?;
        (intake.site, value.id())
    } else {
        return Ok(());
    };
    let expression = wrap_routed_operand(
        services.context,
        services.type_interner.environment(),
        services.expression_builder,
        node,
        services.expression_builder.own(expression),
    )?;
    install_completed_template_expression(
        services.context,
        services.type_interner.environment(),
        services.expression_builder,
        expression,
        node,
        site,
    )?;
    Ok(())
}

pub(super) fn finish_inferred_structural_children(
    construction: &mut TemplateConstructionContext,
    output: ConstructionOutput,
    services: DeferredExpressionServices<'_, '_>,
) -> BodyParseResult<()> {
    let DeferredExpressionServices {
        context: scope,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        ..
    } = services;
    if !construction.pending_control_bodies.is_empty() {
        construction.finish_inferred_bodies(
            output.unbounded(type_interner.environment_mut_for_derived_types()),
        )?;
    }
    for InferredStructuralChild {
        root,
        mut child,
        authored_empty,
        is_guard,
        boundary_style,
    } in std::mem::take(&mut construction.inferred_structural_children)
    {
        child.set_output(output);
        if child.control_flow_node_id().is_some() {
            prepare_control_flow_render_units(
                &child,
                ControlFlowRenderUnitRequest {
                    allow_runtime_plans: false,
                    style: &Style::default(),
                    context: scope,
                    expression_builder,
                    const_values,
                    string_table,
                    environment: type_interner.environment_mut_for_derived_types(),
                },
            )?;
        } else if authored_empty {
            record_selected_empty(
                &mut child,
                output,
                type_interner.environment(),
                expression_builder,
                const_values,
                string_table,
            )?;
        }
        child.install_inferred_structural_child(root, output)?;
        if output.is_text() && is_guard {
            let formatted = format_tir_body_root(
                root,
                &Style::default(),
                scope,
                expression_builder,
                const_values,
                string_table,
            )?;
            construction.install_formatted_inferred_body(root, formatted)?;
        }
        if let Some(style) = boundary_style {
            construction.retain_inferred_control_boundary(root, output, style)?;
        }
    }
    Ok(())
}

pub(super) fn record_selected_empty(
    construction: &mut TemplateConstructionContext,
    output: ConstructionOutput,
    environment: &TypeEnvironment,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
) -> BodyParseResult<()> {
    let span = construction.span();
    if output.is_ordered() {
        let empty = empty_body_element(
            output.result_type(),
            span,
            environment,
            expression_builder,
            const_values,
            string_table,
        )?;
        construction.record_dynamic_expression(
            empty.id(),
            TemplateSegmentOrigin::Body,
            Some(OrderedContributionRole::SpliceElements),
            span,
            false,
        );
    } else {
        construction.record_text(string_table.intern(""), 0, span);
    }
    Ok(())
}

fn tir_only_body_construction_context(
    span: Option<SourceSpan>,
    context: &ScopeContext,
) -> TemplateConstructionContext {
    TemplateConstructionContext::new(context.template_ir_store.clone(), span)
        .with_numeric_policy(context.numeric_policy.get())
}

fn inherit_control_body_output(
    parent: &mut TemplateConstructionContext,
    body: &mut TemplateConstructionContext,
) {
    body.join_wrapper(parent.wrapper());
    body.pending_member = parent.pending_member;
    body.head_declarations = parent.head_declarations.clone();
    body.pending_declarations = parent.pending_declarations.clone();
    body.inherited_slot_output = parent.inherited_slot_output;
    body.retain_text_slot_operands = parent.retain_text_slot_operands;
    if let Some(output) = parent.output() {
        body.set_output(output);
        body.first_spread_witness = parent.first_spread_witness;
    }
}

fn merge_control_evidence(
    parent: &mut TemplateConstructionContext,
    body: &mut TemplateConstructionContext,
) {
    parent.raw_body_text |= body.raw_body_text;
    body.head_declarations = None;
    parent.contributions.append(&mut body.contributions);
    // Shared controls borrow the parent's queue. The first pending
    // declaration can also occur inside the control itself.
    if parent.pending_declarations.is_none() {
        parent.pending_declarations = body.pending_declarations.take();
    }
    parent
        .inferred_structural_children
        .append(&mut body.inferred_structural_children);
    parent
        .pending_control_bodies
        .append(&mut body.pending_control_bodies);
}

pub(super) fn contribution_element_type(
    position: ContributionPosition,
    type_id: TypeId,
    span: Option<SourceSpan>,
    environment: &TypeEnvironment,
) -> BodyParseResult<TypeId> {
    match position {
        ContributionPosition::Head => Ok(type_id),
        ContributionPosition::Body => Ok(environment
            .collection_element_type(type_id)
            .unwrap_or(type_id)),
        ContributionPosition::Spread => {
            environment.collection_element_type(type_id).ok_or_else(|| {
                crate::compiler_frontend::ast::templates::tir::spread_operand_error(
                    type_id, false, span,
                )
            })
        }
    }
}

/// A body witness opens exactly one level. Inferred Char is not permission to
/// format typed operands that disagree with this element evidence.
/// Resolve the semantic result, not the spelling of the recipe's numeric leaves.
pub(super) fn retain_contribution_evidence(
    scope: &ScopeContext,
    environment: &mut TypeEnvironment,
    expressions: &AstExpressionBuilder,
    items: &[ExpressionRpnItem],
    position: ContributionPosition,
) -> BodyParseResult<ContributionEvidence> {
    let shape = fragment_shape(scope, environment, items, expressions)?;
    let mut state = scope.numeric_state_mut();
    let element_shape = match (position, state.shape(shape)) {
        (
            ContributionPosition::Body | ContributionPosition::Spread,
            KnownShape::Collection { element, .. },
        ) => element,
        _ => shape,
    };
    // A closed aggregate still owns numeric positions, but can select its shape
    // before replay. Pending bindings and call results must wait for the body.
    let aggregate = independent_aggregate(items);
    let weak = if let KnownShape::Numeric(class) = state.shape(element_shape)
        && merged_receiver_type(&mut state, class)?.is_none()
        && !state.class_is_forward(class)
        && (aggregate || items.iter().all(item_is_literal_recipe_shape))
    {
        Some(state.class_family(class))
    } else {
        None
    };
    let exact_type = if weak.is_some() {
        None
    } else if aggregate {
        Some(materialise_known_shape(&mut state, environment, shape)?)
    } else {
        exact_shape_type(&mut state, environment, shape)?
    };
    Ok(ContributionEvidence::Retained {
        element_shape,
        exact_type,
        weak,
        needs_replay: weak.is_none()
            && !aggregate
            && (exact_type.is_none() || items_contain_unresolvable_numeric(items)),
    })
}

fn independent_aggregate(items: &[ExpressionRpnItem]) -> bool {
    fn independent(entry: &DeferredLiteralValue) -> bool {
        match entry {
            DeferredLiteralValue::Ready(_) => true,
            DeferredLiteralValue::Incomplete(literal) => literal.completes_locally(),
            DeferredLiteralValue::Joined {
                fragment,
                forward: false,
                ..
            } => {
                fragment.items.iter().all(item_is_literal_recipe_shape)
                    || independent_aggregate(&fragment.items)
            }
            _ => false,
        }
    }
    let Some(ExpressionRpnItem::PendingNumericExpression { expression, .. }) =
        single_operand(items)
    else {
        return false;
    };
    match expression.as_ref() {
        DeferredExpression::Collection(row) => {
            matches!(
                row.receiver,
                None | Some(DeferredCollectionReceiver::Exact(_))
            ) && row.shape.is_some()
                && !row.elements.is_empty()
                && row.elements.iter().all(independent)
        }
        DeferredExpression::Map(map) => map
            .entries
            .iter()
            .all(|pair| independent(&pair.key) && independent(&pair.value)),
        _ => false,
    }
}

// -------------------------
//  Literal Content
// -------------------------

/// Consumes a `[...]` bracketed region directly into parser TIR as literal text
/// when child templates are suppressed (for example, by `$code`). Tracks bracket
/// nesting depth so balanced brackets are included in the literal output.
///
/// Accepts pre-interned `StringId`s for newline and bracket literals so the
/// caller can reuse cached IDs rather than re-interning on every token.
#[derive(Clone, Copy)]
struct LiteralTemplateTextIds {
    newline_id: StringId,
    open_bracket_id: StringId,
    close_bracket_id: StringId,
}

fn consume_balanced_brackets_as_literal_text(
    token_stream: &mut AstCursor,
    construction_context: &mut TemplateConstructionContext,
    string_table: &mut StringTable,
    text_ids: LiteralTemplateTextIds,
    opening_span: Option<SourceSpan>,
    end_policy: TemplateBodyEndPolicy,
) -> BodyParseResult<()> {
    // Emit the opening bracket as literal text.
    add_ast_counter(AstCounter::TemplateTextBytesParsed, 1);
    let span = Some(token_stream.current_span());
    construction_context.record_text(text_ids.open_bracket_id, 1, span);
    token_stream.advance();

    let mut balance = TemplateBalance::with_opening_template();
    while balance.has_unclosed_templates() {
        let tag = token_stream.current_tag();
        if tag == TokenTag::EOF {
            if matches!(end_policy, TemplateBodyEndPolicy::DonorExhaustionIsClose) {
                return Ok(());
            }
            return Err(templates::missing_closing_bracket(
                Some(token_stream.current_span()),
                opening_span,
            )
            .into());
        }
        let span = Some(token_stream.current_span());
        balance.step_tag(tag);
        match tag {
            TokenTag::TEMPLATE_HEAD => {
                add_ast_counter(AstCounter::TemplateTextBytesParsed, 1);
                construction_context.record_text(text_ids.open_bracket_id, 1, span);
            }

            TokenTag::TEMPLATE_CLOSE => {
                add_ast_counter(AstCounter::TemplateTextBytesParsed, 1);
                construction_context.record_text(text_ids.close_bracket_id, 1, span);
            }

            TokenTag::RAW_STRING_LITERAL | TokenTag::STRING_SLICE_LITERAL => {
                let content = token_stream
                    .current_string_id_in(string_table)?
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "literal template body string token had no string payload",
                        )
                    })?;
                let byte_len = string_table.resolve(content).len();
                #[cfg(feature = "detailed_timers")]
                {
                    add_ast_counter(AstCounter::TemplateTextBytesParsed, byte_len);
                }
                construction_context.record_text(content, byte_len, span);
            }

            TokenTag::NEWLINE => {
                add_ast_counter(AstCounter::TemplateTextBytesParsed, 1);
                construction_context.record_text(text_ids.newline_id, 1, span);
            }

            TokenTag::SYMBOL | TokenTag::STYLE_DIRECTIVE => {
                let id = token_stream
                    .current_string_id_in(string_table)?
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "literal template body symbol token had no string payload",
                        )
                    })?;
                let prefix = if tag == TokenTag::STYLE_DIRECTIVE {
                    "$"
                } else {
                    ""
                };
                let name = string_table.resolve(id);
                let literal = format!("{prefix}{name}");
                add_ast_counter(AstCounter::TemplateTextBytesParsed, literal.len());
                let literal_id = string_table.intern(&literal);
                construction_context.record_text(literal_id, literal.len(), span);
            }

            TokenTag::START_TEMPLATE_BODY | TokenTag::COLON => {
                add_ast_counter(AstCounter::TemplateTextBytesParsed, 1);
                let colon_id = string_table.intern(":");
                construction_context.record_text(colon_id, 1, span);
            }

            TokenTag::COMMA => {
                add_ast_counter(AstCounter::TemplateTextBytesParsed, 1);
                let comma_id = string_table.intern(",");
                construction_context.record_text(comma_id, 1, span);
            }

            TokenTag::OPEN_PARENTHESIS => {
                add_ast_counter(AstCounter::TemplateTextBytesParsed, 1);
                let paren_id = string_table.intern("(");
                construction_context.record_text(paren_id, 1, span);
            }

            TokenTag::CLOSE_PARENTHESIS => {
                add_ast_counter(AstCounter::TemplateTextBytesParsed, 1);
                let paren_id = string_table.intern(")");
                construction_context.record_text(paren_id, 1, span);
            }

            // Static source words have no retained spelling payload; the boolean tag is
            // ambiguous between `true` and `false`, so leave that payload-bearing token alone.
            _ if tag != TokenTag::BOOL_LITERAL => {
                if let Some(source_word) = SourceWord::ALL
                    .iter()
                    .copied()
                    .find(|word| token_tag_for_source_word(*word) == tag)
                {
                    let spelling = source_word.spelling();
                    let spelling_id = string_table.intern(spelling);
                    add_ast_counter(AstCounter::TemplateTextBytesParsed, spelling.len());
                    construction_context.record_text(spelling_id, spelling.len(), span);
                }
            }

            _ => {}
        }
        token_stream.advance();
    }
    Ok(())
}

// -------------------------
//  Internal Helpers

pub(super) fn nested_child_receiving(
    parent_output: Option<ConstructionOutput>,
    structural_control: bool,
    child_establishes_text: bool,
    retained_role: Option<OrderedContributionRole>,
    environment: &mut TypeEnvironment,
) -> TemplateReceivingEvidence {
    let element_type = match parent_output {
        None => return TemplateReceivingEvidence::infer(),
        Some(ConstructionOutput::Text | ConstructionOutput::FixedText(_)) => {
            return TemplateReceivingEvidence::text();
        }
        Some(ConstructionOutput::Ordered { element_type, .. }) => element_type,
    };
    // A structural body shares its parent's receiver. A declared splice also needs that
    // receiver, even when specialisation makes the element itself a collection or text.
    if structural_control || retained_role == Some(OrderedContributionRole::SpliceElements) {
        return TemplateReceivingEvidence::known(environment.intern_collection(element_type, None));
    }
    if environment
        .collection_fixed_capacity(element_type)
        .is_some()
        && environment.collection_element_type(element_type) == Some(environment.builtins().char)
    {
        return TemplateReceivingEvidence::known(element_type);
    }
    if child_establishes_text || element_type == environment.builtins().string {
        return TemplateReceivingEvidence::text();
    }
    if environment.collection_shape(element_type).is_some() {
        TemplateReceivingEvidence::known(element_type)
    } else {
        TemplateReceivingEvidence::known(environment.intern_collection(element_type, None))
    }
}
