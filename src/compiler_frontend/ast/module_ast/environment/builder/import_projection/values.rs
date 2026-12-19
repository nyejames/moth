//! Imported aliases, constants, defaults, and folded values.

use super::*;
use crate::compiler_frontend::ast::ast_nodes::DeclarationValue;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};

use crate::compiler_frontend::ast::const_values::store::StoredConstTemplate;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValueField, ConstValueMetadata,
    try_visit_payload_children,
};
use crate::compiler_frontend::ast::const_values::{
    ConstValueId, ConstValuePayload, ConstValueStore, ConstValueStoreError,
};
use crate::compiler_frontend::ast::expressions::expression_store::MapEntry;
use crate::compiler_frontend::ast::expressions::expression_types::{
    ConstRecordState, ConstValueKind,
};
use crate::compiler_frontend::ast::templates::template::SlotKey;
use crate::compiler_frontend::ast::templates::tir::ConstructionOutput;
use crate::compiler_frontend::builtins::casts::targets::is_folded_collection_capacity_erasure;
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::datatypes::definitions::FieldDefinition;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::folded_template::{
    ConstTemplatePattern, LocalLeaves, LocalTemplateSites, PublicLeaves, SlotDefault, SlotReceiver,
    TemplateOutput, TemplatePatternKind, TemplatePiece, TemplateReceiverSite, TemplateSites,
    TemplateSlot,
};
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
use rustc_hash::FxHashSet;

/// Services needed to invert one stable folded value into a fresh AST environment.
///
/// WHAT: keeps canonical-type interning, path interning and the active type environment explicit
/// while allowing imported declarations and generated materialisation to share one folded-value
/// inverse projection.
/// WHY: a second recursive value converter would make defaults and constants diverge between
/// provider dependencies and generated sidecars.
pub(crate) trait FoldedValueMaterialiser {
    const IMPORT_STAGE: CompilerStage = CompilerStage::AstConstruction;

    fn field_path_exhausted(_span: Option<SourceSpan>) -> ConstValueStoreError {
        InfrastructureFailure::internal(Self::IMPORT_STAGE, "Imported field path table exhausted")
            .into()
    }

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

