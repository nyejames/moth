//! Shared match-arm header parsing for AST match syntax.
//!
//! WHAT: parses scrutinees through `is`, reusable `<pattern> [if guard]` headers,
//! and option/choice capture scopes. Body parsing stays with the caller.
//! WHY: statement, template, full match and value single-predicate forms share
//! pattern and capture construction. This file does not own `if` header scanning.

use crate::compiler_frontend::ast::ast_nodes::{Declaration, DeclarationValue};
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_rpn::{
    ExpressionRpnItem, single_operand,
};
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::expressions::parse_expression::create_complete_expression_until;
use crate::compiler_frontend::ast::expressions::parse_expression_input::{
    ExpressionParseInput, ExpressionParseResources,
};
use crate::compiler_frontend::ast::field_access::{
    RetainedOperandResult, concrete_shape_type, retained_operand_result,
};
use crate::compiler_frontend::ast::generic_functions::numeric_origins::{
    DeclaredCustomSubject, declared_capture_shape, declared_custom_subject, optional_subject_inner,
};
use crate::compiler_frontend::ast::module_ast::scope_context::AuthoredBindingFacts;
use crate::compiler_frontend::ast::statements::condition_validation::ensure_match_guard_condition;
use crate::compiler_frontend::compiler_messages::CompilerStage;

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredArmPattern, NumericRecipe, PendingChoiceCapture, PendingChoicePattern,
    PendingOptionCapture, PendingOptionPattern, StatementExpression, deferred_numeric_expression,
};
use crate::compiler_frontend::ast::numeric_known_shape::KnownShapeId;
use crate::compiler_frontend::ast::statements::match_patterns::{
    CustomCapture, MatchPattern, MatchSubject, OptionCaptureBinding, ParsedCustomPattern,
    parse_custom_pattern, parse_non_choice_pattern, parse_option_capture_binding,
    parse_option_value_pattern,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::{ContextKind, ScopeContext};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, names_declarations, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    DeferredFeatureReason, InvalidMatchPatternReason, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::type_coercion::parse_context::CastTargetContext;
use crate::compiler_frontend::type_coercion::parse_context::ExpectedType;
use crate::compiler_frontend::value_mode::ValueMode;

/// Header facts needed by the caller that owns arm-body parsing.
pub(crate) struct ParsedMatchArmHeader {
    pub(crate) pattern: DeferredArmPattern,
    /// The authored guard: built, or retained when it still references a pending numeric origin.
    ///
    /// WHY: a guard is a boolean predicate over the arm scope, so a guard whose operands only the
    ///      body root can select keeps its authored fragment and is re-validated as `Bool` there.
    pub(crate) guard: Option<StatementExpression>,
    pub(crate) arm_scope: ScopeContext,
    pub(crate) matched_choice_variant: Option<StringId>,
    pub(crate) pattern_span: Option<SourceSpan>,
}

struct ParsedMatchPatternHeader {
    pattern: DeferredArmPattern,
    matched_choice_variant: Option<StringId>,
    pattern_span: Option<SourceSpan>,
    arm_scope: ScopeContext,
}

/// Only a mandatory directive inside the guard can suspend this header. Preserve the
/// normalised pattern and the guard's exact capture scope across that wait.
pub(crate) struct GuardWait {
    pattern: DeferredArmPattern,
    matched_choice_variant: Option<StringId>,
    pattern_span: Option<SourceSpan>,
    arm_scope: ScopeContext<()>,
    guard_scope: ScopeContext<()>,
    position: usize,
}

/// Two-lane result for all match-header parsing functions.
///
/// WHAT: preserves authored match diagnostics and retained-token infrastructure failures.
/// WHY: guard expressions and option capture parsing can consume a frozen prepared-file stream,
/// so an invalid retained table must reach the module boundary as `InfrastructureFailure`.
type MatchHeaderResult<T> = Result<T, ExpressionParseError>;

/// Parse a tentative scrutinee up to the top-level `is`. Keep literal recipes unresolved:
/// when `is` is equality, its peer operand can still select the literal's numeric type.
pub(crate) fn parse_scrutinee_until_is(
    token_stream: &mut AstCursor,
    scope_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> MatchHeaderResult<StatementExpression> {
    let mut scrutinee_type = ExpectedType::Infer;
    let mut cast_target_context = CastTargetContext::None;
    let input = ExpressionParseInput::until(ExpressionParseResources {
        token_stream,
        scope_context,
        type_interner,
        expression_builder,
        const_values,
        expected_type: &mut scrutinee_type,
        cast_target_context: &mut cast_target_context,
        value_mode: &ValueMode::ImmutableOwned,
        string_table,
        path_fork,
    })
    .with_numeric_deferral_owner()
    .with_retained_pending_numeric_fragment();

    match create_complete_expression_until(input, &[TokenTag::IS]).map(|expression| expression.id())
    {
        Ok(expression) => {
            expression_builder
                .view(expression)?
                .require_single(ValueReceiverContext::MatchScrutinee)?;
            Ok(StatementExpression::Built(expression))
        }
        Err(error @ ExpressionParseError::NumericDeferral(_)) => {
            // The scrutinee position owns its deferral, so the fragment is the whole authored
            // syntax and keeps its own `Infer` expectation: the subject type is whatever the
            // pending origin resolves to, never an eager default.
            let deferral = error.take_numeric_deferral("a match scrutinee")?;
            Ok(StatementExpression::Retained(deferred_numeric_expression(
                deferral.items,
                deferral.expected,
                deferral.value_mode,
                deferral.span,
                deferral.suffix,
            )))
        }
        Err(other) => Err(other),
    }
}

/// Build an option-present capture arm scope and pattern.
///
/// WHAT: clones the parent context and adds a `Declaration` for the inner payload
/// binding so the matched branch can reference the unwrapped value.
/// WHY: statement `if`, template `if`, full matches and value single predicates
/// share one capture-scope construction rule.
fn build_option_present_capture_scope_and_pattern(
    match_context: &ScopeContext,
    binding: OptionCaptureBinding,
    inner_type_id: TypeId,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> MatchHeaderResult<(ScopeContext, MatchPattern)> {
    let OptionCaptureBinding {
        name: capture_name,
        mutable,
        span: pattern_span,
        binding_span,
    } = binding;
    let mut arm_scope = match_context.clone();

    if let Some(existing) = arm_scope.get_reference(&capture_name) {
        return Err(arm_scope
            .duplicate_declaration(capture_name, binding_span, existing.binding_span())
            .into());
    }

    if let Some(diagnostic) =
        arm_scope.check_body_binding_visibility(capture_name, binding_span, string_table)
    {
        return Err(diagnostic.into());
    }

    let binding_path = path_fork
        .try_intern_child(arm_scope.scope, capture_name)
        .ok_or_else(token_lexical::logical_path_capacity)?;

    let declaration = Declaration {
        id: binding_path,
        type_id: inner_type_id,
        type_syntax: None,
        value_mode: if mutable {
            ValueMode::MutableReference
        } else {
            ValueMode::ImmutableReference
        },
        value: DeclarationValue::Absent,
        binding_span,
        config_contract: None,
    };

    let declaration_span = declaration.binding_span;
    arm_scope.add_var(declaration, declaration_span, path_fork);

    let pattern = MatchPattern::OptionPresentCapture {
        binding_path,
        inner_type_id,
        mutable,
        span: pattern_span,
        binding_span,
    };

    Ok((arm_scope, pattern))
}

/// Parse one reusable match-arm header.
///
/// The caller supplies the subject (already typed, or pending numeric construction) and the
/// tokens that terminate a guard expression so the pattern parser stays independent from the body
/// grammar that follows it.
#[allow(
    clippy::too_many_arguments,
    reason = "arm header parsing keeps the subject, token stream, match scope, mutable interner/builder/constant/string/path state, and guard terminators as separate borrows"
)]
pub(crate) fn parse_match_arm_header(
    subject: &MatchSubject,
    subject_expression: &StatementExpression,
    token_stream: &mut AstCursor,
    match_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    guard_end_tokens: &[TokenTag],
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> MatchHeaderResult<ParsedMatchArmHeader> {
    let resumed =
        match_context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::Guard(_)));
    let (header, guard_scope) = if let Some(DirectiveFrame::Guard(saved)) = resumed {
        token_stream.set_position(saved.position)?;
        (
            ParsedMatchPatternHeader {
                pattern: saved.pattern,
                matched_choice_variant: saved.matched_choice_variant,
                pattern_span: saved.pattern_span,
                arm_scope: saved.arm_scope.resume(match_context),
            },
            Some(saved.guard_scope.resume(match_context)),
        )
    } else {
        let header = parse_match_pattern_header(
            subject,
            token_stream,
            match_context,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        )?;
        reject_invalid_pattern_suffix(token_stream)?;
        if let Some(span) = mutable_capture_span(&header.pattern) {
            let mutable_place = match subject_expression {
                StatementExpression::Built(id) => matches!(
                    crate::compiler_frontend::ast::place_access::classify_expression_source_state(
                        expression_builder.view(*id)?, path_fork,
                    ),
                    crate::compiler_frontend::ast::place_access::ReceiverSourceState::MutablePlace { .. }
                ),
                StatementExpression::Retained(expression) => match single_operand(&expression.items) {
                    Some(ExpressionRpnItem::PendingNumericBinding { value_mode, is_copy, .. }) => value_mode.is_mutable() && !is_copy,
                    Some(ExpressionRpnItem::Operand(id)) => matches!(
                        crate::compiler_frontend::ast::place_access::classify_expression_source_state(
                            expression_builder.view(*id)?, path_fork,
                        ),
                        crate::compiler_frontend::ast::place_access::ReceiverSourceState::MutablePlace { .. }
                    ),
                    Some(item) => crate::compiler_frontend::ast::field_access::retained_member_is_mutable_place(item),
                    None => false,
                },
            };
            if !mutable_place {
                return Err(choices_control_flow::invalid_match_pattern(
                    InvalidMatchPatternReason::MutableCaptureRequiresPlace,
                    None,
                    None,
                    span,
                )
                .into());
            }
        }
        (header, None)
    };
    let ParsedMatchPatternHeader {
        pattern,
        matched_choice_variant,
        pattern_span,
        arm_scope,
    } = header;
    let guard = if token_stream.current_tag() == TokenTag::IF {
        let position = token_stream.position();
        token_stream.advance();
        token_stream.skip_newlines();
        let guard_scope = match guard_scope {
            Some(scope) => scope,
            None => {
                let readonly =
                    read_only_guard_scope(match_context, &arm_scope, &pattern, path_fork)?;
                readonly.new_child_control_flow(ContextKind::Condition, string_table, path_fork)?
            }
        };
        match parse_match_guard(
            token_stream,
            &guard_scope,
            type_interner,
            expression_builder,
            const_values,
            guard_end_tokens,
            string_table,
            path_fork,
        ) {
            Ok(guard) => Some(guard),
            Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                wait.frames.push(DirectiveFrame::Guard(Box::new(GuardWait {
                    pattern,
                    matched_choice_variant,
                    pattern_span,
                    arm_scope: arm_scope.suspend(),
                    guard_scope: guard_scope.suspend(),
                    position,
                })));
                return Err(ExpressionParseError::DirectiveOperand(wait));
            }
            Err(error) => return Err(error),
        }
    } else {
        None
    };

    Ok(ParsedMatchArmHeader {
        pattern,
        guard,
        arm_scope,
        matched_choice_variant,
        pattern_span,
    })
}

