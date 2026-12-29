//! Trait-requirement projection for authored exports and representation dependencies.
//!
//! Each direct trait binding joins exactly one resolved trait root. A trait reached through a
//! generic limit can contribute the same semantic record without an export binding.
//!
//! WHY: the trait-requirement projection validates method receiver `this_type`, maps direct
//! self-type occurrences to [`TraitSurfaceTypeIdentity::SelfType`] and projects field types and
//! every other `TypeId` through the existing canonical type projection. This separates trait
//! semantics from the per-binding declaration join and local finalisation.

use super::model::{
    PublicTraitCallback, PublicTraitMethodRequirement, PublicTraitReceiverAccess,
    PublicTraitRequirementKind, PublicTraitRequirementParameter, PublicTraitRequirementSites,
    PublicTraitRequirementSurface, PublicTraitReturnContract, PublicTraitSemantics,
    TraitSurfaceTypeIdentity,
};
use crate::compiler_frontend::ast::ResolvedPublicTraitRoot;
use crate::compiler_frontend::ast::statements::functions::FunctionParameter;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTypeProjectionContext, ExportedGenericParameterIdentity,
    GenericParameterOriginResolver, project_type_id_to_canonical_identity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::FunctionReturnContract;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{GenericParameterId, TypeId};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::semantic_identity::{
    ExportBinding, OriginDeclarationId, OriginTraitId,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::traits::definitions::{
    ResolvedTraitRequirement, TraitMethodRequirement, TraitReceiverRequirement,
    TraitRequirementKind,
};
use rustc_hash::FxHashMap;

/// A generic-parameter resolver that rejects every request.
///
/// WHAT: trait requirement types never legitimately reference an exported generic parameter:
/// the only generic parameter in a trait signature is the trait `this_type`, which the
/// projection special-cases as [`TraitSurfaceTypeIdentity::SelfType`] before canonical
/// projection. Any other `GenericParameterId` reaching the canonical projection is an
/// internal invariant violation, so this resolver returns a precise `InfrastructureFailure` instead
/// of inventing an identity.
struct TraitRequirementGenericParameterResolver;

impl GenericParameterOriginResolver for TraitRequirementGenericParameterResolver {
    fn resolve_generic_parameter_origin(
        &self,
        parameter_id: GenericParameterId,
    ) -> Result<ExportedGenericParameterIdentity, InfrastructureFailure> {
        Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "public-interface draft trait projection: GenericParameterId({}) reached canonical \
             projection inside a trait requirement; only the trait self type may appear and it \
             is special-cased as SelfType, so a nested or unrelated generic parameter is an \
             internal invariant violation",
                parameter_id.0
            ),
        ))
    }
}

/// Per-binding direct trait projection state.
///
/// Indexes resolved roots by the canonical origin of their defining path. Consuming a root
/// projects one declaration; other bindings of the same origin remain aliases in the draft.
pub(super) struct DirectTraitProjection<'a> {
    roots_by_origin: FxHashMap<&'a OriginTraitId, &'a ResolvedPublicTraitRoot>,
    public_source_trait_origins: &'a FxHashMap<PathId, OriginTraitId>,
    public_source_nominal_type_origins:
        &'a FxHashMap<PathId, crate::compiler_frontend::semantic_identity::OriginTypeId>,
    type_environment: &'a TypeEnvironment,
    external_registry: &'a ExternalPackageRegistry,
    string_table: &'a StringTable,
    path_fork: &'a PathInternerFork,
}

/// Named inputs for [`DirectTraitProjection::new`].
///
/// WHAT: bundles the resolved trait roots with the canonical identity and name lookups
/// needed to project their requirements.
pub(crate) struct DirectTraitProjectionInput<'a> {
    pub(super) trait_roots: &'a [ResolvedPublicTraitRoot],
    pub(super) public_source_nominal_type_origins:
        &'a FxHashMap<PathId, crate::compiler_frontend::semantic_identity::OriginTypeId>,
    pub(super) public_source_trait_origins: &'a FxHashMap<PathId, OriginTraitId>,
    pub(super) type_environment: &'a TypeEnvironment,
    pub(super) external_registry: &'a ExternalPackageRegistry,
    pub(super) string_table: &'a StringTable,
    pub(super) path_fork: &'a PathInternerFork,
}

