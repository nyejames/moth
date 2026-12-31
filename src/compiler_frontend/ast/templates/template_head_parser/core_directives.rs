//! Core directive parsing and guardrails.
//!
//! WHAT:
//! - Handles compiler-owned core directives in template heads.
//! - Parses the shared structural slot keys used by `[from ...]`, `[in ...]`,
//!   `[if from ...]` and `[loop from ...]`.
//!
//! WHY:
//! - Core directives encode language semantics and structural helpers, so their
//!   control flow belongs in one dedicated module.

use super::control_flow_suffix::inline_token_range_span;
use super::directive_args::{declaration_operand, reject_directive_operand};
use super::head_parser::{
    parse_bounded_operand_expression_with_resources,
    parse_directive_operand_expression_with_resources,
};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::const_execution::{
    ConstBodyPreparationError, ConstBodyReferenceScope, ConstExecutionServices,
    execute_const_value_block, prepare_const_value_block,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::eval_expression::ExpressionTypingError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::expressions::parse_expression_input::ExpressionParseResources;
use crate::compiler_frontend::ast::generic_bounds::BoundLookup;
use crate::compiler_frontend::ast::numeric_construction::DeferredExpressionServices;
use crate::compiler_frontend::ast::statements::loop_headers::validate_collection_step;
use crate::compiler_frontend::ast::statements::match_patterns::{
    OptionCaptureBinding, parse_option_capture_binding,
};
use crate::compiler_frontend::ast::statements::value_production::types::ValueBlock;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::styles::raw::configure_raw_style;
use crate::compiler_frontend::ast::templates::template::{
    BodyWhitespacePolicy, SlotDeclaration, SlotKey, SlotParameter,
};
use crate::compiler_frontend::ast::templates::template_build_state::TemplateBuildState;
use crate::compiler_frontend::ast::templates::template_control_flow::inline_source_consts_for_const_required_expression;
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionOutput, collection_receiver_output,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::type_resolution::{
    TypeResolutionContext, TypeResolutionContextInputs, resolve_parsed_type_annotation,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, templates,
};
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, CompilerStage, InvalidTemplateDirectiveReason,
    InvalidTemplateStructureReason,
};
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::declaration_syntax::type_syntax::{
    TypeAnnotationContext, TypeLineBreaks, parse_type_annotation_cursor, token_can_start_type_atom,
};
use crate::compiler_frontend::headers::HeaderParseFailure;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{
    FrozenStringTable, StringId, StringTable,
};
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use crate::compiler_frontend::tokenizer::tokens::{SourceTokens, TokenIndex, TokenRange, TokenTag};
use crate::compiler_frontend::type_coercion::contextual::coerce_expression_to_declared_type;
use crate::compiler_frontend::type_coercion::parse_context::{
    CastTargetContext, ExpectedType, cast_target_context_for_type_id, parse_expectation_for_type_id,
};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::grammar::{NumericLiteralKind, NumericLiteralSign};
use rustc_hash::FxHashMap;
use std::num::NonZeroI64;
use std::sync::Arc;

/// Typed result for the connected core-directive family.
type CoreDirectiveResult<T> = Result<T, TemplateError>;

/// Parses a slot key, its optional value type and its optional compile-time default.
///
/// A type makes the key take exactly one value. The type also types the default, so it
/// never waits for the surrounding construction to choose a receiver.
///
/// The caller leaves the cursor on the `from` keyword token. A successful return
/// leaves it after the declaration so the head parser continues with the
/// separator or body boundary.
#[allow(
    clippy::too_many_arguments,
    reason = "slot defaults reuse the head expression parser and keep its separate owners as explicit borrows"
)]
pub(crate) fn parse_slot_declaration(
    directive_name: StringId,
    token_stream: &mut AstCursor<'_>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    receiving: (Option<ConstructionOutput>, Option<usize>),
) -> CoreDirectiveResult<(SlotDeclaration, Option<RetainedTemplateOperand>)> {
    let keyword = token_stream.current().expect("from directive");
    advance_past_slot_keyword(directive_name, token_stream)?;

    let key = parse_slot_key(
        directive_name,
        token_stream,
        string_table,
        SlotKeyForm::Declaration,
    )?;

    let parameter = parse_slot_parameter(
        directive_name,
        &key,
        token_stream,
        context,
        type_interner,
        const_values,
        string_table,
        path_fork,
    )?;

    let mut retained = None;
    token_stream.skip_newlines();
    let default = if token_stream.current_tag() == TokenTag::ASSIGN {
        token_stream.advance();
        token_stream.skip_newlines();
        if parameter.is_none()
            && let (None, Some(close)) = receiving
            && token_stream.position() < close
        {
            retained = Some(RetainedTemplateOperand::capture(
                token_stream,
                close,
                context,
            )?);
            token_stream.set_position(close)?;
            None
        } else {
            parse_slot_default(
                directive_name,
                parameter
                    .map(SlotDefaultReceiver::Parameter)
                    .or(receiving.0.map(SlotDefaultReceiver::Construction)),
                token_stream,
                DeferredExpressionServices {
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                },
            )?
        }
    } else {
        None
    };

    token_stream.skip_newlines();
    reject_slot_body(token_stream)?;

    let mut declaration = SlotDeclaration::new(key, default);
    declaration.parameter = parameter;
    if parameter.is_none() && default.is_some() {
        declaration.collecting_fallback = receiving.0;
    }
    if let Some(parameter) = &mut declaration.parameter {
        if default.is_none() {
            declaration.default = imply_absent_default(parameter, type_interner, const_values)?;
        } else if let Some((constant, ordinal)) = context
            .arena
            .borrow_mut()
            .default_site(token_stream.source_tokens(), keyword.index())?
            && let Some(owner) = context.const_site_owner(
                keyword.source_span(),
                Some(constant),
                path_fork,
                string_table,
            )?
        {
            let origin =
                crate::compiler_frontend::semantic_identity::ConstSiteOrigin { owner, ordinal };
            parameter.default_author = Some(
                context
                    .template_ir_store
                    .borrow_mut()
                    .intern_default_author(origin.into()),
            );
        }
    }
    Ok((declaration, retained))
}

