//! Construction of named and contextually received Custom Types.
//!
//! The same ordered field view, argument parser and finisher serve common fields and a selected
//! payload. A generic application comes only from its receiving slot. Arguments retained for
//! that slot or for numeric completion resume with their original routing, without reparsing.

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
    ConstructorFieldViews, ParsedConstructorExpression,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression::ChoiceConstructInput;
use crate::compiler_frontend::ast::expressions::expression_rpn::ExpressionRpnItem;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ConstructorField as CompletedConstructorField, ExpressionOperationView,
    OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::parse_expression_dispatch::generic_call_receiver_boundary;
use crate::compiler_frontend::ast::field_access::private_field_error;
use crate::compiler_frontend::ast::generic_bounds::{
    BoundLookup, GenericBoundEvidenceContext, validate_nominal_generic_bound_evidence,
};
use crate::compiler_frontend::ast::generic_functions::GenericRequestSlot;
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredCall, DeferredCallArgument, DeferredExpressionCompletion, DeferredExpressionServices,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, generics_traits_api, names_declarations, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    ChoiceVariantSeparatorGap, CompileTimeEvaluationErrorReason, CompilerStage, DiagnosticToken,
    InvalidChoiceVariantReason, InvalidFieldAccessReason, InvalidGenericInstantiationReason,
};
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::value_mode::ValueMode;

/// The cursor starts at the named binding, contextual `::`, or anonymous opening parenthesis.
#[derive(Clone, Copy)]
pub(crate) enum CustomConstructorSyntax {
    Named {
        receiver: Option<TypeId>,
        may_wait: bool,
    },
    ContextualVariant,
    Anonymous,
}

pub(crate) struct CustomConstructorInput {
    pub(crate) type_id: TypeId,
    pub(crate) nominal_path: PathId,
    pub(crate) diagnostic_name: CallDiagnosticName<'static>,
    pub(crate) value_mode: ValueMode,
    pub(crate) syntax: CustomConstructorSyntax,
    pub(crate) waiting_field: bool,
    pub(crate) enclosing_groups: usize,
}

/// The selected representation determines the ordered common-plus-payload view.
#[derive(Debug, Clone, Copy)]
enum CustomConstructorTarget {
    Fields,
    Variant {
        index: usize,
        name: StringId,
        span: Option<SourceSpan>,
    },
}

#[derive(Debug, Clone)]
struct CustomConstructor {
    nominal_path: PathId,
    diagnostic_name: CallDiagnosticName<'static>,
    target: CustomConstructorTarget,
    value_mode: ValueMode,
    enforce_constant_context: bool,
}

