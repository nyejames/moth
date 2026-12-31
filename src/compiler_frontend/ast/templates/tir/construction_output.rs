//! Construction-output contract for one TIR template.
//!
//! A declared receiver or early text evidence can settle output before
//! interpolation intake. Otherwise completion joins the authored contributions.
//! Derived templates carry the resolved contract without rescanning source.

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::directive_wait::DirectiveWait;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::parse_expression_input::{
    OrderedLiteralContext, OrderedLiteralReceiver,
};
use crate::compiler_frontend::ast::module_ast::scope_context::{RequiredFact, ScopeContext};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template_head_parser::{
    TemplateHeadLookup, complete_head_operand,
};
use crate::compiler_frontend::ast::templates::template_renderability::validate_text_body_value;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, templates, token_lexical, types_borrows_targets,
};
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, InvalidTemplateStructureReason, TypeMismatchContext,
};
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::folded_template::TemplateOutput;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::style_directives::{StyleDirectiveKind, StyleDirectiveSpec};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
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
    /// The output a slot loop's source composes, from the collection the loop declares.
    ///
    /// `[Char]` is `String`, so its source is the ordinary text slot and the loop visits the
    /// scalars of that text. A value lane holds one member of its element type, `Char` included.
    pub(crate) fn slot_loop_source(self, value_lane: bool) -> Self {
        match self {
            Self::Ordered { element_type, .. }
                if !value_lane && element_type == builtin_type_ids::CHAR =>
            {
                Self::Text
            }
            output => output,
        }
    }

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

    /// How one value of `type_id` is captured and replayed by a value slot.
    pub(in crate::compiler_frontend::ast::templates) fn for_parameter(
        type_id: TypeId,
        environment: &mut TypeEnvironment,
    ) -> Self {
        Self::constructing(type_id, environment).unwrap_or_else(|| Self::Ordered {
            collection_type: environment.intern_collection(type_id, None),
            element_type: type_id,
        })
    }

    /// The construction whose result is exactly `type_id`, when a body can build one.
    fn constructing(type_id: TypeId, environment: &TypeEnvironment) -> Option<Self> {
        let shape = environment.collection_shape(type_id)?;
        if shape.element_type == environment.builtins().char {
            return Some(if shape.fixed_capacity.is_some() {
                Self::FixedText(type_id)
            } else {
                Self::Text
            });
        }
        Some(Self::Ordered {
            collection_type: type_id,
            element_type: shape.element_type,
        })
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

    /// The receiver a whole argument's literal takes: one stored element or a splice.
    pub(crate) fn literal_receiver(
        self,
        named_slot: bool,
        environment: &mut TypeEnvironment,
    ) -> Option<OrderedLiteralReceiver> {
        let (store, splice) = match self {
            Self::Ordered { element_type, .. } => {
                (element_type, self.unbounded(environment).result_type())
            }
            Self::FixedText(_) => {
                let chars = environment.intern_collection(environment.builtins().char, None);
                (chars, chars)
            }
            Self::Text => return None,
        };
        Some(OrderedLiteralReceiver {
            store,
            splice,
            named_slot,
        })
    }

    /// The payload a direct `T?` interpolation contributes when present.
    ///
    /// `None` when the receiver takes the option exactly, or can't take a `T` either. The
    /// ordinary role or text check then decides, including its diagnostic.
    pub(crate) fn present_payload(
        self,
        contributed: TypeId,
        environment: &TypeEnvironment,
    ) -> Option<TypeId> {
        let payload = environment.option_inner_type(contributed)?;
        let accepts = match self {
            Self::Ordered {
                collection_type,
                element_type,
            } => {
                contributed != element_type
                    && (payload == element_type
                        || payload == collection_type
                        || environment.collection_element_type(payload) == Some(element_type))
            }
            Self::Text | Self::FixedText(_) => {
                validate_text_body_value(payload, None, environment).is_ok()
            }
        };
        accepts.then_some(payload)
    }

    pub(crate) fn contribution_role(
        self,
        contributed: TypeId,
        evidence: MemberEvidence,
        position: ContributionPosition,
        environment: &TypeEnvironment,
        context: &ScopeContext,
        span: Option<SourceSpan>,
    ) -> Result<OrderedContributionRole, TemplateError> {
        if evidence == MemberEvidence::Value {
            reject_const_map(contributed, environment, context, span)?;
        }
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
        if let Some(facts) = construction_facts {
            facts.record_role(span, role);
        }
        Ok(role)
    }
}

/// The hidden names a direct interpolation reads through. `$` keeps them out of source.
pub(super) const PRESENT_BINDING: &str = "$present";
pub(super) const ITEM_BINDING: &str = "$item";

