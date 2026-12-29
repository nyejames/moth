//! Facade method selection and source nameability validation.
//!
//! Nameability follows only public paths. Interface projection separately retains the complete
//! representation, including types reachable only through private fields.

mod templates;

use super::builder::AstModuleEnvironmentBuilder;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, InvalidReceiverDeclarationReason, PublicGenericOwnerKind,
};

use crate::compiler_frontend::ast::const_values::store::{ConstValueId, ConstValuePayload};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::receiver_methods::{
    AuthoredReceiverAccess, AuthoredReceiverSelection, ReceiverMethodCatalog,
};
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api;
use crate::compiler_frontend::datatypes::ReceiverKey;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::ids::{NominalTypeId, TypeId};
use crate::compiler_frontend::headers::binding_environment::SourceDeclarationTarget;
use crate::compiler_frontend::headers::module_symbols::PublicExportTarget;
use crate::compiler_frontend::headers::parse_file_headers::{Header, HeaderKind};
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::semantic_identity::{OriginDeclarationId, OriginTypeCategory};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::traits::definitions::TraitVisibility;
use crate::compiler_frontend::traits::environment::TraitEnvironment;

use rustc_hash::{FxHashMap, FxHashSet};

pub(super) type CompletedReceiverSelections = FxHashMap<PathId, FxHashMap<PathId, SourceSpan>>;

pub(super) struct PublicTypeLeak<'a> {
    pub(super) type_id: TypeId,
    pub(super) span: Option<SourceSpan>,
    span_owner: Option<&'a FrozenIdentityHandle>,
}

impl PublicTypeLeak<'_> {
    fn local(type_id: TypeId, span: Option<SourceSpan>) -> Self {
        Self {
            type_id,
            span,
            span_owner: None,
        }
    }

    fn into_diagnostic(self, exported_name: StringId) -> DiagnosticDraft {
        let mut diagnostic = generics_traits_api::private_type_in_exported_api(
            exported_name,
            self.type_id,
            self.span,
        );
        if let Some(owner) = self.span_owner {
            diagnostic.attach_frozen_identity_handle_if_missing(owner.clone());
        }
        diagnostic
    }
}

struct PublicSurfaceWalk<'a> {
    root_file: &'a PathId,
    visited_types: FxHashSet<TypeId>,
    visited_template_values: FxHashSet<ConstValueId>,
}

impl<'a> PublicSurfaceWalk<'a> {
    fn new(root_file: &'a PathId) -> Self {
        Self {
            root_file,
            visited_types: FxHashSet::default(),
            visited_template_values: FxHashSet::default(),
        }
    }
}

