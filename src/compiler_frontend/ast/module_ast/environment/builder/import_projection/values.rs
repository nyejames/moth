//! Imported aliases, constants, defaults, and folded values.

use super::*;
use crate::compiler_frontend::ast::ast_nodes::DeclarationValue;
#[cfg(test)]
use crate::compiler_frontend::compiler_errors::InfrastructureErrors;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};

use crate::compiler_frontend::ast::const_values::const_execution::{
    EagerOrderedPublication, standalone_template_budget,
};
use crate::compiler_frontend::ast::const_values::store::StoredConstTemplate;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValueCandidate, ConstValueField, ConstValueMetadata,
    StagedRoots, StagedValueBudget, check_const_graph_height, remap_payload_children,
    try_visit_payload_children,
};
use crate::compiler_frontend::ast::const_values::{
    ConstValueId, ConstValuePayload, ConstValueStore, ConstValueStoreError,
};
use crate::compiler_frontend::ast::expressions::expression_store::MapEntry;
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::SlotKey;
use crate::compiler_frontend::ast::templates::template_control_flow::{BindingTest, ChoiceTag};
use crate::compiler_frontend::ast::templates::tir::ConstructionOutput;
use crate::compiler_frontend::builtins::casts::targets::is_folded_collection_capacity_erasure;
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::folded_template::{
    BindingRead, ConstTemplatePattern, InsertCheck, LocalBindingField, LocalLeaves,
    LocalTemplateSites, PublicLeaves, PublicTemplateSites, SlotDeclaration, SlotReceiver,
    SlotReceiverDefault, SlotReceiverValue, SlotValue, StoredBindingTest, TemplateOccurrenceSite,
    TemplateOutput, TemplatePatternKind, TemplatePiece, TemplateReceiverSite, TemplateSites,
    TemplateSlot,
};
use crate::compiler_frontend::folded_value::{FoldedSite, FoldedSites};
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, OwnedFoldedStringPiece, PublicConstTemplate, PublicFoldedField,
    PublicFoldedValue, PublicTemplateSlotKey,
};
use crate::compiler_frontend::paths::module_resources::ResourceId;
use crate::compiler_frontend::paths::resource_identity::StableResourceOriginId;
use crate::compiler_frontend::project_globals::PROJECT_GLOBALS_DEPENDENCY_NAME;
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, OriginDeclarationId, StablePackageIdentity,
};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::synthetic_interface_provenance::{
    SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity, SyntheticInterfaceProvenance,
};
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashMap;
use std::sync::Arc;

/// Services needed to invert one stable folded value into a fresh AST environment.
///
/// WHAT: keeps canonical-type interning, path interning and the active type environment explicit
/// while allowing imported declarations and generated materialisation to share one folded-value
/// inverse projection.
/// WHY: a second recursive value converter would make defaults and constants diverge between
/// provider dependencies and generated sidecars.
pub(crate) trait FoldedValueMaterialiser {
    const IMPORT_STAGE: CompilerStage = CompilerStage::AstConstruction;

    fn intern_resource_origin(
        &mut self,
        origin: &StableResourceOriginId,
        span: Option<SourceSpan>,
    ) -> Result<ResourceId, InfrastructureFailure>;
    fn intern_canonical_type(
        &mut self,
        identity: &crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity,
        string_table: &mut StringTable,
    ) -> Result<TypeId, ConstValueStoreError>;
    fn path_fork(&mut self) -> &mut PathInternerFork;

    fn type_environment(&self) -> &TypeEnvironment;
}

impl<'context, 'services> FoldedValueMaterialiser
    for AstModuleEnvironmentBuilder<'context, 'services>
{
    fn intern_canonical_type(
        &mut self,
        identity: &crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity,
        _string_table: &mut StringTable,
    ) -> Result<TypeId, ConstValueStoreError> {
        Ok(self.intern_imported_canonical_type(identity)?)
    }

    fn intern_resource_origin(
        &mut self,
        origin: &StableResourceOriginId,
        span: Option<SourceSpan>,
    ) -> Result<ResourceId, InfrastructureFailure> {
        let services = self.context.file_value_resolution.as_ref().ok_or_else(|| {
            InfrastructureFailure::internal(CompilerStage::AstConstruction,
                "Imported structural string projection requires module file-value resolution services",
            )
        })?;
        Ok(services
            .module_resources
            .borrow_mut()
            .intern_origin(origin.clone(), span))
    }
    fn path_fork(&mut self) -> &mut PathInternerFork {
        self.path_fork
    }

    fn type_environment(&self) -> &TypeEnvironment {
        &self.type_environment
    }
}

impl<'context, 'services> AstModuleEnvironmentBuilder<'context, 'services> {
    pub(in crate::compiler_frontend::ast::module_ast::environment::builder) fn project_imported_alias_declarations(
        &mut self,
    ) -> Result<(), InfrastructureFailure> {
        let imported = self
            .binding_environment
            .imported_declarations_by_local_path
            .clone();

        for (local_path, origin) in imported {
            let alias_target = {
                let Some(record) = self
                    .binding_environment
                    .imported_declarations_by_origin
                    .get(&origin)
                else {
                    continue;
                };
                let PublicDeclarationSemantics::TransparentAlias(alias) = &record.semantics else {
                    continue;
                };
                alias.target_type_identity.clone()
            };
            let type_id = self.intern_imported_canonical_type(&alias_target)?;
            Rc::make_mut(&mut self.resolved_type_aliases_by_path).insert(
                local_path,
                ResolvedTypeAlias {
                    target_type_id: type_id,
                    declaration_span: None,
                },
            );
        }

        Ok(())
    }

    /// The types of the exports which direct root inserts receive.
    ///
    /// Header binding registered each under a local path, so the nominal and alias projections
    /// have already published its type there.
    pub(in crate::compiler_frontend::ast::module_ast::environment::builder) fn resolve_root_receiver_types(
        &mut self,
    ) -> Result<(), InfrastructureFailure> {
        for (export, local_path) in &self.binding_environment.root_receivers {
            let type_id = self
                .nominal_type_ids_by_path
                .get(local_path)
                .copied()
                .or_else(|| {
                    self.resolved_type_aliases_by_path
                        .get(local_path)
                        .map(|alias| alias.target_type_id)
                })
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        format!("Root receiver export '{}' was not projected", export.name()),
                    )
                })?;
            self.root_receiver_types.push((export.clone(), type_id));
        }
        Ok(())
    }

    pub(in crate::compiler_frontend::ast::module_ast::environment::builder) fn project_imported_constant_declarations(
        &mut self,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let imported = self
            .binding_environment
            .imported_declarations_by_local_path
            .clone();
        // Public routes are names for a declaration, not independent folded allocations.
        let mut projected_by_origin: FxHashMap<OriginDeclarationId, (TypeId, ConstValueId)> =
            FxHashMap::default();
        for (local_path, origin) in imported {
            let (type_id, value_id) = if let Some(&projected) = projected_by_origin.get(&origin) {
                projected
            } else {
                let (constant, declaration_provenance) = {
                    let Some(record) = self
                        .binding_environment
                        .imported_declarations_by_origin
                        .get(&origin)
                    else {
                        continue;
                    };
                    let PublicDeclarationSemantics::Constant(constant) = &record.semantics else {
                        continue;
                    };
                    (
                        constant.clone(),
                        record.synthetic_interface_provenance.clone(),
                    )
                };
                let projected = self.project_imported_constant(
                    &constant,
                    &declaration_provenance,
                    &origin,
                    string_table,
                    self.binding_environment
                        .imported_declaration_spans_by_local_path
                        .get(&local_path)
                        .copied()
                        .or(self.binding_environment.imported_projection_request_span),
                )?;
                projected_by_origin.insert(origin, projected);
                projected
            };
            self.context
                .const_values
                .bind_module_constant(local_path, value_id)?;
            append_projected_constant(
                &mut self.declaration_table,
                &mut self.resolved_module_constants,
                Declaration {
                    id: local_path,
                    type_id,
                    type_syntax: None,
                    value_mode: ValueMode::ImmutableReference,
                    value: DeclarationValue::Default(value_id),
                    binding_span: None,
                    config_contract: None,
                },
                self.path_fork,
            )?;
        }
        Ok(())
    }
    fn project_imported_constant(
        &mut self,
        constant: &PublicConstantSemantics,
        declaration_provenance: &SyntheticInterfaceProvenance,
        origin: &OriginDeclarationId,
        string_table: &mut StringTable,
        span: Option<SourceSpan>,
    ) -> Result<(TypeId, ConstValueId), ExpressionParseError> {
        let type_id = self.intern_imported_canonical_type(&constant.type_identity)?;
        let mut synthetic_interface_provenance = declaration_provenance.clone();
        if is_project_globals_origin(origin) {
            let project_member = SyntheticInterfaceMemberIdentity::new(
                SyntheticInterfaceClass::ProjectContext,
                PROJECT_GLOBALS_DEPENDENCY_NAME,
                origin.defining_name(),
            );
            synthetic_interface_provenance = synthetic_interface_provenance
                .union(&SyntheticInterfaceProvenance::single(project_member));
        }
        // Declaration provenance attaches to the root node only. A site without an owner belongs
        // to the package that defined this constant; a receiver
        // keeps its own donor package when a wrapper composes another one.
        let donor = origin.module_origin().package();
        let budget_owner = self
            .binding_environment
            .imported_projection_request_owner
            .clone();
        // Lend the owner cache to the decoder so it can convert each template's
        // sites only after reserving their storage in that import's transaction.
        let mut owners = std::mem::take(&mut self.imported_site_owners);
        let root = ImportedRootMetadata::new(span, budget_owner.as_ref(), None)
            .with_sites(&constant.sites, Some((&mut owners, donor)));
        let template_sites = (!constant.template_sites.is_empty()).then(|| ImportedTemplateSites {
            remaining: constant.template_sites.iter(),
            donor,
            owners: &mut owners,
        });
        let result = self.with_owned_const_values(|builder, const_values| {
            import_folded_value(
                builder,
                &constant.folded_value,
                type_id,
                const_values,
                string_table,
                ImportedRootMetadata {
                    synthetic_interface_provenance,
                    template_sites,
                    ..root
                },
            )
        });
        self.imported_site_owners = owners;
        Ok((type_id, result?))
    }

    /// Runs one projection with the constant store moved out of the builder.
    ///
    /// WHY: projection needs `&mut ConstValueStore` alongside `&mut self` as the materialiser. The
    /// store is taken out for the call and restored afterwards, so the two borrows never overlap.
    fn with_owned_const_values<T>(
        &mut self,
        project: impl FnOnce(&mut Self, &mut ConstValueStore) -> T,
    ) -> T {
        let mut const_values = std::mem::take(&mut self.context.const_values);
        let result = project(self, &mut const_values);
        self.context.const_values = const_values;
        result
    }

    pub(in crate::compiler_frontend::ast::module_ast::environment) fn project_imported_folded_value(
        &mut self,
        folded: &PublicFoldedValue,
        sites: Option<(&FoldedSites, &StablePackageIdentity)>,
        expected_type_id: TypeId,
        string_table: &mut StringTable,
        span: Option<SourceSpan>,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        // The consumer site explains the budget, but is not an authored resource location.
        let budget_owner = self
            .binding_environment
            .imported_projection_request_owner
            .clone();
        let mut root = ImportedRootMetadata::new(span, budget_owner.as_ref(), None);
        if let Some((sites, owner)) = sites {
            root = root.with_sites(sites, Some((&mut self.imported_site_owners, owner)));
        }
        self.with_owned_const_values(|builder, const_values| {
            import_folded_value(
                builder,
                folded,
                expected_type_id,
                const_values,
                string_table,
                root,
            )
        })
    }
}

