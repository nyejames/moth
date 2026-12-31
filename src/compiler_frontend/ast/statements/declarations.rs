//! Body-local declaration parsing and lowering.
//!
//! WHAT: parses declarations that appear inside executable AST bodies, resolves their declared
//! type boundary, parses the initializer, and emits the resulting local `Declaration`.
//! WHY: top-level declaration discovery belongs to headers/environment construction; this module
//! owns only source-order body declarations and the coercion boundary between an initializer
//! expression and the declared local type.

use crate::ast_log;
use crate::compiler_frontend::ast::ast_nodes::DeclarationValue;
use crate::compiler_frontend::ast::const_eval::{
    ConstantFoldOutcome, FoldServices, constant_fold_initializer,
};
use crate::compiler_frontend::ast::const_values::ConstValueStore;
use crate::compiler_frontend::ast::const_values::binding::{
    bound_constant_initializer, resolve_const_expression_content,
};
use crate::compiler_frontend::ast::const_values::const_execution::is_const_value_block;
use crate::compiler_frontend::ast::const_values::required_calls::{
    has_deferred_required_call, required_const_dependencies,
};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::directive_wait::{DirectiveFrame, DirectiveWait};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::eval_expression::complete_required_const_calls;
use crate::compiler_frontend::ast::expressions::expression_rpn::ExpressionRpnItem;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::expressions::function_calls::const_argument_kind;
use crate::compiler_frontend::ast::expressions::parse_expression_input::{
    ExpressionParseInput, ExpressionParseResources, NumericFragmentRetention,
};
use crate::compiler_frontend::ast::field_access::StoredTemplateUse;
use crate::compiler_frontend::ast::generic_bounds::BoundLookup;
use crate::compiler_frontend::ast::module_ast::environment::config_resolution::expression_for_resolved_build_config_value;
use crate::compiler_frontend::ast::module_ast::scope_context::AuthoredBindingFacts;
use crate::compiler_frontend::ast::numeric_construction::{
    BindingContinuation, DeferredExpressionServices, NumericContinuation, NumericContinuationId,
    classify_recipe, register_binding_annotation,
};
use crate::compiler_frontend::ast::numeric_known_shape::directed_recipe_shape;
use crate::compiler_frontend::ast::statements::diagnostics::same_line_scope_sibling;
use crate::compiler_frontend::ast::statements::numeric_body_completion::complete_numeric_initializer;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::type_resolution::{
    TypeResolutionContext, TypeResolutionContextInputs, resolve_parsed_type_annotation,
};
use crate::compiler_frontend::ast::{
    ContextKind, ScopeContext,
    ast_nodes::Declaration,
    expressions::parse_expression::create_expression_with_trailing_newline_policy,
    statements::value_production::types::ParsedReceiverValue,
    statements::value_production::{ValueReceiverKind, try_parse_value_block_at_receiver},
};
use crate::compiler_frontend::builtins::record_types::is_reserved_builtin_symbol;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    calls_data, choices_control_flow, names_declarations, project_config, token_lexical,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, DiagnosticToken, InvalidCollectionTypeReason,
    InvalidConfigReason, InvalidDeclarationReason, InvalidFallibleHandlingReason,
    TypeMismatchContext, ValueReceiverContext,
};
use crate::compiler_frontend::compiler_messages::{CompilerStage, DiagnosticDraft};

use crate::compiler_frontend::build_config::BuildInputName;
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::declaration_syntax::build_config_contract::{
    build_input_type_from_parsed, parsed_type_span,
};
use crate::compiler_frontend::declaration_syntax::declaration_shell::{
    DeclarationSyntax, parse_declaration_syntax,
};
use crate::compiler_frontend::headers::reusable_generics::classify_named_limit;
use crate::compiler_frontend::source::{LocalSpan, SourceSpan};
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, ensure_bindable_name, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::syntax_errors::signature_position::misplaced_binding_as;
use crate::compiler_frontend::tokenizer::tokens::{TokenRange, TokenTag};
use crate::compiler_frontend::type_coercion::contextual::coerce_expression_to_explicit_type_boundary;
use crate::compiler_frontend::type_coercion::parse_context::{
    CastTargetContext, ExpectedType, cast_target_context_for_type_id, parse_expectation_for_type_id,
};
use crate::compiler_frontend::value_mode::ValueMode;

/// Body-local declaration parsing shares the AST body error lane.
///
/// A declaration initializer or signature default can require a temporary substream over a
/// frozen file table. If that retained-table invariant fails, the error must reach module
/// emission as `InfrastructureFailure`, not become an authored declaration diagnostic.
type DeclarationResult<T> = Result<T, ExpressionParseError>;

/// Classify a body-local constant initializer through the module's effective TIR views.
///
/// Both declaration paths use the shared module store so templates retain their exact view
/// identity after composition. Classification does not rebuild a scratch template view.
fn initializer_is_compile_time_constant(
    initializer: ExpressionView<'_>,
    context: &ScopeContext,
    expression_builder: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    path_fork: &PathInternerFork,
) -> Result<bool, TemplateError> {
    const_argument_kind(
        initializer,
        context,
        expression_builder,
        const_values,
        path_fork,
    )
    .map(|kind| kind.is_compile_time_value())
    .map_err(TemplateError::from)
}

