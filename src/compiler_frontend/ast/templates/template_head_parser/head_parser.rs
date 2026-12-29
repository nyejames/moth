//! Template head parsing orchestration.
//!
//! WHAT:
//! - Implements the top-level `parse_template_head(...)` loop.
//! - Owns token-category dispatch, separator handling, and stream-boundary checks.
//! - Delegates expression and directive behavior to focused helper modules.
//!
//! WHY:
//! - Keeps the main head parser readable while preserving strict control of which
//!   token kinds are valid in the head grammar.

use super::control_flow_suffix::{parse_if_suffix, parse_loop_suffix, parse_slot_predicate_suffix};
use super::core_directives::{
    GuardDeclaration, RetainedTemplateOperand, mark_template_body_whitespace_style_controlled,
    parse_in_target, parse_presence_guard_declaration, parse_raw_directive, parse_slot_declaration,
};
use super::directive_args::declaration_operand;
use super::handler_directives::apply_handler_style_directive;
use super::head_expressions::{
    TemplateHeadExpressionContext, push_parsed_template_head_expression,
    push_template_head_path_expression, record_stored_insert_operand,
    try_handle_template_value_in_template_head,
};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::{Declaration, DeclarationValue};
use crate::compiler_frontend::ast::const_eval::{
    ExplicitConstantPayload, explicit_constant_operand,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExpressionOperationView, ExpressionView, OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::parse_expression::create_expression_with_trailing_newline_policy;
use crate::compiler_frontend::ast::expressions::parse_expression_input::{
    ExpressionParseInput, ExpressionParseResources, NumericFragmentRetention,
    OrderedLiteralContext, OrderedLiteralReceiver,
};
use crate::compiler_frontend::ast::expressions::parse_expression_qualified_references::{
    QualifiedPathStatus, qualified_path_status,
};
use crate::compiler_frontend::ast::field_access::{
    StoredTemplateUse, materialize_constant_template_expression, private_field_error,
};
use crate::compiler_frontend::ast::file_value_resolution::generated_link_has_computed_key;
use crate::compiler_frontend::ast::file_value_resolution::{
    FileContentSource, file_content_source,
};
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeDeclarationRef;
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredExpressionServices, DeferredExpressionSuffix, DeferredNumericExpression,
};
use crate::compiler_frontend::ast::statements::numeric_body_completion::install_template_contribution_role;
use crate::compiler_frontend::ast::statements::numeric_body_completion::parse_independent_operand;
use crate::compiler_frontend::ast::templates::create_template_node::{
    TemplatePosition, deferred_operand,
};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::styles::whitespace::{
    TemplateWhitespacePassProfile, is_template_body_boundary_layout,
};
use crate::compiler_frontend::ast::templates::template::{
    BodyWhitespacePolicy, Formatter, SlotKey, Style, Template, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_build_state::TemplateBuildState;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBodyParseMode, TemplateControlFlowValidationMode,
};
use crate::compiler_frontend::ast::templates::tir::ConstructionOutput;
use crate::compiler_frontend::ast::templates::tir::public_const_rebuild::rebuild_const_template_reference;
use crate::compiler_frontend::ast::templates::tir::{
    ContributionPosition, TemplateConstructionContext, TemplateHeadForm, TemplateIrNodeId,
    reject_direct_slot_spread, resolve_wrapper_application,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::headers::binding_environment::ResolvedQualifiedTarget;
use crate::compiler_frontend::symbols::path_interner::PathId;

use crate::ast_log;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    templates, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticToken, InvalidExpressionReason, InvalidFieldAccessReason,
    InvalidTemplateDirectiveReason, InvalidTemplateStructureReason, OrderedConstructionRestriction,
    RedundantTemplateBodyRepair, TemplateHeadConflict, TemplateHeadConflictOwner,
    TemplateHeadConflictReason, TemplateHeadItemName, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::keywords::PRESENCE_GUARD_SPELLING;
use crate::compiler_frontend::source::{SourceSpan, SourceSpanCover};
use crate::compiler_frontend::style_directives::{
    StyleDirectiveKind, StyleDirectiveSpec, TemplateHeadCompatibility, TemplateHeadTag,
};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::syntax_errors::expression_position::spread_typo_span;
use crate::compiler_frontend::tokenizer::tokens::{TemplateBodyMode, TokenTag};
use crate::compiler_frontend::type_coercion::parse_context::{
    CastTargetContext, ExpectedType, cast_target_context_for_type_id, parse_expectation_for_type_id,
};
use crate::compiler_frontend::utilities::token_scan::{NestingDepth, classify_ast_bracket};
use crate::compiler_frontend::value_mode::ValueMode;

/// Template-head parsing is a stage-local join. It keeps a retained-data lifecycle failure in
/// `TemplateError` until template construction returns to the expression/emission boundary.
type TemplateHeadResult<T> = Result<T, TemplateError>;

pub(crate) struct HeadFrame {
    position: usize,
    state: TemplateHeadState,
}

/// Result of parsing a template head.
pub(crate) struct ParsedTemplateHead {
    pub(crate) body_mode: TemplateBodyParseMode,
    pub(crate) has_explicit_template_directive: bool,
}

pub(crate) struct TemplateHeadParseRequest<'a, 'types> {
    pub(crate) context: &'a ScopeContext,
    pub(crate) type_interner: &'a mut AstTypeInterner<'types>,
    pub(crate) expression_builder: &'a mut AstExpressionBuilder,
    pub(crate) const_values: &'a mut ConstValueStore,
    pub(crate) build_state: &'a mut TemplateBuildState,
    pub(crate) construction_context: &'a mut TemplateConstructionContext,
    pub(crate) control_flow_validation: TemplateControlFlowValidationMode,
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) path_fork:
        &'a mut crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    /// The opening `[` of this template, when the stream owns an authored one.
    pub(crate) opening_span: Option<SourceSpan>,
    pub(crate) single_expression_child: bool,
    pub(crate) position: TemplatePosition,
}

/// The first earlier item that carried one tag.
///
/// One record per tag slot replaces a growable list: the head only needs the earliest carrier
/// (required-absent checks) and the earliest blocker (blocking checks) of each fixed tag.
#[derive(Clone, Copy, Debug)]
struct FirstPresentHeadItem {
    name: TemplateHeadItemName,
    location: SourceSpanCover,
    order: u32,
}

/// The first earlier item that blocked one tag, with the rule reason its spec declared.
#[derive(Clone, Copy, Debug)]
struct FirstBlockingHeadItem {
    name: TemplateHeadItemName,
    location: SourceSpanCover,
    order: u32,
    reason: Option<TemplateHeadConflictReason>,
}

/// Aggregate tags for the fast check plus one first-item slot per tag for naming the conflict.
///
/// Tags are fixed one-bit constants, so the retained facts are a fixed-size `Copy` value and the
/// success path allocates nothing.
#[derive(Clone, Copy, Debug)]
struct TemplateHeadState {
    seen_tags: TemplateHeadTag,
    blocked_future_tags: TemplateHeadTag,
    first_present: [Option<FirstPresentHeadItem>; TemplateHeadTag::SLOT_COUNT],
    first_blocking: [Option<FirstBlockingHeadItem>; TemplateHeadTag::SLOT_COUNT],
    seen_item_count: u32,
    has_explicit_template_directive: bool,
    balanced_body: bool,
    has_unproven_receiver: bool,
    has_spread: bool,
    ordinary_items: u32,
}

impl Default for TemplateHeadState {
    fn default() -> Self {
        Self {
            seen_tags: TemplateHeadTag::empty(),
            blocked_future_tags: TemplateHeadTag::empty(),
            first_present: [None; TemplateHeadTag::SLOT_COUNT],
            first_blocking: [None; TemplateHeadTag::SLOT_COUNT],
            seen_item_count: 0,
            has_explicit_template_directive: false,
            balanced_body: false,
            has_unproven_receiver: false,
            has_spread: false,
            ordinary_items: 0,
        }
    }
}

const _: () = assert!(
    std::mem::size_of::<TemplateHeadState>() <= 768,
    "template-head state stays a fixed stack value for the tag table"
);

impl TemplateHeadState {
    /// The earliest earlier item whose own blocking rule rejects the incoming item.
    fn first_blocking_item(
        &self,
        incoming: &TemplateHeadCompatibility,
    ) -> Option<FirstBlockingHeadItem> {
        incoming
            .presence_tags
            .indices()
            .filter_map(|index| self.first_blocking[index])
            .min_by_key(|item| item.order)
    }

    /// The earliest earlier item that the incoming item's required-absent rule rejects.
    fn first_required_absent_item(
        &self,
        incoming: &TemplateHeadCompatibility,
    ) -> Option<FirstPresentHeadItem> {
        incoming
            .required_absent_tags
            .indices()
            .filter_map(|index| self.first_present[index])
            .min_by_key(|item| item.order)
    }

    /// The earliest item carrying any requested tag, for diagnostics that name that item.
    fn first_present_item(&self, tag: TemplateHeadTag) -> Option<FirstPresentHeadItem> {
        tag.indices()
            .filter_map(|index| self.first_present[index])
            .min_by_key(|item| item.order)
    }
}

fn enforce_head_compatibility(
    state: &TemplateHeadState,
    incoming: &TemplateHeadCompatibility,
    incoming_name: TemplateHeadItemName,
    incoming_span: impl Into<SourceSpanCover>,
) -> TemplateHeadResult<()> {
    let incoming_span = incoming_span.into();
    let blocked_by_earlier = state.blocked_future_tags.intersects(incoming.presence_tags);
    let requires_absent = state.seen_tags.intersects(incoming.required_absent_tags);
    if !blocked_by_earlier && !requires_absent {
        return Ok(());
    }

    let conflict = if let Some(earlier) = state.first_blocking_item(incoming) {
        TemplateHeadConflict {
            reason: earlier
                .reason
                .expect("every registered blocking rule declares its conflict reason"),
            owner: TemplateHeadConflictOwner::EarlierItem,
            earlier: earlier.name,
            earlier_span: earlier.location,
            incoming: incoming_name,
            incoming_span,
        }
    } else if let Some(earlier) = state.first_required_absent_item(incoming) {
        TemplateHeadConflict {
            reason: incoming
                .conflict_reason
                .expect("every registered required-absent rule declares its conflict reason"),
            owner: TemplateHeadConflictOwner::IncomingItem,
            earlier: earlier.name,
            earlier_span: earlier.location,
            incoming: incoming_name,
            incoming_span,
        }
    } else {
        crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "template-head compatibility tags rejected a pair that no retained item explains"
        )
    };

    Err(templates::invalid_template_structure(
        InvalidTemplateStructureReason::IncompatibleHeadItem { conflict },
        incoming_span.anchor,
    )
    .into())
}

/// Attach the current authored head-item span when a constructor did not
/// already provide one.
fn with_current_token_span(
    token_stream: &AstCursor,
    mut diagnostic: DiagnosticDraft,
) -> DiagnosticDraft {
    if diagnostic.primary_span().is_none() {
        diagnostic.set_primary_span(Some(token_stream.current_span()));
    }
    diagnostic
}

/// Returns the next non-newline token tag after the cursor's current token.
///
/// WHAT: used to distinguish the `[if from ...]` presence guard from an `if` suffix.
/// WHY: the keyword pair is a structural head form, while a bare `if` starts a trailing
///      control-flow suffix.
fn next_meaningful_tag_after_current(cursor: &AstCursor<'_>) -> Option<TokenTag> {
    let mut index = cursor.position().checked_add(1)?;
    loop {
        let tag = cursor.token_ref_at(index)?.tag();
        if tag != TokenTag::NEWLINE {
            return Some(tag);
        }
        index = index.checked_add(1)?;
    }
}

fn with_source_span(
    mut diagnostic: DiagnosticDraft,
    source_span: Option<SourceSpan>,
) -> DiagnosticDraft {
    if diagnostic.primary_span().is_none() {
        diagnostic.set_primary_span(source_span);
    }
    diagnostic
}

fn apply_head_compatibility(
    state: &mut TemplateHeadState,
    compatibility: &TemplateHeadCompatibility,
    name: TemplateHeadItemName,
    location: impl Into<SourceSpanCover>,
) {
    let location = location.into();
    let order = state.seen_item_count;
    state.seen_item_count = order.saturating_add(1);
    if matches!(name, TemplateHeadItemName::Expression) {
        state.ordinary_items += 1;
    }

    for index in compatibility.presence_tags.indices() {
        if state.first_present[index].is_none() {
            state.first_present[index] = Some(FirstPresentHeadItem {
                name,
                location,
                order,
            });
        }
    }
    for index in compatibility.blocks_future_tags.indices() {
        if state.first_blocking[index].is_none() {
            state.first_blocking[index] = Some(FirstBlockingHeadItem {
                name,
                location,
                order,
                reason: compatibility.conflict_reason,
            });
        }
    }

    state.seen_tags |= compatibility.presence_tags;
    state.blocked_future_tags |= compatibility.blocks_future_tags;
}

