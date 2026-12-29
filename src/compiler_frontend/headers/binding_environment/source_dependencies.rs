//! Registration of dependency clauses that bind source declarations.
//!
//! Source dependencies follow public-export rules distinct from external packages.
//! Receiver methods are excluded from ordinary bindings before registration.

use super::{
    BindingEnvironmentBuilder, BindingEnvironmentError, FileVisibility, SourceDeclarationTarget,
    SourceDependencyAccess, VisibleNameBinding, VisibleNameRegistry,
};
use crate::compiler_frontend::headers::binding_environment::diagnostics;
use crate::compiler_frontend::headers::dependency_clause_syntax::DependencyAlias;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringId;

/// Result for source dependency registration.
///
/// Diagnosed failures remain `DiagnosticDraft` values and
/// infrastructure failures remain typed in `BindingEnvironmentError`.
type SourceDependencyResult<T> = Result<T, BindingEnvironmentError>;

/// Registration facts for one source declaration binding.
///
/// WHAT: bundles the selected path, local name and visibility requirement for one source dependency.
/// WHY: source registration owns the shape shared by direct, public-export and internal source
///      dependencies, leaving callers focused on resolution rather than argument plumbing.
pub(super) struct SourceDependencyInput<'a> {
    pub(super) symbol_path: &'a PathId,
    pub(super) local_name: StringId,
    pub(super) source_span: Option<SourceSpan>,
    pub(super) local_alias: Option<&'a DependencyAlias>,
    pub(super) access: SourceDependencyAccess,
}

impl<'a> BindingEnvironmentBuilder<'a> {
    /// Whether the consumer and the target of a dependency are in the same module or source-backed package.
    ///
    /// WHAT: same-module and same-package dependencies see all authored declarations by default;
    /// cross-module/cross-package dependencies must go through public surfaces.
    /// WHY: boundary membership, rather than declaration flags, is the gate for same-module
    /// visibility.
    pub(super) fn is_internal_dependency(
        &self,
        consumer_file: &PathId,
        symbol_path: &PathId,
    ) -> bool {
        let Some(target_file) = self
            .module_symbols
            .canonical_source_by_symbol_path
            .get(symbol_path)
        else {
            return false;
        };

        self.source_files_share_dependency_boundary(consumer_file, target_file)
    }

    pub(super) fn register_source_dependency(
        &mut self,
        file_visibility: &mut FileVisibility,
        registry: &mut VisibleNameRegistry,
        input: SourceDependencyInput<'_>,
    ) -> SourceDependencyResult<()> {
        let SourceDependencyInput {
            symbol_path,
            local_name,
            source_span,
            local_alias,
            access,
        } = input;

        let local_name_span = local_alias.map_or(source_span, |alias| Some(alias.span));
        let is_type_alias = self.module_symbols.type_alias_paths.contains(symbol_path);
        let is_trait = self.module_symbols.trait_paths.contains(symbol_path);
        let naming_kind = if is_trait {
            IdentifierNamingKind::Trait
        } else if is_type_alias || self.module_symbols.nominal_type_paths.contains(symbol_path) {
            IdentifierNamingKind::TypeLike
        } else {
            IdentifierNamingKind::ValueLike
        };
        validate_identifier_naming(local_name, local_name_span, naming_kind, self.string_table)?;

        // Check export requirement after the shared selected-target resolution has already
        // rejected a source receiver method, so explicit method dependencies report the
        // receiver policy instead of an incidental export failure.
        if matches!(&access, SourceDependencyAccess::DirectSourceExport) {
            let is_dependency_bindable = self
                .module_symbols
                .dependency_bindable_source_symbol_paths
                .contains(symbol_path);
            if !is_dependency_bindable {
                return Err(
                    diagnostics::not_exported_by_source_file(symbol_path, source_span).into(),
                );
            }
        }

        file_visibility
            .visible_declaration_paths_mut()
            .insert(*symbol_path);

        let binding = if is_type_alias {
            VisibleNameBinding::TypeAlias {
                canonical_path: *symbol_path,
            }
        } else if is_trait {
            VisibleNameBinding::Trait {
                canonical_path: *symbol_path,
            }
        } else {
            VisibleNameBinding::SourceDependency {
                canonical_path: *symbol_path,
            }
        };

        registry.register(local_name, binding, local_name_span, self.string_table)?;

        // Keep the authored local spelling for duplicate-declaration labels; the declaration's
        // own span may live in the provider file. A repeated import of the same name keeps the
        // first authored binding.
        if let Some(span) = local_name_span {
            file_visibility
                .dependency_binding_spans
                .entry(local_name)
                .or_insert(span);
        }

        if is_type_alias {
            file_visibility
                .visible_type_alias_names
                .insert(local_name, SourceDeclarationTarget::Local(*symbol_path));
        } else if is_trait {
            file_visibility
                .visible_trait_names
                .insert(local_name, SourceDeclarationTarget::Local(*symbol_path));
        } else {
            file_visibility
                .visible_source_names
                .insert(local_name, SourceDeclarationTarget::Local(*symbol_path));
        }

        Ok(())
    }
}