/// Body-local declaration plus syntax-origin facts that are not stored on `Declaration`.
///
/// WHAT: carries whether the binding used the postfix compile-time `#` marker.
/// WHY: fixed-capacity type syntax accepts bare explicit constants only, so body
///      parsing must preserve the distinction between `#` constants and foldable
///      runtime immutable bindings while registering locals.
pub(crate) struct ResolvedDeclaration {
    pub(crate) declaration: Declaration,
    pub(crate) is_compile_time_binding: bool,
    pub(crate) binding_span: Option<SourceSpan>,
}

/// Mutable interner tables shared by declaration lowering.
///
/// WHAT: groups the string and path tables that every declaration-lowering call needs together.
/// WHY: keeping them together keeps `resolve_declaration_syntax` under the argument-count lint
/// without changing lowering behavior.
pub(crate) struct DeclarationLoweringTables<'a> {
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) path_fork: &'a mut PathInternerFork,
}

/// Register one eligible pending numeric declaration and its ordered continuation.
///
/// WHAT: creates the body-owned origin, records the declaration's own exact annotation as a
///       receiving witness, and returns the continuation ID the statement draft records.
/// WHY: the binding must stay visible through its frame slot while no `Declaration` exists, and
///      the authored `=`/`~=` spelling decides the slot's mutability at completion.
#[allow(
    clippy::too_many_arguments,
    reason = "pending registration keeps interning tables, authored spans, the declared mode and the retained fragment as separate facts"
)]
fn register_pending_declaration(
    context: &ScopeContext,
    type_interner: &AstTypeInterner<'_>,
    expression_builder: &AstExpressionBuilder,
    path_fork: &PathInternerFork,
    qualified_name: PathId,
    declaration_span: Option<SourceSpan>,
    binding_span: Option<SourceSpan>,
    value_mode: ValueMode,
    mutable: bool,
    items: Vec<ExpressionRpnItem>,
    annotation_type_id: Option<TypeId>,
) -> DeclarationResult<NumericContinuationId> {
    let name = path_fork.component(qualified_name).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "a body-local declaration has no terminal declaration name",
        )
    })?;
    let directed_shape = directed_recipe_shape(
        context,
        type_interner.environment(),
        &items,
        expression_builder,
    )?;
    let recipe = classify_recipe(items, directed_shape);
    let facts = AuthoredBindingFacts {
        name,
        path: qualified_name,
        span: declaration_span,
        binding_span,
        value_mode,
        mutable,
    };
    let binding = context.declare_pending_numeric_binding(facts, recipe)?;
    if let Some(type_id) = annotation_type_id {
        // The declaration's own annotation is one exact receiving constraint on its origin, and it
        // becomes the exact reference shape every read of the binding sees.
        let mut state = context.numeric_state_mut();
        register_binding_annotation(
            &mut state,
            type_interner.environment(),
            binding,
            type_id,
            declaration_span,
        )?;
    }
    let continuation = context.register_numeric_continuation(NumericContinuation::Binding(
        BindingContinuation {
            binding,
            span: binding_span,
            scope: context.scope,
        },
    ))?;
    Ok(continuation)
}

/// The declaration shell has already retained the active statement's initializer tokens.
pub(crate) struct LocalDeclarationFrame {
    syntax: DeclarationSyntax,
    position: usize,
    qualified_name: PathId,
    first_local_definition: usize,
    constant_scope: Option<ScopeContext<()>>,
}

/// Parse a new body-local declaration from the token stream.
///
/// Rejects module-only declaration headers before parsing, then resolves value declarations.
/// Outcome of parsing one body-local declaration.
///
/// WHAT: either a finished declaration, or an eligible numeric binding whose declaration node
///       resumes at the body root through one ordered continuation.
/// WHY: an unannotated numeric initializer has no selected static type yet, so the statement
///      cannot build its declaration node here without defaulting the origin early.
#[allow(
    clippy::large_enum_variant,
    reason = "each outcome is produced once and consumed by its caller, so boxing the Ready arm would add one heap allocation per declaration"
)]
pub(crate) enum NewDeclarationOutcome {
    Ready(ResolvedDeclaration),
    PendingNumeric(NumericContinuationId),
}

