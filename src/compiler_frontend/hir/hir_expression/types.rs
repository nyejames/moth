//! HIR type-lowering helpers.
//!
//! HIR nominal layouts are registered once per completed frontend `TypeId`.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::ids::TypeId as FrontendTypeId;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::expression_store::HirConstructionFailure;
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::hir_side_table::HirLocation;
use crate::compiler_frontend::hir::ids::{ChoiceId, FieldId, StructId};
use crate::compiler_frontend::hir::module::{
    HirChoice, HirChoiceCommonField, HirChoiceField, HirChoiceVariant,
};
use crate::compiler_frontend::hir::structs::{HirField, HirStruct};
use crate::compiler_frontend::symbols::string_interning::StringId;

#[derive(Clone, Copy)]
pub(crate) enum HirNominalId {
    Struct(StructId),
    Choice(ChoiceId),
}

impl<'a> HirBuilder<'a> {
    /// Verifies that a frontend `TypeId` is registered in `TypeEnvironment`.
    ///
    /// WHAT: HIR uses frontend `TypeId`s directly, so this is a defensive check.
    /// WHY: catches unregistered types that slipped through AST resolution.
    pub(crate) fn lower_type_id(
        &mut self,
        type_id: FrontendTypeId,
    ) -> Result<TypeId, HirConstructionFailure> {
        match self.type_environment.get(type_id) {
            Some(TypeDefinition::GenericParameter(parameter)) => {
                Err(InfrastructureFailure::hir_transformation(format!(
                    "Unresolved generic parameter TypeId {:?} ({:?}) reached HIR lowering",
                    type_id, parameter.id
                ))
                .into())
            }
            Some(_) => Ok(type_id),
            None => Err(InfrastructureFailure::hir_transformation(format!(
                "TypeId {:?} is not registered in TypeEnvironment",
                type_id
            ))
            .into()),
        }
    }

    /// Consume the completed canonical member view without reconstructing its identity.
    pub(crate) fn register_nominal_type(
        &mut self,
        type_id: TypeId,
    ) -> Result<HirNominalId, HirConstructionFailure> {
        if let Some(id) = self.nominals_by_type.get(&type_id) {
            return Ok(*id);
        }
        self.lower_type_id(type_id)?;
        if !self.type_environment.custom_members_published(type_id) {
            return Err(InfrastructureFailure::hir_transformation(
                "HIR nominal type has no completed canonical members",
            )
            .into());
        }
        let definition = self
            .type_environment
            .custom_type_for(type_id)
            .ok_or_else(|| {
                InfrastructureFailure::hir_transformation(
                    "HIR nominal type has no custom definition",
                )
            })?;
        let path = definition.path;
        let has_variants = definition.has_variants();
        if has_variants {
            let id = self.allocate_choice_id();
            self.nominals_by_type
                .insert(type_id, HirNominalId::Choice(id));
            self.side_table.bind_choice_name(id, path);
            let index = id.0 as usize;
            debug_assert_eq!(index, self.module.choices.len());
            self.module.choices.push(HirChoice {
                frontend_type_id: type_id,
                common_fields: Vec::new(),
                variants: Vec::new(),
            });
            let common_fields = self.lower_choice_common_fields(type_id)?;
            let variants = self.lower_choice_variants_for_type_id(type_id)?;
            self.module.choices[index].common_fields = common_fields;
            self.module.choices[index].variants = variants;
            Ok(HirNominalId::Choice(id))
        } else {
            let fields: Vec<_> = self
                .type_environment
                .fields_for(type_id)
                .ok_or_else(|| {
                    InfrastructureFailure::hir_transformation("Struct has no canonical fields")
                })?
                .iter()
                .map(|field| (field.name, field.type_id, field.span))
                .collect();
            let id = self.allocate_struct_id();
            let mut hir_fields = Vec::with_capacity(fields.len());
            for (name, field_type, span) in fields {
                let ty = self.lower_type_id(field_type)?;
                let field_id = self.allocate_field_id();
                self.fields_by_struct_and_name.insert((id, name), field_id);
                self.side_table.bind_field_name(field_id, name);
                self.side_table
                    .map_ast_to_hir(span, HirLocation::Field(field_id));
                self.side_table
                    .map_hir_source_span(HirLocation::Field(field_id), span);
                hir_fields.push(HirField { id: field_id, ty });
            }
            self.nominals_by_type
                .insert(type_id, HirNominalId::Struct(id));
            self.side_table.bind_struct_name(id, path);
            self.push_struct(HirStruct {
                id,
                frontend_type_id: type_id,
                fields: hir_fields,
            });
            Ok(HirNominalId::Struct(id))
        }
    }

    pub(crate) fn struct_id_for_type(
        &mut self,
        type_id: TypeId,
    ) -> Result<StructId, HirConstructionFailure> {
        match self.register_nominal_type(type_id)? {
            HirNominalId::Struct(id) => Ok(id),
            HirNominalId::Choice(_) => Err(InfrastructureFailure::hir_transformation(
                "Expected field-only custom type",
            )
            .into()),
        }
    }