impl CustomConstructor {
    fn fields<'a>(
        &self,
        context: &'a ScopeContext,
        environment: &'a TypeEnvironment,
        type_id: TypeId,
    ) -> ConstructorFieldViews<'a> {
        let variant = match self.target {
            CustomConstructorTarget::Fields => None,
            CustomConstructorTarget::Variant { index, .. } => Some(index),
        };
        ConstructorFieldViews::new(context, environment, self.nominal_path, type_id, variant)
    }

    fn name(&self, paths: &PathInternerFork) -> Option<StringId> {
        match self.diagnostic_name {
            CallDiagnosticName::Interned(name) => Some(name),
            CallDiagnosticName::ChoiceVariant { choice_name, .. } => choice_name,
            CallDiagnosticName::PathComponent { component, .. } => component,
            CallDiagnosticName::Borrowed(_) => None,
        }
        .or_else(|| paths.component(self.nominal_path))
    }

    fn missing_receiver(
        &self,
        environment: &TypeEnvironment,
        paths: &PathInternerFork,
        span: Option<SourceSpan>,
    ) -> ExpressionParseError {
        let missing_parameters = environment
            .canonical_parameters_for_nominal(&self.nominal_path)
            .unwrap_or_default()
            .iter()
            .map(|parameter| parameter.name)
            .collect();
        generics_traits_api::invalid_generic_instantiation(
            self.name(paths),
            InvalidGenericInstantiationReason::CannotInferArguments { missing_parameters },
            span,
        )
        .into()
    }

    fn applied_receiver(
        &self,
        receiver: TypeId,
        environment: &TypeEnvironment,
        paths: &PathInternerFork,
        span: Option<SourceSpan>,
    ) -> Result<TypeId, ExpressionParseError> {
        let receiver = environment.option_inner_type(receiver).unwrap_or(receiver);
        let Some(TypeDefinition::GenericInstance(instance)) = environment.get(receiver) else {
            return Err(self.missing_receiver(environment, paths, span));
        };
        if environment.nominal_path_by_id(instance.base) != Some(&self.nominal_path) {
            return Err(self.missing_receiver(environment, paths, span));
        }
        if instance
            .arguments
            .iter()
            .any(|&argument| environment.exposes_anonymous_type(argument))
        {
            return Err(names_declarations::anonymous_type_boundary(span).into());
        }
        Ok(receiver)
    }

    /// A receiver has already selected a complete application, including symbolic identities.
    /// Reuse its cached substituted members. During declaration preparation a provisional view
    /// can still supply the member types; apply the same canonical parameter mapping there.
    fn apply_field_types(
        &self,
        receiver: TypeId,
        expectations: &mut [ParameterExpectation],
        context: &ScopeContext,
        environment: &mut TypeEnvironment,
    ) -> Result<(), ExpressionParseError> {
        let fields = self.fields(context, environment, receiver);
        let provisional = fields.has_provisional_types();
        for (expectation, field) in expectations.iter_mut().zip(fields.iter()) {
            expectation.expected_type = ExpectedParameterType::Known(field.type_id);
        }
        if provisional {
            let mapping = (|| {
                let TypeDefinition::GenericInstance(instance) = environment.get(receiver)? else {
                    return None;
                };
                let parameters = environment.generic_parameter_list_id_for_type(receiver)?;
                environment.build_parameter_mapping(parameters, &instance.arguments)
            })()
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "applied constructor has no canonical parameter substitution",
                )
            })?;
            for expectation in expectations {
                if let ExpectedParameterType::Known(type_id) = &mut expectation.expected_type {
                    *type_id = environment.substitute_type_id(*type_id, &mapping);
                }
            }
        }
        Ok(())
    }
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
        waiting_field,
        enclosing_groups,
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
    let constructor = CustomConstructor {
        nominal_path,
        diagnostic_name,
        target,
        value_mode,
        enforce_constant_context: context.kind.is_constant_context(),
    };
    let fields = constructor.fields(context, environment, type_id);
    if let Some((field, declaration)) = fields.first_inaccessible_field(context, environment) {
        let site = match target {
            CustomConstructorTarget::Fields => constructor_span,
            CustomConstructorTarget::Variant { span, .. } => span,
        };
        return Err(private_field_error(
            environment,
            field,
            declaration,
            site,
            InvalidFieldAccessReason::PrivateConstructor,
        )
        .into());
    }
    // Complete exact field contracts (bound aliases and capacities) before typing operands.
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
    let environment = type_interner.environment();
    let generic = environment
        .generic_parameter_list_id_for_type(type_id)
        .is_some();
    let applied = if generic {
        let receiver = match syntax {
            CustomConstructorSyntax::Named { receiver, may_wait } => {
                if receiver.is_none() && !may_wait {
                    return Err(constructor.missing_receiver(
                        environment,
                        path_fork,
                        constructor_span,
                    ));
                }
                receiver
            }
            CustomConstructorSyntax::Anonymous | CustomConstructorSyntax::ContextualVariant => {
                // An open parent supplies this child's nominal identity, not the inherited
                // arguments. Its exact field slot will wake the child after the parent resolves.
                (!waiting_field).then_some(type_id)
            }
        };
        receiver
            .map(|receiver| {
                constructor.applied_receiver(receiver, environment, path_fork, constructor_span)
            })
            .transpose()?
    } else {
        Some(type_id)
    };

    fields.record_views();
    let mut expectations = expectations_from_constructor_fields(fields.iter(), path_fork);
    if generic {
        if let Some(receiver) = applied {
            constructor.apply_field_types(
                receiver,
                &mut expectations,
                context,
                type_interner.environment_mut_for_derived_types(),
            )?;
        } else {
            for expectation in &mut expectations {
                if let ExpectedParameterType::Known(field_type) = expectation.expected_type
                    && environment.contains_generic_parameter(field_type)
                {
                    expectation.expected_type = ExpectedParameterType::GenericParameter(field_type);
                }
            }
        }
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
    if generic && generic_call_receiver_boundary(token_stream, enclosing_groups, false).is_none() {
        return Err(constructor.missing_receiver(
            type_interner.environment(),
            path_fork,
            constructor_span,
        ));
    }
    let arguments = match arguments {
        ParsedCallArguments::Ready(arguments) => {
            if let Some(type_id) = applied {
                let value = finish_custom_constructor(
                    &constructor,
                    type_id,
                    None,
                    &expectations,
                    constructor_span,
                    arguments,
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    path_fork,
                    string_table,
                )?;
                return Ok(ParsedConstructorExpression::Value(value));
            }
            arguments
                .into_iter()
                .map(|argument| DeferredCallArgument::Ready(argument.map_value(OwnedExpr::id)))
                .collect()
        }
        ParsedCallArguments::Retained(arguments) => arguments,
    };

    // Body-root completion may run outside the authored catch or inactive branch. Keep the
    // occurrence's ledger slot so its proof demands use the original scope and pruning decision.
    let demand_slot = if generic && !context.generic_template_validation && !context.is_const_body()
    {
        let mut ledger = context
            .shared
            .generic_function_instantiation_requests
            .borrow_mut();
        let slot = ledger.len();
        ledger.push(GenericRequestSlot::DeferredNominal {
            catch_scope: context.catch_scope,
            demands: Vec::new(),
        });
        Some(slot)
    } else {
        None
    };
    Ok(ParsedConstructorExpression::RetainedOperand(
        ExpressionRpnItem::PendingNumericCall {
            call: Box::new(DeferredCall::Custom(Box::new(DeferredCustomCall {
                constructor,
                type_id: applied,
                arguments,
                expectations,
                span: constructor_span,
                demand_slot,
            }))),
            span: constructor_span,
        },
    ))
}

