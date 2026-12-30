//! Identifier-led expression parsing helpers.
//!
//! WHAT: parses identifier-led expression forms such as references, constructors, calls, and
//! namespace records.
//! WHY: identifier tokens fan out into the largest number of semantic cases and need isolated handling.

use super::call_validation::CallDiagnosticName;
use super::constructor_views::ParsedConstructorExpression;
use super::custom_type_constructor::{
    CustomConstructorInput, CustomConstructorSyntax, parse_custom_constructor,
};
use super::error::ExpressionParseError;
use super::expression_rpn::ExpressionRpnItem;
use super::expression_store::AstExpressionBuilder;
use super::external_namespace_members::project_external_constant;
use super::function_calls::{
    ExternalFunctionCallParseInput, ParsedFunctionCallExpression,
    parse_external_function_call_expression,
};
use super::namespace_access::{NamespaceAccessInput, parse_namespace_access};
use super::parse_expression_dispatch::{
    ExpressionOperandInput, push_expression_operand, push_expression_operand_with_span,
    push_pending_numeric_binding,
};
use super::source_function_calls::{SourceCallableMemberInput, parse_source_callable_member};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::{Declaration, DeclarationShell, DeclarationValue};
use crate::compiler_frontend::ast::const_values::resolver::classify_template_from_effective_tir;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::field_access::{
    StoredTemplateUse, reference_expression_from_declaration,
};
use crate::compiler_frontend::ast::generic_functions::GenericCallExpectedContext;
use crate::compiler_frontend::ast::receiver_methods::free_function_receiver_method_call_error;
use crate::compiler_frontend::ast::statements::fallible_handling::fallible_catch_allowed_in_context;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::builtins::casts::traits::is_core_cast_trait_name;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, DiagnosticToken, InvalidAssignmentTargetReason,
    InvalidSignatureMemberReason, NameNamespace, TypeUsedAsValueReason,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::{ExternalConstantDef, ExternalFunctionDef};
use crate::compiler_frontend::headers::module_symbols::GenericDeclarationKind;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::value_mode::ValueMode;
use std::borrow::Cow;

