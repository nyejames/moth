//! Stable nominal blueprints and generated-local nominal reconstruction.

use super::preparation_freeze::ModuleMaterialisationCapture;
#[cfg(test)]
use super::preparation_freeze::ModuleMaterialisationPreparation;
use super::semantic_closure::collect_reachable_nominal_identities;
use super::stable_types::{
    GeneratedFoldedValueMaterialiser, GeneratedValueMaterialisationServices,
    MaterialisationNominalSource, StableGenericParameter,
};
use crate::compiler_frontend::ast::ast_nodes::{
    ChoiceVariant, ChoiceVariantPayload, Declaration, DeclarationShell, DeclarationValue,
};
use crate::compiler_frontend::ast::const_values::store::{ConstValueStore, ConstValueStoreError};
use crate::compiler_frontend::ast::module_ast::environment::builder::import_projection::values::{
    ImportedRootMetadata, import_folded_value,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTypeIdentity, CanonicalTypeProjectionContext, ExportedGenericParameterIdentity,
    ExternalOpaqueTypeIdentity, GenericDeclarationOrigin, canonical_builtin_for_key,
    intern_canonical_builtin, project_type_id_to_canonical_identity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CapacityResource;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::datatypes::definitions::{
    CustomTypeDefinition, CustomVariantDefinition, FieldDefinition, TypeDefinition,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::generic_parameters::{GenericLimit, TypeParameterId};
use crate::compiler_frontend::datatypes::ids::{
    BuiltinTypeConstructor, GenericParameterId, NominalTypeId, TypeConstructor, TypeId,
};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::folded_value::{
    FoldedValueGenericParameterResolver, PublicFoldedValue,
};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::public_interface::PublicDeclarationSemantics;
use crate::compiler_frontend::semantic_identity::OriginTypeCategory;
use crate::compiler_frontend::semantic_identity::{ModuleRootRole, OriginDeclarationId};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;
/// Immutable requester-owned definition used to project one nominal into a generated-local
/// type environment.
///
/// The blueprint carries owned names, stable type identities and declaration-local generic
/// parameter slots, plus stable source locations used only for diagnostic and resource-origin
/// provenance. It contains no requester `TypeId`, `NominalTypeId`, `GenericParameterId`,
/// `PathId` or `StringId`. Registering every shell before populating members makes mutually
/// referential definitions safe without reopening the requester environment during materialisation.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct NominalMaterialisationBlueprint {
    pub(super) generic_parameters: Box<[StableGenericParameter]>,
    pub(super) definition: NominalMaterialisationDefinition,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct NominalMaterialisationDefinition {
    pub(super) fields: Box<[NominalFieldBlueprint]>,
    pub(super) variants: Box<[NominalChoiceVariantBlueprint]>,
}

#[derive(Clone)]
pub(super) struct NominalFieldBlueprint {
    pub(super) private: bool,
    pub(super) default_sites: crate::compiler_frontend::folded_value::FoldedSites,
    pub(super) name: String,
    pub(super) field_type: MaterialisationTypeBlueprint,
    pub(super) folded_default: Option<PublicFoldedValue>,
    /// Exact authored range used when materialising diagnostics and resource origins.
    pub(super) span: Option<crate::compiler_frontend::source::SourceSpan>,
}

impl PartialEq for NominalFieldBlueprint {
    fn eq(&self, other: &Self) -> bool {
        // WHY: `location` is diagnostic provenance only; it never decides semantic agreement,
        // because imported projections legitimately carry the default range.
        self.name == other.name
            && self.private == other.private
            && self.field_type == other.field_type
            && self.folded_default == other.folded_default
    }
}

impl Eq for NominalFieldBlueprint {}

impl NominalFieldBlueprint {
    fn merge_provenance_from(&mut self, other: &Self) {
        if self.span.is_none() {
            self.span = other.span;
        }
        if self.default_sites.is_empty() {
            self.default_sites.clone_from(&other.default_sites);
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct NominalChoiceVariantBlueprint {
    pub(super) name: String,
    pub(super) tag: usize,
    pub(super) payload_fields: Box<[NominalFieldBlueprint]>,
}

/// Closed type shape used inside a nominal blueprint.
///
/// Canonical identities cover stable closed leaves. Declaration-local parameters and shapes that
/// contain them remain explicit so private generic nominals never acquire exported parameter
/// identities merely to support generated-local layout.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum MaterialisationTypeBlueprint {
    Canonical(CanonicalTypeIdentity),
    GenericParameter(usize),
    Collection {
        element: Box<MaterialisationTypeBlueprint>,
        fixed_capacity: Option<usize>,
    },
    OrderedMap {
        key: Box<MaterialisationTypeBlueprint>,
        value: Box<MaterialisationTypeBlueprint>,
    },
    Option(Box<MaterialisationTypeBlueprint>),
    GenericInstance {
        base: CanonicalTypeIdentity,
        arguments: Box<[MaterialisationTypeBlueprint]>,
    },
}

impl NominalMaterialisationBlueprint {
    pub(super) fn has_trait_limits(&self) -> bool {
        self.generic_parameters
            .iter()
            .any(|parameter| !parameter.limit.traits().is_empty())
    }

    /// Rebind trait limits after the local trait definitions have been installed.
    pub(super) fn restore_parameter_limits(
        &self,
        type_id: TypeId,
        types: &mut TypeEnvironment,
        traits: &TraitEnvironment,
    ) -> Result<(), InfrastructureFailure> {
        let list_id = types
            .generic_parameter_list_id_for_type(type_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Materialised nominal with retained limits has no generic parameter list",
                )
            })?;
        let parameters = types.generic_parameters(list_id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Materialised nominal generic parameter list is missing",
            )
        })?;
        if parameters.parameters.len() != self.generic_parameters.len() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Materialised nominal generic parameter count disagrees with its blueprint",
            ));
        }

        let mut limits_by_local = FxHashMap::default();
        let mut canonical_by_local = FxHashMap::default();
        for (slot, (retained, local)) in self
            .generic_parameters
            .iter()
            .zip(&parameters.parameters)
            .enumerate()
        {
            let limit = retained.limit.try_map_trait(|identity| {
                traits.id_for_canonical_identity(identity).ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        format!(
                            "Materialised nominal limit {identity:?} has no local trait definition"
                        ),
                    )
                })
            })?;
            if limit == local.limit {
                continue;
            }
            // Only unresolved trait slots are left empty at shell registration.
            if local.limit != GenericLimit::Unrestricted || limit.traits().is_empty() {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Materialised nominal limit disagrees with its retained blueprint",
                ));
            }
            let slot = TypeParameterId(slot as u32);
            limits_by_local.insert(slot, limit);
            canonical_by_local.insert(slot, local.id);
        }
        if !limits_by_local.is_empty() {
            types.update_generic_parameter_bounds(list_id, &limits_by_local, &canonical_by_local);
        }
        Ok(())
    }

    pub(super) fn merge_provenance_from(&mut self, other: &Self) {
        for (field, other_field) in self
            .definition
            .fields
            .iter_mut()
            .zip(&other.definition.fields)
        {
            field.merge_provenance_from(other_field);
        }
        for (variant, other_variant) in self
            .definition
            .variants
            .iter_mut()
            .zip(&other.definition.variants)
        {
            for (field, other_field) in variant
                .payload_fields
                .iter_mut()
                .zip(&other_variant.payload_fields)
            {
                field.merge_provenance_from(other_field);
            }
        }
    }
}
impl MaterialisationTypeBlueprint {
    pub(super) fn collect_nominal_identities(
        &self,
        identities: &mut FxHashSet<CanonicalTypeIdentity>,
    ) {
        match self {
            Self::Canonical(identity) => {
                collect_reachable_nominal_identities(identity, identities);
            }
            Self::GenericParameter(_) => {}
            Self::Collection { element, .. } | Self::Option(element) => {
                element.collect_nominal_identities(identities);
            }
            Self::OrderedMap { key, value } => {
                key.collect_nominal_identities(identities);
                value.collect_nominal_identities(identities);
            }
            Self::GenericInstance { base, arguments } => {
                identities.insert(base.clone());
                for argument in arguments {
                    argument.collect_nominal_identities(identities);
                }
            }
        }
    }
}
pub(super) fn materialised_nominal_declaration(
    local_path: PathId,
    type_id: TypeId,
    type_environment: &TypeEnvironment,
) -> Result<Declaration, InfrastructureFailure> {
    let shell = match type_environment.get(type_id) {
        Some(TypeDefinition::Custom(_)) => DeclarationShell::Custom,
        _ => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Materialised nominal binding has no Custom Type definition",
            ));
        }
    };
    Ok(Declaration {
        id: local_path,
        type_id,
        type_syntax: None,
        value: DeclarationValue::Shell(shell),
        value_mode: ValueMode::ImmutableReference,
        binding_span: None,
        config_contract: None,
    })
}

