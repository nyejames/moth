//! Template node construction orchestrator.
//!
//! Head and body intake record each authored contribution at its TIR position.
//! Evidence determines the receiver before completion types retained operands and
//! installs their roles. A body-root-dependent construction suspends with its
//! original intake list, then resumes the same completion before publication.
//!
//! Publication records the final kind and returns a durable TIR reference.
//! AST finalisation reads that reference instead of rebuilding parser structure.
//! Folding and HIR handoff have separate owners.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::styles::markdown::markdown_formatter;
use crate::compiler_frontend::ast::templates::template::Template;
use crate::compiler_frontend::ast::templates::template::{
    BodyWhitespacePolicy, Style, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_body_parser::{
    NestedTemplateParseOptions, TemplateBodyEndPolicy, TemplateBodyParseRequest,
    complete_contribution, complete_declarations, finish_inferred_structural_children,
    hint_contribution, parse_template_body, select_inferred_output,
};
use crate::compiler_frontend::ast::templates::template_build_state::TemplateBuildState;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBodyParseMode, TemplateControlFlowValidationMode, first_escaped_insert_site,
    validate_runtime_template_control_flow_slot_artifacts,
};
use crate::compiler_frontend::ast::templates::template_head_parser::{
    ParsedTemplateHead, TemplateHeadLookup, TemplateHeadParseRequest, install_receiver,
    parse_template_head,
};
use crate::compiler_frontend::ast::templates::template_render_units::{
    ControlFlowRenderUnitRequest, install_formatted_tir_reference_for_linear_template,
    prepare_control_flow_render_units,
};
use crate::compiler_frontend::ast::templates::tir::{
    CapacityProofMode, ClaimedTemplateOperand, ConstructionContribution, ConstructionOutput,
    ContributionEvidence, NumericTemplateIntakeSiteId, RuntimeTemplateReason,
    TemplateConstructionContext, TemplateIrNodeId, TemplateIrNodeKind, TemplatePreparation,
    TemplatePreparationMode, TemplatePreparationOutcome, TemplateReceivingEvidence,
    TemplateTirPhase, TemplateTirReference, TirView, WrapperApplicationInputs, apply_head_receiver,
    named_insert_head_target, prepare_tir_view_with_source_scope, prove_fixed_template_capacity,
    resolve_construction_output,
};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::keywords::PRESENCE_GUARD_SPELLING;

use crate::builder_surface::SourceFileKind;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::eval_expression::ExpressionTypingError;
use crate::compiler_frontend::ast::expressions::expression_rpn::{
    ExpressionRpnItem, single_operand,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::parse_expression::typed_error_summary_from_operands;
use crate::compiler_frontend::ast::expressions::parse_expression_templates::{
    retain_template_expression, try_fold_template_expression,
};
use crate::compiler_frontend::ast::numeric_construction::{
    BodyDraft, DeferredExpression, DeferredExpressionCompletion, DeferredExpressionServices,
    DeferredNumericExpression, RetainedFailures,
};
use crate::compiler_frontend::ast::numeric_known_shape::{
    KnownShape, KnownShapeId, register_shape_witness, shape_has_forward_leaf,
};
use crate::compiler_frontend::ast::statements::numeric_body_completion::complete_numeric_body;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::ValueReceiverContext;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    InvalidTemplateSlotReason, InvalidTemplateStructureReason, OrderedConstructionRestriction,
};
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use crate::compiler_frontend::source::{SourceSpan, SourceSpanCover};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::type_coercion::parse_context::ExpectedType;
use crate::compiler_frontend::value_mode::ValueMode;
#[cfg(test)]
use crate::compiler_frontend::{
    datatypes::environment::TypeEnvironment, type_coercion::compatibility::TypeCompatibilityCache,
};

const SYNTHETIC_CONTENT_CONSTANT_NAME: &str = "content";

/// The immediate result of nested template construction.
///
/// `Template` remains the durable two-field handle. The preparation is carried
/// only across the construction-to-fold boundary because it proves the exact
/// view that construction just validated. Immediate folding can reuse it only
/// in the same mode and view. Storing it on the handle would
/// make preparation part of durable template identity.
#[derive(Debug)]
pub(crate) struct PreparedTemplateConstruction {
    pub(crate) template: Template,
    pub(crate) preparation: TemplatePreparation,
    pub(super) retained_slot_default:
        Option<Box<super::template_head_parser::core_directives::RetainedTemplateOperand>>,
}

type PreparedTemplateConstructionResult = Result<PreparedTemplateConstruction, TemplateError>;

/// A closed body child may establish shape before it can finish its own
/// declarations. Only its immediate parent can own that continuation.
#[derive(Debug)]
pub(super) enum NestedTemplate {
    Prepared(PreparedTemplateConstruction),
    Waiting(Box<super::template_body_parser::PendingChild>),
}

impl NestedTemplate {
    pub(super) fn into_prepared(self) -> PreparedTemplateConstructionResult {
        match self {
            Self::Prepared(value) => Ok(value),
            Self::Waiting(..) => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "A structural child escaped its owning template body.",
            )
            .into()),
        }
    }
}

impl PreparedTemplateConstruction {
    /// Only an expression consumer can retain a typed value for numeric replay.
    /// Statement placement and entry fragments consume the parsed root directly.
    pub(crate) fn into_expression(
        self,
        context: &ScopeContext,
        expression_builder: &AstExpressionBuilder,
    ) -> PreparedTemplateConstructionResult {
        if self.preparation.facts.has_retained_numeric_intakes {
            use super::tir::{TemplatePayload, walk_tir_view_failure_payloads};
            let template = &self.template;
            let reference = template.tir_reference;
            let store = context.template_ir_store.borrow();
            let view = TirView::new(&store, reference.root, reference.phase, reference.context)?;
            let root = view.root_template()?;
            // An open helper must reach head intake as a template. Its enclosing
            // application takes ownership of pending positions after composition.
            if !matches!(
                root.kind,
                TemplateType::StringFunction | TemplateType::String
            ) || store
                .completed_slot_schema(reference.root, reference.context)
                .is_some_and(|schema| schema.has_any_slots())
            {
                return Ok(self);
            }
            let shape = context
                .numeric_state_mut()
                .intern_shape(KnownShape::Concrete {
                    type_id: root.output.result_type(),
                    span: template.span,
                })?;
            let mut positions = Vec::new();
            let numeric = context.numeric_state();
            let typed_errors = typed_error_summary_from_operands(expression_builder, |visit| {
                walk_tir_view_failure_payloads(&view, expression_builder, &mut |payload| {
                    match payload {
                        TemplatePayload::Expression(value) => {
                            visit(&[ExpressionRpnItem::Operand(value.id())])
                        }
                        TemplatePayload::Retained(node) => {
                            positions.push(node);
                            store.visit_retained_operand_fragments(node, &numeric, visit)
                        }
                        TemplatePayload::LoopFailure(_) => Ok(()),
                    }
                })
            })?;
            drop(numeric);
            drop(store);
            context
                .template_ir_store
                .borrow_mut()
                .transfer_template_intakes_to_replay(context.numeric_domain_id(), &positions)?;
            return Err(TemplateError::DeferredConstruction(std::rc::Rc::new(
                DeferredTemplateConstruction {
                    shape,
                    typed_errors,
                    replay: std::cell::RefCell::new(TemplateReplay::Typed {
                        template: self.template,
                        positions,
                    }),
                },
            )));
        }
        Ok(self)
    }
}

pub(crate) struct TemplateFrame {
    construction: TemplateConstructionContext,
    build: TemplateBuildState,
    stage: TemplateStage,
}

enum TemplateStage {
    Head,
    /// Pending head declarations completed before the body parse. A directive
    /// suspension resumes at the saved body boundary with the same parse mode.
    HeadDeclarations {
        position: usize,
        mode: TemplateBodyParseMode<ScopeContext<()>>,
        style: Option<Style>,
        end: TemplateBodyEndPolicy,
    },
    Body(BodyStart),
}

struct BodyStart {
    style: Option<Style>,
    end: TemplateBodyEndPolicy,
}

#[derive(Debug)]
pub(super) struct TemplateFinish {
    pub(super) construction_context: TemplateConstructionContext,
    pub(super) build_state: TemplateBuildState,
    pub(super) construction_span: Option<SourceSpan>,
    pub(super) control_flow_validation: TemplateControlFlowValidationMode,
    pub(super) preparation_mode: TemplatePreparationMode,
    pub(super) complete_independent_body: bool,
    pub(super) structural_child: bool,
}

impl TemplateFinish {
    pub(super) fn forward_slots(&mut self, parent: &mut TemplateConstructionContext) {
        let child = &mut self.construction_context;
        match self.build_state.kind {
            TemplateType::SlotInsert(key) => {
                if child.declares_receiver && parent.keeps_insert_slots(key) {
                    parent.inherit_slots(child);
                }
                parent.record_insert_key(key);
            }
            TemplateType::Supplied(key) => parent.inherit_child_slots(child, Some(key)),
            _ if child.carrier_insert.is_some() => {
                parent.inherit_slots(child);
                if let Some((super::tir::StructuralInsertOperand::Inline { key, .. }, _)) =
                    child.carrier_insert
                {
                    parent.record_insert_key(key);
                }
            }
            _ => parent.inherit_child_slots(child, None),
        }
    }
}

#[derive(Debug)]
pub(crate) struct DeferredTemplateConstruction {
    pub(crate) shape: KnownShapeId,
    replay: std::cell::RefCell<TemplateReplay>,
    pub(crate) typed_errors: RetainedFailures,
}

/// Replicated TIR positions share this one source completion. They do not copy its draft.
#[derive(Debug)]
enum TemplateReplay {
    /// A complete structural operand travels through transparent expression
    /// groups, but is consumed by template intake, never by numeric replay.
    Structural(Option<Box<super::template_body_parser::PendingChild>>),
    Pending(Box<TemplateReplayDraft>),
    /// Output type and composition are settled. Selection still needs
    /// the installed numeric operands, including any pending loop header.
    Typed {
        template: Template,
        positions: Vec<TemplateIrNodeId>,
    },
    Resolving,
    Complete(ExprId),
}

