//! External import registration.
//!
//! WHAT: registers imports that resolve to external package symbols.
//! WHY: external package imports use stable IDs rather than source paths, while receiver method
//! syntax remains source-owned and compiler-owned rather than external-package metadata.
//! MUST NOT: register source declarations or build source namespace records.

use super::BindingEnvironmentError;
use super::{BindingEnvironmentBuilder, FileVisibility, VisibleNameBinding, VisibleNameRegistry};
use crate::compiler_frontend::external_packages::ExternalSymbolId;
use crate::compiler_frontend::headers::dependency_clause_syntax::DependencyAlias;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, ensure_not_keyword_shadow_identifier, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::string_interning::StringId;
/// Result for external import registration.
///
/// Diagnosed failures remain `DiagnosticDraft` values and
/// infrastructure failures remain typed in `BindingEnvironmentError`.
type ExternalImportResult<T> = Result<T, BindingEnvironmentError>;

/// Registration facts for one external symbol binding.
///
/// WHAT: bundles the source clause and selected-name facts needed to publish one stable external
///       symbol ID into file visibility.
/// WHY: external registration owns this data shape, keeping callers from growing repetitive
///      parameter lists as diagnostics and alias metadata travel together.
pub(super) struct ExternalImportInput<'a> {
    pub(super) local_name: StringId,
    pub(super) source_span: Option<SourceSpan>,
    pub(super) local_alias: Option<&'a DependencyAlias>,
    pub(super) symbol_id: ExternalSymbolId,
}

impl<'a> BindingEnvironmentBuilder<'a> {
    pub(super) fn register_external_import(
        &mut self,
        file_visibility: &mut FileVisibility,
        registry: &mut VisibleNameRegistry,
        input: ExternalImportInput<'_>,
    ) -> ExternalImportResult<()> {
        let ExternalImportInput {
            local_name,
            source_span,
            local_alias,
            symbol_id,
        } = input;

        let local_name_span = local_alias.map_or(source_span, |alias| Some(alias.span));
        ensure_not_keyword_shadow_identifier(local_name, local_name_span, self.string_table)?;

        let naming_kind = match symbol_id {
            ExternalSymbolId::Type(_) => IdentifierNamingKind::TypeLike,
            ExternalSymbolId::Function(_) | ExternalSymbolId::Constant(_) => {
                IdentifierNamingKind::ValueLike
            }
        };
        validate_identifier_naming(local_name, local_name_span, naming_kind, self.string_table)?;

        registry.register(
            local_name,
            VisibleNameBinding::ExternalImport { symbol_id },
            local_name_span,
        )?;

        file_visibility
            .visible_external_symbols
            .insert(local_name, symbol_id);

        if let Some(span) = local_name_span {
            file_visibility
                .dependency_binding_spans
                .entry(local_name)
                .or_insert(span);
        }

        Ok(())
    }
}