pub(super) fn materialised_struct_fields(
    type_id: TypeId,
    type_environment: &mut TypeEnvironment,
    blueprint: &NominalMaterialisationBlueprint,
    nominal_source: &impl MaterialisationNominalSource,
    services: &mut GeneratedValueMaterialisationServices<'_>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<Option<Vec<Declaration>>, ConstValueStoreError> {
    if !matches!(
        type_environment.get(type_id),
        Some(TypeDefinition::Custom(_))
    ) {
        return Ok(None);
    }
    let Some(fields) = type_environment.fields_for(type_id).map(<[_]>::to_vec) else {
        return Ok(None);
    };
    let declarations = materialised_fields(
        &fields,
        &blueprint.definition.fields,
        type_environment,
        nominal_source,
        services,
        string_table,
        path_fork,
    )?;
    Ok(Some(declarations))
}

fn materialised_fields(
    fields: &[FieldDefinition],
    blueprint_fields: &[NominalFieldBlueprint],
    type_environment: &mut TypeEnvironment,
    nominal_source: &impl MaterialisationNominalSource,
    services: &mut GeneratedValueMaterialisationServices<'_>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<Vec<Declaration>, ConstValueStoreError> {
    if fields.len() != blueprint_fields.len() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            "Materialised struct field count disagrees with its stable blueprint",
        )
        .into());
    }
    let mut declarations = Vec::with_capacity(fields.len());
    for (field, blueprint_field) in fields.iter().zip(blueprint_fields) {
        let field_name_matches = path_fork
            .component(field.name)
            .is_some_and(|name| string_table.resolve(name) == blueprint_field.name);
        if !field_name_matches {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Materialised struct field name disagrees with its stable blueprint",
            )
            .into());
        }
        let field_span = blueprint_field.span;
        let value = if let Some(default) = blueprint_field.folded_default.as_ref() {
            let mut materialiser = GeneratedFoldedValueMaterialiser {
                type_environment,
                external_registry: services.external_registry,
                nominal_source,
                module_resources: Rc::clone(&services.module_resources),
                path_fork,
            };
            let value_id = import_folded_value(
                &mut materialiser,
                default,
                field.type_id,
                services.const_values,
                string_table,
                ImportedRootMetadata::new(
                    services.budget_span,
                    services.budget_owner.as_ref(),
                    field_span,
                )
                .with_sites(&blueprint_field.default_sites, None),
            )?;
            DeclarationValue::Default(value_id)
        } else {
            DeclarationValue::Absent
        };
        declarations.push(Declaration {
            id: field.name,
            type_id: field.type_id,
            type_syntax: None,
            value_mode: ValueMode::ImmutableReference,
            value,
            binding_span: field_span,
            config_contract: None,
        });
    }
    Ok(declarations)
}

