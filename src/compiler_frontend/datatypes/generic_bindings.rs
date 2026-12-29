//! TypeId-native generic parameter binding helper.
//!
//! WHAT: records inferred `GenericParameterId -> TypeId` substitutions.
//! WHY: constructor and generic-function inference bind declared parameters to canonical
//!      `TypeId`s owned by the active type environment.

use super::environment::TypeEnvironment;
use super::ids::{GenericParameterId, GenericParameterListId, TypeId};
use rustc_hash::FxHashMap;
use std::collections::hash_map::Entry;

// -----------------------------------------------------------
//  Binding Conflicts
// -----------------------------------------------------------

/// Conflict produced when one generic parameter is inferred as two different concrete types.
///
/// WHAT: records the canonical parameter and TypeIds involved in the conflict.
/// WHY: generic inference should operate on semantic `TypeId`s and leave display
///      rendering to diagnostic boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BindingConflict {
    pub(crate) parameter_id: GenericParameterId,
    pub(crate) existing_type_id: TypeId,
    pub(crate) replacement_type_id: TypeId,
}

// -----------------------------------------------------------
//  Generic Type Bindings
// -----------------------------------------------------------

/// TypeId-native generic parameter bindings.
#[derive(Debug, Default)]
pub(crate) struct GenericTypeBindings {
    replacements: FxHashMap<GenericParameterId, TypeId>,
    // Only first insertions are logged. The same suffix identifies evidence to publish on
    // success and bindings to remove if a structural match fails.
    binding_order: Vec<GenericParameterId>,
}

impl GenericTypeBindings {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn insert_consistent(
        &mut self,
        parameter_id: GenericParameterId,
        concrete_type_id: TypeId,
    ) -> Result<(), BindingConflict> {
        match self.replacements.entry(parameter_id) {
            Entry::Occupied(entry) if *entry.get() != concrete_type_id => Err(BindingConflict {
                parameter_id,
                existing_type_id: *entry.get(),
                replacement_type_id: concrete_type_id,
            }),
            Entry::Occupied(_) => Ok(()),
            Entry::Vacant(entry) => {
                entry.insert(concrete_type_id);
                self.binding_order.push(parameter_id);
                Ok(())
            }
        }
    }

    pub(crate) fn binding_count(&self) -> usize {
        self.binding_order.len()
    }

    pub(crate) fn parameters_bound_since(&self, binding_count: usize) -> &[GenericParameterId] {
        &self.binding_order[binding_count..]
    }

    pub(super) fn rollback_to(&mut self, binding_count: usize) {
        for parameter in self.binding_order.drain(binding_count..) {
            self.replacements.remove(&parameter);
        }
    }

    pub(crate) fn get(&self, parameter_id: GenericParameterId) -> Option<TypeId> {
        self.replacements.get(&parameter_id).copied()
    }
    /// Borrow the substitutions for consumers that materialise partially-bound types.
    ///
    /// WHAT: exposes the canonical replacement map without transferring or duplicating it.
    /// WHY: constructor parsing applies contextual generic bindings to field expectations
    ///      while retaining the same bindings for the later inference stage.
    pub(crate) fn replacement_map(&self) -> &FxHashMap<GenericParameterId, TypeId> {
        &self.replacements
    }

    pub(crate) fn concrete_arguments_for(
        &self,
        parameter_list_id: GenericParameterListId,
        type_environment: &TypeEnvironment,
    ) -> Option<Box<[TypeId]>> {
        let parameter_list = type_environment.generic_parameters(parameter_list_id)?;
        parameter_list
            .parameters
            .iter()
            .map(|parameter| self.get(parameter.id))
            .collect::<Option<Vec<_>>>()
            .map(Vec::into_boxed_slice)
    }
}
