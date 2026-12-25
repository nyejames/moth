//! Imported provider trait, generic-bound and reusable-evidence projection.
//!
//! WHAT: reconstructs consumer-local `TraitId`, generic-bound and `TraitEvidenceId` handles from
//! stable completed provider-interface records.
//! WHY: AST trait checks operate on dense local environments. This join lets them consume
//! immutable provider semantics without donor headers, donor type IDs or structural conformance
//! reconstruction.

use super::*;
use crate::compiler_frontend::ast::statements::functions::{CallbackContract, FunctionParameter};
use crate::compiler_frontend::ast::type_resolution::intern_resolved_function_signature;
use crate::compiler_frontend::canonical_type_identity::CanonicalTraitIdentity;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::datatypes::FunctionReturnContract;
use crate::compiler_frontend::execution_constraints::{ConstraintObligations, RequiredConstraints};
use crate::compiler_frontend::public_interface::{
    PublicGenericParameterSurface, PublicTraitReceiverAccess, PublicTraitRequirementParameter,
    PublicTraitReturnContract, TraitSurfaceTypeIdentity,
};
use crate::compiler_frontend::semantic_identity::{OriginFunctionId, OriginTraitId};
use crate::compiler_frontend::traits::definitions::{
    ResolvedTraitDefinition, ResolvedTraitRequirement, TraitReceiverRequirement, TraitVisibility,
};
use crate::compiler_frontend::traits::evidence::environment::{
    TraitEvidenceDefinition, TraitEvidenceKind, TraitRequirementEvidence,
};
use crate::compiler_frontend::traits::ids::{TraitEvidenceId, TraitRequirementId};

