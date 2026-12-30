//! HTML output claims and resource placement.
//!
//! WHAT: gives every destination of one site exactly one producer, and turns live stable resource
//!       origins into builder-owned output records.
//! WHY: resource identity, physical source, output placement and rendered URL are separate facts.
//!      Keeping this planner byte-free lets every conflict fail before a provider or resource
//!      reader is called.
//!
//! This module deliberately does not read or hash resource bytes, render structural strings or
//! create output files. The later emission phase consumes [`PlannedResourceOutput`] records.

use crate::build_system::build::ProjectEntry;
use crate::build_system::output::manifest::BUILD_MANIFEST_FILENAME;
use crate::build_system::output::{OutputPathIdentity, output_path_identity};
use crate::build_system::resource_unions::ResourceOriginUnion;
use crate::builder_surface::PackageOrigin;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidOutputFolderReason;
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::paths::resource_identity::{
    StableResourceOriginId, StableResourceOwnerId,
};
use crate::compiler_frontend::semantic_identity::{ModuleRootRole, StablePackageIdentity};
use crate::compiler_frontend::source::SourceSpan;
use crate::projects::dev_server::RESERVED_ENDPOINTS;
use crate::projects::html_project::diagnostics::{
    artefact_output_path_invalid_diagnostic, capture_html_diagnostic,
    output_path_conflict_diagnostic,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Cold source provenance retained by the HTML resource planner.
///
/// A `SourceSpan` carries only a numeric source ID. This builder-local wrapper keeps the stable
/// package domain beside that ID until diagnostics cross the frozen rendering boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResourceDiagnosticSite {
    pub(crate) span: SourceSpan,
    pub(crate) source_domain: Option<StablePackageIdentity>,
}

impl ResourceDiagnosticSite {
    #[cfg(test)]
    pub(crate) fn project(span: SourceSpan) -> Self {
        Self {
            span,
            source_domain: None,
        }
    }

    pub(crate) fn from_span(
        span: Option<SourceSpan>,
        source_domain: Option<&StablePackageIdentity>,
    ) -> Option<Self> {
        span.map(|span| Self {
            span,
            source_domain: source_domain.cloned(),
        })
    }
}

/// The lane through which one output record observes a resource URL use.
///
/// Executable uses are HIR-reachable and claim the record's first authored location over
/// metadata uses. Metadata uses are compile-time root-fragment observations, which keep a
/// resource output-planned without an executable reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ResourceUseKind {
    Metadata,
    Executable,
}

/// One deduplicated resource output record.
///
/// The record contains no bytes and no content hash. Every output which observes the origin shares
/// this one placement and renders its own URL to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlannedResourceOutput {
    pub(crate) origin: StableResourceOriginId,
    pub(crate) output_path: PathBuf,
    /// Exact span of the first authored owner when the record carries source-owned provenance.
    pub(crate) first_authored_span: Option<ResourceDiagnosticSite>,
    /// The strongest lane which supplied `first_authored_span`.
    located_by: Option<ResourceUseKind>,
}

/// What writes, or serves, one claimed output path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OutputProducer {
    /// A path the toolchain keeps for itself.
    Toolchain(&'static str),
    EntryPage,
    /// One value of an entry's `routes` contribution, counted from one.
    GeneratedRoute {
        ordinal: usize,
        key: String,
    },
    /// A builder file which belongs to an entry or to the whole site.
    Companion(&'static str),
    Resource(StableResourceOriginId),
}

impl OutputProducer {
    /// The producer as one noun phrase of a diagnostic.
    fn describe(&self) -> String {
        match self {
            Self::Toolchain(owner) => format!("the {owner}"),
            Self::EntryPage => "an entry page".to_owned(),
            Self::GeneratedRoute { ordinal, key } => {
                format!("generated route '{key}' (value {ordinal} of `routes`)")
            }
            Self::Companion(kind) => format!("builder {kind}"),
            Self::Resource(origin) => format!("resource origin '{}'", display_origin(origin)),
        }
    }

    /// The artefact kind an invalid output path names.
    fn artefact_kind(&self) -> &'static str {
        match self {
            Self::EntryPage => "HTML page",
            Self::GeneratedRoute { .. } => "generated route",
            Self::Resource(_) => "HTML resource",
            Self::Toolchain(kind) | Self::Companion(kind) => kind,
        }
    }
}

