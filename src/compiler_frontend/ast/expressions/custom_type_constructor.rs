//! Construction of named and contextually received Custom Types.
//!
//! The same ordered field view, argument parser and finisher serve common fields and a selected
//! payload. Numeric-dependent arguments retain their routing and resume without parsing again.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::DeclarationValue;
use crate::compiler_frontend::ast::const_eval::{
    ConstantFoldOutcome, FoldServices, constant_fold_initializer,
};
use crate::compiler_frontend::ast::const_values::binding::resolve_const_expression_content;
use crate::compiler_frontend::ast::const_values::resolver::classify_template_from_effective_tir;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::call_argument::CallArgument;
use crate::compiler_frontend::ast::expressions::call_arguments::{
    CallArgumentSyntax, ParsedCallArguments, parse_call_arguments_typed_with_numeric_retention,
};
use crate::compiler_frontend::ast::expressions::call_validation::{
    CallArgumentResolutionContext, CallDiagnosticContext, CallDiagnosticName,
    ExpectedParameterType, ParameterDefault, ParameterExpectation,
    expectations_from_constructor_fields, resolve_constructor_arguments,
};
use crate::compiler_frontend::ast::expressions::constructor_views::{
    ConstructorField, ConstructorFieldViews, ParsedConstructorExpression,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression::ChoiceConstructInput;
use crate::compiler_frontend::ast::expressions::expression_rpn::ExpressionRpnItem;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ConstructorField as CompletedConstructorField, ExpressionOperationView,
    OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::generic_nominal_inference::{
    GenericNominalConstructorContext, GenericNominalConstructorInput,
    GenericNominalConstructorSeed, infer_generic_nominal_constructor,
    seed_generic_nominal_constructor,
};
use crate::compiler_frontend::ast::expressions::generic_nominal_retention::DeferredGenericNominalCall;
use crate::compiler_frontend::ast::generic_functions::GenericRequestSlot;
use crate::compiler_frontend::ast::generic_functions::numeric_origins::{
    GenericNominalShapeInput, link_generic_nominal_result_shape,
};
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredCall, DeferredCallArgument, DeferredExpressionCompletion, DeferredExpressionServices,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    ChoiceVariantSeparatorGap, CompileTimeEvaluationErrorReason, CompilerStage, DiagnosticToken,
    InvalidChoiceVariantReason,
};
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::value_mode::ValueMode;

/// The cursor starts at the named binding, contextual `::`, or anonymous opening parenthesis.
#[derive(Clone, Copy)]
pub(crate) enum CustomConstructorSyntax {
    Named { receiver: Option<TypeId> },
    ContextualVariant,
    Anonymous,
}

pub(crate) struct CustomConstructorInput {
    pub(crate) type_id: TypeId,
    pub(crate) nominal_path: PathId,
    pub(crate) diagnostic_name: CallDiagnosticName<'static>,
    pub(crate) value_mode: ValueMode,
    pub(crate) syntax: CustomConstructorSyntax,
}