fn close_bodyless_template_head(
    head_state: &TemplateHeadState,
    closing_span: SourceSpan,
    position: TemplatePosition,
    applies_wrapper: bool,
    whole_insert: bool,
) -> TemplateHeadResult<ParsedTemplateHead> {
    use InvalidTemplateDirectiveReason as Reason;

    if position.is_entry() {
        let body_only = if position == TemplatePosition::BuilderRoot {
            TemplateHeadTag::PRESENCE_GUARD
        } else {
            TemplateHeadTag::PRESENCE_GUARD | TemplateHeadTag::INSERT_DIRECTIVE
        };
        if let Some(item) = head_state.first_present_item(body_only)
            && let TemplateHeadItemName::Directive(name) | TemplateHeadItemName::Keyword(name) =
                item.name
        {
            return Err(templates::invalid_template_directive(
                Some(name),
                Reason::WrongContext,
                item.location.anchor,
            )
            .with_local_primary_span_end(item.location.end)
            .into());
        }
    }

    let formatter_reason = if applies_wrapper {
        Reason::MissingAppliedFormatterBody
    } else if position.is_entry() {
        Reason::MissingEntryFormatterBody
    } else {
        Reason::MissingFormatterBody
    };
    // Check the directives that use `:` structurally before the formatter that styles its body.
    let required_body = [
        (TemplateHeadTag::PRESENCE_GUARD, Reason::MissingSuppliedBody),
        (
            TemplateHeadTag::INSERT_DIRECTIVE,
            Reason::MissingDirectiveBody,
        ),
        (TemplateHeadTag::FORMATTER_DIRECTIVE, formatter_reason),
    ];
    for (tags, reason) in required_body {
        // A whole-operand insert ends at the closing bracket by design. Its
        // operand already filled the slot, so no colon body is due.
        if whole_insert && tags == TemplateHeadTag::INSERT_DIRECTIVE {
            continue;
        }
        if head_state.seen_tags.intersects(tags)
            && let Some(item) = head_state.first_present_item(tags)
            && let TemplateHeadItemName::Directive(name) | TemplateHeadItemName::Keyword(name) =
                item.name
        {
            return Err(templates::invalid_template_directive(
                Some(name),
                reason,
                Some(closing_span),
            )
            .into());
        }
    }

    Ok(parsed_template_head(
        TemplateBodyParseMode::Normal,
        head_state,
    ))
}

/// Use the whitespace owner's boundary rules so authored whitespace that would render
/// is never mistaken for a missing body. Balanced bodies own their own text.
fn body_is_empty_after_layout(
    token_stream: &AstCursor<'_>,
    style: &Style,
    balanced_body: bool,
    string_table: &mut StringTable,
) -> TemplateHeadResult<bool> {
    if token_stream.current_tag() == TokenTag::TEMPLATE_CLOSE {
        return Ok(true);
    }
    if balanced_body
        || token_stream.current_tag() != TokenTag::STRING_SLICE_LITERAL
        || token_stream.peek_next_tag() != Some(TokenTag::TEMPLATE_CLOSE)
    {
        return Ok(false);
    }
    let Some(id) = token_stream.current_string_id_in(string_table)? else {
        return Ok(false);
    };
    let text = string_table.resolve(id);
    if matches!(
        style.body_whitespace_policy,
        BodyWhitespacePolicy::DefaultTemplateBehavior
    ) {
        return Ok(is_template_body_boundary_layout(
            text,
            TemplateWhitespacePassProfile::default_template_body(),
        ));
    }
    let Some(Formatter::Runs(formatter)) = &style.formatter else {
        return Ok(false);
    };
    Ok(formatter
        .pre_format_whitespace_passes
        .iter()
        .chain(&formatter.post_format_whitespace_passes)
        .any(|&profile| is_template_body_boundary_layout(text, profile)))
}

/// Only head roles that use the colon structurally can omit body content.
fn validate_empty_template_body(
    token_stream: &AstCursor<'_>,
    head_state: &TemplateHeadState,
    build_state: &TemplateBuildState,
    construction_context: &TemplateConstructionContext,
    colon: SourceSpan,
    string_table: &mut StringTable,
    position: TemplatePosition,
) -> TemplateHeadResult<()> {
    let ordered = construction_context.is_ordered();

    let has_ordinary_head = head_state.seen_tags.intersects(TemplateHeadTag::EXPRESSION);
    if head_state
        .seen_tags
        .intersects(TemplateHeadTag::INSERT_DIRECTIVE | TemplateHeadTag::PRESENCE_GUARD)
    {
        return Ok(());
    }

    if !body_is_empty_after_layout(
        token_stream,
        &build_state.style,
        head_state.balanced_body,
        string_table,
    )? {
        return Ok(());
    }

    if head_state.has_unproven_receiver
        || construction_context.receiver_site().is_some()
        || construction_context.has_head_insert
    {
        return Ok(());
    }

    let requires_body = head_state
        .seen_tags
        .intersects(TemplateHeadTag::FORMATTER_DIRECTIVE);
    let reason = if has_ordinary_head && requires_body {
        InvalidTemplateStructureReason::RedundantEmptyBody {
            repair: RedundantTemplateBodyRepair::SupplyContent,
        }
    } else if head_state.has_spread || ordered && has_ordinary_head {
        InvalidTemplateStructureReason::RedundantEmptyBody {
            repair: if matches!(position, TemplatePosition::BodyChild { .. }) {
                RedundantTemplateBodyRepair::PreserveCollection
            } else {
                RedundantTemplateBodyRepair::RemoveCollectionColon
            },
        }
    } else if ordered {
        InvalidTemplateStructureReason::OrderedConstruction {
            restriction: if matches!(
                position,
                TemplatePosition::BodyChild {
                    ordered_scalar: true,
                    ..
                }
            ) {
                OrderedConstructionRestriction::EmptyScalarChild
            } else {
                OrderedConstructionRestriction::EmptyBody
            },
        }
    } else if has_ordinary_head {
        InvalidTemplateStructureReason::RedundantEmptyBody {
            repair: if position.is_entry() {
                RedundantTemplateBodyRepair::EntryTextBody
            } else if head_state.ordinary_items > 1 {
                RedundantTemplateBodyRepair::ComposeText
            } else {
                RedundantTemplateBodyRepair::InterpolateText
            },
        }
    } else {
        InvalidTemplateStructureReason::EmptyBody {
            entry_fragment: position.is_entry(),
        }
    };
    Err(templates::invalid_template_structure(reason, Some(colon)).into())
}

fn parsed_template_head(
    body_mode: TemplateBodyParseMode,
    head_state: &TemplateHeadState,
) -> ParsedTemplateHead {
    ParsedTemplateHead {
        body_mode,
        has_explicit_template_directive: head_state.has_explicit_template_directive,
    }
}

/// Retained source evidence for one immutable head value.
enum HeadTemplateSource<'a> {
    Authored(&'a Template),
    Constant(ConstValueId),
}

fn resolve_head_template_source<'a>(
    declaration: &Declaration,
    context: &ScopeContext,
    expressions: &'a AstExpressionBuilder,
    const_values: &ConstValueStore,
    path_fork: &PathInternerFork,
) -> Result<Option<HeadTemplateSource<'a>>, InfrastructureFailure> {
    if declaration.value_mode.is_mutable() || context.rejects_const_initializer_operand(declaration)
    {
        return Ok(None);
    }
    // Named completed text is already an ordinary value. Its initializer can
    // retain an authored template solely to preserve the direct emission elsewhere.
    let bound_value = |declaration: &Declaration| {
        const_values
            .bound_string_for_path(&declaration.id)
            .or_else(|| declaration.value.default())
    };
    if let Some(constant) = bound_value(declaration) {
        return Ok(Some(HeadTemplateSource::Constant(constant)));
    }
    let mut initializer = declaration.value.initializer();
    let mut last = declaration.id;
    while let Some(initializer_id) = initializer {
        let alias = match expressions.view(initializer_id)?.operation() {
            ExpressionOperationView::Template(template) => {
                return Ok(Some(HeadTemplateSource::Authored(template)));
            }
            ExpressionOperationView::Constant(constant) => {
                return Ok(Some(HeadTemplateSource::Constant(constant)));
            }
            ExpressionOperationView::Reference(path) => path,
            ExpressionOperationView::Copy(place) if place.projections().next().is_none() => {
                place.metadata().root
            }
            _ => break,
        };
        if alias == last {
            break;
        }
        let local = path_fork
            .component(alias)
            .and_then(|name| context.get_reference(&name));
        let Some(target) = local
            .as_ref()
            .and_then(ScopeDeclarationRef::ready_declaration)
            .filter(|declaration| declaration.id == alias)
            .or_else(|| context.bound_module_declaration(&alias))
        else {
            break;
        };
        if target.value_mode.is_mutable() {
            break;
        }
        if let Some(constant) = bound_value(target) {
            return Ok(Some(HeadTemplateSource::Constant(constant)));
        }
        last = alias;
        initializer = target.value.initializer();
    }
    Ok(None)
}

fn operand_span(cursor: &AstCursor<'_>, start: usize, end: usize) -> SourceSpanCover {
    let first = cursor.span_at(start);
    match (first, cursor.span_at(end)) {
        (Some(first), Some(last)) => SourceSpanCover::between(first, last),
        _ => first.into(),
    }
}

fn parsed_head_item_span(
    cursor: &AstCursor<'_>,
    start: usize,
    selected_body_member: Option<SourceSpan>,
    expression: &Result<OwnedExpr, ExpressionParseError>,
    expressions: &AstExpressionBuilder,
) -> TemplateHeadResult<SourceSpanCover> {
    if let Some(selected) = selected_body_member {
        return Ok(Some(selected).into());
    }
    let template_operand = match expression {
        Ok(expression) => matches!(
            expressions.view(expression.id())?.operation(),
            ExpressionOperationView::Template(_)
        ),
        Err(ExpressionParseError::NumericDeferral(deferral)) => {
            matches!(deferral.suffix, DeferredExpressionSuffix::None)
                && deferred_operand(&deferral.items).is_some()
        }
        Err(_) => false,
    };
    if !template_operand {
        return Ok(cursor.span_at(start).into());
    }
    let mut end = cursor.position().saturating_sub(1);
    while end > start
        && cursor
            .token_ref_at(end)
            .is_some_and(|token| token.tag() == TokenTag::NEWLINE)
    {
        end -= 1;
    }
    Ok(operand_span(cursor, start, end.max(start)))
}

/// Bounds of an exact reference or inline-template operand through transparent grouping.
/// Grouped operands still go through the regular expression parser.
pub(crate) fn complete_head_operand(
    cursor: &AstCursor<'_>,
    mut start: usize,
) -> Option<(std::ops::RangeInclusive<usize>, usize)> {
    let tag_at = |index| cursor.token_ref_at(index).map(|token| token.tag());
    let mut groups = 0;
    while tag_at(start) == Some(TokenTag::OPEN_PARENTHESIS) {
        groups += 1;
        start = cursor.after_newlines(start + 1);
    }
    let tag = tag_at(start)?;
    let mut end = match tag {
        TokenTag::PATH if tag_at(start + 1) == Some(TokenTag::SYMBOL) => start + 1,
        TokenTag::SYMBOL | TokenTag::PATH => start,
        TokenTag::TEMPLATE_HEAD => cursor.bracket_closer_position(start)?,
        _ => return None,
    };
    let reference = tag != TokenTag::TEMPLATE_HEAD;
    let mut after = end + 1;
    loop {
        if reference
            && tag_at(after) == Some(TokenTag::DOT)
            && tag_at(after + 1) == Some(TokenTag::SYMBOL)
        {
            end = after + 1;
            after += 2;
        } else if groups > 0 {
            let (next, complete) = cursor.after_transparent_groups(after, 1);
            if !complete {
                return None;
            }
            groups -= 1;
            after = next;
        } else {
            break;
        }
    }
    StoredTemplateUse::head_item_terminator(cursor, after - 1)?;
    Some((start..=end, after - 1))
}

fn head_selection_members<'a>(
    cursor: &'a AstCursor<'_>,
    position: usize,
    last: usize,
) -> impl Iterator<Item = usize> + 'a {
    (position + 1..last).filter_map(move |index| {
        (cursor.token_ref_at(index)?.tag() == TokenTag::DOT).then_some(index + 1)
    })
}

/// Semantic result retained only on the cursor that will consume this item.
#[derive(Debug)]
pub(crate) enum PrescannedHeadRole {
    Ordinary,
    Structural,
    Insert,
    FrozenFileReceiver,
    /// A constant which is still a placeholder has no role yet. It reads as
    /// structural and is never cached, so a resumed parse sees the settled value.
    Pending(PathId),
    Receiver {
        source: PrescannedReceiver,
        end: usize,
    },
}

#[derive(Debug)]
pub(crate) enum PrescannedReceiver {
    Authored(
        Template,
        std::rc::Rc<crate::compiler_frontend::ast::templates::tir::TirSlotSchema>,
    ),
    Public(ConstValueId),
}

/// Read-only view of the name and value owners used by template-head intake.
#[derive(Clone, Copy)]
pub(crate) struct TemplateHeadLookup<'a> {
    pub(crate) context: &'a ScopeContext,
    pub(crate) expression_builder: &'a AstExpressionBuilder,
    pub(crate) const_values: &'a ConstValueStore,
    pub(crate) path_fork: &'a PathInternerFork,
    pub(crate) environment: &'a crate::compiler_frontend::datatypes::environment::TypeEnvironment,
}

