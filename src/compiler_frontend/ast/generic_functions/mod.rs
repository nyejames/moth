//! AST-owned generic function and receiver-template model.
//!
//! WHAT: keeps parsed generic function and receiver-method bodies as immutable templates and
//! defines the concrete-call inference and instance-emission records for visible generic calls.
//! WHY: generic functions must be solved and instantiated before HIR lowering. The AST
//! stage owns that boundary so backends never receive unresolved generic parameters.

mod body_rules;
mod calls;
pub(crate) mod construction_facts;
mod diagnostics;
mod instances;
mod materialisation;
pub(crate) mod numeric_origins;
mod receiver_method_instantiation;
pub(crate) mod scalar_binding;
mod templates;
pub(crate) mod waiting;

pub(crate) use body_rules::{
    GenericFunctionBodyValidationInput, TemplateGuaranteeValidationInput,
    generic_template_closures, symbolic_call_is_infallible, validate_generic_function_body,
    validate_template_call_guarantees,
};
pub(crate) use calls::{
    CallSignatureArguments, GenericCallExpectedContext, GenericCallTemplate,
    GenericFunctionCallParseInput, GenericFunctionInferenceInput, WaitingElementContext,
    choose_retained_argument_destination, complete_deferred_generic_call,
    generic_call_result_receiver, infer_generic_function_call,
    parse_generic_function_call_expression, parse_waiting_generic_propagation,
    shared_call_signature, substitute_function_signature, substitute_signature_types,
    validate_generic_function_bound_evidence, validate_generic_function_template_call_expression,
    verify_completed_error_return, verify_retained_propagation_error,
};
pub(crate) use diagnostics::{
    GenericInstantiationDiagnosticContext, recursive_generic_function_instantiation,
    with_generic_instantiation_context,
};
pub(crate) use instances::{
    GenericFunctionInstance, GenericFunctionInstanceKey, GenericFunctionInstantiationRequest,
    GenericRequestBody, GenericRequestRange, GenericRequestSlot, GenericRequestTicket,
    IfGenericRequestRanges,
};
#[cfg(test)]
pub(crate) use materialisation::reuse_probe;
pub(crate) use materialisation::{
    ConstFunctionMaterialisationTarget, GenericMaterialisationPurpose, MaterialisedGenericAst,
    MaterialisedGenericBody, ModuleMaterialisationCapture, ModuleMaterialisationContext,
    ModuleMaterialisationEnvironmentInput, ModuleMaterialisationInput,
    ModuleMaterialisationPreparation, ModuleMaterialisationPreparationBuilder,
    ModuleMaterialisationPreparedBuilder, StableFunctionTarget,
    bootstrap_call_summary_from_signature, materialise_imported_const_function,
    materialise_retained_const_function, registered_type_projection,
    with_registered_type_projection,
};
pub(crate) use receiver_method_instantiation::{
    GenericReceiverMethodInstantiationInput, GenericReceiverMethodReceiver,
    instantiate_generic_cast_evidence_method, instantiate_generic_receiver_method,
};
pub(crate) use templates::{
    GenericFunctionBody, GenericFunctionTemplate, MaterialisedDonorContext,
};

#[cfg(test)]
#[path = "tests/diagnostics_tests.rs"]
mod diagnostics_tests;
