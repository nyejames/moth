//! Project one registered semantic signature into the current AST's type and path domains.
//! Physical mappings never participate in inference or give a binding a source body.

use super::{
    GenericCallTemplate, GenericFunctionCallParseInput, GenericFunctionTemplate,
    parse_generic_function_call_expression, validate_generic_function_template_call_expression,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::function_calls::{
    ExternalFunctionCallParseInput, ParsedFunctionCallExpression,
};
use crate::compiler_frontend::ast::statements::functions::{FunctionParameter, FunctionSignature};
use crate::compiler_frontend::builtins::error_type::resolve_builtin_error_type_typed;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::datatypes::FunctionReturnContract;
use crate::compiler_frontend::datatypes::generic_parameters::{
    GenericLimit, NumericFamily, TypeParameterId,
};
use crate::compiler_frontend::external_packages::ExternalSignatureType;
use crate::compiler_frontend::value_mode::ValueMode;
use std::sync::Arc;

pub(crate) fn parse(
    mut input: ExternalFunctionCallParseInput<'_, '_, '_>,
    limits: &[NumericFamily],
) -> Result<ParsedFunctionCallExpression, ExpressionParseError> {
    let context = input.context;
    if context.is_const_body() && input.external_function.const_eval.is_none() {
        return Err(choices_control_flow::const_body_runtime_operation(
            Some(input.string_table.intern(&input.external_function.name)),
            input.call_span,
            context.const_declaration_span(),
        )
        .into());
    }
    let cache = &context.generic_signatures().scalar_templates;
    let cached = cache.borrow().get(&input.external_function_id).cloned();
    let template = match cached {
        Some(template) => template,
        None => {
            let template = Arc::new(project(&mut input, limits)?);
            cache
                .borrow_mut()
                .insert(input.external_function_id, Arc::clone(&template));
            template
        }
    };
    let call = GenericFunctionCallParseInput {
        template: GenericCallTemplate::External(&template),
        token_stream: input.token_stream,
        context,
        expected_context: input.expected_context,
        enclosing_groups: input.enclosing_groups,
        value_required: input.value_required,
        allow_boundary_catch: input.allow_boundary_catch,
        call_span: input.call_span,
        warnings: input.warnings,
        type_interner: input.type_interner,
        expression_builder: input.expression_builder,
        const_values: input.const_values,
        string_table: input.string_table,
        path_fork: input.path_fork,
    };
    if context.generic_template_validation {
        validate_generic_function_template_call_expression(call)
    } else {
        parse_generic_function_call_expression(call)
    }
}

fn project(
    input: &mut ExternalFunctionCallParseInput<'_, '_, '_>,
    limits: &[NumericFamily],
) -> Result<GenericFunctionTemplate, ExpressionParseError> {
    let invalid = || {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "Invalid registered scalar signature",
        )
    };
    let id = input.external_function_id;
    let registry = &input.context.external_package_registry;
    let function = input.external_function;
    let returns = function.return_contract.ordinary().ok_or_else(invalid)?;
    let error =
        resolve_builtin_error_type_typed(input.context, input.call_span, input.string_table)?
            .type_id;
    let package = registry.resolve_function_package(id).ok_or_else(invalid)?;
    let path = registry
        .resolve_function_symbol_path(id)
        .ok_or_else(invalid)?;
    let mut function_path = input
        .path_fork
        .try_intern_portable_path(package, input.string_table)
        .map_err(|_| invalid())?;
    for part in path.components() {
        function_path = input
            .path_fork
            .try_intern_child(function_path, input.string_table.intern(part))
            .ok_or_else(invalid)?;
    }
    let env = input.type_interner.environment_mut_for_derived_types();
    let bounds = limits
        .iter()
        .enumerate()
        .map(|(index, &limit)| (TypeParameterId(index as u32), GenericLimit::Numeric(limit)))
        .collect();
    let parameters = env.register_generic_parameter_list(
        (0..limits.len()).map(|index| {
            (
                TypeParameterId(index as u32),
                input.string_table.intern(&format!("T{index}")),
            )
        }),
        &bounds,
    );
    let mut resolve = |slot: &ExternalSignatureType| match slot {
        ExternalSignatureType::NumericParameter(index) => parameters
            .canonical_by_local
            .get(&TypeParameterId(*index))
            .and_then(|&id| env.type_id_for_generic_parameter(id))
            .ok_or_else(invalid),
        concrete => concrete.to_type_id(env, error).ok_or_else(invalid),
    };
    // These paths only label positional slots in the shared callable contract. The external
    // argument syntax does not make any of them legal named targets.
    let mut inputs = Vec::with_capacity(function.parameters.len());
    for (index, parameter) in function.parameters.iter().enumerate() {
        inputs.push(FunctionParameter {
            id: input
                .path_fork
                .try_intern_child(
                    function_path,
                    input.string_table.intern(&format!("arg{index}")),
                )
                .ok_or_else(invalid)?,
            type_id: resolve(&parameter.language_type)?,
            value_mode: ValueMode::ImmutableReference,
            default: None,
            binding_span: None,
            callback: None,
        });
    }
    let success = returns
        .success
        .iter()
        .map(|slot| resolve(&slot.value_type))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(GenericFunctionTemplate {
        external_binding: Some(id),
        function_path,
        source_file: function_path,
        declaration_identity: None,
        generic_parameter_owner: None,
        generic_parameter_list_id: parameters.list_id,
        signature: FunctionSignature {
            parameters: inputs,
            return_contract: FunctionReturnContract::from_slots(
                success,
                returns.error.map(|_| error),
            ),
        },
        fast_math: false,
        required_constraints: Default::default(),
        symbolic_guarantee_dependencies: Arc::default(),
        body_tokens: None,
        declaration_span: None,
    })
}