pub(super) fn materialised_variant_shells(
    type_id: TypeId,
    type_environment: &mut TypeEnvironment,
    blueprint: &NominalMaterialisationBlueprint,
    nominal_source: &impl MaterialisationNominalSource,
    services: &mut GeneratedValueMaterialisationServices<'_>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<Vec<ChoiceVariant>, ConstValueStoreError> {
    let variants = type_environment
        .variants_for(type_id)
        .unwrap_or_default()
        .to_vec();
    if variants.len() != blueprint.definition.variants.len() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            "Materialised variant count disagrees with its stable blueprint",
        )
        .into());
    }
    let mut shells = Vec::with_capacity(variants.len());
    for (variant, stable) in variants.iter().zip(&blueprint.definition.variants) {
        if string_table.resolve(variant.name) != stable.name || variant.tag != stable.tag {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Materialised variant disagrees with its stable blueprint",
            )
            .into());
        }
        let fields = materialised_fields(
            &variant.payload,
            &stable.payload_fields,
            type_environment,
            nominal_source,
            services,
            string_table,
            path_fork,
        )?;
        shells.push(ChoiceVariant {
            id: variant.name,
            payload: if fields.is_empty() {
                ChoiceVariantPayload::Unit
            } else {
                ChoiceVariantPayload::Record { fields }
            },
            span: variant.span,
        });
    }
    Ok(shells)
}
impl ModuleMaterialisationCapture {
    /// Freeze every requester-visible nominal definition into owned, stable semantic data.
    ///
    /// Imported and local aliases can add several lookup paths for the same nominal. The
    /// canonical identity is the sole blueprint key, so each definition is captured once in
    /// deterministic identity order.
    pub(super) fn install_nominal_blueprints(
        &mut self,
        const_values: &ConstValueStore,
        resources: &ModuleResourceTable,
        path_fork: &crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        let mut nominal_type_ids = FxHashMap::default();
        for (identity, type_id) in self.type_environment.canonical_type_identities() {
            if matches!(
                identity,
                CanonicalTypeIdentity::SourceNominal(_)
                    | CanonicalTypeIdentity::ModulePrivateNominal(_)
            ) {
                nominal_type_ids.entry(identity.clone()).or_insert(type_id);
            }
        }

        let mut nominal_type_ids = nominal_type_ids.into_iter().collect::<Vec<_>>();
        nominal_type_ids.sort_by(|left, right| left.0.cmp(&right.0));

        for (identity, type_id) in nominal_type_ids {
            // An inherited blueprint is the original declaration's authority, including its
            // source and default provenance that the generated shell cannot recover.
            if self.nominal_blueprints.contains_key(&identity) {
                continue;
            }
            let blueprint =
                self.nominal_blueprint(const_values, &identity, type_id, resources, path_fork)?;
            self.nominal_blueprints.insert(identity, blueprint);
        }
        Ok(())
    }