impl<'context, 'services> AstModuleEnvironmentBuilder<'context, 'services> {
    /// Projects every stable source trait in the retained provider closure before local trait
    /// headers resolve references to those dependency bindings.
    pub(in crate::compiler_frontend::ast) fn project_imported_trait_declarations(
        &mut self,
        trait_environment: &mut TraitEnvironment,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let mut imported_traits = self
            .binding_environment
            .imported_declarations_by_origin
            .iter()
            .filter_map(|(origin, record)| {
                let OriginDeclarationId::Trait(trait_origin) = origin else {
                    return None;
                };
                let PublicDeclarationSemantics::Trait(semantics) = &record.semantics else {
                    return None;
                };

                Some((trait_origin.clone(), semantics.clone()))
            })
            .collect::<Vec<_>>();
        imported_traits.sort_by(|left, right| left.0.cmp(&right.0));

        for (trait_origin, semantics) in &imported_traits {
            let trait_path = imported_trait_path(trait_origin, string_table, self.path_fork)?;
            let trait_name = string_table.intern(trait_origin.defining_name());
            let this_name = string_table.intern("This");
            let this_type = self
                .type_environment
                .register_synthetic_generic_parameter(this_name);
            let mut next_requirement_id = trait_environment.next_requirement_id();
            let mut requirements = Vec::with_capacity(semantics.requirements.len());

            for requirement in &semantics.requirements {
                requirements.push(self.project_imported_trait_requirement(
                    &trait_path,
                    this_type,
                    next_requirement_id,
                    requirement,
                    string_table,
                )?);
                next_requirement_id.0 += 1;
            }

            let trait_id = trait_environment.next_trait_id();
            let definition = ResolvedTraitDefinition {
                id: trait_id,
                name: trait_name,
                canonical_path: trait_path,
                source_file: PathId::ROOT,
                this_type,
                requirements,
                declaration_span: None,
                visibility: TraitVisibility::Source { exported: true },
            };
            if trait_environment.insert(definition).is_some() {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Two imported trait origins produced the same consumer-local trait path.",
                )
                .into());
            }
            trait_environment.register_canonical_identity(
                CanonicalTraitIdentity::Source(trait_origin.clone()),
                trait_id,
            )?;
        }

        // All traits have dense IDs before incompatibility edges are joined.
        for (trait_origin, semantics) in &imported_traits {
            let trait_identity = CanonicalTraitIdentity::Source(trait_origin.clone());
            let trait_id = trait_environment
                .id_for_canonical_identity(&trait_identity)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported trait projection omitted its canonical local identity.",
                    )
                })?;

            for incompatible_identity in &semantics.incompatibilities {
                let incompatible_id = trait_environment
                    .id_for_canonical_identity(incompatible_identity)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::AstConstruction,
                            "Imported trait incompatibility names a trait absent from the provider closure.",
                        )
                    })?;
                trait_environment.record_incompatible_traits(trait_id, incompatible_id);
            }
        }

        // Direct dependency bindings and aliases are alternate paths to the same imported trait.
        let mut visible_paths = self
            .binding_environment
            .imported_declarations_by_local_path
            .iter()
            .filter_map(|(path, origin)| {
                let OriginDeclarationId::Trait(origin) = origin else {
                    return None;
                };
                Some((*path, origin.clone()))
            })
            .collect::<Vec<_>>();
        visible_paths.sort_by_key(|(path, _)| {
            self.path_fork
                .render_portable(*path, string_table, &mut Vec::new())
        });

        for (path, origin) in visible_paths {
            let identity = CanonicalTraitIdentity::Source(origin);
            let trait_id = trait_environment
                .id_for_canonical_identity(&identity)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "A visible imported trait has no projected canonical definition.",
                    )
                })?;
            trait_environment.register_path(path, trait_id)?;
        }

        Ok(())
    }

    fn project_imported_trait_requirement(
        &mut self,
        trait_path: &PathId,
        this_type: TypeId,
        requirement_id: TraitRequirementId,
        requirement: &crate::compiler_frontend::public_interface::PublicTraitRequirementSurface,
        string_table: &mut StringTable,
    ) -> Result<ResolvedTraitRequirement, ExpressionParseError> {
        let requirement_name = string_table.intern(&requirement.name);
        let requirement_path = self
            .path_fork
            .try_intern_child(*trait_path, requirement_name)
            .ok_or_else(token_lexical::logical_path_capacity)?;
        let receiver = match requirement.receiver_access {
            PublicTraitReceiverAccess::Immutable => {
                TraitReceiverRequirement::Immutable { this_type }
            }
            PublicTraitReceiverAccess::Mutable => TraitReceiverRequirement::Mutable { this_type },
        };
        let FunctionSignature {
            parameters,
            return_contract,
        } = self.project_imported_trait_signature(
            &requirement_path,
            this_type,
            &requirement.parameters,
            &requirement.return_contract,
            string_table,
        )?;

        Ok(ResolvedTraitRequirement {
            id: requirement_id,
            name: requirement_name,
            receiver,
            parameters,
            return_contract,
            constraints: requirement.constraints,
            constraint_sites: RequiredConstraints::default(),
            span: None,
        })
    }

    /// Rebuild the inputs and results of a requirement, or of a callback inside one.
    fn project_imported_trait_signature(
        &mut self,
        callable_path: &PathId,
        this_type: TypeId,
        parameters: &[PublicTraitRequirementParameter],
        return_contract: &PublicTraitReturnContract,
        string_table: &mut StringTable,
    ) -> Result<FunctionSignature, ExpressionParseError> {
        let mut projected = Vec::with_capacity(parameters.len());
        for (index, parameter) in parameters.iter().enumerate() {
            let name = parameter
                .name
                .as_deref()
                .map(|name| string_table.intern(name))
                .unwrap_or_else(|| string_table.get_or_intern(format!("parameter_{index}")));
            let id = self
                .path_fork
                .try_intern_child(*callable_path, name)
                .ok_or_else(token_lexical::logical_path_capacity)?;
            let mut contract = None;
            let type_id = match &parameter.type_identity {
                TraitSurfaceTypeIdentity::Callback(callback) => {
                    let signature = self.project_imported_trait_signature(
                        &id,
                        this_type,
                        &callback.parameters,
                        &callback.return_contract,
                        string_table,
                    )?;
                    let type_id =
                        intern_resolved_function_signature(&signature, &mut self.type_environment);
                    contract = Some(Arc::new(CallbackContract {
                        signature,
                        constraints: callback.constraints,
                        constraint_sites: RequiredConstraints::default(),
                    }));
                    type_id
                }
                identity => self.project_imported_trait_surface_type(identity, this_type)?,
            };
            projected.push(FunctionParameter {
                id,
                type_id,
                value_mode: parameter.value_mode,
                default: None,
                binding_span: None,
                callback: contract,
            });
        }
        let return_contract = match return_contract {
            PublicTraitReturnContract::Returns { success, error } => {
                let success = success
                    .iter()
                    .map(|identity| self.project_imported_trait_surface_type(identity, this_type))
                    .collect::<Result<Vec<_>, _>>()?;
                let error = error
                    .as_ref()
                    .map(|identity| self.project_imported_trait_surface_type(identity, this_type))
                    .transpose()?;
                FunctionReturnContract::from_slots(success, error)
            }
            PublicTraitReturnContract::Never => FunctionReturnContract::Never,
        };
        Ok(FunctionSignature {
            parameters: projected,
            return_contract,
        })
    }

    fn project_imported_trait_surface_type(
        &mut self,
        identity: &TraitSurfaceTypeIdentity,
        this_type: TypeId,
    ) -> Result<TypeId, InfrastructureFailure> {
        match identity {
            TraitSurfaceTypeIdentity::SelfType => Ok(this_type),
            TraitSurfaceTypeIdentity::Concrete(identity) => {
                self.intern_imported_canonical_type(identity)
            }
            TraitSurfaceTypeIdentity::Callback(_) => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "An imported trait requirement returns a callback.",
            )),
        }
    }

    /// Resolves one imported generic list's declared bounds against the provider trait closure.
    ///
    /// WHAT: maps each parameter's canonical bound identities to local `TraitId`s. A bound the
    /// provider closure does not retain, or a repeated bound on one parameter, is an invariant
    /// failure because the provider interface is the only source of these bounds.
    fn resolve_imported_bounds_by_local(
        surfaces: &[PublicGenericParameterSurface],
        trait_environment: &TraitEnvironment,
    ) -> Result<FxHashMap<TypeParameterId, Vec<TraitId>>, InfrastructureFailure> {
        let mut bounds_by_local = FxHashMap::default();

        for (index, parameter) in surfaces.iter().enumerate() {
            let mut bounds = Vec::with_capacity(parameter.bounds.len());
            let mut seen = FxHashSet::default();
            for bound in &parameter.bounds {
                let trait_id = trait_environment
                    .id_for_canonical_identity(bound)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::AstConstruction,
                            "An imported generic bound names a trait absent from the provider closure.",
                        )
                    })?;
                if !seen.insert(trait_id) {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "An imported generic parameter contains a duplicate canonical trait bound.",
                    ));
                }
                bounds.push(trait_id);
            }
            bounds_by_local.insert(TypeParameterId(index as u32), bounds);
        }

        Ok(bounds_by_local)
    }

    /// Resolves declared bounds of imported generic lists and registers imported receiver method
    /// contracts once their bounds can name trait ids.
    ///
    /// WHAT: writes each resolved bound onto its imported nominal list, then registers each
    /// pending method contract with its own resolved bounds.
    /// WHY: lists and method contracts are registered before trait ids exist, so their bounds
    /// are resolved here rather than at registration.
    pub(in crate::compiler_frontend::ast) fn resolve_dependencyed_generic_parameter_bounds(
        &mut self,
        trait_environment: &TraitEnvironment,
    ) -> Result<(), InfrastructureFailure> {
        let registrations = self.imported_generic_parameter_registrations.clone();

        for registration in registrations {
            let bounds_by_local =
                Self::resolve_imported_bounds_by_local(&registration.surfaces, trait_environment)?;
            self.type_environment.update_generic_parameter_bounds(
                registration.list_id,
                &bounds_by_local,
                &registration.canonical_by_local,
            );
        }

        for method in std::mem::take(&mut self.pending_imported_generic_methods) {
            let bounds_by_local =
                Self::resolve_imported_bounds_by_local(&method.surfaces, trait_environment)?;
            let registered = self
                .type_environment
                .register_generic_parameter_contract(
                    method.owner_list_id,
                    method.parameter_names.into_iter(),
                    &bounds_by_local,
                )
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported method contract disagrees with its owner parameter list.",
                    )
                })?;
            self.generic_function_templates_by_path.insert(
                method.method_path,
                GenericFunctionTemplate {
                    function_path: method.method_path,
                    source_file: PathId::ROOT,
                    declaration_identity: Some(method.declaration_identity),
                    generic_parameter_owner: Some(method.generic_parameter_owner),
                    generic_parameter_list_id: registered.list_id,
                    signature: method.signature,
                    // This template has no body, so nothing verifies it here. The provider's
                    // artefact carries the mode and constraints its materialised body needs.
                    fast_math: false,
                    required_constraints: ConstraintObligations::default(),
                    body_tokens: None,
                    declaration_span: None,
                },
            );
        }

        Ok(())
    }

    /// Projects provider reusable evidence after receiver methods have their local call paths.
    pub(in crate::compiler_frontend::ast) fn project_imported_trait_evidence(
        &mut self,
        trait_environment: &TraitEnvironment,
        evidence_environment: &mut TraitEvidenceEnvironment,
        string_table: &StringTable,
    ) -> Result<(), InfrastructureFailure> {
        // Evidence is already keyed by canonical identity and agreement-checked when provider
        // semantics are imported; project it in deterministic identity order.
        let mut unique_evidence = self
            .binding_environment
            .imported_evidence_by_identity
            .values()
            .cloned()
            .collect::<Vec<_>>();
        unique_evidence.sort_by(|left, right| left.identity.cmp(&right.identity));

        for evidence in unique_evidence {
            let target_type_id =
                self.intern_imported_canonical_type(evidence.identity.target_type_identity())?;
            let trait_id = trait_environment
                .id_for_canonical_identity(evidence.identity.trait_identity())
                .ok_or_else(|| {
                    InfrastructureFailure::internal(CompilerStage::AstConstruction,
                        "Imported reusable evidence names a trait absent from the provider closure.",
                    )
                })?;
            let trait_definition = trait_environment.get(trait_id).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Imported reusable evidence resolved to a missing local trait definition.",
                )
            })?;
            let mut requirements = Vec::with_capacity(evidence.requirement_mappings.len());

            for mapping in &evidence.requirement_mappings {
                if mapping.requirement_identity.trait_identity()
                    != evidence.identity.trait_identity()
                {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported reusable evidence maps a requirement owned by another trait.",
                    ));
                }
                let requirement = trait_definition
                    .requirements
                    .iter()
                    .find(|requirement| {
                        string_table.resolve(requirement.name)
                            == mapping.requirement_identity.requirement_name()
                    })
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "Imported reusable evidence names a missing trait requirement.",
                        )
                    })?;
                let method_path = self
                    .imported_method_path(&mapping.method_origin)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::AstConstruction,
                            "Imported reusable evidence has no visible projected receiver method target.",
                        )
                    })?;
                requirements.push(TraitRequirementEvidence {
                    requirement_id: requirement.id,
                    method_path,
                });
            }

            if requirements.len() != trait_definition.requirements.len() {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Imported reusable evidence does not map every trait requirement.",
                ));
            }

            evidence_environment.insert_validated(TraitEvidenceDefinition {
                id: TraitEvidenceId(0),
                kind: TraitEvidenceKind::Canonical,
                target_type_id,
                trait_id,
                source_file: PathId::ROOT,
                declaration_span: None,
                requirements,
            });
        }

        Ok(())
    }

    fn imported_method_path(&self, method_origin: &OriginFunctionId) -> Option<PathId> {
        self.imported_receiver_method_paths_by_origin
            .get(method_origin)
            .cloned()
    }
}