#[derive(Debug)]
struct TemplateReplayDraft {
    finish: TemplateFinish,
    intakes: Vec<ReplayOperand>,
    retained_positions: Vec<TemplateIrNodeId>,
}

/// A selected receiver and its intake remain owned by replay while a required
/// declaration completes. The replay cell stays Resolving until publication.
pub(crate) struct TemplateReplayFrame {
    finish: TemplateFinish,
    intakes: Vec<ReplayOperand>,
    retained_positions: Vec<TemplateIrNodeId>,
    output: Option<ConstructionOutput>,
    pending_payload: bool,
    pending_receiver: Option<(usize, SourceSpanCover)>,
    inference: Option<(usize, NumericTemplateIntakeSiteId)>,
    inference_complete: bool,
    contribution: Option<ReplayContributionFrame>,
    finalizing: bool,
}

pub(crate) struct TemplateFinishFrame {
    scope: Option<ScopeContext<()>>,
    end_position: Option<usize>,
    build_state: TemplateBuildState,
    construction_span: Option<SourceSpan>,
    control_flow_validation: TemplateControlFlowValidationMode,
    preparation_mode: TemplatePreparationMode,
    structural_child: bool,
    is_insert_carrier: bool,
    is_application: bool,
    tir_reference: TemplateTirReference,
}

pub(crate) struct TemplateTypedReplayFrame {
    template: Template,
    positions: Vec<TemplateIrNodeId>,
}

struct ReplayContributionFrame {
    intakes: std::iter::Peekable<std::vec::IntoIter<ReplayOperand>>,
    entries: std::iter::Enumerate<std::vec::IntoIter<ConstructionContribution>>,
    current: (
        usize,
        ConstructionContribution,
        NumericTemplateIntakeSiteId,
        bool,
    ),
}

#[derive(Debug)]
struct ReplayOperand {
    index: usize,
    structural_child: bool,
    value: ReplayValue,
}

/// Inference consumes only the recipes needed to choose the output. The
/// contribution pass uses those results without executing the source again.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)] // Keep the existing recipe inline, not boxed per operand.
enum ReplayValue {
    Pending(ClaimedTemplateOperand),
    Ready {
        site: NumericTemplateIntakeSiteId,
        value: ExprId,
    },
    Consumed,
}

/// Explicit parser facts for a Moth content constant.
///
/// The body cursor remains borrowed from the canonical source owner; this entry supplies only the
/// virtual `$md` head effects and the donor-exhaustion close policy.
pub(crate) struct MothContentTemplateEntry {
    style: Style,
    outer_span: Option<SourceSpan>,
}

impl MothContentTemplateEntry {
    pub(crate) fn markdown(outer_span: Option<SourceSpan>) -> Self {
        Self {
            style: markdown_default_style(),
            outer_span,
        }
    }
}

/// Mutable interner tables shared by nested template construction.
///
/// WHAT: groups the string and path tables that every nested-template call needs together.
/// WHY: keeping them together keeps `new_nested_template` under the argument-count lint
/// without changing construction behavior.
pub(crate) struct TemplatePathTables<'a> {
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) path_fork: &'a mut PathInternerFork,
}
/// Complete input for one nested template construction pass.
///
/// The parser cursor and scope services stay as direct parameters, while these values travel
/// together from the ordinary and Moth-content entry points into the shared constructor.
struct NestedTemplateConstruction<'a> {
    parse_options: NestedTemplateParseOptions<'a>,
    tables: TemplatePathTables<'a>,
    entry: Option<MothContentTemplateEntry>,
}

// -------------------------
//  Template Construction
// -------------------------

/// Placement distinguishes standalone values from structural body children.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TemplatePosition {
    Value,
    BodyChild {
        ordered_scalar: bool,
        text_body_interpolation: bool,
        retain_body_operand: bool,
    },
    EntryFragment,
    BuilderRoot,
}

impl TemplatePosition {
    pub(super) fn is_entry(self) -> bool {
        matches!(self, Self::EntryFragment | Self::BuilderRoot)
    }
}