#[allow(
    clippy::too_many_arguments,
    reason = "identifier parsing keeps the token stream, scope, mutable rpn/interner/string/path state, and the catch and evidence policy flags as separate borrows"
)]
pub(super) fn parse_identifier_or_call(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    expression: &mut Vec<ExpressionRpnItem>,
    allow_boundary_catch: bool,
    generic_call_expected_context: GenericCallExpectedContext<'_>,
    construction_receiver: Option<TypeId>,
    stored_template_use: StoredTemplateUse,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<(), ExpressionParseError> {
    // Fast path for reserved receiver keyword `this`.
    if token_stream.current_tag() == TokenTag::THIS {
        return parse_this_reference(
            generic_call_expected_context,
            token_stream,
            context,
            type_interner,
            expression_builder,
            const_values,
            expression,
            allow_boundary_catch,
            string_table,
            path_fork,
        );
    }

    // One identifier token can expand into several expression forms: a local/reference read,
    // struct construction, source or external function call, or namespace record access.
    if token_stream.current_tag() != TokenTag::SYMBOL {
        return Ok(());
    }
    let identifier = token_stream
        .current_string_id_in(string_table)?
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "symbol token had no string payload",
            )
        })?;

    if context.is_assignment_target_unavailable(identifier) {
        return Err(names_declarations::invalid_assignment_target(
            InvalidAssignmentTargetReason::UnavailableInCatchRecovery,
            Some(identifier),
            None,
            None,
            Some(token_stream.current_span()),
        )
        .into());
    }

    // ------------------------------------------------------------
    //  Local binding: reference, constructor, or function call
    // ------------------------------------------------------------
    if let Some(binding) = context.get_reference(&identifier) {
        // An eligible body-local numeric binding has no declaration, `TypeId` or default until
        // the body root selects its single static type. Retain the authored reference as a
        // construction-only operand item so the expression entry raises the body-root deferral
        // for the whole fragment instead of fabricating a value or reporting an absent name.
        if let Some(pending_binding) = binding.pending_binding() {
            // A pending numeric binding is a runtime body-local value, and constants fold at
            // their declaration boundary, so a constant context can never consume it.
            if context.kind.is_constant_context() {
                return Err(ExpressionParseError::NonConstantReferenceInConstant(
                    choices_control_flow::compile_time_evaluation_error(
                        CompileTimeEvaluationErrorReason::NonConstantReferenceInConstant,
                        Some(identifier),
                        Some(token_stream.current_span()),
                    ),
                ));
            }

            // Variant syntax names a choice type, and a pending numeric binding is a value.
            if token_stream.peek_next_tag() == Some(TokenTag::DOUBLE_COLON) {
                return Err(names_declarations::namespace_misuse(
                    identifier,
                    NameNamespace::Type,
                    NameNamespace::Value,
                    Some(token_stream.current_span()),
                )
                .into());
            }

            let reference_span = Some(token_stream.current_span());
            token_stream.advance();
            push_pending_numeric_binding(
                context,
                expression,
                pending_binding,
                reference_span,
                false,
            )?;
            return Ok(());
        }

        // A ready local or shared declaration: the reference path needs its declaration, and the
        // pending case above is the only shape without one.
        let Some(declaration) = binding.ready_declaration() else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a local binding reference carried neither a ready declaration nor a pending \
                 numeric binding",
            )
            .into());
        };
        return lower_resolved_declaration_expression(
            identifier,
            declaration,
            token_stream,
            context,
            type_interner,
            expression_builder,
            const_values,
            expression,
            allow_boundary_catch,
            generic_call_expected_context,
            construction_receiver,
            stored_template_use,
            string_table,
            path_fork,
        );
    }

    if context.is_pending_initializer_local(identifier) {
        return Err(ExpressionParseError::NonConstantReferenceInConstant(
            choices_control_flow::compile_time_evaluation_error(
                CompileTimeEvaluationErrorReason::NonConstantReferenceInConstant,
                Some(identifier),
                Some(token_stream.current_span()),
            ),
        ));
    }

    // ------------------------------------
    //  Namespace record access
    // ------------------------------------
    if let Some(record) = context
        .file_visibility
        .as_ref()
        .and_then(|fv| fv.visible_namespace_records.get(&identifier))
    {
        if token_stream.peek_next_tag() == Some(TokenTag::DOT) {
            return parse_namespace_access(NamespaceAccessInput {
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                expression,
                allow_boundary_catch,
                generic_call_expected_context,
                stored_template_use,
                root_name: identifier,
                root_record: record,
                path_fork,
                string_table,
            });
        }

        return Err(project_config::dependency_namespace_used_as_value(
            identifier,
            Some(token_stream.current_span()),
        )
        .into());
    }

    // ------------------------------------
    //  External constant
    // ------------------------------------
    if let Some((_const_id, const_def)) = context.lookup_visible_external_constant(identifier) {
        return lower_external_constant_expression(
            generic_call_expected_context,
            const_def,
            identifier,
            token_stream,
            context,
            type_interner,
            expression_builder,
            const_values,
            expression,
            allow_boundary_catch,
            string_table,
            path_fork,
        );
    }

    // ------------------------------------
    //  Host function call
    // ------------------------------------
    if let Some((function_id, host_function_definition)) =
        context.lookup_visible_external_function(identifier)
    {
        return lower_external_function_expression(
            function_id,
            host_function_definition,
            generic_call_expected_context,
            token_stream,
            context,
            type_interner,
            expression_builder,
            const_values,
            expression,
            allow_boundary_catch,
            string_table,
            path_fork,
        );
    }

    // Receiver methods cannot be called as free functions.
    if token_stream.peek_next_tag() == Some(TokenTag::OPEN_PARENTHESIS)
        && let Some(method_entry) = context.lookup_visible_receiver_method_by_name(identifier)
    {
        let diagnostic = free_function_receiver_method_call_error(
            identifier,
            method_entry,
            Some(token_stream.current_span()),
            path_fork,
            string_table,
        );

        return Err(diagnostic.into());
    }

    // External types cannot be constructed with struct literal syntax.
    if token_stream.peek_next_tag() == Some(TokenTag::OPEN_PARENTHESIS)
        && context.lookup_visible_external_type(identifier).is_some()
    {
        return Err(choices_control_flow::compile_time_evaluation_error(
            CompileTimeEvaluationErrorReason::ExternalTypeConstructionNotSupported,
            Some(identifier),
            Some(token_stream.current_span()),
        )
        .into());
    }

    // Core cast trait names are reserved static contracts. They are valid in trait
    // declarations, conformances, and generic bounds, but never as ordinary values.
    if is_core_cast_trait_name(string_table.resolve(identifier)) {
        return Err(generics_traits_api::trait_name_used_as_type(
            identifier,
            Some(token_stream.current_span()),
        )
        .into());
    }

    if matches!(
        token_stream.peek_next_tag(),
        Some(TokenTag::OPEN_PARENTHESIS | TokenTag::DOUBLE_COLON)
    ) && let Some(target) = context
        .file_visibility
        .as_ref()
        .and_then(|visibility| visibility.visible_type_alias_names.get(&identifier))
        && let Some(alias) = context
            .resolved_type_aliases
            .as_deref()
            .and_then(|aliases| aliases.get(target.local_path()))
    {
        return Err(alias_constructor_error(
            identifier,
            alias.target_type_id,
            token_stream,
            type_interner,
        ));
    }

    Err(context
        .unresolved_unqualified_value_name(identifier, token_stream.current_span(), string_table)
        .into())
}

