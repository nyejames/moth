//! Construction-output contract for one TIR template.
//!
//! A declared receiver or early text evidence can settle output before
//! interpolation intake. Otherwise completion joins the authored contributions.
//! Derived templates carry the resolved contract without rescanning source.

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::parse_expression_input::OrderedLiteralContext;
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
use crate::compiler_frontend::folded_template::TemplateOutput;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::style_directives::{StyleDirectiveSpec, TemplateOutputRequirement};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::type_coercion::parse_context::{
    CastDestination, CastTargetContext, ExpectedType, is_numeric_literal_destination_type_id,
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
    /// The stored-pattern form of this output.
    pub(crate) fn pattern_output(self) -> TemplateOutput<TypeId> {
        match self {
            Self::Text => TemplateOutput::Text,
            Self::FixedText(collection) => TemplateOutput::FixedText(collection),
            Self::Ordered {
                collection_type,
                element_type,
            } => TemplateOutput::Ordered {
                collection: collection_type,
                element: element_type,
            },
        }
    }

    pub(crate) fn from_pattern_output(output: &TemplateOutput<TypeId>) -> Self {
        match *output {
            TemplateOutput::Text => Self::Text,
            TemplateOutput::FixedText(collection) => Self::FixedText(collection),
            TemplateOutput::Ordered {
                collection,
                element,
            } => Self::Ordered {
                collection_type: collection,
                element_type: element,
            },
        }
    }

    /// The same exact element establishes a slot's local shape before replay
    /// and the final receiver after all contributing operands have been checked.
    pub(in crate::compiler_frontend::ast::templates) fn from_inferred_element(
        element_type: TypeId,
        environment: &mut TypeEnvironment,
    ) -> Self {
        if element_type == environment.builtins().char {
            Self::Text
        } else {
            Self::Ordered {
                collection_type: environment.intern_collection(element_type, None),
                element_type,
            }
        }
    }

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

    /// An operand borrows the element shape, not the completed receiver's bound.
    pub(crate) fn unbounded(self, environment: &mut TypeEnvironment) -> Self {
        match self {
            Self::FixedText(_) => Self::Text,
            Self::Ordered {
                collection_type,
                element_type,
            } if environment
                .collection_fixed_capacity(collection_type)
                .is_some() =>
            {
                Self::Ordered {
                    collection_type: environment.intern_collection(element_type, None),
                    element_type,
                }
            }
            _ => self,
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
    pub(crate) ordered_spread_receiver: Option<OrderedLiteralContext>,
    pub(crate) retain_inferred_output: bool,
    pub(crate) pending_member: Option<ConstructionOutput>,
    pub(crate) enclosing_output: Option<ConstructionOutput>,
    pub(crate) head_declarations: Option<super::super::pending_declarations::HeadDeclarations>,
    pub(crate) inherited_slot_output: Option<ConstructionOutput>,
    pub(crate) slot_intake: Option<super::SlotIntakeCursor>,
    pub(crate) structural_insert: Option<StructuralInsertOperand>,
    pub(crate) retain_text_slot_operands: bool,
}

impl TemplateReceivingEvidence {
    pub(crate) fn infer() -> Self {
        Self {
            expected: ExpectedType::Infer,
            text_receiver: false,
            classified_head: None,
            ordered_spread_receiver: None,
            retain_inferred_output: false,
            pending_member: None,
            enclosing_output: None,
            head_declarations: None,
            inherited_slot_output: None,
            slot_intake: None,
            structural_insert: None,
            retain_text_slot_operands: false,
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

pub(crate) fn collection_receiver_output(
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
    opening: usize,
    body_colon: usize,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
) -> Result<bool, InfrastructureFailure> {
    Ok(!head_items_share_receiver(
        cursor,
        opening + 1,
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
                    // Structural keyword forms shape the control's own output, but they
                    // never open the receiver that a nested payload must resolve first.
                    TokenTag::FROM | TokenTag::IN => !receiver_only,
                    TokenTag::IF
                        if next_meaningful_tag_in(cursor, position + 1, end)
                            == Some(TokenTag::FROM) =>
                    {
                        !receiver_only
                    }
                    TokenTag::STYLE_DIRECTIVE => !receiver_only,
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
    if find_head_structural_keyword(cursor, opening + 1, head_end, |kind| {
        matches!(
            kind,
            HeadStructuralKeyword::SlotDeclaration | HeadStructuralKeyword::PresenceGuard
        ) || !receiver_only && kind == HeadStructuralKeyword::Insert
    })
    .is_some()
    {
        return Ok(true);
    }
    if let Some(body_start) = head.body_start {
        return Ok(body_receiver_evidence(cursor, body_start, close)?.is_some());
    }
    Ok(!head_items_share_receiver(
        cursor,
        opening + 1,
        close,
        strings,
        lookup,
        receiver_only,
    )?)
}

/// Where a receiving body's slot marker becomes available to the receiver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BodyReceiverEvidence {
    /// The receiver's own traversal sees the marker before any later projection.
    Direct,
    /// The marker sits below a nontransparent child head and needs projection.
    Conditional,
}

/// Keep the outermost application boundary until its closer. A direct
/// sibling after that boundary still establishes the receiver immediately.
pub(crate) fn body_receiver_evidence(
    cursor: &AstCursor<'_>,
    mut position: usize,
    close: usize,
) -> Result<Option<BodyReceiverEvidence>, InfrastructureFailure> {
    let mut conditional_closer: Option<usize> = None;
    let mut conditional = false;
    while position < close {
        if conditional_closer.is_some_and(|closer| position >= closer) {
            conditional_closer = None;
        }
        let Some(child_close) = cursor.bracket_closer_position(position) else {
            position += 1;
            continue;
        };
        if find_head_structural_keyword(cursor, position + 1, child_close, |kind| {
            matches!(
                kind,
                HeadStructuralKeyword::SlotDeclaration | HeadStructuralKeyword::PresenceGuard
            )
        })
        .is_some()
        {
            if let Some(closer) = conditional_closer {
                conditional = true;
                position = closer + 1;
                conditional_closer = None;
                continue;
            }
            return Ok(Some(BodyReceiverEvidence::Direct));
        }
        let child = classify_ast_bracket_at(cursor, position);
        let Some(start) = child.body_start else {
            position = child_close + 1;
            continue;
        };
        // Only an empty head or bare control traverses this body without a
        // later projection. A loop's bindings don't exist here yet.
        let direct_head = cursor.after_newlines(position + 1)
            == child
                .control_body
                .map_or(start - 1, |control| control.prefix_end);
        if !direct_head {
            if conditional {
                // Only a direct sibling can strengthen the evidence now.
                position = child_close + 1;
                continue;
            }
            conditional_closer.get_or_insert(child_close);
        }
        position = start;
    }
    Ok(conditional.then_some(BodyReceiverEvidence::Conditional))
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum StructuralInsertOperand {
    Inline {
        opening: usize,
        key: super::super::template::SlotKey,
    },
    Stored,
}

/// Classifies one complete operand without parsing it. The body caller supplies
/// its exact end; a head operand must finish at a normal head delimiter.
pub(crate) fn complete_structural_insert(
    cursor: &AstCursor<'_>,
    start: usize,
    body_end: Option<usize>,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
) -> Result<Option<StructuralInsertOperand>, InfrastructureFailure> {
    use crate::compiler_frontend::ast::field_access::StoredTemplateUse;

    let tag_at = |index| cursor.token_ref_at(index).map(|token| token.tag());
    let mut start = start;
    let mut limit = body_end;
    let mut body_child = false;
    let mut carrier = false;
    loop {
        if body_child {
            while let Some(next) = skip_carrier_layout(cursor, start, strings)? {
                start = next;
            }
        }
        let mut opening = cursor.after_newlines(start);
        let mut groups = 0;
        while tag_at(opening) == Some(TokenTag::OPEN_PARENTHESIS) {
            groups += 1;
            opening = cursor.after_newlines(opening + 1);
        }
        if tag_at(opening) != Some(TokenTag::TEMPLATE_HEAD) {
            // A reference is already typed. Only carry its structure if it
            // fills the same complete operand as an authored insert would.
            if !body_child
                && (carrier || body_end.is_none())
                && let Some((reference, end)) = complete_head_operand(cursor, start)
                && limit.is_none_or(|limit| cursor.after_newlines(end + 1) == limit)
                && lookup.reference_is_insert(cursor, reference, strings)?
            {
                return Ok(Some(StructuralInsertOperand::Stored));
            }
            return Ok(None);
        }
        let Some(close) = cursor.bracket_closer_position(opening) else {
            return Ok(None);
        };
        let (mut after, complete) = cursor.after_transparent_groups(close + 1, groups);
        if !complete {
            return Ok(None);
        }
        if body_child {
            while let Some(next) = skip_carrier_layout(cursor, after, strings)? {
                after = next;
            }
        }
        let complete = match limit {
            Some(end) => after == end || cursor.after_newlines(after) == end,
            None => StoredTemplateUse::head_item_terminator(cursor, after - 1).is_some(),
        };
        if !complete {
            return Ok(None);
        }

        let first = cursor.after_newlines(opening + 1);
        if tag_at(first) == Some(TokenTag::START_TEMPLATE_BODY) {
            // The sole meaningful body child must fill this whole carrier.
            start = first + 1;
            limit = Some(close);
            body_child = true;
            carrier = true;
        } else if let Some(key) = named_insert_head_target(cursor, opening, strings)? {
            return Ok(Some(StructuralInsertOperand::Inline { opening, key }));
        } else if body_child && groups == 0 {
            // Only a body child bracket can group a single expression. An
            // ordinary expression bracket could be a collection literal.
            start = first;
            limit = Some(close);
            body_child = false;
        } else {
            return Ok(None);
        }
    }
}

fn skip_carrier_layout(
    cursor: &AstCursor<'_>,
    index: usize,
    strings: &mut StringTable,
) -> Result<Option<usize>, InfrastructureFailure> {
    use crate::compiler_frontend::utilities::token_scan::{
        TemplateBodyChildForm, template_body_directive_form,
    };
    match cursor.token_ref_at(index).map(|token| token.tag()) {
        Some(TokenTag::NEWLINE) => Ok(Some(index + 1)),
        Some(TokenTag::RAW_STRING_LITERAL | TokenTag::STRING_SLICE_LITERAL) => Ok(cursor
            .token_string_id_at_in(index, strings)?
            .filter(|id| is_layout_text(strings.resolve(*id)))
            .map(|_| index + 1)),
        Some(TokenTag::TEMPLATE_HEAD)
            if cursor
                .token_ref_at(cursor.after_newlines(index + 1))
                .is_some_and(|token| {
                    token.tag() == TokenTag::STYLE_DIRECTIVE
                        && template_body_directive_form(cursor, token, strings)
                            == Some(TemplateBodyChildForm::Note)
                }) =>
        {
            // Consume only the note's token boundary. The ordinary parser
            // still diagnoses malformed or incompatible directives.
            Ok(cursor.bracket_closer_position(index).map(|close| close + 1))
        }
        _ => Ok(None),
    }
}

/// The structural template-head keyword forms that can affect output or receiver shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeadStructuralKeyword {
    SlotDeclaration,
    Insert,
    PresenceGuard,
}

/// Return the first meaningful token tag in `start..end`, skipping authored newlines.
fn next_meaningful_tag_in(cursor: &AstCursor<'_>, start: usize, end: usize) -> Option<TokenTag> {
    let mut position = start;
    while position < end {
        let tag = cursor.token_ref_at(position)?.tag();
        if tag != TokenTag::NEWLINE {
            return Some(tag);
        }
        position += 1;
    }
    None
}

/// Preselect the named argument before parsing head operands, even when `[in ...]` follows one.
/// The structural keyword parser still owns syntax validation for the target.
pub(crate) fn named_insert_head_target(
    cursor: &AstCursor<'_>,
    opening: usize,
    strings: &mut StringTable,
) -> Result<Option<super::super::template::SlotKey>, InfrastructureFailure> {
    let Some(end) = cursor.bracket_closer_position(opening) else {
        return Ok(None);
    };
    let Some(directive) = find_head_structural_keyword(cursor, opening + 1, end, |kind| {
        kind == HeadStructuralKeyword::Insert
    }) else {
        return Ok(None);
    };
    let target = cursor.after_newlines(directive + 1);
    if cursor
        .token_ref_at(target)
        .is_none_or(|token| token.tag() != TokenTag::SYMBOL)
    {
        return Ok(None);
    }
    Ok(cursor
        .token_string_id_at_in(target, strings)?
        .map(super::super::template::SlotKey::named))
}

/// Match a structural keyword form on this bracket's own head, not inside its operands.
fn find_head_structural_keyword(
    cursor: &AstCursor<'_>,
    mut position: usize,
    end: usize,
    matches_kind: impl Fn(HeadStructuralKeyword) -> bool,
) -> Option<usize> {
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
            let keyword = match tag {
                TokenTag::FROM => Some((HeadStructuralKeyword::SlotDeclaration, position + 1)),
                TokenTag::IN => Some((HeadStructuralKeyword::Insert, position + 1)),
                TokenTag::IF => {
                    let mut from_position = position + 1;
                    let mut found = None;
                    while from_position < end {
                        let next_tag = cursor.token_ref_at(from_position).map(|token| token.tag());
                        if next_tag == Some(TokenTag::NEWLINE) {
                            from_position += 1;
                            continue;
                        }
                        if next_tag == Some(TokenTag::FROM) {
                            found = Some(from_position);
                        }
                        break;
                    }
                    found.map(|from_position| {
                        (HeadStructuralKeyword::PresenceGuard, from_position + 1)
                    })
                }
                _ => None,
            };
            if let Some((kind, keyword_end)) = keyword {
                if matches_kind(kind) {
                    return Some(position);
                }
                position = keyword_end;
                continue;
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
    None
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
        CastTargetContext::Target(CastDestination::Concrete { target_type_id, .. })
        | CastTargetContext::TargetNotBuiltin { target_type_id }
        | CastTargetContext::TargetIsGenericParameter { target_type_id } => target_type_id,
        CastTargetContext::Target(CastDestination::PendingOrderedEntry(_))
        | CastTargetContext::None => return false,
    };
    unwrap_option_layers(type_id, environment) == environment.builtins().string
}

fn unwrap_option_layers(mut type_id: TypeId, environment: &TypeEnvironment) -> TypeId {
    while let Some(inner) = environment.option_inner_type(type_id) {
        type_id = inner;
    }
    type_id
}