#[allow(
    clippy::too_many_arguments,
    reason = "finishing shares the parser's semantic stores"
)]
fn finish_custom_constructor(
    constructor: &CustomConstructor,
    type_id: TypeId,
    demand_slot: Option<usize>,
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
    let environment = type_interner.environment();
    if matches!(
        environment.get(type_id),
        Some(TypeDefinition::GenericInstance(_))
    ) {
        let occurrence = match constructor.target {
            CustomConstructorTarget::Fields => span,
            CustomConstructorTarget::Variant { span, .. } => span,
        };
        let evidence = GenericBoundEvidenceContext {
            type_environment: environment,
            trait_environment: Some(context.trait_environment()),
            lookup: Some(
                BoundLookup::in_scope(context, path_fork)
                    .at_constructor(demand_slot)
                    .at_occurrence(occurrence),
            ),
            strings: string_table,
        };
        if let Err(mut diagnostic) = validate_nominal_generic_bound_evidence(
            type_id,
            constructor.name(path_fork),
            span,
            &evidence,
        ) {
            diagnostic.set_primary_span(span);
            return Err(diagnostic.into());
        }
    }
    let diagnostics = match constructor.target {
        CustomConstructorTarget::Fields => {
            CallDiagnosticContext::struct_constructor(constructor.diagnostic_name)
        }
        CustomConstructorTarget::Variant { .. } => {
            CallDiagnosticContext::choice_constructor(constructor.diagnostic_name)
        }
    };
    let type_check = type_interner.type_check_context();
    let borrowed_fields = constructor.fields(context, type_check.type_environment, type_id);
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
            if !context.can_access_field(type_check.type_environment, child.id) {
                break;
            }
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
    let expected_field_span = |slot| {
        // Generated scopes can combine field blueprints with a different body source owner.
        // Only use the declaration's raw local span when not replaying a generated body.
        if !context.generic_function_instantiation_stack.is_empty() {
            return None;
        }
        type_check
            .type_environment
            .generic_parameter_list_id_for_type(type_id)?;
        borrowed_fields.declaration_name_span(slot)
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
        &expected_field_span,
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
    /// `None` only while an outer slot still owes this constructor an application.
    pub(crate) type_id: Option<TypeId>,
    pub(crate) arguments: Vec<DeferredCallArgument>,
    pub(crate) expectations: Vec<ParameterExpectation>,
    pub(crate) span: Option<SourceSpan>,
    demand_slot: Option<usize>,
}

impl DeferredCustomCall {
    pub(crate) fn missing_receiver(
        &self,
        environment: &TypeEnvironment,
        paths: &PathInternerFork,
    ) -> ExpressionParseError {
        self.constructor
            .missing_receiver(environment, paths, self.span)
    }

    pub(crate) fn supply_receiver(
        &mut self,
        receiver: TypeId,
        context: &ScopeContext,
        environment: &mut TypeEnvironment,
        paths: &PathInternerFork,
    ) -> Result<(), ExpressionParseError> {
        let receiver =
            self.constructor
                .applied_receiver(receiver, environment, paths, self.span)?;
        self.constructor.apply_field_types(
            receiver,
            &mut self.expectations,
            context,
            environment,
        )?;
        self.type_id = Some(receiver);
        Ok(())
    }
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
    let type_id = deferred
        .type_id
        .ok_or_else(|| deferred.missing_receiver(type_interner.environment(), path_fork))?;
    finish_custom_constructor(
        &deferred.constructor,
        type_id,
        deferred.demand_slot,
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
