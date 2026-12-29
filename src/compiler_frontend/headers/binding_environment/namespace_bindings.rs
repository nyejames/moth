//! Namespace binding registration and namespace record construction.
//!
//! WHAT: resolves bare dependency clauses into namespace records, validates public export boundaries for namespace
//! bindings, and builds field-access-only records from source files, public export surfaces, and
//! external packages.
//! WHY: namespace dependencies are structurally different from direct selections: they expose a record
//! surface rather than individual symbols, so their registration and record building is separate.
//! External package records are recursive so multi-component symbol paths such as `io.input.new`
//! are represented in header/binding visibility.
//! MUST NOT: register direct selections or perform AST semantic validation.

use super::public_export_resolution::{
    effective_module_boundary_path, is_selected_child_surface, matches_facade_route,
    visible_child_prefix,
};
use super::target_resolution::ResolvedNamespaceRoute;
use super::target_resolution::{NamespaceTargetResolutionInput, resolve_namespace_target};
use super::{
    BindingEnvironmentBuilder, BindingEnvironmentError, FileVisibility, NamespaceRecord,
    NamespaceRecordSource, NamespaceTypeMember, NamespaceValueMember, ResolvedNamespaceTarget,
    SourceDeclarationTarget, VisibleNameBinding, VisibleNameRegistry,
};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::ImportPublicSurfaceType;
use crate::compiler_frontend::compiler_messages::diagnostics::families::imports;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::external_packages::{ExternalSymbolId, ExternalSymbolPath};
use crate::compiler_frontend::headers::binding_environment::diagnostics;
use crate::compiler_frontend::headers::module_symbols::{
    GenericDeclarationKind, ModuleSymbols, PublicExportEntry, PublicExportTarget,
};
use crate::compiler_frontend::headers::parse_file_headers::RetainedDependencyClause;
use crate::compiler_frontend::headers::types::DependencyBindingSyntax;
use crate::compiler_frontend::public_interface::PublicDeclarationSemantics;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::source_packages::match_package_prefix;
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, ensure_bindable_name, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use moth_lexical::identifier::is_identifier;
use rustc_hash::{FxHashMap, FxHashSet};

/// Result for namespace binding registration and record construction.
///
/// The connected helper family preserves plain diagnosed values and typed
/// infrastructure failures in `BindingEnvironmentError`.
type NamespaceBindingResult<T> = Result<T, BindingEnvironmentError>;

/// Inputs for one provider-backed public namespace member.
///
/// WHAT: carries the facade export name, provider selection identity, and destination namespace
/// maps through one provider-interface join.
/// WHY: declaration-backed and binding-backed provider members share the same namespace owner;
/// a named input keeps that ownership explicit without a boolean or positional argument list.
struct ProviderNamespaceMemberInput<'a> {
    projection_prefix: PathId,
    export_name: StringId,
    selection: crate::compiler_frontend::symbols::identity::DependencySelectionId,
    source_name: StringId,
    diagnostic_path: &'a PathId,
    value_members: &'a mut FxHashMap<StringId, NamespaceValueMember>,
    type_members: &'a mut FxHashMap<StringId, NamespaceTypeMember>,
    span: Option<SourceSpan>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SymbolKind {
    Value,
    Type,
}

/// Helper that walks an `ExternalSymbolPath` and inserts symbols into a `NamespaceRecord`
/// tree, creating child namespace records for intermediate components.
///
/// WHAT: turns a flat list of package surface paths into a nested namespace record tree.
/// WHY: the registry stores symbols by full path, but namespace records are trees keyed by
/// component name. A dedicated inserter keeps the descent, child creation, and duplicate
/// detection in one place.
struct ExternalNamespaceRecordInserter<'a> {
    string_table: &'a mut StringTable,
    path_fork: &'a mut PathInternerFork,
    span: Option<SourceSpan>,
}