fn alias_constructor_error(
    identifier: StringId,
    target: TypeId,
    token_stream: &AstCursor<'_>,
    type_interner: &AstTypeInterner<'_>,
) -> ExpressionParseError {
    let span = Some(token_stream.current_span());
    if type_interner
        .environment()
        .custom_type_for(target)
        .is_some()
    {
        choices_control_flow::invalid_choice_variant(
            crate::compiler_frontend::compiler_messages::InvalidChoiceVariantReason::AliasConstructor,
            Some(identifier), None, vec![], span,
        ).into()
    } else {
        names_declarations::namespace_misuse(
            identifier,
            NameNamespace::Value,
            NameNamespace::Type,
            span,
        )
        .into()
    }
}

/// Lowers one visible external constant as an ordinary value expression.
///
/// WHAT: applies the constant-context scalar rule, projects the registered value and pushes the
///       operand.
/// WHY: an expression-qualified reference selects the same registered symbol without a visible
///      name, so the authored name lookup and the qualified lookup must share one lowering.
#[allow(
    clippy::too_many_arguments,
    reason = "external constant lowering keeps the token stream, scope, builders, value store, catch policy, string table, and path fork as separate parser borrows"
)]
pub(super) fn lower_external_constant_expression(
    generic_call_expected_context: GenericCallExpectedContext<'_>,
    constant_definition: &ExternalConstantDef,
    identifier: StringId,
    token_stream: &mut AstCursor<'_>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    expression: &mut Vec<ExpressionRpnItem>,
    allow_boundary_catch: bool,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<(), ExpressionParseError> {
    let span = Some(token_stream.current_span());
    token_stream.advance();

    if context.kind.is_constant_context() && !constant_definition.value.is_scalar() {
        return Err(choices_control_flow::compile_time_evaluation_error(
            CompileTimeEvaluationErrorReason::ExternalNonScalarConstantInConstantContext,
            Some(identifier),
            span,
        )
        .into());
    }

    let const_expr = project_external_constant(
        constant_definition,
        identifier,
        span,
        ValueMode::ImmutableOwned,
        string_table,
        expression_builder,
        const_values,
    )?;

    push_expression_operand(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        expression,
        allow_boundary_catch,
        generic_call_expected_context,
        const_expr,
        path_fork,
    )
}

/// Lowers one visible external function call expression.
///
/// WHAT: advances past the authored symbol, parses the call through the shared host-call parser,
///       and emits its value, terminating or retained operand shape.
/// WHY: qualified external selections call the same registered function as an authored name, so
///       both routes must share one argument, contract and failure path.
#[allow(
    clippy::too_many_arguments,
    reason = "external call lowering keeps the token stream, scope, builders, value store, catch policy, string table, and path fork as separate parser borrows"
)]
pub(super) fn lower_external_function_expression(
    function_id: crate::compiler_frontend::external_packages::ExternalFunctionId,
    function_definition: &ExternalFunctionDef,
    generic_call_expected_context: GenericCallExpectedContext<'_>,
    token_stream: &mut AstCursor<'_>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    expression: &mut Vec<ExpressionRpnItem>,
    allow_boundary_catch: bool,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<(), ExpressionParseError> {
    let call_span = Some(token_stream.current_span());
    // Host-call argument parsing starts at the opening parenthesis; the cursor sits on the
    // authored symbol itself.
    token_stream.advance();

    let parsed_call = parse_external_function_call_expression(ExternalFunctionCallParseInput {
        token_stream,
        external_function_id: function_id,
        external_function: function_definition,
        expected_context: generic_call_expected_context,
        enclosing_groups: expression.len(),
        call_span,
        context,
        value_required: true,
        allow_boundary_catch: allow_boundary_catch
            && expression.is_empty()
            && fallible_catch_allowed_in_context(context),
        warnings: None,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    })?;

    match parsed_call {
        ParsedFunctionCallExpression::Value(function_call_expression) => {
            push_expression_operand(
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                expression,
                allow_boundary_catch,
                generic_call_expected_context,
                function_call_expression,
                path_fork,
            )?;
        }
        // A Never external occupies one operand position until its consumer checks placement.
        ParsedFunctionCallExpression::Terminating(never_call) => {
            expression.push(ExpressionRpnItem::NeverCall(never_call));
        }
        // A call whose numeric-dependent arguments were retained takes its authored operand
        // position as one pending item; the enclosing fragment either completes where it was
        // parsed or defers to the body root with this item in place, so the call resumes
        // exactly once at its original position.
        ParsedFunctionCallExpression::RetainedOperand(item) => {
            expression.push(item);
        }
    }

    Ok(())
}

/// Apply the ordinary identifier-expression rules to an already-resolved declaration.
///
/// WHAT: lowers a declaration reference, constant record, struct or choice constructor, and
///       callable call exactly as an unqualified name would.
/// WHY: expression-qualified references must produce the same semantic declaration, value and
///      diagnostics as an ordinary reference while never publishing a local name. Both callers
///      route through this one owner instead of drifting apart.
#[allow(
    clippy::too_many_arguments,
    reason = "the resolved declaration keeps the token stream, scope, interner, builders, value mode, and path fork as separate parser borrows"
)]
pub(super) fn lower_resolved_declaration_expression(
    identifier: StringId,
    declaration: &Declaration,
    token_stream: &mut AstCursor<'_>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    expression: &mut Vec<ExpressionRpnItem>,
    allow_boundary_catch: bool,
    generic_call_expected_context: GenericCallExpectedContext<'_>,
    construction_receiver: Option<TypeId>,
    stored_template_use: StoredTemplateUse,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<(), ExpressionParseError> {
    // A nominal binding grants constructor syntax. A value or transparent alias with
    // the same canonical TypeId does not, including when reached through an import.
    if matches!(
        token_stream.peek_next_tag(),
        Some(TokenTag::OPEN_PARENTHESIS | TokenTag::DOUBLE_COLON)
    ) {
        if matches!(
            declaration.value,
            DeclarationValue::Shell(DeclarationShell::TypeAlias)
        ) {
            return Err(alias_constructor_error(
                identifier,
                declaration.type_id,
                token_stream,
                type_interner,
            ));
        }
        if matches!(
            declaration.value,
            DeclarationValue::Shell(DeclarationShell::Custom)
        ) {
            let nominal_path = *type_interner
                .environment()
                .nominal_path(declaration.type_id)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Custom Type binding has no canonical nominal path",
                    )
                })?;
            let input = CustomConstructorInput {
                type_id: declaration.type_id,
                nominal_path,
                diagnostic_name: CallDiagnosticName::Interned(identifier),
                value_mode: declaration.value_mode,
                waiting_field: false,
                enclosing_groups: expression.len(),
                syntax: CustomConstructorSyntax::Named {
                    receiver: construction_receiver,
                    may_wait: matches!(
                        generic_call_expected_context,
                        GenericCallExpectedContext::WaitingArgument
                            | GenericCallExpectedContext::WaitingField(_)
                            | GenericCallExpectedContext::WaitingElement(_)
                    ),
                },
            };
            match parse_custom_constructor(
                token_stream,
                input,
                context,
                type_interner,
                expression_builder,
                const_values,
                path_fork,
                string_table,
            )? {
                ParsedConstructorExpression::Value(value) => push_expression_operand(
                    token_stream,
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    string_table,
                    expression,
                    allow_boundary_catch,
                    generic_call_expected_context,
                    value,
                    path_fork,
                )?,
                ParsedConstructorExpression::RetainedOperand(item) => expression.push(item),
            }
            return Ok(());
        }
    }

    if token_stream.peek_next_tag() == Some(TokenTag::DOUBLE_COLON) {
        return Err(names_declarations::namespace_misuse(
            identifier,
            NameNamespace::Type,
            NameNamespace::Value,
            Some(token_stream.current_span()),
        )
        .into());
    }

    if matches!(
        declaration.value,
        DeclarationValue::Shell(DeclarationShell::Custom)
    ) && token_stream.peek_next_tag() == Some(TokenTag::SYMBOL)
        && type_interner
            .environment()
            .custom_type_for(declaration.type_id)
            .is_some_and(|definition| definition.has_variants())
    {
        token_stream.advance();
        let found = token_stream
            .current_diagnostic_token(string_table)
            .map_err(|error| {
                InfrastructureFailure::malformed_token_projection(
                    "variant separator diagnostic",
                    error,
                )
            })?;
        return Err(token_lexical::expected_token_from_projections(
            DiagnosticToken::from_static_tag(TokenTag::DOUBLE_COLON),
            found,
            Some(token_stream.current_span()),
        )
        .into());
    }

    // Type declarations live in the type namespace. Constructor and variant syntax above are
    // the only expression-position routes that may start from a nominal type name.
    if matches!(
        declaration.value,
        DeclarationValue::Shell(DeclarationShell::Custom | DeclarationShell::TypeAlias)
    ) {
        // Generic `of` applications are type annotations. The type-application parser lives
        // on DeclarationCursor and yields ParsedTypeRef, not TypeId, so this expression
        // producer keeps the nominal name and a distinguishing reason rather than re-parsing.
        // Type aliases are not stored in `generic_declarations_by_path`; a concrete alias
        // followed by `of` stays a bare type-as-value mistake.
        let reason = if token_stream.peek_next_tag() == Some(TokenTag::OF) {
            match context
                .generic_declarations_by_path
                .as_ref()
                .and_then(|declarations| declarations.get(&declaration.id))
            {
                Some(GenericDeclarationKind::Custom) => {
                    if type_interner
                        .environment()
                        .custom_type_for(declaration.type_id)
                        .is_some_and(|definition| definition.has_variants())
                    {
                        TypeUsedAsValueReason::GenericChoiceApplication
                    } else {
                        TypeUsedAsValueReason::GenericStructApplication
                    }
                }
                Some(GenericDeclarationKind::Function) | None => {
                    TypeUsedAsValueReason::BareTypeName
                }
            }
        } else {
            TypeUsedAsValueReason::BareTypeName
        };
        return Err(names_declarations::type_used_as_value_row(
            identifier,
            NameNamespace::Value,
            NameNamespace::Type,
            reason,
            Some(token_stream.current_span()),
        )
        .into());
    }

    // Constant contexts reject non-constant local references. The unresolved
    // constant placeholder exemption is checked before TIR preparation so
    // placeholders that have not been folded yet are not rejected prematurely.
    // Template constness comes from preparation's exact effective view so composed
    // templates retain their module-local reference and overlays.
    // A const callable is not itself a value, but a call to it is a compile-time value in a
    // constant context. Defer to the call parser instead of rejecting the callable reference.
    // The argument parser forwards a bare callback itself, so one that arrives here must be called.
    let callback = context.callback(&declaration.id);
    let callable = context.source_callable_contract(declaration).or_else(|| {
        callback.as_ref().map(|(_, contract)| {
            (
                Cow::Borrowed(&contract.signature),
                CallableEvaluation::Runtime,
            )
        })
    });
    if callable.is_none()
        && matches!(
            declaration.value,
            DeclarationValue::Shell(DeclarationShell::Function { .. })
        )
        && context.lookups.is_none()
        && context.has_active_declaration_schedule()
    {
        return Err(
            crate::compiler_frontend::ast::directive_wait::DirectiveWait::for_fact(
                crate::compiler_frontend::ast::module_ast::scope_context::RequiredFact::Contract(
                    declaration.id,
                ),
                Some(token_stream.current_span()),
            ),
        );
    }
    let is_required_const_callable = callable
        .as_ref()
        .is_some_and(|(_, evaluation)| *evaluation == CallableEvaluation::Const);
    let rejects_operand = context.rejects_const_initializer_operand(declaration)
        || (context.kind.is_constant_context()
            && !is_required_const_callable
            && !context.is_unresolved_constant_placeholder(declaration)
            && !match declaration.value.initializer() {
                Some(initializer) => expression_builder
                    .view(initializer)?
                    .const_value_kind_with_template_classifier(const_values, &mut |template| {
                        classify_template_from_effective_tir(
                            template,
                            &context.template_ir_store,
                            expression_builder,
                            const_values,
                            Some(context.external_package_registry.as_ref()),
                        )
                    })?
                    .is_compile_time_value(),
                // Imported constants carry their folded value instead of an initializer.
                None => context.is_explicit_compile_time_constant(declaration),
            });
    if rejects_operand {
        return Err(ExpressionParseError::NonConstantReferenceInConstant(
            choices_control_flow::compile_time_evaluation_error(
                CompileTimeEvaluationErrorReason::NonConstantReferenceInConstant,
                Some(identifier),
                Some(token_stream.current_span()),
            ),
        ));
    }

    if callback.is_some() && token_stream.peek_next_tag() != Some(TokenTag::OPEN_PARENTHESIS) {
        return Err(names_declarations::invalid_signature_member(
            InvalidSignatureMemberReason::CallbackAsValue,
            Some(token_stream.current_span()),
        )
        .into());
    }

    match callable {
        Some((signature, evaluation)) => {
            let generic_template = context.lookup_generic_function_template(&declaration.id);
            let call_span = Some(token_stream.current_span());
            parse_source_callable_member(SourceCallableMemberInput {
                token_stream,
                function_path: &declaration.id,
                signature: signature.as_ref(),
                evaluation,
                generic_template,
                visible_name: identifier,
                call_span,
                context,
                expression,
                allow_boundary_catch,
                generic_call_expected_context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            })?;

            Ok(())
        }

        None => {
            if context.const_body_rejects_runtime_declaration(declaration) {
                return Err(choices_control_flow::const_body_runtime_operation(
                    Some(identifier),
                    Some(token_stream.current_span()),
                    context.const_declaration_span(),
                )
                .into());
            }
            let reference_span = Some(token_stream.current_span());
            let reference_expression = reference_expression_from_declaration(
                declaration,
                construction_receiver,
                context,
                expression_builder,
                const_values,
                string_table,
                path_fork,
                type_interner.environment(),
                reference_span,
                StoredTemplateUse::at_reference(token_stream, stored_template_use),
            )?;
            token_stream.advance();

            push_expression_operand_with_span(
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                expression,
                allow_boundary_catch,
                ExpressionOperandInput {
                    result_context: generic_call_expected_context,
                    operand: reference_expression,
                    wrapper_span: reference_span,
                    stored_template_use,
                },
                path_fork,
            )?;
            Ok(()) // Will have moved onto the next token already
        }
    }
}