/// The contract of one value key of `type_id`.
pub(in crate::compiler_frontend::ast::templates) fn value_slot_parameter(
    type_id: TypeId,
    type_interner: &mut AstTypeInterner<'_>,
) -> SlotParameter {
    let environment = type_interner.environment_mut_for_derived_types();
    SlotParameter {
        type_id,
        lane: ConstructionOutput::for_parameter(type_id, environment),
        body: collection_receiver_output(ExpectedType::Known(type_id), environment),
        implied_default: false,
        default_author: None,
        implied_type: false,
    }
}

/// The `none` an optional value without an authored default falls back to.
pub(super) fn imply_absent_default(
    parameter: &mut SlotParameter,
    type_interner: &AstTypeInterner<'_>,
    const_values: &mut ConstValueStore,
) -> CoreDirectiveResult<Option<ConstValueId>> {
    if !type_interner.environment().is_option(parameter.type_id) {
        return Ok(None);
    }
    let absent =
        const_values.insert_resolved(parameter.type_id, ConstValuePayload::OptionNone, None)?;
    parameter.implied_default = true;
    Ok(Some(parameter_default(
        parameter.lane,
        absent,
        const_values,
    )?))
}

/// Parses the type which makes a declaration take one value.
///
/// A default key has no name for the type to follow, so `[from, T]` marks it with a comma.
#[allow(
    clippy::too_many_arguments,
    reason = "slot annotations use the same complete bound lookup as other type annotations"
)]
fn parse_slot_parameter(
    directive_name: StringId,
    key: &SlotKey,
    token_stream: &mut AstCursor<'_>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    const_values: &ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> CoreDirectiveResult<Option<SlotParameter>> {
    token_stream.skip_newlines();
    let separator = token_stream.current_span();
    if *key == SlotKey::Default {
        if token_stream.current_tag() != TokenTag::COMMA {
            return Ok(None);
        }
        token_stream.advance();
        token_stream.skip_newlines();
        if !token_can_start_type_atom(token_stream.current_tag()) {
            return Err(templates::invalid_template_directive(
                Some(directive_name),
                InvalidTemplateDirectiveReason::MissingSlotType,
                Some(separator),
            )
            .into());
        }
    } else if !token_can_start_type_atom(token_stream.current_tag()) {
        // The caller reports whatever follows the key as an extra head item.
        return Ok(None);
    }
    let end = token_stream.length();
    let (type_id, _) = parse_slot_type(
        token_stream,
        end,
        context,
        type_interner,
        const_values,
        string_table,
        path_fork,
    )?;
    Ok(Some(value_slot_parameter(type_id, type_interner)))
}

