//! Boundary-owned identities and span failures shared by HTML source providers.

use crate::builder_surface::external_import_providers::provider::{
    ExternalImportProviderContext, ExternalImportRequest,
};
use crate::builder_surface::external_import_providers::provider_sources::{
    ProviderSourceRegistrationError, ProviderSourceSpanError,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostic_bag::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, PreparedFailure, SourceSpanCapacityResource,
};
use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternError};

pub(super) fn logical_path(
    request: &ExternalImportRequest,
    context: &mut ExternalImportProviderContext,
    language: &str,
) -> Result<PathId, PreparedFailure> {
    match context.path_fork.try_intern_portable_path(request.logical_source_path.as_str(), context.string_table) {
        Ok(path) => Ok(path),
        Err(PathInternError::NonUtf8(non_utf8)) => Err(InfrastructureFailure::filesystem(
            CompilerStage::ProjectBuildAssembly, &non_utf8.path,
            format!("{language} import source path {:?} contains a non-UTF-8 component; Moth identity requires UTF-8 paths.", non_utf8.path),
        ).into()),
        Err(PathInternError::TableFull) => Err(context.capture_diagnostic_failure(DiagnosticBag::from(
            token_lexical::source_span_capacity(0,u32::MAX,SourceSpanCapacityResource::LogicalPath,None),
        ))),
        Err(PathInternError::BaseMismatch { .. }) => Err(InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            "logical path merge base is not a structural prefix of the destination table",
        ).into()),
    }
}

/// Translate errors only once the live provider-source handle releases the boundary borrow.
pub(super) enum SourceDiagnosticFailure {
    Registration(ProviderSourceRegistrationError),
    Span {
        error: ProviderSourceSpanError,
        source: SourceId,
    },
}

impl SourceDiagnosticFailure {
    pub(super) fn capture(
        self,
        import_span: Option<SourceSpan>,
        context: &mut ExternalImportProviderContext,
    ) -> PreparedFailure {
        let diagnostic = match self {
            Self::Registration(ProviderSourceRegistrationError::Infrastructure(failure)) => {
                return failure.into();
            }
            Self::Registration(ProviderSourceRegistrationError::SourceTooLarge) => {
                token_lexical::source_span_capacity(
                    0,
                    u32::MAX,
                    SourceSpanCapacityResource::SourceSnapshot,
                    import_span,
                )
            }
            Self::Span {
                error: ProviderSourceSpanError::Capacity(capacity),
                source,
            } if capacity.reason().reports_as_source_diagnostic() => {
                token_lexical::source_span_capacity(
                    capacity.start(),
                    capacity.length(),
                    SourceSpanCapacityResource::ExtendedSpan,
                    Some(SourceSpan::new(source, LocalSpan::source_start())),
                )
            }
            Self::Span { error, .. } => {
                return InfrastructureFailure::internal(
                    CompilerStage::SourceLoading,
                    format!("Invalid external provider source range: {error:?}"),
                )
                .into();
            }
        };
        context.capture_diagnostic_failure(DiagnosticBag::from(diagnostic))
    }
}
