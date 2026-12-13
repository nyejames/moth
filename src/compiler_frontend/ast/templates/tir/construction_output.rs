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
use crate::compiler_frontend::ast::templates::template_head_parser::{
    TemplateHeadLookup, complete_head_operand,
};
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
    CoreStyleDirectiveKind, StyleDirectiveKind, StyleDirectiveSpec, TemplateOutputRequirement,
};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::type_coercion::parse_context::{
    CastTargetContext, ExpectedType, is_numeric_literal_destination_type_id,
};
use crate::compiler_frontend::utilities::token_scan::{
    BracketHead, NestingDepth, classify_ast_bracket_at,
};

/// TIR-local result of one structural construction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ConstructionOutput {
    /// Character construction.
    FixedText(TypeId),
    Text,
    /// Ordered construction of `element_type`.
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
    pub(crate) fn is_text(self) -> bool {
        matches!(self, Self::Text | Self::FixedText(_))
    }

    pub(crate) fn result_type(self) -> TypeId {
        match self {
            Self::Text => crate::compiler_frontend::datatypes::ids::builtin_type_ids::STRING,
            Self::FixedText(collection_type)
            | Self::Ordered {
                collection_type, ..
            } => collection_type,
        }
    }

    pub(crate) fn constructs_collection(self) -> bool {
        !matches!(self, Self::Text)
    }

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
        self.contribution_role_with_mismatch(
            contributed,
            position,
            environment,
            context,
            span,
            |expected| {
                types_borrows_targets::type_mismatch(
                    expected,
                    contributed,
                    TypeMismatchContext::General,
                    span,
                )
                .into()
            },
        )
    }

    pub(super) fn contribution_role_with_mismatch(
        self,
        contributed: TypeId,
        position: ContributionPosition,
        environment: &TypeEnvironment,
        context: &ScopeContext,
        span: Option<SourceSpan>,
        mismatch: impl FnOnce(TypeId) -> TemplateError,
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
            return Err(mismatch(
                if retained_role == Some(OrderedContributionRole::SpliceElements) {
                    collection_type
                } else {
                    element_type
                },
            ));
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

#[derive(Clone, Copy, Debug)]
pub(crate) struct TemplateHeadForm {
    pub(crate) has_body: bool,
    pub(crate) has_spread: bool,
}

impl From<&BracketHead> for TemplateHeadForm {
    fn from(head: &BracketHead) -> Self {
        Self {
            has_body: head.body_colon.is_some(),
            has_spread: head.head_spread.is_some(),
        }
    }
}

/// Receiving evidence carried through `parse_template_expression` and `Template::new_*`.
#[derive(Clone)]
pub(crate) struct TemplateReceivingEvidence {
    pub(crate) expected: ExpectedType,
    pub(crate) text_receiver: bool,
    pub(crate) classified_head: Option<TemplateHeadForm>,
    pub(crate) ordered_spread_receiver: Option<OrderedLiteralReceiver>,
    pub(crate) retain_inferred_output: bool,
    pub(crate) enclosing_output: Option<ConstructionOutput>,
    pub(crate) inherited_slot_output: Option<ConstructionOutput>,
    pub(crate) slot_intake: Option<super::SlotIntakeCursor>,
}

impl TemplateReceivingEvidence {
    pub(crate) fn infer() -> Self {
        Self {
            expected: ExpectedType::Infer,
            text_receiver: false,
            classified_head: None,
            ordered_spread_receiver: None,
            retain_inferred_output: false,
            enclosing_output: None,
            inherited_slot_output: None,
            slot_intake: None,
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

/// Decide the contract from receiving evidence, formatters and own-depth raw text.
///
/// An established `[T]` wins even over raw text. Otherwise a receiverless
/// construction remains uncommitted until its authored contributions are parsed.
pub(crate) fn resolve_construction_output(
    evidence: &TemplateReceivingEvidence,
    environment: &TypeEnvironment,
    token_stream: &AstCursor<'_>,
    string_table: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
) -> Result<Option<ConstructionOutput>, InfrastructureFailure> {
    if let Some(output) = collection_receiver_output(evidence.expected, environment) {
        return Ok(Some(output));
    }
    if evidence.text_receiver
        || evidence.expected.known_type_id().is_some_and(|type_id| {
            unwrap_option_layers(type_id, environment) == environment.builtins().string
        })
        || construction_establishes_text(token_stream, string_table, lookup)?
    {
        return Ok(Some(ConstructionOutput::Text));
    }
    Ok(None)
}

fn collection_receiver_output(
    expected: ExpectedType,
    environment: &TypeEnvironment,
) -> Option<ConstructionOutput> {
    let type_id = unwrap_option_layers(expected.known_type_id()?, environment);
    let shape = environment.collection_shape(type_id)?;
    if shape.element_type == environment.builtins().char {
        return Some(if shape.fixed_capacity.is_some() {
            ConstructionOutput::FixedText(type_id)
        } else {
            ConstructionOutput::Text
        });
    }
    Some(ConstructionOutput::Ordered {
        collection_type: type_id,
        element_type: shape.element_type,
    })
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
    let mut head_end = None;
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
            // Only a control sharing this construction can establish its
            // output from raw body text. Other children own their output.
            if head_end.is_some()
                && closing.is_some()
                && let Some(control) = classify_ast_bracket_at(token_stream, index).control_body
                && control_shares_receiver(token_stream, index, control, string_table, lookup)?
            {
                index = control.start;
                continue 'receiving_body;
            }
            index = close + 1;
            continue;
        }
        let Some(head_prefix_end) = head_end else {
            if depth.is_top_level() && tag == TokenTag::START_TEMPLATE_BODY {
                head_end = Some(index);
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
        };
        match tag {
            TokenTag::TEMPLATE_CLOSE if closing.is_none() => break,
            TokenTag::CLOSE_CURLY => break,
            TokenTag::RAW_STRING_LITERAL | TokenTag::STRING_SLICE_LITERAL => {
                if let Some(text_id) = token_stream.token_string_id_at_in(index, string_table)? {
                    let text = string_table.resolve(text_id);
                    if !is_layout_text(text) {
                        // The candidate text only belongs to the caller when no head receiver
                        // routes it. This also covers raw text found through a shared control.
                        let prefix_end =
                            classify_ast_bracket_at(token_stream, token_stream.position())
                                .control_body
                                .map_or(head_prefix_end, |control| control.prefix_end);
                        return head_items_share_receiver(
                            token_stream,
                            token_stream.position() + 1,
                            prefix_end,
                            string_table,
                            lookup,
                            true,
                        );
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
    head_items_share_receiver(
        cursor,
        opening + 1,
        control.prefix_end,
        strings,
        lookup,
        false,
    )
}

/// A nested payload with its own open receiver chooses its result before its
/// surrounding slot classifies that result as a store or splice.
pub(crate) fn head_opens_own_receiver(
    cursor: &AstCursor<'_>,
    body_colon: usize,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
) -> Result<bool, InfrastructureFailure> {
    Ok(!head_items_share_receiver(
        cursor,
        cursor.position() + 1,
        body_colon,
        strings,
        lookup,
        true,
    )?)
}

fn head_items_share_receiver(
    cursor: &AstCursor<'_>,
    mut position: usize,
    end: usize,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
    receiver_only: bool,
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
                            cursor,
                            position,
                            strings,
                            lookup,
                            receiver_only,
                        )?
                    }
                    TokenTag::TEMPLATE_HEAD => inline_template_opens_receiver(
                        cursor,
                        position,
                        strings,
                        lookup,
                        receiver_only,
                    )?,
                    TokenTag::STYLE_DIRECTIVE if !receiver_only => {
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
    position: usize,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
    receiver_only: bool,
) -> Result<bool, InfrastructureFailure> {
    let Some((operand, end)) = complete_head_operand(cursor, position) else {
        return Ok(false);
    };
    let operand_start = *operand.start();
    if cursor
        .token_ref_at(operand_start)
        .is_some_and(|token| token.tag() == TokenTag::TEMPLATE_HEAD)
    {
        return inline_template_opens_receiver(
            cursor,
            operand_start,
            strings,
            lookup,
            receiver_only,
        );
    }
    lookup.head_reference_blocks_body_text(cursor, position..=end, operand, strings, receiver_only)
}

/// A completed inline value is ordinary unless its authored slot layout still
/// exposes a receiver, including slots in its nested body children.
fn inline_template_opens_receiver(
    cursor: &AstCursor<'_>,
    opening: usize,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
    receiver_only: bool,
) -> Result<bool, InfrastructureFailure> {
    let head = classify_ast_bracket_at(cursor, opening);
    let Some(close) = head.closing_position else {
        return Ok(false);
    };
    if !head.uses_template_construction() {
        return Ok(false);
    }
    let head_end = head.body_start.unwrap_or(close);
    if has_slot_directive(
        cursor,
        opening + 1,
        head_end,
        strings,
        lookup,
        !receiver_only,
    )? {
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
        receiver_only,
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
                && spec.output_requirement == TemplateOutputRequirement::Any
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
    spec.output_requirement == TemplateOutputRequirement::Character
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
