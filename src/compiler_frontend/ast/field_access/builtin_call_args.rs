//! Shared argument expectations and validation for builtin receiver members.
//!
//! Adapts collection and map operation slots to the shared argument parser and validator.
//! Direct calls are positional. A replayed bound call uses its checked requirement's names
//! while keeping the concrete operation's argument and receiver contract.

use super::receiver_calls::replayed_bound_method_contract;
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::call_argument::CallArgument;
use crate::compiler_frontend::ast::expressions::call_arguments::CallArgumentSyntax;
use crate::compiler_frontend::ast::expressions::call_validation::{
    CallArgumentResolutionContext, CallDiagnosticContext, CallDiagnosticName, ExpectedAccessMode,
    ExpectedParameterType, ParameterExpectation, resolve_call_arguments,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, OwnedExpr,
};
use crate::compiler_frontend::ast::numeric_known_shape::{
    KnownShape, KnownShapeId, materialise_known_shape,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::builtins::member_rules::BuiltinArgumentSlots;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

/// The concrete type a construction shape already names, when it is a concrete leaf.
pub(crate) fn concrete_shape_type(
    scope_context: &ScopeContext,
    shape: KnownShapeId,
) -> Option<TypeId> {
    match scope_context.numeric_state().shape(shape) {
        KnownShape::Concrete { type_id, .. } => Some(type_id),
        KnownShape::Numeric(_)
        | KnownShape::Collection { .. }
        | KnownShape::Map { .. }
        | KnownShape::Optional { .. }
        | KnownShape::DeclaredSubstitution { .. }
        | KnownShape::WaitingError => None,
    }
}

/// Interns one concrete type as a construction shape so a retained chain can carry it.
pub(super) fn intern_concrete_shape(
    scope_context: &ScopeContext,
    type_id: TypeId,
) -> Result<KnownShapeId, ExpressionParseError> {
    scope_context
        .numeric_state_mut()
        .intern_shape(KnownShape::Concrete {
            type_id,
            span: None,
        })
}

/// Materialises a construction shape into its canonical type once every leaf is concrete.
pub(super) fn materialise_builtin_shape(
    scope_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    shape: KnownShapeId,
) -> Result<TypeId, ExpressionParseError> {
    let mut state = scope_context.numeric_state_mut();
    materialise_known_shape(
        &mut state,
        type_interner.environment_mut_for_derived_types(),
        shape,
    )
}

/// Materialises only success slots; the call retains its error channel separately.
pub(super) fn builtin_result_type_ids(
    success_shape: Option<KnownShapeId>,
    scope_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
) -> Result<Vec<TypeId>, ExpressionParseError> {
    let Some(success_shape) = success_shape else {
        return Ok(Vec::new());
    };
    let success_type_id = materialise_builtin_shape(scope_context, type_interner, success_shape)?;
    Ok(vec![success_type_id])
}

/// The success slot as concrete types, when the shape is already concrete.
///
/// WHAT: returns `None` when the success shape is still a construction-only numeric or collection
///       shape, so the fragment handling site defers its success list to body-root completion.
/// WHY: a handling site validates its success list against concrete types only; an unresolved
///      numeric element is decided at completion, never defaulted here.
pub(super) fn builtin_success_type_ids(
    scope_context: &ScopeContext,
    success_shape: Option<KnownShapeId>,
) -> Option<Vec<TypeId>> {
    let Some(success_shape) = success_shape else {
        return Some(Vec::new());
    };
    concrete_shape_type(scope_context, success_shape).map(|type_id| vec![type_id])
}

/// Binds requirement names by slot before the shared parser sees any argument expression.
/// An open operation slot keeps its construction shape until numeric completion.
pub(super) fn builtin_argument_expectations(
    scope_context: &ScopeContext,
    type_environment: &TypeEnvironment,
    path_fork: &PathInternerFork,
    member_name: StringId,
    member_span: Option<SourceSpan>,
    shapes: BuiltinArgumentSlots<Option<KnownShapeId>>,
) -> Result<(Vec<ParameterExpectation>, CallArgumentSyntax), ExpressionParseError> {
    let requirement_parameters =
        replayed_bound_method_contract(scope_context, type_environment, member_name, member_span)?
            .map(|method| method.parameters.as_slice());
    let slot_count = shapes.len();
    if requirement_parameters.is_some_and(|parameters| parameters.len() != slot_count) {
        return Err(InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            "Checked builtin method lost its parameter slot correspondence",
        )
        .into());
    }

    let syntax = if requirement_parameters.is_some() {
        CallArgumentSyntax::Supported {
            callee_name: Some(member_name),
        }
    } else {
        CallArgumentSyntax::UnsupportedBuiltinMember {
            member_name: Some(member_name),
            takes_no_arguments: slot_count == 0,
        }
    };
    if slot_count == 0 {
        return Ok((Vec::new(), syntax));
    }

    let state = scope_context.numeric_state();
    let shape_iter = (0..slot_count).filter_map(|slot| shapes.get(slot));
    let mut expectations = Vec::with_capacity(slot_count);
    for (slot, shape) in shape_iter.enumerate() {
        let name =
            requirement_parameters.and_then(|parameters| path_fork.component(parameters[slot].id));
        let expected_type = match shape {
            // Only a byte write takes its exact type from the supplied value. A replayed
            // structural method instead has the already checked requirement's concrete slot.
            None => ExpectedParameterType::ByteScalar(member_name),
            Some(shape) => match state.shape(shape) {
                KnownShape::Concrete { type_id, .. } => ExpectedParameterType::Known(type_id),
                _ => ExpectedParameterType::ConstructionShape(shape),
            },
        };
        expectations.push(ParameterExpectation {
            name,
            expected_type,
            access_mode: ExpectedAccessMode::Shared,
            default_value: None,
            callback: None,
        });
    }
    Ok((expectations, syntax))
}