impl<'a> DirectTraitProjection<'a> {
    /// Missing or duplicate canonical trait origins are infrastructure failures.
    pub(super) fn new(
        input: DirectTraitProjectionInput<'a>,
    ) -> Result<Self, InfrastructureFailure> {
        let DirectTraitProjectionInput {
            trait_roots,
            public_source_nominal_type_origins,
            public_source_trait_origins,
            type_environment,
            external_registry,
            string_table,
            path_fork,
        } = input;
        let mut roots_by_origin = FxHashMap::default();
        for root in trait_roots {
            let origin = trait_origin_for(root, public_source_trait_origins)?;
            if roots_by_origin.insert(origin, root).is_some() {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!("two public trait roots share the canonical origin {origin:?}"),
                ));
            }
        }
        Ok(Self {
            roots_by_origin,
            public_source_trait_origins,
            public_source_nominal_type_origins,
            type_environment,
            external_registry,
            string_table,
            path_fork,
        })
    }

    pub(super) fn has_root(&self, origin: &OriginTraitId) -> bool {
        self.roots_by_origin.contains_key(origin)
    }

    /// Project one direct trait export binding into its final [`PublicTraitSemantics`].
    ///
    /// WHAT: keys the projection by the exact matching direct [`OriginTraitId`] export binding,
    /// preserves authored requirement order, and validates every method requirement's receiver
    /// `this_type` against the owning trait `this_type`. Direct parameter or return occurrences
    /// of the owning `this_type` become [`TraitSurfaceTypeIdentity::SelfType`]. Other signature
    /// types and all field types project to canonical identities. Missing or duplicate roots,
    /// origin mismatches and malformed self types are infrastructure failures.
    pub(super) fn project_binding(
        &mut self,
        binding: &ExportBinding,
    ) -> Result<PublicTraitSemantics, InfrastructureFailure> {
        let OriginDeclarationId::Trait(trait_origin) = binding.origin() else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "public-interface draft trait projection: a non-trait export binding '{}' was \
                 passed to the trait projection",
                    binding.public_name()
                ),
            ));
        };

        let root = self.roots_by_origin.remove(trait_origin).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "trait export binding '{}' for {trait_origin:?} has no matching trait root",
                    binding.public_name()
                ),
            )
        })?;

        self.project_requirements(root)
    }

    pub(super) fn representation_origin(
        &self,
        root: &ResolvedPublicTraitRoot,
    ) -> Result<OriginDeclarationId, InfrastructureFailure> {
        let origin = trait_origin_for(root, self.public_source_trait_origins)?;
        Ok(OriginDeclarationId::Trait(origin.clone()))
    }

    pub(super) fn project_requirements(
        &self,
        root: &ResolvedPublicTraitRoot,
    ) -> Result<PublicTraitSemantics, InfrastructureFailure> {
        // Validate the trait root this_type before projecting requirements.
        validate_trait_root_this_type(
            root,
            self.type_environment,
            self.string_table,
            self.path_fork,
        )?;

        let nominal_resolver = super::type_projection::TransientNominalOriginResolver::new(
            self.type_environment,
            self.public_source_nominal_type_origins,
            self.string_table,
            self.path_fork,
        );
        let generic_resolver = TraitRequirementGenericParameterResolver;
        let projection_context = CanonicalTypeProjectionContext::new(
            &nominal_resolver,
            &generic_resolver,
            self.external_registry,
        );

        let scope = TraitSurfaceScope {
            owning_this_type: root.this_type,
            type_environment: self.type_environment,
            context: &projection_context,
            string_table: self.string_table,
            path_fork: self.path_fork,
        };
        let requirements = root
            .requirements
            .iter()
            .map(|requirement| scope.requirement(requirement))
            .collect::<Result<Vec<_>, InfrastructureFailure>>()?;

        let requirement_sites = root
            .requirements
            .iter()
            .map(|requirement| PublicTraitRequirementSites {
                span: requirement.span,
                constraints: requirement
                    .method()
                    .map_or_else(Default::default, |method| method.constraint_sites),
            })
            .collect();

        Ok(PublicTraitSemantics {
            requirements,
            requirement_sites,
        })
    }

    /// Sort only on failure so the caller can report unmatched roots deterministically.
    pub(super) fn remaining_origins(&self) -> Vec<&OriginTraitId> {
        let mut origins: Vec<_> = self.roots_by_origin.keys().copied().collect();
        origins.sort_unstable();
        origins
    }
}

fn trait_origin_for<'a>(
    root: &ResolvedPublicTraitRoot,
    origins: &'a FxHashMap<PathId, OriginTraitId>,
) -> Result<&'a OriginTraitId, InfrastructureFailure> {
    origins.get(&root.canonical_path).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "public trait root at {:?} has no retained public source-trait origin",
                root.canonical_path
            ),
        )
    })
}

/// Validate that a trait root's `this_type` is the trait-local synthetic generic.
fn validate_trait_root_this_type(
    root: &ResolvedPublicTraitRoot,
    type_environment: &TypeEnvironment,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Result<(), InfrastructureFailure> {
    let Some(definition) = type_environment.get(root.this_type) else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "public-interface draft trait projection: the trait root '{}' this_type TypeId({}) \
             is not registered in the TypeEnvironment; the trait self type must be a synthetic \
             generic parameter",
                path_name(root.canonical_path, path_fork, string_table).unwrap_or("<root>"),
                root.this_type.0
            ),
        ));
    };

    let TypeDefinition::GenericParameter(parameter) = definition else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "public-interface draft trait projection: the trait root '{}' this_type TypeId({}) \
             resolved to {:?}, not a GenericParameter; the trait self type must be the synthetic \
             generic parameter named exactly \"This\"",
                path_name(root.canonical_path, path_fork, string_table).unwrap_or("<root>"),
                root.this_type.0,
                definition
            ),
        ));
    };

    let name = string_table.resolve(parameter.name);
    if name != "This" {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "public-interface draft trait projection: the trait root '{}' this_type is a \
             GenericParameter named '{}', not \"This\"; the trait self type must be named \
             exactly \"This\"",
                path_name(root.canonical_path, path_fork, string_table).unwrap_or("<root>"),
                name
            ),
        ));
    }

    Ok(())
}

