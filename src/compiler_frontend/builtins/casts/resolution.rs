//! Checks explicit casts during AST construction and resolves them to an intrinsic policy or a
//! concrete receiver call. Only a generic body's validation AST carries symbolic cast evidence.

use super::conventions::Conversions;
use super::evidence::{BuiltinCastEvidenceRow, lookup_builtin_evidence};
use super::targets::{BuiltinCastFallibility, BuiltinCastTarget, builtin_cast_target_for_type};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, CastFacts, OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::expression_types::{
    CastHandling, ResolvedCastEvidence,
};
use crate::compiler_frontend::ast::generic_bounds::BoundLookup;
use crate::compiler_frontend::ast::generic_functions::construction_facts::BoundMethodSlot;
use crate::compiler_frontend::ast::generic_functions::instantiate_generic_cast_evidence_method;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, InvalidCastReason, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::traits::environment::CoreTraitKind;
use crate::compiler_frontend::traits::ids::TraitId;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

type CastSelection = (ResolvedCastEvidence, BuiltinCastFallibility);

/// Inputs from the already-resolved receiving boundary and the operand's own semantic scope.
pub(crate) struct CastResolutionInput<'a, 'interner> {
    pub(crate) source: OwnedExpr,
    pub(crate) target_type_id: TypeId,
    pub(crate) target: BuiltinCastTarget,
    pub(crate) requires_optional_wrap_after_cast: bool,
    pub(crate) handling: CastHandling,
    pub(crate) scope_context: &'a ScopeContext,
    pub(crate) type_interner: &'a mut AstTypeInterner<'interner>,
    pub(crate) expression_builder: &'a mut AstExpressionBuilder,
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) path_fork: &'a mut PathInternerFork,
    pub(crate) span: Option<SourceSpan>,
}

pub(crate) fn resolve_cast_expression(
    input: CastResolutionInput<'_, '_>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let source_view = input.expression_builder.view_owned(input.source)?;
    let source_type_id = source_view.require_single(ValueReceiverContext::CastSource)?;
    let source_span = source_view.span();

    let (mut evidence, fallibility) = select_cast_evidence(&input, source_type_id, source_span)?;
    let CastResolutionInput {
        mut source,
        target_type_id,
        requires_optional_wrap_after_cast,
        handling,
        scope_context,
        type_interner,
        expression_builder,
        string_table,
        path_fork,
        span,
        ..
    } = input;

    // Materialise only the selected method. The cast still evaluates its operand once, as the
    // receiver of that call, and HIR sees the instance path rather than the template's path.
    if let ResolvedCastEvidence::UserDefined { method_path } = &mut evidence
        && let Some(template) = scope_context.lookup_generic_function_template(method_path)
    {
        (*method_path, source) = instantiate_generic_cast_evidence_method(
            template,
            source,
            span,
            scope_context,
            type_interner,
            expression_builder,
            string_table,
            path_fork,
        )?;
    }

    let result_type_id = if requires_optional_wrap_after_cast {
        type_interner
            .environment_mut_for_derived_types()
            .intern_option(target_type_id)
    } else {
        target_type_id
    };

    Ok(expression_builder.cast(
        source,
        CastFacts {
            source_type_id,
            target_type_id,
            requires_optional_wrap_after_cast,
            fallibility,
            evidence,
            handling,
            span,
        },
        result_type_id,
    )?)
}

fn select_cast_evidence(
    input: &CastResolutionInput<'_, '_>,
    source_type: TypeId,
    source_span: Option<SourceSpan>,
) -> Result<CastSelection, ExpressionParseError> {
    let types = input.type_interner.environment();
    let context = input.scope_context;
    let target = input.target;
    let invalid_cast = |reason| {
        calls_data::invalid_cast(
            reason,
            Some(source_type),
            Some(input.target_type_id),
            source_span,
        )
        .into()
    };
    if types.is_option(source_type) {
        return Err(invalid_cast(InvalidCastReason::SourceIsOptional));
    }
    if source_type == input.target_type_id {
        return Err(invalid_cast(InvalidCastReason::SameSourceAndTarget));
    }

    let builtin_source =
        builtin_cast_target_for_type(source_type, types, input.string_table, input.path_fork);
    let intrinsic =
        builtin_source.and_then(|source_target| lookup_builtin_evidence(source_target, target));

    if let Some(slot) = context
        .generic_construction
        .as_ref()
        .and_then(|construction| construction.retained_bound_method(input.span))
    {
        return replay_bound_cast(context, types, source_type, target, slot, intrinsic);
    }
    if let Some(row) = intrinsic {
        return Ok(intrinsic_cast(row));
    }
    // An absent builtin pair cannot be supplied by a source method.
    if builtin_source.is_some() {
        return Err(invalid_cast(InvalidCastReason::NoEvidence));
    }

    let conversions = Conversions {
        types,
        traits: context.trait_environment(),
        lookup: BoundLookup::in_scope(context, input.path_fork),
        strings: input.string_table,
    };
    if matches!(
        target,
        BuiltinCastTarget::Fixed(FixedScalar::Byte) | BuiltinCastTarget::Number(_)
    ) {
        return Err(invalid_cast(
            if conversions.is_named_receiver(source_type) {
                InvalidCastReason::BuiltinOnlyTarget
            } else {
                InvalidCastReason::NoEvidence
            },
        ));
    }

    if let Some((fallibility, slot, trait_id)) =
        symbolic_cast_bound(context, types, source_type, target)
    {
        let definition = context
            .trait_environment()
            .get(trait_id)
            .expect("resolved core cast trait");
        slot.record(context, input.span, trait_id, definition.requirements[0].id);
        return Ok((ResolvedCastEvidence::GenericBound, fallibility));
    }

    let Some(selected) = conversions.select(source_type, target, None, input.span)? else {
        return Err(invalid_cast(InvalidCastReason::NoEvidence));
    };
    let method_path = selected.method_path;
    if context.generic_template_validation
        && let Some(active) = context.active_generic_type_context()
    {
        // No method name appears in `cast` syntax. Retain the declaration-side receiver method
        // in the template closure so its independently materialised body can still select it.
        context
            .receiver_methods
            .template_methods
            .borrow_mut()
            .entry(active.parameter_list_id)
            .or_default()
            .insert(method_path);
    }
    Ok((
        ResolvedCastEvidence::UserDefined { method_path },
        selected.fallibility,
    ))
}