    pub(in crate::compiler_frontend::ast::module_ast::environment::builder) fn project_imported_constant_declarations(
        &mut self,
        string_table: &mut StringTable,
    ) -> Result<(), Box<InfrastructureErrors>> {
        let imported = self
            .binding_environment
            .imported_declarations_by_local_path
            .clone();
        for (local_path, origin) in imported {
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
            let declaration = self.project_imported_constant(
                local_path,
                &constant,
                &declaration_provenance,
                &origin,
                string_table,
            )?;
            append_projected_constant(
                &mut self.declaration_table,
                &mut self.resolved_module_constants,
                declaration,
                self.path_fork,
            )?;
        }
        Ok(())
    }
    fn project_imported_constant(
        &mut self,
        local_path: PathId,
        constant: &PublicConstantSemantics,
        declaration_provenance: &SyntheticInterfaceProvenance,
        origin: &OriginDeclarationId,
        string_table: &mut StringTable,
    ) -> Result<Declaration, Box<InfrastructureErrors>> {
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
        // Imported constants are explicit compile-time values: a named record root is a nominal
        // const record, and declaration provenance attaches to that root node only.
        // A site without an owner belongs to the package that defined this constant; a receiver
        // keeps its own donor package when a wrapper composes another one.
        let mut site_owners = ImportedSiteOwners::new(origin.module_origin().package().clone());
        let mut template_sites = Vec::with_capacity(constant.template_sites.len());
        for sites in &constant.template_sites {
            let receivers = sites
                .receivers
                .iter()
                .map(|site| TemplateReceiverSite {
                    span: site.span,
                    owner: site_owners.handle(site.owner.as_ref()),
                })
                .collect::<Vec<_>>()
                .into_boxed_slice();
            template_sites.push(TemplateSites {
                declaration: sites.declaration,
                receivers,
                owner: site_owners.handle(sites.owner.as_ref()),
            });
        }
        let root = ImportedRootMetadata {
            const_record: true,
            synthetic_interface_provenance,
            template_sites,
        };
        let id = self
            .with_owned_const_values(|builder, const_values| {
                import_folded_value(
                    builder,
                    &constant.folded_value,
                    type_id,
                    const_values,
                    string_table,
                    None,
                    root,
                )
            })
            .map_err(const_store_error_into_infrastructure_failure)?;
        self.context
            .const_values
            .bind_module_constant(local_path, id)
            .map_err(const_store_error_into_infrastructure_failure)?;

        Ok(Declaration {
            id: local_path,
            type_id,
            type_syntax: None,
            value_mode: ValueMode::ImmutableReference,
            value: DeclarationValue::Default(id),
            binding_span: None,
            config_contract: None,
        })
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
        expected_type_id: TypeId,
        string_table: &mut StringTable,
    ) -> Result<ConstValueId, Box<InfrastructureErrors>> {
        // Public folded values intentionally omit declaration spans, so imported projections
        // have no authored range to carry into a consumer-local resource table.
        self.with_owned_const_values(|builder, const_values| {
            materialize_public_folded_value(
                builder,
                folded,
                expected_type_id,
                const_values,
                string_table,
                None,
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
                    OwnedFoldedStringPiece::Resource(origin) => {
                        ConstStringPiece::Resource(intern_resource_origin(origin)?)
                    }
                    OwnedFoldedStringPiece::SiteRoot => ConstStringPiece::SiteRoot,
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
    let kind = match template.kind {
        TemplatePatternKind::Wrapper => ConstValueKind::TemplateWrapper,
        TemplatePatternKind::SlotInsert(_) => ConstValueKind::SlotInsertTemplate,
    };
    let folded = folded
        .map(|value| {
            materialize_owned_folded_string(value, strings, |origin| {
                materialiser.intern_resource_origin(origin, span)
            })
        })
        .transpose()?;
    let pattern = TemplateImport {
        materialiser,
        const_values,
        strings,
        span,
    }
    .pattern(template)?;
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

struct TemplateImport<'a, M> {
    materialiser: &'a mut M,
    const_values: &'a mut ConstValueStore,
    strings: &'a mut StringTable,
    span: Option<SourceSpan>,
}

impl<M: FoldedValueMaterialiser> TemplateImport<'_, M> {
    fn pattern(
        &mut self,
        pattern: &PublicConstTemplate,
    ) -> Result<ConstTemplatePattern<LocalLeaves>, ConstValueStoreError> {
        Ok(ConstTemplatePattern {
            kind: match &pattern.kind {
                TemplatePatternKind::Wrapper => TemplatePatternKind::Wrapper,
                TemplatePatternKind::SlotInsert(key) => {
                    TemplatePatternKind::SlotInsert(self.key(key))
                }
            },
            output: self.output(&pattern.output)?,
            receivers: pattern
                .receivers
                .iter()
                .map(|receiver| {
                    let replay_condition = receiver.replay_condition.as_ref().map(|chains| {
                        chains
                            .iter()
                            .map(|chain| chain.iter().map(|key| self.key(key)).collect())
                            .collect()
                    });
                    Ok(SlotReceiver {
                        key: self.key(&receiver.key),
                        output: self.output(&receiver.output)?,
                        consumes_value: receiver.consumes_value,
                        replay_condition,
                    })
                })
                .collect::<Result<_, ConstValueStoreError>>()?,
            pieces: self.pieces(&pattern.pieces, &pattern.output)?,
            conditional_child_wrappers: self.patterns(&pattern.conditional_child_wrappers)?,
            folded_provenance: pattern.folded_provenance.clone(),
        })
    }

    fn patterns(
        &mut self,
        patterns: &[PublicConstTemplate],
    ) -> Result<Vec<ConstTemplatePattern<LocalLeaves>>, ConstValueStoreError> {
        patterns
            .iter()
            .map(|pattern| self.pattern(pattern))
            .collect()
    }

    fn pieces(
        &mut self,
        pieces: &[TemplatePiece<PublicLeaves>],
        output: &TemplateOutput<CanonicalTypeIdentity>,
    ) -> Result<Vec<TemplatePiece<LocalLeaves>>, ConstValueStoreError> {
        pieces
            .iter()
            .map(|piece| self.piece(piece, output))
            .collect()
    }

    fn piece(
        &mut self,
        piece: &TemplatePiece<PublicLeaves>,
        output: &TemplateOutput<CanonicalTypeIdentity>,
    ) -> Result<TemplatePiece<LocalLeaves>, ConstValueStoreError> {
        Ok(match piece {
            TemplatePiece::Text(value) => {
                let span = self.span;
                let materialiser = &mut *self.materialiser;
                TemplatePiece::Text(materialize_owned_folded_string(
                    value,
                    self.strings,
                    |origin| materialiser.intern_resource_origin(origin, span),
                )?)
            }
            TemplatePiece::Provenance(provenance) => TemplatePiece::Provenance(provenance.clone()),
            TemplatePiece::Slot(slot) => TemplatePiece::Slot(TemplateSlot {
                key: self.key(&slot.key),
                default: match &slot.default {
                    Some(default) => {
                        let type_id = self
                            .materialiser
                            .intern_canonical_type(&default.type_id, self.strings)?;
                        Some(SlotDefault {
                            type_id,
                            value: self.value(&default.value, type_id, &default.provenance)?,
                            provenance: default.provenance.clone(),
                        })
                    }
                    None => None,
                },
                applied_child_wrappers: self.patterns(&slot.applied_child_wrappers)?,
                child_wrappers: self.patterns(&slot.child_wrappers)?,
                skip_parent_child_wrappers: slot.skip_parent_child_wrappers,
            }),
            TemplatePiece::InsertChild {
                skip_parent_child_wrappers,
                body,
            } => TemplatePiece::InsertChild {
                skip_parent_child_wrappers: *skip_parent_child_wrappers,
                body: self.pieces(body, output)?,
            },
            TemplatePiece::SuppliedGuard { key, body } => TemplatePiece::SuppliedGuard {
                key: self.key(key),
                body: self.pieces(body, output)?,
            },
            TemplatePiece::Splice(value) => {
                let collection =
                    ConstructionOutput::from_pattern_output(&self.output(output)?).result_type();
                TemplatePiece::Splice(self.value(
                    value,
                    collection,
                    &SyntheticInterfaceProvenance::empty(),
                )?)
            }
            TemplatePiece::Member {
                output,
                inline,
                body,
            } => TemplatePiece::Member {
                output: self.output(output)?,
                inline: *inline,
                body: self.pieces(body, output)?,
            },
            TemplatePiece::Group {
                output,
                wrappers,
                body,
            } => TemplatePiece::Group {
                output: self.output(output)?,
                wrappers: self.patterns(wrappers)?,
                body: self.pieces(body, output)?,
            },
            TemplatePiece::SlotLoop {
                key,
                output: loop_output,
                source,
                bindings,
                body,
            } => {
                let source = self.pieces(source, loop_output)?;
                let loop_output = self.output(loop_output)?;
                let body = self.pieces(body, output)?;
                TemplatePiece::SlotLoop {
                    key: self.key(key),
                    output: loop_output,
                    source,
                    bindings: *bindings,
                    body,
                }
            }
            TemplatePiece::LoopItem { role, level } => TemplatePiece::LoopItem {
                role: *role,
                level: *level,
            },
            TemplatePiece::LoopIndex { role, level } => TemplatePiece::LoopIndex {
                role: *role,
                level: *level,
            },
        })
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

    /// A fallback keeps its donor provenance on the fresh root it materialises.
    fn value(
        &mut self,
        value: &PublicFoldedValue,
        expected_type_id: TypeId,
        provenance: &SyntheticInterfaceProvenance,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        import_folded_value(
            self.materialiser,
            value,
            expected_type_id,
            self.const_values,
            self.strings,
            self.span,
            ImportedRootMetadata {
                const_record: false,
                synthetic_interface_provenance: provenance.clone(),
                template_sites: Vec::new(),
            },
        )
    }

    fn key(&mut self, key: &PublicTemplateSlotKey) -> SlotKey {
        match key {
            PublicTemplateSlotKey::Default => SlotKey::Default,
            PublicTemplateSlotKey::Named(name) => SlotKey::Named(self.strings.intern(name)),
            PublicTemplateSlotKey::Positional(position) => SlotKey::Positional(*position),
        }
    }
}

/// Rebuild one stable folded value as interned nodes in the consumer's constant store.
///
/// WHAT: walks the public value against consumer-local canonical types and inserts each node once.
/// WHY: constant content lives only in `ConstValueStore`; projection creates no expression nodes.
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

/// Shared decoder for direct dependency imports and generated defaults/private constants.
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
        span,
        ImportedRootMetadata::default(),
    )
}

/// One frozen identity handle per distinct donor package within one imported constant.
///
/// WHY: every site of the same package resolves through one late-bound handle instead of a fresh
///      handle per declaration or receiver.
struct ImportedSiteOwners {
    donor: StablePackageIdentity,
    handles: Vec<(StablePackageIdentity, FrozenIdentityHandle)>,
}

impl ImportedSiteOwners {
    fn new(donor: StablePackageIdentity) -> Self {
        let handle = FrozenIdentityHandle::for_domain(donor.clone());
        Self {
            handles: vec![(donor.clone(), handle)],
            donor,
        }
    }

    fn handle(&mut self, owner: Option<&StablePackageIdentity>) -> Option<FrozenIdentityHandle> {
        let package = owner.unwrap_or(&self.donor);
        if let Some((_, handle)) = self.handles.iter().find(|(known, _)| known == package) {
            return Some(handle.clone());
        }
        let handle = FrozenIdentityHandle::for_domain(package.clone());
        let returned = handle.clone();
        self.handles.push((package.clone(), handle));
        Some(returned)
    }
}

/// Declaration-level facts applied only to the outermost node of one imported projection.
///
/// WHAT: carries declaration provenance, whether a named record is a nominal const record and
///       the published sites of each template the value holds.
/// WHY: nested folded children never inherit declaration facts, so only the root node stores them.
#[derive(Default)]
struct ImportedRootMetadata {
    const_record: bool,
    synthetic_interface_provenance: SyntheticInterfaceProvenance,
    template_sites: Vec<LocalTemplateSites>,
}

/// Converts a constant-store failure raised while projecting an imported value.
///
/// WHY: `Infrastructure` already carries the complete compiler failure aggregate that produced it.
/// A `Diagnostic` means the store rejected a projected node; imported folded input is validated
/// upstream, so it is reported as an invariant break rather than a user-facing diagnostic.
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
    // A reserved index is None until its definition has completed.
    definitions: Vec<Option<ConstValueId>>,
    has_capacity_erasure: bool,
    // One published entry per template, met in fold order. None when nothing was published.
    template_sites: Option<std::vec::IntoIter<LocalTemplateSites>>,
}

fn import_folded_value<M: FoldedValueMaterialiser>(
    materialiser: &mut M,
    folded: &PublicFoldedValue,
    expected_type_id: TypeId,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    span: Option<SourceSpan>,
    mut root: ImportedRootMetadata,
) -> Result<ConstValueId, ConstValueStoreError> {
    let template_sites = std::mem::take(&mut root.template_sites);
    let mut allocations = ImportedAllocations {
        template_sites: (!template_sites.is_empty()).then(|| template_sites.into_iter()),
        ..ImportedAllocations::default()
    };
    let id = import_folded_occurrence(
        materialiser,
        folded,
        expected_type_id,
        const_values,
        string_table,
        span,
        root,
        &mut allocations,
    )?;
    if allocations.has_capacity_erasure {
        validate_imported_collection_views::<M>(const_values, materialiser.type_environment(), id)?;
    }
    if allocations
        .template_sites
        .is_some_and(|mut sites| sites.next().is_some())
    {
        return Err(InfrastructureFailure::internal(
            M::IMPORT_STAGE,
            "Imported constant published more template sites than templates",
        )
        .into());
    }
    Ok(id)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum CollectionView {
    Exposed,
    Erased,
}

/// A growable view must not invalidate a fixed view's capacity by growing the same backing
/// storage. Check value edges before exposing the decoded root, not before each runtime read.
fn validate_imported_collection_views<M: FoldedValueMaterialiser>(
    const_values: &ConstValueStore,
    types: &TypeEnvironment,
    root: ConstValueId,
) -> Result<(), ConstValueStoreError> {
    use CollectionView::{Erased, Exposed};

    let missing =
        || InfrastructureFailure::internal(M::IMPORT_STAGE, "Imported collection view is missing");
    let mut pending = vec![(root, Exposed)];
    let mut seen = FxHashSet::default();
    while let Some((id, view)) = pending.pop() {
        let id = const_values.shared_allocation(id).unwrap_or(id);
        if !seen.insert((id, view)) {
            continue;
        }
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
                pending.push((*inner, inner_view));
            }
            payload => {
                let other_view = match view {
                    Exposed => Erased,
                    Erased => Exposed,
                };
                if matches!(payload, ConstValuePayload::Collection(_))
                    && seen.contains(&(id, other_view))
                {
                    return Err(InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded graph exposes fixed and growable views of one collection",
                    )
                    .into());
                }
                try_visit_payload_children(payload, |child| {
                    pending.push((child, Exposed));
                    Ok::<_, ConstValueStoreError>(())
                })?;
            }
        }
    }
    Ok(())
}

