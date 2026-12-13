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
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::styles::markdown::markdown_formatter;
use crate::compiler_frontend::ast::templates::template::Template;
use crate::compiler_frontend::ast::templates::template::{
    BodyWhitespacePolicy, Style, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_body_parser::{
    NestedTemplateParseOptions, TemplateBodyEndPolicy, TemplateBodyParseRequest,
    parse_template_body,
};
use crate::compiler_frontend::ast::templates::template_build_state::TemplateBuildState;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBodyParseMode, TemplateControlFlowValidationMode, first_escaped_insert_site,
    validate_runtime_template_control_flow_slot_artifacts,
};
use crate::compiler_frontend::ast::templates::template_head_parser::{
    ParsedTemplateHead, TemplateHeadParseRequest, finish_child_decorators, parse_template_head,
};
use crate::compiler_frontend::ast::templates::template_render_units::{
    ControlFlowRenderUnitRequest, install_formatted_tir_reference_for_linear_template,
    prepare_control_flow_render_units,
};
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionOutput, OrderedReceiverRejection, RuntimeTemplateReason,
    TemplateConstructionContext, TemplateIrNodeId, TemplateIrNodeKind, TemplateIrStore,
    TemplatePreparation, TemplatePreparationMode, TemplatePreparationOutcome,
    TemplateReceivingEvidence, TemplateTirPhase, TemplateTirReference, TemplateWrapperReference,
    TirView, attach_wrapper_context_overlay, compose_tir_head_chain_from_template,
    prepare_tir_view_with_source_scope, resolve_construction_output,
};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;

