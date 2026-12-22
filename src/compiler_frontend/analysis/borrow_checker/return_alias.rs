//! Sparse allocation summary extraction and HIR declaration validation.

use super::{BorrowCheckError, BorrowChecker};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::expression_store::HirExpressionStore;
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::hir_datatypes::classify_hir_type;
use crate::compiler_frontend::hir::ids::HirValueId;
use crate::compiler_frontend::public_call_summary::typed::validation::{Layout, OrderedLookup};
use crate::compiler_frontend::public_call_summary::{CallEndpoint, CallField};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::OnceCell;

mod demand;
pub(super) mod export;
pub(super) mod index;
mod quotient;
pub(super) mod support;
#[cfg(test)]
pub(crate) use support::{snapshot_quotient_for_test, with_snapshot_terms_for_test};
#[cfg(test)]
pub(super) mod test_support;

struct HirCallLayout<'a, I, P> {
    types: &'a TypeEnvironment,
    parameter_count: usize,
    parameters: I,
    returns: Option<&'a CallableReturnShape>,
    project: P,
    signature_types: OnceCell<FxHashMap<CanonicalTypeIdentity, TypeId>>,
}

pub(crate) fn hir_call_allocation_layout<'a>(
    types: &'a TypeEnvironment,
    parameter_count: usize,
    parameters: impl Fn(usize) -> Option<TypeId> + 'a,
    returns: Option<&'a CallableReturnShape>,
    project: impl Fn(TypeId) -> Option<CanonicalTypeIdentity> + 'a,
) -> impl Layout + 'a {
    HirCallLayout {
        types,
        parameter_count,
        parameters,
        returns,
        project,
        signature_types: OnceCell::new(),
    }
}

impl<I, P> Layout for HirCallLayout<'_, I, P>
where
    I: Fn(usize) -> Option<TypeId>,
    P: Fn(TypeId) -> Option<CanonicalTypeIdentity>,
{
    type Type = TypeId;

    fn parameter(&self, index: usize) -> Option<CallEndpoint<TypeId>> {
        CallEndpoint::hir((self.parameters)(index)?, self.types)
    }

    fn result(&self, error: bool, slot: usize) -> Option<CallEndpoint<TypeId>> {
        let returns = self.returns?;
        let ty = if error {
            (slot == 0).then_some(())?;
            returns.error()
        } else {
            returns.success().get(slot).copied()
        }?;
        CallEndpoint::hir(ty, self.types)
    }

    fn child(&self, ty: &TypeId, selector: CallField) -> Option<CallEndpoint<TypeId>> {
        CallEndpoint::hir(selector.type_child(*ty, self.types)?, self.types)
    }

    fn stable(&self, ty: &CanonicalTypeIdentity) -> Option<CallEndpoint<TypeId>> {
        let id = self.types.type_id_for_canonical_identity(ty).or_else(|| {
            self.signature_types
                .get_or_init(|| {
                    let mut pending: Vec<_> = (0..self.parameter_count)
                        .filter_map(&self.parameters)
                        .collect();
                    if let Some(returns) = self.returns {
                        let error = returns.error();
                        pending.reserve(returns.success().len() + usize::from(error.is_some()));
                        pending.extend_from_slice(returns.success());
                        pending.extend(error);
                    }
                    let mut seen = FxHashSet::default();
                    let mut identities = FxHashMap::default();
                    while let Some(id) = pending.pop() {
                        if seen.insert(id) {
                            if let Some(identity) = (self.project)(id) {
                                identities.insert(identity, id);
                            }
                            self.children(&id, &mut |child| pending.push(child.ty));
                        }
                    }
                    identities
                })
                .get(ty)
                .copied()
        })?;
        CallEndpoint::hir(id, self.types)
    }

    fn matches_identity(&self, endpoint: &TypeId, identity: &CanonicalTypeIdentity) -> bool {
        (self.project)(*endpoint).as_ref() == Some(identity)
    }

    fn children(&self, ty: &TypeId, visit: &mut dyn FnMut(CallEndpoint<TypeId>)) {
        let types = self.types;
        let _: Result<(), std::convert::Infallible> =
            CallField::for_each_child(*ty, types, |_, ty| {
                if let Some(endpoint) = CallEndpoint::hir(ty, types) {
                    visit(endpoint);
                }
                Ok(())
            });
    }

    fn ordered_struct_field_count(&self, ty: &TypeId) -> OrderedLookup<usize> {
        match self.types.get(*ty) {
            Some(TypeDefinition::Custom(structure))
                if structure.is_field_only() && structure.generic_parameters.is_none() =>
            {
                OrderedLookup::Found(structure.fields.len())
            }
            Some(TypeDefinition::GenericInstance(instance))
                if self
                    .types
                    .custom_type_definition(instance.base)
                    .is_some_and(|definition| definition.is_field_only())
                    && !instance
                        .arguments
                        .iter()
                        .any(|&ty| self.types.contains_generic_parameter(ty)) =>
            {
                match self.types.fields_for(*ty) {
                    Some(fields) => OrderedLookup::Found(fields.len()),
                    None => OrderedLookup::Invalid,
                }
            }
            _ => OrderedLookup::Invalid,
        }
    }
}

impl BorrowChecker<'_> {
    pub(super) fn local_allocation_layout<'a>(
        &'a self,
        function: &'a HirFunction,
    ) -> impl Layout + 'a {
        hir_call_allocation_layout(
            self.type_environment,
            function.params.len(),
            |index| self.local_types.get(function.params.get(index)?).copied(),
            function.return_contract.ordinary(),
            |ty| self.project_type(ty),
        )
    }
}

fn is_heap(checker: &BorrowChecker<'_>, ty: TypeId) -> Result<bool, BorrowCheckError> {
    Ok(classify_hir_type(ty, checker.type_environment)?.has_in_place_mutation_surface())
}

pub(super) fn independent_scalar_literal(
    expressions: &HirExpressionStore,
    value: HirValueId,
) -> bool {
    matches!(
        expressions.expression(value).kind,
        HirExpressionKind::FixedScalar(_)
            | HirExpressionKind::Number(_)
            | HirExpressionKind::Bool(_)
            | HirExpressionKind::Char(_)
    )
}
