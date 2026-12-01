//! Sparse allocation summary extraction and HIR declaration validation.

use super::{BorrowCheckError, BorrowChecker};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::expression_store::HirExpressionStore;
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::hir_datatypes::classify_hir_type;
use crate::compiler_frontend::hir::ids::HirValueId;
use crate::compiler_frontend::public_call_summary::typed::validation::Layout;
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
    returns: &'a HirFunctionReturnContract,
    parameters: I,
    project: P,
    signature_types: OnceCell<FxHashMap<CanonicalTypeIdentity, TypeId>>,
}

pub(crate) fn hir_call_allocation_layout<'a>(
    types: &'a TypeEnvironment,
    returns: &'a HirFunctionReturnContract,
    parameters: impl Iterator<Item = Option<TypeId>> + Clone + 'a,
    project: impl Fn(TypeId) -> Option<CanonicalTypeIdentity> + 'a,
) -> impl Layout + 'a {
    HirCallLayout {
        types,
        returns,
        parameters,
        project,
        signature_types: OnceCell::new(),
    }
}

impl<I, P> Layout for HirCallLayout<'_, I, P>
where
    I: Iterator<Item = Option<TypeId>> + Clone,
    P: Fn(TypeId) -> Option<CanonicalTypeIdentity>,
{
    type Type = TypeId;

    fn parameter(&self, index: usize) -> Option<CallEndpoint<TypeId>> {
        CallEndpoint::hir(self.parameters.clone().nth(index)??, self.types)
    }

    fn result(&self, error: bool, slot: usize) -> Option<CallEndpoint<TypeId>> {
        let shape = self.returns.ordinary()?;
        let ty = if error {
            (slot == 0).then_some(())?;
            shape.error()?
        } else {
            *shape.success().get(slot)?
        };
        CallEndpoint::hir(ty, self.types)
    }

    fn child(&self, ty: &TypeId, selector: CallField) -> Option<CallEndpoint<TypeId>> {
        CallEndpoint::hir(selector.type_child(*ty, self.types)?, self.types)
    }

    fn stable(&self, ty: &CanonicalTypeIdentity) -> Option<CallEndpoint<TypeId>> {
        let id = self.types.type_id_for_canonical_identity(ty).or_else(|| {
            self.signature_types
                .get_or_init(|| {
                    let mut pending: Vec<_> = self.parameters.clone().flatten().collect();
                    if let Some(returns) = self.returns.ordinary() {
                        pending.extend_from_slice(returns.success());
                        pending.extend(returns.error());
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
}

impl BorrowChecker<'_> {
    pub(super) fn local_allocation_layout<'a>(
        &'a self,
        function: &'a HirFunction,
    ) -> impl Layout + 'a {
        hir_call_allocation_layout(
            self.type_environment,
            &function.return_contract,
            function
                .params
                .iter()
                .map(|local| self.local_types.get(local).copied()),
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