#[allow(
    clippy::too_many_arguments,
    reason = "declaration parsing keeps the cursor, symbol, scope and mutable state as separate borrows"
)]
pub(crate) fn new_declaration(
    token_stream: &mut AstCursor,
    symbol_id: StringId,
    context: &mut ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> DeclarationResult<NewDeclarationOutcome> {
    ensure_bindable_name(symbol_id, Some(token_stream.current_span()), string_table)?;

    if is_reserved_builtin_symbol(string_table.resolve(symbol_id)) {
        return Err(names_declarations::invalid_declaration(
            InvalidDeclarationReason::ReservedBuiltinName,
            Some(symbol_id),
            Some(token_stream.current_span()),
        )
        .into());
    }
    // Capture the authored binding-name span before advancing past the name token.
    let binding_span = Some(token_stream.current_span());
    if let Some(diagnostic) =
        context.check_body_binding_visibility(symbol_id, binding_span, string_table)
    {
        return Err(diagnostic.into());
    }

    let (declaration_syntax, qualified_name, first_local_definition, saved_scope) =
        if let Some(DirectiveFrame::LocalDeclaration(saved)) =
            context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::LocalDeclaration(_)))
        {
            token_stream.set_position(saved.position)?;
            (
                saved.syntax,
                saved.qualified_name,
                saved.first_local_definition,
                saved.constant_scope,
            )
        } else {
            token_stream.advance(); // past the name
            let qualified_name = path_fork
                .try_intern_child(context.scope, symbol_id)
                .ok_or_else(token_lexical::logical_path_capacity)?;
            if let Some(error) = misplaced_binding_as(token_stream) {
                return Err(error.into());
            }

            if token_stream.current_tag() == TokenTag::ASSIGN
                && let Some(problem) =
                    misplaced_generic(token_stream, token_stream.position(), context, string_table)?
            {
                return Err(problem.into());
            }
            let mut declaration_cursor = token_stream.declaration_cursor();
            let syntax =
                parse_declaration_syntax(&mut declaration_cursor, symbol_id, string_table, None)?;
            token_stream.set_position(declaration_cursor.position())?;
            (syntax, qualified_name, const_values.value_count(), None)
        };

    let is_compile_time_binding = declaration_syntax.binding_mode.is_compile_time();
    // A bare reference only becomes a value binding after lookup. Report an
    // unresolved RHS at its use instead of guessing a category from the LHS.
    let bare_reference = declaration_syntax.initializer_range.is_some_and(|range| {
        range.len() == 1
            && token_stream
                .canonical_token_ref_at(range.start())
                .is_some_and(|token| token.tag() == TokenTag::SYMBOL)
    });
    let check_name = |strings: &StringTable| {
        validate_identifier_naming(
            symbol_id,
            binding_span,
            IdentifierNamingKind::ValueLike,
            strings,
        )
    };
    if !bare_reference {
        check_name(string_table)?;
    }
    // Completing a local constant must never consume pending bindings from the
    // enclosing body. Keep its own numeric domain across declaration waits.
    let mut constant_scope = is_compile_time_binding.then(|| match saved_scope {
        Some(saved) => saved.resume(context),
        None => context.new_independent_operand_context(),
    });
    let lowered = resolve_declaration_syntax(
        &declaration_syntax,
        qualified_name,
        binding_span,
        Some(token_stream),
        constant_scope.as_mut().unwrap_or(context),
        type_interner,
        expression_builder,
        const_values,
        DeclarationLoweringTables {
            string_table,
            path_fork,
        },
    );
    let lowered = match lowered {
        Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
            wait.frames.push(DirectiveFrame::LocalDeclaration(Box::new(
                LocalDeclarationFrame {
                    syntax: declaration_syntax,
                    position: token_stream.position(),
                    qualified_name,
                    first_local_definition,
                    constant_scope: constant_scope.map(|scope| scope.suspend()),
                },
            )));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        result => result?,
    };
    if bare_reference {
        check_name(string_table)?;
    }
    let mut declaration = match lowered {
        DeclarationLowering::Ready(declaration) => declaration,
        DeclarationLowering::PendingNumeric(continuation) => {
            return Ok(NewDeclarationOutcome::PendingNumeric(continuation));
        }
    };
    // The binding anchor is the declaration-name token captured on entry, not the
    // initializer value span. `resolve_declaration_syntax` leaves it empty for this
    // body-local path; restore the exact anchor here.
    declaration.binding_span = binding_span;
    if is_compile_time_binding && let Some(authored) = declaration.value.initializer() {
        let authored = match constant_fold_initializer(
            authored,
            expression_builder,
            const_values,
            FoldServices::new(
                string_table,
                Some(context),
                Some(context.external_package_registry.as_ref()),
            ),
            type_interner.environment(),
            path_fork,
        )
        .map_err(TemplateError::from)?
        {
            ConstantFoldOutcome::Folded(root) | ConstantFoldOutcome::NotConstant(root) => root,
            ConstantFoldOutcome::Refused { reason, .. } => return Err(reason.into_draft().into()),
        };
        let content = resolve_const_expression_content(
            authored,
            expression_builder,
            const_values,
            type_interner.environment(),
            &*context,
            string_table,
        )?;
        const_values.bind_body_local(declaration.id, content, first_local_definition)?;
        let bound = bound_constant_initializer(
            &declaration,
            authored,
            const_values,
            content,
            expression_builder,
        )?;
        declaration.value = DeclarationValue::Initializer(bound);
    }
    Ok(NewDeclarationOutcome::Ready(ResolvedDeclaration {
        declaration,
        is_compile_time_binding,
        binding_span,
    }))
}