    fn nominal_blueprint(
        &self,
        const_values: &ConstValueStore,
        identity: &CanonicalTypeIdentity,
        type_id: TypeId,
        resources: &ModuleResourceTable,
        path_fork: &crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    ) -> Result<NominalMaterialisationBlueprint, InfrastructureFailure> {
        let Some(TypeDefinition::Custom(custom)) = self.type_environment.get(type_id) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Materialisation nominal blueprint target is not a struct or choice",
            ));
        };
        let generic_parameter_list_id = custom.generic_parameters;

        let (generic_parameters, parameter_slots) = if let Some(generic_parameter_list_id) =
            generic_parameter_list_id
        {
            let generic_parameter_list = self
                .type_environment
                .generic_parameters(generic_parameter_list_id)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Materialisation nominal references a missing generic parameter list",
                    )
                })?;
            let parameter_slots = generic_parameter_list
                .parameters
                .iter()
                .enumerate()
                .map(|(index, parameter)| (parameter.id, index))
                .collect::<FxHashMap<_, _>>();
            let exported_owner = match identity {
                // Descendant shells substitute their own slots. Only the named owner exports them.
                CanonicalTypeIdentity::SourceNominal(origin)
                    if !origin.member_route().is_empty() || origin.const_site().is_some() =>
                {
                    None
                }
                CanonicalTypeIdentity::SourceNominal(origin) => {
                    Some(GenericDeclarationOrigin::nominal_type(origin.clone())?)
                }
                CanonicalTypeIdentity::ModulePrivateNominal(_) => None,
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Materialisation generic parameter owner is not nominal",
                    ));
                }
            };
            let public_parameters = if exported_owner.is_some() {
                self.public_nominal_generic_parameters(identity)?
            } else {
                None
            };
            if let Some(public_parameters) = public_parameters
                && public_parameters.len() != generic_parameter_list.parameters.len()
            {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Materialisation nominal public generic surface has inconsistent arity",
                ));
            }

            let generic_parameters = generic_parameter_list
                .parameters
                .iter()
                .enumerate()
                .map(|(position, parameter)| {
                    let name = self.string_table.resolve(parameter.name).to_owned();
                    let limit = parameter.limit.try_map_trait(|trait_id| {
                        self.trait_environment
                            .canonical_identity_for_id(*trait_id)
                            .cloned()
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(
                                    CompilerStage::GenericMaterialisation,
                                    "Materialisation nominal limit has no canonical trait identity",
                                )
                            })
                    })?;
                    let exported_identity = if let Some(public_parameters) = public_parameters {
                        let public_parameter = &public_parameters[position];
                        if Some(public_parameter.identity.declaration_origin()) != exported_owner.as_ref()
                            || public_parameter.identity.position() != position as u32
                            || public_parameter.limit != limit
                        {
                            return Err(InfrastructureFailure::internal(
                                CompilerStage::GenericMaterialisation,
                                "Materialisation nominal public generic slot disagrees with its local definition",
                            ));
                        }
                        Some(public_parameter.identity.clone())
                    } else {
                        exported_owner.as_ref().map(|owner| {
                            ExportedGenericParameterIdentity::new(
                                owner.clone(),
                                position as u32,
                                name.clone(),
                            )
                        })
                    };
                    Ok(StableGenericParameter {
                        name,
                        exported_identity,
                        limit,
                    })
                })
                .collect::<Result<Box<[_]>, InfrastructureFailure>>()?;
            (generic_parameters, parameter_slots)
        } else {
            (
                Box::<[StableGenericParameter]>::default(),
                FxHashMap::default(),
            )
        };

        let definition = NominalMaterialisationDefinition {
            fields: self.nominal_field_blueprints(
                const_values,
                &custom.fields,
                &parameter_slots,
                self.resolved_struct_fields_by_path
                    .get(&custom.path)
                    .map(Vec::as_slice),
                resources,
                path_fork,
            )?,
            variants: self.nominal_choice_blueprints(
                const_values,
                &custom.variants,
                &parameter_slots,
                self.choice_variant_shells_by_path
                    .get(&custom.path)
                    .map(Vec::as_slice),
                resources,
                path_fork,
            )?,
        };

        Ok(NominalMaterialisationBlueprint {
            generic_parameters,
            definition,
        })
    }

    fn public_nominal_generic_parameters(
        &self,
        identity: &CanonicalTypeIdentity,
    ) -> Result<
        Option<&[crate::compiler_frontend::public_interface::PublicGenericParameterSurface]>,
        InfrastructureFailure,
    > {
        let CanonicalTypeIdentity::SourceNominal(origin) = identity else {
            return Ok(None);
        };
        let Some(record) = self
            .binding_environment
            .imported_declarations_by_origin
            .get(&OriginDeclarationId::Type(origin.clone()))
        else {
            return Ok(None);
        };
        match &record.semantics {
            PublicDeclarationSemantics::Custom(semantics) => {
                Ok(Some(&semantics.generic_parameters))
            }
            _ => Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Materialisation nominal origin resolved to a non-nominal public declaration",
            )),
        }
    }

    fn nominal_field_blueprints(
        &self,
        const_values: &ConstValueStore,
        fields: &[FieldDefinition],
        parameter_slots: &FxHashMap<GenericParameterId, usize>,
        declarations: Option<&[Declaration]>,
        resources: &ModuleResourceTable,
        path_fork: &crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    ) -> Result<Box<[NominalFieldBlueprint]>, InfrastructureFailure> {
        fields
            .iter()
            .enumerate()
            .map(|(index, field)| {
                let name = path_fork.component(field.name).ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Materialisation nominal field path has no defining name",
                    )
                })?;
                let field_declaration = declarations
                    .and_then(|fields| fields.get(index))
                    .filter(|declaration| declaration.id == field.name);
                let (folded_default, default_sites) = self.stable_default(
                    const_values,
                    field_declaration.and_then(|declaration| declaration.value.default()),
                    resources,
                    path_fork,
                )?;
                let authored_span = field_declaration
                    .map(|declaration| declaration.binding_span)
                    .unwrap_or(field.span);
                Ok(NominalFieldBlueprint {
                    private: self.type_environment.is_private_field(field.name),
                    default_sites,
                    name: self.string_table.resolve(name).to_owned(),
                    field_type: self
                        .materialisation_type_blueprint(field.type_id, parameter_slots)?,
                    folded_default,
                    span: authored_span,
                })
            })
            .collect::<Result<Box<[_]>, InfrastructureFailure>>()
    }

    fn nominal_choice_blueprints(
        &self,
        const_values: &ConstValueStore,
        variants: &[CustomVariantDefinition],
        parameter_slots: &FxHashMap<GenericParameterId, usize>,
        declarations: Option<&[ChoiceVariant]>,
        resources: &ModuleResourceTable,
        path_fork: &crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    ) -> Result<Box<[NominalChoiceVariantBlueprint]>, InfrastructureFailure> {
        variants
            .iter()
            .map(|variant| {
                let payload_fields = self.nominal_field_blueprints(
                    const_values,
                    &variant.payload,
                    parameter_slots,
                    declarations
                        .and_then(|rows| rows.get(variant.tag))
                        .filter(|row| row.id == variant.name)
                        .map(ChoiceVariant::fields),
                    resources,
                    path_fork,
                )?;
                Ok(NominalChoiceVariantBlueprint {
                    name: self.string_table.resolve(variant.name).to_owned(),
                    tag: variant.tag,
                    payload_fields,
                })
            })
            .collect::<Result<Box<[_]>, InfrastructureFailure>>()
    }

    pub(super) fn materialisation_type_blueprint(
        &self,
        type_id: TypeId,
        parameter_slots: &FxHashMap<GenericParameterId, usize>,
    ) -> Result<MaterialisationTypeBlueprint, InfrastructureFailure> {
        let definition = self.type_environment.get(type_id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Materialisation nominal member references an unknown local type",
            )
        })?;
        match definition {
            TypeDefinition::GenericParameter(parameter) => parameter_slots
                .get(&parameter.id)
                .copied()
                .map(MaterialisationTypeBlueprint::GenericParameter)
                .or_else(|| {
                    self.type_environment
                        .canonical_identity_for_type_id(type_id)
                        .cloned()
                        .map(MaterialisationTypeBlueprint::Canonical)
                })
                .ok_or_else(|| {
                    InfrastructureFailure::internal(CompilerStage::GenericMaterialisation,
                        "Materialisation nominal member references a foreign unresolved generic parameter",
                    )
                }),
            TypeDefinition::Builtin(builtin) => Ok(MaterialisationTypeBlueprint::Canonical(
                CanonicalTypeIdentity::Builtin(canonical_builtin_for_key(builtin.key)),
            )),
            TypeDefinition::Custom(_) => {
                self.type_environment
                    .canonical_identity_for_type_id(type_id)
                    .cloned()
                    .map(MaterialisationTypeBlueprint::Canonical)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::GenericMaterialisation, format!(
                            "Materialisation nominal member TypeId({}) has no canonical identity: {definition:?}",
                            type_id.0,
                        ))
                    })
            }
            TypeDefinition::External(external) => {
                let (package, symbol_path) = self
                    .external_package_registry
                    .resolve_type_package_and_symbol_path(external.type_id)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::GenericMaterialisation,
                            "Materialisation nominal external member type is absent from the binding registry",
                        )
                    })?;
                Ok(MaterialisationTypeBlueprint::Canonical(
                    CanonicalTypeIdentity::ExternalOpaque(ExternalOpaqueTypeIdentity::new(
                        package,
                        symbol_path.clone(),
                    )),
                ))
            }
            TypeDefinition::Constructed(constructed) => {
                self.constructed_materialisation_type_blueprint(constructed, parameter_slots)
            }
            TypeDefinition::GenericInstance(instance) => {
                let base_type_id = self
                    .type_environment
                    .type_id_for_nominal_id(instance.base)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::GenericMaterialisation,
                            "Materialisation generic instance has no nominal base type",
                        )
                    })?;
                let base = self
                    .type_environment
                    .canonical_identity_for_type_id(base_type_id)
                    .cloned()
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::GenericMaterialisation,
                            "Materialisation generic instance base has no canonical identity",
                        )
                    })?;
                let arguments = instance
                    .arguments
                    .iter()
                    .map(|argument| {
                        self.materialisation_type_blueprint(*argument, parameter_slots)
                    })
                    .collect::<Result<Box<[_]>, _>>()?;
                Ok(MaterialisationTypeBlueprint::GenericInstance { base, arguments })
            }
            TypeDefinition::Function(_) => Err(InfrastructureFailure::internal(CompilerStage::GenericMaterialisation,
                "Materialisation nominal member cannot contain a function type",
            )),
        }
    }

    fn constructed_materialisation_type_blueprint(
        &self,
        constructed: &crate::compiler_frontend::datatypes::definitions::ConstructedTypeDefinition,
        parameter_slots: &FxHashMap<GenericParameterId, usize>,
    ) -> Result<MaterialisationTypeBlueprint, InfrastructureFailure> {
        let arguments = constructed.arguments.as_ref();
        let project = |type_id| self.materialisation_type_blueprint(type_id, parameter_slots);
        match constructed.constructor {
            TypeConstructor::Builtin(BuiltinTypeConstructor::Collection { fixed_capacity }) => {
                let [element] = arguments else {
                    return Err(materialisation_type_arity_error(
                        "collection",
                        1,
                        arguments.len(),
                    ));
                };
                Ok(MaterialisationTypeBlueprint::Collection {
                    element: Box::new(project(*element)?),
                    fixed_capacity,
                })
            }
            TypeConstructor::Builtin(BuiltinTypeConstructor::OrderedMap) => {
                let [key, value] = arguments else {
                    return Err(materialisation_type_arity_error(
                        "ordered map",
                        2,
                        arguments.len(),
                    ));
                };
                Ok(MaterialisationTypeBlueprint::OrderedMap {
                    key: Box::new(project(*key)?),
                    value: Box::new(project(*value)?),
                })
            }
            TypeConstructor::Builtin(BuiltinTypeConstructor::Option) => {
                let [inner] = arguments else {
                    return Err(materialisation_type_arity_error(
                        "option",
                        1,
                        arguments.len(),
                    ));
                };
                Ok(MaterialisationTypeBlueprint::Option(Box::new(project(
                    *inner,
                )?)))
            }
        }
    }
}