impl TemplateHeadLookup<'_> {
    pub(crate) fn head_reference_blocks_body_text(
        self,
        cursor: &AstCursor<'_>,
        authored: std::ops::RangeInclusive<usize>,
        reference: std::ops::RangeInclusive<usize>,
        strings: &mut StringTable,
        receiver_only: bool,
    ) -> Result<(bool, Option<PathId>), ExpressionParseError> {
        let start = *authored.start();
        let blocks = |role: &PrescannedHeadRole| match role {
            PrescannedHeadRole::Ordinary => false,
            PrescannedHeadRole::Structural
            | PrescannedHeadRole::Insert
            | PrescannedHeadRole::Pending(_) => !receiver_only,
            PrescannedHeadRole::Receiver { .. } | PrescannedHeadRole::FrozenFileReceiver => true,
        };
        if let Some(fact) = cursor.head_roles().borrow().get(&start) {
            return Ok((blocks(fact), None));
        }
        let mut role =
            self.reference_role(cursor, *reference.start(), *reference.end(), strings, false)?;
        if let PrescannedHeadRole::Receiver { end, .. } = &mut role {
            *end = *authored.end();
        }
        let blocks_text = blocks(&role);
        if let PrescannedHeadRole::Pending(declaration) = role {
            return Ok((blocks_text, Some(declaration)));
        }
        cursor.head_roles().borrow_mut().insert(start, role);
        Ok((blocks_text, None))
    }

    /// Whether the receiver retained at `position` keeps whatever is routed to
    /// it, so a slot among that content is still open in the completed value.
    pub(crate) fn receiver_keeps_every_argument(
        self,
        cursor: &AstCursor<'_>,
        position: usize,
    ) -> bool {
        let roles = cursor.head_roles().borrow();
        let Some(PrescannedHeadRole::Receiver { source, .. }) = roles.get(&position) else {
            return false;
        };
        match source {
            PrescannedReceiver::Authored(_, schema) => schema.keeps_every_argument(),
            PrescannedReceiver::Public(value) => matches!(
                self.const_values.payload(*value),
                Some(ConstValuePayload::Template { template, .. })
                    if template.pattern().receivers.iter().all(|receiver| {
                        receiver.consumes_value && receiver.replay_condition.is_none()
                    })
            ),
        }
    }

    pub(crate) fn reference_is_insert(
        self,
        cursor: &AstCursor<'_>,
        reference: std::ops::RangeInclusive<usize>,
        strings: &mut StringTable,
    ) -> Result<bool, ExpressionParseError> {
        Ok(matches!(
            self.reference_role(cursor, *reference.start(), *reference.end(), strings, true)?,
            PrescannedHeadRole::Insert
        ))
    }

    pub(super) fn reference_role(
        self,
        cursor: &AstCursor<'_>,
        position: usize,
        last: usize,
        strings: &mut StringTable,
        insert_only: bool,
    ) -> Result<PrescannedHeadRole, ExpressionParseError> {
        use crate::compiler_frontend::headers::binding_environment::{
            NamespaceMemberLookup, NamespaceRecordSource, NamespaceValueMember,
            lookup_namespace_member,
        };
        use PrescannedHeadRole::{Ordinary, Structural};
        if let Some(path) = cursor
            .token_ref_at(position)
            .and_then(|token| token.path_syntax_id())
        {
            let resolved = match qualified_path_status(self.context, path) {
                QualifiedPathStatus::FileValue if position == last => {
                    use crate::compiler_frontend::folded_value::PublicFoldedValue;
                    return Ok(
                        match file_content_source(self.context, path, self.path_fork, strings)? {
                            Some(FileContentSource::Declaration(declaration)) => self
                                .declaration_selection_role(
                                    declaration,
                                    cursor,
                                    position,
                                    last,
                                    strings,
                                    insert_only,
                                )?,
                            Some(FileContentSource::Frozen(PublicFoldedValue::ConstTemplate {
                                template,
                                ..
                            })) if template.needs_application() => {
                                PrescannedHeadRole::FrozenFileReceiver
                            }
                            _ => Ordinary,
                        },
                    );
                }
                QualifiedPathStatus::Resolved(resolved) => resolved,
                _ => return Ok(Ordinary),
            };
            let declaration_path = match &resolved.target {
                ResolvedQualifiedTarget::Source { declaration_path }
                | ResolvedQualifiedTarget::Imported {
                    local_path: declaration_path,
                    ..
                } => declaration_path,
                ResolvedQualifiedTarget::External { .. } => return Ok(Ordinary),
            };
            return match self
                .context
                .shared
                .top_level_declarations
                .get_by_path(declaration_path)
            {
                Some(declaration) => self.declaration_selection_role(
                    declaration,
                    cursor,
                    position + 1,
                    last,
                    strings,
                    insert_only,
                ),
                None => Ok(Structural),
            };
        }
        let Some(name) = cursor.token_string_id_at_in(position, strings)? else {
            return Ok(Ordinary);
        };
        if let Some(reference) = self.context.get_reference(&name) {
            let Some(declaration) = reference.ready_declaration() else {
                return Ok(Ordinary);
            };
            return self.declaration_selection_role(
                declaration,
                cursor,
                position,
                last,
                strings,
                insert_only,
            );
        }
        if last > position
            && let Some(mut record) = self
                .context
                .file_visibility
                .as_ref()
                .and_then(|visibility| visibility.visible_namespace_records.get(&name))
        {
            for member in head_selection_members(cursor, position, last) {
                let Some(name) = cursor.token_string_id_at_in(member, strings)? else {
                    return Ok(Ordinary);
                };
                let has_following_dot = member < last;
                if has_following_dot
                    && matches!(record.record_source, NamespaceRecordSource::SourceFile(_))
                {
                    return Ok(Ordinary);
                }
                match lookup_namespace_member(record, name) {
                    NamespaceMemberLookup::ChildNamespace(child) if has_following_dot => {
                        record = child;
                    }
                    NamespaceMemberLookup::Value(NamespaceValueMember::SourceDeclaration(path))
                        if !has_following_dot =>
                    {
                        return match self.context.shared.top_level_declarations.get_by_path(path) {
                            Some(declaration) => self.declaration_selection_role(
                                declaration,
                                cursor,
                                member,
                                member,
                                strings,
                                insert_only,
                            ),
                            None => Ok(Structural),
                        };
                    }
                    _ => return Ok(Ordinary),
                }
            }
        }
        Ok(Ordinary)
    }

    fn declaration_selection_role(
        self,
        declaration: &Declaration,
        cursor: &AstCursor<'_>,
        position: usize,
        last: usize,
        strings: &mut StringTable,
        insert_only: bool,
    ) -> Result<PrescannedHeadRole, ExpressionParseError> {
        use PrescannedHeadRole::{Ordinary, Structural};
        if declaration.value_mode.is_mutable() {
            return Ok(Ordinary);
        }
        if position == last {
            return match resolve_head_template_source(
                declaration,
                self.context,
                self.expression_builder,
                self.const_values,
                self.path_fork,
            )? {
                Some(HeadTemplateSource::Authored(template)) => {
                    let reference = template.tir_reference;
                    let store = self.context.template_ir_store.borrow();
                    let kind = &store
                        .get_template(reference.root)
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::AstConstruction,
                                "Missing prescanned head template",
                            )
                        })?
                        .kind;
                    use crate::compiler_frontend::ast::templates::template::TemplateType;
                    if matches!(kind, TemplateType::SlotInsert(_)) {
                        Ok(if insert_only {
                            PrescannedHeadRole::Insert
                        } else {
                            Structural
                        })
                    } else if insert_only {
                        Ok(Ordinary)
                    } else if matches!(kind, TemplateType::SlotDefinition(_)) {
                        Ok(Structural)
                    } else if let Some(schema) =
                        crate::compiler_frontend::ast::templates::tir::open_receiver_schema(
                            &store, reference,
                        )?
                    {
                        Ok(PrescannedHeadRole::Receiver {
                            source: PrescannedReceiver::Authored(template.clone(), schema),
                            end: last,
                        })
                    } else {
                        Ok(Ordinary)
                    }
                }
                Some(HeadTemplateSource::Constant(value)) => {
                    Ok(self.constant_role(value, last, insert_only))
                }
                None if self.context.is_unresolved_constant_placeholder(declaration) => {
                    Ok(PrescannedHeadRole::Pending(declaration.id))
                }
                _ => Ok(Ordinary),
            };
        }
        if self.context.is_unresolved_constant_placeholder(declaration) {
            return Ok(PrescannedHeadRole::Pending(declaration.id));
        }
        // This declaration is already bound (including path and namespace selections).
        // Do not require its unqualified name to be visible a second time.
        let mut selected = self
            .context
            .is_explicit_compile_time_constant(declaration)
            .then(|| self.const_values.value_for_path(&declaration.id))
            .flatten();
        let mut field_type = declaration.type_id;
        for position in head_selection_members(cursor, position, last) {
            let Some(name) = cursor.token_string_id_at_in(position, strings)? else {
                return Ok(Structural);
            };
            // Prescanned receivers can skip ordinary postfix parsing. Use the declared common
            // field view, not the stored record, which also contains any active payload.
            let Some(field) = self.environment.field_for(field_type, name, self.path_fork) else {
                return Ok(Structural);
            };
            if !self.context.can_access_field(self.environment, field.name) {
                return Err(private_field_error(
                    self.environment,
                    field.name,
                    field.span,
                    cursor.span_at(position),
                    InvalidFieldAccessReason::PrivateField,
                )
                .into());
            }
            field_type = field.type_id;
            selected = selected
                .and_then(|value| self.const_values.field_value(value, name, self.path_fork));
        }
        if let Some(value) = selected {
            Ok(self.constant_role(value, last, insert_only))
        } else if !insert_only
            && !matches!(
                field_type,
                builtin_type_ids::STRING | builtin_type_ids::NONE
            )
        {
            Ok(Ordinary)
        } else {
            // Unknown field shape or a String field with no retained value supplies no proof.
            Ok(Structural)
        }
    }

    fn constant_role(
        self,
        value: ConstValueId,
        end: usize,
        insert_only: bool,
    ) -> PrescannedHeadRole {
        use crate::compiler_frontend::ast::templates::template::StoredTemplateKind;
        use crate::compiler_frontend::folded_template::TemplatePatternKind;
        if insert_only {
            return if matches!(
                self.const_values.structural_template_kind(value),
                Some(StoredTemplateKind::Insert)
            ) {
                PrescannedHeadRole::Insert
            } else {
                PrescannedHeadRole::Ordinary
            };
        }
        match self.const_values.payload(value) {
            Some(ConstValuePayload::Template { template, .. })
                if template.pattern().needs_application() =>
            {
                if matches!(template.pattern().kind, TemplatePatternKind::SlotInsert(_)) {
                    PrescannedHeadRole::Structural
                } else {
                    PrescannedHeadRole::Receiver {
                        source: PrescannedReceiver::Public(value),
                        end,
                    }
                }
            }
            _ => PrescannedHeadRole::Ordinary,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TemplateHeadSeparatorState {
    ExpectItem,
    ExpectSeparatorOrBody,
}

/// Completed scalar expressions cannot carry receivers, whatever token starts them.
/// Keep the conservative exemption for text projections and unresolved references.
fn head_binding_may_receive(declaration: &Declaration, context: &ScopeContext) -> bool {
    match declaration.type_id {
        builtin_type_ids::STRING => {
            declaration.value_mode.is_mutable()
                || matches!(declaration.value, DeclarationValue::Absent)
                || context.is_unresolved_constant_placeholder(declaration)
        }
        builtin_type_ids::NONE => context.is_unresolved_constant_placeholder(declaration),
        _ => false,
    }
}

fn parsed_head_value_may_receive(
    expression: &Result<OwnedExpr, ExpressionParseError>,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    direct_reference_unproven: Option<bool>,
) -> TemplateHeadResult<bool> {
    let Ok(expression) = expression else {
        return Ok(false);
    };
    let value = expressions.view(expression.id())?;
    if let (ExpressionOperationView::Reference(_), Some(unproven)) =
        (value.operation(), direct_reference_unproven)
    {
        return Ok(unproven);
    }
    Ok(head_value_may_receive(value, const_values))
}

fn head_value_may_receive(value: ExpressionView<'_>, const_values: &ConstValueStore) -> bool {
    let mut producer = value;
    loop {
        match producer.operation() {
            ExpressionOperationView::Constant(id) => {
                return matches!(
                    const_values.payload(id),
                    Some(ConstValuePayload::Template { .. })
                );
            }
            ExpressionOperationView::Call(_)
            | ExpressionOperationView::MethodCall { .. }
            | ExpressionOperationView::CollectionBuiltin { .. }
            | ExpressionOperationView::MapBuiltin { .. } => return false,
            ExpressionOperationView::HandleFallible { value, .. }
            | ExpressionOperationView::Coerce { value, .. }
            | ExpressionOperationView::PropagateOption { value } => producer = value,
            ExpressionOperationView::Reference(_) | ExpressionOperationView::FieldAccess { .. } => {
                return value.success_types() == [builtin_type_ids::STRING];
            }
            _ => return false,
        }
    }
}

// Spread heads, body interpolations and wrapper arguments admit expression prefixes.
fn is_head_expression_start(token: TokenTag, admits_expression_prefixes: bool) -> bool {
    matches!(
        token,
        TokenTag::NUMERIC_LITERAL
            | TokenTag::BOOL_LITERAL
            | TokenTag::CHAR_LITERAL
            | TokenTag::STRING_SLICE_LITERAL
            | TokenTag::RAW_STRING_LITERAL
            | TokenTag::TEMPLATE_HEAD
            | TokenTag::OPEN_PARENTHESIS
    ) || (admits_expression_prefixes
        && token != TokenTag::PATH
        && (token.is_operand_start()
            || matches!(
                token,
                TokenTag::CAST
                    | TokenTag::COPY
                    | TokenTag::NEGATIVE
                    | TokenTag::NOT
                    | TokenTag::MUTABLE
            )))
}

/// Parses meaningful head items until `:`, `]`, or a control-flow suffix body.
///
/// The explicit early returns make token-state exits visible in this parser
/// state machine: each accepted boundary or diagnostic exits immediately.
pub fn parse_template_head(
    token_stream: &mut AstCursor<'_>,
    request: TemplateHeadParseRequest<'_, '_>,
) -> TemplateHeadResult<ParsedTemplateHead> {
    use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
    let mut frame = if let Some(saved) = request.context.directive_frame() {
        let DirectiveFrame::Head(frame) = saved else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        *frame
    } else {
        HeadFrame {
            state: TemplateHeadState::default(),
            position: token_stream.position() + 1,
        }
    };
    match parse_head_items(token_stream, request, &mut frame) {
        Err(TemplateError::DirectiveOperand(mut wait)) => {
            wait.frames.push(DirectiveFrame::Head(Box::new(frame)));
            Err(TemplateError::DirectiveOperand(wait))
        }
        result => result,
    }
}

fn parse_head_items(
    token_stream: &mut AstCursor<'_>,
    request: TemplateHeadParseRequest<'_, '_>,
    frame: &mut HeadFrame,
) -> TemplateHeadResult<ParsedTemplateHead> {
    let TemplateHeadParseRequest {
        context,
        type_interner,
        expression_builder,
        const_values,
        build_state,
        construction_context,
        control_flow_validation,
        string_table,
        path_fork,
        opening_span,
        single_expression_child,
        position,
    } = request;
    construction_context.single_expression_child = single_expression_child;

    // Each meaningful head item must be separated with a comma before another
    // item can start. Naming the state keeps suffix and body-boundary handling
    // readable in this parser state machine.
    let mut separator_state = TemplateHeadSeparatorState::ExpectItem;
    let head_state = &mut frame.state;
    let meaningful_item_compatibility = TemplateHeadCompatibility::fully_compatible_meaningful();
    let control_flow_compatibility = TemplateHeadCompatibility::control_flow_suffix();
    let form = match construction_context.classified_head {
        _ if single_expression_child => None,
        Some(form) => Some(form),
        None => {
            let mut head = classify_ast_bracket(token_stream);
            let pending = resolve_wrapper_application(
                &mut head,
                token_stream,
                token_stream.position(),
                string_table,
                TemplateHeadLookup {
                    context,
                    expression_builder,
                    const_values,
                    path_fork,
                    environment: type_interner.environment(),
                },
            )?;
            if let Some(wait) = pending {
                return Err(TemplateError::from(wait.into_error()));
            }
            Some(TemplateHeadForm::from(&head))
        }
    };
    let has_head_spread = form.is_some_and(|head| head.has_spread);
    let composes = form.is_some_and(|head| head.composes);
    // A plain interpolation in a template body can forward a direct named insert.
    // A bodyless head that applies no wrapper is not a composition site.
    let head_use = if single_expression_child || composes {
        StoredTemplateUse::TEMPLATE_HEAD
    } else {
        StoredTemplateUse::ORDINARY
    };
    let opening_position = token_stream.position();
    token_stream.set_position(frame.position)?;
    let mut last_known_span = Some(token_stream.current_span());
    while token_stream.position() < token_stream.length() {
        frame.position = token_stream.position();
        last_known_span = Some(token_stream.current_span());
        let token = token_stream.current_tag();
        if token == TokenTag::NEWLINE {
            token_stream.skip_newlines();
            continue;
        }

        ast_log!("Parsing template head: ", #token);

        // We are doing something similar to new_ast()
        // But with the specific template head syntax,
        // expressions are allowed and should be folded where possible.
        // Loops and if statements can end the template head.

        // EOF inside a template head means the source was truncated before a
        // closing ] delimiter. This is a malformed template, not a valid stream
        // boundary; the user needs a structured diagnostic.
        if token == TokenTag::EOF {
            return Err(templates::missing_closing_bracket(
                Some(token_stream.current_span()),
                opening_span,
            )
            .into());
        }

        if token == TokenTag::TEMPLATE_CLOSE {
            // A wrapper with no argument after it, such as `[..prefix, card]`, isn't applied.
            if !composes && let Some(receiver) = construction_context.receiver_site() {
                return Err(templates::invalid_template_structure(
                    InvalidTemplateStructureReason::OpenHeadWrapperNotApplied,
                    receiver.anchor,
                )
                .with_local_primary_span_end(receiver.end)
                .into());
            }
            return close_bodyless_template_head(
                head_state,
                token_stream.current_span(),
                position,
                construction_context.receiver_site().is_some(),
                construction_context.insert_whole_operand,
            );
        }

        if token == TokenTag::START_TEMPLATE_BODY {
            if head_state
                .seen_tags
                .intersects(TemplateHeadTag::SLOT_DECLARATION)
            {
                return Err(with_current_token_span(
                    token_stream,
                    templates::invalid_template_structure(
                        InvalidTemplateStructureReason::SlotInHead,
                        Some(token_stream.current_span()),
                    ),
                )
                .into());
            }

            let colon = token_stream.current_span();
            token_stream.advance();
            validate_empty_template_body(
                token_stream,
                head_state,
                build_state,
                construction_context,
                colon,
                string_table,
                position,
            )?;
            return Ok(parsed_template_head(
                TemplateBodyParseMode::Normal,
                head_state,
            ));
        }

        if separator_state == TemplateHeadSeparatorState::ExpectItem
            && !matches!(token, TokenTag::IF | TokenTag::LOOP)
            && !single_expression_child
            && let Some(control_flow_span) = find_unseparated_control_flow_suffix(token_stream)
        {
            return Err(with_source_span(
                templates::invalid_template_structure(
                    InvalidTemplateStructureReason::MissingCommaBeforeControlFlowSuffix,
                    Some(control_flow_span),
                ),
                Some(control_flow_span),
            )
            .into());
        }

        // Make sure there is a comma before the next token.
        if separator_state == TemplateHeadSeparatorState::ExpectSeparatorOrBody {
            if matches!(token, TokenTag::IF | TokenTag::LOOP) {
                return Err(with_current_token_span(
                    token_stream,
                    templates::invalid_template_structure(
                        InvalidTemplateStructureReason::MissingCommaBeforeControlFlowSuffix,
                        Some(token_stream.current_span()),
                    ),
                )
                .into());
            }

            if token != TokenTag::COMMA {
                let found = token_stream
                    .current_diagnostic_token(string_table)
                    .map_err(|error| {
                        InfrastructureFailure::malformed_token_projection(
                            "template-head separator diagnostic",
                            error,
                        )
                    })?
                    .or_else(|| Some(DiagnosticToken::from_static_tag(token)));
                return Err(with_current_token_span(
                    token_stream,
                    token_lexical::expected_token_from_projections(
                        DiagnosticToken::from_static_tag(TokenTag::COMMA),
                        found,
                        Some(token_stream.current_span()),
                    ),
                )
                .into());
            }

            separator_state = TemplateHeadSeparatorState::ExpectItem;
            token_stream.advance();
            continue;
        }

        let item_start = token_stream.position();
        let prescanned = token_stream.head_roles().borrow_mut().remove(&item_start);
        // A constant that hasn't folded has no role yet, and learning it changes which parser
        // takes this item. Wait before parsing, so no parser is left suspended inside it.
        if prescanned.is_none()
            && context.lookups.is_none()
            && context.has_active_declaration_schedule()
            && let Some((reference, _)) = complete_head_operand(token_stream, item_start)
            && token_stream
                .token_ref_at(*reference.start())
                .is_some_and(|operand| operand.tag() != TokenTag::TEMPLATE_HEAD)
        {
            let lookup = TemplateHeadLookup {
                context,
                expression_builder,
                const_values,
                path_fork,
                environment: type_interner.environment(),
            };
            if let PrescannedHeadRole::Pending(declaration) = lookup.reference_role(
                token_stream,
                *reference.start(),
                *reference.end(),
                string_table,
                false,
            )? {
                return Err(
                    crate::compiler_frontend::ast::directive_wait::DirectiveWait::for_fact(
                        crate::compiler_frontend::ast::module_ast::scope_context::RequiredFact::Declaration(
                            declaration,
                        ),
                        Some(token_stream.current_span()),
                    )
                    .into(),
                );
            }
        }
        let grouped = token == TokenTag::OPEN_PARENTHESIS;
        let complete_operand = (grouped
            || token == TokenTag::PATH
            || single_expression_child && token == TokenTag::SYMBOL)
            .then(|| complete_head_operand(token_stream, item_start))
            .flatten();
        let selected_body_member = if single_expression_child {
            complete_operand.as_ref().and_then(|(reference, _)| {
                let end = *reference.end();
                let token = token_stream.token_ref_at(end)?;
                matches!(token.tag(), TokenTag::SYMBOL | TokenTag::PATH)
                    .then(|| token.source_span())
            })
        } else {
            None
        };
        let prescanned = if single_expression_child || head_use == StoredTemplateUse::ORDINARY {
            None
        } else if prescanned.is_none() {
            if let Some((reference, end)) = &complete_operand
                && token_stream
                    .token_ref_at(*reference.start())
                    .is_some_and(|operand| operand.tag() != TokenTag::TEMPLATE_HEAD)
            {
                let lookup = TemplateHeadLookup {
                    context,
                    expression_builder,
                    const_values,
                    path_fork,
                    environment: type_interner.environment(),
                };
                let mut role = lookup.reference_role(
                    token_stream,
                    *reference.start(),
                    *reference.end(),
                    string_table,
                    false,
                )?;
                if let PrescannedHeadRole::Receiver {
                    end: authored_end, ..
                } = &mut role
                {
                    *authored_end = *end;
                }
                Some(role)
            } else {
                None
            }
        } else {
            prescanned
        };
        let ordinary_prescanned = matches!(&prescanned, Some(PrescannedHeadRole::Ordinary));
        let frozen_file_receiver =
            matches!(&prescanned, Some(PrescannedHeadRole::FrozenFileReceiver));
        let mut grouped_receiver = None;
        if let Some(PrescannedHeadRole::Receiver { source, end }) = prescanned {
            let item_span = token_stream.current_span();
            if !grouped {
                enforce_head_compatibility(
                    head_state,
                    &meaningful_item_compatibility,
                    TemplateHeadItemName::Expression,
                    item_span,
                )?;
            }
            let name = if token == TokenTag::SYMBOL && item_start == end {
                token_stream.current_string_id_in(string_table)?
            } else {
                None
            };
            let span = operand_span(token_stream, item_start, end);
            let (template, schema) = match source {
                PrescannedReceiver::Authored(template, schema) => (Some(template), Some(schema)),
                PrescannedReceiver::Public(value) => (
                    rebuild_const_template_reference(
                        value,
                        &mut context.template_ir_store.borrow_mut(),
                        expression_builder,
                        const_values,
                        string_table,
                        path_fork,
                        type_interner.environment(),
                        span.anchor,
                    )?,
                    None,
                ),
            };
            if grouped {
                grouped_receiver = template.map(|template| (template, schema, span));
            } else if let Some(template) = template
                && try_handle_template_value_in_template_head(
                    &template,
                    context,
                    construction_context,
                    name,
                    span,
                    schema,
                )?
            {
                apply_head_compatibility(
                    head_state,
                    &meaningful_item_compatibility,
                    TemplateHeadItemName::Expression,
                    item_span,
                );
                token_stream.set_position(end + 1)?;
                token_stream.skip_newlines();
                separator_state = TemplateHeadSeparatorState::ExpectSeparatorOrBody;
                continue;
            }
        }

        let mut defer_comma_advance = false;

        match token {
            TokenTag::IF => {
                if next_meaningful_tag_after_current(token_stream) == Some(TokenTag::FROM) {
                    let if_span = token_stream.current_span();
                    token_stream.advance();
                    token_stream.skip_newlines();
                    if token_stream.current_tag() != TokenTag::FROM {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "template guard lookahead did not land on the `from` keyword",
                        )
                        .into());
                    }
                    // The guard is one structural item, so its diagnostics cover both keywords,
                    // keeping both endpoints when layout between them is too long to inline.
                    let guard_span = SourceSpanCover::between(if_span, token_stream.current_span());
                    let guard_name = string_table.intern(PRESENCE_GUARD_SPELLING);
                    head_state.has_explicit_template_directive = true;
                    let compatibility = TemplateHeadCompatibility::presence_guard();
                    enforce_head_compatibility(
                        head_state,
                        &compatibility,
                        TemplateHeadItemName::Keyword(guard_name),
                        guard_span,
                    )?;
                    let guard = parse_presence_guard_declaration(
                        guard_name,
                        token_stream,
                        context,
                        type_interner,
                        const_values,
                        string_table,
                        path_fork,
                    )?;
                    let key = match guard {
                        GuardDeclaration::Presence(key) => key,
                        GuardDeclaration::Predicate(predicate) => {
                            apply_head_compatibility(
                                head_state,
                                &compatibility,
                                TemplateHeadItemName::Keyword(guard_name),
                                guard_span,
                            );
                            let body_mode = parse_slot_predicate_suffix(
                                token_stream,
                                *predicate,
                                if_span,
                                context,
                                type_interner,
                                expression_builder,
                                const_values,
                                string_table,
                                path_fork,
                                construction_context,
                            )?;
                            return Ok(parsed_template_head(body_mode, head_state));
                        }
                    };
                    build_state.kind = TemplateType::Supplied(key);
                    build_state.body_only_directive_span = Some(guard_span);
                    apply_head_compatibility(
                        head_state,
                        &compatibility,
                        TemplateHeadItemName::Keyword(guard_name),
                        guard_span,
                    );
                    defer_comma_advance = true;
                } else {
                    if head_state
                        .seen_tags
                        .intersects(TemplateHeadTag::SLOT_DECLARATION)
                    {
                        return Err(with_current_token_span(
                            token_stream,
                            templates::invalid_template_structure(
                                InvalidTemplateStructureReason::SlotInHead,
                                Some(token_stream.current_span()),
                            ),
                        )
                        .into());
                    }
                    enforce_head_compatibility(
                        head_state,
                        &control_flow_compatibility,
                        TemplateHeadItemName::ControlFlow,
                        token_stream.current_span(),
                    )?;

                    let body_mode = parse_if_suffix(
                        token_stream,
                        context,
                        type_interner,
                        expression_builder,
                        const_values,
                        control_flow_validation,
                        string_table,
                        path_fork,
                    )?;
                    return Ok(parsed_template_head(body_mode, head_state));
                }
            }

            TokenTag::LOOP => {
                if head_state
                    .seen_tags
                    .intersects(TemplateHeadTag::SLOT_DECLARATION)
                {
                    return Err(with_current_token_span(
                        token_stream,
                        templates::invalid_template_structure(
                            InvalidTemplateStructureReason::SlotInHead,
                            Some(token_stream.current_span()),
                        ),
                    )
                    .into());
                }
                enforce_head_compatibility(
                    head_state,
                    &control_flow_compatibility,
                    TemplateHeadItemName::ControlFlow,
                    token_stream.current_span(),
                )?;

                let body_mode = parse_loop_suffix(
                    token_stream,
                    head_state.has_spread
                        || head_state.seen_tags.intersects(
                            TemplateHeadTag::EXPRESSION | TemplateHeadTag::INSERT_DIRECTIVE,
                        ),
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    control_flow_validation,
                    string_table,
                    path_fork,
                )?;
                return Ok(parsed_template_head(body_mode, head_state));
            }

            TokenTag::VARIADIC => {
                let item_span = token_stream.current_span();
                enforce_head_compatibility(
                    head_state,
                    &meaningful_item_compatibility,
                    TemplateHeadItemName::Expression,
                    item_span,
                )?;
                parse_spread_head_item(
                    ExpressionParseResources {
                        token_stream,
                        scope_context: context,
                        type_interner,
                        expression_builder,
                        const_values,
                        expected_type: &mut ExpectedType::Infer,
                        cast_target_context: &mut CastTargetContext::None,
                        value_mode: &ValueMode::ImmutableOwned,
                        string_table,
                        path_fork,
                    },
                    construction_context,
                    item_span,
                )?;
                head_state.has_spread = true;
                defer_comma_advance = true;
                apply_head_compatibility(
                    head_state,
                    &meaningful_item_compatibility,
                    TemplateHeadItemName::Expression,
                    item_span,
                );
            }

            // Exact template sources preserve their structural role; ordinary values,
            // fields and namespace selections use the normal expression parser.
            TokenTag::SYMBOL => {
                let name = token_stream
                    .current_string_id_in(string_table)?
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "template-head symbol token had no string payload",
                        )
                    })?;
                let item_span = token_stream.current_span();
                enforce_head_compatibility(
                    head_state,
                    &meaningful_item_compatibility,
                    TemplateHeadItemName::Expression,
                    item_span,
                )?;
                let value_reference = context.get_reference(&name);
                let value_span = Some(item_span);

                let binding_role_is_unproven = value_reference
                    .as_ref()
                    .and_then(ScopeDeclarationRef::ready_declaration)
                    .is_some_and(|declaration| head_binding_may_receive(declaration, context));

                let template_source = if head_use == StoredTemplateUse::TEMPLATE_HEAD
                    && !ordinary_prescanned
                    && let Some(declaration) = value_reference
                        .as_ref()
                        .and_then(ScopeDeclarationRef::ready_declaration)
                    && StoredTemplateUse::head_item_terminator(
                        token_stream,
                        token_stream.position(),
                    )
                    .is_some()
                {
                    resolve_head_template_source(
                        declaration,
                        context,
                        expression_builder,
                        const_values,
                        path_fork,
                    )?
                } else {
                    None
                };

                let rebuilt_template;
                let template = match template_source {
                    Some(HeadTemplateSource::Authored(template)) => Some(template),
                    Some(HeadTemplateSource::Constant(value))
                        if matches!(
                            const_values.payload(value),
                            Some(ConstValuePayload::Template { .. })
                        ) =>
                    {
                        rebuilt_template = rebuild_const_template_reference(
                            value,
                            &mut context.template_ir_store.borrow_mut(),
                            expression_builder,
                            const_values,
                            string_table,
                            path_fork,
                            type_interner.environment(),
                            value_span,
                        )?;
                        rebuilt_template.as_ref()
                    }
                    Some(HeadTemplateSource::Constant(_)) | None => None,
                };

                if let Some(template) = template
                    && try_handle_template_value_in_template_head(
                        template,
                        context,
                        construction_context,
                        Some(name),
                        value_span.into(),
                        None,
                    )?
                {
                    head_state.has_unproven_receiver |= binding_role_is_unproven;
                    // Match the ordinary expression cursor at the next separator.
                    token_stream.advance();
                    token_stream.skip_newlines();
                    defer_comma_advance = true;
                } else {
                    // Resolve value_mode from the reference before the mutable
                    // expression parse so the context borrow does not overlap.
                    let value_mode = match value_reference.as_ref() {
                        Some(reference) => head_reference_value_mode(context, reference)?,
                        // Unknown names keep the ordinary parse path, which reports the
                        // structured unknown-name diagnostic for the authored token.
                        None => ValueMode::ImmutableOwned,
                    };
                    let expression = parse_head_expression(
                        token_stream,
                        context,
                        type_interner,
                        expression_builder,
                        const_values,
                        &value_mode,
                        head_use,
                        construction_context,
                        string_table,
                        path_fork,
                    );
                    head_state.has_unproven_receiver |= parsed_head_value_may_receive(
                        &expression,
                        expression_builder,
                        const_values,
                        // A resolved immutable runtime binding can only retain a
                        // completed value, even if its initializer is another name.
                        Some(binding_role_is_unproven),
                    )?;

                    let value_span = parsed_head_item_span(
                        token_stream,
                        item_start,
                        selected_body_member,
                        &expression,
                        expression_builder,
                    )?;
                    push_parsed_template_head_expression(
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
                        value_span,
                        string_table,
                    )?;
                    defer_comma_advance = true;
                }

                apply_head_compatibility(
                    head_state,
                    &meaningful_item_compatibility,
                    TemplateHeadItemName::Expression,
                    item_span,
                );
            }

            // Receiver self-reference
            TokenTag::THIS => {
                let this_id = string_table.intern("this");
                // `this` names the reserved receiver binding, which is never a pending numeric
                // body local, so a pending reference here is a broken invariant rather than an
                // absent name.
                let receiver_value_mode = context
                    .get_reference(&this_id)
                    .map(|reference| {
                        let declaration = reference.ready_declaration().ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::AstConstruction,
                                "template-head `this` resolved to a pending numeric binding",
                            )
                        })?;
                        Ok::<ValueMode, InfrastructureFailure>(declaration.value_mode.to_owned())
                    })
                    .transpose()?;
                if let Some(value_mode) = receiver_value_mode {
                    let item_span = token_stream.current_span();
                    enforce_head_compatibility(
                        head_state,
                        &meaningful_item_compatibility,
                        TemplateHeadItemName::Expression,
                        item_span,
                    )?;
                    let value_span = Some(item_span);
                    let expression = parse_head_expression(
                        token_stream,
                        context,
                        type_interner,
                        expression_builder,
                        const_values,
                        &value_mode,
                        head_use,
                        construction_context,
                        string_table,
                        path_fork,
                    );
                    head_state.has_unproven_receiver |= parsed_head_value_may_receive(
                        &expression,
                        expression_builder,
                        const_values,
                        None,
                    )?;
                    push_parsed_template_head_expression(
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
                        value_span.into(),
                        string_table,
                    )?;
                    defer_comma_advance = true;
                    apply_head_compatibility(
                        head_state,
                        &meaningful_item_compatibility,
                        TemplateHeadItemName::Expression,
                        item_span,
                    );
                } else {
                    let span = Some(token_stream.current_span());
                    let diagnostic = token_stream
                        .current_diagnostic_token(string_table)
                        .map_err(|error| {
                            InfrastructureFailure::malformed_token_projection(
                                "template-head `this` diagnostic",
                                error,
                            )
                        })?
                        .map(|found| token_lexical::unexpected_token_from_tag(found, span))
                        .unwrap_or_else(|| {
                            token_lexical::unexpected_token_from_tag(
                                DiagnosticToken::from_static_tag(TokenTag::THIS),
                                span,
                            )
                        });
                    return Err(with_current_token_span(token_stream, diagnostic).into());
                }
            }

            token
                if is_head_expression_start(
                    token,
                    single_expression_child
                        || has_head_spread
                        // A wrapper's argument is a whole value, `none` included.
                        || construction_context.receiver_site().is_some(),
                ) =>
            {
                let item_span = token_stream.current_span();
                let value_span = Some(item_span);
                enforce_head_compatibility(
                    head_state,
                    &meaningful_item_compatibility,
                    TemplateHeadItemName::Expression,
                    item_span,
                )?;
                let output = construction_context.output();
                if construction_context.pending_member.is_some()
                    && output.is_none()
                    && !single_expression_child
                    && construction_context.slot_intake().is_none()
                    && let Some(end) = fresh_operand_end(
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
                    let source = RetainedTemplateOperand::capture(token_stream, end, context)?;
                    construction_context.retain_operand(
                        source,
                        ContributionPosition::Head,
                        item_span,
                    );
                    token_stream.set_position(end)?;
                    apply_head_compatibility(
                        head_state,
                        &meaningful_item_compatibility,
                        TemplateHeadItemName::Expression,
                        item_span,
                    );
                    separator_state = TemplateHeadSeparatorState::ExpectSeparatorOrBody;
                    continue;
                }
                if output.is_none() && !single_expression_child && token == TokenTag::TEMPLATE_HEAD
                {
                    let child =
                        crate::compiler_frontend::utilities::token_scan::classify_ast_bracket(
                            token_stream,
                        );
                    if child.is_empty && child.map_arrow.is_none() {
                        token_stream.advance();
                        token_stream.skip_newlines();
                        token_stream.advance();
                        construction_context
                            .record_unresolved_empty_child(TemplateSegmentOrigin::Head, value_span);
                        apply_head_compatibility(
                            head_state,
                            &meaningful_item_compatibility,
                            TemplateHeadItemName::Expression,
                            item_span,
                        );
                        separator_state = TemplateHeadSeparatorState::ExpectSeparatorOrBody;
                        continue;
                    }
                }
                let routed = construction_context
                    .slot_argument(super::super::tir::SlotContributionPart::Separate);
                let ordered_receiver = routed.and_then(|slot| {
                    slot.literal_receiver(type_interner.environment_mut_for_derived_types())
                });
                let (mut expected, mut cast_target) = match construction_context.output_hint() {
                    _ if construction_context.slot_intake().is_some() => (
                        routed.map_or(ExpectedType::Infer, |slot| {
                            slot.expected_type(type_interner.environment())
                        }),
                        routed.map_or(CastTargetContext::None, |slot| {
                            slot.cast_target(type_interner.environment(), string_table, path_fork)
                        }),
                    ),
                    Some(ConstructionOutput::Ordered { element_type, .. })
                        if grouped_receiver.is_none() && !frozen_file_receiver =>
                    {
                        let environment = type_interner.environment();
                        let cast_target = if has_head_spread
                            && construction_context.first_spread_witness.is_none()
                        {
                            cast_target_context_for_type_id(
                                element_type,
                                environment,
                                string_table,
                                path_fork,
                            )
                        } else {
                            CastTargetContext::None
                        };
                        (
                            parse_expectation_for_type_id(element_type, environment),
                            cast_target,
                        )
                    }
                    _ => (ExpectedType::Infer, CastTargetContext::None),
                };
                let expression = parse_head_expression_with_resources_and_boundary(
                    ExpressionParseResources {
                        token_stream,
                        scope_context: context,
                        type_interner,
                        expression_builder,
                        const_values,
                        expected_type: &mut expected,
                        cast_target_context: &mut cast_target,
                        value_mode: &ValueMode::ImmutableOwned,
                        string_table,
                        path_fork,
                    },
                    head_use,
                    false,
                    !construction_context.output_is_committed() || build_state.unbound_named_insert,
                    ordered_receiver.map(OrderedLiteralContext::Ready),
                    Some(construction_context),
                )
                .map_err(|error| {
                    super::super::tir::RoutedSlotArgument::translate_literal_mismatch(
                        routed, error, context,
                    )
                });
                // The ordinary parser consumes all grouping syntax. The retained value
                // is only structural evidence for a complete operand, never for a prefix.
                if expression.is_ok()
                    && let Some((template, schema, site)) = grouped_receiver
                    && try_handle_template_value_in_template_head(
                        &template,
                        context,
                        construction_context,
                        None,
                        site,
                        schema,
                    )?
                {
                    apply_head_compatibility(
                        head_state,
                        &meaningful_item_compatibility,
                        TemplateHeadItemName::Expression,
                        item_span,
                    );
                    separator_state = TemplateHeadSeparatorState::ExpectSeparatorOrBody;
                    continue;
                }
                let expression = if construction_context.is_ordered() {
                    expression.and_then(|expression| {
                        resolve_eager_ordered_constant_reference(
                            expression,
                            context,
                            expression_builder,
                            const_values,
                            path_fork,
                        )
                    })
                } else {
                    expression
                };
                let direct_binding_unproven = if let Some((reference, _)) = &complete_operand
                    && reference.start() == reference.end()
                    && token_stream
                        .token_ref_at(*reference.start())
                        .is_some_and(|token| token.tag() == TokenTag::SYMBOL)
                    && let Some(name) =
                        token_stream.token_string_id_at_in(*reference.start(), string_table)?
                {
                    context.get_reference(&name).and_then(|reference| {
                        reference
                            .ready_declaration()
                            .map(|declaration| head_binding_may_receive(declaration, context))
                    })
                } else {
                    None
                };
                head_state.has_unproven_receiver |= parsed_head_value_may_receive(
                    &expression,
                    expression_builder,
                    const_values,
                    direct_binding_unproven,
                )?;

                let value_span = parsed_head_item_span(
                    token_stream,
                    item_start,
                    selected_body_member,
                    &expression,
                    expression_builder,
                )?;
                push_parsed_template_head_expression(
                    expression,
                    TemplateHeadExpressionContext {
                        context,
                        type_environment: type_interner.environment_mut_for_derived_types(),
                        expression_builder,
                        const_values,
                        construction_context,
                        path_fork: &*path_fork,
                        value_mode: ValueMode::ImmutableOwned,
                    },
                    None,
                    value_span,
                    string_table,
                )?;
                defer_comma_advance = true;
                apply_head_compatibility(
                    head_state,
                    &meaningful_item_compatibility,
                    TemplateHeadItemName::Expression,
                    item_span,
                );
            }

            // Path references
            TokenTag::PATH => {
                let path_id = token_stream.current_path_syntax_id().ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "template-head path token had no payload",
                    )
                })?;
                if path_id.is_none() {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "template-head path token had an absent PathSyntaxId marker",
                    )
                    .into());
                }
                token_stream.current_path_syntax()?.ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "template-head path token had no validated syntax row",
                    )
                })?;
                let item_span = token_stream.current_span();
                enforce_head_compatibility(
                    head_state,
                    &meaningful_item_compatibility,
                    TemplateHeadItemName::Expression,
                    item_span,
                )?;
                match qualified_path_status(context, path_id) {
                    // Ordinary file values keep the existing Stage 0 value-position lane.
                    QualifiedPathStatus::FileValue
                        if !generated_link_has_computed_key(token_stream, path_id)?
                            && !single_expression_child
                            && head_use == StoredTemplateUse::TEMPLATE_HEAD =>
                    {
                        push_template_head_path_expression(
                            path_id,
                            token_stream,
                            context,
                            type_interner,
                            expression_builder,
                            const_values,
                            construction_context,
                            string_table,
                            path_fork,
                        )?;
                    }
                    // A qualified primary is an ordinary expression primary. Parsing the whole
                    // head item through the shared expression lane consumes the path and selected
                    // symbol and applies the existing suffix, constant and renderability rules.
                    _ => {
                        let expression = parse_head_expression(
                            token_stream,
                            context,
                            type_interner,
                            expression_builder,
                            const_values,
                            &ValueMode::ImmutableOwned,
                            head_use,
                            construction_context,
                            string_table,
                            path_fork,
                        );
                        head_state.has_unproven_receiver |= parsed_head_value_may_receive(
                            &expression,
                            expression_builder,
                            const_values,
                            None,
                        )?;
                        let value_span = parsed_head_item_span(
                            token_stream,
                            item_start,
                            selected_body_member,
                            &expression,
                            expression_builder,
                        )?;
                        push_parsed_template_head_expression(
                            expression,
                            TemplateHeadExpressionContext {
                                context,
                                type_environment: type_interner.environment_mut_for_derived_types(),
                                expression_builder,
                                const_values,
                                construction_context,
                                path_fork: &*path_fork,
                                value_mode: ValueMode::ImmutableOwned,
                            },
                            None,
                            value_span,
                            string_table,
                        )?;
                        defer_comma_advance = true;
                    }
                }
                apply_head_compatibility(
                    head_state,
                    &meaningful_item_compatibility,
                    TemplateHeadItemName::Expression,
                    item_span,
                );
            }

            // Structural template-head keywords
            TokenTag::FROM => {
                let directive_span = token_stream.current_span();
                let slot_name = string_table.intern("from");
                head_state.has_explicit_template_directive = true;
                if construction_context.is_ordered()
                    && !construction_context.is_slot_insert_head
                    && !matches!(position, TemplatePosition::BodyChild { .. })
                {
                    return Err(templates::invalid_template_structure(
                        InvalidTemplateStructureReason::SlotInHead,
                        Some(directive_span),
                    )
                    .into());
                }
                let compatibility = TemplateHeadCompatibility::slot_declaration();
                enforce_head_compatibility(
                    head_state,
                    &compatibility,
                    TemplateHeadItemName::Keyword(slot_name),
                    directive_span,
                )?;
                build_state.body_only_directive_span = Some(directive_span.into());
                let closing_position = token_stream.bracket_closer_position(opening_position);
                let (declaration, retained_default) = parse_slot_declaration(
                    slot_name,
                    token_stream,
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                    (
                        construction_context
                            .enclosing_output
                            .or(construction_context.output())
                            .filter(|_| construction_context.head_declarations.is_none()),
                        closing_position,
                    ),
                )?;
                if let Some(parameter) = declaration.parameter {
                    construction_context.declare_slot_type(declaration.key, parameter.type_id);
                }
                build_state.kind = TemplateType::SlotDefinition(declaration);
                build_state.retained_slot_default = retained_default.map(Box::new);
                apply_head_compatibility(
                    head_state,
                    &compatibility,
                    TemplateHeadItemName::Keyword(slot_name),
                    directive_span,
                );
                defer_comma_advance = true;
            }

            TokenTag::IN => {
                let directive_span = token_stream.current_span();
                let in_name = string_table.intern("in");
                head_state.has_explicit_template_directive = true;
                let compatibility = TemplateHeadCompatibility::insert_directive();
                enforce_head_compatibility(
                    head_state,
                    &compatibility,
                    TemplateHeadItemName::Keyword(in_name),
                    directive_span,
                )?;
                let slot_name = parse_in_target(in_name, token_stream, string_table)?;
                build_state.kind = TemplateType::SlotInsert(SlotKey::named(slot_name));
                build_state.slot_insert_directive_span = Some(directive_span);
                // A comma after the key with no body colon is the whole-operand
                // form `[in key, value]`. The classified head already decided
                // the form, so only the token after the key selects it here.
                let whole_insert = form.is_some_and(|form| !form.has_body)
                    && token_stream.current_tag() == TokenTag::COMMA;
                if whole_insert {
                    if head_state.seen_item_count != 0 {
                        return Err(templates::invalid_template_directive(
                            Some(in_name),
                            InvalidTemplateDirectiveReason::WholeInsertNotAlone,
                            Some(directive_span),
                        )
                        .into());
                    }
                    construction_context.insert_whole_operand = true;
                    parse_whole_insert_operand(
                        in_name,
                        token_stream,
                        construction_context,
                        slot_name,
                        build_state.unbound_named_insert,
                        opening_span,
                        DeferredExpressionServices {
                            context,
                            type_interner,
                            expression_builder,
                            const_values,
                            string_table,
                            path_fork,
                        },
                    )?;
                }
                apply_head_compatibility(
                    head_state,
                    &compatibility,
                    TemplateHeadItemName::Keyword(in_name),
                    directive_span,
                );
                defer_comma_advance = true;
            }

            // Template-head directives
            TokenTag::STYLE_DIRECTIVE => {
                let directive = token_stream
                    .current_string_id_in(string_table)?
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "template-head directive token had no string payload",
                        )
                    })?;
                // Every template-head directive shares the `$name` token shape and dispatches
                // through its registry spec.
                let directive_span = token_stream.current_span();
                head_state.has_explicit_template_directive = true;
                let directive_name = string_table.resolve(directive).to_owned();
                let Some(spec) = context.style_directives.find(&directive_name) else {
                    return Err(with_current_token_span(
                        token_stream,
                        templates::invalid_template_directive(
                            Some(directive),
                            InvalidTemplateDirectiveReason::UnknownDirective,
                            Some(token_stream.current_span()),
                        ),
                    )
                    .into());
                };
                head_state.balanced_body |= spec.body_mode == Some(TemplateBodyMode::Balanced);
                // Recognition happens by name first; only then does the directive's declared
                // context decide whether this head may use it.
                if matches!(spec.kind, StyleDirectiveKind::SourceModifier { .. }) {
                    return Err(with_current_token_span(
                        token_stream,
                        templates::invalid_template_directive(
                            Some(directive),
                            InvalidTemplateDirectiveReason::WrongContext,
                            Some(directive_span),
                        ),
                    )
                    .into());
                }
                let restriction = match &spec.kind {
                    StyleDirectiveKind::Raw => Some(OrderedConstructionRestriction::RawFormatter),
                    StyleDirectiveKind::Handler(_) => {
                        Some(OrderedConstructionRestriction::Formatter)
                    }
                    _ => None,
                };
                if construction_context.is_ordered()
                    && !construction_context.is_slot_insert_head
                    && let Some(restriction) = restriction
                {
                    return Err(templates::invalid_template_structure(
                        InvalidTemplateStructureReason::OrderedConstruction { restriction },
                        Some(directive_span),
                    )
                    .into());
                }
                enforce_head_compatibility(
                    head_state,
                    &spec.head_compatibility,
                    TemplateHeadItemName::Directive(directive),
                    directive_span,
                )?;

                defer_comma_advance = parse_style_directive_from_spec(
                    token_stream,
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    build_state,
                    &directive_name,
                    spec,
                    string_table,
                    path_fork,
                )?;
                apply_head_compatibility(
                    head_state,
                    &spec.head_compatibility,
                    TemplateHeadItemName::Directive(directive),
                    directive_span,
                );
                if let Some(restriction) =
                    restriction.filter(|_| build_state.style.ordered_output_restriction().is_some())
                {
                    build_state
                        .style
                        .record_ordered_directive(restriction, directive_span);
                }
            }

            // Separators
            TokenTag::COMMA => {
                // Multiple commas in succession.
                let span = Some(token_stream.current_span());
                let diagnostic = token_stream
                    .current_diagnostic_token(string_table)
                    .map_err(|error| {
                        InfrastructureFailure::malformed_token_projection(
                            "template-head comma diagnostic",
                            error,
                        )
                    })?
                    .map(|found| token_lexical::unexpected_token_from_tag(found, span))
                    .unwrap_or_else(|| {
                        token_lexical::unexpected_token_from_tag(
                            DiagnosticToken::from_static_tag(TokenTag::COMMA),
                            span,
                        )
                    });
                return Err(with_current_token_span(token_stream, diagnostic).into());
            }

            _ => {
                let span = Some(token_stream.current_span());
                let diagnostic = token_stream
                    .current_diagnostic_token(string_table)
                    .map_err(|error| {
                        InfrastructureFailure::malformed_token_projection(
                            "template-head unexpected-token diagnostic",
                            error,
                        )
                    })?
                    .map(|found| token_lexical::unexpected_token_from_tag(found, span))
                    .unwrap_or_else(|| {
                        token_lexical::unexpected_token_from_tag(
                            DiagnosticToken::from_static_tag(token),
                            span,
                        )
                    });
                return Err(with_current_token_span(token_stream, diagnostic).into());
            }
        }

        // Guard against malformed or truncated synthetic token streams.
        if token_stream.position() >= token_stream.length() {
            return Err(templates::missing_closing_bracket(last_known_span, opening_span).into());
        }

        separator_state = TemplateHeadSeparatorState::ExpectSeparatorOrBody;
        if !defer_comma_advance {
            token_stream.advance();
        }
    }

    Err(templates::missing_closing_bracket(last_known_span, opening_span).into())
}

