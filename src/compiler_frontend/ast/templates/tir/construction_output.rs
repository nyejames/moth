//! Construction-output contract for one TIR template.
//!
//! A declared receiver or early text evidence can settle output before
//! interpolation intake. Otherwise completion joins the authored contributions.
//! Derived templates carry the resolved contract without rescanning source.

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::parse_expression_input::OrderedLiteralReceiver;
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeContext;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template_head_parser::TemplateHeadLookup;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, templates, types_borrows_targets,
};
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, InvalidTemplateStructureReason, TypeMismatchContext,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::style_directives::{
    CoreStyleDirectiveKind, StyleDirectiveKind, StyleDirectiveSpec, TemplateHeadTag,
};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::type_coercion::parse_context::{
    CastTargetContext, ExpectedType, is_numeric_literal_destination_type_id,
};
use crate::compiler_frontend::utilities::token_scan::{NestingDepth, classify_ast_bracket_at};

/// TIR-local result of one structural construction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConstructionOutput {
    /// Character construction.
    Text,
    /// Growable ordered construction of `element_type`.
    Ordered {
        collection_type: TypeId,
        element_type: TypeId,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContributionPosition {
    Head,
    Body,
    Spread,
}

impl ConstructionOutput {
    pub(crate) fn is_ordered(self) -> bool {
        matches!(self, Self::Ordered { .. })
    }

    /// Literal hint for interpolations. Numeric leaves use the element identity; other
    /// interpolations stay inferred so `[T]` children can splice.
    pub(crate) fn interpolation_expected_type(self, environment: &TypeEnvironment) -> ExpectedType {
        match self {
            Self::Ordered { element_type, .. }
                if is_numeric_literal_destination_type_id(element_type, environment) =>
            {
                ExpectedType::NumericLiteral(element_type)
            }
            _ => ExpectedType::Infer,
        }
    }

    pub(crate) fn contribution_role(
        self,
        contributed: TypeId,
        position: ContributionPosition,
        environment: &TypeEnvironment,
        context: &ScopeContext,
        span: Option<SourceSpan>,
    ) -> Result<OrderedContributionRole, TemplateError> {
        let Self::Ordered {
            collection_type,
            element_type,
        } = self
        else {
            unreachable!("only ordered construction intake assigns contribution roles")
        };
        let construction_facts = context.generic_construction.as_ref();
        let retained_role = construction_facts.and_then(|facts| facts.retained_role(span));
        let authored_spread = position == ContributionPosition::Spread;
        let can_store = !authored_spread && contributed == element_type;
        let splice_element = || environment.collection_element_type(contributed);
        let role = if can_store && retained_role != Some(OrderedContributionRole::SpliceElements) {
            OrderedContributionRole::StoreOne
        } else if position != ContributionPosition::Head
            && (authored_spread || retained_role != Some(OrderedContributionRole::StoreOne))
            && (contributed == collection_type || splice_element() == Some(element_type))
        {
            OrderedContributionRole::SpliceElements
        } else {
            if authored_spread {
                let Some(found_element) = splice_element() else {
                    return Err(spread_operand_error(contributed, false, span));
                };
                return Err(types_borrows_targets::type_mismatch(
                    element_type,
                    found_element,
                    TypeMismatchContext::CollectionElement,
                    span,
                )
                .into());
            }
            return Err(types_borrows_targets::type_mismatch(
                if retained_role == Some(OrderedContributionRole::SpliceElements) {
                    collection_type
                } else {
                    element_type
                },
                contributed,
                TypeMismatchContext::General,
                span,
            )
            .into());
        };
        // The const interpreter cannot fold maps; runtime values use ordinary storage.
        if (context.kind.is_constant_context() || context.is_const_body())
            && environment.is_map_type(contributed)
        {
            return Err(choices_control_flow::compile_time_evaluation_error(
                CompileTimeEvaluationErrorReason::ConstantInitializerNotFoldable,
                None,
                span,
            )
            .into());
        }
        if let Some(facts) = construction_facts {
            facts.record_role(span, role);
        }
        Ok(role)
    }
}

pub(crate) fn spread_operand_error(
    type_id: TypeId,
    string_required: bool,
    span: Option<SourceSpan>,
) -> TemplateError {
    templates::invalid_template_structure(
        if string_required {
            InvalidTemplateStructureReason::SpreadRequiresString { type_id }
        } else {
            InvalidTemplateStructureReason::SpreadRequiresCollection { type_id }
        },
        span,
    )
    .into()
}

/// Receiving evidence carried through `parse_template_expression` and `Template::new_*`.
#[derive(Clone, Copy)]
pub(crate) struct TemplateReceivingEvidence {
    pub(crate) expected: ExpectedType,
    pub(crate) text_receiver: bool,
    pub(crate) classified_head_spread: Option<bool>,
    pub(crate) ordered_spread_receiver: Option<OrderedLiteralReceiver>,
    pub(crate) complete_spread_source_wrapper: bool,
    pub(crate) retain_inferred_output: bool,
}

impl TemplateReceivingEvidence {
    pub(crate) fn infer() -> Self {
        Self {
            expected: ExpectedType::Infer,
            text_receiver: false,
            classified_head_spread: None,
            ordered_spread_receiver: None,
            complete_spread_source_wrapper: false,
            retain_inferred_output: false,
        }
    }

    pub(crate) fn from_parse_hints(
        expected: ExpectedType,
        cast_target: CastTargetContext,
        environment: &TypeEnvironment,
    ) -> Self {
        Self {
            expected,
            text_receiver: is_string_cast_target(cast_target, environment),
            ..Self::infer()
        }
    }

    pub(crate) fn known(type_id: TypeId) -> Self {
        Self {
            expected: ExpectedType::Known(type_id),
            text_receiver: false,
            ..Self::infer()
        }
    }

    pub(crate) fn text() -> Self {
        Self {
            expected: ExpectedType::Infer,
            text_receiver: true,
            ..Self::infer()
        }
    }
}

/// A fixed destination is unsupported. Token payload failures retain their original cause.
#[derive(Debug)]
pub(crate) enum OrderedReceiverRejection {
    FixedDestination,
    RetainedPayload(InfrastructureFailure),
}

/// Decide the contract from receiving evidence, formatters and own-depth raw text.
///
/// An established `[T]` wins even over raw text. Otherwise a receiverless
/// construction remains uncommitted until its authored contributions are parsed.
pub(crate) fn resolve_construction_output(
    evidence: TemplateReceivingEvidence,
    environment: &TypeEnvironment,
    token_stream: &AstCursor<'_>,
    string_table: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
) -> Result<Option<ConstructionOutput>, OrderedReceiverRejection> {
    if let Some(output) = ordered_receiver_output(evidence.expected, environment)? {
        return Ok(Some(output));
    }
    if evidence.text_receiver
        || evidence.expected.known_type_id().is_some_and(|type_id| {
            unwrap_option_layers(type_id, environment) == environment.builtins().string
        })
        || construction_establishes_text(token_stream, string_table, lookup)
            .map_err(OrderedReceiverRejection::RetainedPayload)?
    {
        return Ok(Some(ConstructionOutput::Text));
    }
    Ok(None)
}

fn ordered_receiver_output(
    expected: ExpectedType,
    environment: &TypeEnvironment,
) -> Result<Option<ConstructionOutput>, OrderedReceiverRejection> {
    let Some(type_id) = expected.known_type_id() else {
        return Ok(None);
    };
    let type_id = unwrap_option_layers(type_id, environment);
    if type_id == environment.builtins().string {
        return Ok(None);
    }
    let Some(shape) = environment.collection_shape(type_id) else {
        return Ok(None);
    };
    if shape.fixed_capacity.is_some() {
        return Err(OrderedReceiverRejection::FixedDestination);
    }
    Ok(Some(ConstructionOutput::Ordered {
        collection_type: type_id,
        element_type: shape.element_type,
    }))
}

/// Check the entire receiving body for raw text before parsing its interpolations.
/// Receiver-dependent expression intake needs the answer before it consumes the
/// source. Only controls proven to share the receiver expose their body text here;
/// the bracket scanner supplies boundaries, and the head parser still owns syntax.
pub(crate) fn construction_establishes_text(
    token_stream: &AstCursor<'_>,
    string_table: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
) -> Result<bool, InfrastructureFailure> {
    let style_directives = &lookup.context.style_directives;
    let source = token_stream.source_tokens();
    let Some(opening) = token_stream.current() else {
        return Ok(false);
    };
    let closing = source.bracket_closer(opening.index());
    let mut index = token_stream.position() + 1;
    let mut depth = NestingDepth::default();
    let mut in_body = false;
    'receiving_body: while let Some(token) = token_stream.token_ref_at(index) {
        if closing.is_some_and(|close| token.index() >= close) {
            break;
        }
        let tag = token.tag();
        if tag == TokenTag::EOF {
            break;
        }
        if tag == TokenTag::TEMPLATE_HEAD
            && let Some(close) = token_stream.bracket_closer_position(index)
        {
            // An immediate slot declaration fixes the body sink even when it
            // appears after an interpolation. Other child views own their types.
            if in_body {
                if closing.is_some()
                    && let Some(control) = classify_ast_bracket_at(token_stream, index).control_body
                    && control_shares_receiver(token_stream, index, control, string_table, lookup)?
                {
                    index = control.start;
                    continue 'receiving_body;
                }
                if has_slot_directive(token_stream, index + 1, close, string_table, lookup, false)?
                {
                    return Ok(true);
                }
            }
            index = close + 1;
            continue;
        }
        if !in_body {
            if depth.is_top_level() && tag == TokenTag::START_TEMPLATE_BODY {
                in_body = true;
                index += 1;
                continue;
            }
            if depth.is_top_level()
                && tag == TokenTag::STYLE_DIRECTIVE
                && let Some(name_id) = token_stream.token_string_id_at_in(index, string_table)?
                && style_directives
                    .find(string_table.resolve(name_id))
                    .is_some_and(directive_establishes_text)
            {
                return Ok(true);
            }
            depth.step_tag(tag);
            index += 1;
            continue;
        }
        match tag {
            TokenTag::TEMPLATE_CLOSE if closing.is_none() => break,
            TokenTag::CLOSE_CURLY => break,
            TokenTag::RAW_STRING_LITERAL | TokenTag::STRING_SLICE_LITERAL => {
                if let Some(text_id) = token_stream.token_string_id_at_in(index, string_table)? {
                    let text = string_table.resolve(text_id);
                    if !is_layout_text(text) {
                        return Ok(true);
                    }
                }
            }
            _ => {}
        }
        index += 1;
    }
    Ok(false)
}