fn materialisation_type_arity_error(
    shape: &str,
    expected: usize,
    actual: usize,
) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::GenericMaterialisation,
        format!(
            "Materialisation {shape} type has malformed arity: expected {expected}, found {actual}",
        ),
    )
}

pub(super) fn intern_generated_canonical_type(
    identity: &CanonicalTypeIdentity,
    type_environment: &mut TypeEnvironment,
    external_registry: &ExternalPackageRegistry,
    nominal_source: &impl MaterialisationNominalSource,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<TypeId, ConstValueStoreError> {
    if let Some(type_id) = type_environment.type_id_for_canonical_identity(identity) {
        return Ok(type_id);
    }

    let type_id = match identity {
        CanonicalTypeIdentity::Builtin(builtin) => {
            match intern_canonical_builtin(*builtin, type_environment) {
                Some(type_id) => type_id,
                // `Error` is a source-declared nominal, so its `TypeId` must come from the
                // declaring environment rather than the seeded builtin layout.
                None => type_environment
                    .type_id_for_canonical_identity(identity)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::GenericMaterialisation,
                            "Generated canonical Error type has no declaring-context builtin declaration",
                        )
                    })?,
            }
        }
        CanonicalTypeIdentity::Option(inner) => {
            let inner = intern_generated_canonical_type(
                inner,
                type_environment,
                external_registry,
                nominal_source,
                string_table,
                path_fork,
            )?;
            type_environment.intern_option(inner)
        }
        CanonicalTypeIdentity::Collection {
            element,
            fixed_capacity,
        } => {
            let element = intern_generated_canonical_type(
                element,
                type_environment,
                external_registry,
                nominal_source,
                string_table,
                path_fork,
            )?;
            type_environment.intern_collection(element, *fixed_capacity)
        }
        CanonicalTypeIdentity::OrderedMap { key, value } => {
            let key = intern_generated_canonical_type(
                key,
                type_environment,
                external_registry,
                nominal_source,
                string_table,
                path_fork,
            )?;
            let value = intern_generated_canonical_type(
                value,
                type_environment,
                external_registry,
                nominal_source,
                string_table,
                path_fork,
            )?;
            type_environment.intern_map(key, value)
        }
        // Nominal shells register their identity inside `intern_materialisation_nominal`
        // before fields are materialised, so recursive references resolve to the shell.
        // The epilogue registration below would only repeat that write, so return early.
        CanonicalTypeIdentity::SourceNominal(_)
        | CanonicalTypeIdentity::ModulePrivateNominal(_) => {
            return intern_materialisation_nominal(
                identity,
                nominal_source,
                type_environment,
                external_registry,
                string_table,
                path_fork,
            );
        }
        CanonicalTypeIdentity::ExternalOpaque(external) => {
            let (external_type_id, _) = external_registry
                .resolve_canonical_package_type_by_path(external.package(), external.symbol_path())
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Generated canonical external type is absent from the binding registry",
                    )
                })?;
            type_environment.intern_external(external_type_id)
        }
        CanonicalTypeIdentity::GenericInstance { base, arguments } => {
            let base_identity = CanonicalTypeIdentity::SourceNominal(base.clone());
            let base_type_id = intern_generated_canonical_type(
                &base_identity,
                type_environment,
                external_registry,
                nominal_source,
                string_table,
                path_fork,
            )?;
            let nominal_id = match type_environment.get(base_type_id) {
                Some(TypeDefinition::Custom(definition)) => definition.id,
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Generated canonical generic base is not nominal",
                    )
                    .into());
                }
            };
            let mut interned_arguments = Vec::with_capacity(arguments.len());
            for argument in arguments.iter() {
                interned_arguments.push(intern_generated_canonical_type(
                    argument,
                    type_environment,
                    external_registry,
                    nominal_source,
                    string_table,
                    path_fork,
                )?);
            }
            type_environment
                .intern_generic_instance(nominal_id, interned_arguments.into_boxed_slice())
        }
        CanonicalTypeIdentity::ModulePrivateGenericInstance { base, arguments } => {
            let base_identity = CanonicalTypeIdentity::ModulePrivateNominal(base.clone());
            let base_type_id = intern_generated_canonical_type(
                &base_identity,
                type_environment,
                external_registry,
                nominal_source,
                string_table,
                path_fork,
            )?;
            let nominal_id = match type_environment.get(base_type_id) {
                Some(TypeDefinition::Custom(definition)) => definition.id,
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Generated private generic base is not nominal",
                    )
                    .into());
                }
            };
            let mut interned_arguments = Vec::with_capacity(arguments.len());
            for argument in arguments.iter() {
                interned_arguments.push(intern_generated_canonical_type(
                    argument,
                    type_environment,
                    external_registry,
                    nominal_source,
                    string_table,
                    path_fork,
                )?);
            }
            type_environment
                .intern_generic_instance(nominal_id, interned_arguments.into_boxed_slice())
        }
        CanonicalTypeIdentity::Function(function) => {
            let key = function.intern_key(|nested| {
                intern_generated_canonical_type(
                    nested,
                    type_environment,
                    external_registry,
                    nominal_source,
                    string_table,
                    path_fork,
                )
            })?;
            type_environment.intern_function(key)
        }
        CanonicalTypeIdentity::GenericParameter(_) => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Generated request retained an unresolved generic parameter",
            )
            .into());
        }
    };
    type_environment.register_canonical_identity(identity.clone(), type_id)?;
    Ok(type_id)
}
pub(super) fn intern_materialisation_type_blueprint(
    blueprint: &MaterialisationTypeBlueprint,
    generic_parameter_type_ids: &[TypeId],
    nominal_source: &impl MaterialisationNominalSource,
    type_environment: &mut TypeEnvironment,
    external_registry: &ExternalPackageRegistry,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<TypeId, ConstValueStoreError> {
    match blueprint {
        MaterialisationTypeBlueprint::Canonical(identity) => intern_generated_canonical_type(
            identity,
            type_environment,
            external_registry,
            nominal_source,
            string_table,
            path_fork,
        ),
        MaterialisationTypeBlueprint::GenericParameter(slot) => generic_parameter_type_ids
            .get(*slot)
            .copied()
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Materialisation nominal member references an invalid generic parameter slot",
                )
                .into()
            }),
        MaterialisationTypeBlueprint::Collection {
            element,
            fixed_capacity,
        } => {
            let element = intern_materialisation_type_blueprint(
                element,
                generic_parameter_type_ids,
                nominal_source,
                type_environment,
                external_registry,
                string_table,
                path_fork,
            )?;
            Ok(type_environment.intern_collection(element, *fixed_capacity))
        }
        MaterialisationTypeBlueprint::OrderedMap { key, value } => {
            let key = intern_materialisation_type_blueprint(
                key,
                generic_parameter_type_ids,
                nominal_source,
                type_environment,
                external_registry,
                string_table,
                path_fork,
            )?;
            let value = intern_materialisation_type_blueprint(
                value,
                generic_parameter_type_ids,
                nominal_source,
                type_environment,
                external_registry,
                string_table,
                path_fork,
            )?;
            Ok(type_environment.intern_map(key, value))
        }
        MaterialisationTypeBlueprint::Option(inner) => {
            let inner = intern_materialisation_type_blueprint(
                inner,
                generic_parameter_type_ids,
                nominal_source,
                type_environment,
                external_registry,
                string_table,
                path_fork,
            )?;
            Ok(type_environment.intern_option(inner))
        }
        MaterialisationTypeBlueprint::GenericInstance { base, arguments } => {
            let base_type_id = intern_generated_canonical_type(
                base,
                type_environment,
                external_registry,
                nominal_source,
                string_table,
                path_fork,
            )?;
            let nominal_id = match type_environment.get(base_type_id) {
                Some(TypeDefinition::Custom(definition)) => definition.id,
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Materialisation generic instance base is not nominal",
                    )
                    .into());
                }
            };
            let expected_arity = type_environment
                .generic_parameter_list_id_for_type(base_type_id)
                .and_then(|list_id| type_environment.generic_parameters(list_id))
                .map(|parameters| parameters.parameters.len())
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Materialisation generic instance base has no generic parameter list",
                    )
                })?;
            if arguments.len() != expected_arity {
                return Err(materialisation_type_arity_error(
                    "generic instance",
                    expected_arity,
                    arguments.len(),
                )
                .into());
            }
            let arguments = arguments
                .iter()
                .map(|argument| {
                    intern_materialisation_type_blueprint(
                        argument,
                        generic_parameter_type_ids,
                        nominal_source,
                        type_environment,
                        external_registry,
                        string_table,
                        path_fork,
                    )
                })
                .collect::<Result<Box<[_]>, _>>()?;
            Ok(type_environment.intern_generic_instance(nominal_id, arguments))
        }
    }
}