/// One output path and its only producer.
#[derive(Clone, Debug)]
struct OutputClaim {
    path: PathBuf,
    producer: OutputProducer,
    /// Where the output was authored. A resource keeps its site in its own record.
    site: Option<ResourceDiagnosticSite>,
}

/// Byte-free HTML output plan accumulated across the whole site.
#[derive(Debug, Default)]
pub(crate) struct HtmlResourceOutputPlan {
    project_name: String,
    records: Vec<PlannedResourceOutput>,
    /// Direct origin index for renderer lookups. `claim_by_output` owns collision detection.
    record_by_origin: HashMap<StableResourceOriginId, usize>,
    claims: Vec<OutputClaim>,
    claim_by_output: HashMap<OutputPathIdentity, usize>,
    /// The first claim below each directory which the claims need.
    claim_by_directory: HashMap<OutputPathIdentity, usize>,
    /// The encoded route below the site origin of each generated output, by canonical link target.
    generated_routes: HashMap<String, String>,
}

impl HtmlResourceOutputPlan {
    /// Start a plan for one configured project package.
    pub(crate) fn new(project_name: &str) -> Self {
        Self {
            project_name: project_name.to_owned(),
            ..Self::default()
        }
    }

    /// Keep the paths which the output writer and the development server use themselves.
    ///
    /// Both profiles keep all of them, so a release site always works under `moth dev` too.
    pub(crate) fn reserve_toolchain_paths(
        &mut self,
        string_table: &mut DiagnosticStringBuilder,
    ) -> Result<(), PreparedFailure> {
        self.claim_output(
            Path::new(BUILD_MANIFEST_FILENAME),
            OutputProducer::Toolchain("build manifest"),
            None,
            string_table,
        )?;
        for endpoint in RESERVED_ENDPOINTS {
            self.claim_output(
                Path::new(endpoint.trim_start_matches('/')),
                OutputProducer::Toolchain("development server"),
                None,
                string_table,
            )?;
        }
        Ok(())
    }

    /// Plan every live resource of one entry, whichever of the entry's outputs observes it.
    pub(crate) fn plan_entry_resources(
        &mut self,
        entry: &ProjectEntry<'_>,
        string_table: &mut DiagnosticStringBuilder,
    ) -> Result<(), PreparedFailure> {
        let spans = first_authored_spans(entry);
        self.plan_union(entry.resource_union, &spans, string_table)
    }

    /// Let checked links find a generated output whose path is already claimed.
    pub(crate) fn register_generated_route(&mut self, target: String, route: String) {
        self.generated_routes.insert(target, route);
    }

    pub(crate) fn generated_route(&self, target: &str) -> Option<&str> {
        self.generated_routes.get(target).map(String::as_str)
    }

    /// The generated output whose target differs from `target` only in ASCII case.
    ///
    /// Claimed paths differ in more than case, so at most one output matches.
    pub(crate) fn generated_target_ignoring_case(&self, target: &str) -> Option<&str> {
        self.generated_routes
            .keys()
            .find(|existing| existing.eq_ignore_ascii_case(target))
            .map(String::as_str)
    }

    /// Give one output path its only producer.
    ///
    /// Paths are compared without ASCII case, because a site must survive a file system which
    /// ignores it. Outputs may share a directory only under one spelling, or a host which keeps
    /// case would split it. An output is a file, so no other output may need a directory at its
    /// path.
    pub(crate) fn claim_output(
        &mut self,
        output_path: &Path,
        producer: OutputProducer,
        site: Option<ResourceDiagnosticSite>,
        string_table: &mut DiagnosticStringBuilder,
    ) -> Result<(), PreparedFailure> {
        let identity = output_path_identity(output_path).map_err(|reason| {
            invalid_artefact_output_path(
                output_path,
                producer.artefact_kind(),
                reason,
                site.clone(),
                string_table,
            )
        })?;
        self.claim_identity(identity, output_path, producer, site, string_table)
    }