/// The authored diagnostic identity of one builtin member call.
///
/// WHAT: the member's canonical source name and the span of its authored name.
/// WHY: a builtin member has no callable signature, so argument diagnostics name it from this
///      record alone. The retained lane builds the same record, so the diagnostic reads the same
///      whether the arguments resolve immediately or after a numeric origin completes.
#[derive(Clone, Copy)]
pub(super) struct BuiltinCallSite<'a> {
    /// The operation's canonical source spelling, as the diagnostic renders it.
    pub(super) member_name: &'a str,
    /// The source span of the authored member name, when the call has one.
    pub(super) member_span: Option<SourceSpan>,
}

/// Validate one builtin member's parsed arguments against its operation's expectations.
///
/// Both completed and retained calls consume the parser's slot mapping, including authored
/// order for named arguments. Materialising an open slot changes only its expected type.
#[allow(
    clippy::too_many_arguments,
    reason = "builtin argument resolution keeps the call site, argument input, expectations, scope, type interner, expression builder, const store, string table, and path fork as separate inputs"
)]
pub(super) fn resolve_builtin_member_arguments(
    call_site: BuiltinCallSite<'_>,
    arguments: Vec<CallArgument<OwnedExpr>>,
    expectations: &mut [ParameterExpectation],
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> Result<Vec<CallArgument<OwnedExpr>>, ExpressionParseError> {
    for expectation in &mut *expectations {
        if let ExpectedParameterType::ConstructionShape(shape) = expectation.expected_type {
            let type_id = materialise_builtin_shape(context, type_interner, shape)?;
            expectation.expected_type = ExpectedParameterType::Known(type_id);
        }
    }
    let type_check_context = type_interner.type_check_context();

    Ok(resolve_call_arguments(
        CallDiagnosticContext::builtin_member(CallDiagnosticName::Borrowed(call_site.member_name)),
        arguments,
        expectations,
        call_site.member_span,
        CallArgumentResolutionContext {
            expression_builder,
            const_values,
            string_table,
            type_environment: type_check_context.type_environment,
            compatibility_cache: type_check_context.compatibility_cache,
            path_fork,
        },
    )?)
}