use crate::builder_surface::SourceFileKind;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::numeric_construction::BodyDraft;
use crate::compiler_frontend::ast::statements::numeric_body_completion::complete_numeric_body;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::{
    InvalidTemplateSlotReason, InvalidTemplateStructureReason, OrderedConstructionRestriction,
};
use crate::compiler_frontend::instrumentation::{
    AstCounter, FrontendCounter, add_ast_counter, increment_frontend_counter,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
#[cfg(test)]
use crate::compiler_frontend::{
    datatypes::environment::TypeEnvironment, type_coercion::compatibility::TypeCompatibilityCache,
};

const SYNTHETIC_CONTENT_CONSTANT_NAME: &str = "content";

/// Template construction is the durable local error boundary for head/body/TIR work. It carries
/// source diagnostics and internal TIR or retained-syntax failures separately until the AST
/// caller selects its reporting lane.
type TemplateConstructionResult = Result<Template, TemplateError>;

/// The immediate result of nested template construction.
///
/// `Template` remains the durable two-field handle. The preparation is carried
/// only across the construction-to-fold boundary because it proves the exact
/// view that construction just validated. Runtime-capable callers discard it;
/// const-required callers pass it to folding. Storing it on the handle would
/// make preparation part of durable template identity.
#[derive(Debug)]
pub(crate) struct PreparedTemplateConstruction {
    pub(crate) template: Template,
    pub(crate) preparation: TemplatePreparation,
}

type PreparedTemplateConstructionResult = Result<PreparedTemplateConstruction, TemplateError>;

#[derive(Debug)]
pub(super) struct TemplateFinish {
    pub(super) construction_context: TemplateConstructionContext,
    pub(super) build_state: TemplateBuildState,
    pub(super) direct_child_wrappers: Vec<TemplateWrapperReference>,
    pub(super) construction_span: Option<SourceSpan>,
    pub(super) control_flow_validation: TemplateControlFlowValidationMode,
    pub(super) preparation_mode: TemplatePreparationMode,
    pub(super) complete_spread_source_wrapper: bool,
    pub(super) has_explicit_body: bool,
    pub(super) complete_independent_body: bool,
}

#[derive(Debug)]
pub(crate) struct DeferredTemplateConstruction {
    pub(crate) shape: crate::compiler_frontend::ast::numeric_known_shape::KnownShapeId,
    replay: std::cell::RefCell<TemplateReplay>,
    pub(crate) typed_errors: (
        Option<crate::compiler_frontend::ast::numeric_construction::TypedErrorFact>,
        Option<crate::compiler_frontend::ast::numeric_construction::TypedErrorFact>,
    ),
}

/// Replicated TIR positions share this one source completion. They do not copy its draft.
#[derive(Debug)]
enum TemplateReplay {
    Pending(Box<TemplateReplayDraft>),
    Resolving,
    Complete(crate::compiler_frontend::ast::expressions::expression_store::ExprId),
}

#[derive(Debug)]
struct TemplateReplayDraft {
    finish: TemplateFinish,
    intakes: Vec<(
        usize,
        crate::compiler_frontend::ast::templates::tir::PendingNumericTemplateIntake,
    )>,
    retained_positions: Vec<crate::compiler_frontend::ast::templates::tir::TemplateIrNodeId>,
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
    direct_child_wrappers: Vec<TemplateWrapperReference>,
    parse_options: NestedTemplateParseOptions,
    tables: TemplatePathTables<'a>,
    entry: Option<MothContentTemplateEntry>,
}

// -------------------------
//  Template Construction
// -------------------------

/// Placement contract for an authored outer template. Nested children use `Value`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TemplatePosition {
    Value,
    BodyChild {
        ordered_scalar: bool,
        text_body_interpolation: bool,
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
        direct_child_wrappers: Vec<TemplateWrapperReference>,
        position: TemplatePosition,
        receiving: TemplateReceivingEvidence,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
    ) -> TemplateConstructionResult {
        let default_style =
            default_nested_style_for_source_path(source_path, string_table, path_fork);
        let construction = Self::new_nested_template(
            token_stream,
            source_path,
            context,
            type_interner,
            expression_builder,
            const_values,
            direct_child_wrappers,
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
        )?;

        Ok(construction.template)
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
        direct_child_wrappers: Vec<TemplateWrapperReference>,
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
            direct_child_wrappers,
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
    }

    #[cfg(test)]
    #[allow(
        clippy::too_many_arguments,
        reason = "the interner is built here, so stream, scope, builders and tables stay separate"
    )]
    pub(crate) fn new(
        token_stream: &mut AstCursor<'_>,
        source_path: PathId,
        context: &ScopeContext,
        expression_builder: &mut AstExpressionBuilder,
        const_values: &mut ConstValueStore,
        templates_inherited: Vec<TemplateWrapperReference>,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
    ) -> TemplateConstructionResult {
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
            templates_inherited,
            TemplatePosition::Value,
            TemplateReceivingEvidence::infer(),
            string_table,
            path_fork,
        )
    }

    #[cfg(test)]
    #[allow(
        clippy::too_many_arguments,
        reason = "the interner is built here, so stream, scope, builders and tables stay separate"
    )]
    pub(crate) fn new_const_required(
        token_stream: &mut AstCursor<'_>,
        source_path: PathId,
        context: &ScopeContext,
        expression_builder: &mut AstExpressionBuilder,
        const_values: &mut ConstValueStore,
        templates_inherited: Vec<TemplateWrapperReference>,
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
            templates_inherited,
            TemplatePosition::Value,
            TemplateReceivingEvidence::infer(),
            string_table,
            path_fork,
        )
    }

    /// Construct a const-required template whose body is borrowed from a Moth source header.
    ///
    /// This crate boundary mirrors the independent source, scope, type, wrapper, table and
    /// provenance inputs used by the retained-header caller.
    #[allow(
        clippy::too_many_arguments,
        reason = "Moth-content construction keeps cursor, source path and scope, mutable type/expression/constant/string/path owners, child wrappers and outer provenance span separate"
    )]
    pub(crate) fn new_moth_content_constant_with_type_interner(
        token_stream: &mut AstCursor<'_>,
        source_path: PathId,
        context: &ScopeContext,
        type_interner: &mut AstTypeInterner<'_>,
        expression_builder: &mut AstExpressionBuilder,
        const_values: &mut ConstValueStore,
        direct_child_wrappers: Vec<TemplateWrapperReference>,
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
                direct_child_wrappers,
                parse_options: NestedTemplateParseOptions::const_required(),
                tables: TemplatePathTables {
                    string_table,
                    path_fork,
                },
                entry: Some(MothContentTemplateEntry::markdown(outer_span)),
            },
        )
    }

    /// Internal constructor for nested templates parsed from a template body.
    #[allow(
        clippy::too_many_arguments,
        reason = "recursive parsing keeps stream, scope, interner, builders, options and tables separate"
    )]
    pub(crate) fn new_nested_template(
        token_stream: &mut AstCursor<'_>,
        source_path: PathId,
        context: &ScopeContext,
        type_interner: &mut AstTypeInterner<'_>,
        expression_builder: &mut AstExpressionBuilder,
        const_values: &mut ConstValueStore,
        direct_child_wrappers: Vec<TemplateWrapperReference>,
        parse_options: NestedTemplateParseOptions,
        tables: TemplatePathTables<'_>,
    ) -> PreparedTemplateConstructionResult {
        Self::new_nested_template_with_entry(
            token_stream,
            source_path,
            context,
            type_interner,
            expression_builder,
            const_values,
            NestedTemplateConstruction {
                direct_child_wrappers,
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
    ) -> PreparedTemplateConstructionResult {
        let NestedTemplateConstruction {
            direct_child_wrappers,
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
        } = parse_options;
        let receiving = TemplateReceivingEvidence {
            text_receiver: receiving.text_receiver || position.is_entry(),
            ..receiving
        };
        // The parser-local build state accumulates head/body metadata while
        // parsing. The durable `Template` is constructed once after
        // authoritative TIR identity exists, not mutated throughout parsing.
        let mut build_state = TemplateBuildState::new();

        // A Moth-content donor has no authored `[`; ordinary and nested templates enter on one.
        let opening_span = entry.is_none().then(|| token_stream.current_span());

        let construction_span = entry
            .as_ref()
            .and_then(|entry| entry.outer_span)
            .or_else(|| Some(token_stream.current_span()));
        let mut construction_context =
            TemplateConstructionContext::new(context.template_ir_store.clone(), construction_span)
                .with_source_constraints(context.source_constraints());

        construction_context.text_body_interpolation = matches!(
            position,
            TemplatePosition::BodyChild {
                text_body_interpolation: true,
                ..
            },
        );

        construction_context.classified_head_spread = receiving.classified_head_spread;
        construction_context.ordered_spread_receiver = receiving.ordered_spread_receiver;

        let specialised_inferred_element = match (&context.generic_construction, opening_span) {
            (Some(facts), Some(span)) => facts.inferred_element(span)?,
            _ => None,
        };

        if entry.is_some()
            || specialised_inferred_element == Some(type_interner.environment().builtins().char)
        {
            construction_context.set_output(ConstructionOutput::Text);
        } else if let Some(element_type) = specialised_inferred_element {
            let collection_type = type_interner
                .environment_mut_for_derived_types()
                .intern_collection(element_type, None);
            construction_context.set_output(ConstructionOutput::Ordered {
                collection_type,
                element_type,
            });
        } else {
            match resolve_construction_output(
                receiving,
                type_interner.environment(),
                token_stream,
                string_table,
                crate::compiler_frontend::ast::templates::template_head_parser::TemplateHeadLookup { context, expression_builder, const_values, path_fork },
            ) {
                Ok(Some(output)) => construction_context.set_output(output),
                Ok(None) => {}
                Err(OrderedReceiverRejection::FixedDestination) => {
                    return Err(templates::invalid_template_structure(
                        InvalidTemplateStructureReason::OrderedConstruction {
                            restriction: OrderedConstructionRestriction::FixedDestination,
                        },
                        construction_span,
                    )
                    .into());
                }
                Err(OrderedReceiverRejection::RetainedPayload(error)) => return Err(error.into()),
            }
        }

        // ---------------------
        //  Parse template head
        // ---------------------
        //
        // A Moth content entry supplies the virtual `$md` directive effects without adding
        // wrapper tokens to the donor stream. Ordinary templates still parse their authored head.
        let (parsed_head, default_style, end_policy) = if let Some(entry) = entry {
            build_state.style = entry.style;
            (
                ParsedTemplateHead {
                    body_mode: TemplateBodyParseMode::Normal,
                    has_explicit_template_directive: true,
                    has_explicit_body: false,
                },
                Some(markdown_default_style()),
                TemplateBodyEndPolicy::DonorExhaustionIsClose,
            )
        } else {
            let parsed_head = parse_template_head(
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
            )?;
            if let Some((type_id, span)) = construction_context.unrouted_head_scalar {
                return Err(templates::invalid_template_structure(
                    InvalidTemplateStructureReason::UnsupportedTypeInTemplateHead { type_id },
                    span,
                )
                .into());
            }
            apply_default_style_if_needed(&mut build_state, &parsed_head, default_style.as_ref());
            (
                parsed_head,
                default_style,
                TemplateBodyEndPolicy::RequireClose,
            )
        };

        // Both decorator edges become one direct-child wrapper before the body
        // parser hands wrappers to nested templates and slot declarations.
        finish_child_decorators(&mut build_state, &context.template_ir_store)?;

        // Stage 2: Parse the template body (strings, nested templates, slots)
        parse_template_body(
            token_stream,
            &mut build_state,
            &mut construction_context,
            TemplateBodyParseRequest {
                context,
                end_policy,
                type_interner,
                expression_builder,
                const_values,
                body_mode: parsed_head.body_mode,
                direct_child_wrappers: &direct_child_wrappers,
                control_flow_validation,
                string_table,
                default_style: default_style.clone(),
                source_path,
                path_fork,
                opening_span,
            },
        )?;

        let mut finish = TemplateFinish {
            construction_context,
            build_state,
            direct_child_wrappers,
            construction_span,
            control_flow_validation,
            preparation_mode,
            complete_spread_source_wrapper: receiving.complete_spread_source_wrapper,
            has_explicit_body: parsed_head.has_explicit_body,
            complete_independent_body: context.is_numeric_body_root(),
        };
        use crate::compiler_frontend::ast::templates::tir::ContributionEvidence;
        let forward =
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
                });
        if let Some(forward) = forward
            && finish.construction_context.output().is_none()
        {
            if preparation_mode == TemplatePreparationMode::ConstRequired {
                use crate::compiler_frontend::ast::templates::tir::TemplateIrNodeKind;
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
            if !receiving.retain_inferred_output {
                return Err(templates::invalid_template_structure(
                    InvalidTemplateStructureReason::OrderedConstruction {
                        restriction: OrderedConstructionRestriction::MissingEvidence,
                    },
                    construction_span,
                )
                .into());
            }
            use crate::compiler_frontend::ast::numeric_known_shape::KnownShape;
            let mut state = context.numeric_state_mut();
            use crate::compiler_frontend::ast::numeric_known_shape::shape_has_forward_leaf;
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
                        finish.construction_context.inferred_element = Some((element, entry.span));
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
                    if let Some((receiver, span)) = finish.construction_context.inferred_element {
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
                    state.intern_shape(KnownShape::Concrete { type_id, span })?
                } else {
                    forward
                };
            let shape = state.intern_shape(KnownShape::Collection {
                element,
                fixed_capacity: None,
            })?;
            drop(state);
            let mut retained_positions = Vec::new();
            let typed_errors = crate::compiler_frontend::ast::expressions::parse_expression::typed_error_summary_from_operands(expression_builder, |visit| {
                finish.construction_context.visit_authored_operand_fragments(context, expression_builder, &mut retained_positions, visit)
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
                .map(|(index, entry)| Ok((index, store.claim_expression_intake(entry.node)?)))
                .collect::<Result<Vec<_>, InfrastructureFailure>>()?;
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
        finish_template(
            finish,
            crate::compiler_frontend::ast::numeric_construction::DeferredExpressionServices {
                context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            },
        )
    }
}

pub(crate) fn complete_deferred_template<'env>(
    deferred: &DeferredTemplateConstruction,
    value_mode: crate::compiler_frontend::value_mode::ValueMode,
    session: &mut impl crate::compiler_frontend::ast::numeric_construction::DeferredExpressionCompletion<
        'env,
    >,
) -> Result<
    crate::compiler_frontend::ast::expressions::expression_store::OwnedExpr,
    ExpressionParseError,
> {
    use crate::compiler_frontend::ast::numeric_construction::DeferredNumericExpression;
    use crate::compiler_frontend::ast::templates::template_body_parser::{
        complete_contribution, finish_inferred_controls, select_inferred_output,
    };
    use crate::compiler_frontend::ast::templates::tir::ContributionEvidence;
    use crate::compiler_frontend::compiler_messages::ValueReceiverContext;
    use crate::compiler_frontend::type_coercion::parse_context::ExpectedType;
    let DeferredTemplateConstruction { shape, replay, .. } = deferred;
    let shape = *shape;
    let TemplateReplayDraft {
        mut finish,
        intakes,
        retained_positions,
    } = {
        let mut replay = replay.borrow_mut();
        match *replay {
            TemplateReplay::Complete(value) => {
                return Ok(session.session_services().expression_builder.own(value));
            }
            TemplateReplay::Pending(_) => {}
            TemplateReplay::Resolving => {
                return Err(invalid_template_replay(
                    "a retained template operand re-entered source completion",
                ));
            }
        }
        let TemplateReplay::Pending(draft) =
            std::mem::replace(&mut *replay, TemplateReplay::Resolving)
        else {
            return Err(invalid_template_replay(
                "a retained template operand lost its source draft",
            ));
        };
        *draft
    };
    let construction = &mut finish.construction_context;
    let mut retained_failure = None;
    let mut intakes = intakes
        .into_iter()
        .map(|(index, intake)| (index, Some(intake), None))
        .collect::<Vec<_>>();
    for (index, intake, replayed) in &mut intakes {
        let entry = &mut construction.contributions[*index];
        if !matches!(
            entry.evidence,
            ContributionEvidence::Retained {
                exact_type: None,
                weak: None,
                ..
            }
        ) {
            continue;
        }
        let intake = intake
            .take()
            .ok_or_else(|| invalid_template_replay("authored operand lost its replay recipe"))?;
        let value = session
            .resolve_template_operand(
                DeferredNumericExpression {
                    items: intake.items,
                    expected: intake.expected,
                    value_mode: intake.value_mode,
                    suffix: intake.suffix,
                    span: entry.span,
                },
                intake.source_constraints,
            )
            .and_then(|value| {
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
                *replayed = Some((intake.site, value));
            }
            Err(error) => {
                retained_failure = Some((*index, error));
                break;
            }
        }
    }
    let services = session.session_services();
    let output = select_inferred_output(
        construction,
        services.context,
        services.type_interner,
        retained_failure,
    )?;
    let mut intakes = intakes.into_iter().peekable();
    let expected =
        output.interpolation_expected_type(session.session_services().type_interner.environment());
    for (index, entry) in std::mem::take(&mut construction.contributions)
        .into_iter()
        .enumerate()
    {
        let replayed = match intakes.next_if(|(position, _, _)| *position == index) {
            Some((_, None, Some(replayed))) => Some(replayed),
            Some((_, Some(intake), None)) => {
                let value = session.resolve_template_operand(
                    DeferredNumericExpression {
                        items: intake.items,
                        expected: if matches!(intake.expected, ExpectedType::Infer)
                            && matches!(
                                entry.evidence,
                                ContributionEvidence::Retained { weak: Some(_), .. }
                            ) {
                            expected
                        } else {
                            intake.expected
                        },
                        value_mode: intake.value_mode,
                        suffix: intake.suffix,
                        span: entry.span,
                    },
                    intake.source_constraints,
                )?;
                Some((intake.site, value.id()))
            }
            Some(_) => {
                return Err(invalid_template_replay(
                    "authored operand has an invalid replay state",
                ));
            }
            None => None,
        };
        complete_contribution(
            construction,
            output,
            entry,
            replayed,
            &mut session.session_services(),
        )?;
    }
    finish_inferred_controls(construction, output, session.session_services())?;
    let type_id = match output {
        ConstructionOutput::Ordered {
            collection_type, ..
        } => collection_type,
        ConstructionOutput::Text => {
            crate::compiler_frontend::datatypes::ids::builtin_type_ids::STRING
        }
    };
    {
        let services = session.session_services();
        let mut state = services.context.numeric_state_mut();
        crate::compiler_frontend::ast::numeric_known_shape::register_shape_witness(
            &mut state,
            services.type_interner.environment(),
            shape,
            type_id,
            finish.construction_span,
        );
    }
    prepare_template_finish(&finish, &mut session.session_services())?;
    session.resolve_template_intake_positions(&retained_positions)?;
    let template = finish_prepared_template(finish, session.session_services())?.template;
    let services = session.session_services();
    let value = crate::compiler_frontend::ast::expressions::parse_expression_templates::retain_template_expression(
        services.expression_builder, template, type_id, value_mode, services.context,
    )?;
    *replay.borrow_mut() = TemplateReplay::Complete(value.id());
    Ok(value)
}

fn invalid_template_replay(message: &str) -> ExpressionParseError {
    InfrastructureFailure::internal(CompilerStage::AstConstruction, message).into()
}

fn prepare_template_finish(
    finish: &TemplateFinish,
    services: &mut crate::compiler_frontend::ast::numeric_construction::DeferredExpressionServices<
        '_,
        '_,
    >,
) -> Result<(), TemplateError> {
    let construction = &finish.construction_context;
    if construction.is_ordered() {
        reject_ordered_lane_restrictions(
            construction,
            &finish.build_state,
            &finish.direct_child_wrappers,
            finish.construction_span,
        )?;
    }
    if construction.control_flow_node_id().is_some() {
        prepare_control_flow_render_units(
            construction,
            ControlFlowRenderUnitRequest {
                style: &finish.build_state.style,
                context: services.context,
                expression_builder: services.expression_builder,
                const_values: services.const_values,
                string_table: services.string_table,
            },
        )?;
    }
    Ok(())
}

pub(super) fn finish_template(
    finish: TemplateFinish,
    mut services: crate::compiler_frontend::ast::numeric_construction::DeferredExpressionServices<
        '_,
        '_,
    >,
) -> PreparedTemplateConstructionResult {
    prepare_template_finish(&finish, &mut services)?;
    finish_prepared_template(finish, services)
}

fn finish_prepared_template(
    finish: TemplateFinish,
    services: crate::compiler_frontend::ast::numeric_construction::DeferredExpressionServices<
        '_,
        '_,
    >,
) -> PreparedTemplateConstructionResult {
    let TemplateFinish {
        construction_context,
        mut build_state,
        direct_child_wrappers: _,
        construction_span,
        control_flow_validation,
        preparation_mode,
        complete_spread_source_wrapper,
        has_explicit_body,
        complete_independent_body,
    } = finish;
    let crate::compiler_frontend::ast::numeric_construction::DeferredExpressionServices {
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = services;
    let has_control_flow = construction_context.control_flow_node_id().is_some();
    let skip_linear_formatting = construction_context.is_ordered();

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

    {
        // Head-chain composition materializes slot routing as needed, while
        // `$before`/`$after` direct-child wrappers are represented as
        // wrapper-context overlays. Both passes update the parser-owned TIR
        // reference directly. There is no second template representation to
        // reconstruct here.
        //
        // Wrapper-context overlays are attached after head-chain composition
        // so they use the final child occurrence IDs. Slot-resolution
        // context lives on each composed child reference.

        let template_id = tir_reference.root;

        // --- Head-chain composition ---

        add_ast_counter(AstCounter::TemplateTirHeadChainCompositionCalls, 1);

        let original_root = {
            let store = context.template_ir_store.borrow();
            store
                .get_template(template_id)
                .map(|t| t.root)
                .ok_or_else(|| {
                    TemplateError::from(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Template head-chain composition started from a missing TIR root.",
                    ))
                })?
        };

        let composed_root = compose_tir_head_chain_from_template(
            &mut context.template_ir_store.borrow_mut(),
            expression_builder,
            const_values,
            template_id,
            string_table,
            matches!(
                control_flow_validation,
                TemplateControlFlowValidationMode::RuntimeCapable
            ),
            complete_spread_source_wrapper && has_explicit_body,
            Some(context.external_package_registry.as_ref()),
        )?;

        if composed_root != original_root {
            add_ast_counter(AstCounter::TemplateTirHeadChainCompositionHits, 1);

            let mut template_ir_store = context.template_ir_store.borrow_mut();
            let composed_template_id = template_ir_store.push_structurally_derived_template(
                    template_id,
                    composed_root,
                    crate::compiler_frontend::ast::templates::tir::DerivedTemplateMetadata::preserve_source(),
                )?;

            let phase = if tir_reference.phase.is_at_least(TemplateTirPhase::Formatted) {
                TemplateTirPhase::Formatted
            } else {
                TemplateTirPhase::Composed
            };

            tir_reference = TemplateTirReference {
                root: composed_template_id,
                phase,
                context: tir_reference.context,
            };
        }

        let wrapper_context_owns_direct_children = !build_state.child_wrappers.is_empty();

        // --- Wrapper-context overlay ---
        //
        // Record `$fresh` suppression and inherited wrapper-set context on
        // the final authoritative root after head-chain composition so the
        // occurrence keys match the structural root consumed downstream.
        if wrapper_context_owns_direct_children {
            attach_wrapper_context_overlay(
                &mut tir_reference,
                &build_state.child_wrappers,
                &context.template_ir_store,
            )
            .map_err(TemplateError::from)?;
        }
    }
    if skip_linear_formatting && !tir_reference.phase.is_at_least(TemplateTirPhase::Composed) {
        tir_reference.phase = TemplateTirPhase::Composed;
    }

    // A const-required template whose scope is an independent numeric root owns its retained
    // numeric positions: no enclosing statement body will complete them, so complete them here
    // before preparation reads the authoritative view. A const-required template expression
    // parsed inside another constant context joins that parent's domain and is deliberately
    // excluded; its positions stay with the enclosing scope instead of being drained here.
    if matches!(preparation_mode, TemplatePreparationMode::ConstRequired)
        && complete_independent_body
    {
        complete_numeric_body(
            BodyDraft::new(),
            context,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        )?;
    }

    // Preparation from the effective TirView of the final
    // reference (post-composition).
    //
    // The reference is now either a composed root with slots expanded and
    // inserts consumed, or a formatted linear root. Preparation reads
    // that authoritative view — preserving exact root, phase and view context
    // identity — without a separate TIR allocation.
    let template_preparation = {
        let store = context.template_ir_store.borrow();
        let view = TirView::with_minimum_phase(
            &store,
            tir_reference.root,
            tir_reference.phase,
            TemplateTirPhase::Composed,
            tir_reference.context,
        )
        .map_err(TemplateError::from)?;
        prepare_tir_view_with_source_scope(
            &view,
            expression_builder,
            const_values,
            preparation_mode,
            context,
        )?
    };

    build_state.refresh_kind_from_preparation(&template_preparation.facts);

    // A compile-time template has no parent template to receive an escaped `$in name: ...`
    // helper. Head-chain composition already ran, so a surviving contribution cannot be
    // routed and the constant would otherwise fail later as a generic non-foldable value.
    if matches!(preparation_mode, TemplatePreparationMode::ConstRequired)
        && matches!(
            template_preparation.outcome,
            TemplatePreparationOutcome::Runtime(RuntimeTemplateReason::SlotContribution)
        )
    {
        let escaped_insert = {
            let store = context.template_ir_store.borrow();
            let view = TirView::with_minimum_phase(
                &store,
                tir_reference.root,
                tir_reference.phase,
                TemplateTirPhase::Composed,
                tir_reference.context,
            )
            .map_err(TemplateError::from)?;
            first_escaped_insert_site(&view)?
        };
        if let Some(site) = escaped_insert {
            return Err(templates::invalid_template_slot(
                InvalidTemplateSlotReason::NamedInsertOutsideParentSlot,
                site.slot_name,
                site.insert_name,
                site.span.or(construction_span),
            )
            .into());
        }
    }

    // Write the parser-local classification through the store owner before
    // constructing the durable handle. All later consumers read this TIR entry through the
    // handle.
    let template_id = tir_reference.root;
    let mut template_ir_store = context.template_ir_store.borrow_mut();
    template_ir_store.set_template_kind(template_id, build_state.kind)?;
    if let Some(directive_span) = build_state.slot_insert_directive_span {
        template_ir_store.set_slot_insert_directive_span(template_id, directive_span)?;
    }
    drop(template_ir_store);

    let template = Template {
        tir_reference,
        span: construction_span,
        body_only_directive_span: build_state.body_only_directive_span,
    };

    if matches!(
        control_flow_validation,
        TemplateControlFlowValidationMode::RuntimeCapable
    ) && template_preparation.facts.has_escaped_insert_helpers
    {
        let store = context.template_ir_store.borrow();

        validate_runtime_template_control_flow_slot_artifacts(&template, &store)?;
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
    // A `$supplied` guard selects a body; it does not choose how that body is formatted.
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
    construction_context: &TemplateConstructionContext,
    build_state: &TemplateBuildState,
    direct_child_wrappers: &[TemplateWrapperReference],
    span: Option<SourceSpan>,
) -> Result<(), TemplateError> {
    if build_state.style.formatter.is_some() {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::OrderedConstruction {
                restriction: OrderedConstructionRestriction::Formatter,
            },
            span,
        )
        .into());
    }
    if build_state.child_wrapper_before.is_some() {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::OrderedConstruction {
                restriction: OrderedConstructionRestriction::Before,
            },
            span,
        )
        .into());
    }
    if build_state.child_wrapper_after.is_some() {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::OrderedConstruction {
                restriction: OrderedConstructionRestriction::After,
            },
            span,
        )
        .into());
    }
    if build_state.style.skip_parent_child_wrappers {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::OrderedConstruction {
                restriction: OrderedConstructionRestriction::Fresh,
            },
            span,
        )
        .into());
    }
    if !direct_child_wrappers.is_empty() {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::OrderedConstruction {
                restriction: OrderedConstructionRestriction::Wrapper,
            },
            span,
        )
        .into());
    }
    let store = construction_context.store();
    for &node_id in construction_context.root_children() {
        reject_ordered_lane_node(node_id, &store, span)?;
    }
    Ok(())
}