impl<'a> ExternalNamespaceRecordInserter<'a> {
    fn insert(
        &mut self,
        record: &mut NamespaceRecord,
        symbol_path: &ExternalSymbolPath,
        symbol_id: ExternalSymbolId,
        surface_path: &PathId,
    ) -> NamespaceBindingResult<()> {
        self.insert_at(record, symbol_path.components(), 0, symbol_id, surface_path)
    }

    fn insert_at(
        &mut self,
        record: &mut NamespaceRecord,
        components: &[String],
        index: usize,
        symbol_id: ExternalSymbolId,
        surface_path: &PathId,
    ) -> NamespaceBindingResult<()> {
        let component = &components[index];
        let name_id = self.string_table.intern(component);
        let child_surface_path = self
            .path_fork
            .try_intern_child(*surface_path, name_id)
            .ok_or_else(token_lexical::logical_path_capacity)?;
        let is_leaf = index == components.len() - 1;

        if is_leaf {
            // A namespace slot is exclusive: a leaf cannot share its name with
            // either a child namespace or the other leaf kind at this level.
            if record.child_namespaces.contains_key(&name_id)
                || record.value_members.contains_key(&name_id)
                || record.type_members.contains_key(&name_id)
            {
                return Err(imports::duplicate_import_surface_member(
                    child_surface_path,
                    name_id,
                    self.span,
                )
                .into());
            }

            match symbol_id {
                ExternalSymbolId::Function(function_id) => {
                    record.value_members.insert(
                        name_id,
                        NamespaceValueMember::ExternalSymbol(ExternalSymbolId::Function(
                            function_id,
                        )),
                    );
                }
                ExternalSymbolId::Constant(constant_id) => {
                    record.value_members.insert(
                        name_id,
                        NamespaceValueMember::ExternalSymbol(ExternalSymbolId::Constant(
                            constant_id,
                        )),
                    );
                }
                ExternalSymbolId::Type(type_id) => {
                    record.type_members.insert(
                        name_id,
                        NamespaceTypeMember::ExternalSymbol(ExternalSymbolId::Type(type_id)),
                    );
                }
            }
            return Ok(());
        }

        // Intermediate components become child namespaces. They cannot share a name with
        // a value or type member at the same level.
        if record.value_members.contains_key(&name_id) || record.type_members.contains_key(&name_id)
        {
            return Err(imports::duplicate_import_surface_member(
                child_surface_path,
                name_id,
                self.span,
            )
            .into());
        }

        let child_source = record.record_source.clone();
        let child_record = record
            .child_namespaces
            .entry(name_id)
            .or_insert_with(|| NamespaceRecord::empty(child_source));

        self.insert_at(
            child_record,
            components,
            index + 1,
            symbol_id,
            &child_surface_path,
        )
    }
}

impl<'a> BindingEnvironmentBuilder<'a> {
    /// Build and register a namespace binding record.
    pub(super) fn register_namespace_binding(
        &mut self,
        file_visibility: &mut FileVisibility,
        registry: &mut VisibleNameRegistry,
        clause: &RetainedDependencyClause,
        source_file: &PathId,
        namespace_target: ResolvedNamespaceTarget,
    ) -> NamespaceBindingResult<()> {
        let local_name = self.derive_namespace_name(clause)?;
        let namespace_span = match &clause.binding {
            DependencyBindingSyntax::Namespace { alias: Some(alias) } => Some(alias.span),
            DependencyBindingSyntax::Namespace { alias: None } => Some(clause.dependency.span),
            DependencyBindingSyntax::DirectSelections { .. } => None,
        };
        let record = match &namespace_target {
            ResolvedNamespaceTarget::SourceFile {
                path: file_path,
                route,
            } => {
                self.validate_namespace_source_boundary(file_path, clause, source_file)?;
                if self.source_files_share_dependency_boundary(source_file, file_path) {
                    self.build_source_namespace_record(file_path, namespace_span)?
                } else {
                    let exported_entries =
                        Self::public_export_entries_for_source_file(self.module_symbols, file_path);
                    self.build_public_export_namespace_record(
                        file_path,
                        exported_entries,
                        *route,
                        clause.dependency.path,
                        namespace_span,
                    )?
                }
            }
            ResolvedNamespaceTarget::ExternalPackage { package_path } => {
                let mut record =
                    self.build_external_namespace_record(*package_path, namespace_span)?;
                record.authored_clause_path = Some(*package_path);
                record
            }
        };

        registry.register(
            local_name,
            VisibleNameBinding::NamespaceRecord {
                record_source: record.record_source.clone(),
            },
            namespace_span,
            self.string_table,
        )?;

        file_visibility
            .visible_namespace_records
            .insert(local_name, record);

        Ok(())
    }