impl Template {
    /// Constructs a template in the current type environment.
    ///
    /// Head and body intake record authored evidence. Completion resolves
    /// retained operands before this construction becomes a template value.
    #[allow(
        clippy::too_many_arguments,
        reason = "the caller owns the interner, so stream, scope, builders and tables stay separate borrows"
    )]
    pub(crate) fn new_with_type_interner(
        token_stream: &mut AstCursor<'_>,
        source_path: PathId,
        context: &ScopeContext,
        type_interner: &mut AstTypeInterner<'_>,
        expression_builder: &mut AstExpressionBuilder,
        const_values: &mut ConstValueStore,
        position: TemplatePosition,
        receiving: TemplateReceivingEvidence,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
    ) -> PreparedTemplateConstructionResult {
        let default_style =
            default_nested_style_for_source_path(source_path, string_table, path_fork);
        Self::new_nested_template(
            token_stream,
            source_path,
            context,
            type_interner,
            expression_builder,
            const_values,
            NestedTemplateParseOptions {
                default_style,
                position,
                receiving,
                ..NestedTemplateParseOptions::runtime_capable()
            },
            TemplatePathTables {
                string_table,
                path_fork,
            },
        )
        .and_then(NestedTemplate::into_prepared)
    }

    /// Creates a template for a context that must fold during AST construction.
    ///
    /// Const-required callers need the structured control-flow template so AST
    /// folding can select branches and produce source diagnostics before the
    /// template reaches runtime lowering.
    #[allow(
        clippy::too_many_arguments,
        reason = "the caller owns the interner, so stream, scope, builders and tables stay separate borrows"
    )]
    pub(crate) fn new_const_required_with_type_interner(
        token_stream: &mut AstCursor<'_>,
        source_path: PathId,
        context: &ScopeContext,
        type_interner: &mut AstTypeInterner<'_>,
        expression_builder: &mut AstExpressionBuilder,
        const_values: &mut ConstValueStore,
        position: TemplatePosition,
        receiving: TemplateReceivingEvidence,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
    ) -> PreparedTemplateConstructionResult {
        let default_style =
            default_nested_style_for_source_path(source_path, string_table, path_fork);
        Self::new_nested_template(
            token_stream,
            source_path,
            context,
            type_interner,
            expression_builder,
            const_values,
            NestedTemplateParseOptions {
                default_style,
                position,
                receiving,
                ..NestedTemplateParseOptions::const_required()
            },
            TemplatePathTables {
                string_table,
                path_fork,
            },
        )
        .and_then(NestedTemplate::into_prepared)
    }

    #[cfg(test)]
    pub(crate) fn new(
        token_stream: &mut AstCursor<'_>,
        source_path: PathId,
        context: &ScopeContext,
        expression_builder: &mut AstExpressionBuilder,
        const_values: &mut ConstValueStore,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
    ) -> Result<Template, TemplateError> {
        let mut type_environment = TypeEnvironment::new();
        let mut compatibility_cache = TypeCompatibilityCache::new();
        let mut type_interner =
            AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
        Self::new_with_type_interner(
            token_stream,
            source_path,
            context,
            &mut type_interner,
            expression_builder,
            const_values,
            TemplatePosition::Value,
            TemplateReceivingEvidence::infer(),
            string_table,
            path_fork,
        )
        .map(|construction| construction.template)
    }

    #[cfg(test)]
    pub(crate) fn new_const_required(
        token_stream: &mut AstCursor<'_>,
        source_path: PathId,
        context: &ScopeContext,
        expression_builder: &mut AstExpressionBuilder,
        const_values: &mut ConstValueStore,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
    ) -> PreparedTemplateConstructionResult {
        let mut type_environment = TypeEnvironment::new();
        let mut compatibility_cache = TypeCompatibilityCache::new();
        let mut type_interner =
            AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
        Self::new_const_required_with_type_interner(
            token_stream,
            source_path,
            context,
            &mut type_interner,
            expression_builder,
            const_values,
            TemplatePosition::Value,
            TemplateReceivingEvidence::infer(),
            string_table,
            path_fork,
        )
    }

    /// Construct a const-required template whose body is borrowed from a Moth source header.
    #[allow(
        clippy::too_many_arguments,
        reason = "Moth-content construction keeps cursor, source path and scope, mutable type/expression/constant/string/path owners and outer provenance span separate"
    )]
    pub(crate) fn new_moth_content_constant_with_type_interner(
        token_stream: &mut AstCursor<'_>,
        source_path: PathId,
        context: &ScopeContext,
        type_interner: &mut AstTypeInterner<'_>,
        expression_builder: &mut AstExpressionBuilder,
        const_values: &mut ConstValueStore,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
        outer_span: Option<SourceSpan>,
    ) -> PreparedTemplateConstructionResult {
        Self::new_nested_template_with_entry(
            token_stream,
            source_path,
            context,
            type_interner,
            expression_builder,
            const_values,
            NestedTemplateConstruction {
                parse_options: NestedTemplateParseOptions::const_required(),
                tables: TemplatePathTables {
                    string_table,
                    path_fork,
                },
                entry: Some(MothContentTemplateEntry::markdown(outer_span)),
            },
        )
        .and_then(NestedTemplate::into_prepared)
    }

    /// Internal constructor for nested templates parsed from a template body.
    #[allow(
        clippy::too_many_arguments,
        reason = "recursive parsing keeps stream, scope, interner, builders, options and tables separate"
    )]
    pub(super) fn new_nested_template(
        token_stream: &mut AstCursor<'_>,
        source_path: PathId,
        context: &ScopeContext,
        type_interner: &mut AstTypeInterner<'_>,
        expression_builder: &mut AstExpressionBuilder,
        const_values: &mut ConstValueStore,
        parse_options: NestedTemplateParseOptions<'_>,
        tables: TemplatePathTables<'_>,
    ) -> Result<NestedTemplate, TemplateError> {
        Self::new_nested_template_with_entry(
            token_stream,
            source_path,
            context,
            type_interner,
            expression_builder,
            const_values,
            NestedTemplateConstruction {
                parse_options,
                tables,
                entry: None,
            },
        )
    }

    fn new_nested_template_with_entry(
        token_stream: &mut AstCursor<'_>,
        source_path: PathId,
        context: &ScopeContext,
        type_interner: &mut AstTypeInterner<'_>,
        expression_builder: &mut AstExpressionBuilder,
        const_values: &mut ConstValueStore,
        construction: NestedTemplateConstruction<'_>,
    ) -> Result<NestedTemplate, TemplateError> {
        if let Some(DirectiveFrame::TemplateFinish(frame)) =
            context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::TemplateFinish(_)))
        {
            token_stream
                .set_position(frame.end_position.ok_or_else(DirectiveFrame::wrong_owner)?)?;
            return resume_template_finish(
                *frame,
                DeferredExpressionServices {
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    string_table: construction.tables.string_table,
                    path_fork: construction.tables.path_fork,
                },
            )
            .map(NestedTemplate::Prepared);
        }
        let NestedTemplateConstruction {
            parse_options,
            tables,
            entry,
        } = construction;
        let TemplatePathTables {
            string_table,
            path_fork,
        } = tables;
        let NestedTemplateParseOptions {
            control_flow_validation,
            preparation_mode,
            default_style,
            single_expression_child,
            position,
            receiving,
            parent_body,
            wrapper,
        } = parse_options;
        let receiving = TemplateReceivingEvidence {
            text_receiver: receiving.text_receiver || position.is_entry(),
            ..receiving
        };
        // A Moth-content donor has no authored `[`; ordinary and nested templates enter on one.
        let opening_span = entry.is_none().then(|| token_stream.current_span());

        let construction_span = entry
            .as_ref()
            .and_then(|entry| entry.outer_span)
            .or_else(|| Some(token_stream.current_span()));
        let slot_intake = receiving.slot_intake.as_ref();
        let insert_target = match receiving.structural_insert {
            Some(super::tir::StructuralInsertOperand::Inline { opening, key })
                if opening == token_stream.position() =>
            {
                Some(key)
            }
            _ => None,
        };
        let named_argument = insert_target.and_then(|key| slot_intake?.named(key));
        let pending_insert = insert_target.and_then(|key| slot_intake?.pending_named(key));
        let presence_only = named_argument.is_some_and(|slot| !slot.consumes_value())
            || pending_insert.is_some_and(|(_, consumes)| !consumes);
        // Resumption still needs the active insert policy, but not another
        // receiver lookup or raw-text walk over the construction's body.
        let insert_scope = if presence_only {
            context.presence_only_scope()
        } else {
            None
        };
        let context = insert_scope.as_ref().unwrap_or(context);
        let (mut build_state, mut construction_context, stage) = if let Some(saved) =
            context.directive_frame()
        {
            let DirectiveFrame::Template(frame) = saved else {
                return Err(DirectiveFrame::wrong_owner().into());
            };
            (frame.build, frame.construction, frame.stage)
        } else {
            let mut build_state = TemplateBuildState::new();
            let mut construction_context = TemplateConstructionContext::new(
                context.template_ir_store.clone(),
                construction_span,
            )
            .with_numeric_policy(context.numeric_policy.get());

            if let Some(wrapper) = wrapper {
                construction_context.join_wrapper(wrapper);
            }
            construction_context.pending_member = receiving.pending_member;
            construction_context.head_declarations = receiving.head_declarations.clone();
            if construction_context.head_declarations.is_none()
                && let Some(parent) = parent_body
                    .filter(|parent| parent.output().is_none() && parent.pending_member.is_none())
            {
                construction_context.pending_declarations = parent.pending_declarations.clone();
            }
            construction_context.text_body_interpolation = matches!(
                position,
                TemplatePosition::BodyChild {
                    text_body_interpolation: true,
                    ..
                },
            );
            if construction_context.text_body_interpolation {
                construction_context.interpolation_binding = Some(
                    super::tir::interpolation_binding(context, string_table, path_fork)?,
                );
            }
            construction_context.retain_body_operand = matches!(
                position,
                TemplatePosition::BodyChild {
                    retain_body_operand: true,
                    ..
                }
            );
            construction_context.retain_text_slot_operands = receiving.retain_text_slot_operands;
            construction_context.enclosing_output = receiving.enclosing_output;
            construction_context.inherited_slot_output = receiving.inherited_slot_output;

            construction_context.classified_head = receiving.classified_head;
            construction_context.ordered_spread_receiver = receiving.ordered_spread_receiver;

            let specialised_inferred_element = match (&context.generic_construction, opening_span) {
                (Some(facts), Some(span)) => facts.inferred_element(span)?,
                _ => None,
            };

            if let Some(insert) = receiving
                .structural_insert
                .filter(|_| insert_target.is_none())
            {
                construction_context.carrier_insert = Some((insert, slot_intake.cloned()));
            }
            let unknown_insert_target = slot_intake.is_some()
                && insert_target.is_some()
                && named_argument.is_none()
                && pending_insert.is_none();
            build_state.unbound_named_insert = unknown_insert_target;
            if entry.is_some()
                || unknown_insert_target
                || construction_context.carrier_insert.is_some() && slot_intake.is_some()
            {
                // Entry fragments use text. A selected insert establishes its own
                // output; routing rejects an unknown key. A locally stored carrier
                // keeps its declaration's context.
                construction_context.set_output(ConstructionOutput::Text);
            } else if let Some(element_type) = specialised_inferred_element {
                construction_context.set_output(ConstructionOutput::from_inferred_element(
                    element_type,
                    type_interner.environment_mut_for_derived_types(),
                ));
            } else if receiving.pending_member.is_none()
                && let Some(output) = resolve_construction_output(
                    &receiving,
                    type_interner.environment(),
                    token_stream,
                    string_table,
                    TemplateHeadLookup {
                        context,
                        expression_builder,
                        const_values,
                        path_fork,
                        environment: type_interner.environment(),
                    },
                )?
            {
                construction_context.set_output(output);
            } else if construction_context.carrier_insert.is_some() {
                construction_context.set_output(ConstructionOutput::Text);
            }

            construction_context.is_slot_insert_head = insert_target.is_some()
                || slot_intake.is_none()
                    && construction_context.is_ordered()
                    && named_insert_head_target(
                        token_stream,
                        token_stream.position(),
                        string_table,
                    )?
                    .is_some();
            // A named insert builds its key's output, regardless of the next loose slot.
            if let Some(argument) = named_argument {
                construction_context.set_output(
                    argument
                        .output()
                        .unbounded(type_interner.environment_mut_for_derived_types()),
                );
            }

            // Keep ordinary text head items under element rules until the colon.
            // Lending the slot early would let them use body formatting instead.
            let receives_head = named_argument.is_some_and(|argument| {
                argument.output().is_ordered()
                    || argument.present_body_type().is_some()
                    || construction_context
                        .classified_head
                        .is_some_and(|head| !head.has_body)
            });
            if let Some(key) = insert_target
                && (pending_insert.is_some() || receives_head)
            {
                construction_context.inherited_slot_intake =
                    slot_intake.map(|cursor| cursor.for_key(key));
            }

            (build_state, construction_context, TemplateStage::Head)
        };

        // A Moth content entry supplies the virtual `$md` directive effects without adding
        // template-head tokens to the donor stream. Ordinary templates still parse their authored head.
        let (body_mode, start) = if let TemplateStage::Body(start) = stage {
            (TemplateBodyParseMode::Normal, start)
        } else {
            let (body_mode, default_style, end_policy) = if let TemplateStage::HeadDeclarations {
                position,
                mode,
                style,
                end,
            } = stage
            {
                token_stream.set_position(position)?;
                (mode.map_scope(|scope| scope.resume(context)), style, end)
            } else if let Some(entry) = entry {
                build_state.style = entry.style;
                (
                    TemplateBodyParseMode::Normal,
                    Some(markdown_default_style()),
                    TemplateBodyEndPolicy::DonorExhaustionIsClose,
                )
            } else {
                let parsed_head = match parse_template_head(
                    token_stream,
                    TemplateHeadParseRequest {
                        context,
                        type_interner,
                        expression_builder,
                        const_values,
                        build_state: &mut build_state,
                        construction_context: &mut construction_context,
                        control_flow_validation,
                        string_table,
                        path_fork,
                        opening_span,
                        single_expression_child,
                        position,
                    },
                ) {
                    Err(TemplateError::DirectiveOperand(mut wait)) => {
                        wait.frames
                            .push(DirectiveFrame::Template(Box::new(TemplateFrame {
                                build: build_state,
                                construction: construction_context,
                                stage: TemplateStage::Head,
                            })));
                        return Err(TemplateError::DirectiveOperand(wait));
                    }
                    result => result?,
                };
                if let Some((type_id, span)) = construction_context.unrouted_head_scalar
                    && !build_state.unbound_named_insert
                    && !construction_context.insert_whole_operand
                {
                    return Err(templates::invalid_template_structure(
                        InvalidTemplateStructureReason::UnsupportedTypeInTemplateHead { type_id },
                        span,
                    )
                    .into());
                }
                apply_default_style_if_needed(
                    &mut build_state,
                    &parsed_head,
                    default_style.as_ref(),
                );
                (
                    parsed_head.body_mode,
                    default_style,
                    TemplateBodyEndPolicy::RequireClose,
                )
            };

            let routed_body_argument = match build_state.kind {
                TemplateType::SlotInsert(_) => named_argument,
                TemplateType::Supplied(_) => slot_intake
                    .and_then(|cursor| cursor.argument(super::tir::SlotContributionPart::Run)),
                _ if receiving.inherited_slot_output.is_some() => slot_intake
                    .and_then(|cursor| cursor.argument(super::tir::SlotContributionPart::Separate)),
                _ => None,
            };
            if let Some(argument) = routed_body_argument {
                construction_context.inherited_slot_output = Some(argument.output());
                construction_context.inherited_slot_intake =
                    slot_intake.map(|cursor| cursor.for_key(argument.key));
            } else if matches!(position, TemplatePosition::BodyChild { .. })
                && matches!(
                    build_state.kind,
                    TemplateType::String | TemplateType::StringFunction
                )
                && construction_context.output().is_none()
                && construction_context.head_receiver.is_none()
            {
                construction_context.inherited_slot_intake =
                    slot_intake.and_then(|cursor| cursor.pending_child(context));
            } else if matches!(build_state.kind, TemplateType::Supplied(_)) {
                // The guard owns its render scratch, not the contract for the slots it declares.
                construction_context.inherited_slot_output = construction_context
                    .enclosing_output
                    .or(construction_context.output());
            }

            // A named fill and a guard body compose into a slot's output, not into
            // the element-shaped scratch of an ordinary nested child. Fixed bounds
            // are proved on the effective application after routing and replay.
            if matches!(build_state.kind, TemplateType::Supplied(_))
                && let Some(output) = construction_context.inherited_slot_output
                && output.is_ordered()
            {
                construction_context.set_output(
                    output.unbounded(type_interner.environment_mut_for_derived_types()),
                );
            }

            // A guard declares a live key; its render scratch is not receiver
            // evidence. A named insert can expose new slots only if its
            // immediate receiver consumes the payload.
            match build_state.kind {
                TemplateType::Supplied(_) => {
                    // A pending guard must not escape through the structural
                    // operand continuation as an open head.
                    if position == TemplatePosition::Value
                        && construction_context.head_declarations.is_some()
                    {
                        return Err(templates::presence_guard_outside_template_body(
                            string_table.intern(PRESENCE_GUARD_SPELLING),
                            build_state
                                .body_only_directive_span
                                .unwrap_or_else(|| construction_span.into()),
                        )
                        .into());
                    }
                    construction_context.declares_receiver = true;
                    construction_context.pending_declarations = None;
                }
                TemplateType::SlotInsert(_)
                    if named_argument.is_some() || pending_insert.is_some() =>
                {
                    if let Some(earlier) = &mut construction_context.head_declarations {
                        earlier.carries_slots &= !presence_only;
                    }
                }
                TemplateType::String | TemplateType::StringFunction => {}
                _ => {
                    construction_context.pending_declarations = None;
                    construction_context.head_declarations = None;
                }
            }
            if construction_context.pending_declarations.is_some() {
                let mut services = DeferredExpressionServices {
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                };
                match super::pending_declarations::complete_pending_declarations(
                    &build_state,
                    &construction_context,
                    &mut services,
                ) {
                    Err(TemplateError::DirectiveOperand(mut wait)) => {
                        wait.frames
                            .push(DirectiveFrame::Template(Box::new(TemplateFrame {
                                build: build_state,
                                construction: construction_context,
                                stage: TemplateStage::HeadDeclarations {
                                    position: token_stream.position(),
                                    mode: body_mode.map_scope(|scope| scope.suspend()),
                                    style: default_style,
                                    end: end_policy,
                                },
                            })));
                        return Err(TemplateError::DirectiveOperand(wait));
                    }
                    result => result?,
                }
            }

            if construction_context.output().is_none()
                && matches!(build_state.kind, TemplateType::SlotDefinition(_))
            {
                // A marker has no construction of its own. Its helper root supplies
                // neither a value nor type evidence to the surrounding body.
                construction_context.set_output(ConstructionOutput::Text);
            }

            if token_stream.current_tag() == TokenTag::TEMPLATE_CLOSE
                && matches!(
                    build_state.kind,
                    TemplateType::SlotInsert(_) | TemplateType::Supplied(_)
                )
            {
                let output = construction_context
                    .output()
                    .unwrap_or(ConstructionOutput::Text);
                construction_context.set_output(output);
                // A whole-operand insert already recorded its one operand.
                // Only a body insert needs the empty-supply sentinel here.
                if !construction_context.insert_whole_operand {
                    if matches!(build_state.kind, TemplateType::SlotInsert(_))
                        && let Some(argument) = construction_context
                            .slot_argument(super::tir::SlotContributionPart::Run)
                            .filter(|argument| argument.takes_one_expression())
                    {
                        return Err(argument
                            .value_error(
                                InvalidTemplateSlotReason::ValueBodyNotOneExpression,
                                construction_context.span(),
                                &context.template_site_owners,
                            )
                            .into());
                    }
                    super::template_body_parser::record_selected_empty(
                        &mut construction_context,
                        output,
                        type_interner.environment(),
                        expression_builder,
                        const_values,
                        string_table,
                    )?;
                }
            }

            (
                body_mode,
                BodyStart {
                    style: default_style,
                    end: end_policy,
                },
            )
        };

        // Stage 2: Parse the template body (strings, nested templates, slots)
        match parse_template_body(
            token_stream,
            &mut build_state,
            &mut construction_context,
            TemplateBodyParseRequest {
                context,
                head_receiver_output: matches!(position, TemplatePosition::Value)
                    .then_some(receiving.enclosing_output)
                    .flatten(),
                end_policy: start.end,
                type_interner,
                expression_builder,
                const_values,
                body_mode,
                control_flow_validation,
                string_table,
                default_style: start.style.clone(),
                source_path,
                path_fork,
                opening_span,
            },
        ) {
            Err(TemplateError::DirectiveOperand(mut wait)) => {
                wait.frames
                    .push(DirectiveFrame::Template(Box::new(TemplateFrame {
                        build: build_state,
                        construction: construction_context,
                        stage: TemplateStage::Body(start),
                    })));
                return Err(TemplateError::DirectiveOperand(wait));
            }
            result => result?,
        }

        let mut finish = TemplateFinish {
            construction_context,
            build_state,
            construction_span,
            control_flow_validation,
            preparation_mode,
            complete_independent_body: context.is_numeric_body_root(),
            structural_child: matches!(position, TemplatePosition::BodyChild { .. }),
        };
        let receiver_shape = finish
            .construction_context
            .pending_receiver()
            .map(|(_, shape)| shape)
            .or_else(|| finish.construction_context.pending_payload_shape());
        let forward = if receiver_shape.is_some() {
            receiver_shape
        } else {
            finish
                .construction_context
                .contributions
                .iter()
                .find_map(|entry| match entry.evidence {
                    ContributionEvidence::Retained {
                        element_shape,
                        needs_replay: true,
                        ..
                    } => Some(element_shape),
                    _ => None,
                })
        };
        if let Some(forward) = forward
            && (receiver_shape.is_some() || finish.construction_context.output().is_none())
        {
            // An inferred constant expression owns its numeric domain. Replay
            // can establish its members before const preparation. A joined
            // template cannot complete its parent's pending positions here.
            if preparation_mode == TemplatePreparationMode::ConstRequired
                && !(finish.complete_independent_body
                    && receiving.retain_inferred_output
                    && receiver_shape.is_none())
            {
                let construction = &finish.construction_context;
                let store = construction.store();
                let retained_control = construction
                    .control_flow_node_id()
                    .and_then(|id| store.get_node(id))
                    .and_then(|node| match &node.kind {
                        TemplateIrNodeKind::RetainedNumericIntake(role) => {
                            Some((role.required_const_rejection(), node.span))
                        }
                        _ => None,
                    });
                let (reason, span) = retained_control.unwrap_or((
                    InvalidTemplateStructureReason::RuntimeValueInConstTemplateHead,
                    construction_span,
                ));
                return Err(templates::invalid_template_structure(reason, span).into());
            }
            if !receiving.retain_inferred_output && receiver_shape.is_none() {
                return Err(templates::invalid_template_structure(
                    InvalidTemplateStructureReason::OrderedConstruction {
                        restriction: OrderedConstructionRestriction::MissingEvidence,
                    },
                    construction_span,
                )
                .into());
            }
            let shape = if receiver_shape.is_some() {
                // A head operand retains its whole shape. Applying it does not
                // construct another collection around the receiver.
                forward
            } else {
                let mut state = context.numeric_state_mut();
                let environment = type_interner.environment();
                for entry in &finish.construction_context.contributions {
                    let exact = entry.evidence.known_result_type();
                    if let Some(exact) = exact {
                        if let Ok(element) = super::template_body_parser::contribution_element_type(
                            entry.position,
                            exact,
                            entry.span,
                            environment,
                        ) {
                            finish.construction_context.inferred_element =
                                Some((element, entry.span));
                        }
                        // This is only a hint. The authored join owns a failed projection.
                        break;
                    }
                }
                let mut joint = None;
                for entry in &finish.construction_context.contributions {
                    let ContributionEvidence::Retained {
                        element_shape: shape,
                        exact_type: None,
                        weak: None,
                        ..
                    } = entry.evidence
                    else {
                        continue;
                    };
                    if !shape_has_forward_leaf(&state, shape) {
                        if let Some((receiver, span)) = finish.construction_context.inferred_element
                        {
                            state.defer_template_literal_hint(shape, receiver, span);
                        }
                        if let Some(prior) = joint {
                            state.defer_template_literal_peers(prior, shape);
                        } else {
                            joint = Some(shape);
                        }
                    }
                }
                let element =
                    if let Some((type_id, span)) = finish.construction_context.inferred_element {
                        // A comparison may still await its operands while its Bool
                        // result is exact. Do not send such slots through a numeric
                        // forward class or use the fill to infer their element type.
                        if finish.construction_context.declares_receiver {
                            let output = ConstructionOutput::from_inferred_element(
                                type_id,
                                type_interner.environment_mut_for_derived_types(),
                            );
                            finish.construction_context.bind_slot_output(output);
                        }
                        state.intern_shape(KnownShape::Concrete { type_id, span })?
                    } else {
                        forward
                    };
                state.intern_shape(KnownShape::Collection {
                    element,
                    fixed_capacity: None,
                })?
            };
            let mut retained_positions = Vec::new();
            let typed_errors = typed_error_summary_from_operands(expression_builder, |visit| {
                finish
                    .construction_context
                    .visit_authored_operand_fragments(
                        context,
                        expression_builder,
                        &mut retained_positions,
                        visit,
                    )
            })?;
            let mut store = context.template_ir_store.borrow_mut();
            store.transfer_template_intakes_to_replay(
                context.numeric_domain_id(),
                &retained_positions,
            )?;
            let intakes = finish
                .construction_context
                .contributions
                .iter()
                .enumerate()
                .filter(|(_, entry)| {
                    matches!(entry.evidence, ContributionEvidence::Retained { .. })
                })
                .map(|(index, entry)| {
                    let intake = store.claim_expression_intake(entry.node)?;
                    // The draft still owns the authored role, even if the child exposes no slots.
                    let structural_child = deferred_operand(&intake.expression.items).is_some_and(|template| {
                        matches!(&*template.replay.borrow(), TemplateReplay::Pending(draft)
                            if draft.finish.structural_child || matches!(draft.finish.build_state.kind, TemplateType::SlotInsert(_)))
                    });
                    Ok(ReplayOperand { index, structural_child, value: ReplayValue::Pending(intake) })
                })
                .collect::<Result<Vec<_>, InfrastructureFailure>>()?;

            // Replay runs inside numeric completion, including for a constant
            // initializer. Finishing this template must not start it again.
            finish.complete_independent_body = false;
            return Err(TemplateError::DeferredConstruction(std::rc::Rc::new(
                DeferredTemplateConstruction {
                    shape,
                    replay: std::cell::RefCell::new(TemplateReplay::Pending(Box::new(
                        TemplateReplayDraft {
                            finish,
                            intakes,
                            retained_positions,
                        },
                    ))),
                    typed_errors,
                },
            )));
        }
        if finish.construction_context.waits_for_head() {
            let child = Box::new(super::template_body_parser::PendingChild::new(
                finish, context,
            ));
            if position == TemplatePosition::Value {
                let shape = context
                    .numeric_state_mut()
                    .intern_shape(KnownShape::Concrete {
                        type_id: child.output()?.result_type(),
                        span: construction_span,
                    })?;
                return Err(TemplateError::DeferredConstruction(std::rc::Rc::new(
                    DeferredTemplateConstruction {
                        shape,
                        // This is a structural marker, not an expression value.
                        typed_errors: RetainedFailures::default(),
                        replay: std::cell::RefCell::new(TemplateReplay::Structural(Some(child))),
                    },
                )));
            }
            return Ok(NestedTemplate::Waiting(child));
        }
        finish_template(
            finish,
            DeferredExpressionServices {
                context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            },
        )
        .map(NestedTemplate::Prepared)
        .map_err(|error| match error {
            TemplateError::DirectiveOperand(mut wait) => {
                if let Some(DirectiveFrame::TemplateFinish(frame)) = wait.frames.last_mut() {
                    frame.end_position = Some(token_stream.position());
                }
                TemplateError::DirectiveOperand(wait)
            }
            error => error,
        })
    }
}
impl DeferredTemplateConstruction {
    /// Structural body children and inserts keep the same slots across both
    /// declaration and numeric suspension. Only an insert skips a loose position.
    pub(super) fn forward_slots(&self, parent: &mut TemplateConstructionContext) -> bool {
        let mut replay = self.replay.borrow_mut();
        let TemplateReplay::Pending(draft) = &mut *replay else {
            return false;
        };
        let insert = matches!(draft.finish.build_state.kind, TemplateType::SlotInsert(_));
        if insert || draft.finish.structural_child {
            draft.finish.forward_slots(parent);
        }
        insert
    }