fn materialisation_nominal_path(
    identity: &CanonicalTypeIdentity,
    local_index: usize,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<PathId, ConstValueStoreError> {
    let mut path = PathId::ROOT;
    let mut push_component = |component: &str| -> Result<(), ConstValueStoreError> {
        let Some(next_path) = path_fork.try_intern_child(path, string_table.intern(component))
        else {
            return Err(token_lexical::compiler_capacity_exceeded(
                CapacityResource::PathNodes,
                None,
            )
            .into());
        };
        path = next_path;
        Ok(())
    };
    push_component("<materialised>")?;
    // A declaration-owned anonymous child has the same path as its receiving field.
    // A const-site path is local only; its canonical origin owns cross-module equality.
    let route = match identity {
        CanonicalTypeIdentity::SourceNominal(origin) => {
            if origin.const_site().is_some() {
                push_component("<literal>")?;
                push_component(&local_index.to_string())?;
            } else {
                push_component("source")?;
                append_materialisation_module_origin(origin.module_origin(), &mut push_component)?;
                if let Some(source) = origin.private_source() {
                    push_component("<private-source>")?;
                    push_component(source.relative_source_path())?;
                }
                push_component(origin_type_category_name(origin.category()))?;
                push_component(origin.defining_name())?;
            }
            origin.member_route()
        }
        CanonicalTypeIdentity::ModulePrivateNominal(identity) => {
            push_component("private")?;
            append_materialisation_module_origin(identity.module_origin(), &mut push_component)?;
            push_component(origin_type_category_name(identity.category()))?;
            push_component(identity.defining_path())?;
            identity.member_route()
        }
        _ => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Materialisation nominal path requested for a non-nominal identity",
            )
            .into());
        }
    };
    Ok(crate::compiler_frontend::ast::module_ast::environment::builder::import_projection::append_member_route(
        path, route, string_table, path_fork,
    )?)
}