/// The reserved capture name of direct interpolations in `scope`. Its conditional body is
/// one read of it, so one name per scope can't collide.
pub(crate) fn interpolation_binding(
    scope: &ScopeContext,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<PathId, DiagnosticDraft> {
    path_fork
        .try_intern_child(scope.scope, string_table.intern(PRESENT_BINDING))
        .ok_or_else(token_lexical::logical_path_capacity)
}

/// Reserved name of the hidden item a value predicate or optional read selects over.
pub(crate) fn slot_item_binding(
    scope: &ScopeContext,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<PathId, DiagnosticDraft> {
    path_fork
        .try_intern_child(scope.scope, string_table.intern(ITEM_BINDING))
        .ok_or_else(token_lexical::logical_path_capacity)
}

/// What stands behind one member of an ordered construction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MemberEvidence {
    /// A value this construction evaluates.
    Value,
    /// A slot read, which stands for a value its application evaluates.
    Read,
}

/// The const interpreter cannot fold maps. Runtime values use ordinary storage.
pub(super) fn reject_const_map(
    contributed: TypeId,
    environment: &TypeEnvironment,
    context: &ScopeContext,
    span: Option<SourceSpan>,
) -> Result<(), TemplateError> {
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
    Ok(())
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
    /// The head composes its items: it opens a body or applies an open wrapper.
    pub(crate) composes: bool,
    pub(crate) has_spread: bool,
    /// The head opens a body with a colon. A colon keeps ordinary
    /// construction-head rules, so a whole-operand insert needs its absence.
    pub(crate) has_body: bool,
}

impl From<&BracketHead> for TemplateHeadForm {
    fn from(head: &BracketHead) -> Self {
        Self {
            composes: head.body_colon.is_some() || head.applies_wrapper,
            has_spread: head.head_spread.is_some(),
            has_body: head.body_colon.is_some(),
        }
    }
}

/// Receiving evidence carried through `parse_template_expression` and `Template::new_*`.
#[derive(Clone)]
pub(crate) struct TemplateReceivingEvidence {
    pub(crate) expected: ExpectedType,
    pub(crate) text_receiver: bool,
    pub(crate) classified_head: Option<TemplateHeadForm>,
    /// The whole colon initializer of an explicitly annotated constant, not a borrowed target.
    pub(crate) annotated_constant_body: bool,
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
            annotated_constant_body: false,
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
) -> Result<Option<ConstructionOutput>, ExpressionParseError> {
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
    ConstructionOutput::constructing(type_id, environment)
}

/// Check the entire receiving body for raw text before parsing its interpolations.
/// Receiver-dependent expression intake needs the answer before it consumes the
/// source. Only controls proven to share the receiver expose their body text here;
/// the bracket scanner supplies boundaries, and the head parser still owns syntax.
pub(crate) fn construction_establishes_text(
    token_stream: &AstCursor<'_>,
    string_table: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
) -> Result<bool, ExpressionParseError> {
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
                        return Ok(scan_head_items(
                            token_stream,
                            token_stream.position() + 1,
                            prefix_end,
                            string_table,
                            lookup,
                            HeadScan::Receiver,
                        )?
                        .opens
                        .is_none());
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
) -> Result<bool, ExpressionParseError> {
    Ok(scan_head_items(
        cursor,
        opening + 1,
        control.prefix_end,
        strings,
        lookup,
        HeadScan::Shaping,
    )?
    .opens
    .is_none())
}

/// A head whose wrapper may be a constant that hasn't been folded yet. Choosing
/// its construction has to wait for that declaration, as a colon application does.
#[must_use]
pub(crate) struct PendingWrapper {
    declaration: PathId,
    site: Option<SourceSpan>,
}

impl PendingWrapper {
    pub(crate) fn into_error(self) -> ExpressionParseError {
        DirectiveWait::for_fact(RequiredFact::Declaration(self.declaration), self.site)
    }
}

/// Decide whether a bodyless head applies an open wrapper: a retained receiver
/// role followed by at least one more item. Every choice between a collection
/// and a template construction reads the fact set here.
pub(crate) fn resolve_wrapper_application(
    head: &mut BracketHead,
    cursor: &AstCursor<'_>,
    opening: usize,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
) -> Result<Option<PendingWrapper>, ExpressionParseError> {
    let (None, Some(argument_start)) = (head.body_colon, head.argument_start) else {
        return Ok(None);
    };
    if let Some(&applies) = cursor.head_applications().borrow().get(&opening) {
        head.applies_wrapper = applies;
        return Ok(None);
    }
    let scan = scan_head_items(
        cursor,
        opening + 1,
        argument_start,
        strings,
        lookup,
        HeadScan::ProvenReceiver,
    )?;
    head.applies_wrapper = scan.opens.is_some();
    let Some((position, declaration)) = scan.pending.filter(|_| !head.applies_wrapper) else {
        cursor
            .head_applications()
            .borrow_mut()
            .insert(opening, head.applies_wrapper);
        return Ok(None);
    };
    let context = lookup.context;
    if context.lookups.is_some() || !context.has_active_declaration_schedule() {
        return Ok(None);
    }
    Ok(Some(PendingWrapper {
        declaration,
        site: cursor.span_at(position),
    }))
}

/// A nested payload with its own open receiver chooses its result before its
/// surrounding slot classifies that result as a store or splice.
pub(crate) fn head_opens_own_receiver(
    cursor: &AstCursor<'_>,
    opening: usize,
    body_colon: usize,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
) -> Result<bool, ExpressionParseError> {
    Ok(scan_head_items(
        cursor,
        opening + 1,
        body_colon,
        strings,
        lookup,
        HeadScan::Receiver,
    )?
    .opens
    .is_some())
}

/// What a head item has to show before it counts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HeadScan {
    /// A receiver or a structural form which keeps body text from the parent.
    Shaping,
    /// A receiver, judging an inline template by its authored slot layout.
    Receiver,
    /// A receiver which makes a bodyless head an application. An inline template
    /// counts only when retained facts show that it stays open.
    ProvenReceiver,
}