    pub(super) fn receiver_schema(
        &self,
    ) -> Result<Option<super::tir::TirSlotSchema<Option<ConstructionOutput>>>, InfrastructureFailure>
    {
        match &*self.replay.borrow() {
            TemplateReplay::Pending(draft) => draft.finish.construction_context.pending_schema(),
            _ => Ok(None),
        }
    }
}

pub(super) fn deferred_operand(
    items: &[ExpressionRpnItem],
) -> Option<&DeferredTemplateConstruction> {
    let ExpressionRpnItem::PendingNumericExpression { expression, .. } = single_operand(items)?
    else {
        return None;
    };
    let DeferredExpression::Template(template) = expression.as_ref() else {
        return None;
    };
    Some(template)
}

pub(super) fn take_structural_operand(
    items: &[ExpressionRpnItem],
) -> Option<Box<super::template_body_parser::PendingChild>> {
    let mut replay = deferred_operand(items)?.replay.borrow_mut();
    let TemplateReplay::Structural(child) = &mut *replay else {
        return None;
    };
    child.take()
}
pub(crate) fn complete_deferred_template<'env>(
    deferred: &DeferredTemplateConstruction,
    value_mode: ValueMode,
    session: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let DeferredTemplateConstruction { shape, replay, .. } = deferred;
    let shape = *shape;
    if let Some(DirectiveFrame::TemplateTypedReplay(frame)) = session
        .session_services()
        .context
        .directive_frame_if(|frame| matches!(frame, DirectiveFrame::TemplateTypedReplay(_)))
    {
        if !matches!(&*replay.borrow(), TemplateReplay::Resolving) {
            return Err(invalid_template_replay(
                "a typed replay resumed outside its owner",
            ));
        }
        return complete_typed_replay(deferred, *frame, value_mode, session);
    }
    let resumed = session
        .session_services()
        .context
        .directive_frame_if(|frame| matches!(frame, DirectiveFrame::TemplateReplay(_)));
    if resumed.is_some() && !matches!(&*replay.borrow(), TemplateReplay::Resolving) {
        return Err(invalid_template_replay(
            "a template replay resumed outside its owner",
        ));
    }
    let resumed = match resumed {
        Some(DirectiveFrame::TemplateReplay(frame)) if frame.finalizing => {
            if let Err(error) = session.resolve_template_intake_positions(&frame.retained_positions)
            {
                if let ExpressionParseError::DirectiveOperand(mut wait) = error {
                    wait.frames.push(DirectiveFrame::TemplateReplay(frame));
                    return Err(ExpressionParseError::DirectiveOperand(wait));
                }
                return Err(error);
            }
            let output = frame
                .output
                .ok_or_else(|| invalid_template_replay("a finishing replay lost its receiver"))?;
            let value = finish_replay_after_intakes(frame.finish, output, value_mode, session)?;
            *replay.borrow_mut() = TemplateReplay::Complete(value.id());
            return Ok(value);
        }
        other => other,
    };
    let (
        mut finish,
        mut intakes,
        retained_positions,
        saved,
        inference,
        inference_complete,
        contribution,
    ) = if let Some(DirectiveFrame::TemplateReplay(frame)) = resumed {
        let TemplateReplayFrame {
            finish,
            intakes,
            retained_positions,
            output,
            pending_payload,
            pending_receiver,
            inference,
            inference_complete,
            contribution,
            finalizing: _,
        } = *frame;
        (
            finish,
            intakes,
            retained_positions,
            Some((output, pending_payload, pending_receiver)),
            inference,
            inference_complete,
            contribution,
        )
    } else {
        let mut replay = replay.borrow_mut();
        if let TemplateReplay::Complete(value) = *replay {
            return Ok(session.session_services().expression_builder.own(value));
        }
        let work = std::mem::replace(&mut *replay, TemplateReplay::Resolving);
        drop(replay);
        match work {
            TemplateReplay::Pending(draft) => {
                let TemplateReplayDraft {
                    finish,
                    intakes,
                    retained_positions,
                } = *draft;
                (finish, intakes, retained_positions, None, None, false, None)
            }
            TemplateReplay::Typed {
                template,
                positions,
            } => {
                return complete_typed_replay(
                    deferred,
                    TemplateTypedReplayFrame {
                        template,
                        positions,
                    },
                    value_mode,
                    session,
                );
            }
            TemplateReplay::Structural(_) => {
                return Err(invalid_template_replay(
                    "a structural operand escaped template intake",
                ));
            }
            TemplateReplay::Resolving | TemplateReplay::Complete(_) => {
                return Err(invalid_template_replay(
                    "a retained template operand re-entered source completion",
                ));
            }
        }
    };
    let construction = &mut finish.construction_context;
    let pending_payload = saved
        .map(|(_, pending_payload, _)| pending_payload)
        .unwrap_or_else(|| construction.pending_payload_shape().is_some());
    let pending_receiver = saved.map(|(_, _, receiver)| receiver).unwrap_or_else(|| {
        construction.pending_receiver().map(|(index, _)| {
            // pending_receiver reads this same head's boundary.
            let head = construction.head_receiver.take().unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "pending receiver has no head"
                )
            });
            (index, head.span)
        })
    });
    let mut retained_failure = None;
    let selected = saved.and_then(|(output, _, _)| output);
    for operand in intakes
        .iter_mut()
        .filter(|_| selected.is_none() && !inference_complete)
    {
        if pending_payload {
            break;
        }
        let index = operand.index;
        let entry = &mut construction.contributions[index];
        let receiver = pending_receiver.filter(|(boundary, _)| index == *boundary);
        if inference.is_some_and(|(waiting, _)| index < waiting) {
            continue;
        }
        if receiver.is_none()
            && !inference.is_some_and(|(waiting, _)| index == waiting)
            && !matches!(
                entry.evidence,
                ContributionEvidence::Retained {
                    exact_type: None,
                    weak: None,
                    ..
                }
            )
        {
            continue;
        }
        let (intake_site, result) =
            if let Some((waiting, site)) = inference.filter(|(waiting, _)| *waiting == index) {
                let _ = waiting;
                (site, session.resume_template_operand())
            } else {
                let ReplayValue::Pending(intake) =
                    std::mem::replace(&mut operand.value, ReplayValue::Consumed)
                else {
                    crate::compiler_bug!(
                        CompilerStage::AstConstruction,
                        "replay consumed an operand twice"
                    )
                };
                let site = intake.site;
                let result = session.resolve_template_operand(
                    DeferredNumericExpression {
                        span: entry.span,
                        ..intake.expression
                    },
                    intake.policy,
                );
                (site, result)
            };
        let result = match result {
            Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                wait.frames.push(DirectiveFrame::TemplateReplay(Box::new(
                    TemplateReplayFrame {
                        finish,
                        intakes,
                        retained_positions,
                        output: None,
                        pending_payload,
                        pending_receiver,
                        inference: Some((index, intake_site)),
                        inference_complete: false,
                        contribution: None,
                        finalizing: false,
                    },
                )));
                return Err(ExpressionParseError::DirectiveOperand(wait));
            }
            result => result,
        };
        if let Some((_, site)) = receiver {
            let value = result?;
            let node = entry.node;
            let services = session.session_services();
            let expression = services.expression_builder.view_owned(value)?;
            let ExpressionOperationView::Template(template) = expression.operation() else {
                return Err(invalid_template_replay(
                    "a retained receiver was not a template",
                ));
            };
            let reference = template.tir_reference;
            let (output, declaration, schema) = {
                let mut store = services.context.template_ir_store.borrow_mut();
                let schema =
                    super::tir::open_receiver_schema(&store, reference)?.ok_or_else(|| {
                        invalid_template_replay("the retained receiver lost its slots")
                    })?;
                let root = store.get_template(reference.root).ok_or_else(|| {
                    invalid_template_replay("the retained receiver lost its root")
                })?;
                let output = root.output;
                let declaration = root.declaration_site.unwrap_or(super::tir::TemplateSite {
                    span: template.span,
                    owner: None,
                });
                store.install_completed_numeric_intake(intake_site, value.id(), None)?;
                store.install_child(node, &reference, false)?;
                (output, declaration, schema)
            };
            let declaration = services.context.template_site_owners.resolve(declaration);
            install_receiver(construction, output, declaration, site, schema, |_| {
                Ok(node)
            })?;
            break;
        }
        let value = result.and_then(|value| {
            let result_type = session
                .session_services()
                .expression_builder
                .view_owned(value)?
                .require_single(ValueReceiverContext::TemplateInterpolation)?;
            Ok((result_type, value.id()))
        });
        match value {
            Ok((result_type, value)) => {
                entry.evidence = ContributionEvidence::Ready(result_type);
                operand.value = ReplayValue::Ready {
                    site: intake_site,
                    value,
                };
            }
            Err(error) => {
                retained_failure = Some((index, error));
                break;
            }
        }
    }
    let output = match selected {
        Some(output) => output,
        None => match select_inferred_output(
            construction,
            &mut session.session_services(),
            retained_failure,
        ) {
            Ok(output) => output,
            Err(TemplateError::DirectiveOperand(mut wait)) => {
                wait.frames.push(DirectiveFrame::TemplateReplay(Box::new(
                    TemplateReplayFrame {
                        finish,
                        intakes,
                        retained_positions,
                        output: None,
                        pending_payload,
                        pending_receiver,
                        inference: None,
                        inference_complete: true,
                        contribution: None,
                        finalizing: false,
                    },
                )));
                return Err(ExpressionParseError::DirectiveOperand(wait));
            }
            Err(error) => return Err(error.into()),
        },
    };
    // Numeric replay already owns the result. It cannot hand a second
    // structural continuation to a head that has finished parsing.
    if contribution.is_none()
        && let Err(error) =
            complete_declarations(construction, Some(output), &mut session.session_services())
    {
        if let TemplateError::DirectiveOperand(mut wait) = error {
            wait.frames.push(DirectiveFrame::TemplateReplay(Box::new(
                TemplateReplayFrame {
                    finish,
                    intakes,
                    retained_positions,
                    output: Some(output),
                    pending_payload,
                    pending_receiver,
                    inference: None,
                    inference_complete: true,
                    contribution: None,
                    finalizing: false,
                },
            )));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        return Err(error.into());
    }
    let (mut intakes, mut entries, mut resumed_operand) = match contribution {
        Some(frame) => (frame.intakes, frame.entries, Some(frame.current)),
        None => (
            intakes.into_iter().peekable(),
            std::mem::take(&mut construction.contributions)
                .into_iter()
                .enumerate(),
            None,
        ),
    };
    let expected =
        output.interpolation_expected_type(session.session_services().type_interner.environment());
    loop {
        let resumed = resumed_operand.take();
        let (index, entry) = match resumed {
            Some((index, entry, _, _)) => (index, entry),
            None => match entries.next() {
                Some(entry) => entry,
                None => break,
            },
        };
        if pending_receiver.is_some_and(|(boundary, _)| index == boundary) {
            intakes.next();
            continue;
        }
        hint_contribution(&entry, output, &mut session.session_services());
        let replayed = if let Some((_, _, site, structural_child)) = resumed {
            let value = match session.resume_template_operand() {
                Ok(value) => value,
                Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                    wait.frames.push(DirectiveFrame::TemplateReplay(Box::new(
                        TemplateReplayFrame {
                            finish,
                            intakes: Vec::new(),
                            retained_positions,
                            output: Some(output),
                            pending_payload,
                            pending_receiver,
                            inference: None,
                            inference_complete: true,
                            contribution: Some(ReplayContributionFrame {
                                intakes,
                                entries,
                                current: (index, entry, site, structural_child),
                            }),
                            finalizing: false,
                        },
                    )));
                    return Err(ExpressionParseError::DirectiveOperand(wait));
                }
                Err(error) => return Err(error),
            };
            Some((site, value.id(), structural_child))
        } else {
            match intakes.next_if(|operand| operand.index == index) {
                Some(ReplayOperand {
                    value: ReplayValue::Ready { site, value },
                    structural_child,
                    ..
                }) => Some((site, value, structural_child)),
                Some(ReplayOperand {
                    value: ReplayValue::Pending(intake),
                    structural_child,
                    ..
                }) => {
                    // A fill borrows the whole contract. An ordinary child can
                    // instead occupy one row of a nested ordered receiver.
                    if let Some(template) = deferred_operand(&intake.expression.items)
                        && let TemplateReplay::Pending(child) = &mut *template.replay.borrow_mut()
                        && child
                            .finish
                            .construction_context
                            .pending_payload_shape()
                            .is_some()
                    {
                        let services = session.session_services();
                        let environment =
                            services.type_interner.environment_mut_for_derived_types();
                        let child = &mut child.finish.construction_context;
                        let target = if !child.is_slot_insert_head
                            && let ConstructionOutput::Ordered { element_type, .. } = output
                            && let Some(row) = super::tir::collection_receiver_output(
                                ExpectedType::Known(element_type),
                                environment,
                            ) {
                            row
                        } else {
                            output.unbounded(environment)
                        };
                        child.set_output(target);
                    }
                    let value = session.resolve_template_operand(
                        DeferredNumericExpression {
                            expected: if matches!(intake.expression.expected, ExpectedType::Infer)
                                && matches!(
                                    entry.evidence,
                                    ContributionEvidence::Retained { weak: Some(_), .. }
                                ) {
                                expected
                            } else {
                                intake.expression.expected
                            },
                            span: entry.span,
                            ..intake.expression
                        },
                        intake.policy,
                    );
                    let value = match value {
                        Ok(value) => value,
                        Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                            wait.frames.push(DirectiveFrame::TemplateReplay(Box::new(
                                TemplateReplayFrame {
                                    finish,
                                    intakes: Vec::new(),
                                    retained_positions,
                                    output: Some(output),
                                    pending_payload,
                                    pending_receiver,
                                    inference: None,
                                    inference_complete: true,
                                    contribution: Some(ReplayContributionFrame {
                                        intakes,
                                        entries,
                                        current: (index, entry, intake.site, structural_child),
                                    }),
                                    finalizing: false,
                                },
                            )));
                            return Err(ExpressionParseError::DirectiveOperand(wait));
                        }
                        Err(error) => return Err(error),
                    };
                    Some((intake.site, value.id(), structural_child))
                }
                Some(_) => {
                    return Err(invalid_template_replay(
                        "receiver operand reached contribution replay",
                    ));
                }
                None => None,
            }
        };
        complete_contribution(
            construction,
            output,
            entry,
            pending_payload && construction.is_slot_insert_head
                || pending_receiver.is_some_and(|(boundary, _)| index > boundary),
            replayed,
            &mut session.session_services(),
        )?;
    }
    finish_inferred_structural_children(construction, output, session.session_services())?;
    let type_id = output.result_type();
    if !pending_payload {
        let services = session.session_services();
        let mut state = services.context.numeric_state_mut();
        register_shape_witness(
            &mut state,
            services.type_interner.environment(),
            shape,
            type_id,
            finish.construction_span,
        );
    }
    prepare_template_finish(&finish, &mut session.session_services())?;
    if let Err(error) = session.resolve_template_intake_positions(&retained_positions) {
        if let ExpressionParseError::DirectiveOperand(mut wait) = error {
            wait.frames.push(DirectiveFrame::TemplateReplay(Box::new(
                TemplateReplayFrame {
                    finish,
                    intakes: Vec::new(),
                    retained_positions,
                    output: Some(output),
                    pending_payload,
                    pending_receiver,
                    inference: None,
                    inference_complete: true,
                    contribution: None,
                    finalizing: true,
                },
            )));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        return Err(error);
    }
    let value = finish_replay_after_intakes(finish, output, value_mode, session)?;
    *replay.borrow_mut() = TemplateReplay::Complete(value.id());
    Ok(value)
}

