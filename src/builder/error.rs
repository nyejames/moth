//! Structured errors returned by the builder SDK.
//!
//! WHAT: an `Error` pairs a stable `ErrorKind` with a summary and, for compiler failures, the
//!       terse rendered compiler lines.
//! WHY: SDK callers branch on the kind and print the lines without matching compiler-private
//!      diagnostic types.

use super::SourceSite;
use crate::compiler_frontend::compiler_errors::{
    CompilationResult, InfrastructureClass, InfrastructureErrors, InfrastructureFailureKind,
};
use crate::compiler_frontend::compiler_messages::DiagnosticDiscoveryStops;
use crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet;
use crate::compiler_frontend::compiler_messages::render::terse::{
    format_terse_compilation_result, format_terse_diagnostic_reports,
};
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// An owned diagnostic location, valid after the compilation has been released.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticSite {
    path: Option<PathBuf>,
    range: Range<usize>,
}

impl DiagnosticSite {
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn byte_range(&self) -> Range<usize> {
        self.range.clone()
    }
}

/// The category of a builder SDK failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// Registration failed or a demanded package export made a destination invalid.
    InvalidDefinition,
    /// The project failed to compile. The error's messages hold the rendered diagnostics, and
    /// the builder's `build` step did not run.
    Compilation,
    /// Builder validation or emission failed, the request root is not a project directory, the
    /// project has no package facade, an artefact path was rejected, or output publication
    /// reported a user diagnostic.
    Build,
    /// The build could not read or write a file, or could not use a project path.
    Infrastructure,
    /// The compiler hit an internal error. This is a toolchain defect, not a source error.
    CompilerBug,
    /// The compiler does not provide the requested capability yet. The request produced no
    /// output, so a builder can match this gap separately from its own `Build` failures.
    UnsupportedCapability,
}

/// A builder SDK failure: its category, a summary, and any rendered compiler lines.
///
/// `Display` writes the summary, then each rendered line on its own line, and finally the
/// discovery-stop explanation when diagnostic discovery ended early.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    kind: ErrorKind,
    message: String,
    messages: Vec<String>,
    // Primary first, then related occurrences in the order chosen by the builder.
    sites: Box<[DiagnosticSite]>,
    /// Why optional diagnostic discovery stopped.
    ///
    /// The compiler-frontend flag type stays crate-private: an SDK caller reads the same truthful
    /// sentence from `Display`, so no public signature names an internal compiler type.
    pub(super) discovery_stops: DiagnosticDiscoveryStops,
}

impl Error {
    pub(crate) fn invalid_definition(message: impl Into<String>) -> Self {
        Self::without_messages(ErrorKind::InvalidDefinition, message)
    }

    /// Creates a failure from a builder's own validation or emission step.
    pub fn build(message: impl Into<String>) -> Self {
        Self::without_messages(ErrorKind::Build, message)
    }

    /// Report a builder failure at a location supplied by the compiled project.
    pub fn build_at(message: impl Into<String>, site: SourceSite<'_>) -> Self {
        Self::build_with_related(message, site, [])
    }