    fn claim_identity(
        &mut self,
        identity: OutputPathIdentity,
        output_path: &Path,
        producer: OutputProducer,
        site: Option<ResourceDiagnosticSite>,
        string_table: &mut DiagnosticStringBuilder,
    ) -> Result<(), PreparedFailure> {
        // Unlike the fixed manifest and HTTP endpoints, private publication
        // names form a family and may occur at any depth.
        if crate::build_system::output::is_publication_path(output_path) {
            return Err(capture_html_diagnostic(
                output_path_conflict_diagnostic(
                    (output_path, &producer.describe(), site.as_ref()),
                    (output_path, "private output publication", None),
                    string_table,
                ),
                string_table.strings(),
                None,
                || None,
            ));
        }
        let conflict = self
            .claim_by_output
            .get(&identity)
            .or_else(|| self.claim_by_directory.get(&identity))
            .or_else(|| {
                identity.ancestors().find_map(|ancestor| {
                    self.claim_by_output.get(&ancestor).or_else(|| {
                        self.claim_by_directory.get(&ancestor).filter(|&&existing| {
                            !same_directory_spelling(
                                &self.claims[existing].path,
                                output_path,
                                ancestor.component_count(),
                            )
                        })
                    })
                })
            });
        if let Some(&existing) = conflict {
            let existing = &self.claims[existing];
            let existing_site = match &existing.producer {
                OutputProducer::Resource(origin) => self
                    .record_for_origin(origin)
                    .and_then(|record| record.first_authored_span.as_ref()),
                _ => existing.site.as_ref(),
            };
            return Err(capture_html_diagnostic(
                output_path_conflict_diagnostic(
                    (output_path, &producer.describe(), site.as_ref()),
                    (&existing.path, &existing.producer.describe(), existing_site),
                    string_table,
                ),
                string_table.strings(),
                None,
                || None,
            ));
        }

        let claim = self.claims.len();
        for directory in identity.ancestors() {
            self.claim_by_directory.entry(directory).or_insert(claim);
        }
        self.claim_by_output.insert(identity, claim);
        self.claims.push(OutputClaim {
            path: output_path.to_path_buf(),
            producer,
            site,
        });
        Ok(())
    }

    /// Add one observed origin for focused planner tests.
    #[cfg(test)]
    pub(crate) fn plan_origin(
        &mut self,
        origin: StableResourceOriginId,
        first_authored_span: Option<ResourceDiagnosticSite>,
        string_table: &mut DiagnosticStringBuilder,
        use_kind: ResourceUseKind,
    ) -> Result<(), PreparedFailure> {
        self.plan_one_origin(&origin, first_authored_span, Some(use_kind), string_table)
    }

    /// Plan one provider-owned runtime asset origin into the shared byte-free plan.
    ///
    /// Provider assets have no page-observed URL use: the provider's declared output path is
    /// the stable placement contract. Planning the origin still rejects collisions with
    /// every other planned origin and reserved builder path before any byte read.
    pub(crate) fn plan_provider_runtime_asset(
        &mut self,
        origin: StableResourceOriginId,
        source_span: Option<ResourceDiagnosticSite>,
        string_table: &mut DiagnosticStringBuilder,
    ) -> Result<(), PreparedFailure> {
        self.plan_one_origin(&origin, source_span, None, string_table)
    }

    /// Look up one planned record directly by its stable resource origin.
    pub(crate) fn record_for_origin(
        &self,
        origin: &StableResourceOriginId,
    ) -> Option<&PlannedResourceOutput> {
        self.record_by_origin
            .get(origin)
            .map(|&record_index| &self.records[record_index])
    }