/// Parses and resolves the type written in a slot declaration or slot-loop source.
///
/// WHAT: leaves the cursor after the type's last token, before any following newlines.
///       `end` bounds the head the type belongs to.
/// WHY: `[from key T]` and `[loop from key [T] |item|:...]` name their receiving type with
///      the same syntax and visibility rules.
pub(super) fn parse_slot_type(
    token_stream: &mut AstCursor<'_>,
    end: usize,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    const_values: &ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> CoreDirectiveResult<(TypeId, Option<SourceSpan>)> {
    let start = token_stream.position();
    let authored_span = token_stream.current_span();
    let mut declaration = token_stream.declaration_cursor();
    let parsed_type = parse_type_annotation_cursor(
        &mut declaration,
        TypeAnnotationContext::SignatureParameter,
        string_table,
        TypeLineBreaks::Whitespace,
    )
    .map_err(|failure| match failure {
        HeaderParseFailure::Diagnostic(diagnostic) => TemplateError::Diagnostic(diagnostic),
        HeaderParseFailure::Infrastructure(error) => TemplateError::from(error),
    })?;
    let mut type_end = declaration.position().min(end);
    while type_end > start + 1
        && token_stream
            .token_ref_at(type_end - 1)
            .is_some_and(|token| token.tag() == TokenTag::NEWLINE)
    {
        type_end -= 1;
    }
    let type_span =
        inline_token_range_span(token_stream, start, type_end - 1).or(Some(authored_span));
    let mut type_resolution_context =
        TypeResolutionContext::from_inputs(TypeResolutionContextInputs {
            declaration_table: &context.top_level_declarations,
            visible_declaration_ids: context.visible_declaration_ids.as_ref(),
            visible_external_symbols: context
                .file_visibility
                .as_ref()
                .map(|fv| &fv.visible_external_symbols),
            visible_source_bindings: context
                .file_visibility
                .as_ref()
                .map(|fv| &fv.visible_source_names),
            visible_type_aliases: context
                .file_visibility
                .as_ref()
                .map(|fv| &fv.visible_type_alias_names),
            resolved_type_aliases: context.resolved_type_aliases.as_deref(),
            generic_declarations_by_path: context.generic_declarations_by_path.as_deref(),
            type_environment: type_interner.environment_mut_for_derived_types(),
            const_values,
            visible_namespace_records: context
                .file_visibility
                .as_ref()
                .map(|fv| &fv.visible_namespace_records),
            trait_environment: Some(context.trait_environment()),
            trait_evidence_environment: Some(BoundLookup::in_scope(context, path_fork)),
            visible_trait_names: context
                .file_visibility
                .as_ref()
                .map(|fv| &fv.visible_trait_names),
        })
        .with_active_generic_type_context(context.active_generic_type_context());
    let resolved = resolve_parsed_type_annotation(
        &parsed_type,
        type_span,
        &mut type_resolution_context,
        string_table,
        Some(context),
    )?;
    let Some(type_id) = resolved.type_id else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "a slot type annotation resolved without a TypeId",
        )
        .into());
    };
    token_stream.set_position(type_end)?;
    Ok((type_id, type_span))
}

/// Which structural keyword owns one slot-key position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlotKeyForm {
    Declaration,
    Insert,
    Guard,
    Loop,
}

impl SlotKeyForm {
    fn piped_reason(self) -> InvalidTemplateDirectiveReason {
        match self {
            Self::Declaration => InvalidTemplateDirectiveReason::PipedSlotKey,
            Self::Insert => InvalidTemplateDirectiveReason::PipedInsertKey,
            Self::Guard => InvalidTemplateDirectiveReason::PipedGuardKey,
            Self::Loop => InvalidTemplateDirectiveReason::PipedLoopSlotKey,
        }
    }

    /// The malformed-target reason, so each keyword names its own accepted target forms.
    fn invalid_target_reason(self) -> InvalidTemplateDirectiveReason {
        match self {
            Self::Guard => InvalidTemplateDirectiveReason::InvalidSuppliedTarget,
            Self::Insert => InvalidTemplateDirectiveReason::InvalidInsertTarget,
            Self::Declaration | Self::Loop => InvalidTemplateDirectiveReason::InvalidSlotTarget,
        }
    }
}

/// The authored `[if from ...]` head: a routed presence test or a value predicate.
pub(super) enum GuardDeclaration {
    Presence(SlotKey),
    Predicate(Box<PredicateSyntax>),
}

/// The parts of `[if from KEY TYPE? is TEST]` before the key's value contract is known.
pub(super) struct PredicateSyntax {
    pub(super) key: SlotKey,
    pub(super) declared_type: Option<TypeId>,
    pub(super) test: PredicateTestSyntax,
    pub(super) test_span: Option<SourceSpan>,
}

pub(super) enum PredicateTestSyntax {
    Boolean(bool),
    Absent,
    Present(OptionCaptureBinding),
}