/// The guard has the same capture identities but never receives mutable authority.
fn read_only_guard_scope(
    parent: &ScopeContext,
    arm: &ScopeContext,
    pattern: &DeferredArmPattern,
    path_fork: &PathInternerFork,
) -> MatchHeaderResult<ScopeContext> {
    let mut scope = parent.clone();
    let mut add = |path: PathId,
                   type_id: Option<TypeId>,
                   span: Option<SourceSpan>|
     -> MatchHeaderResult<()> {
        let name = path_fork.component(path).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "capture binding path lacks a name",
            )
        })?;
        if let Some(type_id) = type_id {
            scope.add_var(
                Declaration {
                    id: path,
                    type_id,
                    type_syntax: None,
                    value_mode: ValueMode::ImmutableReference,
                    value: DeclarationValue::Absent,
                    binding_span: span,
                    config_contract: None,
                },
                span,
                path_fork,
            );
        } else {
            let binding = arm
                .get_reference(&name)
                .and_then(|reference| reference.pending_binding())
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "pending guard capture has no numeric binding",
                    )
                })?;
            let shape = {
                let state = arm.numeric_state();
                match state.binding(binding).recipe.as_ref() {
                    Some(NumericRecipe::PatternPayload { shape }) => *shape,
                    _ => {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "pending guard capture has no pattern shape",
                        )
                        .into());
                    }
                }
            };
            scope.declare_pending_pattern_capture(
                AuthoredBindingFacts {
                    name,
                    path,
                    span,
                    binding_span: span,
                    value_mode: ValueMode::ImmutableReference,
                    mutable: false,
                },
                shape,
            )?;
        }
        Ok(())
    };
    match pattern {
        DeferredArmPattern::Ready(MatchPattern::Custom { captures, .. }) => {
            for capture in captures {
                add(
                    capture.binding_path,
                    Some(capture.type_id),
                    capture.binding_span,
                )?;
            }
        }
        DeferredArmPattern::Ready(MatchPattern::OptionPresentCapture {
            binding_path,
            inner_type_id,
            binding_span,
            ..
        }) => add(*binding_path, Some(*inner_type_id), *binding_span)?,
        DeferredArmPattern::PendingChoice(pattern) => {
            for capture in &pattern.captures {
                add(capture.binding_path, None, capture.binding_span)?;
            }
        }
        DeferredArmPattern::PendingOption(PendingOptionPattern::PresentCapture(capture)) => {
            add(capture.binding_path, None, capture.binding_span)?
        }
        _ => {}
    }
    Ok(scope)
}