    /// Consume the plan into its records for a writer-owned handoff.
    pub(crate) fn into_records(self) -> Vec<PlannedResourceOutput> {
        self.records
    }

    fn plan_union(
        &mut self,
        union: &ResourceOriginUnion,
        spans: &HashMap<StableResourceOriginId, Option<ResourceDiagnosticSite>>,
        string_table: &mut DiagnosticStringBuilder,
    ) -> Result<(), PreparedFailure> {
        for origin in union.iter() {
            let uses = union
                .occurrences()
                .and_then(|occurrences| occurrences.get(origin));
            if let Some(uses) = uses {
                for (occurrences, kind) in [
                    (&uses.executable, ResourceUseKind::Executable),
                    (&uses.metadata, ResourceUseKind::Metadata),
                ] {
                    // The first occurrence of the first lane locates the record.
                    if let Some(occurrence) = occurrences.first() {
                        self.plan_one_origin(
                            origin,
                            ResourceDiagnosticSite::from_span(
                                occurrence.span,
                                occurrence.source_domain.as_ref(),
                            ),
                            Some(kind),
                            string_table,
                        )?;
                    }
                }
            } else if let Some(Some(fallback_span)) = spans.get(origin) {
                self.plan_one_origin(origin, Some(fallback_span.clone()), None, string_table)?;
            } else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    format!("HTML resource origin {origin:?} has no authored span in its linked module resource tables"),
                ).into());
            }
        }

        Ok(())
    }

    fn plan_one_origin(
        &mut self,
        origin: &StableResourceOriginId,
        first_authored_span: Option<ResourceDiagnosticSite>,
        located_by: Option<ResourceUseKind>,
        string_table: &mut DiagnosticStringBuilder,
    ) -> Result<(), PreparedFailure> {
        if let Some(&record_index) = self.record_by_origin.get(origin) {
            let record = &mut self.records[record_index];
            if located_by > record.located_by {
                record.first_authored_span = first_authored_span;
                record.located_by = located_by;
            }
            return Ok(());
        }

        let output_path = self.output_path_for_origin(origin);
        let identity = match output_path_identity(&output_path) {
            Ok(identity) => identity,
            Err(reason) if output_path_is_authored(origin) => {
                return Err(invalid_artefact_output_path(
                    &output_path,
                    "HTML resource",
                    reason,
                    first_authored_span,
                    string_table,
                ));
            }
            Err(reason) => {
                return Err(invalid_output_path_internal(
                    &output_path,
                    "resource",
                    reason,
                ));
            }
        };
        self.claim_identity(
            identity,
            &output_path,
            OutputProducer::Resource(origin.clone()),
            first_authored_span.clone(),
            string_table,
        )?;
        self.record_by_origin
            .insert(origin.clone(), self.records.len());
        self.records.push(PlannedResourceOutput {
            origin: origin.clone(),
            output_path,
            first_authored_span,
            located_by,
        });
        Ok(())
    }

    fn output_path_for_origin(&self, origin: &StableResourceOriginId) -> PathBuf {
        let Some(owner_directory) = origin.owner().directory() else {
            return PathBuf::from(origin.logical_path().as_str());
        };
        let package = origin.owner().package();
        let mut output = if package.origin() == PackageOrigin::ProjectLocal
            && package.name() == self.project_name
        {
            PathBuf::new()
        } else {
            package_output_prefix(package)
        };
        if !owner_directory.is_empty() {
            output.push(owner_directory);
        }
        output.push(origin.logical_path().as_str());
        output
    }
}

/// Whether two paths spell the directory of their first `depth` components alike.
fn same_directory_spelling(left: &Path, right: &Path, depth: usize) -> bool {
    left.components()
        .take(depth)
        .eq(right.components().take(depth))
}