/// Parses `[if from ...]`'s optional slot target, inline type and value test.
///
/// The caller leaves the cursor on the `from` keyword token after consuming `if`.
/// A successful return leaves it on a head boundary the head parser owns: the `:`
/// body marker, a comma before another head item, the closing `]`, end of file, or
/// a control-flow suffix. A guard never opens a body here and accepts no default.
pub(super) fn parse_presence_guard_declaration(
    directive_name: StringId,
    token_stream: &mut AstCursor<'_>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    const_values: &ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> CoreDirectiveResult<GuardDeclaration> {
    advance_past_slot_keyword(directive_name, token_stream)?;

    let key = parse_slot_key(
        directive_name,
        token_stream,
        string_table,
        SlotKeyForm::Guard,
    )?;

    token_stream.skip_newlines();
    let type_span = token_stream.current_span();
    // A comma before a type marks the default key, as in a declaration.
    let declared_type = parse_slot_parameter(
        directive_name,
        &key,
        token_stream,
        context,
        type_interner,
        const_values,
        string_table,
        path_fork,
    )?
    .map(|parameter| parameter.type_id);
    token_stream.skip_newlines();

    if token_stream.current_tag() != TokenTag::IS {
        if declared_type.is_some() {
            return Err(templates::invalid_template_directive(
                Some(directive_name),
                InvalidTemplateDirectiveReason::PredicateTypeWithoutTest,
                Some(type_span),
            )
            .into());
        }
        reject_guard_suffix(directive_name, token_stream)?;
        return Ok(GuardDeclaration::Presence(key));
    }

    token_stream.advance();
    token_stream.skip_newlines();
    let test_span = Some(token_stream.current_span());
    let test = match token_stream.current_tag() {
        TokenTag::BOOL_LITERAL => {
            let value = token_stream
                .current()
                .and_then(|token| token.bool_value())
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "boolean literal token had no payload",
                    )
                })?;
            token_stream.advance();
            PredicateTestSyntax::Boolean(value)
        }
        TokenTag::NONE_LITERAL => {
            token_stream.advance();
            PredicateTestSyntax::Absent
        }
        TokenTag::TYPE_PARAMETER_BRACKET => {
            let binding = parse_option_capture_binding(token_stream, string_table)?;
            if binding.mutable {
                return Err(templates::invalid_template_directive(
                    Some(directive_name),
                    InvalidTemplateDirectiveReason::MutablePredicateCapture,
                    binding.binding_span,
                )
                .into());
            }
            PredicateTestSyntax::Present(binding)
        }
        TokenTag::MUTABLE => {
            return Err(templates::invalid_template_directive(
                Some(directive_name),
                InvalidTemplateDirectiveReason::MutablePredicateCapture,
                test_span,
            )
            .into());
        }
        _ => {
            return Err(templates::invalid_template_directive(
                Some(directive_name),
                InvalidTemplateDirectiveReason::InvalidPredicateTest,
                test_span,
            )
            .into());
        }
    };

    token_stream.skip_newlines();
    match token_stream.current_tag() {
        TokenTag::START_TEMPLATE_BODY
        | TokenTag::COMMA
        | TokenTag::TEMPLATE_CLOSE
        | TokenTag::EOF => {}
        TokenTag::ASSIGN => {
            return Err(templates::invalid_template_directive(
                Some(directive_name),
                InvalidTemplateDirectiveReason::InvalidSuppliedDefault,
                Some(token_stream.current_span()),
            )
            .into());
        }
        _ => {
            return Err(templates::invalid_template_directive(
                Some(directive_name),
                InvalidTemplateDirectiveReason::InvalidPredicateTest,
                Some(token_stream.current_span()),
            )
            .into());
        }
    }

    Ok(GuardDeclaration::Predicate(Box::new(PredicateSyntax {
        key,
        declared_type,
        test,
        test_span,
    })))
}

/// Accept only what may follow a bare presence guard.
fn reject_guard_suffix(
    directive_name: StringId,
    token_stream: &AstCursor<'_>,
) -> CoreDirectiveResult<()> {
    match token_stream.current_tag() {
        // The head parser owns these boundaries. A missing body is reported when the
        // head closes without reaching `:`, and a control-flow suffix keeps its own
        // head-conflict diagnostic.
        TokenTag::START_TEMPLATE_BODY
        | TokenTag::COMMA
        | TokenTag::TEMPLATE_CLOSE
        | TokenTag::IF
        | TokenTag::LOOP
        | TokenTag::EOF => Ok(()),

        TokenTag::ASSIGN => Err(templates::invalid_template_directive(
            Some(directive_name),
            InvalidTemplateDirectiveReason::InvalidSuppliedDefault,
            Some(token_stream.current_span()),
        )
        .into()),

        _ => Err(templates::invalid_template_directive(
            Some(directive_name),
            InvalidTemplateDirectiveReason::UnexpectedArguments,
            Some(token_stream.current_span()),
        )
        .into()),
    }
}

/// Reports whether a pipe group after `loop from` names the loop's item bindings.
///
/// WHAT: finds the closing pipe, skips following newlines and checks whether a `[` type
///       follows the group.
/// WHY: `[loop from |row|:...]` uses pipes for its item bindings and is missing the
///      collection type; only a following type makes the pipe group a piped slot key.
fn loop_bindings_pipe_group(token_stream: &AstCursor<'_>) -> bool {
    let mut closing = token_stream.position() + 1;
    let end = token_stream.length();
    while closing < end
        && token_stream.token_ref_at(closing).map(|token| token.tag())
            != Some(TokenTag::TYPE_PARAMETER_BRACKET)
    {
        closing += 1;
    }
    if closing >= end {
        return false;
    }
    let mut after = closing + 1;
    while after < end
        && token_stream.token_ref_at(after).map(|token| token.tag()) == Some(TokenTag::NEWLINE)
    {
        after += 1;
    }
    token_stream.token_ref_at(after).map(|token| token.tag()) != Some(TokenTag::TEMPLATE_HEAD)
}

