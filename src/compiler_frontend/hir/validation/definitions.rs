//! Definition-table and frontend type-link validation for HIR.
//!
//! WHAT: builds the validator lookup tables and checks that HIR nominal layouts still point
//! back to canonical frontend type definitions.
//! WHY: later validation families depend on these tables, and backends rely on the
//! frontend-type links for layout identity.

use super::HirValidator;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;

impl<'a> HirValidator<'a> {
    // -------------------------
    //  Definition Collection
    // -------------------------

    pub(super) fn collect_definition_ids(&mut self) -> Result<(), InfrastructureFailure> {
        for region in &self.module.regions {
            let id = region.id();
            if !self.region_ids.insert(id) {
                return Err(self.error_with_hir(format!("Duplicate HIR region id {id:?}")));
            }
        }

        for block in &self.module.blocks {
            if !self.block_ids.insert(block.id) {
                return Err(self.error_with_hir(format!("Duplicate HIR block id {:?}", block.id)));
            }
            self.block_index_by_id
                .insert(block.id, self.block_index_by_id.len());

            for local in &block.locals {
                if self.local_types.insert(local.id, local.ty).is_some() {
                    return Err(
                        self.error_with_hir(format!("Duplicate HIR local id {:?}", local.id))
                    );
                }
                self.local_block_by_id.insert(local.id, block.id);
            }

            for statement in &block.statements {
                if self
                    .statement_block_by_id
                    .insert(statement.id, block.id)
                    .is_some()
                {
                    return Err(self
                        .error_with_hir(format!("Duplicate HIR statement id {:?}", statement.id)));
                }
            }
            if let crate::compiler_frontend::hir::terminators::HirTerminator::Invoke { id, .. } =
                &block.terminator
                && self.statement_block_by_id.insert(*id, block.id).is_some()
            {
                return Err(self.error_with_hir(format!("Duplicate HIR operation node id {id:?}")));
            }
        }

        for hir_struct in &self.module.structs {
            if self
                .struct_types
                .insert(hir_struct.id, hir_struct.frontend_type_id)
                .is_some()
            {
                return Err(
                    self.error_with_hir(format!("Duplicate HIR struct id {:?}", hir_struct.id))
                );
            }

            for field in &hir_struct.fields {
                if !self.field_ids.insert(field.id) {
                    return Err(
                        self.error_with_hir(format!("Duplicate HIR field id {:?}", field.id))
                    );
                }

                self.field_types.insert(field.id, field.ty);
                self.field_owner.insert(field.id, hir_struct.id);
            }
        }

        for choice in &self.module.choices {
            for field in &choice.common_fields {
                if !self.field_ids.insert(field.id) {
                    return Err(
                        self.error_with_hir(format!("Duplicate HIR field id {:?}", field.id))
                    );
                }
                self.field_types.insert(field.id, field.ty);
                self.choice_field_owner
                    .insert(field.id, choice.frontend_type_id);
            }
        }

        for function in &self.module.functions {
            if !self.function_ids.insert(function.id) {
                return Err(
                    self.error_with_hir(format!("Duplicate HIR function id {:?}", function.id))
                );
            }
            self.parameter_local_ids
                .extend(function.params.iter().copied());
        }

        Ok(())
    }

    // -------------------------
    //  Type Layout Validation
    // -------------------------

    /// Verify that every HIR struct and choice carries a `frontend_type_id`
    /// that resolves to a real entry in the frontend `TypeEnvironment`.
    ///
    /// WHY: `frontend_type_id` is the canonical link from lowering-local layout
    ///      back to semantic type identity. If it is orphan or zero, backend
    ///      type lookups can silently produce wrong layouts.
    pub(super) fn validate_frontend_type_ids(&self) -> Result<(), InfrastructureFailure> {
        let mut registered = rustc_hash::FxHashSet::default();
        for hir_struct in &self.module.structs {
            let type_id = hir_struct.frontend_type_id;
            self.require_type_id(type_id)?;
            for field in &hir_struct.fields {
                self.require_type_id(field.ty)?;
            }
            if !self.type_environment.custom_members_published(type_id) {
                return Err(self.error_with_hir("HIR struct has no completed canonical members"));
            }
            self.type_environment
                .custom_type_for(type_id)
                .filter(|definition| definition.is_field_only())
                .ok_or_else(|| {
                    self.error_with_hir("HIR struct has no canonical field-only type")
                })?;
            if !registered.insert(type_id) {
                return Err(self.error_with_hir("Duplicate HIR nominal TypeId"));
            }
            let fields = self
                .type_environment
                .fields_for(type_id)
                .ok_or_else(|| self.error_with_hir("HIR struct has no canonical member view"))?;
            if fields.len() != hir_struct.fields.len()
                || fields
                    .iter()
                    .zip(&hir_struct.fields)
                    .any(|(canonical, hir)| {
                        canonical.type_id != hir.ty
                            || self
                                .module
                                .side_table
                                .field_name_path(hir.id)
                                .is_some_and(|name| name != canonical.name)
                    })
            {
                return Err(
                    self.error_with_hir("HIR struct fields disagree with canonical members")
                );
            }
        }

        for choice in &self.module.choices {
            let type_id = choice.frontend_type_id;
            self.require_type_id(type_id)?;
            for field in &choice.common_fields {
                self.require_type_id(field.ty)?;
            }
            for variant in &choice.variants {
                for field in &variant.fields {
                    self.require_type_id(field.ty)?;
                }
            }
            if !self.type_environment.custom_members_published(type_id) {
                return Err(self.error_with_hir("HIR choice has no completed canonical members"));
            }
            if !registered.insert(type_id) {
                return Err(self.error_with_hir("Duplicate HIR nominal TypeId"));
            }
            let fields = self
                .type_environment
                .fields_for(type_id)
                .ok_or_else(|| self.error_with_hir("HIR choice has no canonical member view"))?;
            let variants = self
                .type_environment
                .variants_for(type_id)
                .filter(|variants| !variants.is_empty())
                .ok_or_else(|| self.error_with_hir("HIR choice has no canonical variants"))?;
            if fields.len() != choice.common_fields.len()
                || fields
                    .iter()
                    .zip(&choice.common_fields)
                    .any(|(canonical, hir)| {
                        canonical.type_id != hir.ty
                            || self
                                .module
                                .side_table
                                .field_name_path(hir.id)
                                .is_some_and(|name| name != canonical.name)
                    })
                || variants.len() != choice.variants.len()
                || variants
                    .iter()
                    .zip(&choice.variants)
                    .any(|(canonical, hir)| {
                        canonical.name != hir.name
                            || canonical.payload.len() != hir.fields.len()
                            || canonical
                                .payload
                                .iter()
                                .zip(&hir.fields)
                                .any(|(canonical, hir)| canonical.type_id != hir.ty)
                    })
            {
                return Err(
                    self.error_with_hir("HIR choice layout disagrees with canonical members")
                );
            }
        }

        Ok(())
    }
}