/// Dispatches a `$directive` token using the already-resolved registry spec.
/// Returns `true` if the caller should defer separator-token advancement because
/// the directive parser consumed trailing tokens directly.
#[allow(
    clippy::too_many_arguments,
    reason = "directive dispatch keeps the token stream, scope, mutable interner/build/string/path state, and the directive name and registry spec as separate borrows"
)]
fn parse_style_directive_from_spec(
    token_stream: &mut AstCursor<'_>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    build_state: &mut TemplateBuildState,
    directive_name: &str,
    spec: &StyleDirectiveSpec,
    string_table: &mut StringTable,
    path_fork: &mut crate::compiler_frontend::symbols::path_interner::PathInternerFork,
) -> TemplateHeadResult<bool> {
    let operand_consumed = match &spec.kind {
        StyleDirectiveKind::Raw => {
            parse_raw_directive(token_stream, build_state, directive_name, string_table)?;
            false
        }
        StyleDirectiveKind::Handler(handler_spec) => apply_handler_style_directive(
            token_stream,
            context,
            type_interner,
            expression_builder,
            const_values,
            build_state,
            directive_name,
            handler_spec,
            string_table,
            path_fork,
        )?,
        // The head parser rejects a source-only directive before dispatch; this arm keeps the
        // match exhaustive without inventing template behavior for a wrong-context name.
        StyleDirectiveKind::SourceModifier { .. } => {
            let directive_id = string_table.intern(directive_name);
            return Err(with_current_token_span(
                token_stream,
                templates::invalid_template_directive(
                    Some(directive_id),
                    InvalidTemplateDirectiveReason::WrongContext,
                    Some(token_stream.current_span()),
                ),
            )
            .into());
        }
    };

    // Any explicit style directive switches the template into style-controlled whitespace mode.
    // Individual formatters can opt into shared whitespace passes explicitly via `Formatter`
    // pre/post pass profiles.
    mark_template_body_whitespace_style_controlled(build_state);

    Ok(operand_consumed)
}