impl<'context, 'services> AstModuleEnvironmentBuilder<'context, 'services> {
    /// Bind facade leaves to canonical source nominals before a signature, default or const
    /// body first asks for a method. Contract and field checks still belong to the catalogue pass.
    pub(super) fn prepare_authored_receiver_access(
        &self,
    ) -> Result<AuthoredReceiverAccess, ExpressionParseError> {
        use InvalidReceiverDeclarationReason as Reason;
        let symbols = &self.module_symbols;
        let mut access = AuthoredReceiverAccess::from_symbols(symbols);
        let mut facades = symbols
            .receiver_method_selections_by_source
            .iter()
            .collect::<Vec<_>>();
        facades.sort_unstable_by_key(|(facade, _)| **facade);
        for (&facade, selections) in facades {
            let exports = symbols.module_root_public_exports.get(&facade).or_else(|| {
                let prefix = symbols.file_package_membership.get(&facade)?;
                (symbols.source_package_root_files.get(prefix) == Some(&facade))
                    .then(|| symbols.source_package_public_exports.get(prefix))
                    .flatten()
            });
            // A routed export keeps its local leaf. Ordinary dependency binding already
            // validates that the same leaf cannot name two distinct declarations in the file.
            let published_names = exports
                .into_iter()
                .flatten()
                .map(|entry| (entry.export_name, &entry.target))
                .collect::<FxHashMap<_, _>>();
            for selection in selections {
                let receiver_error = |reason| {
                    generics_traits_api::invalid_receiver_declaration(
                        reason,
                        Some(selection.receiver_span),
                    )
                };
                let receiver = match published_names.get(&selection.receiver) {
                    Some(PublicExportTarget::SourceDeclaration { path }) => *path,
                    Some(PublicExportTarget::ProviderSelection { .. }) => {
                        let visibility = self.binding_environment.visibility_for(&facade)?;
                        let reason = match visibility.visible_source_names.get(&selection.receiver)
                        {
                            Some(SourceDeclarationTarget::Imported {
                                origin: OriginDeclarationId::Type(origin),
                                ..
                            }) if origin.category() == OriginTypeCategory::Custom => {
                                Reason::MethodSelectionForeignNominal
                            }
                            _ => Reason::MethodSelectionRequiresPublishedNominal,
                        };
                        return Err(receiver_error(reason).into());
                    }
                    Some(PublicExportTarget::External(_)) | None => {
                        let reason = Reason::MethodSelectionRequiresPublishedNominal;
                        return Err(receiver_error(reason).into());
                    }
                };
                if !symbols.nominal_type_paths.contains(&receiver) {
                    return Err(
                        receiver_error(Reason::MethodSelectionRequiresPublishedNominal)
                            .with_label(
                                symbols
                                    .declaration_spans_by_symbol_path
                                    .get(&receiver)
                                    .copied(),
                                None,
                            )
                            .into(),
                    );
                }
                let source = symbols.canonical_source_by_symbol_path[&receiver];
                if !access.sources_share_owner(facade, source) {
                    return Err(receiver_error(Reason::MethodSelectionForeignNominal).into());
                }
                let sites = access
                    .selections
                    .entry((receiver, selection.method))
                    .or_default();
                if let Some(previous) = sites.iter().find(|row| row.facade == facade) {
                    return Err(generics_traits_api::invalid_receiver_declaration(
                        Reason::DuplicateMethodSelection,
                        Some(selection.method_span),
                    )
                    .with_label(Some(previous.span), None)
                    .into());
                }
                sites.push(AuthoredReceiverSelection {
                    facade,
                    span: selection.method_span,
                });
            }
        }
        Ok(access)
    }

    /// Complete every prepared facade (including reached roots) without publishing reached roots.
    pub(super) fn complete_public_receiver_selections(
        &self,
        catalog: &ReceiverMethodCatalog,
    ) -> Result<CompletedReceiverSelections, ExpressionParseError> {
        use InvalidReceiverDeclarationReason as Reason;
        let mut completed = CompletedReceiverSelections::default();
        let mut unknown = None;
        for (&(receiver, name), sites) in &catalog.authored_access.selections {
            if let Some(method) = catalog.value_carried(&ReceiverKey::Custom(receiver), name) {
                for site in sites {
                    completed
                        .entry(site.facade)
                        .or_default()
                        .insert(method.function_path, site.span);
                }
            } else {
                for site in sites {
                    if unknown.is_none_or(|(first_span, _, _)| site.span < first_span) {
                        unknown = Some((site.span, receiver, name));
                    }
                }
            }
        }
        if let Some((span, receiver, name)) = unknown {
            let type_id = self.nominal_type_ids_by_path[&receiver];
            let field = self
                .type_environment
                .all_custom_fields(type_id)
                .find(|field| self.path_fork.component(field.name) == Some(name));
            let reason = if field.is_some() {
                Reason::MethodSelectionIsField
            } else {
                Reason::MethodSelectionUnknownMethod
            };
            return Err(
                generics_traits_api::invalid_receiver_declaration(reason, Some(span))
                    .with_label(
                        field.and_then(|field| field.span).or_else(|| {
                            self.module_symbols
                                .declaration_spans_by_symbol_path
                                .get(&receiver)
                                .copied()
                        }),
                        None,
                    )
                    .into(),
            );
        }

        let empty = FxHashMap::default();
        for &(normal, support) in &self.module_symbols.receiver_selection_facade_pairs {
            self.validate_paired_receiver_selections(
                catalog,
                (normal, completed.get(&normal).unwrap_or(&empty)),
                (support, completed.get(&support).unwrap_or(&empty)),
            )?;
        }
        Ok(completed)
    }