fn is_project_globals_origin(origin: &OriginDeclarationId) -> bool {
    let module_origin = origin.module_origin();
    module_origin.role() == ModuleRootRole::SyntheticProjectContext
        && module_origin.logical_module_path() == "project-globals"
}

fn append_projected_constant(
    declaration_table: &mut Rc<TopLevelDeclarationTable>,
    resolved_constants: &mut Rc<ResolvedConstantSet>,
    declaration: Declaration,
    path_fork: &PathInternerFork,
) -> Result<DeclarationId, InfrastructureFailure> {
    let declaration_id = Rc::get_mut(declaration_table)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "AST declaration table was shared during import projection",
            )
        })?
        .append_for_construction(declaration, path_fork)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Imported constant declaration path was registered more than once",
            )
        })?;
    Rc::make_mut(resolved_constants).insert(declaration_id);
    Ok(declaration_id)
}
#[cfg(test)]
#[path = "../../../../tests/imported_constant_projection_tests.rs"]
mod tests;
/// Rebuild one owned folded string in the active module-local string and resource tables.
///
/// This is the string-specific inverse projection shared by imported declarations and generated
/// materialisation. Its callback keeps resource interning explicit without coupling this leaf
/// projection to the full recursive [`FoldedValueMaterialiser`] service bundle.
pub(in crate::compiler_frontend::ast) fn materialize_owned_folded_string(
    value: &OwnedFoldedString,
    string_table: &mut StringTable,
    mut intern_resource_origin: impl FnMut(
        &StableResourceOriginId,
    ) -> Result<ResourceId, InfrastructureFailure>,
) -> Result<ConstStringValue, InfrastructureFailure> {
    match value {
        OwnedFoldedString::Text(text) => Ok(ConstStringValue::Text(string_table.intern(text))),
        OwnedFoldedString::Pieces(pieces) => {
            let mut projected = Vec::with_capacity(pieces.len());
            for piece in pieces {
                projected.push(match piece {
                    OwnedFoldedStringPiece::Text(text) => {
                        ConstStringPiece::Text(string_table.intern(text))
                    }
                    OwnedFoldedStringPiece::Resource(origin, depth) => {
                        ConstStringPiece::Resource(intern_resource_origin(origin)?, *depth)
                    }
                    OwnedFoldedStringPiece::SiteRoot(depth) => ConstStringPiece::SiteRoot(*depth),
                    OwnedFoldedStringPiece::GeneratedLink(target, depth) => {
                        ConstStringPiece::GeneratedLink(string_table.intern(target), *depth)
                    }
                });
            }
            Ok(ConstStringValue::Pieces(projected))
        }
    }
}

/// Materialise an imported const template as a stored template payload.
///
/// WHAT: maps the public pattern to consumer-local leaves once and keeps the folded String and
///       any published declaration sites.
/// WHY: every later reference rebuilds from the stored local pattern, so no consumer path reads
///      canonical identities or owned strings again.
pub(in crate::compiler_frontend::ast) fn materialize_owned_const_template<
    M: FoldedValueMaterialiser,
>(
    materialiser: &mut M,
    template: &PublicConstTemplate,
    sites: Option<Box<LocalTemplateSites>>,
    folded: Option<&OwnedFoldedString>,
    const_values: &mut ConstValueStore,
    strings: &mut StringTable,
    span: Option<SourceSpan>,
) -> Result<(ConstValueKind, ConstValuePayload), ConstValueStoreError> {
    let (_, work) = standalone_template_budget(const_values, span);
    let mut budget = EagerOrderedPublication::new(&work, span);
    if let Some(sites) = &sites {
        budget.charge_scratch(
            std::mem::size_of::<LocalTemplateSites>()
                .saturating_add(std::mem::size_of_val(sites.declarations.as_ref()))
                .saturating_add(std::mem::size_of_val(sites.checks.as_ref()))
                .saturating_add(std::mem::size_of_val(sites.receivers.as_ref())),
        )?;
    }
    let mut staged = const_values
        .stage_values_with_budget(&mut budget, |candidate, budget| {
            let mut decoder = FoldedImport {
                materialiser,
                const_values: candidate,
                strings,
                span,
                budget_span: span,
                budget,
                allocations: ImportedAllocations::default(),
                sites: None,
                template_sites: None,
                peak: 0,
                parents: Vec::new(),
            };
            let step = decoder.receivers(&template.receivers)?;
            let ImportStep::ReadyReceivers(receivers) = decoder.run(step)? else {
                unreachable!("standalone receiver list")
            };
            let ImportStep::Built(pieces) = decoder.run(ImportStep::Pieces(PieceList::new(
                &template.pieces,
                &template.output,
            )))?
            else {
                unreachable!("standalone template piece list")
            };
            let (kind, payload) = decoder.template(template, sites, folded, pieces, receivers)?;
            let mut roots = Vec::new();
            try_visit_payload_children(&payload, |id| decoder.budget.push(&mut roots, id))?;
            Ok::<_, TemplateError>(Some(StagedTemplatePayload {
                kind,
                payload,
                roots,
            }))
        })?
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                M::IMPORT_STAGE,
                "Imported template has no staged payload",
            )
        })?;
    let bytes = staged.roots.capacity() * std::mem::size_of::<ConstValueId>();
    let mut roots = staged.roots.into_iter();
    remap_payload_children(&mut staged.payload, |id| {
        *id = roots.next().expect("template root count")
    });
    drop(roots);
    budget.release_scratch(bytes);
    budget.commit();
    Ok((staged.kind, staged.payload))
}

struct StagedTemplatePayload {
    kind: ConstValueKind,
    payload: ConstValuePayload,
    roots: Vec<ConstValueId>,
}

impl StagedRoots for StagedTemplatePayload {
    fn roots(&self) -> &[ConstValueId] {
        &self.roots
    }
    fn roots_mut(&mut self) -> &mut [ConstValueId] {
        &mut self.roots
    }
}

/// Rebuild one stable folded value as interned nodes in the consumer's constant store.
///
/// WHAT: walks the public value against consumer-local canonical types and inserts each node once.
/// WHY: constant content lives only in `ConstValueStore`; projection creates no expression nodes.
#[cfg(test)]
pub(crate) fn materialize_public_folded_value<M: FoldedValueMaterialiser>(
    materialiser: &mut M,
    folded: &PublicFoldedValue,
    expected_type_id: TypeId,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    span: Option<SourceSpan>,
) -> Result<ConstValueId, Box<InfrastructureErrors>> {
    materialize_folded_value(
        materialiser,
        folded,
        expected_type_id,
        const_values,
        string_table,
        span,
    )
    .map_err(const_store_error_into_infrastructure_failure)
}

/// Test entry using the same source site for budget and resource provenance.
#[cfg(test)]
pub(in crate::compiler_frontend::ast) fn materialize_folded_value<M: FoldedValueMaterialiser>(
    materialiser: &mut M,
    folded: &PublicFoldedValue,
    expected_type_id: TypeId,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    span: Option<SourceSpan>,
) -> Result<ConstValueId, ConstValueStoreError> {
    import_folded_value(
        materialiser,
        folded,
        expected_type_id,
        const_values,
        string_table,
        ImportedRootMetadata::new(span, None, span),
    )
}

/// One source domain per donor across constants, receivers and field/parameter defaults.
/// The lookup key and every relative occurrence share the handle's existing package backing.
#[derive(Default)]
pub(in crate::compiler_frontend::ast) struct ImportedSiteOwners {
    handles: FxHashMap<Arc<StablePackageIdentity>, FrozenIdentityHandle>,
}