fn complete_typed_replay<'env>(
    deferred: &DeferredTemplateConstruction,
    frame: TemplateTypedReplayFrame,
    value_mode: ValueMode,
    session: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<OwnedExpr, ExpressionParseError> {
    if let Err(error) = session.resolve_template_intake_positions(&frame.positions) {
        if let ExpressionParseError::DirectiveOperand(mut wait) = error {
            wait.frames
                .push(DirectiveFrame::TemplateTypedReplay(Box::new(frame)));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        return Err(error);
    }
    let services = session.session_services();
    let output = services
        .context
        .template_ir_store
        .borrow()
        .get_template(frame.template.tir_reference.root)
        .ok_or_else(|| invalid_template_replay("a typed template lost its composed root"))?
        .output;
    let value = finish_replayed_template(
        frame.template,
        None,
        output,
        output.is_ordered(),
        value_mode,
        services,
    )?;
    *deferred.replay.borrow_mut() = TemplateReplay::Complete(value.id());
    Ok(value)
}

fn finish_replay_after_intakes<'env>(
    finish: TemplateFinish,
    output: ConstructionOutput,
    value_mode: ValueMode,
    session: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<OwnedExpr, ExpressionParseError> {
    // A closed ordered expression has the same value boundary as one that
    // never suspended. Structural children and open receivers still need their
    // TIR; finalisation of a retained expression can fold text, not collections.
    let ordinary_ordered = !finish.structural_child
        && output.is_ordered()
        && !matches!(finish.build_state.kind, TemplateType::SlotInsert(_));
    let prepared = finish_prepared_template(finish, session.session_services())?;
    let value = finish_replayed_template(
        prepared.template,
        Some(&prepared.preparation),
        output,
        ordinary_ordered && !prepared.preparation.facts.has_open_slots,
        value_mode,
        session.session_services(),
    )?;
    Ok(value)
}

fn finish_replayed_template(
    template: Template,
    preparation: Option<&TemplatePreparation>,
    output: ConstructionOutput,
    closed_ordered: bool,
    value_mode: ValueMode,
    services: DeferredExpressionServices<'_, '_>,
) -> Result<OwnedExpr, ExpressionParseError> {
    // Ordinary const-function expressions execute against live operands. A local
    // `#` initializer must publish its value now, just as on the non-replay path.
    if closed_ordered
        && (!services.context.is_const_body() || services.context.kind.is_constant_context())
        && let Some(folded) = try_fold_template_expression(
            &template,
            template.span,
            value_mode,
            services.context,
            preparation,
            services.context.has_const_functions(),
            services.expression_builder,
            services.const_values,
            services.string_table,
            services.type_interner.environment(),
        )
        .map_err(ExpressionTypingError::from)?
    {
        return Ok(folded);
    }
    retain_template_expression(
        services.expression_builder,
        template,
        output.result_type(),
        value_mode,
        services.context,
    )
}

fn invalid_template_replay(message: &str) -> ExpressionParseError {
    InfrastructureFailure::internal(CompilerStage::AstConstruction, message).into()
}

fn template_allows_runtime_plans(
    mode: TemplateControlFlowValidationMode,
    context: &ScopeContext,
) -> bool {
    matches!(mode, TemplateControlFlowValidationMode::RuntimeCapable) && !context.is_const_body()
}

fn prepare_template_finish(
    finish: &TemplateFinish,
    services: &mut DeferredExpressionServices<'_, '_>,
) -> Result<(), TemplateError> {
    let construction = &finish.construction_context;
    if construction.is_ordered() && !matches!(finish.build_state.kind, TemplateType::SlotInsert(_))
    {
        reject_ordered_lane_restrictions(&finish.build_state, finish.construction_span)?;
    }
    if construction.control_flow_node_id().is_some() {
        prepare_control_flow_render_units(
            construction,
            ControlFlowRenderUnitRequest {
                allow_runtime_plans: template_allows_runtime_plans(
                    finish.control_flow_validation,
                    services.context,
                ),
                style: &finish.build_state.style,
                context: services.context,
                expression_builder: services.expression_builder,
                const_values: services.const_values,
                string_table: services.string_table,
                environment: services.type_interner.environment_mut_for_derived_types(),
            },
        )?;
    }
    Ok(())
}

/// Gives lone predicates the explicit `Bool` their completed wrapper declared.
fn narrow_lone_predicates(
    context: &ScopeContext,
    root: super::tir::TemplateIrId,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> Result<(), TemplateError> {
    let mut store = context.template_ir_store.borrow_mut();
    if !store
        .get_template(root)
        .is_some_and(|template| template.summary.has_implied_predicates)
    {
        return Ok(());
    }
    let schema = super::tir::collect_tir_slot_schema(&store, root)?;
    let mut narrowed = schema.narrowed_predicates().peekable();
    if narrowed.peek().is_none() {
        return Ok(());
    }
    let parameter = super::template_head_parser::core_directives::value_slot_parameter(
        builtin_type_ids::BOOL,
        type_interner,
    );
    for loop_id in narrowed {
        store.narrow_predicate(loop_id, parameter, expression_builder, const_values)?;
    }
    Ok(())
}

pub(super) fn finish_template(
    finish: TemplateFinish,
    mut services: DeferredExpressionServices<'_, '_>,
) -> PreparedTemplateConstructionResult {
    prepare_template_finish(&finish, &mut services)?;
    finish_prepared_template(finish, services)
}

fn finish_prepared_template(
    finish: TemplateFinish,
    services: DeferredExpressionServices<'_, '_>,
) -> PreparedTemplateConstructionResult {
    let TemplateFinish {
        mut construction_context,
        build_state,
        construction_span,
        control_flow_validation,
        preparation_mode,
        complete_independent_body,
        structural_child,
    } = finish;
    let DeferredExpressionServices {
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = services;
    let has_control_flow = construction_context.control_flow_node_id().is_some();
    let is_insert_carrier = construction_context.carrier_insert.is_some();
    let construction_is_ordered = construction_context.is_ordered();
    let is_application = construction_context.head_receiver.is_some();
    let skip_linear_formatting = construction_is_ordered || build_state.unbound_named_insert;
    let head_receiver = if has_control_flow {
        None
    } else {
        construction_context.head_receiver.take()
    };

    // Finish parser-emitted TIR with a provisional kind. The kind is
    // updated after classification once the TIR-native composition block
    // below has produced the final post-composition reference.
    //
    // Prepared control-flow owner roots are at Formatted phase because
    // render-unit preparation has installed formatted body content. Linear
    // templates start at Parsed; linear formatting installs the formatted
    // reference below.
    let owner_phase = if has_control_flow {
        TemplateTirPhase::Formatted
    } else {
        TemplateTirPhase::Parsed
    };
    let mut tir_reference = construction_context.finish(
        build_state.style.to_owned(),
        build_state.kind.to_owned(),
        owner_phase,
    )?;
    if !skip_linear_formatting {
        install_formatted_tir_reference_for_linear_template(
            &mut tir_reference,
            has_control_flow,
            &build_state.style,
            context,
            expression_builder,
            const_values,
            string_table,
        )?;
    }

    if let Some(receiver) = head_receiver.as_ref() {
        let mut store = context.template_ir_store.borrow_mut();
        let template_id = tir_reference.root;
        let root = store
            .get_template(template_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Head receiver application started from an absent template.",
                )
            })?
            .root;
        let composed = apply_head_receiver(
            &mut store,
            root,
            Some(receiver),
            None,
            &mut WrapperApplicationInputs {
                expressions: expression_builder,
                const_values,
                string_table,
                allow_runtime_plans: template_allows_runtime_plans(
                    control_flow_validation,
                    context,
                ),
                external_package_registry: Some(context.external_package_registry.as_ref()),
            },
            type_interner.environment_mut_for_derived_types(),
            context,
        )?;
        tir_reference.root = store.push_structurally_derived_template(template_id, composed)?;
    }

    // Routing lifts a control-headed insert's children out of this root. Keep
    // a shared control as one aggregate contribution so branches and iterations
    // reach the receiver together.
    if matches!(build_state.kind, TemplateType::SlotInsert(_))
        && has_control_flow
        && !construction_is_ordered
    {
        super::tir::route_control_insert_as_one_contribution(
            &mut context.template_ir_store.borrow_mut(),
            &mut tir_reference,
        )?;
    }
    if skip_linear_formatting && !tir_reference.phase.is_at_least(TemplateTirPhase::Composed) {
        tir_reference.phase = TemplateTirPhase::Composed;
    }

    if !structural_child {
        narrow_lone_predicates(
            context,
            tir_reference.root,
            type_interner,
            expression_builder,
            const_values,
        )?;
    }

    {
        let mut store = context.template_ir_store.borrow_mut();
        let root = store.get_template(tir_reference.root).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Completed template was absent while validating its slot schema.",
            )
        })?;
        if root.summary.has_open_slots_or_guards()
            || root.summary.insert_contribution_count != 0
            || matches!(root.kind, TemplateType::SlotInsert(_))
        {
            let schema = super::tir::collect_tir_slot_schema(&store, tir_reference.root)?;
            if let Some(conflict) = schema.conflict() {
                let later = context.template_site_owners.resolve(conflict.later.site());
                let earlier = context
                    .template_site_owners
                    .resolve(conflict.earlier.site());
                let draft = templates::invalid_template_slot(
                    conflict.reason,
                    conflict.key.name(),
                    None,
                    conflict.later.span,
                );
                let draft = later.apply_primary(draft);
                return Err(earlier
                    .apply(draft, LabelDraftMessage::PreviousDeclaration)
                    .into());
            }
            store.remember_completed_slot_schema(tir_reference, std::rc::Rc::new(schema));
        }
    }

    // A const-required template whose scope is an independent numeric root owns its retained
    // numeric positions: no enclosing statement body will complete them, so complete them here
    // before preparation reads the authoritative view. A const-required template expression
    // parsed inside another constant context joins that parent's domain and is deliberately
    // excluded; its positions stay with the enclosing scope instead of being drained here.
    let mut frame = TemplateFinishFrame {
        scope: None,
        end_position: None,
        build_state,
        construction_span,
        control_flow_validation,
        preparation_mode,
        structural_child,
        is_insert_carrier,
        is_application,
        tir_reference,
    };
    if matches!(preparation_mode, TemplatePreparationMode::ConstRequired)
        && complete_independent_body
    {
        let result = complete_numeric_body(
            BodyDraft::new(),
            context,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        );
        if let Err(error) = result {
            if let ExpressionParseError::DirectiveOperand(mut wait) = error {
                frame.scope = Some(context.suspend());
                wait.frames
                    .push(DirectiveFrame::TemplateFinish(Box::new(frame)));
                return Err(TemplateError::DirectiveOperand(wait));
            }
            return Err(error.into());
        }
    }
    finish_prepared_after_numeric(
        frame,
        DeferredExpressionServices {
            context,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        },
    )
}