fn reject_ordered_lane_node(
    node_id: TemplateIrNodeId,
    store: &TemplateIrStore,
    span: Option<SourceSpan>,
) -> Result<(), TemplateError> {
    let Some(node) = store.get_node(node_id) else {
        return Ok(());
    };
    let restriction = match &node.kind {
        TemplateIrNodeKind::Slot { .. } | TemplateIrNodeKind::RuntimeSlotSite { .. } => {
            Some(OrderedConstructionRestriction::Slot)
        }
        TemplateIrNodeKind::InsertContribution { .. }
        | TemplateIrNodeKind::RuntimeSlotContributionSource { .. } => {
            Some(OrderedConstructionRestriction::Insert)
        }
        TemplateIrNodeKind::SuppliedGuard { .. } => Some(OrderedConstructionRestriction::Supplied),
        TemplateIrNodeKind::Sequence { children } => {
            for &child in children {
                reject_ordered_lane_node(child, store, span)?;
            }
            None
        }
        TemplateIrNodeKind::Conditional { body, .. } => {
            reject_ordered_lane_node(*body, store, span)?;
            None
        }
        TemplateIrNodeKind::Loop {
            body,
            aggregate_wrapper,
            ..
        } => {
            reject_ordered_lane_node(*body, store, span)?;
            if let Some(wrapper) = aggregate_wrapper {
                reject_ordered_lane_node(*wrapper, store, span)?;
            }
            None
        }
        _ => None,
    };
    if let Some(restriction) = restriction {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::OrderedConstruction { restriction },
            node.span.or(span),
        )
        .into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/create_template_node/mod.rs"]
mod create_template_node_tests;

#[cfg(test)]
#[path = "tests/ordered_construction_tests.rs"]
mod ordered_construction_tests;