/// Only a complete fresh bracket can borrow the projected head type. An
/// applied or structural operand must establish its own interface now.
fn fresh_operand_end(
    cursor: &AstCursor<'_>,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
) -> Result<Option<usize>, ExpressionParseError> {
    let Some((operand, end)) = complete_head_operand(cursor, cursor.position()) else {
        return Ok(None);
    };
    let opening = *operand.start();
    if cursor
        .token_ref_at(opening)
        .is_none_or(|token| token.tag() != TokenTag::TEMPLATE_HEAD)
    {
        return Ok(None);
    }
    let mut head =
        crate::compiler_frontend::utilities::token_scan::classify_ast_bracket_at(cursor, opening);
    // A retained operand is classified again when completed, which is where it waits.
    let _pending = resolve_wrapper_application(&mut head, cursor, opening, strings, lookup)?;
    Ok((!head.is_structural()).then(|| cursor.after_newlines(end + 1)))
}

/// Complete an ordinary value in place. The fill that chooses the target
/// can be later in the body, so the original lexical cut owns this parse.
pub(in crate::compiler_frontend::ast::templates) fn complete_receiver_operand(
    node: TemplateIrNodeId,
    position: ContributionPosition,
    witness: Option<SourceSpan>,
    source: &RetainedTemplateOperand,
    output: ConstructionOutput,
    services: &mut DeferredExpressionServices<'_, '_>,
) -> TemplateHeadResult<()> {
    let (mut cursor, scope) = source.resume(services.context)?;
    let body = position == ContributionPosition::Body;
    let spread = position == ContributionPosition::Spread;
    let origin = if body {
        TemplateSegmentOrigin::Body
    } else {
        TemplateSegmentOrigin::Head
    };
    let span = scope
        .template_ir_store
        .borrow()
        .get_node(node)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "The reserved receiver operand is missing from the TIR store.",
            )
        })?
        .span;
    if body {
        cursor.advance();
        cursor.skip_newlines();
    }
    let mut expected = ExpectedType::Infer;
    let mut cast_target = CastTargetContext::None;
    let mut ordered = None;
    if let ConstructionOutput::Ordered { element_type, .. } = output {
        let environment = services.type_interner.environment();
        if body {
            expected = output.interpolation_expected_type(environment);
            cast_target = cast_target_context_for_type_id(
                element_type,
                environment,
                services.string_table,
                services.path_fork,
            );
        } else if !spread {
            expected = parse_expectation_for_type_id(element_type, environment);
        }
        if body || spread {
            let splice = output
                .unbounded(services.type_interner.environment_mut_for_derived_types())
                .result_type();
            ordered = Some(OrderedLiteralContext::Ready(OrderedLiteralReceiver {
                store: if spread { splice } else { element_type },
                splice,
                named_slot: false,
            }));
        }
    }
    let role = match position {
        ContributionPosition::Head => StoredTemplateUse::TEMPLATE_HEAD,
        ContributionPosition::Body => StoredTemplateUse::BODY_INTERPOLATION,
        ContributionPosition::Spread => StoredTemplateUse::SPREAD,
    };
    let expression = parse_head_expression_with_resources_and_boundary(
        ExpressionParseResources {
            token_stream: &mut cursor,
            scope_context: &scope,
            type_interner: services.type_interner,
            expression_builder: services.expression_builder,
            const_values: services.const_values,
            expected_type: &mut expected,
            cast_target_context: &mut cast_target,
            value_mode: &ValueMode::ImmutableOwned,
            string_table: services.string_table,
            path_fork: services.path_fork,
        },
        role,
        false,
        false,
        ordered,
        None,
    );
    let expression = match expression {
        Ok(value) => Ok(value),
        Err(error) => Err(error.take_numeric_deferral("a projected template operand")?),
    };
    cursor.skip_newlines();
    if cursor.position() + 1 != cursor.length() {
        return Err(templates::missing_closing_bracket(Some(cursor.current_span()), span).into());
    }
    match expression {
        Ok(value) => {
            let value = if body || spread || output.is_ordered() {
                resolve_eager_ordered_constant_reference(
                    value,
                    &scope,
                    services.expression_builder,
                    services.const_values,
                    services.path_fork,
                )?
            } else {
                value
            };
            let expression = services.expression_builder.view_owned(value)?;
            let id = expression.id();
            let ty = expression.require_single(ValueReceiverContext::TemplateInterpolation)?;
            let value_span = if spread {
                span
            } else {
                expression.span().or(span)
            };
            scope
                .template_ir_store
                .borrow_mut()
                .install_expression(node, origin, id)?;
            install_template_contribution_role(
                &scope,
                services.type_interner.environment(),
                node,
                ty,
                output,
                position,
                value_span,
                witness,
                body,
                services.expression_builder,
            )?;
            if !body {
                super::head_expressions::validate_constant_head_value(
                    services.expression_builder.view(id)?,
                    span,
                    &scope,
                    services.expression_builder,
                    services.const_values,
                )?;
            }
        }
        Err(deferred) => {
            scope
                .template_ir_store
                .borrow_mut()
                .retain_projected_expression(
                    node,
                    origin,
                    output,
                    witness,
                    DeferredNumericExpression {
                        items: deferred.items,
                        expected: deferred.expected,
                        value_mode: ValueMode::ImmutableOwned,
                        suffix: deferred.suffix,
                        span: if spread { span } else { deferred.span.or(span) },
                    },
                    &scope,
                )?;
        }
    }
    Ok(())
}