/// Only a control whose prefix cannot open a receiver shares raw text with its parent.
pub(crate) fn control_shares_receiver(
    cursor: &AstCursor<'_>,
    opening: usize,
    control: crate::compiler_frontend::utilities::token_scan::BracketControlBody,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
) -> Result<bool, InfrastructureFailure> {
    head_items_share_receiver(cursor, opening + 1, control.prefix_end, strings, lookup)
}

fn head_items_share_receiver(
    cursor: &AstCursor<'_>,
    mut position: usize,
    end: usize,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
) -> Result<bool, InfrastructureFailure> {
    let mut depth = NestingDepth::default();
    let mut item_start = true;
    while position < end {
        let Some(token) = cursor.token_ref_at(position) else {
            break;
        };
        let tag = token.tag();
        if depth.is_top_level() {
            if tag == TokenTag::COMMA {
                item_start = true;
            } else if item_start && tag != TokenTag::NEWLINE {
                let opens_receiver = match tag {
                    TokenTag::SYMBOL | TokenTag::OPEN_PARENTHESIS | TokenTag::PATH => {
                        grouped_or_reference_prefix_opens_receiver(
                            cursor, position, strings, lookup,
                        )?
                    }
                    TokenTag::TEMPLATE_HEAD => {
                        inline_template_opens_receiver(cursor, position, strings, lookup)?
                    }
                    TokenTag::STYLE_DIRECTIVE => {
                        // `$fresh` changes inheritance, not the control's output.
                        !cursor
                            .token_string_id_at_in(position, strings)?
                            .is_some_and(|name| {
                                lookup
                                    .context
                                    .style_directives
                                    .find(strings.resolve(name))
                                    .is_some_and(|spec| {
                                        matches!(
                                            spec.kind,
                                            StyleDirectiveKind::Core(CoreStyleDirectiveKind::Fresh)
                                        )
                                    })
                            })
                    }
                    _ => false,
                };
                if opens_receiver {
                    return Ok(false);
                }
                item_start = false;
            }
        }
        if tag == TokenTag::TEMPLATE_HEAD
            && let Some(closer) = cursor.bracket_closer_position(position)
        {
            position = closer + 1;
        } else {
            depth.step_tag(tag);
            position += 1;
        }
    }
    Ok(true)
}