/// Parses one slot key shared by `[from]`, `[in]`, `[if from]` and `[loop from]`.
///
/// The caller leaves the cursor on the first token after the structural keyword,
/// with structural newlines already skipped. A successful return leaves the cursor
/// after the key, or on the key boundary when the form allows a default target.
pub(crate) fn parse_slot_key(
    directive_name: StringId,
    token_stream: &mut AstCursor<'_>,
    string_table: &mut StringTable,
    form: SlotKeyForm,
) -> CoreDirectiveResult<SlotKey> {
    // `[in]` always names its destination: it takes neither a position nor a default target.
    let insert = form == SlotKeyForm::Insert;
    match token_stream.current_tag() {
        TokenTag::SYMBOL => {
            let name = token_stream
                .current_string_id_in(string_table)?
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "slot name token had no string payload",
                    )
                })?;
            token_stream.advance();
            Ok(SlotKey::Named(name))
        }

        TokenTag::NUMERIC_LITERAL if !insert => {
            let position = positive_slot_position(
                directive_name,
                token_stream,
                string_table,
                form.invalid_target_reason(),
            )?;
            token_stream.advance();
            Ok(SlotKey::Positional(position))
        }

        TokenTag::TYPE_PARAMETER_BRACKET
            if form == SlotKeyForm::Loop && loop_bindings_pipe_group(token_stream) =>
        {
            Ok(SlotKey::Default)
        }

        TokenTag::TYPE_PARAMETER_BRACKET => Err(templates::invalid_template_directive(
            Some(directive_name),
            form.piped_reason(),
            Some(token_stream.current_span()),
        )
        .into()),

        tag if insert && slot_declaration_ends_at(tag) => {
            Err(templates::invalid_template_directive(
                Some(directive_name),
                InvalidTemplateDirectiveReason::MissingArgument,
                Some(token_stream.current_span()),
            )
            .into())
        }

        TokenTag::ASSIGN
        | TokenTag::TEMPLATE_CLOSE
        | TokenTag::START_TEMPLATE_BODY
        | TokenTag::COMMA
        | TokenTag::EOF
            if !insert =>
        {
            Ok(SlotKey::Default)
        }

        TokenTag::IS if form == SlotKeyForm::Guard => Ok(SlotKey::Default),

        TokenTag::TEMPLATE_HEAD if form == SlotKeyForm::Loop => Ok(SlotKey::Default),

        _ => Err(templates::invalid_template_directive(
            Some(directive_name),
            form.invalid_target_reason(),
            Some(token_stream.current_span()),
        )
        .into()),
    }
}

/// Parses the required symbol target of `[in name]`.
///
/// `[in]` never accepts a default or a positional target. A successful return
/// leaves the cursor after the name and trailing newlines.
pub(crate) fn parse_in_target(
    directive_name: StringId,
    token_stream: &mut AstCursor<'_>,
    string_table: &mut StringTable,
) -> CoreDirectiveResult<StringId> {
    advance_past_slot_keyword(directive_name, token_stream)?;
    let key = parse_slot_key(
        directive_name,
        token_stream,
        string_table,
        SlotKeyForm::Insert,
    )?;
    let SlotKey::Named(name) = key else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "insert slot key parser did not return a named target",
        )
        .into());
    };
    token_stream.skip_newlines();
    Ok(name)
}

/// Advances past the directive keyword, rejecting the removed parenthesized forms.
fn advance_past_slot_keyword(
    directive_name: StringId,
    token_stream: &mut AstCursor<'_>,
) -> CoreDirectiveResult<()> {
    token_stream.advance();
    token_stream.skip_newlines();

    if token_stream.current_tag() == TokenTag::OPEN_PARENTHESIS {
        return Err(templates::invalid_template_directive(
            Some(directive_name),
            InvalidTemplateDirectiveReason::UnexpectedArguments,
            Some(token_stream.current_span()),
        )
        .into());
    }

    Ok(())
}

/// An operand cannot select its own receiver. Retain the canonical syntax
/// and lexical scope until the receiving construction has settled.
pub(crate) struct RetainedTemplateOperand {
    owner: Arc<SourceTokens>,
    donor_strings: Option<Arc<FrozenStringTable>>,
    range: TokenRange,
    scope: ScopeContext<(), ()>,
}

impl std::fmt::Debug for RetainedTemplateOperand {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RetainedTemplateOperand")
            .field("range", &self.range)
            .finish_non_exhaustive()
    }
}