/// Parse the one operand of `[in key, value]`, from the comma to the closing bracket.
///
/// WHAT: an insert with a receiver parses its operand as a loose argument to that key. A stored
/// insert completes and checks the operand here, with only its own annotation to type it.
fn parse_whole_insert_operand(
    in_name: StringId,
    token_stream: &mut AstCursor<'_>,
    construction: &mut TemplateConstructionContext,
    slot_name: StringId,
    unbound_key: bool,
    opening_span: Option<SourceSpan>,
    services: DeferredExpressionServices<'_, '_>,
) -> TemplateHeadResult<()> {
    let DeferredExpressionServices {
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = services;
    let invalid = |reason, span| templates::invalid_template_directive(Some(in_name), reason, span);
    token_stream.advance();
    token_stream.skip_newlines();
    let start = token_stream.position();
    let first_span = Some(token_stream.current_span());
    match token_stream.current_tag() {
        TokenTag::VARIADIC => {
            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::SpreadInSlotArgument,
                first_span,
            )
            .into());
        }
        TokenTag::TEMPLATE_CLOSE | TokenTag::COMMA => {
            return Err(invalid(
                InvalidTemplateDirectiveReason::MissingInsertOperand,
                first_span,
            )
            .into());
        }
        TokenTag::EOF => {
            return Err(templates::missing_closing_bracket(first_span, opening_span).into());
        }
        _ => {}
    }

    let receiverless = construction.slot_intake().is_none() && !unbound_key;
    let stored = receiverless && context.kind.is_constant_context();
    let bare_empty = match token_stream.current_tag() {
        TokenTag::NONE_LITERAL => true,
        TokenTag::TEMPLATE_HEAD => token_stream
            .token_ref_at(token_stream.after_newlines(start + 1))
            .is_some_and(|token| token.tag() == TokenTag::TEMPLATE_CLOSE),
        _ => false,
    };
    if bare_empty {
        // Routing reports an unknown key, but this operand can't be typed without one.
        if unbound_key {
            return Err(super::super::tir::unknown_slot_target_error(
                &SlotKey::named(slot_name),
                opening_span,
            )
            .into());
        }
        if stored && construction.output().is_none() {
            return Err(invalid(
                InvalidTemplateDirectiveReason::UnconstrainedStoredInsertOperand,
                first_span,
            )
            .into());
        }
    }

    let routed = construction
        .slot_argument(super::super::tir::SlotContributionPart::Separate)
        .map(|slot| slot.as_whole(true));
    let output = routed
        .map(|slot| slot.output())
        .or(construction.output().filter(|_| stored));
    let ordered_receiver = match routed {
        Some(slot) => slot.literal_receiver(type_interner.environment_mut_for_derived_types()),
        None => output.and_then(|output| {
            output.literal_receiver(true, type_interner.environment_mut_for_derived_types())
        }),
    }
    .map(OrderedLiteralContext::Ready)
    .or_else(|| pending_head_entry(construction, context));
    let environment = type_interner.environment();
    let mut expected = match routed {
        Some(slot) => slot.expected_type(environment),
        None => output.map_or(ExpectedType::Infer, |output| {
            output.interpolation_expected_type(environment)
        }),
    };
    let mut cast_target = routed.map_or(CastTargetContext::None, |slot| {
        slot.cast_target(environment, string_table, path_fork)
    });
    let resources = ExpressionParseResources {
        token_stream: &mut *token_stream,
        scope_context: context,
        type_interner: &mut *type_interner,
        expression_builder: &mut *expression_builder,
        const_values: &mut *const_values,
        expected_type: &mut expected,
        cast_target_context: &mut cast_target,
        value_mode: &ValueMode::ImmutableOwned,
        string_table: &mut *string_table,
        path_fork: &mut *path_fork,
    };
    if stored {
        let operand = declaration_operand(in_name, resources, |resources| {
            parse_independent_operand(resources, |resources| {
                parse_head_expression_with_resources_and_boundary(
                    resources,
                    StoredTemplateUse::TEMPLATE_HEAD,
                    true,
                    false,
                    ordered_receiver,
                    None,
                )
            })
        })?;
        let operand_end = token_stream.position() - 1;
        record_stored_insert_operand(
            operand,
            construction,
            DeferredExpressionServices {
                context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            },
            operand_span(token_stream, start, operand_end),
        )?;
    } else {
        let parse = |resources: ExpressionParseResources<'_, '_, '_>| {
            parse_head_expression_with_resources_and_boundary(
                resources,
                StoredTemplateUse::TEMPLATE_HEAD,
                true,
                routed.is_none(),
                ordered_receiver,
                Some(construction),
            )
        };
        // A constant insert folds before the template that receives it, so its operand
        // completes as soon as the slot supplies a type.
        let expression = if routed.is_some() && context.kind.is_constant_context() {
            parse_independent_operand(resources, parse)
        } else {
            parse(resources)
        }
        .map_err(|error| {
            super::super::tir::RoutedSlotArgument::translate_literal_mismatch(
                routed, error, context,
            )
        });
        // A failed parse can leave the cursor on the operand's first token.
        let operand_end = token_stream.position().saturating_sub(1).max(start);
        let site = operand_span(token_stream, start, operand_end);
        // Later checks report an insert that has no receiver. Accept what its colon form
        // would format, so they don't blame the operand first.
        construction.text_body_interpolation |= receiverless;
        push_parsed_template_head_expression(
            expression,
            TemplateHeadExpressionContext {
                context,
                type_environment: type_interner.environment_mut_for_derived_types(),
                expression_builder,
                const_values,
                construction_context: construction,
                path_fork: &*path_fork,
                value_mode: ValueMode::ImmutableOwned,
            },
            None,
            site,
            string_table,
        )?;
        let unfinished = if construction.receiver_site().is_some() {
            Some(InvalidTemplateStructureReason::OpenHeadWrapperNotApplied)
        } else if construction.has_head_insert {
            Some(InvalidTemplateStructureReason::HelperOutsideWrapperSlot)
        } else {
            None
        };
        if let Some(reason) = unfinished {
            return Err(templates::invalid_template_structure(reason, first_span)
                .with_local_primary_span_end(site.end)
                .into());
        }
    }

    token_stream.skip_newlines();
    if token_stream.current_tag() == TokenTag::COMMA {
        token_stream.advance();
        token_stream.skip_newlines();
    }
    let extra_span = Some(token_stream.current_span());
    match token_stream.current_tag() {
        TokenTag::TEMPLATE_CLOSE => Ok(()),
        TokenTag::EOF => Err(templates::missing_closing_bracket(extra_span, opening_span).into()),
        _ => Err(invalid(
            InvalidTemplateDirectiveReason::WholeInsertNotAlone,
            extra_span,
        )
        .into()),
    }
}