fn grouped_or_reference_prefix_opens_receiver(
    cursor: &AstCursor<'_>,
    mut position: usize,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
) -> Result<bool, InfrastructureFailure> {
    use crate::compiler_frontend::ast::field_access::StoredInsertUse;

    let tag_at = |index| cursor.token_ref_at(index).map(|token| token.tag());
    let skip_newlines = |mut index| {
        while tag_at(index) == Some(TokenTag::NEWLINE) {
            index += 1;
        }
        index
    };
    let mut groups = 0;
    while tag_at(position) == Some(TokenTag::OPEN_PARENTHESIS) {
        groups += 1;
        position = skip_newlines(position + 1);
    }
    let operand = tag_at(position);
    let last = match operand {
        Some(TokenTag::SYMBOL) => {
            let mut last = position;
            while tag_at(last + 1) == Some(TokenTag::DOT)
                && tag_at(last + 2) == Some(TokenTag::SYMBOL)
            {
                last += 2;
            }
            last
        }
        Some(TokenTag::TEMPLATE_HEAD) => {
            let Some(close) = cursor.bracket_closer_position(position) else {
                return Ok(true);
            };
            close
        }
        // Prepared path-qualified primaries are resolved by expression intake.
        Some(TokenTag::PATH) => return Ok(true),
        _ => return Ok(false),
    };
    let mut boundary = last;
    for _ in 0..groups {
        boundary = skip_newlines(boundary + 1);
        if tag_at(boundary) != Some(TokenTag::CLOSE_PARENTHESIS) {
            return Ok(false);
        }
    }
    let Some(terminator) = StoredInsertUse::head_item_terminator(cursor, boundary) else {
        return Ok(false);
    };
    if operand == Some(TokenTag::TEMPLATE_HEAD) {
        return inline_template_opens_receiver(cursor, position, strings, lookup);
    }
    lookup.head_reference_is_structural(cursor, position, last, terminator, strings)
}