/// What every slot of one trait requirement projects against.
struct TraitSurfaceScope<'a> {
    owning_this_type: TypeId,
    type_environment: &'a TypeEnvironment,
    context: &'a CanonicalTypeProjectionContext<'a>,
    string_table: &'a StringTable,
    path_fork: &'a PathInternerFork,
}

impl TraitSurfaceScope<'_> {
    fn requirement(
        &self,
        requirement: &ResolvedTraitRequirement,
    ) -> Result<PublicTraitRequirementSurface, InfrastructureFailure> {
        let kind = match &requirement.kind {
            TraitRequirementKind::Field(type_id) => {
                PublicTraitRequirementKind::Field(project_type_id_to_canonical_identity(
                    *type_id,
                    self.type_environment,
                    self.context,
                )?)
            }
            TraitRequirementKind::Method(method) => {
                PublicTraitRequirementKind::Method(self.method(method)?)
            }
        };
        Ok(PublicTraitRequirementSurface {
            name: self.string_table.resolve(requirement.name).to_owned(),
            kind,
        })
    }

    fn method(
        &self,
        method: &TraitMethodRequirement,
    ) -> Result<PublicTraitMethodRequirement, InfrastructureFailure> {
        let (receiver_access, this_type) = match method.receiver {
            TraitReceiverRequirement::Immutable { this_type } => {
                (PublicTraitReceiverAccess::Immutable, this_type)
            }
            TraitReceiverRequirement::Mutable { this_type } => {
                (PublicTraitReceiverAccess::Mutable, this_type)
            }
        };
        if this_type != self.owning_this_type {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "public-interface draft trait projection: a requirement receiver this_type TypeId({}) \
                 does not equal the owning trait this_type TypeId({}); receiver self must match the \
                 owning trait before mapping immutable or mutable access",
                    this_type.0, self.owning_this_type.0
                ),
            ));
        }
        Ok(PublicTraitMethodRequirement {
            receiver_access,
            parameters: self.parameters(&method.parameters)?,
            return_contract: self.return_contract(&method.return_contract)?,
            constraints: method.constraints,
        })
    }

    fn parameters(
        &self,
        parameters: &[FunctionParameter],
    ) -> Result<Vec<PublicTraitRequirementParameter>, InfrastructureFailure> {
        parameters
            .iter()
            .map(|parameter| {
                let type_identity = match &parameter.callback {
                    Some(contract) => {
                        TraitSurfaceTypeIdentity::Callback(Box::new(PublicTraitCallback {
                            parameters: self.parameters(&contract.signature.parameters)?,
                            return_contract: self
                                .return_contract(&contract.signature.return_contract)?,
                            constraints: contract.constraints,
                        }))
                    }
                    None => self.type_identity(parameter.type_id)?,
                };
                Ok(PublicTraitRequirementParameter {
                    name: self
                        .path_fork
                        .component(parameter.id)
                        .map(|name| self.string_table.resolve(name).to_owned()),
                    value_mode: parameter.value_mode,
                    type_identity,
                })
            })
            .collect()
    }

    fn return_contract(
        &self,
        contract: &FunctionReturnContract,
    ) -> Result<PublicTraitReturnContract, InfrastructureFailure> {
        let FunctionReturnContract::Returns(returns) = contract else {
            return Ok(PublicTraitReturnContract::Never);
        };
        Ok(PublicTraitReturnContract::Returns {
            success: returns
                .success()
                .iter()
                .map(|type_id| self.type_identity(*type_id))
                .collect::<Result<Vec<_>, InfrastructureFailure>>()?,
            error: returns
                .error()
                .map(|type_id| self.type_identity(type_id))
                .transpose()?,
        })
    }

    fn type_identity(
        &self,
        type_id: TypeId,
    ) -> Result<TraitSurfaceTypeIdentity, InfrastructureFailure> {
        if type_id == self.owning_this_type {
            return Ok(TraitSurfaceTypeIdentity::SelfType);
        }
        let canonical =
            project_type_id_to_canonical_identity(type_id, self.type_environment, self.context)?;
        Ok(TraitSurfaceTypeIdentity::Concrete(Box::new(canonical)))
    }
}

fn path_name<'a>(
    path: PathId,
    path_fork: &PathInternerFork,
    string_table: &'a StringTable,
) -> Option<&'a str> {
    path_fork
        .component(path)
        .map(|component| string_table.resolve(component))
}