impl RetainedTemplateOperand {
    pub(in crate::compiler_frontend::ast::templates) fn capture(
        cursor: &AstCursor<'_>,
        close: usize,
        scope: &ScopeContext,
    ) -> CoreDirectiveResult<Self> {
        let missing_bounds = || {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "A retained template operand lost its authored token bounds.",
            )
        };
        let start = cursor
            .token_ref_at(cursor.position())
            .ok_or_else(missing_bounds)?
            .index();
        let close = cursor
            .token_ref_at(close)
            .ok_or_else(missing_bounds)?
            .index();
        let end = TokenIndex::try_from_index(close.index() + 1).ok_or_else(missing_bounds)?;
        let owner = cursor.canonical_owner().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "A retained template operand has no canonical token owner.",
            )
        })?;
        let range = owner.range(start, end).map_err(|error| {
            InfrastructureFailure::malformed_token_projection("retained template operand", error)
        })?;
        Ok(Self {
            owner: Arc::clone(owner),
            donor_strings: cursor.payload_strings().map(Arc::clone),
            range,
            scope: scope.retain_directive_scope(),
        })
    }

    pub(in crate::compiler_frontend::ast::templates) fn resume(
        &self,
        context: &ScopeContext,
    ) -> CoreDirectiveResult<(AstCursor<'_>, ScopeContext)> {
        let mut cursor = AstCursor::from_source_tokens(&self.owner, self.range)?;
        if let Some(strings) = &self.donor_strings {
            cursor = cursor.with_payload_strings(strings);
        }
        Ok((cursor, self.scope.resume_directive(context)))
    }

    pub(in crate::compiler_frontend::ast::templates) fn complete_slot_default(
        &self,
        output: Option<ConstructionOutput>,
        services: &mut DeferredExpressionServices<'_, '_>,
    ) -> CoreDirectiveResult<Option<ConstValueId>> {
        let (mut cursor, scope) = self.resume(services.context)?;
        let directive = services.string_table.intern("from");
        let value = parse_slot_default(
            directive,
            output.map(SlotDefaultReceiver::Construction),
            &mut cursor,
            DeferredExpressionServices {
                context: &scope,
                type_interner: services.type_interner,
                expression_builder: services.expression_builder,
                const_values: services.const_values,
                string_table: services.string_table,
                path_fork: services.path_fork,
            },
        )?;
        cursor.skip_newlines();
        reject_slot_body(&cursor)?;
        Ok(value)
    }
}

/// The contract one slot default has to satisfy.
#[derive(Clone, Copy)]
enum SlotDefaultReceiver {
    /// A collecting slot falls back to a value of its surrounding construction.
    Construction(ConstructionOutput),
    Parameter(SlotParameter),
}

impl SlotDefaultReceiver {
    fn type_id(self) -> TypeId {
        match self {
            Self::Construction(output) => output.result_type(),
            Self::Parameter(parameter) => parameter.type_id,
        }
    }
}

/// Stores a parameter's default in its lane under an ID of its own.
///
/// WHY: a scalar needs a one-member lane. Even an already lane-shaped value
///      keeps the declaration's own provenance and site, separate from other uses.
fn parameter_default(
    lane: ConstructionOutput,
    value: ConstValueId,
    const_values: &mut ConstValueStore,
) -> CoreDirectiveResult<ConstValueId> {
    let missing = || {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "a completed slot default has no stored value",
        )
    };
    let mut metadata = const_values.metadata(value).ok_or_else(missing)?.clone();
    let payload = if metadata.type_id == lane.result_type() {
        ConstValuePayload::Coerced(value)
    } else {
        ConstValuePayload::Collection(vec![value])
    };
    metadata.type_id = lane.result_type();
    metadata.value_kind = ConstValueKind::Composite;
    Ok(const_values.insert_value(metadata, payload)?)
}