/// Parse the spread operand once with the ordinary expression owner.
fn parse_spread_head_item(
    resources: ExpressionParseResources<'_, '_, '_>,
    construction: &mut TemplateConstructionContext,
    spread: SourceSpan,
) -> TemplateHeadResult<()> {
    let ExpressionParseResources {
        token_stream,
        scope_context,
        type_interner,
        expression_builder,
        const_values,
        expected_type,
        cast_target_context,
        value_mode,
        string_table,
        path_fork,
    } = resources;
    if let Some(span) = spread_typo_span(token_stream) {
        return Err(token_lexical::invalid_expression(
            InvalidExpressionReason::SpreadTypo,
            Some(span),
        )
        .into());
    }
    token_stream.advance();
    token_stream.skip_newlines();
    let start = token_stream.current_tag();
    if matches!(
        start,
        TokenTag::COMMA | TokenTag::TEMPLATE_CLOSE | TokenTag::START_TEMPLATE_BODY | TokenTag::EOF
    ) {
        return Err(token_lexical::invalid_expression(
            InvalidExpressionReason::MissingSpreadOperand,
            Some(spread),
        )
        .into());
    }
    // Check the structural role before an unrelated operand type error can hide it.
    reject_direct_slot_spread(construction.receiver_site(), spread)?;
    if construction.pending_member.is_some()
        && construction.output().is_none()
        && let Some(end) = fresh_operand_end(
            token_stream,
            string_table,
            TemplateHeadLookup {
                context: scope_context,
                expression_builder,
                const_values,
                path_fork,
                environment: type_interner.environment(),
            },
        )?
    {
        let source = RetainedTemplateOperand::capture(token_stream, end, scope_context)?;
        construction.retain_operand(source, ContributionPosition::Spread, spread);
        construction.note_spread(
            spread,
            None,
            type_interner.environment_mut_for_derived_types(),
        );
        token_stream.set_position(end)?;
        return Ok(());
    }
    let mut input = ExpressionParseInput::ordinary(
        ExpressionParseResources {
            token_stream,
            scope_context,
            type_interner,
            expression_builder,
            const_values,
            expected_type,
            cast_target_context,
            value_mode,
            string_table,
            path_fork,
        },
        false,
    )
    .with_numeric_deferral_owner();
    input.stored_template_use = StoredTemplateUse::SPREAD;
    if let Some(ConstructionOutput::Ordered {
        collection_type, ..
    }) = construction
        .output_hint()
        .map(|output| output.unbounded(input.type_interner.environment_mut_for_derived_types()))
    {
        // Context reaches fresh literals, but never coerces an existing fixed or optional source.
        input.ordered_literal_receiver =
            Some(OrderedLiteralContext::Ready(OrderedLiteralReceiver {
                store: collection_type,
                splice: collection_type,
                named_slot: false,
            }));
    } else {
        input.ordered_literal_receiver = construction.ordered_spread_receiver;
    }
    let operand = create_expression_with_trailing_newline_policy(input).and_then(|expression| {
        resolve_eager_ordered_constant_reference(
            expression,
            scope_context,
            expression_builder,
            const_values,
            path_fork,
        )
    });
    let operand = match operand {
        Ok(expression) => Ok(expression),
        Err(ExpressionParseError::NumericDeferral(deferral)) if deferral.complete_fragment => {
            Err(deferral)
        }
        Err(error) => return Err(error.into()),
    };
    push_parsed_template_head_expression(
        operand.map_err(ExpressionParseError::NumericDeferral),
        TemplateHeadExpressionContext {
            context: scope_context,
            type_environment: type_interner.environment_mut_for_derived_types(),
            expression_builder,
            const_values,
            construction_context: construction,
            path_fork,
            value_mode: *value_mode,
        },
        Some(spread),
        Some(spread).into(),
        string_table,
    )
}