    /// Intern the authored `@path` from a provider-backed namespace clause.
    pub(super) fn intern_authored_clause_path(&mut self, path: PathId) -> StringId {
        let mut scratch = Vec::new();
        let rendered = self
            .path_fork
            .render_portable(path, self.string_table, &mut scratch);
        if rendered.starts_with('@') {
            self.string_table.intern(&rendered)
        } else {
            self.string_table.intern(&format!("@{rendered}"))
        }
    }

    /// Public export entries for a concrete root source file, if this source is a root.
    fn public_export_entries_for_source_file<'symbols>(
        symbols: &'symbols ModuleSymbols,
        source_file: &PathId,
    ) -> Option<&'symbols FxHashSet<PublicExportEntry>> {
        for (package_prefix, root_file) in &symbols.source_package_root_files {
            if root_file == source_file {
                return symbols.source_package_public_exports.get(package_prefix);
            }
        }

        symbols.module_root_public_exports.get(source_file)
    }

    /// Resolve public namespaces before ordinary source namespaces, using the same module-root
    /// relative path for both. External package keys still use the authored path.
    pub(super) fn resolve_namespace_binding_target(
        &mut self,
        clause: &RetainedDependencyClause,
        source_file: &PathId,
    ) -> NamespaceBindingResult<Option<ResolvedNamespaceTarget>> {
        let mut components = Vec::new();
        let components = self
            .path_fork
            .resolve_components(clause.dependency.path, &mut components);
        if components.is_empty() {
            return Ok(None);
        }

        if let Some(target) = self.resolve_source_package_public_export(components, source_file) {
            return Ok(Some(target));
        }

        let effective_path = effective_module_boundary_path(
            source_file,
            &clause.dependency.path,
            &self.module_symbols.file_module_membership,
            &self.module_symbols.module_root_boundaries,
            self.path_fork,
        )?;
        if let Some(target) = self.resolve_module_root_public_export(
            clause.dependency.path,
            effective_path,
            clause.dependency.span,
        )? {
            return Ok(Some(target));
        }

        Ok(resolve_namespace_target(NamespaceTargetResolutionInput {
            dependency_path: &clause.dependency.path,
            source_lookup_path: &effective_path,
            module_file_paths: &self.module_symbols.module_file_paths,
            external_package_registry: self.external_package_registry,
            string_table: self.string_table,
            path_fork: self.path_fork,
        }))
    }

    fn resolve_source_package_public_export(
        &mut self,
        components: &[StringId],
        source_file: &PathId,
    ) -> Option<ResolvedNamespaceTarget> {
        // A namespace binding names the whole package, so the path must be exactly its prefix.
        let (package_prefix, prefix_len) = match_package_prefix(
            self.module_symbols.source_package_public_exports.keys(),
            components,
            self.string_table,
        )?;
        if prefix_len != components.len() {
            return None;
        }

        let consumer_package = self.module_symbols.file_package_membership.get(source_file);
        if consumer_package == Some(package_prefix) {
            return None;
        }

        let root_file = self
            .module_symbols
            .source_package_root_files
            .get(package_prefix)?;

        self.module_symbols
            .module_file_paths
            .contains(root_file)
            .then_some(ResolvedNamespaceTarget::SourceFile {
                path: *root_file,
                route: None,
            })
    }

    fn resolve_module_root_public_export(
        &self,
        dependency_path: PathId,
        effective_path: PathId,
        span: SourceSpan,
    ) -> NamespaceBindingResult<Option<ResolvedNamespaceTarget>> {
        let boundaries = &self.module_symbols.module_root_boundaries;
        let Some(child) =
            visible_child_prefix(boundaries, self.path_fork, dependency_path, effective_path)
        else {
            return Ok(None);
        };
        let missing_target =
            || diagnostics::missing_dependency_target(&dependency_path, Some(span));
        let boundary = boundaries
            .iter()
            .find(|boundary| {
                is_selected_child_surface(boundary, child)
                    && self
                        .module_symbols
                        .module_file_paths
                        .contains(&boundary.root_file)
            })
            .ok_or_else(missing_target)?;

        let route = if effective_path == child {
            None
        } else {
            let route = self
                .module_symbols
                .module_root_public_exports
                .get(&boundary.root_file)
                .into_iter()
                .flatten()
                .filter_map(|entry| entry.route)
                .find(|&route| {
                    matches_facade_route(self.path_fork, child, effective_path, Some(route))
                })
                .ok_or_else(|| {
                    diagnostics::cross_module_dependency_not_exported(&dependency_path, Some(span))
                })?;
            Some(ResolvedNamespaceRoute {
                route,
                provider: effective_path,
            })
        };
        Ok(Some(ResolvedNamespaceTarget::SourceFile {
            path: boundary.root_file,
            route,
        }))
    }

    /// Enforce public export privacy for concrete source-file namespace bindings.
    fn validate_namespace_source_boundary(
        &mut self,
        target_file: &PathId,
        clause: &RetainedDependencyClause,
        source_file: &PathId,
    ) -> NamespaceBindingResult<()> {
        // A namespace names the whole target surface, so a root file may expose its surface only
        // to itself. Sibling roots and ordinary helpers must not bind it.
        if let Some(diagnostic) = diagnostics::cross_file_root_local_declaration(
            self.module_symbols,
            source_file,
            target_file,
            &clause.dependency.path,
            Some(clause.dependency.span),
        ) {
            return Err(diagnostic.into());
        }

        if let Some(target_package) = self
            .module_symbols
            .file_package_membership
            .get(target_file)
            .cloned()
        {
            let consumer_package = self.module_symbols.file_package_membership.get(source_file);
            if consumer_package.map(String::as_str) != Some(target_package.as_str()) {
                if self
                    .module_symbols
                    .source_package_root_files
                    .get(&target_package)
                    .is_some_and(|root_file| target_file == root_file)
                {
                    return Ok(());
                }

                let public_surface_name_id = self.string_table.intern(&target_package);
                return Err(diagnostics::not_exported_by_public_surface(
                    &clause.dependency.path,
                    public_surface_name_id,
                    ImportPublicSurfaceType::SourcePackage,
                    Some(clause.dependency.span),
                )
                .into());
            }
        }

        let consumer_root = self.module_symbols.file_module_membership.get(source_file);
        let target_root = self.module_symbols.file_module_membership.get(target_file);

        let (Some(consumer_root), Some(target_root)) = (consumer_root, target_root) else {
            return Ok(());
        };

        if consumer_root == target_root {
            return Ok(());
        }

        if self
            .module_root_public_surface_file(target_root)
            .is_some_and(|root_file| target_file == &root_file)
        {
            return Ok(());
        }

        if self
            .module_symbols
            .module_root_public_exports
            .contains_key(target_file)
        {
            return Err(diagnostics::cross_module_dependency_not_exported(
                &clause.dependency.path,
                Some(clause.dependency.span),
            )
            .into());
        }

        Err(diagnostics::missing_module_root_public_surface(
            &clause.dependency.path,
            Some(clause.dependency.span),
        )
        .into())
    }

    fn module_root_public_surface_file(&self, module_root: &PathId) -> Option<PathId> {
        self.module_symbols
            .module_root_boundaries
            .iter()
            .find(|boundary| boundary.module_root == *module_root)
            .map(|boundary| boundary.root_file)
    }

    /// Derive the local namespace name from a dependency clause, validating the default name.
    pub(super) fn derive_namespace_name(
        &mut self,
        clause: &RetainedDependencyClause,
    ) -> NamespaceBindingResult<StringId> {
        let namespace_span = match &clause.binding {
            DependencyBindingSyntax::Namespace { alias: Some(alias) } => Some(alias.span),
            DependencyBindingSyntax::Namespace { alias: None } => Some(clause.dependency.span),
            DependencyBindingSyntax::DirectSelections { .. } => None,
        };
        let Some(local_name) =
            clause.effective_namespace_local_name(self.string_table, &*self.path_fork)
        else {
            return Err(imports::invalid_namespace_default_name(
                clause.dependency.path,
                namespace_span,
            )
            .into());
        };

        if !is_identifier(self.string_table.resolve(local_name)) {
            return Err(imports::invalid_namespace_default_name(
                clause.dependency.path,
                namespace_span,
            )
            .into());
        }

        ensure_bindable_name(local_name, namespace_span, self.string_table)?;
        validate_identifier_naming(
            local_name,
            namespace_span,
            IdentifierNamingKind::ValueLike,
            self.string_table,
        )?;

        Ok(local_name)
    }

    /// Build a namespace record from a source file's visible declarations.
    fn build_source_namespace_record(
        &self,
        file_path: &PathId,
        span: Option<SourceSpan>,
    ) -> NamespaceBindingResult<NamespaceRecord> {
        let mut value_members = FxHashMap::default();
        let mut type_members = FxHashMap::default();

        let symbol_paths = self
            .module_symbols
            .declared_paths_by_file
            .get(file_path)
            .cloned()
            .unwrap_or_default();

        for symbol_path in symbol_paths {
            // Skip compiler-owned synthetic declarations (e.g. compiler-owned entry).
            if !self
                .module_symbols
                .dependency_bindable_source_symbol_paths
                .contains(&symbol_path)
            {
                continue;
            }

            // Receiver methods are not callable as namespace-record value fields.
            // They remain visible only through the receiver catalog.
            if self
                .module_symbols
                .receiver_method_paths
                .contains(&symbol_path)
                || self.module_symbols.trait_paths.contains(&symbol_path)
            {
                continue;
            }

            let Some(name) = self.path_fork.component(symbol_path) else {
                continue;
            };
            let kind = self.classify_symbol_kind(&symbol_path);
            match kind {
                SymbolKind::Type => {
                    type_members.insert(
                        name,
                        NamespaceTypeMember::SourceDeclaration(SourceDeclarationTarget::Local(
                            symbol_path,
                        )),
                    );
                }
                SymbolKind::Value => {
                    value_members.insert(
                        name,
                        NamespaceValueMember::SourceDeclaration(SourceDeclarationTarget::Local(
                            symbol_path,
                        )),
                    );
                }
            }
        }

        self.check_duplicate_namespace_members(file_path, &value_members, &type_members, span)?;

        Ok(NamespaceRecord {
            value_members,
            type_members,
            child_namespaces: FxHashMap::default(),
            record_source: NamespaceRecordSource::SourceFile(*file_path),
            authored_clause_path: None,
        })
    }

    /// Build a namespace record from a root file's explicit public export entries.
    ///
    /// WHAT: namespace dependencies of a root file expose the same public API as direct selections,
    /// including clause-only roots and direct-selection re-export aliases. Methods never become
    /// namespace members; provider methods still need their projected executable contracts.
    fn build_public_export_namespace_record(
        &mut self,
        root_file: &PathId,
        exported_entries: Option<&FxHashSet<PublicExportEntry>>,
        route: Option<ResolvedNamespaceRoute>,
        dependency_path: PathId,
        span: Option<SourceSpan>,
    ) -> NamespaceBindingResult<NamespaceRecord> {
        let mut value_members = FxHashMap::default();
        let mut type_members = FxHashMap::default();

        for entry in exported_entries.into_iter().flatten() {
            // Each public route exposes a separate shallow namespace.
            if entry.route != route.map(|resolved| resolved.route) {
                continue;
            }
            match &entry.target {
                PublicExportTarget::SourceDeclaration { path: symbol_path } => {
                    if self
                        .module_symbols
                        .receiver_method_paths
                        .contains(symbol_path)
                        || self.module_symbols.trait_paths.contains(symbol_path)
                    {
                        continue;
                    }

                    match self.classify_symbol_kind(symbol_path) {
                        SymbolKind::Type => {
                            type_members.insert(
                                entry.export_name,
                                NamespaceTypeMember::SourceDeclaration(
                                    SourceDeclarationTarget::Local(*symbol_path),
                                ),
                            );
                        }
                        SymbolKind::Value => {
                            value_members.insert(
                                entry.export_name,
                                NamespaceValueMember::SourceDeclaration(
                                    SourceDeclarationTarget::Local(*symbol_path),
                                ),
                            );
                        }
                    }
                }

                PublicExportTarget::ProviderSelection {
                    selection,
                    source_name,
                    diagnostic_path,
                } => {
                    self.insert_provider_public_namespace_member(ProviderNamespaceMemberInput {
                        projection_prefix: route.map_or(*root_file, |resolved| resolved.provider),
                        export_name: entry.export_name,
                        selection: *selection,
                        source_name: *source_name,
                        diagnostic_path,
                        value_members: &mut value_members,
                        type_members: &mut type_members,
                        span,
                    })?;
                }

                PublicExportTarget::External(symbol_id) => match symbol_id {
                    ExternalSymbolId::Function(_) | ExternalSymbolId::Constant(_) => {
                        value_members.insert(
                            entry.export_name,
                            NamespaceValueMember::ExternalSymbol(*symbol_id),
                        );
                    }
                    ExternalSymbolId::Type(_) => {
                        type_members.insert(
                            entry.export_name,
                            NamespaceTypeMember::ExternalSymbol(*symbol_id),
                        );
                    }
                },
            }
        }

        self.check_duplicate_namespace_members(root_file, &value_members, &type_members, span)?;

        Ok(NamespaceRecord {
            value_members,
            type_members,
            child_namespaces: FxHashMap::default(),
            // Like provider-backed namespaces, the dependency path distinguishes routes
            // published by the same facade.
            record_source: NamespaceRecordSource::SourceFile(dependency_path),
            authored_clause_path: None,
        })
    }

    /// Resolve one provider-backed public export into the namespace record owned by its facade.
    ///
    /// WHAT: joins the retained provider shell and selected provider name, then stores the
    ///       resulting origin or external symbol under the facade's public export name.
    /// WHY: a provider selection's diagnostic path is not a source declaration path. Namespace
    ///      consumers must use the same completed provider interface as direct selections.
    fn insert_provider_public_namespace_member(
        &mut self,
        input: ProviderNamespaceMemberInput<'_>,
    ) -> NamespaceBindingResult<()> {
        let ProviderNamespaceMemberInput {
            projection_prefix,
            export_name,
            selection,
            source_name,
            diagnostic_path,
            value_members,
            type_members,
            span,
        } = input;
        let resolved_clause = self
            .source_provider_dependencies
            .resolve_clause(selection.shell)
            .ok_or_else(|| {
                crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(CompilerStage::HeaderParsing,
                    format!(
                        "public provider selection {:?} has no resolved provider for namespace path {:?}",
                        selection, diagnostic_path
                    ),
                )
            })?;
        let provider_id = resolved_clause.provider;
        let provider_route = resolved_clause.route;
        self.register_provider_semantics_once(provider_id, span)?;
        let view = self
            .source_provider_dependencies
            .binding_view(provider_id)?;
        // `source_name` is the selected provider identity. The facade export name is only the
        // consumer-facing map key and must never take precedence when both names exist on the
        // provider interface; otherwise an alias can silently bind an unrelated member.
        let provider_name = self.string_table.resolve(source_name);
        if view
            .exported_origin(provider_route, provider_name)
            .is_none()
            && view.binding_export(provider_route, provider_name).is_none()
        {
            return Err(
                crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(CompilerStage::HeaderParsing,
                    format!(
                        "public provider selection {:?} has no exported provider member '{}' for diagnostic path {:?}",
                        selection, provider_name, diagnostic_path
                    ),
                )
                .into(),
            );
        }

        if let Some(origin) = view.exported_origin(provider_route, provider_name).cloned() {
            let declaration = view.declaration(&origin).ok_or_else(|| {
                crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(CompilerStage::HeaderParsing, format!(
                    "provider interface {:?} has no declaration record for exported origin {:?}",
                    provider_id, origin
                ))
            })?;
            let local_path = self
                .path_fork
                .try_intern_child(projection_prefix, export_name)
                .ok_or_else(token_lexical::logical_path_capacity)?;
            let target = SourceDeclarationTarget::Imported {
                origin: origin.clone(),
                local_path,
            };

            match &declaration.semantics {
                PublicDeclarationSemantics::Custom(custom) => {
                    type_members
                        .insert(export_name, NamespaceTypeMember::SourceDeclaration(target));
                    self.register_imported_receiver_methods(
                        &local_path,
                        &custom.receiver_methods,
                        provider_id,
                        span,
                    )?;
                }
                PublicDeclarationSemantics::TransparentAlias(_) => {
                    type_members
                        .insert(export_name, NamespaceTypeMember::SourceDeclaration(target));
                }
                PublicDeclarationSemantics::Trait(_) => return Ok(()),
                PublicDeclarationSemantics::Function(_) => {
                    value_members
                        .insert(export_name, NamespaceValueMember::SourceDeclaration(target));
                    if let crate::compiler_frontend::semantic_identity::OriginDeclarationId::Function(
                        function_origin,
                    ) = &origin
                        && view.concrete_call_summary(function_origin).is_some()
                    {
                        self.environment.imported_functions_by_local_path.insert(
                            local_path,
                            super::ImportedFunctionContract {
                                target: super::SourceFunctionTarget::Imported {
                                    origin: function_origin.clone(),
                                    local_path,
                                },
                            },
                        );
                    }
                }
                PublicDeclarationSemantics::Constant(_) => {
                    value_members
                        .insert(export_name, NamespaceValueMember::SourceDeclaration(target));
                }
            }

            self.environment
                .imported_declarations_by_local_path
                .insert(local_path, origin);
            if let Some(span) = span {
                self.environment
                    .imported_declaration_spans_by_local_path
                    .entry(local_path)
                    .or_insert(span);
            }
            return Ok(());
        }

        if let Some(binding) = view.binding_export(provider_route, provider_name) {
            let symbol_id = self
                .external_package_registry
                .resolve_canonical_symbol(&binding.target)
                .ok_or_else(|| {
                    crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(CompilerStage::HeaderParsing,
                        format!(
                            "public provider selection {:?} has an unresolvable binding target for '{}'",
                            selection, provider_name
                        ),
                    )
                })?;
            match symbol_id {
                ExternalSymbolId::Function(_) | ExternalSymbolId::Constant(_) => {
                    value_members
                        .insert(export_name, NamespaceValueMember::ExternalSymbol(symbol_id));
                }
                ExternalSymbolId::Type(_) => {
                    type_members
                        .insert(export_name, NamespaceTypeMember::ExternalSymbol(symbol_id));
                }
            }
            return Ok(());
        }

        crate::compiler_bug!(
            CompilerStage::HeaderParsing,
            "public provider selection {:?} has no exported provider member '{}' for diagnostic path {:?}",
            selection,
            provider_name,
            diagnostic_path
        )
    }

    /// Build a namespace record from an external package's symbols.
    ///
    /// WHAT: turns the package's path-to-ID surface maps into a recursive namespace record.
    ///   One-component paths become direct value/type members; multi-component paths create
    ///   child namespace records down to the leaf.
    /// WHY: external packages are the first surface that needs nested namespace visibility
    ///   (`io.input.new`). Keeping the tree in the binding environment lets later phases walk
    ///   dotted paths without rebuilding the surface.
    /// BOUNDARY: source and public export namespace records remain shallow; this recursive build is
    ///   only for external package surfaces.
    pub(super) fn build_external_namespace_record(
        &mut self,
        package_path: StringId,
        span: Option<SourceSpan>,
    ) -> NamespaceBindingResult<NamespaceRecord> {
        let mut record =
            NamespaceRecord::empty(NamespaceRecordSource::ExternalPackage(package_path));

        let package_path_str = self.string_table.resolve(package_path).to_owned();
        let Some(package) = self
            .external_package_registry
            .get_package(&package_path_str)
        else {
            return Ok(record);
        };
        let surface_path = self
            .path_fork
            .try_intern_child(PathId::ROOT, package_path)
            .ok_or_else(token_lexical::logical_path_capacity)?;
        let mut inserter = ExternalNamespaceRecordInserter {
            string_table: self.string_table,
            path_fork: self.path_fork,
            span,
        };

        for (path, function_id) in package.function_symbol_ids() {
            inserter.insert(
                &mut record,
                path,
                ExternalSymbolId::Function(*function_id),
                &surface_path,
            )?;
        }

        for (path, type_id) in package.type_symbol_ids() {
            inserter.insert(
                &mut record,
                path,
                ExternalSymbolId::Type(*type_id),
                &surface_path,
            )?;
        }

        for (path, constant_id) in package.constant_symbol_ids() {
            inserter.insert(
                &mut record,
                path,
                ExternalSymbolId::Constant(*constant_id),
                &surface_path,
            )?;
        }

        Ok(record)
    }

    /// Classify a symbol path as a type or value member for namespace records.
    fn classify_symbol_kind(&self, symbol_path: &PathId) -> SymbolKind {
        if self.module_symbols.type_alias_paths.contains(symbol_path) {
            return SymbolKind::Type;
        }
        if self.module_symbols.nominal_type_paths.contains(symbol_path) {
            return SymbolKind::Type;
        }
        if let Some(kind) = self
            .module_symbols
            .generic_declarations_by_path
            .get(symbol_path)
        {
            match kind {
                GenericDeclarationKind::Custom => {
                    return SymbolKind::Type;
                }
                GenericDeclarationKind::Function => return SymbolKind::Value,
            }
        }
        // Non-generic functions and constants are value members.
        SymbolKind::Value
    }

    /// Check for same-spelling value/type collisions within one namespace surface.
    ///
    /// WHAT: source and public export namespace records are shallow, so this only needs to detect
    /// a value member and a type member with the same name. External package records use
    /// `ExternalNamespaceRecordInserter`, which already rejects namespace/value/type slot
    /// collisions while building the tree.
    fn check_duplicate_namespace_members(
        &self,
        surface_path: &PathId,
        value_members: &FxHashMap<StringId, NamespaceValueMember>,
        type_members: &FxHashMap<StringId, NamespaceTypeMember>,
        span: Option<SourceSpan>,
    ) -> NamespaceBindingResult<()> {
        for name in value_members.keys() {
            if type_members.contains_key(name) {
                return Err(
                    imports::duplicate_import_surface_member(*surface_path, *name, span).into(),
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests/namespace_bindings_tests.rs"]
mod tests;