fn mutable_capture_span(pattern: &DeferredArmPattern) -> Option<Option<SourceSpan>> {
    match pattern {
        DeferredArmPattern::Ready(MatchPattern::Custom { captures, .. }) => captures
            .iter()
            .find(|capture| capture.mutable)
            .map(|capture| capture.span),
        DeferredArmPattern::Ready(MatchPattern::OptionPresentCapture {
            mutable: true,
            span,
            ..
        }) => Some(*span),
        DeferredArmPattern::PendingChoice(pattern) => pattern
            .captures
            .iter()
            .find(|capture| capture.mutable)
            .map(|capture| capture.span),
        DeferredArmPattern::PendingOption(PendingOptionPattern::PresentCapture(capture))
            if capture.mutable =>
        {
            Some(capture.span)
        }
        _ => None,
    }
}

/// Parse a guard in read-only capture scope. Retain its complete Bool expression for body-root
/// completion when numeric origins are still being selected.
#[allow(
    clippy::too_many_arguments,
    reason = "guard parsing shares expression state and an explicit host delimiter"
)]
fn parse_match_guard(
    token_stream: &mut AstCursor,
    match_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    guard_end_tokens: &[TokenTag],
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> MatchHeaderResult<StatementExpression> {
    let mut guard_type = ExpectedType::Infer;
    let mut cast_target_context = CastTargetContext::None;
    let input = ExpressionParseInput::until(ExpressionParseResources {
        token_stream,
        scope_context: match_context,
        type_interner,
        expression_builder,
        const_values,
        expected_type: &mut guard_type,
        cast_target_context: &mut cast_target_context,
        value_mode: &ValueMode::ImmutableOwned,
        string_table,
        path_fork,
    })
    .with_numeric_deferral_owner();

    match create_complete_expression_until(input, guard_end_tokens)
        .map(|expression| expression.id())
    {
        Ok(guard_expression) => {
            ensure_match_guard_condition(
                expression_builder.view(guard_expression)?,
                type_interner.environment(),
            )?;
            Ok(StatementExpression::Built(guard_expression))
        }
        Err(error @ ExpressionParseError::NumericDeferral(_)) => {
            let deferral = error.take_numeric_deferral("a match arm guard")?;
            Ok(StatementExpression::Retained(deferred_numeric_expression(
                deferral.items,
                ExpectedType::Known(type_interner.environment().builtins().bool),
                deferral.value_mode,
                deferral.span,
                deferral.suffix,
            )))
        }
        Err(other) => Err(other),
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "pattern header parsing threads the subject, token stream, match scope, mutable interner/builder/constant/string/path state as separate borrows"
)]
fn parse_match_pattern_header(
    subject: &MatchSubject,
    token_stream: &mut AstCursor,
    match_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> MatchHeaderResult<ParsedMatchPatternHeader> {
    let subject_type_id = match *subject {
        MatchSubject::Known(subject_type_id) => subject_type_id,
        MatchSubject::PendingChoice(declared) => {
            return parse_pending_choice_pattern_header(
                declared,
                token_stream,
                match_context,
                type_interner,
                string_table,
                path_fork,
            );
        }
        MatchSubject::PendingOption { inner } => {
            return parse_pending_option_pattern_header(
                inner,
                token_stream,
                match_context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            );
        }
        // A pending numeric subject has no selected type yet, so choice/option pattern families
        // cannot be resolved; only the authored non-choice pattern draft can be produced now.
        MatchSubject::Pending => {
            let pattern = parse_non_choice_pattern(
                token_stream,
                MatchSubject::Pending,
                string_table,
                type_interner.environment(),
                expression_builder,
                const_values,
            )?;
            return Ok(ParsedMatchPatternHeader {
                pattern_span: deferred_pattern_span(&pattern),
                pattern,
                matched_choice_variant: None,
                arm_scope: match_context.clone(),
            });
        }
    };

    // Both field-only and tagged subjects use their completed, substituted members.
    let type_environment = type_interner.environment();
    let (pattern, matched_choice_variant, pattern_span, arm_scope) = if let Some(definition) =
        type_environment.custom_type_for(subject_type_id)
    {
        let nominal_path = definition.path;

        // Every bare symbol is resolved as a declared choice variant. Unknown
        // names receive the direct UnknownVariant diagnostic; no whole-value
        // capture syntax exists in full matches.
        let parsed = parse_custom_pattern(
            token_stream,
            match_context,
            &nominal_path,
            type_environment
                .variants_for(subject_type_id)
                .unwrap_or_default(),
            type_environment
                .fields_for(subject_type_id)
                .unwrap_or_default(),
            string_table,
            path_fork,
        )?;
        let matched_choice_variant = parsed.variant;
        let pattern_span = parsed.span;
        let (arm_scope, pattern) =
            build_arm_scope_with_choice_captures(match_context, parsed, string_table, path_fork)?;
        (
            DeferredArmPattern::Ready(pattern),
            matched_choice_variant,
            pattern_span,
            arm_scope,
        )
    } else {
        let option_inner_type_id = type_environment.option_inner_type(subject_type_id);
        if let Some(inner_type_id) = option_inner_type_id {
            // Optional scrutinees must use option-specific patterns.
            // Bare capture symbols are rejected because `|name|` is the only
            // valid capture form for optional values.
            if token_stream.current_tag() == TokenTag::SYMBOL
                && !option_pattern_constructor_like(token_stream)
            {
                return Err(choices_control_flow::invalid_match_pattern(
                    InvalidMatchPatternReason::BareCaptureOnOptionalScrutinee,
                    None,
                    None,
                    Some(token_stream.current_span()),
                )
                .into());
            }

            let (arm_scope, pattern) =
                if token_stream.current_tag() == TokenTag::TYPE_PARAMETER_BRACKET {
                    let binding = parse_option_capture_binding(token_stream, string_table)?;
                    build_option_present_capture_scope_and_pattern(
                        match_context,
                        binding,
                        inner_type_id,
                        string_table,
                        path_fork,
                    )?
                } else {
                    let pattern = parse_option_value_pattern(
                        token_stream,
                        inner_type_id,
                        string_table,
                        type_environment,
                        expression_builder,
                        const_values,
                    )?;
                    (match_context.clone(), pattern)
                };
            let pattern_span = pattern.span();

            (
                DeferredArmPattern::Ready(pattern),
                None,
                pattern_span,
                arm_scope,
            )
        } else {
            let pattern = parse_non_choice_pattern(
                token_stream,
                MatchSubject::Known(subject_type_id),
                string_table,
                type_environment,
                expression_builder,
                const_values,
            )?;
            let pattern_span = deferred_pattern_span(&pattern);
            (pattern, None, pattern_span, match_context.clone())
        }
    };

    Ok(ParsedMatchPatternHeader {
        pattern,
        matched_choice_variant,
        pattern_span,
        arm_scope,
    })
}

/// The authored span that identifies one arm pattern draft.
///
/// WHAT: the built pattern's own span, or the retained fragment's authored value span.
/// WHY: arm coverage facts and unreachable-arm warnings are keyed on the authored pattern span,
///      which exists before the subject type is selected.
pub(crate) fn deferred_pattern_span(pattern: &DeferredArmPattern) -> Option<SourceSpan> {
    match pattern {
        DeferredArmPattern::Ready(pattern) => pattern.span(),
        DeferredArmPattern::Retained(retained) => retained.value.span,
        DeferredArmPattern::PendingChoice(pattern) => pattern.span,
        DeferredArmPattern::PendingOption(pattern) => pattern.span(),
    }
}

fn reject_invalid_pattern_suffix(token_stream: &AstCursor) -> MatchHeaderResult<()> {
    if token_stream.current_tag() == TokenTag::TYPE_PARAMETER_BRACKET {
        return Err(names_declarations::deferred_feature_reason(
            DeferredFeatureReason::CaptureTaggedPattern,
            Some(token_stream.current_span()),
        )
        .into());
    }

    if token_stream.current_tag() == TokenTag::AS {
        return Err(choices_control_flow::invalid_match_pattern(
            InvalidMatchPatternReason::AsNotValid,
            None,
            None,
            Some(token_stream.current_span()),
        )
        .into());
    }

    Ok(())
}

/// Returns true when a symbol-shaped option pattern looks constructor-like.
///
/// WHY: bare capture symbols are rejected for optional scrutinees, but constructor-like
/// syntax should continue into the pattern parser so it receives the more specific
/// unsupported-pattern diagnostic instead of being mistaken for a capture.
fn option_pattern_constructor_like(token_stream: &AstCursor) -> bool {
    token_stream
        .peek_next_tag()
        .is_some_and(|tag| matches!(tag, TokenTag::OPEN_PARENTHESIS | TokenTag::DOUBLE_COLON))
}
/// Build a choice arm scope and final pattern with fully resolved capture binding paths.
///
/// WHAT: clones the parent match context and adds `Declaration` entries for each parsed capture.
/// WHY: captures must be visible in both the guard and the body, but must not leak to other arms.
///
/// Validates:
/// - No capture name reuses a visible value name or visible declaration (Moth no-shadowing rule).
fn build_arm_scope_with_choice_captures(
    match_context: &ScopeContext,
    parsed_pattern: ParsedCustomPattern,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> MatchHeaderResult<(ScopeContext, MatchPattern)> {
    let mut arm_scope = match_context.clone();
    let mut captures = Vec::with_capacity(parsed_pattern.captures.len());

    for capture in parsed_pattern.captures {
        let binding_name = capture.binding_name;

        // A capture may not reuse any visible value name.
        if let Some(existing) = arm_scope.get_reference(&binding_name) {
            return Err(arm_scope
                .duplicate_declaration(binding_name, capture.binding_span, existing.binding_span())
                .into());
        }

        if let Some(diagnostic) = arm_scope.check_body_binding_visibility(
            binding_name,
            capture.binding_span,
            string_table,
        ) {
            return Err(diagnostic.into());
        }

        let binding_path = path_fork
            .try_intern_child(arm_scope.scope, binding_name)
            .ok_or_else(token_lexical::logical_path_capacity)?;

        let declaration = Declaration {
            id: binding_path,
            type_id: capture.type_id,
            type_syntax: None,
            value_mode: if capture.mutable {
                ValueMode::MutableReference
            } else {
                ValueMode::ImmutableReference
            },
            value: DeclarationValue::Absent,
            binding_span: capture.binding_span,
            config_contract: None,
        };

        let declaration_span = declaration.binding_span;
        arm_scope.add_var(declaration, declaration_span, path_fork);
        captures.push(CustomCapture {
            selector: capture.selector,
            mutable: capture.mutable,
            type_id: capture.type_id,
            binding_path,
            span: capture.span,
            binding_span: capture.binding_span,
        });
    }

    Ok((
        arm_scope,
        MatchPattern::Custom {
            nominal_path: parsed_pattern.nominal_path,
            tag: parsed_pattern.tag,
            captures,
            span: parsed_pattern.span,
        },
    ))
}

/// Classify a retained match subject from its authored fragment.
///
/// WHAT: a single retained operand whose known result is a concrete type is a known subject. One
///       whose known result is a declared generic choice shape keeps its declared owner, so its
///       variant names resolve at parse time; every other retained subject stays pending.
/// WHY: the shared retained operand owner follows groups and bindings, so a grouped `(origin)`
///      subject and a concrete `Delivery::Ready(number)` subject classify the same as their direct
///      forms. An instance's type arguments are selected only at body completion, but the variant
///      set and capture names are fixed by the declared owner, so the header resolves them early.
pub(crate) fn retained_match_subject(
    scope_context: &ScopeContext,
    environment: &TypeEnvironment,
    items: &[ExpressionRpnItem],
    expression_builder: &AstExpressionBuilder,
) -> MatchSubject {
    let Some(item) = single_operand(items) else {
        return MatchSubject::Pending;
    };
    match retained_operand_result(item, scope_context, environment, false, expression_builder) {
        Some(RetainedOperandResult::Type(type_id)) => MatchSubject::Known(type_id),
        Some(RetainedOperandResult::Shape(shape)) => {
            match concrete_shape_type(scope_context, shape) {
                Some(type_id) => MatchSubject::Known(type_id),
                None => {
                    let state = scope_context.numeric_state();
                    declared_custom_subject(&state, environment, shape)
                        .map(MatchSubject::PendingChoice)
                        .or_else(|| {
                            optional_subject_inner(&state, shape)
                                .map(|inner| MatchSubject::PendingOption { inner })
                        })
                        .unwrap_or(MatchSubject::Pending)
                }
            }
        }
        None => MatchSubject::Pending,
    }
}

/// Parse a choice arm header whose subject is a retained generic choice instance.
///
/// WHAT: resolves variant names against the declared owner and keeps each capture as a pending
///       numeric binding whose payload field shape comes from that owner.
/// WHY: the instance's type arguments are selected at body completion, but the variant set and
///      the authored capture names are already fixed by the declared owner.
fn parse_pending_choice_pattern_header(
    declared: DeclaredCustomSubject,
    token_stream: &mut AstCursor,
    match_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> MatchHeaderResult<ParsedMatchPatternHeader> {
    let type_environment = type_interner.environment();
    let nominal_path = type_environment
        .nominal_path(declared.declared_type_id)
        .cloned()
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a declared pending choice subject had no nominal path",
            )
        })?;

    let parsed = parse_custom_pattern(
        token_stream,
        match_context,
        &nominal_path,
        type_environment
            .variants_for(declared.declared_type_id)
            .unwrap_or_default(),
        type_environment
            .fields_for(declared.declared_type_id)
            .unwrap_or_default(),
        string_table,
        path_fork,
    )?;
    let matched_choice_variant = parsed.variant;
    let pattern_span = parsed.span;
    let (arm_scope, pending) = build_pending_choice_arm_scope(
        match_context,
        declared,
        parsed,
        type_interner,
        string_table,
        path_fork,
    )?;

    Ok(ParsedMatchPatternHeader {
        pattern: DeferredArmPattern::PendingChoice(pending),
        matched_choice_variant,
        pattern_span,
        arm_scope,
    })
}

/// Build a retained choice arm's scope and pending pattern.
///
/// WHAT: adds each authored capture as a pending numeric binding whose shape is its declared
///       payload field, and keeps the variant identity for the body root to finish.
/// WHY: a capture's concrete type is the selected instance's field type, which only the body
///      root knows, so a capture must not pin the origin's width while the arm is parsed.
///
/// Validates:
/// - No capture name reuses a visible value name or visible declaration (Moth no-shadowing rule).
fn build_pending_choice_arm_scope(
    match_context: &ScopeContext,
    subject: DeclaredCustomSubject,
    parsed_pattern: ParsedCustomPattern,
    type_interner: &mut AstTypeInterner<'_>,
    string_table: &StringTable,
    path_fork: &mut PathInternerFork,
) -> MatchHeaderResult<(ScopeContext, PendingChoicePattern)> {
    let arm_scope = match_context.clone();
    let mut captures = Vec::with_capacity(parsed_pattern.captures.len());

    for capture in parsed_pattern.captures {
        let binding_name = capture.binding_name;

        if let Some(existing) = arm_scope.get_reference(&binding_name) {
            return Err(arm_scope
                .duplicate_declaration(binding_name, capture.binding_span, existing.binding_span())
                .into());
        }

        if let Some(diagnostic) = arm_scope.check_body_binding_visibility(
            binding_name,
            capture.binding_span,
            string_table,
        ) {
            return Err(diagnostic.into());
        }

        let binding_path = path_fork
            .try_intern_child(arm_scope.scope, binding_name)
            .ok_or_else(token_lexical::logical_path_capacity)?;

        let shape = {
            let mut numeric_state = match_context.numeric_state_mut();
            declared_capture_shape(
                &mut numeric_state,
                type_interner.environment_mut_for_derived_types(),
                subject,
                capture.type_id,
                capture.span,
            )?
        };
        arm_scope.declare_pending_pattern_capture(
            AuthoredBindingFacts {
                name: binding_name,
                path: binding_path,
                span: capture.binding_span,
                binding_span: capture.binding_span,
                value_mode: if capture.mutable {
                    ValueMode::MutableReference
                } else {
                    ValueMode::ImmutableReference
                },
                mutable: capture.mutable,
            },
            shape,
        )?;
        captures.push(PendingChoiceCapture {
            selector: capture.selector,
            mutable: capture.mutable,
            binding_path,
            span: capture.span,
            binding_span: capture.binding_span,
        });
    }

    Ok((
        arm_scope,
        PendingChoicePattern {
            nominal_path: parsed_pattern.nominal_path,
            tag: parsed_pattern.tag,
            captures,
            span: parsed_pattern.span,
        },
    ))
}

/// Parse one arm header against a retained optional subject.
///
/// WHAT: `none` is a built absence pattern; `|name|` declares a pending payload capture over the
///       subject's retained inner shape; a value pattern is parsed as a non-choice value and is
///       finished at the body root.
/// WHY: the optional's inner shape is known at parse time, so a capture can be named before the
///      subject's concrete optional type is selected.
#[allow(
    clippy::too_many_arguments,
    reason = "optional pending header parsing threads the subject, token stream, match scope, mutable interner/builder/constant/string/path state as separate borrows"
)]
fn parse_pending_option_pattern_header(
    inner: KnownShapeId,
    token_stream: &mut AstCursor,
    match_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> MatchHeaderResult<ParsedMatchPatternHeader> {
    if token_stream.current_tag() == TokenTag::NONE_LITERAL {
        let span = Some(token_stream.current_span());
        token_stream.advance();
        return Ok(ParsedMatchPatternHeader {
            pattern: DeferredArmPattern::Ready(MatchPattern::OptionNone { span }),
            matched_choice_variant: None,
            pattern_span: span,
            arm_scope: match_context.clone(),
        });
    }

    if token_stream.current_tag() == TokenTag::TYPE_PARAMETER_BRACKET {
        let binding = parse_option_capture_binding(token_stream, string_table)?;
        let (arm_scope, capture) = build_pending_option_capture_scope(
            match_context,
            inner,
            binding,
            string_table,
            path_fork,
        )?;
        let pending = PendingOptionPattern::PresentCapture(capture);
        return Ok(ParsedMatchPatternHeader {
            pattern_span: pending.span(),
            pattern: DeferredArmPattern::PendingOption(pending),
            matched_choice_variant: None,
            arm_scope,
        });
    }

    if token_stream.current_tag() == TokenTag::SYMBOL
        && !option_pattern_constructor_like(token_stream)
    {
        return Err(choices_control_flow::invalid_match_pattern(
            InvalidMatchPatternReason::BareCaptureOnOptionalScrutinee,
            None,
            None,
            Some(token_stream.current_span()),
        )
        .into());
    }

    let pending = match parse_non_choice_pattern(
        token_stream,
        MatchSubject::Pending,
        string_table,
        type_interner.environment(),
        expression_builder,
        const_values,
    )? {
        DeferredArmPattern::Ready(pattern) => PendingOptionPattern::PresentValue(pattern),
        DeferredArmPattern::Retained(retained) => PendingOptionPattern::RetainedValue(retained),
        DeferredArmPattern::PendingChoice(_) | DeferredArmPattern::PendingOption(_) => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a pending non-choice parse returned a pending choice or option pattern",
            )
            .into());
        }
    };

    Ok(ParsedMatchPatternHeader {
        pattern_span: pending.span(),
        pattern: DeferredArmPattern::PendingOption(pending),
        matched_choice_variant: None,
        arm_scope: match_context.clone(),
    })
}