impl ImportedSiteOwners {
    fn handle(&mut self, package: &StablePackageIdentity) -> FrozenIdentityHandle {
        if let Some(handle) = self.handles.get(package) {
            return handle.clone();
        }
        let handle = FrozenIdentityHandle::for_domain(package.clone());
        let domain = handle.shared_domain().expect("a donor handle has a domain");
        self.handles.insert(Arc::clone(domain), handle.clone());
        handle
    }
}

struct ImportedTemplateSites<'a> {
    remaining: std::slice::Iter<'a, PublicTemplateSites>,
    donor: &'a StablePackageIdentity,
    owners: &'a mut ImportedSiteOwners,
}

impl ImportedTemplateSites<'_> {
    fn next(
        &mut self,
        budget: &mut EagerOrderedPublication,
        stage: CompilerStage,
    ) -> Result<Box<LocalTemplateSites>, ConstValueStoreError> {
        let sites = self.remaining.next().ok_or_else(|| {
            InfrastructureFailure::internal(
                stage,
                "Imported constant published fewer template sites than templates",
            )
        })?;
        budget.charge_scratch(
            std::mem::size_of::<LocalTemplateSites>()
                .saturating_add(
                    sites
                        .declarations
                        .len()
                        .saturating_add(sites.checks.len())
                        .saturating_mul(std::mem::size_of::<
                            TemplateOccurrenceSite<Option<FrozenIdentityHandle>>,
                        >()),
                )
                .saturating_add(sites.receivers.len().saturating_mul(std::mem::size_of::<
                    TemplateReceiverSite<Option<FrozenIdentityHandle>>,
                >())),
        )?;
        let mut owner = |package: &Option<StablePackageIdentity>| {
            Some(self.owners.handle(package.as_ref().unwrap_or(self.donor)))
        };
        Ok(Box::new(TemplateSites {
            declaration: sites.declaration,
            declarations: sites
                .declarations
                .iter()
                .map(|site| site.map_owner(&mut owner))
                .collect(),
            checks: {
                let mut mapped = Vec::with_capacity(sites.checks.len());
                for site in sites.checks.iter() {
                    budget.step()?;
                    mapped.push(site.map_owner(&mut owner));
                }
                crate::compiler_frontend::ast::templates::tir::insert_checks::freeze_range(
                    mapped, budget,
                )?
            },
            receivers: sites
                .receivers
                .iter()
                .map(|site| TemplateReceiverSite {
                    default: site
                        .default
                        .as_ref()
                        .map(|default| default.map_owner(&mut owner)),
                    span: site.span,
                    owner: owner(&site.owner),
                })
                .collect(),
            owner: owner(&sites.owner),
        }))
    }
}

/// Boundary inputs for one imported projection: the root's declaration provenance, the
/// site's donor domain and the published sites consumed as each nested value is rebuilt.
#[derive(Default)]
pub(in crate::compiler_frontend::ast) struct ImportedRootMetadata<'a> {
    sites: Option<(&'a FoldedSites, Option<Arc<StablePackageIdentity>>)>,
    synthetic_interface_provenance: SyntheticInterfaceProvenance,
    template_sites: Option<ImportedTemplateSites<'a>>,
    budget_span: Option<SourceSpan>,
    budget_owner: Option<&'a FrozenIdentityHandle>,
    resource_span: Option<SourceSpan>,
}

impl<'a> ImportedRootMetadata<'a> {
    pub(in crate::compiler_frontend::ast) fn with_sites(
        mut self,
        sites: &'a FoldedSites,
        donor: Option<(&mut ImportedSiteOwners, &StablePackageIdentity)>,
    ) -> Self {
        if !sites.is_empty() {
            let owner =
                donor.and_then(|(owners, package)| owners.handle(package).shared_domain().cloned());
            self.sites = Some((sites, owner));
        }
        self
    }

    /// The caller pays for decoding. Resource provenance stays with the authored value,
    /// even when the caller and the declaration use different source identity domains.
    pub(in crate::compiler_frontend::ast) fn new(
        consumer: Option<SourceSpan>,
        owner: Option<&'a FrozenIdentityHandle>,
        resource_span: Option<SourceSpan>,
    ) -> Self {
        Self {
            budget_span: consumer.or(resource_span),
            budget_owner: consumer.and(owner),
            resource_span,
            ..Self::default()
        }
    }
}

/// Converts a constant-store failure raised while projecting an imported value.
///
/// WHY: `Infrastructure` already carries the complete compiler failure aggregate that produced it.
/// A `Diagnostic` means the store rejected a projected node; imported folded input is validated
/// upstream, so it is reported as an invariant break rather than a user-facing diagnostic.
#[cfg(test)]
fn const_store_error_into_infrastructure_failure(
    error: ConstValueStoreError,
) -> Box<InfrastructureErrors> {
    match error {
        ConstValueStoreError::Infrastructure(errors) => errors,
        ConstValueStoreError::Diagnostic(diagnostic) => InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!("Imported folded value violated a constant store invariant: {diagnostic:?}"),
        )
        .into(),
    }
}

#[derive(Default)]
struct ImportedAllocations {
    embedded: bool,
    // Reserve an index before decoding its payload. Only completed definitions may be
    // referenced, excluding forward, self and ancestor references and cross-root reuse.
    definitions: Vec<Option<(ConstValueId, usize)>>,
    has_capacity_erasure: bool,
}

struct ImportedOccurrenceSites<'a> {
    occurrences: std::slice::Iter<'a, Option<FoldedSite>>,
    template_values: std::slice::Iter<'a, Option<FoldedSite>>,
    owner: Option<Arc<StablePackageIdentity>>,
}

pub(in crate::compiler_frontend::ast) fn import_folded_value<M: FoldedValueMaterialiser>(
    materialiser: &mut M,
    folded: &PublicFoldedValue,
    expected_type_id: TypeId,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    root: ImportedRootMetadata<'_>,
) -> Result<ConstValueId, ConstValueStoreError> {
    let ImportedRootMetadata {
        budget_span,
        budget_owner,
        resource_span: span,
        ..
    } = root;
    let (_, work) = standalone_template_budget(const_values, budget_span);
    let mut budget = EagerOrderedPublication::new(&work, budget_span);
    let id = const_values
        .stage_values_with_budget(&mut budget, |candidate, budget| {
            let mut decoder = FoldedImport {
                materialiser,
                const_values: candidate,
                strings: string_table,
                span,
                budget_span,
                budget,
                allocations: ImportedAllocations::default(),
                sites: root.sites.map(|(sites, owner)| ImportedOccurrenceSites {
                    occurrences: sites.occurrences.iter(),
                    template_values: sites.template_values.iter(),
                    owner,
                }),
                template_sites: root.template_sites,
                peak: 0,
                parents: Vec::new(),
            };
            let ImportStep::Ready(id) = decoder.run(ImportStep::Value(
                folded,
                expected_type_id,
                root.synthetic_interface_provenance,
            ))?
            else {
                unreachable!("a folded value yields one staged root")
            };
            decoder.finish_root(id)?;
            decoder.check_site_counts()?;
            Ok::<_, TemplateError>(Some(id))
        })
        .map_err(|error| match error {
            TemplateError::Budget(mut exhaustion) => {
                if exhaustion.span == budget_span
                    && budget_span.is_some()
                    && exhaustion.span_owner.is_none()
                {
                    exhaustion.span_owner = budget_owner.cloned();
                }
                TemplateError::Budget(exhaustion)
            }
            TemplateError::Diagnostic(mut diagnostic) => {
                if diagnostic.descriptor().code == "MOTH-RULE-0053"
                    && diagnostic.primary_span() == budget_span
                    && budget_span.is_some()
                    && let Some(owner) = budget_owner
                {
                    diagnostic.set_primary_frozen_identity_handle_if_missing(owner.clone());
                }
                TemplateError::Diagnostic(diagnostic)
            }
            other => other,
        })?
        .ok_or_else(|| {
            InfrastructureFailure::internal(M::IMPORT_STAGE, "Imported value has no staged root")
        })?;
    budget.commit();
    Ok(id)
}

// A single stack counts both folded values and template piece lists. A template operand
// starts a fresh allocation namespace without resetting the enclosing depth, work or site cursors.
struct FoldedImport<'a, 'store, 'input, M> {
    sites: Option<ImportedOccurrenceSites<'input>>,
    template_sites: Option<ImportedTemplateSites<'input>>,
    materialiser: &'a mut M,
    const_values: &'a mut ConstValueCandidate<'store>,
    strings: &'a mut StringTable,
    span: Option<SourceSpan>,
    budget_span: Option<SourceSpan>,
    budget: &'a mut EagerOrderedPublication,
    allocations: ImportedAllocations,
    // Deepest visited level within the current shared definition, including reused edges.
    peak: usize,
    parents: Vec<ImportParent<'input>>,
}

type LocalPieces = Vec<TemplatePiece<LocalLeaves>>;
type PublicOutput = TemplateOutput<CanonicalTypeIdentity>;
type LocalReceivers = Vec<SlotReceiver<LocalLeaves>>;

