//! Template node construction orchestrator.
//!
//! WHAT: Provides `Template::new()` — the main entry point for creating a
//! template AST node from a token stream. Delegates to focused submodules
//! for head parsing, body parsing, composition, formatting, and folding.
//!
//! WHY: Template construction crosses several tightly ordered responsibilities. Keeping the
//! orchestration here and the implementation details in sibling modules makes the stage boundary
//! explicit without rebuilding template state in later frontend phases.
//!
//! ## Runtime metadata ownership
//!
//! `Template::new()` is the authoritative owner of final runtime template metadata.
//! It finalizes the parser-owned TIR root and writes the classified kind to the
//! owning TIR entry before returning. AST finalization consumes that TIR reference
//! rather than rebuilding parser structure.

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
        receiverless_interpolation: bool,
        text_body_interpolation: bool,
        infer_generic_element: bool,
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
    /// Creates a new template node by parsing the token stream.
    ///
    /// This is the main public entry point. It delegates to:
    /// 1. `parse_template_head` — head directives, expressions, style config
    /// 2. `parse_template_body` — body string tokens, nested templates, slots
    /// 3. Composition — child wrapper application, head-chain resolution
    /// 4. Formatting — style-directed body formatting
    /// 5. Validation — directive-owned warnings and slot insertion checks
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
        construction_context.receiverless_interpolation = matches!(
            position,
            TemplatePosition::BodyChild {
                receiverless_interpolation: true,
                ..
            },
        );
        construction_context.text_body_interpolation = matches!(
            position,
            TemplatePosition::BodyChild {
                text_body_interpolation: true,
                ..
            },
        );
        construction_context.infer_generic_element = matches!(
            position,
            TemplatePosition::BodyChild {
                infer_generic_element: true,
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
                &context.style_directives,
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

        if construction_context.output().is_ordered() {
            reject_ordered_lane_restrictions(
                &construction_context,
                &build_state,
                &direct_child_wrappers,
                construction_span,
            )?;
        }

        // Stage 3-5: render-unit shaping.
        //
        // Linear templates always install a TIR-formatted root. Control-flow
        // templates keep branch/body units structured so later folding/lowering
        // can stay lazy.
        let style = build_state.style.to_owned();
        let has_control_flow = construction_context.control_flow_node_id().is_some();
        let skip_linear_formatting = construction_context.output().is_ordered();
        if has_control_flow {
            prepare_control_flow_render_units(
                &construction_context,
                ControlFlowRenderUnitRequest {
                    style: &style,
                    context,
                    expression_builder,
                    const_values,
                    string_table,
                },
            )?;
        }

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
        let style = build_state.style.to_owned();
        if !skip_linear_formatting {
            install_formatted_tir_reference_for_linear_template(
                &mut tir_reference,
                has_control_flow,
                &style,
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
                receiving.complete_spread_source_wrapper && parsed_head.has_explicit_body,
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
            && context.is_numeric_body_root()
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
        template_ir_store.set_template_kind(template_id, build_state.kind.to_owned())?;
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

fn is_moth_template_content_constant_path(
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
