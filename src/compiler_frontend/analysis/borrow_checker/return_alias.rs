//! Sparse allocation summary extraction and HIR declaration validation.

use super::{BorrowCheckError, BorrowChecker};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::hir_datatypes::classify_hir_type;
use crate::compiler_frontend::public_call_summary::typed::{
    TypedCallAllocationFacts, validation::Layout,
};
use crate::compiler_frontend::public_call_summary::{
    CallEndpoint, CallField, PublicCallParameterSummary,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::OnceCell;

mod demand;
mod export;
pub(super) mod index;
pub(super) mod support;
#[cfg(test)]
mod test_support;

struct LocalCallLayout<'a, 'hir> {
    checker: &'a BorrowChecker<'hir>,
    function: &'a HirFunction,
    signature_types: OnceCell<FxHashMap<CanonicalTypeIdentity, TypeId>>,
}

impl Layout for LocalCallLayout<'_, '_> {
    type Type = TypeId;

    fn parameter(&self, index: usize) -> Option<CallEndpoint<TypeId>> {
        let ty = *self
            .checker
            .local_types
            .get(self.function.params.get(index)?)?;
        CallEndpoint::hir(ty, self.checker.type_environment)
    }

    fn result(&self, error: bool, slot: usize) -> Option<CallEndpoint<TypeId>> {
        let shape = self.function.return_contract.ordinary()?;
        let ty = if error {
            (slot == 0).then_some(())?;
            shape.error()?
        } else {
            *shape.success().get(slot)?
        };
        CallEndpoint::hir(ty, self.checker.type_environment)
    }

    fn child(&self, ty: &TypeId, selector: CallField) -> Option<CallEndpoint<TypeId>> {
        CallEndpoint::hir(
            selector.type_child(*ty, self.checker.type_environment)?,
            self.checker.type_environment,
        )
    }

    fn stable(&self, ty: &CanonicalTypeIdentity) -> Option<CallEndpoint<TypeId>> {
        let types = self.checker.type_environment;
        let id = types.type_id_for_canonical_identity(ty).or_else(|| {
            self.signature_types
                .get_or_init(|| {
                    let mut pending: Vec<_> = self
                        .function
                        .params
                        .iter()
                        .map(|local| self.checker.local_types[local])
                        .collect();
                    if let Some(returns) = self.function.return_contract.ordinary() {
                        pending.extend_from_slice(returns.success());
                        pending.extend(returns.error());
                    }
                    let mut seen = FxHashSet::default();
                    let mut identities = FxHashMap::default();
                    while let Some(id) = pending.pop() {
                        if seen.insert(id) {
                            if let Some(identity) = self.checker.project_type(id) {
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
        CallEndpoint::hir(id, types)
    }

    fn matches_identity(&self, endpoint: &TypeId, identity: &CanonicalTypeIdentity) -> bool {
        self.checker.project_type(*endpoint).as_ref() == Some(identity)
    }

    fn children(&self, ty: &TypeId, visit: &mut dyn FnMut(CallEndpoint<TypeId>)) {
        let types = self.checker.type_environment;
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
    pub(super) fn validate_local_allocation_summary(
        &self,
        function: &HirFunction,
        parameters: &[PublicCallParameterSummary],
        facts: &TypedCallAllocationFacts,
    ) -> Result<(), BorrowCheckError> {
        let parameters: Vec<_> = parameters.iter().map(|arg| arg.access).collect();
        let returns = function.return_contract.ordinary();
        let shape = facts.shape(
            &parameters,
            returns.map(|returns| returns.success().len()),
            returns.and_then(|returns| returns.error()).is_some(),
        );
        facts.validate_layout(
            &shape,
            &LocalCallLayout {
                checker: self,
                function,
                signature_types: OnceCell::new(),
            },
        )?;
        Ok(())
    }
}

fn is_heap(checker: &BorrowChecker<'_>, ty: TypeId) -> Result<bool, BorrowCheckError> {
    Ok(classify_hir_type(ty, checker.type_environment)?.has_in_place_mutation_surface())
}