/// Parse a `this` reference inside a receiver method body.
///
/// WHAT: validates that `this` is in scope (i.e. the current function declared a receiver)
/// and emits a reference node identical to a normal local read.
/// WHY: `this` is a reserved keyword token, not an ordinary identifier, so it needs its own
/// parse path, but semantically it behaves like any other parameter reference.
#[allow(
    clippy::too_many_arguments,
    reason = "this-reference parsing keeps the token stream, scope, type interner, expression builder, const store, expression output, catch policy, string table, and path fork as separate borrows"
)]
fn parse_this_reference(
    generic_call_expected_context: GenericCallExpectedContext<'_>,
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    expression: &mut Vec<ExpressionRpnItem>,
    allow_boundary_catch: bool,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<(), ExpressionParseError> {
    let this_id = string_table.intern("this");
    let receiver_declaration =
        context.resolve_this_reference(this_id, token_stream.current_span())?;
    // `this` names the reserved receiver parameter, which is never a pending numeric body local,
    // so a pending reference here is a broken invariant rather than an unresolved value.
    let receiver_declaration = receiver_declaration.ready_declaration().ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "`this` resolved to a pending numeric binding",
        )
    })?;
    let reference_span = Some(token_stream.current_span());
    let reference_expression = reference_expression_from_declaration(
        receiver_declaration,
        None,
        context,
        expression_builder,
        const_values,
        string_table,
        path_fork,
        type_interner.environment(),
        reference_span,
        StoredTemplateUse::ORDINARY,
    )?;
    token_stream.advance();

    push_expression_operand_with_span(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        expression,
        allow_boundary_catch,
        ExpressionOperandInput {
            result_context: generic_call_expected_context,
            operand: reference_expression,
            wrapper_span: reference_span,
            stored_template_use: StoredTemplateUse::ORDINARY,
        },
        path_fork,
    )?;

    Ok(())
}