fn first_authored_spans(
    entry: &ProjectEntry<'_>,
) -> HashMap<StableResourceOriginId, Option<ResourceDiagnosticSite>> {
    let occurrences = entry.resource_union.occurrences();
    let mut missing: HashSet<_> = entry
        .resource_union
        .iter()
        .filter(|origin| !occurrences.is_some_and(|uses| uses.contains_key(*origin)))
        .collect();
    let mut spans = HashMap::new();
    if missing.is_empty() {
        return spans;
    }
    let modules = std::iter::once((entry.module, entry.source_domain)).chain(
        entry
            .linked_modules
            .iter()
            .map(|linked| (linked.module, linked.authored_source_domain())),
    );
    for (module, source_domain) in modules {
        for resource in module.executable.resource_table.origins() {
            if missing.remove(&resource.origin) {
                spans.insert(
                    resource.origin.clone(),
                    ResourceDiagnosticSite::from_span(resource.first_authored_span, source_domain),
                );
                if missing.is_empty() {
                    return spans;
                }
            }
        }
    }
    spans
}

/// The builder adds its output mount to the compiler's portable package path.
pub(crate) fn package_output_prefix(package: &StablePackageIdentity) -> PathBuf {
    PathBuf::from("_moth/packages").join(package.portable_mount_path())
}

/// Invalid filesystem-owned paths in project and dependency packages are authored errors.
/// Invalid provider-declared, builder and core package paths are infrastructure failures.
fn output_path_is_authored(origin: &StableResourceOriginId) -> bool {
    origin.owner().directory().is_some()
        && matches!(
            origin.owner().package().origin(),
            PackageOrigin::ProjectLocal | PackageOrigin::Dependency
        )
}

fn invalid_artefact_output_path(
    output_path: &Path,
    artefact_kind: &str,
    reason: InvalidOutputFolderReason,
    span: Option<ResourceDiagnosticSite>,
    string_table: &mut DiagnosticStringBuilder,
) -> PreparedFailure {
    capture_html_diagnostic(
        artefact_output_path_invalid_diagnostic(
            output_path,
            artefact_kind,
            reason,
            span,
            string_table,
        ),
        string_table.strings(),
        None,
        || None,
    )
}

/// Provider-declared and builder package destinations never carry authored path components, so an
/// invalid one is a contract breach rather than a user diagnostic.
///
/// The message names the path through its Debug spelling because the rejection may be caused by a
/// native component that portable display text would rewrite into a different path.
fn invalid_output_path_internal(
    output_path: &Path,
    artefact_kind: &str,
    reason: InvalidOutputFolderReason,
) -> PreparedFailure {
    InfrastructureFailure::internal(
        CompilerStage::ProjectBuildAssembly,
        format!("HTML {artefact_kind} output path {output_path:?} is invalid: {reason:?}"),
    )
    .into()
}

pub(crate) fn display_origin(origin: &StableResourceOriginId) -> String {
    let owner = match origin.owner() {
        StableResourceOwnerId::Module(module) => format!(
            "module package origin '{}' name '{}' role '{}' at '{}'",
            module.package().origin_tag(),
            module.package().source_package_key(),
            module_root_role_tag(module.role()),
            module.logical_module_path()
        ),
        StableResourceOwnerId::ResourceRoot { package, directory } => format!(
            "resource root package origin '{}' name '{}' at '{directory}'",
            package.origin_tag(),
            package.source_package_key()
        ),
        StableResourceOwnerId::Provider(provider) => format!(
            "provider '{}' package origin '{}' name '{}'",
            provider.provider_kind(),
            provider.package().origin_tag(),
            provider.package().source_package_key()
        ),
    };
    format!("{owner}/{}", origin.logical_path().as_str())
}

fn module_root_role_tag(role: ModuleRootRole) -> &'static str {
    match role {
        ModuleRootRole::Normal => "normal",
        ModuleRootRole::Support => "support",
        ModuleRootRole::Entry => "entry",
        ModuleRootRole::Shared => "shared",
        ModuleRootRole::SyntheticProjectContext => "synthetic_project_context",
    }
}

#[cfg(test)]
#[path = "tests/resource_output_plan_tests.rs"]
mod tests;