/// `None` reserves the first authored index before decoding its payload. Only completed slots may
/// be referenced, ruling out forward, self and ancestor references as well as cross-root reuse.
#[allow(
    clippy::too_many_arguments,
    reason = "folded import context and root-only metadata"
)]
fn import_folded_occurrence<M: FoldedValueMaterialiser>(
    materialiser: &mut M,
    folded: &PublicFoldedValue,
    expected_type_id: TypeId,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    span: Option<SourceSpan>,
    mut root: ImportedRootMetadata,
    allocations: &mut ImportedAllocations,
) -> Result<ConstValueId, ConstValueStoreError> {
    let node = |value_kind: ConstValueKind| ConstValueMetadata {
        type_id: expected_type_id,
        value_mode: ValueMode::ImmutableReference,
        span,
        const_record_state: ConstRecordState::RuntimeValue,
        contains_regular_division: false,
        synthetic_interface_provenance: root.synthetic_interface_provenance.clone(),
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
            allocations.definitions.push(None);
            root.synthetic_interface_provenance
                .merge(&definition.provenance);
            let id = import_folded_occurrence(
                materialiser,
                &definition.value,
                expected_type_id,
                const_values,
                string_table,
                span,
                root,
                allocations,
            )?;
            const_values.require_owned_allocation(id)?;
            allocations.definitions[*index] = Some(id);
            Ok(id)
        }
        PublicFoldedValue::AllocationReference { index, provenance } => {
            let id = allocations.definitions.get(*index).copied().flatten().ok_or_else(|| {
                InfrastructureFailure::internal(
                    M::IMPORT_STAGE,
                    "Imported allocation reference does not name a completed definition in this root",
                )
            })?;
            root.synthetic_interface_provenance.merge(provenance);
            const_values.insert_imported_allocation_reference(
                id,
                expected_type_id,
                span,
                root.synthetic_interface_provenance,
            )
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
                }
            }
            let mut metadata = node(ConstValueKind::Composite);
            metadata.synthetic_interface_provenance.merge(provenance);
            let inner = import_folded_occurrence(
                materialiser,
                value,
                inner_type,
                const_values,
                string_table,
                span,
                ImportedRootMetadata::default(),
                allocations,
            )?;
            const_values.insert_value(metadata, ConstValuePayload::Coerced(inner))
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
            const_values.insert_value(
                node(ConstValueKind::Literal),
                ConstValuePayload::Number(value.clone()),
            )
        }
        PublicFoldedValue::FixedScalar(value) => const_values.insert_value(
            node(ConstValueKind::Literal),
            ConstValuePayload::FixedScalar(*value),
        ),
        PublicFoldedValue::Bool(value) => const_values.insert_value(
            node(ConstValueKind::Literal),
            ConstValuePayload::Bool(*value),
        ),
        PublicFoldedValue::Char(value) => const_values.insert_value(
            node(ConstValueKind::Literal),
            ConstValuePayload::Char(*value),
        ),
        PublicFoldedValue::String(value) => {
            let value = materialize_owned_folded_string(value, string_table, |origin| {
                materialiser.intern_resource_origin(origin, span)
            })?;
            const_values.insert_value(
                node(ConstValueKind::Literal),
                ConstValuePayload::String(value),
            )
        }
        PublicFoldedValue::ConstTemplate { template, folded } => {
            let sites = allocations
                .template_sites
                .as_mut()
                .map(|sites| {
                    sites.next().map(Box::new).ok_or_else(|| {
                        InfrastructureFailure::internal(
                            M::IMPORT_STAGE,
                            "Imported constant published fewer template sites than templates",
                        )
                    })
                })
                .transpose()?;
            let (kind, payload) = materialize_owned_const_template(
                materialiser,
                template,
                sites,
                folded.as_ref(),
                const_values,
                string_table,
                span,
            )?;
            const_values.insert_value(node(kind), payload)
        }
        PublicFoldedValue::Collection(values) => {
            let element_type_id = materialiser
                .type_environment()
                .collection_shape(expected_type_id)
                .map(|shape| shape.element_type)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded collection value has a non-collection canonical type",
                    )
                })?;
            let mut items = Vec::with_capacity(values.len());
            for value in values {
                items.push(import_folded_occurrence(
                    materialiser,
                    value,
                    element_type_id,
                    const_values,
                    string_table,
                    span,
                    ImportedRootMetadata::default(),
                    allocations,
                )?);
            }
            const_values.insert_value(
                node(ConstValueKind::Composite),
                ConstValuePayload::Collection(items),
            )
        }
        PublicFoldedValue::Map(entries) => {
            let shape = materialiser
                .type_environment()
                .map_shape(expected_type_id)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded map value has a non-map canonical type",
                    )
                })?;
            let mut imported = Vec::with_capacity(entries.len());
            for entry in entries {
                let key = import_folded_occurrence(
                    materialiser,
                    &entry.key,
                    shape.key_type,
                    const_values,
                    string_table,
                    span,
                    ImportedRootMetadata::default(),
                    allocations,
                )?;
                let value = import_folded_occurrence(
                    materialiser,
                    &entry.value,
                    shape.value_type,
                    const_values,
                    string_table,
                    span,
                    ImportedRootMetadata::default(),
                    allocations,
                )?;
                imported.push(MapEntry { key, value });
            }
            const_values.insert_value(
                node(ConstValueKind::Composite),
                ConstValuePayload::Map(imported),
            )
        }
        PublicFoldedValue::Record(fields) => {
            // Anonymous const records keep their field facts on the folded values: the
            // compile-time marker type has no field definitions, so import projects the folded
            // fields directly and marks the node as a compile-time member group.
            if expected_type_id
                == materialiser
                    .type_environment()
                    .anonymous_const_record_type()
            {
                let mut projected = Vec::with_capacity(fields.len());
                for field in fields {
                    let field_type_id =
                        materialiser.intern_canonical_type(&field.type_identity, string_table)?;
                    let field_path = materialiser
                        .path_fork()
                        .try_intern_child(PathId::ROOT, string_table.intern(&field.name))
                        .ok_or_else(|| M::field_path_exhausted(span))?;
                    let value = import_folded_occurrence(
                        materialiser,
                        &field.value,
                        field_type_id,
                        const_values,
                        string_table,
                        span,
                        ImportedRootMetadata::default(),
                        allocations,
                    )?;
                    projected.push(ConstValueField {
                        name: field_path,
                        value,
                    });
                }
                let mut metadata = node(ConstValueKind::Composite);
                metadata.const_record_state = ConstRecordState::ConstRecord;
                const_values.insert_value(metadata, ConstValuePayload::Record(projected))
            } else {
                let types = materialiser.type_environment();
                let definitions = types
                    .custom_type_for(expected_type_id)
                    .filter(|definition| definition.is_field_only())
                    .and_then(|_| types.fields_for(expected_type_id))
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            M::IMPORT_STAGE,
                            "Imported folded record value has a canonical type without fields",
                        )
                    })?
                    .to_vec();
                let projected = import_named_fields(
                    materialiser,
                    fields,
                    &definitions,
                    const_values,
                    string_table,
                    span,
                    allocations,
                )?;
                let mut metadata = node(ConstValueKind::Composite);
                if root.const_record {
                    metadata.const_record_state = ConstRecordState::ConstRecord;
                }
                const_values.insert_value(metadata, ConstValuePayload::Record(projected))
            }
        }
        PublicFoldedValue::Choice {
            type_identity,
            variant_name,
            fields,
        } => {
            let choice_type_id = materialiser.intern_canonical_type(type_identity, string_table)?;
            if choice_type_id != expected_type_id {
                return Err(InfrastructureFailure::internal(
                    M::IMPORT_STAGE,
                    "Imported folded choice value disagrees with its declared canonical type",
                )
                .into());
            }
            let types = materialiser.type_environment();
            let variant = types
                .custom_type_for(choice_type_id)
                .filter(|definition| definition.has_variants())
                .and_then(|_| types.variants_for(choice_type_id))
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded choice value has a non-choice canonical type",
                    )
                })?
                .iter()
                .find(|variant| string_table.resolve(variant.name) == variant_name)
                .cloned()
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        format!(
                            "Imported folded choice value names unknown variant '{variant_name}'"
                        ),
                    )
                })?;
            let field_definitions = variant.payload.as_ref();
            let nominal_path = materialiser
                .type_environment()
                .nominal_path(choice_type_id)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        M::IMPORT_STAGE,
                        "Imported folded choice type has no consumer-local nominal path",
                    )
                })?
                .to_owned();
            let projected = import_named_fields(
                materialiser,
                fields,
                field_definitions,
                const_values,
                string_table,
                span,
                allocations,
            )?;
            const_values.insert_value(
                node(ConstValueKind::Composite),
                ConstValuePayload::Choice {
                    nominal_path,
                    tag: variant.tag,
                    fields: projected,
                },
            )
        }
        PublicFoldedValue::Range { start, end } => {
            // A range has no shared endpoint identity: preserve each folded scalar's exact type
            // instead of applying the unconstrained literal default.
            let start_type_id = folded_range_endpoint_type::<M>(start)?;
            let end_type_id = folded_range_endpoint_type::<M>(end)?;
            let start_id = import_folded_occurrence(
                materialiser,
                start,
                start_type_id,
                const_values,
                string_table,
                span,
                ImportedRootMetadata::default(),
                allocations,
            )?;
            let end_id = import_folded_occurrence(
                materialiser,
                end,
                end_type_id,
                const_values,
                string_table,
                span,
                ImportedRootMetadata::default(),
                allocations,
            )?;
            const_values.insert_value(
                node(ConstValueKind::Composite),
                ConstValuePayload::Range {
                    start: start_id,
                    end: end_id,
                },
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
            let inner = import_folded_occurrence(
                materialiser,
                value,
                inner_type_id,
                const_values,
                string_table,
                span,
                ImportedRootMetadata::default(),
                allocations,
            )?;
            const_values.insert_value(
                node(ConstValueKind::Composite),
                ConstValuePayload::OptionSome(inner),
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
            const_values.insert_value(node(ConstValueKind::Literal), ConstValuePayload::OptionNone)
        }
    }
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

fn import_named_fields<M: FoldedValueMaterialiser>(
    materialiser: &mut M,
    fields: &[PublicFoldedField],
    definitions: &[FieldDefinition],
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    span: Option<SourceSpan>,
    allocations: &mut ImportedAllocations,
) -> Result<Vec<ConstValueField>, ConstValueStoreError> {
    if fields.len() != definitions.len() {
        return Err(InfrastructureFailure::internal(M::IMPORT_STAGE,
            "Imported folded aggregate value has a field count inconsistent with its canonical type",
        )
        .into());
    }

    let mut projected = Vec::with_capacity(fields.len());
    for (field, definition) in fields.iter().zip(definitions) {
        let definition_name = materialiser
            .path_fork()
            .component(definition.name)
            .map(|name| string_table.resolve(name))
            .ok_or_else(|| {
                InfrastructureFailure::internal(M::IMPORT_STAGE, "Imported field path has no name")
            })?;
        if definition_name != field.name {
            return Err(InfrastructureFailure::internal(M::IMPORT_STAGE, format!(
                "Imported folded aggregate field '{}' does not match canonical field '{definition_name}'",
                field.name
            ))
            .into());
        }
        let value = import_folded_occurrence(
            materialiser,
            &field.value,
            definition.type_id,
            const_values,
            string_table,
            span,
            ImportedRootMetadata::default(),
            allocations,
        )?;
        projected.push(ConstValueField {
            name: definition.name,
            value,
        });
    }
    Ok(projected)
}