fn resume_template_finish(
    frame: TemplateFinishFrame,
    services: DeferredExpressionServices<'_, '_>,
) -> PreparedTemplateConstructionResult {
    let context = frame
        .scope
        .as_ref()
        .ok_or_else(DirectiveFrame::wrong_owner)?
        .resume(services.context);
    let result =
        crate::compiler_frontend::ast::statements::numeric_body_completion::resume_numeric_body(
            DeferredExpressionServices {
                context: &context,
                type_interner: &mut *services.type_interner,
                expression_builder: &mut *services.expression_builder,
                const_values: &mut *services.const_values,
                string_table: &mut *services.string_table,
                path_fork: &mut *services.path_fork,
            },
        );
    if let Err(error) = result {
        if let ExpressionParseError::DirectiveOperand(mut wait) = error {
            wait.frames
                .push(DirectiveFrame::TemplateFinish(Box::new(frame)));
            return Err(TemplateError::DirectiveOperand(wait));
        }
        return Err(error.into());
    }
    finish_prepared_after_numeric(
        frame,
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

fn finish_prepared_after_numeric(
    frame: TemplateFinishFrame,
    services: DeferredExpressionServices<'_, '_>,
) -> PreparedTemplateConstructionResult {
    let TemplateFinishFrame {
        scope: _,
        end_position: _,
        mut build_state,
        construction_span,
        control_flow_validation,
        preparation_mode,
        structural_child,
        is_insert_carrier,
        is_application,
        tir_reference,
    } = frame;
    let DeferredExpressionServices {
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork: _,
    } = services;

    // Preparation from the effective TirView of the final
    // reference (post-composition).
    //
    // The reference is now either a composed root with slots expanded and
    // inserts consumed, or a formatted linear root. Preparation reads
    // that authoritative view — preserving exact root, phase and view context
    // identity — without a separate TIR allocation.
    let (template_preparation, capacity_bound) = {
        let store = context.template_ir_store.borrow();
        let view = TirView::with_minimum_phase(
            &store,
            tir_reference.root,
            tir_reference.phase,
            TemplateTirPhase::Composed,
            tir_reference.context,
        )
        .map_err(TemplateError::from)?;
        let preparation = prepare_tir_view_with_source_scope(
            &view,
            expression_builder,
            const_values,
            if build_state.unbound_named_insert
                || is_insert_carrier
                || context.in_const_initializer_body()
            {
                // Carriers leave const preparation to the consuming fill. Interpreted
                // initializers prepare again with all lexical control and TIR bindings.
                TemplatePreparationMode::Value
            } else {
                preparation_mode
            },
            context,
        )?;
        // Structural children can be copied, formatted or flattened by the
        // parent. Only the enclosing value has their final expression sites.
        let capacity_bound = if preparation.facts.has_retained_numeric_intakes {
            if !structural_child {
                context
                    .numeric_state_mut()
                    .defer_capacity_proof(tir_reference);
            }
            None
        } else {
            let retain_calls = (context.in_required_declaration()
                || context.stages_expression_calls())
                && !context.in_discarded_payload();
            let proof = prove_fixed_template_capacity(
                &view,
                type_interner.environment(),
                expression_builder,
                const_values,
                string_table,
                if retain_calls {
                    CapacityProofMode::Retained
                } else {
                    CapacityProofMode::Complete
                },
            )?;
            // An enclosing selector may skip a whole expression argument.
            // Without a selected proof its independent bound is still due.
            if !structural_child && proof.deferred && !context.in_required_declaration() {
                context
                    .numeric_state_mut()
                    .defer_capacity_proof(tir_reference);
            }
            proof.root_bound
        };
        (preparation, capacity_bound)
    };

    build_state.refresh_kind_from_preparation(&template_preparation.facts);
    let is_insert = matches!(build_state.kind, TemplateType::SlotInsert(_));

    // Write the parser-local classification through the store owner before
    // constructing the durable handle. All later consumers read this TIR entry through the
    // handle.
    let template_id = tir_reference.root;
    let mut template_ir_store = context.template_ir_store.borrow_mut();
    template_ir_store.set_template_kind(template_id, build_state.kind)?;
    if is_application {
        template_ir_store.mark_receiver_application(template_id)?;
    }
    if let Some(bound) = capacity_bound {
        template_ir_store.set_capacity_bound(template_id, bound)?;
    }
    if let Some(kind) = template_preparation.stored_template_kind() {
        template_ir_store.remember_stored_template_kind(tir_reference, kind);
    }
    if let Some(directive_span) = build_state.slot_insert_directive_span {
        template_ir_store.set_slot_insert_directive_span(template_id, directive_span)?;
    }
    drop(template_ir_store);

    let template = Template {
        tir_reference,
        span: construction_span,
        body_only_directive_span: build_state.body_only_directive_span,
    };

    // Validate a fill before storage or guard-only discard. A retained
    // control can already contain an unresolved insert in its body.
    let facts = template_preparation.facts;
    if is_insert && (facts.has_escaped_insert_helpers || facts.has_retained_numeric_intakes)
        || facts.has_escaped_insert_helpers
            && matches!(
                control_flow_validation,
                TemplateControlFlowValidationMode::RuntimeCapable
            )
    {
        let store = context.template_ir_store.borrow();

        validate_runtime_template_control_flow_slot_artifacts(
            &template,
            &store,
            expression_builder,
        )?;
    }

    // An inner application has already consumed its own fills. A surviving
    // insert cannot cross another fill, even if the latter is stored or discarded.
    let escaped_fill = is_insert && facts.has_escaped_insert_helpers;
    let escaped_constant = matches!(preparation_mode, TemplatePreparationMode::ConstRequired)
        && !is_insert_carrier
        && matches!(
            template_preparation.outcome,
            TemplatePreparationOutcome::Runtime(RuntimeTemplateReason::SlotContribution)
        );
    if escaped_fill || escaped_constant {
        let store = context.template_ir_store.borrow();
        let view = TirView::with_minimum_phase(
            &store,
            tir_reference.root,
            tir_reference.phase,
            TemplateTirPhase::Composed,
            tir_reference.context,
        )?;
        if let Some(site) = first_escaped_insert_site(&view, expression_builder)? {
            let reason = if escaped_fill {
                InvalidTemplateSlotReason::InsertTargetsUnknownNamedSlot
            } else {
                InvalidTemplateSlotReason::NamedInsertOutsideParentSlot
            };
            return Err(templates::invalid_template_slot(
                reason,
                site.slot_name,
                site.insert_name,
                site.span.or(construction_span),
            )
            .into());
        }
    }

    increment_frontend_counter(FrontendCounter::TemplateCount);
    match control_flow_validation {
        TemplateControlFlowValidationMode::ConstRequired => {
            increment_frontend_counter(FrontendCounter::ConstTemplateCount);
        }
        TemplateControlFlowValidationMode::RuntimeCapable => {
            increment_frontend_counter(FrontendCounter::RuntimeTemplateCount);
        }
    }

    Ok(PreparedTemplateConstruction {
        template,
        preparation: template_preparation,
        retained_slot_default: build_state.retained_slot_default,
    })
}

fn default_nested_style_for_source_path(
    source_path: PathId,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Option<Style> {
    if !is_moth_template_content_constant_path(source_path, string_table, path_fork) {
        return None;
    }

    Some(markdown_default_style())
}

pub(crate) fn is_moth_template_content_constant_path(
    source_path: PathId,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> bool {
    if path_fork
        .component(source_path)
        .is_none_or(|id| string_table.resolve(id) != SYNTHETIC_CONTENT_CONSTANT_NAME)
    {
        return false;
    }

    path_fork
        .parent(source_path)
        .and_then(|parent| path_fork.component(parent))
        .map(|name| string_table.resolve(name).to_owned())
        .is_some_and(|source_name| {
            source_name.ends_with(SourceFileKind::MothTemplate.extension_suffix())
        })
}

fn markdown_default_style() -> Style {
    let mut style = Style::default();
    style.id = "markdown";
    style.formatter = Some(markdown_formatter());
    style.body_whitespace_policy = BodyWhitespacePolicy::StyleDirectiveControlled;
    style
}

fn apply_default_style_if_needed(
    build_state: &mut TemplateBuildState,
    parsed_head: &ParsedTemplateHead,
    default_style: Option<&Style>,
) {
    // An `if from` guard selects a body; it does not choose how that body is formatted.
    // Its guard template therefore takes the ambient default style like an ordinary nested
    // control-flow child, unless the head authored its own formatter or style directive.
    let supplied_guard_uses_default_style = matches!(build_state.kind, TemplateType::Supplied(_))
        && build_state.style.id.is_empty()
        && build_state.style.formatter.is_none()
        && build_state.style.body_whitespace_policy
            == BodyWhitespacePolicy::DefaultTemplateBehavior
        && !build_state.style.suppress_child_templates;

    if parsed_head.has_explicit_template_directive && !supplied_guard_uses_default_style {
        return;
    }

    if !matches!(
        build_state.kind,
        TemplateType::String | TemplateType::StringFunction | TemplateType::Supplied(_)
    ) {
        return;
    }

    if let Some(default_style) = default_style {
        build_state.style = default_style.to_owned();
    }
}

fn reject_ordered_lane_restrictions(
    build_state: &TemplateBuildState,
    span: Option<SourceSpan>,
) -> Result<(), TemplateError> {
    if let Some(restriction) = build_state.style.ordered_output_restriction() {
        let source = build_state
            .style
            .ordered_directive_site
            .map(|(_, source)| source);
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::OrderedConstruction { restriction },
            source.or(span),
        )
        .into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/create_template_node/mod.rs"]
mod create_template_node_tests;

#[cfg(test)]
#[path = "tests/ordered_construction/mod.rs"]
mod ordered_construction_tests;