    /// Report a conflict without losing the earlier occurrences. All sites must belong
    /// to the same compilation, but can name different packages. Duplicate locations
    /// are retained because the same expression can run in several loop iterations.
    pub fn build_with_related<'project>(
        message: impl Into<String>,
        primary: SourceSite<'project>,
        related: impl IntoIterator<Item = SourceSite<'project>>,
    ) -> Self {
        let related = related.into_iter();
        let mut sites = Vec::with_capacity(1 + related.size_hint().0);
        sites.push(DiagnosticSite::from(primary));
        for site in related {
            if let Err(error) = primary.require_owner(site) {
                return error;
            }
            sites.push(DiagnosticSite::from(site));
        }
        Self::build_with_sites(message, sites.into_boxed_slice())
    }

    pub(super) fn build_with_sites(
        message: impl Into<String>,
        sites: Box<[DiagnosticSite]>,
    ) -> Self {
        let mut error = Self::build(message);
        error.sites = sites;
        error
    }

    /// The occurrence the builder identified as the cause.
    pub fn primary_site(&self) -> Option<&DiagnosticSite> {
        self.sites.first()
    }

    /// Other occurrences in the builder's diagnostic order.
    pub fn related_sites(&self) -> &[DiagnosticSite] {
        self.sites.get(1..).unwrap_or_default()
    }

    pub(crate) fn infrastructure(message: impl Into<String>) -> Self {
        Self::without_messages(ErrorKind::Infrastructure, message)
    }

    /// Reports a capability this compiler does not provide, before any output exists.
    ///
    /// Only the SDK raises this: a builder reports its own failures through [`Self::build`] and
    /// matches the gap through [`ErrorKind::UnsupportedCapability`].
    pub(crate) fn unsupported_capability(message: impl Into<String>) -> Self {
        Self::without_messages(ErrorKind::UnsupportedCapability, message)
    }

    /// Converts diagnosed compiler reports without discarding their retained render contexts.
    pub(crate) fn from_diagnostic_reports(
        reports: &DiagnosticReportSet,
        discovery_stops: DiagnosticDiscoveryStops,
    ) -> Self {
        Self {
            kind: ErrorKind::Compilation,
            message: "The project failed to compile.".to_owned(),
            messages: format_terse_diagnostic_reports(reports),
            sites: Box::default(),
            discovery_stops,
        }
    }

    /// Converts frozen output-publication reports with the category the writer failure implies.
    pub(crate) fn from_output_reports(
        kind: ErrorKind,
        message: &str,
        reports: &DiagnosticReportSet,
    ) -> Self {
        Self {
            kind,
            message: message.to_owned(),
            messages: format_terse_diagnostic_reports(reports),
            sites: Box::default(),
            discovery_stops: DiagnosticDiscoveryStops::NONE,
        }
    }

    /// Converts ordered infrastructure causes using the compiler's current typed classification.
    pub(crate) fn from_infrastructure_errors(errors: InfrastructureErrors) -> Self {
        // An alias can reveal an invalid receiving shape only after its provider compiles.
        // Mixed causes still go through the infrastructure renderer, with bugs taking priority.
        if errors
            .iter()
            .all(|cause| cause.kind == InfrastructureFailureKind::InvalidBuilderDefinition)
        {
            let mut message = String::from(errors.primary.message);
            for cause in errors.additional {
                message.push('\n');
                message.push_str(&cause.message);
            }
            return Self::invalid_definition(message);
        }
        let is_compiler_bug = errors
            .iter()
            .any(|error| error.kind.class() == InfrastructureClass::CompilerBug);
        let (kind, summary) = if is_compiler_bug {
            (
                ErrorKind::CompilerBug,
                "The build hit an internal compiler error.",
            )
        } else {
            (
                ErrorKind::Infrastructure,
                "The build hit an infrastructure error.",
            )
        };
        let compiler_result: CompilationResult<()> = Err(errors);
        Self {
            kind,
            message: summary.to_owned(),
            messages: format_terse_compilation_result(&compiler_result),
            sites: Box::default(),
            discovery_stops: DiagnosticDiscoveryStops::NONE,
        }
    }

    fn without_messages(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            messages: Vec::new(),
            sites: Box::default(),
            discovery_stops: DiagnosticDiscoveryStops::NONE,
        }
    }

    /// The stable category of this failure.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The lines are in terse display order: errors, then warnings, then notes, with order preserved
    /// within each severity group. Empty when no compiler messages produced this failure.
    pub fn messages(&self) -> &[String] {
        &self.messages
    }
}

impl From<SourceSite<'_>> for DiagnosticSite {
    fn from(site: SourceSite<'_>) -> Self {
        Self {
            path: site.path().map(Path::to_owned),
            range: site.byte_range(),
        }
    }
}

impl fmt::Display for DiagnosticSite {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(path) = self.path() {
            write!(formatter, " at {}", portable_path_text(path))?;
        }
        write!(
            formatter,
            " (bytes {}..{})",
            self.range.start, self.range.end
        )
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)?;
        if let Some(site) = self.primary_site() {
            write!(formatter, "{site}")?;
        }
        for site in self.related_sites() {
            write!(formatter, "\nRelated{site}")?;
        }
        for line in &self.messages {
            write!(formatter, "\n{line}")?;
        }
        if let Some(stop_line) = self.discovery_stops.stop_line() {
            write!(formatter, "\n{stop_line}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}