    pub(crate) fn choice_id_for_type(
        &mut self,
        type_id: TypeId,
    ) -> Result<ChoiceId, HirConstructionFailure> {
        match self.register_nominal_type(type_id)? {
            HirNominalId::Choice(id) => Ok(id),
            HirNominalId::Struct(_) => Err(InfrastructureFailure::hir_transformation(
                "Expected variant-bearing custom type",
            )
            .into()),
        }
    }

    pub(crate) fn common_field_id_for_selector(
        &mut self,
        type_id: TypeId,
        index: u32,
        name: StringId,
        result_type: TypeId,
    ) -> Result<FieldId, HirConstructionFailure> {
        let canonical_name = self
            .type_environment
            .fields_for(type_id)
            .and_then(|fields| fields.get(index as usize))
            .and_then(|field| self.path_fork.try_component(field.name));
        if canonical_name != Some(name) {
            return Err(InfrastructureFailure::hir_transformation(
                "Common field selector name disagrees with canonical member",
            )
            .into());
        }
        self.common_field_id_for_type(type_id, index, result_type)
    }

    /// Translate a canonical common-member index to the physical HIR field.
    pub(crate) fn common_field_id_for_type(
        &mut self,
        type_id: TypeId,
        index: u32,
        result_type: TypeId,
    ) -> Result<FieldId, HirConstructionFailure> {
        let canonical = self
            .type_environment
            .fields_for(type_id)
            .and_then(|fields| fields.get(index as usize))
            .ok_or_else(|| {
                InfrastructureFailure::hir_transformation("Invalid common field selector")
            })?;
        if canonical.type_id != result_type {
            return Err(InfrastructureFailure::hir_transformation(
                "Common field selector type disagrees with canonical member",
            )
            .into());
        }
        let field = match self.register_nominal_type(type_id)? {
            HirNominalId::Struct(id) => self
                .struct_index_by_id
                .get(&id)
                .and_then(|&layout_index| self.module.structs.get(layout_index))
                .and_then(|layout| layout.fields.get(index as usize))
                .map(|field| field.id),
            HirNominalId::Choice(id) => self
                .module
                .choices
                .get(id.0 as usize)
                .and_then(|layout| layout.common_fields.get(index as usize))
                .map(|field| field.id),
        };
        field.ok_or_else(|| {
            InfrastructureFailure::hir_transformation("Missing HIR common field selector").into()
        })
    }

    pub(crate) fn lower_choice_common_fields(
        &mut self,
        type_id: TypeId,
    ) -> Result<Vec<HirChoiceCommonField>, HirConstructionFailure> {
        let fields: Vec<_> = self
            .type_environment
            .fields_for(type_id)
            .ok_or_else(|| {
                InfrastructureFailure::hir_transformation("Choice has no common field metadata")
            })?
            .iter()
            .map(|field| (field.name, field.type_id, field.span))
            .collect();
        let mut lowered = Vec::with_capacity(fields.len());
        for (name, type_id, span) in fields {
            let ty = self.lower_type_id(type_id)?;
            let id = self.allocate_field_id();
            self.side_table.bind_field_name(id, name);
            self.side_table.map_ast_to_hir(span, HirLocation::Field(id));
            self.side_table
                .map_hir_source_span(HirLocation::Field(id), span);
            let name = self.path_fork.try_component(name).ok_or_else(|| {
                InfrastructureFailure::hir_transformation("Choice common field is missing a name")
            })?;
            lowered.push(HirChoiceCommonField { id, name, ty });
        }
        Ok(lowered)
    }

    pub(crate) fn lower_choice_variants_for_type_id(
        &mut self,
        type_id: TypeId,
    ) -> Result<Vec<crate::compiler_frontend::hir::module::HirChoiceVariant>, HirConstructionFailure>
    {
        // Copy compact variant facts before allocating/lowering fields. This keeps
        // the TypeEnvironment as the single metadata owner while avoiding a long
        // immutable borrow across `self` mutations.
        let variant_definitions = {
            let Some(variants) = self
                .type_environment
                .variants_for(type_id)
                .filter(|variants| !variants.is_empty())
            else {
                return Err(InfrastructureFailure::hir_transformation(format!(
                    "Choice TypeId {:?} has no variant metadata",
                    type_id
                ))
                .into());
            };

            let mut lowered_variants = Vec::with_capacity(variants.len());
            for variant in variants {
                let mut lowered_fields = Vec::with_capacity(variant.payload.len());
                for field in variant.payload.iter() {
                    let Some(field_name) = self.path_fork.try_component(field.name) else {
                        return Err(InfrastructureFailure::hir_transformation(
                            "Choice variant field is missing a name",
                        )
                        .into());
                    };
                    lowered_fields.push((field_name, field.type_id));
                }

                lowered_variants.push((variant.name, lowered_fields));
            }

            lowered_variants
        };

        let mut hir_variants = Vec::with_capacity(variant_definitions.len());
        for (variant_name, variant_fields) in variant_definitions {
            let mut hir_variant_fields = Vec::with_capacity(variant_fields.len());

            for (field_name, field_type_id) in variant_fields {
                let field_type = self.lower_type_id(field_type_id)?;
                hir_variant_fields.push(HirChoiceField {
                    name: field_name,
                    ty: field_type,
                });
            }

            hir_variants.push(HirChoiceVariant {
                name: variant_name,
                fields: hir_variant_fields,
            });
        }

        Ok(hir_variants)
    }
}