struct PieceList<'a> {
    remaining: &'a [TemplatePiece<PublicLeaves>],
    output: &'a PublicOutput,
    built: LocalPieces,
}
impl<'a> PieceList<'a> {
    fn new(remaining: &'a [TemplatePiece<PublicLeaves>], output: &'a PublicOutput) -> Self {
        Self {
            remaining,
            output,
            built: Vec::new(),
        }
    }
}
enum ImportStep<'a> {
    Value(&'a PublicFoldedValue, TypeId, SyntheticInterfaceProvenance),
    Ready(ConstValueId),
    Pieces(PieceList<'a>),
    Built(LocalPieces),
    Receivers(&'a [SlotReceiver<PublicLeaves>], LocalReceivers),
    ReadyReceivers(LocalReceivers),
}

enum ImportParent<'a> {
    Definition {
        index: usize,
        outer_peak: usize,
    },
    Coercion(ConstValueMetadata),
    Some(ConstValueMetadata),
    RangeStart(ConstValueMetadata, &'a PublicFoldedValue),
    RangeEnd(ConstValueMetadata, ConstValueId),
    Collection(
        ConstValueMetadata,
        TypeId,
        &'a [PublicFoldedValue],
        Vec<ConstValueId>,
    ),
    Map(
        ConstValueMetadata,
        &'a [MapEntry<PublicFoldedValue>],
        Vec<MapEntry<ConstValueId>>,
        Option<ConstValueId>,
    ),
    Fields(
        ConstValueMetadata,
        Option<(PathId, usize)>,
        &'a [PublicFoldedField],
        Vec<ConstValueField>,
        PathId,
    ),
    Template(
        ConstValueMetadata,
        &'a PublicConstTemplate,
        Option<Box<LocalTemplateSites>>,
        Option<&'a OwnedFoldedString>,
        LocalReceivers,
    ),
    Nested(
        PieceList<'a>,
        &'a TemplatePiece<PublicLeaves>,
        Option<LocalPieces>,
    ),
    Fallback(
        PieceList<'a>,
        Option<(&'a TemplateSlot<PublicLeaves>, TypeId)>,
        ImportedAllocations,
    ),
    InsertValue(
        PieceList<'a>,
        bool,
        TypeId,
        SyntheticInterfaceProvenance,
        ImportedAllocations,
    ),
    /// A binding test's compared constant, whose body is materialized after it.
    BindingConstant {
        list: PieceList<'a>,
        read: BindingRead<LocalLeaves>,
        negated: bool,
        type_id: TypeId,
        provenance: SyntheticInterfaceProvenance,
        body: &'a [TemplatePiece<PublicLeaves>],
        outer: ImportedAllocations,
    },
    BindingBody(
        PieceList<'a>,
        BindingRead<LocalLeaves>,
        StoredBindingTest<LocalLeaves>,
    ),
    ReceiverDefault {
        remaining: &'a [SlotReceiver<PublicLeaves>],
        built: LocalReceivers,
        output: TemplateOutput<TypeId>,
        outer: ImportedAllocations,
    },
}

impl<'input, M: FoldedValueMaterialiser> FoldedImport<'_, '_, 'input, M> {
    fn run(
        &mut self,
        mut step: ImportStep<'input>,
    ) -> Result<ImportStep<'input>, ConstValueStoreError> {
        loop {
            step = match step {
                ImportStep::Value(value, ty, provenance) => {
                    self.check_depth(1)?;
                    self.budget.step()?;
                    self.value(value, ty, provenance)?
                }
                ImportStep::Pieces(list) => {
                    self.check_depth(1)?;
                    self.pieces(list)?
                }
                ImportStep::Receivers(remaining, built) => {
                    self.check_depth(1)?;
                    self.prepare_receivers(remaining, built)?
                }
                returned => {
                    let Some(parent) = self.parents.pop() else {
                        let stack = std::mem::take(&mut self.parents);
                        self.budget.release_scratch(
                            stack.capacity() * std::mem::size_of::<ImportParent<'_>>(),
                        );
                        return Ok(returned);
                    };
                    match returned {
                        ImportStep::Ready(id) => self.resume_value(parent, id)?,
                        ImportStep::Built(pieces) => self.resume_pieces(parent, pieces)?,
                        _ => unreachable!(),
                    }
                }
            };
        }
    }
    fn check_depth(&mut self, height: usize) -> Result<(), ConstValueStoreError> {
        check_const_graph_height(self.parents.len(), height, self.budget_span)?;
        self.peak = self.peak.max(self.parents.len() + height);
        Ok(())
    }
    fn start_template_value(&mut self) -> ImportedAllocations {
        std::mem::replace(
            &mut self.allocations,
            ImportedAllocations {
                embedded: true,
                ..Default::default()
            },
        )
    }
    fn receivers(
        &mut self,
        receivers: &'input [SlotReceiver<PublicLeaves>],
    ) -> Result<ImportStep<'input>, ConstValueStoreError> {
        self.budget.charge_scratch(
            receivers
                .len()
                .saturating_mul(std::mem::size_of::<SlotReceiver<LocalLeaves>>()),
        )?;
        Ok(ImportStep::Receivers(
            receivers,
            Vec::with_capacity(receivers.len()),
        ))
    }

    /// Each default is an independent folded root. Finish it before the next
    /// receiver so embedded occurrence sites are consumed in export order.
    fn prepare_receivers(
        &mut self,
        mut remaining: &'input [SlotReceiver<PublicLeaves>],
        mut built: LocalReceivers,
    ) -> Result<ImportStep<'input>, ConstValueStoreError> {
        while let Some((receiver, rest)) = remaining.split_first() {
            self.budget.step()?;
            let output = self.output(&receiver.output)?;
            if let Some(default) = receiver
                .value
                .as_ref()
                .and_then(|value| value.default.as_deref())
            {
                let type_id = ConstructionOutput::from_pattern_output(&output).result_type();
                self.budget
                    .charge_scratch(default.provenance.cloned_allocation_bytes())?;
                let outer = self.start_template_value();
                self.budget.push(
                    &mut self.parents,
                    ImportParent::ReceiverDefault {
                        remaining,
                        built,
                        output,
                        outer,
                    },
                )?;
                return Ok(ImportStep::Value(
                    &default.value,
                    type_id,
                    default.provenance.clone(),
                ));
            }
            built.push(self.receiver(receiver, output, None)?);
            remaining = rest;
        }
        if let Some(ImportParent::Template(_, template, _, _, receivers)) = self.parents.last_mut()
        {
            *receivers = built;
            Ok(ImportStep::Pieces(PieceList::new(
                &template.pieces,
                &template.output,
            )))
        } else {
            Ok(ImportStep::ReadyReceivers(built))
        }
    }

    fn receiver(
        &mut self,
        receiver: &SlotReceiver<PublicLeaves>,
        output: TemplateOutput<TypeId>,
        default: Option<Box<SlotReceiverDefault<LocalLeaves>>>,
    ) -> Result<SlotReceiver<LocalLeaves>, ConstValueStoreError> {
        let replay_condition = if let Some(chains) = &receiver.replay_condition {
            let bytes = chains.iter().fold(
                chains
                    .len()
                    .saturating_mul(std::mem::size_of::<Vec<SlotKey>>()),
                |bytes, chain| {
                    bytes.saturating_add(chain.len().saturating_mul(std::mem::size_of::<SlotKey>()))
                },
            );
            self.budget.charge_scratch(bytes)?;
            Some(
                chains
                    .iter()
                    .map(|chain| chain.iter().map(|key| self.key(key)).collect())
                    .collect::<Result<Vec<_>, ConstValueStoreError>>()?,
            )
        } else {
            None
        };
        let value = match &receiver.value {
            None => None,
            Some(value) => Some(SlotReceiverValue {
                type_id: self
                    .materialiser
                    .intern_canonical_type(&value.type_id, self.strings)?,
                body: value
                    .body
                    .as_ref()
                    .map(|body| self.output(body))
                    .transpose()?,
                default,
            }),
        };
        Ok(SlotReceiver {
            key: self.key(&receiver.key)?,
            output,
            consumes_value: receiver.consumes_value,
            value,
            replay_condition,
        })
    }

    fn finish_root(&mut self, id: ConstValueId) -> Result<(), ConstValueStoreError> {
        let allocations = std::mem::take(&mut self.allocations);
        if allocations.has_capacity_erasure {
            validate_imported_collection_views::<M>(
                self.const_values,
                self.materialiser.type_environment(),
                id,
                self.budget,
            )?;
        }
        self.budget.release_scratch(
            allocations.definitions.capacity()
                * std::mem::size_of::<Option<(ConstValueId, usize)>>(),
        );
        Ok(())
    }
    fn check_site_counts(&self) -> Result<(), ConstValueStoreError> {
        if self
            .sites
            .as_ref()
            .is_some_and(|sites| sites.occurrences.len() != 0 || sites.template_values.len() != 0)
        {
            return Err(InfrastructureFailure::internal(
                M::IMPORT_STAGE,
                "Imported constant published more occurrence sites than values",
            )
            .into());
        }
        if self
            .template_sites
            .as_ref()
            .is_some_and(|sites| sites.remaining.len() != 0)
        {
            return Err(InfrastructureFailure::internal(
                M::IMPORT_STAGE,
                "Imported constant published more template sites than templates",
            )
            .into());
        }
        Ok(())
    }
    fn child(
        &mut self,
        parent: ImportParent<'input>,
        value: &'input PublicFoldedValue,
        ty: TypeId,
    ) -> Result<ImportStep<'input>, ConstValueStoreError> {
        self.budget.push(&mut self.parents, parent)?;
        Ok(ImportStep::Value(
            value,
            ty,
            SyntheticInterfaceProvenance::empty(),
        ))
    }
    fn insert(
        &mut self,
        metadata: ConstValueMetadata,
        payload: ConstValuePayload,
    ) -> Result<ImportStep<'input>, ConstValueStoreError> {
        let id = insert_imported_value(self.const_values, self.budget, metadata, payload)?;
        if let Some(site) = self.next_site()? {
            self.const_values.set_donor_site(id, site, self.budget)?;
        }
        Ok(ImportStep::Ready(id))
    }

    fn next_site(&mut self) -> Result<Option<FoldedSite>, ConstValueStoreError> {
        let Some(sites) = &mut self.sites else {
            return Ok(None);
        };
        let cursor = if self.allocations.embedded {
            &mut sites.template_values
        } else {
            &mut sites.occurrences
        };
        let site = cursor.next().ok_or_else(|| {
            InfrastructureFailure::internal(
                M::IMPORT_STAGE,
                "Imported constant published fewer occurrence sites than values",
            )
        })?;
        Ok(site.as_ref().and_then(|site| {
            let owner = site.owner.as_ref().or(sites.owner.as_ref())?;
            Some(FoldedSite {
                owner: Some(Arc::clone(owner)),
                span: site.span,
            })
        }))
    }
    fn resume_value(
        &mut self,
        parent: ImportParent<'input>,
        id: ConstValueId,
    ) -> Result<ImportStep<'input>, ConstValueStoreError> {
        use ImportParent as P;
        match parent {
            P::Definition { index, outer_peak } => {
                self.const_values.require_owned_allocation(id)?;
                // The transport definition wrapper isn't part of the referenced value.
                let height = self.peak - self.parents.len() - 1;
                self.allocations.definitions[index] = Some((id, height));
                self.peak = self.peak.max(outer_peak);
                Ok(ImportStep::Ready(id))
            }
            P::Coercion(metadata) => self.insert(metadata, ConstValuePayload::Coerced(id)),
            P::Some(metadata) => self.insert(metadata, ConstValuePayload::OptionSome(id)),
            P::RangeStart(metadata, end) => self.child(
                P::RangeEnd(metadata, id),
                end,
                folded_range_endpoint_type::<M>(end)?,
            ),
            P::RangeEnd(metadata, start) => {
                self.insert(metadata, ConstValuePayload::Range { start, end: id })
            }
            P::Collection(metadata, ty, remaining, mut items) => {
                self.budget.push(&mut items, id)?;
                self.collection(metadata, ty, remaining, items)
            }
            P::Map(metadata, entries, mut items, key) => {
                if let Some(key) = key {
                    self.budget.push(&mut items, MapEntry { key, value: id })?;
                    self.map(metadata, &entries[1..], items, None)
                } else {
                    self.map(metadata, entries, items, Some(id))
                }
            }
            P::Fields(metadata, choice, remaining, mut fields, name) => {
                self.budget
                    .push(&mut fields, ConstValueField { name, value: id })?;
                self.fields(metadata, choice, remaining, fields)
            }
            P::Fallback(mut list, slot, outer) => {
                self.finish_root(id)?;
                self.allocations = outer;
                let piece = if let Some((slot, type_id)) = slot {
                    TemplatePiece::Slot(TemplateSlot {
                        key: self.key(&slot.key)?,
                        default: Some(SlotValue {
                            type_id,
                            value: id,
                            provenance: slot
                                .default
                                .as_ref()
                                .expect("scheduled fallback")
                                .provenance
                                .clone(),
                        }),
                    })
                } else {
                    TemplatePiece::Splice(id)
                };
                self.budget.push(&mut list.built, piece)?;
                Ok(ImportStep::Pieces(list))
            }
            P::InsertValue(mut list, whole, type_id, provenance, outer) => {
                self.finish_root(id)?;
                self.allocations = outer;
                let piece = TemplatePiece::InsertValue {
                    whole,
                    value: SlotValue {
                        type_id,
                        value: id,
                        provenance,
                    },
                };
                self.budget.push(&mut list.built, piece)?;
                Ok(ImportStep::Pieces(list))
            }
            P::BindingConstant {
                list,
                read,
                negated,
                type_id,
                provenance,
                body,
                outer,
            } => {
                self.finish_root(id)?;
                self.allocations = outer;
                let test = BindingTest::Equals {
                    value: SlotValue {
                        type_id,
                        value: id,
                        provenance,
                    },
                    negated,
                };
                let output = list.output;
                self.budget
                    .push(&mut self.parents, P::BindingBody(list, read, test))?;
                Ok(ImportStep::Pieces(PieceList::new(body, output)))
            }
            P::ReceiverDefault {
                remaining,
                mut built,
                output,
                outer,
            } => {
                self.finish_root(id)?;
                self.allocations = outer;
                let (receiver, rest) = remaining.split_first().expect("scheduled receiver");
                let default = receiver
                    .value
                    .as_ref()
                    .and_then(|v| v.default.as_deref())
                    .expect("scheduled default");
                self.budget
                    .charge_scratch(std::mem::size_of::<SlotReceiverDefault<LocalLeaves>>())?;
                let default = Box::new(SlotReceiverDefault {
                    value: id,
                    provenance: default.provenance.clone(),
                    kind: default.kind.clone(),
                });
                built.push(self.receiver(receiver, output, Some(default))?);
                Ok(ImportStep::Receivers(rest, built))
            }
            P::Template(..) | P::Nested(..) | P::BindingBody(..) => {
                unreachable!("template parent requires a piece list")
            }
        }
    }
    fn collection(
        &mut self,
        metadata: ConstValueMetadata,
        ty: TypeId,
        remaining: &'input [PublicFoldedValue],
        items: Vec<ConstValueId>,
    ) -> Result<ImportStep<'input>, ConstValueStoreError> {
        match remaining.split_first() {
            Some((value, rest)) => self.child(
                ImportParent::Collection(metadata, ty, rest, items),
                value,
                ty,
            ),
            None => self.insert(metadata, ConstValuePayload::Collection(items)),
        }
    }
    fn map(
        &mut self,
        metadata: ConstValueMetadata,
        remaining: &'input [MapEntry<PublicFoldedValue>],
        items: Vec<MapEntry<ConstValueId>>,
        key: Option<ConstValueId>,
    ) -> Result<ImportStep<'input>, ConstValueStoreError> {
        let shape = self
            .materialiser
            .type_environment()
            .map_shape(metadata.type_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    M::IMPORT_STAGE,
                    "Imported folded map value has a non-map canonical type",
                )
            })?;
        let Some(first) = remaining.first() else {
            return self.insert(metadata, ConstValuePayload::Map(items));
        };
        let (value, ty) = if key.is_some() {
            (&first.value, shape.value_type)
        } else {
            (&first.key, shape.key_type)
        };
        self.child(
            ImportParent::Map(metadata, remaining, items, key),
            value,
            ty,
        )
    }
    fn fields(
        &mut self,
        metadata: ConstValueMetadata,
        choice: Option<(PathId, usize)>,
        remaining: &'input [PublicFoldedField],
        fields: Vec<ConstValueField>,
    ) -> Result<ImportStep<'input>, ConstValueStoreError> {
        let types = self.materialiser.type_environment();
        let common = types.fields_for(metadata.type_id).ok_or_else(|| {
            InfrastructureFailure::internal(
                M::IMPORT_STAGE,
                "Imported aggregate has no canonical fields",
            )
        })?;
        let payload = if let Some((_, tag)) = choice {
            &types
                .variants_for(metadata.type_id)
                .and_then(|variants| variants.get(tag))
                .ok_or_else(|| {
                    InfrastructureFailure::internal(M::IMPORT_STAGE, "Imported variant is missing")
                })?
                .payload[..]
        } else {
            &[]
        };
        if fields.len() + remaining.len() != common.len() + payload.len() {
            return Err(InfrastructureFailure::internal(M::IMPORT_STAGE,"Imported folded aggregate value has a field count inconsistent with its canonical type").into());
        }
        let Some((field, rest)) = remaining.split_first() else {
            return self.insert(
                metadata,
                match choice {
                    None => ConstValuePayload::Record(fields),
                    Some((nominal_path, tag)) => ConstValuePayload::Choice {
                        nominal_path,
                        tag,
                        fields,
                    },
                },
            );
        };
        // The folded layout is the common prefix followed by the selected variant payload;
        // positional canonical identities are authoritative even when names repeat across arms.
        let definition = if fields.len() < common.len() {
            &common[fields.len()]
        } else {
            &payload[fields.len() - common.len()]
        };
        let (name, ty) = (definition.name, definition.type_id);
        let definition_name = self
            .materialiser
            .path_fork()
            .component(name)
            .map(|id| self.strings.resolve(id))
            .ok_or_else(|| {
                InfrastructureFailure::internal(M::IMPORT_STAGE, "Imported field path has no name")
            })?;
        if definition_name != field.name {
            return Err(InfrastructureFailure::internal(M::IMPORT_STAGE,format!("Imported folded aggregate field '{}' does not match canonical field '{definition_name}'",field.name)).into());
        }
        if self
            .materialiser
            .intern_canonical_type(&field.type_identity, self.strings)?
            != ty
        {
            return Err(InfrastructureFailure::internal(
                M::IMPORT_STAGE,
                "Imported folded aggregate field type disagrees with its canonical definition",
            )
            .into());
        }
        self.child(
            ImportParent::Fields(metadata, choice, rest, fields, name),
            &field.value,
            ty,
        )
    }
    fn value(
        &mut self,
        folded: &'input PublicFoldedValue,
        expected_type_id: TypeId,
        mut provenance: SyntheticInterfaceProvenance,
    ) -> Result<ImportStep<'input>, ConstValueStoreError> {
        // The resource anchor belongs to the donor, not to each decoded occurrence. A
        // store span must be local: the caller may publish this value directly from a
        // provider's captured constant, outside the imported body's span-clearing window.
        let resource_span = self.span;
        let materialiser = &mut *self.materialiser;
        let string_table = &mut *self.strings;
        let allocations = &mut self.allocations;
        if !matches!(
            folded,
            PublicFoldedValue::AllocationDefinition { .. }
                | PublicFoldedValue::AllocationReference { .. }
        ) {
            self.budget
                .charge_scratch(provenance.cloned_allocation_bytes())?;
        }
        let node = |value_kind| ConstValueMetadata {
            type_id: expected_type_id,
            value_mode: ValueMode::ImmutableReference,
            span: None,
            contains_regular_division: false,
            synthetic_interface_provenance: provenance.clone(),
            value_kind,
        };
        match folded {
            PublicFoldedValue::AllocationDefinition { index, definition } => {
                if *index != allocations.definitions.len() {
                    return Err(InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported allocation definitions must have consecutive authored indices",
                    )
                    .into());
                }
                let definition_type =
                    materialiser.intern_canonical_type(&definition.type_identity, string_table)?;
                if definition_type != expected_type_id {
                    return Err(InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported allocation definition disagrees with its expected canonical type",
                    )
                    .into());
                }
                self.budget.push(&mut allocations.definitions, None)?;
                let union_bytes = if definition.provenance.is_empty() {
                    0
                } else {
                    provenance.union_allocation_bytes(&definition.provenance)
                };
                self.budget.charge_scratch(union_bytes)?;
                provenance.merge(&definition.provenance);
                self.budget.release_scratch(union_bytes);
                self.budget.push(
                    &mut self.parents,
                    ImportParent::Definition {
                        index: *index,
                        outer_peak: std::mem::take(&mut self.peak),
                    },
                )?;
                Ok(ImportStep::Value(
                    &definition.value,
                    expected_type_id,
                    provenance,
                ))
            }
            PublicFoldedValue::AllocationReference {
                index,
                provenance: extra,
            } => {
                let (id,height)=allocations.definitions.get(*index).copied().flatten().ok_or_else(||InfrastructureFailure::internal(M::IMPORT_STAGE,"Imported allocation reference does not name a completed definition in this root"))?;
                self.check_depth(height)?;
                let bytes = if extra.is_empty() {
                    provenance.owned_allocation_bytes()
                } else {
                    provenance.union_allocation_bytes(extra)
                };
                self.budget.charge_scratch(bytes)?;
                provenance.merge(extra);
                let site = self.next_site()?;
                let occurrence = self.const_values.insert_imported_allocation_reference(
                    id,
                    expected_type_id,
                    None,
                    site,
                    provenance,
                    self.budget,
                )?;
                if occurrence == id {
                    // Matching metadata reuses the definition; no provenance was retained.
                    self.budget.release_scratch(bytes);
                }
                Ok(ImportStep::Ready(occurrence))
            }
            PublicFoldedValue::AllocationCoercion {
                inner_type,
                value,
                provenance,
            } => {
                let inner_type = materialiser.intern_canonical_type(inner_type, string_table)?;
                if inner_type != expected_type_id {
                    let types = materialiser.type_environment();
                    if types.is_collection(inner_type) || types.is_collection(expected_type_id) {
                    if !is_folded_collection_capacity_erasure(types, inner_type, expected_type_id) {
                        return Err(InfrastructureFailure::internal(
                            M::IMPORT_STAGE,
                            "Imported folded coercion cannot change collection type except to erase capacity",
                        )
                        .into());
                    }
                    allocations.has_capacity_erasure = true;
                } else if !crate::compiler_frontend::type_coercion::compatibility::is_type_compatible(
                    expected_type_id, inner_type, types,
                ) || types.option_inner_type(expected_type_id) == Some(inner_type) {
                    return Err(InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded coercion disagrees with its canonical type",
                    ).into());
                }
                }
                let mut metadata = node(ConstValueKind::Composite);
                if !provenance.is_empty() {
                    let old_bytes = metadata
                        .synthetic_interface_provenance
                        .owned_allocation_bytes();
                    self.budget.charge_scratch(
                        metadata
                            .synthetic_interface_provenance
                            .union_allocation_bytes(provenance),
                    )?;
                    metadata.synthetic_interface_provenance.merge(provenance);
                    self.budget.release_scratch(old_bytes);
                }
                self.child(ImportParent::Coercion(metadata), value, inner_type)
            }
            PublicFoldedValue::Number(value) => {
                if materialiser
                    .type_environment()
                    .number_scale(expected_type_id)
                    != Some(value.scale())
                {
                    return Err(InfrastructureFailure::internal(M::IMPORT_STAGE, format!(
                    "Imported folded Dec value at scale {} disagrees with its consumer-local canonical type",
                    value.scale()
                ))
                .into());
                }
                self.insert(
                    node(ConstValueKind::Literal),
                    ConstValuePayload::Number(value.clone()),
                )
            }
            PublicFoldedValue::FixedScalar(value) => {
                if expected_type_id != builtin_type_ids::fixed_scalar(value.scalar()) {
                    return Err(InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded fixed scalar disagrees with its canonical type",
                    )
                    .into());
                }
                self.insert(
                    node(ConstValueKind::Literal),
                    ConstValuePayload::FixedScalar(*value),
                )
            }
            PublicFoldedValue::Bool(value) => {
                if expected_type_id != builtin_type_ids::BOOL {
                    return Err(InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded Bool disagrees with its canonical type",
                    )
                    .into());
                }
                self.insert(
                    node(ConstValueKind::Literal),
                    ConstValuePayload::Bool(*value),
                )
            }
            PublicFoldedValue::Char(value) => {
                if expected_type_id != builtin_type_ids::CHAR {
                    return Err(InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded Char disagrees with its canonical type",
                    )
                    .into());
                }
                self.insert(
                    node(ConstValueKind::Literal),
                    ConstValuePayload::Char(*value),
                )
            }
            PublicFoldedValue::String(value) => {
                if expected_type_id != builtin_type_ids::STRING {
                    return Err(InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded String disagrees with its canonical type",
                    )
                    .into());
                }
                charge_imported_string(self.budget, value)?;
                let value = materialize_owned_folded_string(value, string_table, |origin| {
                    materialiser.intern_resource_origin(origin, resource_span)
                })?;
                self.insert(
                    node(ConstValueKind::Literal),
                    ConstValuePayload::String(value),
                )
            }
            PublicFoldedValue::ConstTemplate { template, folded } => {
                let sites = self
                    .template_sites
                    .as_mut()
                    .map(|sites| sites.next(self.budget, M::IMPORT_STAGE))
                    .transpose()?;
                self.budget.push(
                    &mut self.parents,
                    ImportParent::Template(
                        node(ConstValueKind::Composite),
                        template,
                        sites,
                        folded.as_ref(),
                        Vec::new(),
                    ),
                )?;
                self.receivers(&template.receivers)
            }
            PublicFoldedValue::Collection(values) => {
                let shape = materialiser
                    .type_environment()
                    .collection_shape(expected_type_id)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            M::IMPORT_STAGE,
                            "Imported folded collection value has a non-collection canonical type",
                        )
                    })?;
                if shape
                    .fixed_capacity
                    .is_some_and(|capacity| values.len() > capacity)
                {
                    return Err(InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded collection exceeds its canonical capacity",
                    )
                    .into());
                }
                let ty = shape.element_type;
                self.collection(node(ConstValueKind::Composite), ty, values, Vec::new())
            }
            PublicFoldedValue::Map(entries) => {
                self.map(node(ConstValueKind::Composite), entries, Vec::new(), None)
            }
            PublicFoldedValue::Record(fields) => {
                if !materialiser
                    .type_environment()
                    .custom_type_for(expected_type_id)
                    .is_some_and(|definition| definition.is_field_only())
                {
                    return Err(InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded record value has a canonical type without fields",
                    )
                    .into());
                }
                self.fields(node(ConstValueKind::Composite), None, fields, Vec::new())
            }
            PublicFoldedValue::Choice {
                type_identity,
                variant_name,
                fields,
            } => {
                let choice_type_id =
                    materialiser.intern_canonical_type(type_identity, string_table)?;
                if choice_type_id != expected_type_id {
                    return Err(InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded choice value disagrees with its declared canonical type",
                    )
                    .into());
                }
                let types = materialiser.type_environment();
                let tag =
                    Self::choice_tag_for_name(types, string_table, choice_type_id, variant_name)?;
                let path = types.nominal_path(choice_type_id).copied().ok_or_else(|| {
                    InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded choice type has no consumer-local nominal path",
                    )
                })?;
                self.fields(
                    node(ConstValueKind::Composite),
                    Some((path, tag)),
                    fields,
                    Vec::new(),
                )
            }
            PublicFoldedValue::Range { start, end } => {
                if expected_type_id != builtin_type_ids::RANGE {
                    return Err(InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded range disagrees with its canonical type",
                    )
                    .into());
                }
                // A range has no shared endpoint identity: preserve each folded scalar's exact type
                // instead of applying the unconstrained literal default.
                self.child(
                    ImportParent::RangeStart(node(ConstValueKind::Composite), end),
                    start,
                    folded_range_endpoint_type::<M>(start)?,
                )
            }
            PublicFoldedValue::OptionSome(value) => {
                let inner_type_id = materialiser
                    .type_environment()
                    .option_inner_type(expected_type_id)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            M::IMPORT_STAGE,
                            "Imported folded option value has a non-option canonical type",
                        )
                    })?;
                self.child(
                    ImportParent::Some(node(ConstValueKind::Composite)),
                    value,
                    inner_type_id,
                )
            }
            PublicFoldedValue::OptionNone => {
                if !materialiser
                    .type_environment()
                    .option_inner_type(expected_type_id)
                    .is_some_and(|inner| materialiser.type_environment().get(inner).is_some())
                {
                    return Err(InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded option value has an invalid canonical type",
                    )
                    .into());
                }
                self.insert(node(ConstValueKind::Literal), ConstValuePayload::OptionNone)
            }
        }
    }
    fn choice_tag_for_name(
        types: &TypeEnvironment,
        strings: &StringTable,
        type_id: TypeId,
        variant_name: &str,
    ) -> Result<usize, InfrastructureFailure> {
        let variants = types
            .custom_type_for(type_id)
            .filter(|definition| definition.has_variants())
            .and_then(|_| types.variants_for(type_id))
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    M::IMPORT_STAGE,
                    "Imported folded choice has a non-choice canonical type",
                )
            })?;
        variants
            .iter()
            .find(|variant| strings.resolve(variant.name) == variant_name)
            .map(|variant| variant.tag)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    M::IMPORT_STAGE,
                    format!("Imported folded choice names unknown variant '{variant_name}'"),
                )
            })
    }

    fn template(
        &mut self,
        template: &PublicConstTemplate,
        sites: Option<Box<LocalTemplateSites>>,
        folded: Option<&OwnedFoldedString>,
        pieces: LocalPieces,
        receivers: LocalReceivers,
    ) -> Result<(ConstValueKind, ConstValuePayload), ConstValueStoreError> {
        let kind = match template.kind {
            TemplatePatternKind::Wrapper => ConstValueKind::TemplateWrapper,
            TemplatePatternKind::SlotInsert(_) => ConstValueKind::SlotInsertTemplate,
        };
        if let Some(sites) = &sites
            && sites.declarations.len() != template.declarations.len()
        {
            return Err(InfrastructureFailure::internal(
                M::IMPORT_STAGE,
                "Imported template published a different number of declaration sites than declaration events",
            )
            .into());
        }
        if let Some(sites) = &sites
            && sites.checks.len() != template.checks.len()
        {
            return Err(InfrastructureFailure::internal(
                M::IMPORT_STAGE,
                "Imported template published a different number of operand sites than checks",
            )
            .into());
        }
        if let Some(value) = folded {
            charge_imported_string(self.budget, value)?;
        }
        self.budget.charge_scratch(
            std::mem::size_of::<ConstTemplatePattern<LocalLeaves>>()
                .saturating_add(template.folded_provenance.cloned_allocation_bytes())
                .saturating_add(
                    template
                        .declarations
                        .len()
                        .saturating_mul(std::mem::size_of::<SlotDeclaration<TypeId>>()),
                )
                .saturating_add(
                    template
                        .checks
                        .len()
                        .saturating_mul(std::mem::size_of::<InsertCheck<TypeId>>()),
                ),
        )?;
        let folded = folded
            .map(|value| {
                materialize_owned_folded_string(value, self.strings, |origin| {
                    self.materialiser.intern_resource_origin(origin, self.span)
                })
            })
            .transpose()?;
        let mut declarations = Vec::with_capacity(template.declarations.len());
        for event in &template.declarations {
            self.budget.step()?;
            if let SlotDeclaration::Guard { receiver, .. } | SlotDeclaration::Read { receiver, .. } =
                event
                && *receiver >= receivers.len()
            {
                return Err(InfrastructureFailure::internal(
                    M::IMPORT_STAGE,
                    "Imported template declaration has no receiver",
                )
                .into());
            }
            declarations.push(event.try_map(|output| self.output(output))?);
        }
        let mut checks = Vec::with_capacity(template.checks.len());
        for check in template.checks.iter() {
            self.budget.step()?;
            checks.push(check.try_map(|identity| {
                self.materialiser
                    .intern_canonical_type(identity, self.strings)
            })?);
        }
        let pattern = ConstTemplatePattern {
            kind: match &template.kind {
                TemplatePatternKind::Wrapper => TemplatePatternKind::Wrapper,
                TemplatePatternKind::SlotInsert(key) => {
                    TemplatePatternKind::SlotInsert(self.key(key)?)
                }
            },
            output: self.output(&template.output)?,
            declarations,
            checks: crate::compiler_frontend::ast::templates::tir::insert_checks::freeze_range(
                checks,
                self.budget,
            )?,
            receivers,
            pieces,
            formatted_insert: template.formatted_insert,
            folded_provenance: template.folded_provenance.clone(),
        };
        Ok((
            kind,
            ConstValuePayload::Template {
                template: StoredConstTemplate::Portable {
                    pattern: Box::new(pattern),
                    authored_insert: None,
                    sites,
                },
                folded,
            },
        ))
    }

    fn binding_read(
        &mut self,
        read: &BindingRead<PublicLeaves>,
    ) -> Result<BindingRead<LocalLeaves>, ConstValueStoreError> {
        self.budget.charge_scratch(
            read.fields
                .len()
                .saturating_mul(std::mem::size_of::<LocalBindingField>()),
        )?;
        read.try_map(
            |identity| {
                self.materialiser
                    .intern_canonical_type(identity, self.strings)
            },
            |&slot| Ok(LocalBindingField::Common(slot)),
        )
    }
    fn optional_type(
        &mut self,
        identity: Option<&CanonicalTypeIdentity>,
    ) -> Result<Option<TypeId>, ConstValueStoreError> {
        identity
            .map(|identity| {
                self.materialiser
                    .intern_canonical_type(identity, self.strings)
            })
            .transpose()
    }
    fn pieces(
        &mut self,
        mut list: PieceList<'input>,
    ) -> Result<ImportStep<'input>, ConstValueStoreError> {
        while let Some((piece, rest)) = list.remaining.split_first() {
            self.budget.step()?;
            list.remaining = rest;
            let projected = match piece {
                TemplatePiece::Text(value) => {
                    charge_imported_string(self.budget, value)?;
                    let span = self.span;
                    let materialiser = &mut *self.materialiser;
                    TemplatePiece::Text(materialize_owned_folded_string(
                        value,
                        self.strings,
                        |origin| materialiser.intern_resource_origin(origin, span),
                    )?)
                }
                TemplatePiece::Provenance(provenance) => {
                    self.budget
                        .charge_scratch(provenance.cloned_allocation_bytes())?;
                    TemplatePiece::Provenance(provenance.clone())
                }
                TemplatePiece::Slot(slot) if slot.default.is_none() => {
                    TemplatePiece::Slot(TemplateSlot {
                        key: self.key(&slot.key)?,
                        default: None,
                    })
                }
                TemplatePiece::Slot(slot) => {
                    let default = slot.default.as_ref().expect("slot with fallback");
                    self.budget
                        .charge_scratch(default.provenance.cloned_allocation_bytes())?;
                    let ty = self
                        .materialiser
                        .intern_canonical_type(&default.type_id, self.strings)?;
                    let outer = self.start_template_value();
                    self.budget.push(
                        &mut self.parents,
                        ImportParent::Fallback(list, Some((slot, ty)), outer),
                    )?;
                    return Ok(ImportStep::Value(
                        &default.value,
                        ty,
                        default.provenance.clone(),
                    ));
                }
                TemplatePiece::InsertValue { whole, value } => {
                    self.budget
                        .charge_scratch(value.provenance.cloned_allocation_bytes())?;
                    let ty = self
                        .materialiser
                        .intern_canonical_type(&value.type_id, self.strings)?;
                    let outer = self.start_template_value();
                    self.budget.push(
                        &mut self.parents,
                        ImportParent::InsertValue(
                            list,
                            *whole,
                            ty,
                            value.provenance.clone(),
                            outer,
                        ),
                    )?;
                    return Ok(ImportStep::Value(
                        &value.value,
                        ty,
                        value.provenance.clone(),
                    ));
                }
                TemplatePiece::Splice(value) => {
                    let ty = ConstructionOutput::from_pattern_output(&self.output(list.output)?)
                        .result_type();
                    let outer = self.start_template_value();
                    return self.child(ImportParent::Fallback(list, None, outer), value, ty);
                }
                TemplatePiece::InsertChild { body }
                | TemplatePiece::InsertControl { body }
                | TemplatePiece::SuppliedGuard { body, .. }
                | TemplatePiece::Member { body, .. }
                | TemplatePiece::Group { body, .. }
                | TemplatePiece::SlotLoop { source: body, .. }
                | TemplatePiece::LoopHead {
                    aggregate: body, ..
                } => {
                    let output = match piece {
                        TemplatePiece::Member { output, .. }
                        | TemplatePiece::Group { output, .. }
                        | TemplatePiece::SlotLoop { output, .. }
                        | TemplatePiece::LoopHead { output, .. } => output,
                        _ => list.output,
                    };
                    self.budget
                        .push(&mut self.parents, ImportParent::Nested(list, piece, None))?;
                    return Ok(ImportStep::Pieces(PieceList::new(body, output)));
                }
                TemplatePiece::BindingTest { read, test, body } => {
                    let read = self.binding_read(read)?;
                    let test = match test {
                        BindingTest::Is(value) => BindingTest::Is(*value),
                        BindingTest::Present(identity) => BindingTest::Present(
                            self.materialiser
                                .intern_canonical_type(identity, self.strings)?,
                        ),
                        BindingTest::ChoiceTag(ChoiceTag { type_id, variant }) => {
                            let type_id = self
                                .materialiser
                                .intern_canonical_type(type_id, self.strings)?;
                            let variant = Self::choice_tag_for_name(
                                self.materialiser.type_environment(),
                                self.strings,
                                type_id,
                                variant,
                            )?;
                            BindingTest::ChoiceTag(ChoiceTag { type_id, variant })
                        }
                        BindingTest::Equals { value, negated } => {
                            self.budget
                                .charge_scratch(value.provenance.cloned_allocation_bytes())?;
                            let type_id = self
                                .materialiser
                                .intern_canonical_type(&value.type_id, self.strings)?;
                            let outer = self.start_template_value();
                            self.budget.push(
                                &mut self.parents,
                                ImportParent::BindingConstant {
                                    list,
                                    read,
                                    negated: *negated,
                                    type_id,
                                    provenance: value.provenance.clone(),
                                    body,
                                    outer,
                                },
                            )?;
                            return Ok(ImportStep::Value(
                                &value.value,
                                type_id,
                                value.provenance.clone(),
                            ));
                        }
                    };
                    let output = list.output;
                    self.budget.push(
                        &mut self.parents,
                        ImportParent::BindingBody(list, read, test),
                    )?;
                    return Ok(ImportStep::Pieces(PieceList::new(body, output)));
                }
                TemplatePiece::LoopItem { role, read } => TemplatePiece::LoopItem {
                    role: *role,
                    read: self.binding_read(read)?,
                },
                TemplatePiece::LoopIndex {
                    role,
                    level,
                    coerced,
                } => TemplatePiece::LoopIndex {
                    role: *role,
                    level: *level,
                    coerced: self.optional_type(coerced.as_ref())?,
                },
                TemplatePiece::LoopAggregate => TemplatePiece::LoopAggregate,
            };
            self.budget.push(&mut list.built, projected)?;
        }
        Ok(ImportStep::Built(list.built))
    }
    fn resume_pieces(
        &mut self,
        parent: ImportParent<'input>,
        pieces: LocalPieces,
    ) -> Result<ImportStep<'input>, ConstValueStoreError> {
        let (mut list, piece, first) = match parent {
            ImportParent::Template(mut metadata, template, sites, folded, receivers) => {
                let (kind, payload) = self.template(template, sites, folded, pieces, receivers)?;
                metadata.value_kind = kind;
                return self.insert(metadata, payload);
            }
            ImportParent::Nested(list, piece, first) => (list, piece, first),
            ImportParent::BindingBody(mut list, read, test) => {
                let built = TemplatePiece::BindingTest {
                    read,
                    test,
                    body: pieces,
                };
                self.budget.push(&mut list.built, built)?;
                return Ok(ImportStep::Pieces(list));
            }
            _ => unreachable!("a piece list belongs to a template or enclosing piece"),
        };
        let built = match piece {
            TemplatePiece::InsertChild { .. } => TemplatePiece::InsertChild { body: pieces },
            TemplatePiece::InsertControl { .. } => TemplatePiece::InsertControl { body: pieces },
            TemplatePiece::SuppliedGuard { key, .. } => TemplatePiece::SuppliedGuard {
                key: self.key(key)?,
                body: pieces,
            },
            TemplatePiece::Member { output, inline, .. } => TemplatePiece::Member {
                output: self.output(output)?,
                inline: *inline,
                body: pieces,
            },
            TemplatePiece::Group {
                output,
                escape_html,
                ..
            } => TemplatePiece::Group {
                output: self.output(output)?,
                escape_html: *escape_html,
                body: pieces,
            },
            TemplatePiece::SlotLoop { body: second, .. }
            | TemplatePiece::LoopHead {
                wrapper: second, ..
            } => {
                let Some(first) = first else {
                    let output = list.output;
                    self.budget.push(
                        &mut self.parents,
                        ImportParent::Nested(list, piece, Some(pieces)),
                    )?;
                    return Ok(ImportStep::Pieces(PieceList::new(second, output)));
                };
                match piece {
                    TemplatePiece::SlotLoop {
                        key,
                        output,
                        bindings,
                        value_lane,
                        step,
                        ..
                    } => TemplatePiece::SlotLoop {
                        key: self.key(key)?,
                        output: self.output(output)?,
                        source: first,
                        bindings: *bindings,
                        value_lane: *value_lane,
                        step: *step,
                        body: pieces,
                    },
                    TemplatePiece::LoopHead { output, .. } => TemplatePiece::LoopHead {
                        output: self.output(output)?,
                        aggregate: first,
                        wrapper: pieces,
                    },
                    _ => unreachable!("only a loop schedules a second child list"),
                }
            }
            _ => unreachable!("only container pieces schedule child lists"),
        };
        self.budget.push(&mut list.built, built)?;
        Ok(ImportStep::Pieces(list))
    }
    fn output(
        &mut self,
        output: &TemplateOutput<CanonicalTypeIdentity>,
    ) -> Result<TemplateOutput<TypeId>, ConstValueStoreError> {
        output.try_map(|identity| {
            self.materialiser
                .intern_canonical_type(identity, self.strings)
        })
    }

    fn key(&mut self, key: &PublicTemplateSlotKey) -> Result<SlotKey, ConstValueStoreError> {
        Ok(match key {
            PublicTemplateSlotKey::Default => SlotKey::Default,
            PublicTemplateSlotKey::Named(name) => {
                self.budget.charge_scratch(name.len())?;
                SlotKey::Named(self.strings.intern(name))
            }
            PublicTemplateSlotKey::Positional(position) => SlotKey::Positional(*position),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum CollectionView {
    Exposed,
    Erased,
}

/// A growable view must not invalidate a fixed view's capacity by growing the same backing
/// storage. Check value edges before exposing the decoded root, not before each runtime read.
fn validate_imported_collection_views<M: FoldedValueMaterialiser>(
    const_values: &ConstValueCandidate<'_>,
    types: &TypeEnvironment,
    root: ConstValueId,
    budget: &mut EagerOrderedPublication,
) -> Result<(), ConstValueStoreError> {
    use CollectionView::{Erased, Exposed};

    let missing =
        || InfrastructureFailure::internal(M::IMPORT_STAGE, "Imported collection view is missing");
    let mut pending = Vec::new();
    budget.push(&mut pending, (root, Exposed))?;
    let mut seen = FxHashMap::default();
    let mut seen_bytes = 0;
    while let Some((id, view)) = pending.pop() {
        budget.step().map_err(ConstValueStoreError::from)?;
        let id = const_values.shared_allocation(id).unwrap_or(id);
        if seen.contains_key(&(id, view)) {
            continue;
        }
        budget.reserve_map(&mut seen, &mut seen_bytes)?;
        seen.insert((id, view), ());
        match const_values.payload(id).ok_or_else(missing)? {
            ConstValuePayload::Coerced(inner) => {
                let ty = const_values.metadata(id).ok_or_else(missing)?.type_id;
                let inner_ty = const_values.metadata(*inner).ok_or_else(missing)?.type_id;
                // A transparent wrapper keeps its incoming view. A real erasure hides only
                // this backing allocation, not any collections stored in its elements.
                let inner_view = if is_folded_collection_capacity_erasure(types, inner_ty, ty) {
                    Erased
                } else {
                    view
                };
                budget.push(&mut pending, (*inner, inner_view))?;
            }
            // Each embedded value, including a shared default, finished its own
            // allocation root. Its capacity views cannot alias the enclosing graph.
            ConstValuePayload::Template { .. } => {}
            payload => {
                let other_view = match view {
                    Exposed => Erased,
                    Erased => Exposed,
                };
                if matches!(payload, ConstValuePayload::Collection(_))
                    && seen.contains_key(&(id, other_view))
                {
                    return Err(InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded graph exposes fixed and growable views of one collection",
                    )
                    .into());
                }
                try_visit_payload_children(payload, |child| {
                    budget.push(&mut pending, (child, Exposed))?;
                    Ok::<_, ConstValueStoreError>(())
                })?;
            }
        }
    }
    let pending_bytes = pending.capacity() * std::mem::size_of::<(ConstValueId, CollectionView)>();
    drop(pending);
    drop(seen);
    budget.release_scratch(pending_bytes);
    budget.release_scratch(seen_bytes);
    Ok(())
}

/// Account for imported text before interning it or allocating its structural pieces.
fn charge_imported_string(
    budget: &mut EagerOrderedPublication,
    value: &OwnedFoldedString,
) -> Result<(), ConstValueStoreError> {
    let bytes = match value {
        OwnedFoldedString::Text(text) => text.len(),
        OwnedFoldedString::Pieces(pieces) => pieces.iter().fold(
            pieces
                .len()
                .saturating_mul(std::mem::size_of::<ConstStringPiece>()),
            |bytes, piece| {
                bytes.saturating_add(match piece {
                    OwnedFoldedStringPiece::Text(text)
                    | OwnedFoldedStringPiece::GeneratedLink(text, _) => text.len(),
                    OwnedFoldedStringPiece::Resource(..) | OwnedFoldedStringPiece::SiteRoot(_) => 0,
                })
            },
        ),
    };
    budget.charge_scratch(bytes)?;
    Ok(())
}

fn insert_imported_value(
    candidate: &mut ConstValueCandidate<'_>,
    budget: &mut EagerOrderedPublication,
    metadata: ConstValueMetadata,
    payload: ConstValuePayload,
) -> Result<ConstValueId, ConstValueStoreError> {
    candidate
        .reserve_staged_row(budget)
        .map_err(ConstValueStoreError::from)?;
    candidate.insert_value(metadata, payload)
}

fn folded_range_endpoint_type<M: FoldedValueMaterialiser>(
    endpoint: &PublicFoldedValue,
) -> Result<TypeId, ConstValueStoreError> {
    match endpoint {
        PublicFoldedValue::FixedScalar(value) => Ok(builtin_type_ids::fixed_scalar(value.scalar())),
        _ => Err(InfrastructureFailure::internal(
            M::IMPORT_STAGE,
            "Imported folded range endpoints must be fixed scalar values",
        )
        .into()),
    }
}