/// Diagnose misplaced metadata before applying value naming. A closure with a
/// body or a longer expression remains the ordinary initializer parser's work.
pub(crate) fn misplaced_generic(
    cursor: &AstCursor,
    assign: usize,
    context: &ScopeContext,
    strings: &mut StringTable,
) -> Result<Option<DiagnosticDraft>, InfrastructureFailure> {
    let rhs = cursor.after_newlines(assign + 1);
    let Some(first) = cursor.token_ref_at(rhs) else {
        return Ok(None);
    };
    let tag = |at| cursor.token_ref_at(at).map(|token| token.tag());
    let limit = match first.tag() {
        TokenTag::SYMBOL
            if matches!(
                tag(rhs + 1),
                None | Some(
                    TokenTag::NEWLINE
                        | TokenTag::TEMPLATE_CLOSE
                        | TokenTag::CLOSE_CURLY
                        | TokenTag::EOF
                )
            ) =>
        {
            if let Some(visibility) = context.file_visibility.as_deref()
                && let Some(name) = cursor.token_string_id_at_in(rhs, strings)?
            {
                if let Some(declaration) = visibility.reusable_generics.get(&name) {
                    return Ok(Some(
                        names_declarations::invalid_declaration(
                            InvalidDeclarationReason::GenericCannotBeCopied,
                            Some(name),
                            Some(first.source_span()),
                        )
                        .with_label(
                            Some(declaration.span),
                            Some(LabelDraftMessage::PreviousDeclaration),
                        ),
                    ));
                }
                classify_named_limit(name, visibility, strings).is_some()
            } else {
                false
            }
        }
        TokenTag::OPEN_CURLY => tag(cursor.after_newlines(rhs + 1)) == Some(TokenTag::CLOSE_CURLY),
        _ => false,
    };
    Ok(limit.then(|| {
        names_declarations::invalid_declaration(
            InvalidDeclarationReason::GenericRequiresFileScope,
            None,
            Some(first.source_span()),
        )
    }))
}

/// Resolve a parsed declaration syntax into a fully typed `Declaration`.
///
/// This is the main lowering path for value declarations.
/// It resolves the declared type annotation, parses the initializer expression,
/// validates type compatibility, and applies contextual coercion.
/// Names the runtime storage position a declaration creates, or `None` when it is a constant.
///
/// Result of lowering one declaration initializer.
///
/// WHAT: a finished declaration, or an eligible numeric binding registered in the current frame
///       and construction domain whose declaration node resumes at the body root.
/// WHY: only a runtime body owns a construction domain; compile-time constant headers always
///       fold at their own boundary and can never return a pending outcome.
#[allow(
    clippy::large_enum_variant,
    reason = "each outcome is produced once and consumed by its caller, so boxing the Ready arm would add one heap allocation per declaration"
)]
pub(crate) enum DeclarationLowering {
    Ready(Declaration),
    PendingNumeric(NumericContinuationId),
}