/// Parses one completed compile-time value of the receiving type.
fn parse_slot_default(
    directive_name: StringId,
    receiver: Option<SlotDefaultReceiver>,
    token_stream: &mut AstCursor<'_>,
    services: DeferredExpressionServices<'_, '_>,
) -> CoreDirectiveResult<Option<ConstValueId>> {
    let DeferredExpressionServices {
        context: scope_context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = services;
    let (mut expected_type, mut cast_target_context) =
        receiver.map_or((ExpectedType::Infer, CastTargetContext::None), |receiver| {
            let slot_type = receiver.type_id();
            (
                parse_expectation_for_type_id(slot_type, type_interner.environment()),
                cast_target_context_for_type_id(
                    slot_type,
                    type_interner.environment(),
                    string_table,
                    path_fork,
                ),
            )
        });
    let invalid_default_reason =
        if receiver.is_some_and(|receiver| receiver.type_id() != builtin_type_ids::STRING) {
            InvalidTemplateDirectiveReason::InvalidTypedSlotDefault
        } else {
            InvalidTemplateDirectiveReason::InvalidSlotDefault
        };
    let value_mode = &ValueMode::ImmutableOwned;
    if slot_declaration_ends_at(token_stream.current_tag()) {
        return Err(templates::invalid_template_directive(
            Some(directive_name),
            InvalidTemplateDirectiveReason::MissingArgument,
            Some(token_stream.current_span()),
        )
        .into());
    }

    let fallback_span = token_stream.current_span();
    let operand = match declaration_operand(
        directive_name,
        ExpressionParseResources {
            token_stream,
            scope_context,
            type_interner,
            expression_builder,
            const_values,
            expected_type: &mut expected_type,
            cast_target_context: &mut cast_target_context,
            value_mode,
            string_table,
            path_fork,
        },
        parse_directive_operand_expression_with_resources,
    ) {
        Ok(operand) => operand,
        Err(ExpressionParseError::NumericDeferral(deferral)) => {
            return Err(templates::invalid_template_directive(
                Some(directive_name),
                invalid_default_reason,
                Some(deferral.span.unwrap_or(fallback_span)),
            )
            .into());
        }
        Err(error) => return Err(error.into()),
    };
    let Some(receiver) = receiver else {
        return Ok(None);
    };
    let slot_type = receiver.type_id();
    let operand = if matches!(receiver, SlotDefaultReceiver::Parameter(_)) {
        coerce_expression_to_declared_type(
            operand,
            slot_type,
            type_interner.environment(),
            expression_builder,
        )
        .map_err(ExpressionParseError::from)?
    } else {
        operand
    };
    let expression = expression_builder.view_owned(operand)?;
    let span = expression.span().or(Some(fallback_span));
    let invalid_default = || {
        templates::invalid_template_directive(Some(directive_name), invalid_default_reason, span)
    };
    if expression.value_type_id()? != slot_type {
        return Err(invalid_default().into());
    }
    let root = expression.id();
    let completed = if matches!(
        expression.operation(),
        ExpressionOperationView::ValueBlock(ValueBlock::Catch(_))
    ) {
        let prepared = prepare_const_value_block(
            root,
            slot_type,
            expression_builder,
            ConstBodyReferenceScope {
                scope: scope_context,
                path_fork,
                constants: const_values,
            },
        )
        .map_err(|error| -> ExpressionParseError {
            match error {
                ConstBodyPreparationError::Unsupported(rejection) => {
                    choices_control_flow::compile_time_evaluation_error(
                        CompileTimeEvaluationErrorReason::ConstantInitializerNotFoldable,
                        None,
                        rejection.span.or(span),
                    )
                    .into()
                }
                ConstBodyPreparationError::Diagnostic(diagnostic) => diagnostic.into(),
                ConstBodyPreparationError::Infrastructure(error) => error.into(),
            }
        })?;
        let registry = scope_context.const_function_executables();
        let executables = registry.as_ref().map(|registry| registry.borrow());
        let empty = FxHashMap::default();
        execute_const_value_block(
            ConstExecutionServices {
                builder: expression_builder,
                constants: const_values,
                executables: executables.as_deref().unwrap_or(&empty),
                scope: scope_context,
                string_table,
                types: type_interner.environment(),
                path_fork,
            },
            &prepared,
            root,
        )
        .map_err(ExpressionTypingError::from)
        .map_err(ExpressionParseError::from)?
    } else {
        root
    };
    let expression = expression_builder.view(completed)?;
    let value = if slot_type != builtin_type_ids::STRING {
        let value =
            crate::compiler_frontend::ast::const_values::binding::resolve_const_expression_content(
                expression.id(),
                expression_builder,
                const_values,
                type_interner.environment(),
                scope_context,
                string_table,
            )?;
        if const_values.structural_template_kind(value).is_some() {
            return Err(invalid_default().into());
        }
        value
    } else {
        let Some(value) = constant_string_value_id(expression, const_values) else {
            return Err(invalid_default().into());
        };
        // A folded default expression (for example `[configured_label]`) carries synthetic-interface
        // provenance on its occurrence, not on the constant it resolved to. Stage this use through
        // the shared provenance-aware constant path so folding and public projection keep the
        // project dependency instead of reporting a portable fallback.
        const_values.with_occurrence_provenance(expression, value)?
    };
    Ok(Some(match receiver {
        SlotDefaultReceiver::Construction(_) => value,
        SlotDefaultReceiver::Parameter(parameter) => {
            parameter_default(parameter.lane, value, const_values)?
        }
    }))
}

/// Resolves a slot loop's `by` operand to its exact value under the wrapper declaration's
/// visibility, with the dependencies of every constant it read.
///
/// WHAT: the operand is one compile-time value of a type ordinary collection loops accept.
/// WHY: the published wrapper keeps only the number, so anything which differs between
///      applications has no place to live.
///
/// `token_stream` holds exactly the operand's tokens.
pub(super) fn parse_slot_loop_step(
    directive_name: StringId,
    token_stream: &mut AstCursor<'_>,
    services: DeferredExpressionServices<'_, '_>,
) -> CoreDirectiveResult<(NonZeroI64, SyntheticInterfaceProvenance)> {
    let DeferredExpressionServices {
        context: scope_context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = services;
    let operand_span = Some(token_stream.current_span());
    let mut expected_type = ExpectedType::Infer;
    let mut cast_target_context = CastTargetContext::None;
    let value_mode = &ValueMode::ImmutableOwned;
    let operand = match declaration_operand(
        directive_name,
        ExpressionParseResources {
            token_stream,
            scope_context,
            type_interner,
            expression_builder,
            const_values,
            expected_type: &mut expected_type,
            cast_target_context: &mut cast_target_context,
            value_mode,
            string_table,
            path_fork,
        },
        parse_bounded_operand_expression_with_resources,
    ) {
        Ok(operand) => operand,
        // A runtime value, a parameter or an enclosing loop's binding, or arithmetic whose
        // type only a function body could select.
        Err(
            ExpressionParseError::NonConstantReferenceInConstant(_)
            | ExpressionParseError::NumericDeferral(_),
        ) => {
            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::SlotLoopStepNotConstant,
                operand_span,
            )
            .into());
        }
        Err(error) => return Err(error.into()),
    };
    let expression = expression_builder.view_owned(operand)?;
    let span = expression.span().or(operand_span);
    let root = expression.id();
    let resolved = inline_source_consts_for_const_required_expression(
        root,
        scope_context,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    )?;

    let not_constant = || {
        templates::invalid_template_structure(
            InvalidTemplateStructureReason::SlotLoopStepNotConstant,
            span,
        )
    };
    let expression = expression_builder.view(resolved)?;
    let mut unwrapped = expression;
    while let ExpressionOperationView::Coerce { value, .. } = unwrapped.operation() {
        unwrapped = value;
    }
    let ExpressionOperationView::Constant(value) = unwrapped.operation() else {
        return Err(not_constant().into());
    };
    validate_collection_step(expression, type_interner.environment(), const_values)?;

    let value = const_values.with_occurrence_provenance(expression, value)?;
    let provenance = const_values
        .metadata(value)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a slot loop step lost its constant metadata",
            )
        })?
        .synthetic_interface_provenance
        .clone();
    let mut payload = const_values.payload(value);
    while let Some(ConstValuePayload::Coerced(inner)) = payload {
        payload = const_values.payload(*inner);
    }
    let step = match payload {
        Some(ConstValuePayload::FixedScalar(scalar)) => scalar.as_i64(),
        Some(ConstValuePayload::Number(number)) => number
            .to_integer_exact()
            .ok()
            .and_then(|integer| i64::try_from(integer).ok()),
        _ => None,
    };
    let Some(step) = step.and_then(NonZeroI64::new) else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "a validated slot loop step had no nonzero integer value",
        )
        .into());
    };
    Ok((step, provenance))
}