/// A completed inline value is ordinary unless its authored slot layout still
/// exposes a receiver, including slots in its nested body children.
fn inline_template_opens_receiver(
    cursor: &AstCursor<'_>,
    opening: usize,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
) -> Result<bool, InfrastructureFailure> {
    let head = classify_ast_bracket_at(cursor, opening);
    let Some(close) = head.closing_position else {
        return Ok(false);
    };
    if !head.uses_template_construction() {
        return Ok(false);
    }
    let head_end = head.body_start.unwrap_or(close);
    if has_slot_directive(cursor, opening + 1, head_end, strings, lookup, true)? {
        return Ok(true);
    }
    if let Some(body_start) = head.body_start {
        let mut position = body_start;
        while position < close {
            if let Some(child_close) = cursor.bracket_closer_position(position) {
                if has_slot_directive(cursor, position + 1, child_close, strings, lookup, false)? {
                    return Ok(true);
                }
                // Skip the child's head, but continue through its body (including
                // any control body). Its closer remains inside our outer bound.
                position = classify_ast_bracket_at(cursor, position)
                    .body_start
                    .unwrap_or(child_close + 1);
            } else {
                position += 1;
            }
        }
        return Ok(false);
    }
    Ok(!head_items_share_receiver(
        cursor,
        opening + 1,
        head.control_body
            .map_or(head_end, |control| control.prefix_end),
        strings,
        lookup,
    )?)
}