fn intrinsic_cast(row: BuiltinCastEvidenceRow) -> CastSelection {
    (
        ResolvedCastEvidence::Builtin { policy: row.policy },
        row.fallibility,
    )
}

/// Only a declaration-site bound can justify a cast from an unresolved parameter. Retain the
/// slot, not the type identity: unrelated parameters can become the same type on replay.
fn symbolic_cast_bound(
    context: &ScopeContext,
    types: &TypeEnvironment,
    source_type: TypeId,
    target: BuiltinCastTarget,
) -> Option<(BuiltinCastFallibility, BoundMethodSlot, TraitId)> {
    let parameter = types.bare_generic_parameter(source_type)?;
    let active = context.active_generic_type_context()?;
    if active.substitutions.is_some() {
        return None;
    }
    let parameters = types.generic_parameters(active.parameter_list_id)?;
    let (parameter, declaration) = parameters
        .parameters
        .iter()
        .enumerate()
        .find(|(_, declaration)| declaration.id == parameter)?;
    let mut selected = None;
    for (bound, &trait_id) in declaration.limit.traits().iter().enumerate() {
        let Some(CoreTraitKind::Castable {
            target: bound_target,
            fallibility,
        }) = context.trait_environment().core_trait_kind(trait_id)
        else {
            continue;
        };
        if bound_target != target {
            continue;
        }
        if selected.is_some_and(|(previous, _, _)| previous != fallibility) {
            return None;
        }
        selected.get_or_insert((fallibility, BoundMethodSlot { parameter, bound }, trait_id));
    }
    selected
}

/// A symbolic cast reuses the requester's selected callable, even when that method is private
/// and only installed by path. Never try the declaration-side receiver catalogue for this site.
fn replay_bound_cast(
    context: &ScopeContext,
    types: &TypeEnvironment,
    source_type: TypeId,
    target: BuiltinCastTarget,
    slot: BoundMethodSlot,
    intrinsic: Option<BuiltinCastEvidenceRow>,
) -> Result<CastSelection, ExpressionParseError> {
    let lost_selection = || {
        InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            "Checked bound cast lost its selected conversion",
        )
    };
    let traits = context.trait_environment();
    let trait_id = context
        .active_generic_type_context()
        .and_then(|active| types.generic_parameters(active.parameter_list_id))
        .and_then(|parameters| parameters.parameters.get(slot.parameter))
        .and_then(|parameter| parameter.limit.traits().get(slot.bound))
        .copied()
        .ok_or_else(lost_selection)?;
    let Some(CoreTraitKind::Castable {
        target: bound_target,
        fallibility,
    }) = traits.core_trait_kind(trait_id)
    else {
        return Err(lost_selection().into());
    };
    if bound_target != target {
        return Err(lost_selection().into());
    }
    if let Some(row) = intrinsic {
        return if row.fallibility == fallibility {
            Ok(intrinsic_cast(row))
        } else {
            Err(lost_selection().into())
        };
    }

    let evidence = context.trait_evidence_environment();
    let method_path = evidence
        .lookup(source_type, trait_id)
        .and_then(|id| evidence.get(id))
        .and_then(|row| row.requirements.first())
        .and_then(|requirement| requirement.member.source_path())
        .ok_or_else(lost_selection)?;
    Ok((
        ResolvedCastEvidence::UserDefined { method_path },
        fallibility,
    ))
}