/// The selected representation is retained with its ordered common-plus-payload view.
#[derive(Debug, Clone, Copy)]
pub(crate) enum CustomConstructorTarget {
    Fields,
    Variant {
        index: usize,
        name: StringId,
        span: Option<SourceSpan>,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct CustomConstructor {
    pub(crate) fields: Option<Vec<ConstructorField>>,
    pub(crate) nominal_path: PathId,
    pub(crate) declared_type_id: TypeId,
    pub(crate) target: CustomConstructorTarget,
    pub(crate) value_mode: ValueMode,
    pub(crate) enforce_constant_context: bool,
}

#[allow(
    clippy::too_many_arguments,
    reason = "construction borrows the parser's independent semantic stores"
)]
pub(super) fn parse_custom_constructor(
    token_stream: &mut AstCursor,
    input: CustomConstructorInput,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> Result<ParsedConstructorExpression, ExpressionParseError> {
    let CustomConstructorInput {
        type_id,
        nominal_path,
        diagnostic_name,
        value_mode,
        syntax,
    } = input;
    let start_position = token_stream.position();
    let constructor_span = Some(token_stream.current_span());
    let environment = type_interner.environment();
    let variants = environment.variants_for(type_id).unwrap_or(&[]);
    let shell_variants = context
        .choice_variant_shells_by_path
        .as_ref()
        .and_then(|shells| shells.get(&nominal_path));
    let has_variants =
        !variants.is_empty() || shell_variants.is_some_and(|shells| !shells.is_empty());
    if matches!(syntax, CustomConstructorSyntax::Named { .. }) {
        token_stream.advance();
    }
    let selecting_variant = matches!(syntax, CustomConstructorSyntax::ContextualVariant)
        || (matches!(syntax, CustomConstructorSyntax::Named { .. })
            && token_stream.current_tag() == TokenTag::DOUBLE_COLON);
    let choice_name = if selecting_variant {
        match (syntax, diagnostic_name) {
            (CustomConstructorSyntax::ContextualVariant, _) => None,
            (CustomConstructorSyntax::Named { .. }, CallDiagnosticName::Interned(name)) => {
                Some(name)
            }
            _ => context.visible_name_for_declaration(
                &nominal_path,
                path_fork.component(nominal_path),
                string_table,
            ),
        }
    } else {
        None
    };
    if selecting_variant && !has_variants {
        return Err(choices_control_flow::invalid_choice_variant(
            InvalidChoiceVariantReason::FieldOnlyQualifier,
            path_fork.component(nominal_path),
            None,
            vec![],
            Some(token_stream.current_span()),
        )
        .into());
    }
    if !selecting_variant && has_variants {
        return Err(choices_control_flow::invalid_choice_variant(
            InvalidChoiceVariantReason::MissingVariant,
            path_fork.component(nominal_path),
            None,
            vec![],
            constructor_span,
        )
        .into());
    }

    let target = if selecting_variant {
        let gap = token_stream.current_choice_variant_separator_gap();
        let gap = if matches!(syntax, CustomConstructorSyntax::ContextualVariant) {
            match gap {
                Some(ChoiceVariantSeparatorGap::Before) | None => None,
                Some(ChoiceVariantSeparatorGap::Both | ChoiceVariantSeparatorGap::After) => {
                    Some(ChoiceVariantSeparatorGap::After)
                }
            }
        } else {
            gap
        };
        if let Some(gap) = gap {
            return Err(token_lexical::invalid_choice_variant_spacing(
                gap,
                Some(token_stream.current_span()),
            )
            .into());
        }
        token_stream.advance();
        let span = Some(token_stream.current_span());
        if token_stream.current_tag() != TokenTag::SYMBOL {
            let found = token_stream
                .current_diagnostic_token(string_table)
                .map_err(|error| {
                    InfrastructureFailure::malformed_token_projection(
                        "custom variant diagnostic",
                        error,
                    )
                })?
                .unwrap_or_else(|| DiagnosticToken::from_static_tag(token_stream.current_tag()));
            return Err(token_lexical::unexpected_token_from_tag(found, span).into());
        }
        let name = token_stream
            .current_string_id_in(string_table)?
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "variant symbol has no string payload",
                )
            })?;
        let index = variants
            .iter()
            .position(|variant| variant.name == name)
            .or_else(|| {
                shell_variants
                    .and_then(|shells| shells.iter().position(|variant| variant.id == name))
            });
        let Some(index) = index else {
            let available = if variants.is_empty() {
                shell_variants
                    .map(|shells| shells.iter().map(|variant| variant.id).collect())
                    .unwrap_or_default()
            } else {
                variants.iter().map(|variant| variant.name).collect()
            };
            return Err(choices_control_flow::invalid_choice_variant(
                InvalidChoiceVariantReason::UnknownVariant,
                choice_name,
                Some(name),
                available,
                span,
            )
            .into());
        };
        token_stream.advance();
        CustomConstructorTarget::Variant { index, name, span }
    } else {
        CustomConstructorTarget::Fields
    };
    let diagnostic_name = match target {
        CustomConstructorTarget::Fields => diagnostic_name,
        CustomConstructorTarget::Variant { name, .. } => CallDiagnosticName::ChoiceVariant {
            choice_name,
            variant_name: name,
        },
    };
    let variant = match target {
        CustomConstructorTarget::Fields => None,
        CustomConstructorTarget::Variant { index, .. } => Some(index),
    };
    let fields = ConstructorFieldViews::new(
        context,
        type_interner.environment(),
        nominal_path,
        type_id,
        variant,
    );
    // Complete exact field contracts (bound aliases and capacities) before typing any operand
    // or seeding generic constructor state against provisional shell types.
    if fields.has_provisional_types()
        && context.lookups.is_none()
        && context.has_active_declaration_schedule()
    {
        token_stream.set_position(start_position)?;
        return Err(
            crate::compiler_frontend::ast::directive_wait::DirectiveWait::for_fact(
                crate::compiler_frontend::ast::module_ast::scope_context::RequiredFact::Shape(
                    nominal_path,
                ),
                constructor_span,
            ),
        );
    }
    let has_parentheses = token_stream.current_tag() == TokenTag::OPEN_PARENTHESIS;
    if let CustomConstructorTarget::Variant { name, span, .. } = target {
        if fields.is_empty() && has_parentheses {
            let reason = if token_stream.peek_next_tag() == Some(TokenTag::CLOSE_PARENTHESIS) {
                InvalidChoiceVariantReason::UnitVariantWithParentheses
            } else {
                InvalidChoiceVariantReason::UnitVariantAsConstructor
            };
            return Err(choices_control_flow::invalid_choice_variant(
                reason,
                choice_name,
                Some(name),
                vec![],
                span,
            )
            .into());
        }
        if !fields.is_empty() && !has_parentheses {
            return Err(choices_control_flow::invalid_choice_variant(
                InvalidChoiceVariantReason::VariantMissingParentheses,
                choice_name,
                Some(name),
                vec![],
                span,
            )
            .into());
        }
    }
    let generic = match type_interner.environment().get(type_id) {
        Some(TypeDefinition::GenericInstance(_)) => type_interner
            .environment()
            .contains_generic_parameter(type_id),
        _ => context
            .generic_declarations_by_path
            .as_ref()
            .is_some_and(|all| all.contains_key(&nominal_path)),
    };
    fields.record_views();
    let mut expectations = expectations_from_constructor_fields(fields.iter(), path_fork);
    let constructor = CustomConstructor {
        fields: None,
        nominal_path,
        declared_type_id: type_id,
        target,
        value_mode,
        enforce_constant_context: context.kind.is_constant_context(),
    };
    let seed = if generic {
        Some(seed_generic_nominal_constructor(
            GenericNominalConstructorContext {
                nominal_path: &nominal_path,
                diagnostic_name,
                span: constructor_span,
            },
            match &syntax {
                CustomConstructorSyntax::Named {
                    receiver: Some(receiver),
                } => std::slice::from_ref(receiver),
                CustomConstructorSyntax::Anonymous | CustomConstructorSyntax::ContextualVariant => {
                    std::slice::from_ref(&type_id)
                }
                _ => &context.expected_result_type_ids,
            },
            type_interner.environment(),
            string_table,
        )?)
    } else {
        None
    };
    if let Some(seed) = &seed {
        seed.bind_parse_expectations(
            &mut expectations,
            type_interner.environment_mut_for_derived_types(),
        );
    }
    let arguments = if has_parentheses {
        let argument_syntax = if matches!(syntax, CustomConstructorSyntax::Anonymous) {
            CallArgumentSyntax::AnonymousCustom
        } else {
            CallArgumentSyntax::Constructor {
                callee_name: diagnostic_name,
            }
        };
        parse_call_arguments_typed_with_numeric_retention(
            token_stream,
            context,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            &expectations,
            argument_syntax,
            path_fork,
        )?
    } else {
        ParsedCallArguments::Ready(Vec::new())
    };
    // An open hidden instance inherits every parent parameter, including parameters its own
    // fields cannot solve. Keep its parsed arguments until the parent selects those parameters.
    let defer_hidden = generic
        && type_interner
            .environment()
            .is_anonymous_custom_type(type_id)
        && type_interner
            .environment()
            .contains_generic_parameter(type_id);
    let arguments = match arguments {
        ParsedCallArguments::Ready(arguments) if defer_hidden => ParsedCallArguments::Retained(
            arguments
                .into_iter()
                .map(|argument| DeferredCallArgument::Ready(argument.map_value(OwnedExpr::id)))
                .collect(),
        ),
        other => other,
    };
    match arguments {
        ParsedCallArguments::Ready(arguments) => {
            let value = if let Some(seed) = seed {
                complete_generic_custom_instance(
                    &nominal_path,
                    diagnostic_name,
                    &constructor,
                    constructor_span,
                    seed,
                    arguments,
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    path_fork,
                    string_table,
                )?
            } else {
                finish_custom_constructor(
                    &constructor,
                    type_id,
                    diagnostic_name,
                    &expectations,
                    constructor_span,
                    arguments,
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    path_fork,
                    string_table,
                )?
            };
            Ok(ParsedConstructorExpression::Value(value))
        }
        ParsedCallArguments::Retained(arguments) => {
            let operand = if let Some(seed) = seed {
                // Numeric linking and later argument completion mutate the interner while
                // reading declared slots, so only the retained lane owns this snapshot.
                let mut constructor = constructor;
                constructor.fields = Some(
                    ConstructorFieldViews::new(
                        context,
                        type_interner.environment(),
                        nominal_path,
                        type_id,
                        variant,
                    )
                    .iter()
                    .collect(),
                );
                let result_shape = link_generic_nominal_result_shape(GenericNominalShapeInput {
                    nominal_path: &nominal_path,
                    diagnostic_name,
                    declared_fields: constructor
                        .fields
                        .as_deref()
                        .expect("generic constructors retain declared slots"),
                    arguments: &arguments,
                    seeded_bindings: seed.bindings(),
                    allow_open_inherited: defer_hidden,
                    context,
                    type_interner,
                    expression_builder,
                    string_table,
                    call_span: constructor_span,
                })?;
                // Numeric completion can run outside the constructor's authored scope.
                // Reserve its proof position and handler owner alongside deferred calls.
                let mut seed = seed;
                if !context.generic_template_validation && !context.is_const_body() {
                    let mut ledger = context
                        .shared
                        .generic_function_instantiation_requests
                        .borrow_mut();
                    seed.demand_slot = Some(ledger.len());
                    ledger.push(GenericRequestSlot::DeferredNominal {
                        catch_scope: context.catch_scope,
                        demands: Vec::new(),
                    });
                }
                DeferredGenericNominalCall {
                    nominal_path,
                    diagnostic_name,
                    seed,
                    arguments,
                    result_shape,
                    call_span: constructor_span,
                    constructor,
                }
                .into_pending_operand()
            } else {
                ExpressionRpnItem::PendingNumericCall {
                    call: Box::new(DeferredCall::Custom(Box::new(DeferredCustomCall {
                        constructor,
                        type_id,
                        diagnostic_name,
                        expectations,
                        arguments,
                        span: constructor_span,
                    }))),
                    span: constructor_span,
                }
            };
            Ok(ParsedConstructorExpression::RetainedOperand(operand))
        }
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "completion shares the parser's semantic stores"
)]
pub(crate) fn complete_generic_custom_instance(
    nominal_path: &PathId,
    diagnostic_name: CallDiagnosticName<'static>,
    constructor: &CustomConstructor,
    span: Option<SourceSpan>,
    seed: GenericNominalConstructorSeed,
    arguments: Vec<CallArgument<OwnedExpr>>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> Result<OwnedExpr, ExpressionParseError> {
    let variant = match constructor.target {
        CustomConstructorTarget::Fields => None,
        CustomConstructorTarget::Variant { index, .. } => Some(index),
    };
    let inference = infer_generic_nominal_constructor(
        GenericNominalConstructorInput {
            context: GenericNominalConstructorContext {
                nominal_path,
                diagnostic_name,
                span,
            },
            declared_type_id: constructor.declared_type_id,
            variant,
            expression_span: match constructor.target {
                CustomConstructorTarget::Fields => span,
                CustomConstructorTarget::Variant { span, .. } => span,
            },
            raw_args: &arguments,
            expression_builder,
        },
        seed,
        context,
        type_interner,
        string_table,
        path_fork,
    )?;
    let variant = match constructor.target {
        CustomConstructorTarget::Fields => None,
        CustomConstructorTarget::Variant { index, .. } => Some(index),
    };
    let fields = ConstructorFieldViews::new(
        context,
        type_interner.environment(),
        constructor.nominal_path,
        constructor.declared_type_id,
        variant,
    );
    let mut expectations = expectations_from_constructor_fields(fields.iter(), path_fork);
    let environment = type_interner.environment_mut_for_derived_types();
    for expectation in &mut expectations {
        // Constructor views always create known type expectations.
        let ExpectedParameterType::Known(type_id) = &mut expectation.expected_type else {
            unreachable!("constructor field expectations have known types");
        };
        *type_id = environment.substitute_type_id(*type_id, inference.bindings.replacement_map());
    }
    finish_custom_constructor(
        constructor,
        inference.instance_type_id,
        diagnostic_name,
        &expectations,
        span,
        arguments,
        context,
        type_interner,
        expression_builder,
        const_values,
        path_fork,
        string_table,
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "finishing shares the parser's semantic stores"
)]
fn finish_custom_constructor(
    constructor: &CustomConstructor,
    type_id: TypeId,
    diagnostic_name: CallDiagnosticName<'static>,
    expectations: &[ParameterExpectation],
    span: Option<SourceSpan>,
    arguments: Vec<CallArgument<OwnedExpr>>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> Result<OwnedExpr, ExpressionParseError> {
    let diagnostics = match constructor.target {
        CustomConstructorTarget::Fields => {
            CallDiagnosticContext::struct_constructor(diagnostic_name)
        }
        CustomConstructorTarget::Variant { .. } => {
            CallDiagnosticContext::choice_constructor(diagnostic_name)
        }
    };
    let type_check = type_interner.type_check_context();
    let variant = match constructor.target {
        CustomConstructorTarget::Fields => None,
        CustomConstructorTarget::Variant { index, .. } => Some(index),
    };
    let borrowed_fields = ConstructorFieldViews::new(
        context,
        type_check.type_environment,
        constructor.nominal_path,
        constructor.declared_type_id,
        variant,
    );
    let mut missing_name = |slot: usize, strings: &mut StringTable| {
        let field = borrowed_fields.get(slot)?;
        let all = context.resolved_struct_fields_by_path.as_ref()?;
        let mut current = field.name;
        let mut parts = vec![path_fork.component(current)?];
        // Declaration-owned inline paths form a finite tree. The map size also bounds a
        // malformed cycle without performing any requiredness search on successful calls.
        for _ in 0..all.len() {
            if context
                .choice_variant_shells_by_path
                .as_ref()
                .and_then(|variants| variants.get(&current))
                .is_some_and(|variants| !variants.is_empty())
            {
                break;
            }
            let Some(children) = all.get(&current) else {
                break;
            };
            let Some(child) = children
                .iter()
                .find(|child| matches!(child.value, DeclarationValue::Absent))
            else {
                break;
            };
            current = child.id;
            parts.push(path_fork.component(current)?);
        }
        if parts.len() == 1 {
            return None;
        }
        let name = parts
            .iter()
            .map(|part| strings.resolve(*part))
            .collect::<Vec<_>>()
            .join(".");
        Some(strings.intern(&name))
    };
    let arguments = resolve_constructor_arguments(
        diagnostics,
        arguments,
        expectations,
        span,
        CallArgumentResolutionContext {
            string_table,
            path_fork,
            type_environment: type_check.type_environment,
            expression_builder,
            const_values,
            compatibility_cache: type_check.compatibility_cache,
        },
        &mut missing_name,
    )?;
    // Install slot identities in the output before folding can mutate the interner. This reuses
    // the required output allocation rather than retaining a second merged field snapshot.
    let mut fields = Vec::with_capacity(expectations.len());
    for (slot, argument) in arguments.into_iter().enumerate() {
        let field = borrowed_fields
            .get(slot)
            .expect("validated constructor arguments match the selected slots");
        fields.push(CompletedConstructorField {
            name: field.name,
            authored_ordinal: argument.authored_ordinal,
            slot: u32::try_from(slot).map_err(|_| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "constructor field slot exceeds u32",
                )
            })?,
            value: argument.value,
        });
    }
    for (slot, field) in fields.iter_mut().enumerate() {
        let mut value = field.value;
        let deferred_default = field.authored_ordinal.is_none()
            && matches!(
                expectations[slot].default_value,
                Some(ParameterDefault::PendingField(_))
            );
        // The declaration owns a pending omission, including any receiving coercion.
        if constructor.enforce_constant_context
            && !deferred_default
            && !super::call_arguments::retains_const_field(
                value.id(),
                context,
                expression_builder,
                const_values,
                path_fork,
            )?
        {
            let view = expression_builder.view_owned(value)?;
            let placeholder = if let ExpressionOperationView::Reference(path) = view.operation() {
                path_fork
                    .component(path)
                    .and_then(|name| context.get_reference(&name))
                    .and_then(|reference| {
                        reference.ready_declaration().map(|declaration| {
                            context.is_unresolved_constant_placeholder(declaration)
                        })
                    })
                    .unwrap_or(false)
            } else {
                false
            };
            let field_span = view.span();
            let mut constant = placeholder
                || view
                    .const_value_kind_with_template_classifier(const_values, &mut |template| {
                        classify_template_from_effective_tir(
                            template,
                            &context.template_ir_store,
                            expression_builder,
                            const_values,
                            Some(context.external_package_registry.as_ref()),
                        )
                    })?
                    .is_compile_time_value();
            if !constant
                && super::function_calls::const_argument_kind(
                    expression_builder.view_owned(value)?,
                    context,
                    expression_builder,
                    const_values,
                    path_fork,
                )?
                .is_compile_time_value()
            {
                match constant_fold_initializer(
                    value.id(),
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
                .map_err(crate::compiler_frontend::ast::templates::error::TemplateError::from)?
                {
                    ConstantFoldOutcome::Folded(root) => {
                        value = expression_builder.own(root);
                        constant = true;
                    }
                    ConstantFoldOutcome::NotConstant(_) => {}
                    ConstantFoldOutcome::Refused { reason, .. } => {
                        return Err(reason.into_draft().into());
                    }
                }
            }
            if !constant {
                let name = path_fork
                    .component(field.name)
                    .unwrap_or_else(|| string_table.intern("<field>"));
                return Err(choices_control_flow::compile_time_evaluation_error(
                    CompileTimeEvaluationErrorReason::NonCompileTimeFieldInConstantContext,
                    Some(name),
                    field_span,
                )
                .into());
            }
            if !placeholder {
                let field_type = expression_builder.view_owned(value)?.value_type_id()?;
                let folded = resolve_const_expression_content(
                    value.id(),
                    expression_builder,
                    const_values,
                    type_interner.environment(),
                    context,
                    string_table,
                )?;
                value = expression_builder.constant(
                    folded,
                    field_type,
                    field_span,
                    ValueMode::ImmutableOwned,
                )?;
            }
        }
        field.value = value;
    }
    let mode = if constructor.enforce_constant_context {
        ValueMode::ImmutableOwned
    } else {
        constructor.value_mode.as_owned()
    };
    match constructor.target {
        CustomConstructorTarget::Fields => {
            Ok(expression_builder.struct_instance(fields, type_id, span, mode)?)
        }
        CustomConstructorTarget::Variant {
            index,
            span: variant_span,
            ..
        } => Ok(expression_builder.choice_construct(ChoiceConstructInput {
            tag: index,
            fields,
            type_id,
            span: variant_span,
            value_mode: mode,
        })?),
    }
}

#[derive(Debug, Clone)]
pub(crate) struct DeferredCustomCall {
    constructor: CustomConstructor,
    pub(crate) type_id: TypeId,
    diagnostic_name: CallDiagnosticName<'static>,
    expectations: Vec<ParameterExpectation>,
    pub(crate) arguments: Vec<DeferredCallArgument>,
    pub(crate) span: Option<SourceSpan>,
}

pub(crate) fn complete_deferred_custom_call<
    'env,
    S: DeferredExpressionCompletion<'env> + ?Sized,
>(
    deferred: DeferredCustomCall,
    arguments: Vec<CallArgument<OwnedExpr>>,
    session: &mut S,
) -> Result<OwnedExpr, ExpressionParseError> {
    let DeferredExpressionServices {
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = session.session_services();
    finish_custom_constructor(
        &deferred.constructor,
        deferred.type_id,
        deferred.diagnostic_name,
        &deferred.expectations,
        deferred.span,
        arguments,
        context,
        type_interner,
        expression_builder,
        const_values,
        path_fork,
        string_table,
    )
}