    /// Compare paired facades by canonical local receiver and method paths, not published names.
    fn validate_paired_receiver_selections(
        &self,
        catalog: &ReceiverMethodCatalog,
        primary: (PathId, &FxHashMap<PathId, SourceSpan>),
        support: (PathId, &FxHashMap<PathId, SourceSpan>),
    ) -> Result<(), ExpressionParseError> {
        let sites = &self.module_symbols.paired_nominal_export_sites;
        for ((_, selected), (other_facade, other_selected)) in
            [(primary, support), (support, primary)]
        {
            let Some(other_sites) = sites.get(&other_facade) else {
                continue;
            };
            let mismatch = selected
                .iter()
                .filter_map(|(path, &span)| {
                    if other_selected.contains_key(path) {
                        return None;
                    }
                    let ReceiverKey::Custom(receiver) = &catalog.by_function_path[path].receiver
                    else {
                        return None;
                    };
                    let other_type_site = *other_sites.get(receiver)?;
                    Some((span, *receiver, other_type_site))
                })
                .min();
            if let Some((span, receiver, other_type_site)) = mismatch {
                let other_method_site = other_selected
                    .iter()
                    .filter_map(|(path, &other_span)| {
                        (catalog.by_function_path[path].receiver == ReceiverKey::Custom(receiver))
                            .then_some(other_span)
                    })
                    .min();
                return Err(generics_traits_api::invalid_receiver_declaration(
                    InvalidReceiverDeclarationReason::PairedFacadeMethodSelectionMismatch,
                    Some(span),
                )
                .with_label(Some(other_method_site.unwrap_or(other_type_site)), None)
                .into());
            }
        }
        Ok(())
    }