#[allow(
    clippy::too_many_arguments,
    reason = "declaration lowering keeps the syntax, name, span, owner, scope and mutable state separate"
)]
pub fn resolve_declaration_syntax(
    declaration_syntax: &DeclarationSyntax,
    qualified_name: PathId,
    binding_span: Option<SourceSpan>,
    source_owner: Option<&AstCursor>,
    context: &mut ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    tables: DeclarationLoweringTables<'_>,
) -> DeclarationResult<DeclarationLowering> {
    let DeclarationLoweringTables {
        string_table,
        path_fork,
    } = tables;
    let config_contract = declaration_syntax.config_contract;
    let constant_header = matches!(context.kind, ContextKind::ConstantHeader);
    let has_config_resolution = context.shared.config_resolution.is_some();
    let config_resolution_context = constant_header && has_config_resolution;
    let source_build_config_contract_name = path_fork
        .component(qualified_name)
        .and_then(|name| BuildInputName::new(string_table.resolve(name)).ok());
    let has_source_build_config_contract = context
        .shared
        .source_build_config_contract_names
        .as_ref()
        .is_some_and(|names| {
            source_build_config_contract_name
                .as_ref()
                .is_some_and(|name| names.contains(name))
        });
    let source_build_config_context = constant_header && has_source_build_config_contract;
    if declaration_syntax.config_contract.is_some()
        && (config_resolution_context || source_build_config_context)
        && build_input_type_from_parsed(&declaration_syntax.type_annotation, string_table).is_none()
    {
        return Err(project_config::invalid_config_reason(
            path_fork.component(qualified_name),
            InvalidConfigReason::ConfigQualifierUnsupportedType,
            parsed_type_span(&declaration_syntax.type_annotation),
        )
        .into());
    }
    if let Some(contract) = &declaration_syntax.config_contract
        && !config_resolution_context
        && !source_build_config_context
    {
        return Err(project_config::invalid_config_reason(
            path_fork.component(qualified_name),
            InvalidConfigReason::ConfigQualifierInvalidPlacement,
            Some(contract.marker_span),
        )
        .into());
    }

    // ----------------------------
    //  Validate constant-context constraints
    // ----------------------------
    let value_mode = declaration_syntax.value_mode();
    if declaration_syntax.binding_mode.is_mutable() && context.kind.is_constant_context() {
        return Err(names_declarations::invalid_declaration(
            InvalidDeclarationReason::ConstantCannotBeMutable,
            None,
            declaration_syntax.span,
        )
        .into());
    }

    // A runtime body-local binding is an eligible numeric origin: its initializer keeps
    // literal arithmetic and unresolved origins until the body root has recorded every
    // permitted use. Compile-time constants and non-runtime declaration contexts always
    // fold at this declaration boundary.
    let retain_pending_origin = !declaration_syntax.binding_mode.is_compile_time()
        && config_contract.is_none()
        && !context.kind.is_constant_context();

    // ----------------------------
    //  Resolve declared type
    // ----------------------------

    let resolved_annotation = {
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
                trait_evidence_environment: Some(
                    BoundLookup::in_scope(context, path_fork).at_occurrence(binding_span),
                ),
                visible_trait_names: context
                    .file_visibility
                    .as_ref()
                    .map(|fv| &fv.visible_trait_names),
            })
            .with_active_generic_type_context(context.active_generic_type_context());
        let semantic_type = declaration_syntax.semantic_type();
        resolve_parsed_type_annotation(
            &semantic_type,
            declaration_syntax.span,
            &mut type_resolution_context,
            string_table,
            Some(context),
        )?
    };
    // Declaration-boundary config bootstrap permits required and optional contracts to omit `=`.
    // The config owner validates the contract and supplies a provider/default before the ordinary
    // constant fold; do not force a second initializer parser or invent a placeholder value here.
    if config_resolution_context
        && declaration_syntax.config_contract.is_some()
        && declaration_syntax.initializer_range.is_none()
    {
        return Ok(DeclarationLowering::Ready(Declaration {
            id: qualified_name,
            type_id: resolved_annotation
                .type_id
                .unwrap_or(builtin_type_ids::NONE),
            type_syntax: config_contract
                .as_ref()
                .map(|_| declaration_syntax.semantic_type()),
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::PendingConstant,
            binding_span: None,
            config_contract,
        }));
    }
    if source_build_config_context && declaration_syntax.config_contract.is_some() {
        let name = path_fork.component(qualified_name).unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "source $config declaration has no terminal declaration name"
            )
        });
        let name_text = string_table.resolve(name);
        let input_name = BuildInputName::new(name_text).map_err(|_| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("source $config declaration has invalid build-input name '{name_text}'"),
            )
        })?;
        let config_span = declaration_syntax
            .config_contract
            .as_ref()
            .map_or(declaration_syntax.span, |contract| {
                Some(contract.marker_span)
            });
        let resolved = context
            .shared
            .source_build_config_values
            .as_ref()
            .and_then(|values| values.get(&input_name))
            .ok_or_else(|| {
                project_config::invalid_config_reason(
                    Some(name),
                    crate::compiler_frontend::compiler_messages::InvalidConfigReason::MissingConfigInput,
                    config_span,
                )
            })?;
        let value = expression_for_resolved_build_config_value(
            resolved,
            config_span,
            type_interner,
            expression_builder,
            const_values,
            string_table,
        )?;
        return Ok(DeclarationLowering::Ready(Declaration {
            id: qualified_name,
            type_id: expression_builder
                .view_owned(value)?
                .require_single(ValueReceiverContext::Declaration)?,
            type_syntax: None,
            value_mode: expression_builder.view_owned(value)?.value_mode(),
            value: DeclarationValue::Initializer(value.id()),
            binding_span: None,
            config_contract,
        }));
    }
    let mut initializer_stream = declaration_initializer_stream(
        source_owner,
        declaration_syntax.initializer_range,
        declaration_syntax.span,
    )?;

    let parsed_initializer = {
        // Keep the canonical annotation TypeId beside the expression so
        // compatibility and coercion use the semantic identity directly.
        //
        // Pass parse-time context only where syntax requires it, such as
        // `none` and empty collection literals. Other expressions resolve
        // their natural type before this declaration boundary validates and
        // coerces them.
        let declared_type_id = resolved_annotation.type_id;
        let mut expression_type = declared_type_id
            .map(|type_id| parse_expectation_for_type_id(type_id, type_interner.environment()))
            .unwrap_or(ExpectedType::Infer);
        let mut cast_target_context = declared_type_id
            .map(|type_id| {
                cast_target_context_for_type_id(
                    type_id,
                    type_interner.environment(),
                    string_table,
                    &*path_fork,
                )
            })
            .unwrap_or(CastTargetContext::None);

        // The declaration owns its initializer's receiving context. An annotation is the
        // only expected type. An omitted annotation infers one value from the initializer
        // and never borrows an enclosing receiver's types, such as an outer value block's
        // target or the function's result slots.
        let expression_expected_results =
            declared_type_id.map_or_else(Vec::new, |type_id| vec![type_id]);
        let mut expression_context = context.new_child_expression(expression_expected_results);

        // Body-local compile-time constants need the same constant-reference rules
        // as top-level constants, but top-level header constants must keep their
        // stronger `ConstantHeader` context for const-record coercion.
        if declaration_syntax.binding_mode.is_compile_time() && !context.kind.is_constant_context()
        {
            expression_context.kind = ContextKind::Constant;
            expression_context.mark_local_const_initializer(context);
            if context.in_const_initializer_body() {
                // An explicit local constant is itself a mandatory declaration, not an
                // operand of the selected branch.
                expression_context.close_const_initializer_body();
            } else if context.is_const_body() && context.has_active_declaration_schedule() {
                // The enclosing executable is unfinished. Only this declaration's
                // independent initializer joins the scheduler, not interpreted body calls.
                expression_context.schedule_declaration_calls();
            } else if context.has_const_functions() {
                // Ordinary bodies already have the complete executable registry.
                // Keep calls typed until the whole initializer can select them.
                expression_context.retain_declaration_calls();
            }
        } else {
            expression_context.kind = context.kind.clone();
        }
        if constant_header && initializer_stream.current_tag() == TokenTag::IF {
            expression_context.open_const_initializer_body();
        }

        let local_constant_resume = expression_context
            .directive_frame_if(|frame| matches!(frame, DirectiveFrame::LocalConstant(..)));
        let resuming_local_constant = local_constant_resume.is_some();
        let expression = if let Some(DirectiveFrame::LocalConstant(value, position)) =
            local_constant_resume
        {
            initializer_stream.set_position(position)?;
            value
        } else if let Some(DirectiveFrame::NumericInitializer(saved, position)) = expression_context
            .directive_frame_if(|frame| matches!(frame, DirectiveFrame::NumericInitializer(..)))
        {
            expression_context = saved.resume(&expression_context);
            initializer_stream.set_position(position)?;
            DirectiveFrame::retain(
                complete_numeric_initializer(
                    None,
                    DeferredExpressionServices {
                        context: &expression_context,
                        type_interner,
                        expression_builder,
                        const_values,
                        string_table,
                        path_fork,
                    },
                ),
                || DirectiveFrame::NumericInitializer(saved, position),
            )?
        } else if let Some(value_block_result) = try_parse_value_block_at_receiver(
            &mut initializer_stream,
            &expression_context,
            type_interner,
            expression_builder,
            const_values,
            &expression_context.expected_result_type_ids,
            ValueReceiverKind::Declaration,
            string_table,
            path_fork,
        ) {
            match value_block_result {
                Ok(ParsedReceiverValue::Complete(expression)) => expression,
                // Keep the authored block until its numeric dependencies finish. A module
                // constant completes its independent initializer here. A body-local runtime
                // binding registers a continuation with its body root; other positions reject
                // the deferral rather than dropping retained bodies.
                Ok(ParsedReceiverValue::Retained(retained)) if constant_header => {
                    let deferral = retained.into_deferral(&value_mode).take_numeric_deferral(
                        "the value-block initializer of a module constant",
                    )?;
                    DirectiveFrame::retain(
                        complete_numeric_initializer(
                            Some(deferral),
                            DeferredExpressionServices {
                                context: &expression_context,
                                type_interner,
                                expression_builder,
                                const_values,
                                string_table,
                                path_fork,
                            },
                        ),
                        || {
                            DirectiveFrame::NumericInitializer(
                                Box::new(expression_context.suspend()),
                                initializer_stream.position(),
                            )
                        },
                    )?
                }
                Ok(ParsedReceiverValue::Retained(retained)) => {
                    let deferral = retained.into_deferral(&value_mode);
                    if !retain_pending_origin {
                        return Err(deferral.reject_at_boundary_without_numeric_retention(
                            "the value-block initializer of a body-local declaration",
                        ));
                    }
                    let deferral = deferral.take_numeric_deferral(
                        "the value-block initializer of a body-local declaration",
                    )?;
                    ensure_initializer_stream_ends(&mut initializer_stream, string_table)?;
                    let continuation = register_pending_declaration(
                        context,
                        type_interner,
                        expression_builder,
                        path_fork,
                        qualified_name,
                        declaration_syntax.span,
                        binding_span,
                        value_mode.to_owned(),
                        declaration_syntax.binding_mode.is_mutable(),
                        deferral.items,
                        declared_type_id,
                    )?;
                    return Ok(DeclarationLowering::PendingNumeric(continuation));
                }
                Ok(ParsedReceiverValue::NeedsSlotInference { .. }) => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "a declaration initializer receiver knows its slot types; a value \
                             block cannot ask for slot inference",
                    )
                    .into());
                }
                Err(error) => {
                    return Err(error.reject_at_boundary_without_numeric_retention(
                        "the value-block initializer of a body-local declaration",
                    ));
                }
            }
        } else {
            let mut input = ExpressionParseInput::ordinary(
                ExpressionParseResources {
                    token_stream: &mut initializer_stream,
                    scope_context: &expression_context,
                    type_interner,
                    expression_builder,
                    const_values,
                    expected_type: &mut expression_type,
                    cast_target_context: &mut cast_target_context,
                    value_mode: &value_mode,
                    string_table,
                    path_fork,
                },
                false,
            )
            .with_mismatch_context(TypeMismatchContext::Declaration);
            if declaration_syntax.binding_mode.is_compile_time() && config_contract.is_none() {
                input.stored_template_use = if declared_type_id.is_some() {
                    StoredTemplateUse::ANNOTATED_CONSTANT_INITIALIZER
                } else {
                    StoredTemplateUse::CONSTANT_COMPOSITION
                };
            }
            let required_initializer =
                constant_header || declaration_syntax.binding_mode.is_compile_time();
            if required_initializer || retain_pending_origin {
                input = input.with_numeric_deferral_owner();
                if declared_type_id.is_none() {
                    // A constant finishes here. Only a body binding can receive
                    // further constraints after this initializer.
                    input.numeric_retention = if required_initializer {
                        NumericFragmentRetention::InferredConstant
                    } else {
                        NumericFragmentRetention::AllPending
                    };
                }
            }
            match create_expression_with_trailing_newline_policy(input) {
                Ok(expression) => expression,
                Err(error) => {
                    if required_initializer
                        && matches!(error, ExpressionParseError::NumericDeferral(_))
                    {
                        let deferral = error
                            .take_numeric_deferral("a compile-time declaration initializer")?;
                        DirectiveFrame::retain(
                            complete_numeric_initializer(
                                Some(deferral),
                                DeferredExpressionServices {
                                    context: &expression_context,
                                    type_interner,
                                    expression_builder,
                                    const_values,
                                    string_table,
                                    path_fork,
                                },
                            ),
                            || {
                                DirectiveFrame::NumericInitializer(
                                    Box::new(expression_context.suspend()),
                                    initializer_stream.position(),
                                )
                            },
                        )?
                    } else {
                        if !retain_pending_origin {
                            // A compile-time or otherwise non-runtime initializer folds at this
                            // declaration boundary; it can never retain an unresolved numeric
                            // origin, and the boundary names the rejected position.
                            return Err(error.reject_at_boundary_without_numeric_retention(
                                "a compile-time or non-runtime declaration initializer",
                            ));
                        }
                        let deferral = error
                            .take_numeric_deferral("the initializer of a body-local declaration")?;
                        ensure_initializer_stream_ends(&mut initializer_stream, string_table)?;
                        let continuation = register_pending_declaration(
                            context,
                            type_interner,
                            expression_builder,
                            path_fork,
                            qualified_name,
                            declaration_syntax.span,
                            binding_span,
                            value_mode.to_owned(),
                            declaration_syntax.binding_mode.is_mutable(),
                            deferral.items,
                            declared_type_id,
                        )?;
                        return Ok(DeclarationLowering::PendingNumeric(continuation));
                    }
                }
            }
        };

        let expression = if declaration_syntax.binding_mode.is_compile_time()
            && expression_context.is_local_const_initializer()
            && has_deferred_required_call(expression.id(), expression_builder, &expression_context)?
        {
            // Only a local `#` waits for dependencies introduced by omitted fields. The
            // enclosing executable's ordinary calls are not declaration-time directives.
            if !resuming_local_constant && expression_context.schedules_required_calls() {
                let callees = required_const_dependencies(
                    expression.id(),
                    expression_builder,
                    &expression_context,
                    path_fork,
                )?;
                return Err(DirectiveWait::for_operand(
                    callees,
                    DirectiveFrame::LocalConstant(expression, initializer_stream.position()),
                ));
            }
            complete_required_const_calls(
                &expression_context,
                expression,
                type_interner.environment(),
                expression_builder,
                const_values,
                string_table,
                path_fork,
            )?
        } else {
            expression
        };

        if config_resolution_context && declaration_syntax.config_contract.is_some() {
            // Config bootstrap validates the authored fallback itself. Do not let the
            // declaration's explicit annotation coerce or reject the fallback first, because
            // an explicit provider must not mask a malformed authored default.
            expression
        } else if let Some(declared_type_id) = declared_type_id {
            // This is an explicit typed boundary: apply ordinary contextual coercions in
            // one shared path.
            coerce_expression_to_explicit_type_boundary(
                expression,
                declared_type_id,
                type_interner.environment(),
                TypeMismatchContext::Declaration,
                expression_builder,
            )?
        } else {
            expression
        }
    }
    .id();

    expression_builder
        .view(parsed_initializer)?
        .require_single(ValueReceiverContext::Declaration)?;

    // Module value blocks keep their checked bodies until the declaration scheduler has made
    // the required callees ready. Ordinary initializers still use the expression constness check.
    if declaration_syntax.binding_mode.is_compile_time()
        && !(constant_header
            && is_const_value_block(expression_builder.view(parsed_initializer)?.operation()))
        && !has_deferred_required_call(parsed_initializer, expression_builder, context)?
        && !initializer_is_compile_time_constant(
            expression_builder.view(parsed_initializer)?,
            context,
            expression_builder,
            const_values,
            path_fork,
        )?
    {
        return Err(choices_control_flow::compile_time_evaluation_error(
            CompileTimeEvaluationErrorReason::ConstantInitializerNotFoldable,
            path_fork.component(qualified_name),
            declaration_syntax.span,
        )
        .into());
    }

    // Defensive: ensure the initializer parser consumed all tokens.
    // If tokens remain, the parser stopped early (e.g. a newline broke the
    // expression before it was complete). This prevents silent truncation.
    initializer_stream.skip_newlines();
    if initializer_stream.current_tag() == TokenTag::ELSE
        && type_interner
            .environment()
            .option_inner_type(
                expression_builder
                    .view(parsed_initializer)?
                    .value_type_id()?,
            )
            .is_some()
    {
        return Err(choices_control_flow::invalid_fallible_handling(
            InvalidFallibleHandlingReason::DirectOptionFallbackSyntax,
            Some(initializer_stream.current_span()),
        )
        .into());
    }

    ensure_initializer_stream_ends(&mut initializer_stream, string_table)?;

    // Reject immutable bindings initialized with an empty fixed collection literal.
    // Mutable bindings are allowed because the collection may be filled later.
    if !value_mode.is_mutable()
        && let Some(type_id) = resolved_annotation.type_id
    {
        let env = type_interner.environment();
        if env.collection_fixed_capacity(type_id).is_some()
            && let ExpressionOperationView::Collection(items) =
                expression_builder.view(parsed_initializer)?.operation()
            && items.len() == 0
        {
            return Err(calls_data::invalid_collection_type(
                InvalidCollectionTypeReason::EmptyImmutableFixedCollection,
                expression_builder.view(parsed_initializer)?.span(),
            )
            .into());
        }
    }

    ast_log!("Created new ", Cyan #value_mode);
    Ok(DeclarationLowering::Ready(Declaration {
        id: qualified_name,
        type_id: expression_builder
            .view(parsed_initializer)?
            .value_type_id()?,
        // Only AST config resolution reads a constant's retained annotation.
        type_syntax: config_contract
            .as_ref()
            .filter(|_| config_resolution_context)
            .map(|_| declaration_syntax.semantic_type()),
        value_mode,
        value: DeclarationValue::Initializer(parsed_initializer),
        binding_span: None,
        config_contract,
    }))
}