fn append_materialisation_module_origin(
    origin: &crate::compiler_frontend::semantic_identity::StableModuleOriginIdentity,
    push_component: &mut impl FnMut(&str) -> Result<(), ConstValueStoreError>,
) -> Result<(), ConstValueStoreError> {
    let package_origin = match origin.package().origin() {
        crate::builder_surface::PackageOrigin::Core => "core",
        crate::builder_surface::PackageOrigin::Builder => "builder",
        crate::builder_surface::PackageOrigin::ProjectLocal => "project",
        crate::builder_surface::PackageOrigin::Dependency => "dependency",
    };
    let root_role = match origin.role() {
        ModuleRootRole::Normal => "normal",
        ModuleRootRole::Support => "support",
        ModuleRootRole::Entry => "entry",
        ModuleRootRole::Shared => "shared",
        ModuleRootRole::SyntheticProjectContext => "synthetic_project_context",
    };
    push_component(package_origin)?;
    push_component(&origin.package().source_package_key())?;
    push_component(root_role)?;
    for component in origin.logical_module_path().split('/') {
        if !component.is_empty() {
            push_component(component)?;
        }
    }
    push_component("<type>")
}

fn origin_type_category_name(category: OriginTypeCategory) -> &'static str {
    match category {
        OriginTypeCategory::Custom => "custom",
        OriginTypeCategory::TransparentAlias => "alias",
    }
}

