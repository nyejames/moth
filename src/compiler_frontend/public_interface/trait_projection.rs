//! Direct trait-requirement projection.
//!
//! WHAT: owns [`DirectTraitProjection`], which projects one direct trait export binding at a
//! time into its final [`PublicTraitSemantics`]. Each trait binding joins exactly one resolved
//! trait root and preserves authored requirement order.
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
/// WHAT: indexes the resolved trait roots by defining name and projects one direct trait export
/// binding at a time into its final [`PublicTraitSemantics`]. Each binding joins exactly one
/// root, validates the root's canonical path resolves through the public source-trait origin
/// index to the exact binding origin, and projects the requirements.
/// Roots are marked consumed so a duplicate trait binding is rejected and a leftover root is
/// reported through [`DirectTraitProjection::remaining_names`].
pub(super) struct DirectTraitProjection<'a> {
    roots_by_name: FxHashMap<&'a str, &'a ResolvedPublicTraitRoot>,
    consumed: FxHashMap<&'a str, ()>,
    public_source_nominal_type_origins:
        &'a FxHashMap<PathId, crate::compiler_frontend::semantic_identity::OriginTypeId>,
    public_source_trait_origins: &'a FxHashMap<PathId, OriginTraitId>,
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
    /// Index trait roots by the defining name from their canonical path.
    ///
    /// Missing or duplicate defining names are infrastructure failures.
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
        let mut roots_by_name: FxHashMap<&'a str, &'a ResolvedPublicTraitRoot> =
            FxHashMap::default();
        for root in trait_roots {
            let name = path_fork
                .component(root.canonical_path)
                .map(|component| string_table.resolve(component))
                .ok_or_else(|| {
                    InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                        "public-interface draft trait projection: a trait root has no resolvable \
                         defining name (canonical path: {:?})",
                        root.canonical_path
                    ))
                })?;
            if roots_by_name.insert(name, root).is_some() {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!(
                        "public-interface draft trait projection: two trait roots share the public \
                     name '{}'; a duplicate trait root must not silently overwrite the first",
                        name
                    ),
                ));
            }
        }
        Ok(Self {
            roots_by_name,
            consumed: FxHashMap::default(),
            public_source_nominal_type_origins,
            public_source_trait_origins,
            type_environment,
            external_registry,
            string_table,
            path_fork,
        })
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
        binding: &'a ExportBinding,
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

        let public_name = binding.public_name();
        let defining_name = trait_origin.defining_name();
        let root = self
            .roots_by_name
            .get(defining_name)
            .or_else(|| self.roots_by_name.get(public_name))
            .copied()
            .ok_or_else(|| {
                InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                    "public-interface draft trait projection: the trait export binding '{}' for \
                     defining trait '{}' has no matching trait root; every direct trait binding \
                     must join exactly one root",
                    public_name, defining_name
                ))
            })?;

        // The trait root canonical path must resolve through the public source-trait origin
        // index to the exact binding origin.
        let resolved_origin = self
            .public_source_trait_origins
            .get(&root.canonical_path)
            .ok_or_else(|| {
                InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                    "public-interface draft trait projection: the trait root '{}' canonical path \
                     has no retained public source-trait origin; a private, unexported or unowned \
                     trait must not enter the public interface",
                    public_name
                ))
            })?;
        if resolved_origin != trait_origin {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "public-interface draft trait projection: the trait export binding '{}' origin \
                 {:?} disagrees with its root resolved origin {:?}; the binding and root must \
                 name the same trait",
                    public_name, trait_origin, resolved_origin
                ),
            ));
        }

        if self.consumed.insert(defining_name, ()).is_some() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "public-interface draft trait projection: trait '{}' joined more than once; \
                 aliases preserve one declaration record and must not project its root twice",
                    defining_name
                ),
            ));
        }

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

    /// The trait root names that have not joined a binding, in deterministic sorted order.
    ///
    /// A leftover root is extra and must not leak; the caller reports it.
    pub(super) fn remaining_names(&self) -> Vec<&'a str> {
        let mut leftover: Vec<&str> = self
            .roots_by_name
            .keys()
            .filter(|name| !self.consumed.contains_key(**name))
            .copied()
            .collect();
        leftover.sort();
        leftover
    }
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