/// Reads the constant `String` id behind a compile-time expression.
///
/// Coercion wrappers are transparent while validating the payload, but the
/// returned id stays the expression's outermost constant. The shared constant
/// resolver unions provenance across the stored coercion chain, so unwrapping
/// to the inner `String` here would discard wrapper provenance that public
/// projection must keep. Template-valued constants are deliberately not
/// accepted: a slot default is a String, not a wrapper template.
fn constant_string_value_id(
    expression: ExpressionView<'_>,
    const_values: &ConstValueStore,
) -> Option<ConstValueId> {
    match expression.operation() {
        ExpressionOperationView::Constant(value) => {
            let mut resolved = value;
            loop {
                match const_values.payload(resolved)? {
                    ConstValuePayload::String(_) => return Some(value),
                    ConstValuePayload::Coerced(inner) => resolved = *inner,
                    _ => return None,
                }
            }
        }
        ExpressionOperationView::Coerce { value, .. } => {
            constant_string_value_id(value, const_values)
        }
        _ => None,
    }
}

/// Reads one authored positive whole-number slot position.
fn positive_slot_position(
    directive_name: StringId,
    token_stream: &AstCursor<'_>,
    string_table: &mut StringTable,
    invalid_target_reason: InvalidTemplateDirectiveReason,
) -> CoreDirectiveResult<usize> {
    let literal = token_stream
        .current_numeric_literal_in(string_table)?
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "numeric slot target token had no payload",
            )
        })?;

    let is_positive_whole_number = literal.sign == NumericLiteralSign::Positive
        && literal.kind == NumericLiteralKind::WholeNumber
        && literal.fractional_digit_count == 0
        && literal.exponent_digit_count == 0;
    let position = is_positive_whole_number
        .then(|| {
            string_table
                .resolve(literal.normalized_text)
                .parse::<usize>()
                .ok()
        })
        .flatten()
        .filter(|position| *position > 0);
    match position {
        Some(position) => Ok(position),
        None => Err(templates::invalid_template_directive(
            Some(directive_name),
            invalid_target_reason,
            Some(token_stream.current_span()),
        )
        .into()),
    }
}

/// Applies the slot body-colon rule: `[from ...]` declarations never open a body.
fn reject_slot_body(token_stream: &AstCursor<'_>) -> CoreDirectiveResult<()> {
    if token_stream.current_tag() == TokenTag::START_TEMPLATE_BODY {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::SlotInHead,
            Some(token_stream.current_span()),
        )
        .into());
    }
    Ok(())
}

/// Tokens that end a slot declaration without starting another head item.
fn slot_declaration_ends_at(tag: TokenTag) -> bool {
    matches!(
        tag,
        TokenTag::TEMPLATE_CLOSE
            | TokenTag::START_TEMPLATE_BODY
            | TokenTag::COMMA
            | TokenTag::EOF
            | TokenTag::ELSE
            | TokenTag::END
            | TokenTag::CLOSE_CURLY
    )
}

pub(super) fn parse_raw_directive(
    token_stream: &mut AstCursor,
    build_state: &mut TemplateBuildState,
    directive_name: &str,
    string_table: &mut StringTable,
) -> CoreDirectiveResult<()> {
    let directive_name_id = string_table.intern(directive_name);
    reject_directive_operand(directive_name_id, token_stream)?;
    configure_raw_style(build_state);
    Ok(())
}

pub(super) fn mark_template_body_whitespace_style_controlled(build_state: &mut TemplateBuildState) {
    build_state.style.body_whitespace_policy = BodyWhitespacePolicy::StyleDirectiveControlled;
}