fn intern_materialisation_nominal<N: MaterialisationNominalSource>(
    identity: &CanonicalTypeIdentity,
    nominal_source: &N,
    type_environment: &mut TypeEnvironment,
    external_registry: &ExternalPackageRegistry,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<TypeId, ConstValueStoreError> {
    // Only `intern_generated_canonical_type` calls this, and it has already checked that
    // the identity is unregistered; the registration below relies on that absence.
    let blueprint = nominal_source.nominal_blueprint(identity).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            format!(
                "Generated request nominal {identity:?} is absent from {}",
                N::SOURCE_LABEL
            ),
        )
    })?;

    // Only trait limits need a second step: their signatures can refer back to this shell
    // before their generated-local IDs exist. A numeric family already has stable identity.
    let generic_parameter_registration = (!blueprint.generic_parameters.is_empty()).then(|| {
        let numeric_limits_by_local = blueprint
            .generic_parameters
            .iter()
            .enumerate()
            .filter_map(|(position, parameter)| match parameter.limit {
                GenericLimit::Numeric(family) => Some((
                    TypeParameterId(position as u32),
                    GenericLimit::Numeric(family),
                )),
                GenericLimit::Unrestricted | GenericLimit::Trait { .. } => None,
            })
            .collect();
        type_environment.register_generic_parameter_list(
            blueprint
                .generic_parameters
                .iter()
                .enumerate()
                .map(|(index, parameter)| {
                    (
                        TypeParameterId(index as u32),
                        string_table.intern(&parameter.name),
                    )
                }),
            &numeric_limits_by_local,
        )
    });
    let generic_parameter_list_id = generic_parameter_registration
        .as_ref()
        .map(|registration| registration.list_id);
    let generated_path = materialisation_nominal_path(
        identity,
        type_environment.type_count(),
        string_table,
        path_fork,
    )?;
    let variants = blueprint
        .definition
        .variants
        .iter()
        .map(|variant| CustomVariantDefinition {
            name: string_table.intern(&variant.name),
            tag: variant.tag,
            payload: Box::new([]),
            span: None,
        })
        .collect();
    let (_, type_id) = type_environment.register_nominal_shell(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: generated_path,
        generic_parameters: generic_parameter_list_id,
        fields: Box::new([]),
        variants,
    });
    type_environment.register_canonical_identity(identity.clone(), type_id)?;

    let parameter_type_ids = if let Some(registration) = generic_parameter_registration {
        blueprint
            .generic_parameters
            .iter()
            .enumerate()
            .map(|(index, parameter)| {
                let parameter_id = registration
                    .canonical_by_local
                    .get(&TypeParameterId(index as u32))
                    .copied()
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Generated nominal parameter registration omitted a parameter slot",
                        )
                    })?;
                let parameter_type_id = type_environment
                    .type_id_for_generic_parameter(parameter_id)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Generated nominal parameter registration omitted its type handle",
                        )
                    })?;
                if let Some(exported_identity) = &parameter.exported_identity {
                    type_environment.register_canonical_identity(
                        CanonicalTypeIdentity::GenericParameter(exported_identity.clone()),
                        parameter_type_id,
                    )?;
                }
                Ok(parameter_type_id)
            })
            .collect::<Result<Vec<_>, InfrastructureFailure>>()?
    } else {
        Vec::new()
    };

    let nominal_path = type_environment
        .nominal_path(type_id)
        .copied()
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Generated custom nominal shell has no local path",
            )
        })?;
    let fields = blueprint
        .definition
        .fields
        .iter()
        .map(|field| {
            let Some(name) =
                path_fork.try_intern_child(nominal_path, string_table.intern(&field.name))
            else {
                return Err(token_lexical::compiler_capacity_exceeded(
                    CapacityResource::PathNodes,
                    field.span,
                )
                .into());
            };
            if field.private {
                type_environment.register_projected_private_field(name, type_id);
            }
            Ok(FieldDefinition {
                name,
                type_id: intern_materialisation_type_blueprint(
                    &field.field_type,
                    &parameter_type_ids,
                    nominal_source,
                    type_environment,
                    external_registry,
                    string_table,
                    path_fork,
                )?,
                span: field.span,
            })
        })
        .collect::<Result<Box<[_]>, ConstValueStoreError>>()?;
    let variants = blueprint
        .definition
        .variants
        .iter()
        .map(|variant| {
            let namespace_name = string_table.intern(
                crate::compiler_frontend::declaration_syntax::custom_type::VARIANT_NAMESPACE,
            );
            let namespace_path = path_fork
                .try_intern_child(nominal_path, namespace_name)
                .ok_or_else(|| {
                    token_lexical::compiler_capacity_exceeded(CapacityResource::PathNodes, None)
                })?;
            let variant_name = string_table.intern(&variant.name);
            let variant_path = path_fork
                .try_intern_child(namespace_path, variant_name)
                .ok_or_else(|| {
                    token_lexical::compiler_capacity_exceeded(CapacityResource::PathNodes, None)
                })?;
            let payload = variant
                .payload_fields
                .iter()
                .map(|field| {
                    let Some(name) =
                        path_fork.try_intern_child(variant_path, string_table.intern(&field.name))
                    else {
                        return Err(token_lexical::compiler_capacity_exceeded(
                            CapacityResource::PathNodes,
                            field.span,
                        )
                        .into());
                    };
                    if field.private {
                        type_environment.register_projected_private_field(name, type_id);
                    }
                    Ok(FieldDefinition {
                        name,
                        type_id: intern_materialisation_type_blueprint(
                            &field.field_type,
                            &parameter_type_ids,
                            nominal_source,
                            type_environment,
                            external_registry,
                            string_table,
                            path_fork,
                        )?,
                        span: field.span,
                    })
                })
                .collect::<Result<Box<[_]>, ConstValueStoreError>>()?;
            Ok(CustomVariantDefinition {
                name: variant_name,
                tag: variant.tag,
                payload,
                span: None,
            })
        })
        .collect::<Result<Box<[_]>, ConstValueStoreError>>()?;
    type_environment.update_nominal_members(type_id, fields, variants);

    Ok(type_id)
}

impl ModuleMaterialisationCapture {
    pub(super) fn stable_type_identity(
        &self,
        type_id: TypeId,
    ) -> Result<CanonicalTypeIdentity, InfrastructureFailure> {
        stable_type_identity(
            type_id,
            &self.type_environment,
            &self.external_package_registry,
        )
    }
}

#[cfg(test)]
impl ModuleMaterialisationPreparation {
    pub(super) fn stable_type_identity(
        &self,
        type_id: TypeId,
    ) -> Result<CanonicalTypeIdentity, InfrastructureFailure> {
        stable_type_identity(
            type_id,
            &self.type_environment,
            &self.external_package_registry,
        )
    }
}

pub(super) fn stable_type_identity(
    type_id: TypeId,
    type_environment: &TypeEnvironment,
    external_package_registry: &ExternalPackageRegistry,
) -> Result<CanonicalTypeIdentity, InfrastructureFailure> {
    with_registered_type_projection(type_environment, external_package_registry, |context| {
        project_type_id_to_canonical_identity(type_id, type_environment, context)
    })
}

pub(crate) fn with_registered_type_projection<R>(
    types: &TypeEnvironment,
    external_package_registry: &ExternalPackageRegistry,
    use_projection: impl FnOnce(&CanonicalTypeProjectionContext<'_>) -> R,
) -> R {
    use_projection(&registered_type_projection(
        types,
        external_package_registry,
    ))
}

pub(crate) fn registered_type_projection<'a>(
    types: &'a TypeEnvironment,
    external_package_registry: &'a ExternalPackageRegistry,
) -> CanonicalTypeProjectionContext<'a> {
    CanonicalTypeProjectionContext::new(
        types,
        &FoldedValueGenericParameterResolver,
        external_package_registry,
    )
    .with_registered_types(types)
}
#[cfg(test)]
#[path = "../tests/blueprint_tests.rs"]
mod blueprint_tests;