#[derive(Clone, Copy, Default)]
struct HeadScanResult {
    /// The first item which counts.
    opens: Option<usize>,
    /// The first item met whose declaration hasn't been folded yet.
    pending: Option<(usize, PathId)>,
}

fn scan_head_items(
    cursor: &AstCursor<'_>,
    mut position: usize,
    end: usize,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
    scan: HeadScan,
) -> Result<HeadScanResult, ExpressionParseError> {
    let mut depth = NestingDepth::default();
    let mut item_start = true;
    let mut result = HeadScanResult::default();
    let shaping = scan == HeadScan::Shaping;
    while position < end {
        let Some(token) = cursor.token_ref_at(position) else {
            break;
        };
        let tag = token.tag();
        if depth.is_top_level() {
            if tag == TokenTag::COMMA {
                item_start = true;
            } else if item_start && tag != TokenTag::NEWLINE {
                let item = match tag {
                    TokenTag::SYMBOL | TokenTag::OPEN_PARENTHESIS | TokenTag::PATH => {
                        scan_grouped_or_reference(cursor, position, strings, lookup, scan)?
                    }
                    TokenTag::TEMPLATE_HEAD => {
                        scan_inline_template(cursor, position, strings, lookup, scan)?
                    }
                    // Structural keyword forms shape the control's own output, but they
                    // never open the receiver that a nested payload must resolve first.
                    TokenTag::FROM | TokenTag::IN | TokenTag::STYLE_DIRECTIVE if shaping => {
                        HeadScanResult::open(position)
                    }
                    TokenTag::IF if shaping => {
                        let next = cursor.after_newlines(position + 1);
                        if next < end
                            && cursor.token_ref_at(next).map(|token| token.tag())
                                == Some(TokenTag::FROM)
                        {
                            HeadScanResult::open(position)
                        } else {
                            HeadScanResult::default()
                        }
                    }
                    _ => HeadScanResult::default(),
                };
                result.pending = result.pending.or(item.pending);
                if item.opens.is_some() {
                    result.opens = item.opens;
                    break;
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
    Ok(result)
}

impl HeadScanResult {
    fn open(position: usize) -> Self {
        Self {
            opens: Some(position),
            pending: None,
        }
    }
}

fn scan_grouped_or_reference(
    cursor: &AstCursor<'_>,
    position: usize,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
    scan: HeadScan,
) -> Result<HeadScanResult, ExpressionParseError> {
    let Some((operand, end)) = complete_head_operand(cursor, position) else {
        return Ok(HeadScanResult::default());
    };
    let operand_start = *operand.start();
    if cursor
        .token_ref_at(operand_start)
        .is_some_and(|token| token.tag() == TokenTag::TEMPLATE_HEAD)
    {
        return scan_inline_template(cursor, operand_start, strings, lookup, scan);
    }
    let (blocks, pending) = lookup.head_reference_blocks_body_text(
        cursor,
        position..=end,
        operand,
        strings,
        scan != HeadScan::Shaping,
    )?;
    Ok(HeadScanResult {
        opens: blocks.then_some(position),
        pending: pending.map(|declaration| (position, declaration)),
    })
}

/// A completed inline value is ordinary unless its authored slot layout still
/// exposes a receiver, including slots in its nested body children.
fn scan_inline_template(
    cursor: &AstCursor<'_>,
    opening: usize,
    strings: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
    scan: HeadScan,
) -> Result<HeadScanResult, ExpressionParseError> {
    let closed = HeadScanResult::default();
    let mut head = classify_ast_bracket_at(cursor, opening);
    let Some(close) = head.closing_position else {
        return Ok(closed);
    };
    if scan == HeadScan::ProvenReceiver {
        // Only a body can declare a slot which outlives the inline value, and
        // that slot stays open only if every head receiver keeps its argument.
        let Some(body_start) = head.body_start else {
            return Ok(closed);
        };
        if body_receiver_evidence(cursor, body_start, close)? != Some(BodyReceiverEvidence::Direct)
        {
            return Ok(closed);
        }
        let own = scan_head_items(
            cursor,
            opening + 1,
            body_start,
            strings,
            lookup,
            HeadScan::Receiver,
        )?;
        let open = match own.opens {
            Some(receiver) => lookup.receiver_keeps_every_argument(cursor, receiver),
            None => own.pending.is_none(),
        };
        return Ok(HeadScanResult {
            opens: open.then_some(opening),
            pending: own.pending,
        });
    }
    // This is only evidence. The child's own parse waits for a pending wrapper.
    let _pending = resolve_wrapper_application(&mut head, cursor, opening, strings, lookup)?;
    if !head.uses_template_construction() {
        return Ok(closed);
    }
    let shaping = scan == HeadScan::Shaping;
    let head_end = head.body_start.unwrap_or(close);
    if find_head_structural_keyword(cursor, opening + 1, head_end, |tag| {
        tag == TokenTag::FROM || shaping && tag == TokenTag::IN
    })
    .is_some()
    {
        return Ok(HeadScanResult::open(opening));
    }
    if let Some(body_start) = head.body_start {
        let open = body_receiver_evidence(cursor, body_start, close)?.is_some();
        return Ok(if open {
            HeadScanResult::open(opening)
        } else {
            closed
        });
    }
    // An application settles its receiver, as its empty-body colon form does.
    if head.applies_wrapper {
        return Ok(closed);
    }
    let own = scan_head_items(cursor, opening + 1, close, strings, lookup, scan)?;
    Ok(HeadScanResult {
        opens: own.opens.map(|_| opening),
        pending: own.pending,
    })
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
        if find_head_structural_keyword(cursor, position + 1, child_close, |tag| {
            tag == TokenTag::FROM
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
) -> Result<Option<StructuralInsertOperand>, ExpressionParseError> {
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
    match cursor.token_ref_at(index).map(|token| token.tag()) {
        Some(TokenTag::NEWLINE) => Ok(Some(index + 1)),
        Some(TokenTag::RAW_STRING_LITERAL | TokenTag::STRING_SLICE_LITERAL) => Ok(cursor
            .token_string_id_at_in(index, strings)?
            .filter(|id| is_layout_text(strings.resolve(*id)))
            .map(|_| index + 1)),
        _ => Ok(None),
    }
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
    let Some(directive) =
        find_head_structural_keyword(cursor, opening + 1, end, |tag| tag == TokenTag::IN)
    else {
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

/// Search only this bracket's head. Reads, guards and slot loops all expose
/// `from` at this depth. The parser distinguishes their grammar.
fn find_head_structural_keyword(
    cursor: &AstCursor<'_>,
    mut position: usize,
    end: usize,
    matches_tag: impl Fn(TokenTag) -> bool,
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
            if matches_tag(tag) {
                return Some(position);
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
    !matches!(spec.kind, StyleDirectiveKind::SourceModifier { .. })
}

fn is_string_cast_target(cast_target: CastTargetContext, environment: &TypeEnvironment) -> bool {
    let type_id = match cast_target {
        CastTargetContext::Target(CastDestination::Concrete { target_type_id, .. })
        | CastTargetContext::TargetNotBuiltin { target_type_id }
        | CastTargetContext::TargetIsGenericParameter { target_type_id } => target_type_id,
        CastTargetContext::Target(
            CastDestination::PendingOrderedEntry(_) | CastDestination::PendingArgument,
        )
        | CastTargetContext::None => return false,
    };
    unwrap_option_layers(type_id, environment) == environment.builtins().string
}

pub(crate) fn unwrap_option_layers(mut type_id: TypeId, environment: &TypeEnvironment) -> TypeId {
    while let Some(inner) = environment.option_inner_type(type_id) {
        type_id = inner;
    }
    type_id
}