/// Requires a declaration initializer to end after its single expression.
///
/// WHAT: skips trailing newlines and diagnoses unconsumed source at the declaration boundary.
/// WHY: the expression parser stops at a token it cannot continue with, so every declaration
///      boundary checks the remaining tokens, including when numeric completion is deferred.
fn ensure_initializer_stream_ends(
    initializer_stream: &mut AstCursor<'_>,
    string_table: &mut StringTable,
) -> DeclarationResult<()> {
    initializer_stream.skip_newlines();
    if initializer_stream.current_tag() != TokenTag::EOF {
        if let Some(diagnostic) = same_line_scope_sibling(initializer_stream) {
            return Err(diagnostic.into());
        }
        let found = initializer_stream
            .current_diagnostic_token(string_table)
            .map_err(|error| {
                InfrastructureFailure::malformed_token_projection(
                    "declaration initializer diagnostic",
                    error,
                )
            })?
            .unwrap_or_else(|| DiagnosticToken::from_static_tag(initializer_stream.current_tag()));
        return Err(token_lexical::unexpected_token_from_tag(
            found,
            Some(initializer_stream.current_span()),
        )
        .into());
    }
    Ok(())
}

/// Build the bounded parser cursor for a declaration initializer.
///
/// Source-owned ranges stay on the canonical `AstCursor` view. A missing owner is an
/// invariant failure: every declaration initializer is parsed through a nested canonical cursor.
fn declaration_initializer_stream<'tokens>(
    source_owner: Option<&AstCursor<'tokens>>,
    initializer_range: Option<TokenRange>,
    declaration_span: Option<SourceSpan>,
) -> DeclarationResult<AstCursor<'tokens>> {
    let range = initializer_range.ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "declaration initializer range is missing",
        )
    })?;
    let eof_span = declaration_span
        .map(SourceSpan::local)
        .unwrap_or_else(LocalSpan::source_start);

    let source_owner = source_owner.ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "declaration initializer has no canonical source owner",
        )
    })?;
    let cursor = source_owner.nested_cursor(range).map_err(|error| {
        ExpressionParseError::from(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!("declaration initializer range cursor construction failed: {error:?}"),
        ))
    })?;
    let source_id = cursor.source_id();
    Ok(cursor.with_synthetic_eof_span(SourceSpan::new(source_id, eof_span)))
}
#[cfg(test)]
#[path = "tests/declaration_tests.rs"]
mod declaration_tests;