/// A receiver in this head owns its entries. Otherwise a fresh spread
/// head projects the enclosing member just like an ordinary collection.
fn pending_head_entry(
    construction: &TemplateConstructionContext,
    context: &ScopeContext,
) -> Option<OrderedLiteralContext> {
    if let Some(cursor) = construction.slot_intake() {
        return cursor
            .pending_member(context)
            .map(OrderedLiteralContext::PendingMember);
    }
    let OrderedLiteralContext::PendingMember(member) = construction.ordered_spread_receiver? else {
        return None;
    };
    Some(OrderedLiteralContext::pending_entry(context, member).1)
}

/// Parses a head operand with no explicit cast target.
#[allow(
    clippy::too_many_arguments,
    reason = "the head dispatcher supplies the operand's type and value mode beside the parser borrows"
)]
fn parse_head_expression(
    token_stream: &mut AstCursor<'_>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    value_mode: &ValueMode,
    head_use: StoredTemplateUse,
    construction: &TemplateConstructionContext,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<OwnedExpr, ExpressionParseError> {
    let mut expected_type = construction.interpolation_expected_type(type_interner.environment());
    parse_head_expression_with_resources_and_boundary(
        ExpressionParseResources {
            token_stream,
            scope_context: context,
            type_interner,
            expression_builder,
            const_values,
            expected_type: &mut expected_type,
            cast_target_context: &mut CastTargetContext::None,
            value_mode,
            string_table,
            path_fork,
        },
        head_use,
        false,
        false,
        pending_head_entry(construction, context),
        None,
    )
}

/// Parses the single optional operand that follows a directive name.
///
/// WHAT: the ordinary head expression grammar, stopped before a second operand.
/// WHY: the directive owns its operand boundary, so it alone can report an extra operand with the
///      directive's name and span. Ordinary expression positions keep the shared missing-operator
///      diagnostic for the same token sequence.
#[allow(
    clippy::too_many_arguments,
    reason = "directive operands share the head expression parser's borrowed resources"
)]
pub(super) fn parse_directive_operand_expression(
    token_stream: &mut AstCursor<'_>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    value_mode: &ValueMode,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    stored_template_use: StoredTemplateUse,
    mut expected: ExpectedType,
) -> Result<OwnedExpr, ExpressionParseError> {
    parse_structural_directive_operand(
        ExpressionParseResources {
            token_stream,
            scope_context: context,
            type_interner,
            expression_builder,
            const_values,
            expected_type: &mut expected,
            cast_target_context: &mut CastTargetContext::None,
            value_mode,
            string_table,
            path_fork,
        },
        stored_template_use,
    )
}

/// Parses one operand that must be a completed value.
pub(super) fn parse_directive_operand_expression_with_resources(
    resources: ExpressionParseResources<'_, '_, '_>,
) -> Result<OwnedExpr, ExpressionParseError> {
    parse_structural_directive_operand(resources, StoredTemplateUse::ORDINARY)
}

/// Parses one operand which owns every token in its window, so a second value reports the
/// ordinary missing operator instead of ending the operand, on the same line or a later one.
pub(super) fn parse_bounded_operand_expression_with_resources(
    resources: ExpressionParseResources<'_, '_, '_>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let token_stream = resources.token_stream;
    let operand = parse_head_expression_with_resources_and_boundary(
        ExpressionParseResources {
            token_stream: &mut *token_stream,
            ..resources
        },
        StoredTemplateUse::ORDINARY,
        false,
        false,
        None,
        None,
    )?;

    token_stream.skip_newlines();
    if !token_stream.is_at_end() && token_stream.current_tag() != TokenTag::EOF {
        return Err(token_lexical::invalid_expression(
            InvalidExpressionReason::ExpectedOperatorBeforeExpression,
            Some(token_stream.current_span()),
        )
        .into());
    }

    Ok(operand)
}

/// Parses the single operand of a structural directive from prepared resources.
///
/// The caller supplies the receiving type and value mode. This parser owns only
/// the directive's single-operand boundary.
fn parse_structural_directive_operand(
    resources: ExpressionParseResources<'_, '_, '_>,
    stored_template_use: StoredTemplateUse,
) -> Result<OwnedExpr, ExpressionParseError> {
    parse_head_expression_with_resources_and_boundary(
        resources,
        stored_template_use,
        true,
        false,
        None,
        None,
    )
}

// Only this boundary owns enough syntax to retain a complete head operand for numeric replay.
// Nested parses may defer, but cannot register an incomplete fragment for body-root completion.
fn parse_head_expression_with_resources_and_boundary(
    resources: ExpressionParseResources<'_, '_, '_>,
    stored_template_use: StoredTemplateUse,
    stop_at_adjacent_operand: bool,
    retain_numeric_literals: bool,
    ordered_receiver: Option<OrderedLiteralContext>,
    construction: Option<&TemplateConstructionContext>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let ExpressionParseResources {
        token_stream,
        scope_context: context,
        type_interner,
        expression_builder,
        const_values,
        expected_type,
        cast_target_context,
        value_mode,
        string_table,
        path_fork,
    } = resources;
    let mut input = ExpressionParseInput::ordinary(
        ExpressionParseResources {
            token_stream,
            scope_context: context,
            type_interner: &mut *type_interner,
            expression_builder: &mut *expression_builder,
            const_values: &mut *const_values,
            expected_type,
            cast_target_context,
            value_mode,
            string_table,
            path_fork: &mut *path_fork,
        },
        false,
    )
    .with_numeric_deferral_owner();
    if retain_numeric_literals {
        input.numeric_retention = NumericFragmentRetention::LiteralRecipe;
    }
    input.stop_at_adjacent_operand = stop_at_adjacent_operand;
    input.stored_template_use = stored_template_use;
    input.ordered_literal_receiver = ordered_receiver;
    if let Some(construction) = construction {
        let intake = construction.slot_intake();
        if !construction.single_expression_child {
            input.head_construction = Some(construction);
        }
        if !stop_at_adjacent_operand
            && (intake.is_some() || construction.is_slot_insert_head && construction.is_ordered())
            && let Some(insert) = super::super::tir::complete_structural_insert(
                input.token_stream,
                input.token_stream.position(),
                None,
                input.string_table,
                TemplateHeadLookup {
                    context,
                    expression_builder: input.expression_builder,
                    const_values: input.const_values,
                    path_fork: input.path_fork,
                    environment: input.type_interner.environment(),
                },
            )?
        {
            input.structural_insert = Some((insert, intake));
            input.head_construction = Some(construction);
            if intake.is_none() {
                // A stored insert head has no receiver yet. Like its body,
                // a transparent operand shares the declaration's rank.
                input.construction_receiver = construction.output().map(|output| {
                    output
                        .unbounded(input.type_interner.environment_mut_for_derived_types())
                        .result_type()
                });
                *input.expected_type = ExpectedType::Infer;
            }
        } else if !stop_at_adjacent_operand && ordered_receiver.is_none() {
            input.ordered_literal_receiver = pending_head_entry(construction, context);
        }
    }

    let expression = create_expression_with_trailing_newline_policy(input)?;
    let expression = if !stop_at_adjacent_operand {
        let span = expression_builder.view_owned(expression)?.span();
        materialize_constant_template_expression(
            expression,
            context,
            expression_builder,
            const_values,
            string_table,
            path_fork,
            type_interner.environment(),
            span,
        )?
    } else {
        expression
    };
    // WHY: an explicit String `#` constant interpolated into a template reads as its value, like an
    // operator operand does, so `[greeting]` folds to text instead of staying a runtime read.
    let replacement = explicit_constant_operand(
        expression,
        ExplicitConstantPayload::Text,
        context,
        path_fork,
        expression_builder,
        const_values,
    )?;
    Ok(replacement.unwrap_or(expression))
}

/// Resolve explicit eager constants for preparation. Aggregate ingestion belongs
/// to reduction, where the selected expression has its loop bindings.
pub(crate) fn resolve_eager_ordered_constant_reference(
    expression: OwnedExpr,
    context: &ScopeContext,
    expressions: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    paths: &PathInternerFork,
) -> Result<OwnedExpr, ExpressionParseError> {
    if context.is_const_body() && !context.is_local_const_initializer() {
        return Ok(expression);
    }
    Ok(explicit_constant_operand(
        expression,
        ExplicitConstantPayload::Any,
        context,
        paths,
        expressions,
        constants,
    )?
    .unwrap_or(expression))
}

/// Resolves the value mode for one template-head symbol reference.
///
/// WHAT: reads the authored mode from a ready declaration, or from the body-owned pending
///       numeric row that owns an unresolved binding.
/// WHY: a pending numeric binding has no declaration and must not be treated as an absent
///      name or defaulted before body completion, so the construction row owns the mode.
fn head_reference_value_mode(
    context: &ScopeContext,
    reference: &ScopeDeclarationRef<'_>,
) -> Result<ValueMode, InfrastructureFailure> {
    match reference {
        ScopeDeclarationRef::Local { declaration, .. } => Ok(declaration.value_mode.to_owned()),
        ScopeDeclarationRef::Shared(declaration) => Ok(declaration.value_mode.to_owned()),
        ScopeDeclarationRef::PendingNumeric { binding, .. } => {
            context.pending_numeric_value_mode(*binding).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "pending numeric binding reference had no construction row value mode",
                )
            })
        }
    }
}

/// Find a control-flow suffix that follows a head item without a separating comma.
///
/// WHAT: reports the span of the first top-level `if`/`loop` reached before a comma or a body
/// boundary, starting from the token after the current one.
/// WHY: the head parser turns that span into `MissingCommaBeforeControlFlowSuffix`.
fn find_unseparated_control_flow_suffix(token_stream: &mut AstCursor) -> Option<SourceSpan> {
    let resume = token_stream.position();
    let end = token_stream.length();
    let mut nesting_depth = NestingDepth::default();
    let mut suffix_span = None;
    // The current token may open the item, as in `[[if from key: ...]: ...]`; its own
    // `if` or `loop` is nested inside that item, never a suffix of this head.
    nesting_depth.step_tag(token_stream.current_tag());
    token_stream.advance();
    while token_stream.position() < end && !token_stream.is_at_end() {
        let tag = token_stream.current_tag();
        // `Eof` never advances on either cursor lane, so the search ends here.
        if tag == TokenTag::EOF {
            break;
        }
        if nesting_depth.is_top_level() {
            match tag {
                TokenTag::COMMA | TokenTag::START_TEMPLATE_BODY | TokenTag::TEMPLATE_CLOSE => break,
                TokenTag::IF | TokenTag::LOOP => {
                    suffix_span = Some(token_stream.current_span());
                    break;
                }
                _ => {}
            }
        }
        nesting_depth.step_tag(tag);
        token_stream.advance();
    }
    token_stream
        .set_position(resume)
        .expect("suffix span scan resume stays inside the active parser view");
    suffix_span
}