fn imported_trait_path(
    origin: &OriginTraitId,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<PathId, DiagnosticDraft> {
    let package_origin = match origin.module_origin().package().origin() {
        crate::builder_surface::PackageOrigin::Core => "core",
        crate::builder_surface::PackageOrigin::Builder => "builder",
        crate::builder_surface::PackageOrigin::ProjectLocal => "project",
        crate::builder_surface::PackageOrigin::Dependency => "dependency",
    };
    let root_role = match origin.module_origin().role() {
        crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal => "normal",
        crate::compiler_frontend::semantic_identity::ModuleRootRole::Support => "support",
        crate::compiler_frontend::semantic_identity::ModuleRootRole::Entry => "entry",
        crate::compiler_frontend::semantic_identity::ModuleRootRole::Shared => "shared",
        crate::compiler_frontend::semantic_identity::ModuleRootRole::SyntheticProjectContext => {
            "facade"
        }
    };
    let package_key = origin.module_origin().package().source_package_key();
    let mut path = PathId::ROOT;
    for component in std::iter::once("<imported-trait>")
        .chain(std::iter::once(package_origin))
        .chain(std::iter::once(package_key.as_ref()))
        .chain(std::iter::once(root_role))
        .chain(origin.module_origin().logical_module_path().split('/'))
        .chain(std::iter::once(origin.defining_name()))
    {
        if !component.is_empty() {
            path = path_fork
                .try_intern_child(path, string_table.intern(component))
                .ok_or_else(token_lexical::logical_path_capacity)?;
        }
    }
    Ok(path)
}