/// The slot layout of a source bracket starts at its own directives, not at nested operands.
fn has_slot_directive(
    cursor: &AstCursor<'_>,
    mut position: usize,
    end: usize,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
    include_insert: bool,
) -> Result<bool, InfrastructureFailure> {
    let mut depth = NestingDepth::default();
    while position < end {
        let Some(token) = cursor.token_ref_at(position) else {
            break;
        };
        let tag = token.tag();
        if depth.is_top_level() {
            if tag == TokenTag::START_TEMPLATE_BODY {
                break;
            }
            if tag == TokenTag::STYLE_DIRECTIVE
                && let Some(name) = cursor.token_string_id_at_in(position, strings)?
                && let Some(spec) = lookup.context.style_directives.find(strings.resolve(name))
                && let StyleDirectiveKind::Core(kind) = spec.kind
                && (matches!(
                    kind,
                    CoreStyleDirectiveKind::Slot | CoreStyleDirectiveKind::Supplied
                ) || include_insert && matches!(kind, CoreStyleDirectiveKind::In))
            {
                return Ok(true);
            }
        }
        if tag == TokenTag::TEMPLATE_HEAD
            && let Some(close) = cursor.bracket_closer_position(position)
        {
            position = close + 1;
        } else {
            depth.step_tag(tag);
            position += 1;
        }
    }
    Ok(false)
}

pub(crate) fn is_layout_text(text: &str) -> bool {
    text.chars()
        .all(|character| matches!(character, ' ' | '\t' | '\n' | '\r'))
}

fn directive_establishes_text(spec: &StyleDirectiveSpec) -> bool {
    spec.head_compatibility
        .presence_tags
        .intersects(TemplateHeadTag::FORMATTER_DIRECTIVE)
        || matches!(
            spec.kind,
            StyleDirectiveKind::Handler(_)
                | StyleDirectiveKind::Core(
                    CoreStyleDirectiveKind::Raw
                        | CoreStyleDirectiveKind::Slot
                        | CoreStyleDirectiveKind::In
                        | CoreStyleDirectiveKind::Supplied
                        | CoreStyleDirectiveKind::Before
                        | CoreStyleDirectiveKind::After
                        | CoreStyleDirectiveKind::Note
                )
        )
}

fn is_string_cast_target(cast_target: CastTargetContext, environment: &TypeEnvironment) -> bool {
    let type_id = match cast_target {
        CastTargetContext::ExplicitBoundary { target_type_id, .. }
        | CastTargetContext::TargetNotBuiltin { target_type_id }
        | CastTargetContext::TargetIsGenericParameter { target_type_id } => target_type_id,
        CastTargetContext::None => return false,
    };
    unwrap_option_layers(type_id, environment) == environment.builtins().string
}

fn unwrap_option_layers(mut type_id: TypeId, environment: &TypeEnvironment) -> TypeId {
    while let Some(inner) = environment.option_inner_type(type_id) {
        type_id = inner;
    }
    type_id
}