/// Build a retained optional arm's scope and pending capture.
///
/// WHAT: adds the authored payload capture as a pending numeric binding over the subject's inner
///       shape, and keeps its arm-local path for the body root to finish.
/// WHY: the capture's concrete type is the selected optional's inner type, which only the body
///      root knows, so the capture must not pin the origin's width while the arm is parsed.
///
/// Validates:
/// - No capture name reuses a visible value name or visible declaration (Moth no-shadowing rule).
fn build_pending_option_capture_scope(
    match_context: &ScopeContext,
    inner: KnownShapeId,
    binding: OptionCaptureBinding,
    string_table: &StringTable,
    path_fork: &mut PathInternerFork,
) -> MatchHeaderResult<(ScopeContext, PendingOptionCapture)> {
    let arm_scope = match_context.clone();

    if let Some(existing) = arm_scope.get_reference(&binding.name) {
        return Err(arm_scope
            .duplicate_declaration(binding.name, binding.binding_span, existing.binding_span())
            .into());
    }

    if let Some(diagnostic) =
        arm_scope.check_body_binding_visibility(binding.name, binding.binding_span, string_table)
    {
        return Err(diagnostic.into());
    }

    let binding_path = path_fork
        .try_intern_child(arm_scope.scope, binding.name)
        .ok_or_else(token_lexical::logical_path_capacity)?;

    arm_scope.declare_pending_pattern_capture(
        AuthoredBindingFacts {
            name: binding.name,
            path: binding_path,
            span: binding.binding_span,
            binding_span: binding.binding_span,
            value_mode: if binding.mutable {
                ValueMode::MutableReference
            } else {
                ValueMode::ImmutableReference
            },
            mutable: binding.mutable,
        },
        inner,
    )?;

    Ok((
        arm_scope,
        PendingOptionCapture {
            binding_path,
            mutable: binding.mutable,
            span: binding.span,
            binding_span: binding.binding_span,
        },
    ))
}