    /// Check the resolved signatures, fields, variant payloads, aliases and constants that a
    /// module root exposes, including nested type shapes.
    pub(super) fn validate_public_export_surfaces(
        &self,
        sorted_headers: &[Header],
        trait_environment: &TraitEnvironment,
        selections: &CompletedReceiverSelections,
    ) -> Result<(), ExpressionParseError> {
        for header in sorted_headers {
            if !header.kind.is_authored_public_export_declaration() {
                continue;
            }
            if let Some(resolved) = self
                .resolved_function_signatures_by_path
                .get(&header.declaration_path)
                && resolved.receiver.is_some()
                && let HeaderKind::Function {
                    generic_parameters, ..
                } = &header.kind
            {
                let mut facades = selections
                    .iter()
                    .filter_map(|(&facade, methods)| {
                        methods
                            .contains_key(&header.declaration_path)
                            .then_some(facade)
                    })
                    .collect::<Vec<_>>();
                facades.sort_unstable();
                for facade in facades {
                    let name = self.public_generic_declaration_name(header)?;
                    let parameters = self
                        .generic_parameter_lists_by_path
                        .get(&header.declaration_path);
                    self.validate_public_generic_bounds(
                        header,
                        &facade,
                        PublicGenericOwnerKind::ReceiverMethod,
                        generic_parameters,
                        |id| {
                            let canonical = *parameters?.canonical_by_local.get(&id)?;
                            self.type_environment
                                .generic_parameter_limit(canonical)
                                .copied()
                        },
                        trait_environment,
                    )?;
                    self.validate_public_function_surface(
                        name,
                        &resolved.signature,
                        &facade,
                        header_name_span(header),
                    )?;
                }
                continue;
            }
            let public_roots = self.public_export_roots_for_header(header);
            if public_roots.is_empty() {
                continue;
            }

            let exported_name = self
                .path_fork
                .component(header.declaration_path)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Public export header had no source-path name.",
                    )
                })?;
            for public_root_file in public_roots {
                match &header.kind {
                    HeaderKind::Function { .. } => {
                        let Some(resolved_signature) = self
                            .resolved_function_signatures_by_path
                            .get(&header.declaration_path)
                        else {
                            continue;
                        };
                        self.validate_public_function_surface(
                            exported_name,
                            &resolved_signature.signature,
                            &public_root_file,
                            header_name_span(header),
                        )?;
                    }

                    HeaderKind::Custom { .. } => {
                        let type_id = self
                            .nominal_type_ids_by_path
                            .get(&header.declaration_path)
                            .copied()
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(
                                    CompilerStage::AstConstruction,
                                    "Public Custom Type had no registered nominal identity.",
                                )
                            })?;
                        if let Some(leak) = self.public_field_type_leak(
                            type_id,
                            header_name_span(header),
                            None,
                            &mut PublicSurfaceWalk::new(&public_root_file),
                        ) {
                            return Err(leak.into_diagnostic(exported_name).into());
                        }
                    }

                    HeaderKind::TypeAlias { .. } => {
                        let Some(alias) = self
                            .resolved_type_aliases_by_path
                            .get(&header.declaration_path)
                        else {
                            continue;
                        };

                        self.validate_public_type_id(
                            exported_name,
                            alias.target_type_id,
                            &public_root_file,
                            header_name_span(header),
                        )?;
                    }

                    HeaderKind::Constant { declaration, .. } => {
                        let Some(resolved_declaration) =
                            self.declaration_table.get_by_path(&header.declaration_path)
                        else {
                            continue;
                        };

                        let value = self
                            .context
                            .const_values
                            .value_for_path(&header.declaration_path);
                        if let Some(leak) = self.public_type_leak_at(
                            resolved_declaration.type_id,
                            declaration.span,
                            value,
                            &mut PublicSurfaceWalk::new(&public_root_file),
                        ) {
                            return Err(leak.into_diagnostic(exported_name).into());
                        }
                    }

                    HeaderKind::Trait { .. } => {}

                    HeaderKind::ConstTemplate { .. } | HeaderKind::StartFunction { .. } => {}
                }
            }
        }

        Ok(())
    }

    fn validate_public_function_surface(
        &self,
        exported_name: StringId,
        signature: &FunctionSignature,
        public_root_file: &PathId,
        return_span: Option<SourceSpan>,
    ) -> Result<(), ExpressionParseError> {
        for parameter in &signature.parameters {
            self.validate_public_type_id(
                exported_name,
                parameter.type_id,
                public_root_file,
                parameter.binding_span,
            )?;
        }

        if let Some(returns) = signature.return_contract.ordinary() {
            for type_id in returns.success().iter().copied().chain(returns.error()) {
                self.validate_public_type_id(
                    exported_name,
                    type_id,
                    public_root_file,
                    return_span,
                )?;
            }
        }

        Ok(())
    }

    fn validate_public_type_id(
        &self,
        exported_name: StringId,
        type_id: TypeId,
        public_root_file: &PathId,
        span: Option<SourceSpan>,
    ) -> Result<(), ExpressionParseError> {
        let Some(leak) = self.public_type_leak(type_id, public_root_file, span) else {
            return Ok(());
        };
        Err(leak.into_diagnostic(exported_name).into())
    }

    pub(super) fn public_type_leak(
        &self,
        type_id: TypeId,
        public_root_file: &PathId,
        span: Option<SourceSpan>,
    ) -> Option<PublicTypeLeak<'_>> {
        self.public_type_leak_at(
            type_id,
            span,
            None,
            &mut PublicSurfaceWalk::new(public_root_file),
        )
    }

    fn public_field_type_leak(
        &self,
        type_id: TypeId,
        span: Option<SourceSpan>,
        value: Option<ConstValueId>,
        walk: &mut PublicSurfaceWalk<'_>,
    ) -> Option<PublicTypeLeak<'_>> {
        // Const-literal definitions and folded record payloads share the authored field slots.
        // Check each public field's ordinary type and stored contract before visiting its sibling.
        let value_fields = match self.unvisited_template_payload(value, walk) {
            Some(ConstValuePayload::Record(fields)) => fields.as_slice(),
            _ => &[],
        };
        for (index, field) in self.type_environment.all_custom_fields(type_id).enumerate() {
            // A private edge cannot mark either its type or its value as visited.
            if self.type_environment.is_private_field(field.name) {
                continue;
            }

            let span = field.span.or(span);
            let value = value_fields.get(index).map(|field| field.value);
            let leak = if self.type_environment.nominal_path(field.type_id) == Some(&field.name) {
                // An inline type is accessible through this field, not as a standalone type.
                self.public_field_type_leak(field.type_id, span, value, walk)
            } else {
                self.public_type_leak_at(field.type_id, span, value, walk)
            };
            if leak.is_some() {
                return leak;
            }
        }
        None
    }

    fn public_type_leak_at(
        &self,
        type_id: TypeId,
        span: Option<SourceSpan>,
        value: Option<ConstValueId>,
        walk: &mut PublicSurfaceWalk<'_>,
    ) -> Option<PublicTypeLeak<'_>> {
        increment_ast_counter(AstCounter::PublicSurfaceValidationChecks);
        let public_root_file = walk.root_file;
        if !walk.visited_types.insert(type_id)
            || self.exported_foreign_alias_matches(type_id, public_root_file)
        {
            // The type can be shared by ordinary values and distinct stored wrappers.
            return self.public_value_template_leak(value, walk);
        }

        let mut check_child = |child| self.public_type_leak_at(child, span, None, walk);
        let leak = match self.type_environment.get(type_id) {
            Some(TypeDefinition::Builtin(..))
            | Some(TypeDefinition::External(..))
            | Some(TypeDefinition::GenericParameter(..)) => None,

            Some(TypeDefinition::Custom(definition)) => {
                if self.type_environment.is_const_site_type(type_id) {
                    return self.public_field_type_leak(type_id, span, value, walk);
                }
                // The named declaration's fields are checked at its own public root.
                (!self.source_path_is_public_from_root_file(&definition.path, public_root_file))
                    .then_some(PublicTypeLeak::local(type_id, span))
            }

            Some(TypeDefinition::Constructed(definition)) => {
                definition.arguments.iter().copied().find_map(check_child)
            }

            Some(TypeDefinition::Function(definition)) => definition
                .parameters
                .iter()
                .find_map(|parameter| check_child(parameter.type_id))
                .or_else(|| {
                    let returns = definition.return_contract.ordinary()?;
                    returns
                        .success()
                        .iter()
                        .copied()
                        .chain(returns.error())
                        .find_map(check_child)
                }),

            Some(TypeDefinition::GenericInstance(definition)) => {
                if !self.nominal_id_is_public(definition.base, public_root_file) {
                    return Some(PublicTypeLeak::local(type_id, span));
                }
                definition.arguments.iter().copied().find_map(check_child)
            }

            None => Some(PublicTypeLeak::local(type_id, span)),
        };
        leak.or_else(|| self.public_value_template_leak(value, walk))
    }

    fn nominal_id_is_public(&self, nominal_id: NominalTypeId, public_root_file: &PathId) -> bool {
        self.type_environment
            .nominal_path_by_id(nominal_id)
            .is_some_and(|path| self.source_path_is_public_from_root_file(path, public_root_file))
    }

    /// Whether a trait may appear in a public signature or relation, judged by its owner.
    ///
    /// WHAT: core traits and source traits marked `exported` are public at their owner. An
    ///      unexported source trait counts only when `public_root_file` re-exports it. Callers
    ///      pass the root of the module that owns the declaration naming the trait.
    /// WHY: an unexported trait belongs to the module that names it, so that module's root is its
    ///      owner. Traits imported from a provider's public interface are marked `exported`, so a
    ///      public generic may be bounded by them without the consumer re-exporting them. A trait
    ///      private at its owner is still rejected.
    pub(in crate::compiler_frontend::ast) fn public_trait_definition_is_nameable(
        &self,
        trait_definition: &crate::compiler_frontend::traits::definitions::ResolvedTraitDefinition,
        public_root_file: &PathId,
        trait_environment: &TraitEnvironment,
    ) -> bool {
        match trait_definition.visibility {
            TraitVisibility::Core | TraitVisibility::Source { exported: true } => true,
            TraitVisibility::Source { exported: false } => trait_environment
                .paths_for(trait_definition.id)
                .iter()
                .any(|path| self.source_path_is_public_from_root_file(path, public_root_file)),
        }
    }

    /// A foreign transparent alias names precisely its resolved target, not every instance of
    /// its base. An alias from this module has to pass validation at its own export site.
    fn exported_foreign_alias_matches(&self, type_id: TypeId, public_root_file: &PathId) -> bool {
        let Some(root) = self.public_facade_file(public_root_file) else {
            return false;
        };
        let Some(entries) = self.module_symbols.module_root_public_exports.get(&root) else {
            return false;
        };
        let visibility = self
            .binding_environment
            .file_visibility_by_source
            .get(&root);
        let alias_matches = |path: &PathId| {
            self.resolved_type_aliases_by_path
                .get(path)
                .is_some_and(|alias| alias.target_type_id == type_id)
        };
        entries.iter().any(|entry| match &entry.target {
            PublicExportTarget::SourceDeclaration { path } => {
                // A selected-file build keeps reached modules' aliases as source declarations.
                alias_matches(path)
                    && self
                        .module_symbols
                        .canonical_source_by_symbol_path
                        .get(path)
                        .is_some_and(|source| {
                            !self
                                .module_symbols
                                .source_files_share_authored_module(&root, source)
                        })
            }
            PublicExportTarget::ProviderSelection { .. } => {
                let target = visibility.and_then(|visibility| {
                    visibility
                        .visible_type_alias_names
                        .get(&entry.export_name)
                        .or_else(|| visibility.visible_source_names.get(&entry.export_name))
                });
                let Some(SourceDeclarationTarget::Imported { local_path, .. }) = target else {
                    return false;
                };
                alias_matches(local_path)
            }
            PublicExportTarget::External(_) => false,
        })
    }

    fn public_facade_file(&self, source_file: &PathId) -> Option<PathId> {
        if self
            .module_symbols
            .module_root_public_exports
            .contains_key(source_file)
        {
            return Some(*source_file);
        }
        let module_root = self
            .module_symbols
            .file_module_membership
            .get(source_file)?;
        self.module_symbols
            .module_root_boundaries
            .iter()
            .find(|boundary| &boundary.module_root == module_root)
            .map(|boundary| boundary.root_file)
    }

    pub(in crate::compiler_frontend::ast) fn source_path_is_public_from_root_file(
        &self,
        path: &PathId,
        public_root_file: &PathId,
    ) -> bool {
        if self
            .module_symbols
            .builtin_visible_symbol_paths
            .contains(path)
        {
            return true;
        }

        if let Some(package_prefix) = self
            .module_symbols
            .file_package_membership
            .get(public_root_file)
            && let Some(entries) = self
                .module_symbols
                .source_package_public_exports
                .get(package_prefix)
            && entries
                .iter()
                .any(|entry| entry.target.is_source_path(path))
        {
            return true;
        }

        if let Some(export_root_file) = self.public_facade_file(public_root_file)
            && let Some(entries) = self
                .module_symbols
                .module_root_public_exports
                .get(&export_root_file)
            && entries.iter().any(|entry| {
                if entry.target.is_source_path(path) {
                    return true;
                }
                if !matches!(entry.target, PublicExportTarget::ProviderSelection { .. }) {
                    return false;
                }

                // Provider selections carry stable origins, not source paths. Join the
                // exporting root's bound name to its projected local nominal identity.
                let Some(visibility) = self
                    .binding_environment
                    .file_visibility_by_source
                    .get(&export_root_file)
                else {
                    return false;
                };
                let target = visibility
                    .visible_source_names
                    .get(&entry.export_name)
                    .or_else(|| visibility.visible_type_alias_names.get(&entry.export_name));
                let Some(SourceDeclarationTarget::Imported { origin, local_path }) = target else {
                    return false;
                };
                // An alias to a concrete instance must not publish the base constructor.
                if self.resolved_type_aliases_by_path.contains_key(local_path) {
                    return false;
                }
                let type_id = match origin {
                    OriginDeclarationId::Type(origin) => {
                        self.imported_type_ids_by_origin.get(origin).copied()
                    }
                    _ => None,
                };
                type_id.is_some_and(|type_id| {
                    self.type_environment.nominal_path(type_id) == Some(path)
                })
            })
        {
            return true;
        }

        false
    }

    /// Every module-root or package-root file that exports this header's declaration.
    ///
    /// WHAT: a root-file declaration has one exporting root. A shared helper can be absent from
    ///       one paired surface and re-exported by the other, or by both; each exporting root owns
    ///       a separate public nameability scope.
    /// WHY: validating a helper once against the first boundary of its directory lets a support-only
    ///      export skip public-surface validation, and lets a declaration exported by both surfaces
    ///      be checked against only one surface's private names.
    pub(in crate::compiler_frontend::ast) fn public_export_roots_for_header(
        &self,
        header: &Header,
    ) -> Vec<PathId> {
        self.public_export_roots_for_path(&header.declaration_path, self.header_source_path(header))
    }

    /// Every root that exports one declaration from the given source file.
    pub(in crate::compiler_frontend::ast) fn public_export_roots_for_path(
        &self,
        declaration_path: &PathId,
        source_path: PathId,
    ) -> Vec<PathId> {
        let mut roots = Vec::new();

        if self
            .module_symbols
            .module_root_public_exports
            .get(&source_path)
            .is_some_and(|entries| {
                entries
                    .iter()
                    .any(|entry| entry.target.is_source_path(declaration_path))
            })
        {
            roots.push(source_path);
        }

        if let Some(module_root) = self.module_symbols.file_module_membership.get(&source_path) {
            for boundary in &self.module_symbols.module_root_boundaries {
                if &boundary.module_root != module_root
                    || self
                        .module_symbols
                        .module_root_public_exports
                        .get(&boundary.root_file)
                        .is_none_or(|entries| {
                            !entries
                                .iter()
                                .any(|entry| entry.target.is_source_path(declaration_path))
                        })
                {
                    continue;
                }
                roots.push(boundary.root_file);
            }
        }

        if let Some(prefix) = self
            .module_symbols
            .file_package_membership
            .get(&source_path)
            && let Some(entries) = self
                .module_symbols
                .source_package_public_exports
                .get(prefix)
            && entries
                .iter()
                .any(|entry| entry.target.is_source_path(declaration_path))
            && let Some(root_file) = self.module_symbols.source_package_root_files.get(prefix)
        {
            roots.push(*root_file);
        }

        roots.sort_unstable();
        roots.dedup();
        roots
    }
}

fn header_name_span(header: &Header) -> Option<SourceSpan> {
    header.name_span
}
