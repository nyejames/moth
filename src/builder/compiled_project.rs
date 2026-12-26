//! Per-build values exchanged between the public `ProjectBuilder` trait and the compiler.
//!
//! WHAT: `CompiledProject` wraps one successful frontend compilation for a single `build` call and
//! hands out an owner-bound `ProjectPackage` for its facade plus typed reads of the builder's
//! configuration section. `BuildContext` carries per-build state into `build` and answers the
//! native Wasm request, and `BuildArtifacts` carries the build's outputs back out.
//! WHY: builders receive only these typed handles, so compiler-private compilation, HIR and
//! string-table types never appear in the public SDK surface.

use super::{BuildProfile, CompiledEntry, DiagnosticSite, Error, ResourceOrigin};
use crate::build_system::build::{
    DeferredResourceOutput, FileKind, OutputFile, ProjectCompilation,
};
use crate::build_system::output::manifest::BUILD_MANIFEST_FILENAME;
use crate::build_system::output::{parse_relative_path, path_starts_with_component_identity};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::{CompilerStage, InvalidOutputFolderReason};
use crate::compiler_frontend::paths::resource_identity::StableResourceOriginId;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use crate::projects::settings::BuilderSettings;
use std::fmt;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

/// The builder-facing sentence for a build with no project package facade.
///
/// `require_package` and host requirement production both name the same missing file, so one
/// sentence keeps the two paths from drifting.
pub(super) const NO_PACKAGE_FACADE_MESSAGE: &str =
    "This project has no package facade. Add an `@package.moth` file at the project root.";

/// One successfully compiled project, borrowed during validation and emission.
pub struct CompiledProject {
    pub(super) compilation: ProjectCompilation,
    /// The builder's declared section name, absent when the definition declares no section.
    config_section: Option<String>,
    /// The values the project's config validation stored for its builder sections.
    builder_settings: BuilderSettings,
    // An owned reservation can outlive this callback. Allocate an identity only
    // when one is requested, without retaining the compilation or its sources.
    resource_owner: LazyLock<Arc<()>>,
}

impl CompiledProject {
    pub(crate) fn new(
        compilation: ProjectCompilation,
        config_section: Option<String>,
        builder_settings: BuilderSettings,
    ) -> Self {
        Self {
            compilation,
            config_section,
            builder_settings,
            resource_owner: LazyLock::new(|| Arc::new(())),
        }
    }

    /// Lifetimes prevent escaping the callback, but two nested builds can still be live.
    pub(super) fn require_owner(&self, other: &Self) -> Result<(), Error> {
        if std::ptr::eq(self, other) {
            Ok(())
        } else {
            Err(Error::build(
                "Cannot compare handles from different compilations.",
            ))
        }
    }

    /// Number of project entries selected for output. A package-only build has none.
    ///
    /// Importing a package never adds its own entries to this count.
    pub fn entry_count(&self) -> usize {
        self.compilation.entry_count()
    }

    /// Selected entries in assembly order. No backend linkage or guest execution is needed.
    pub fn entries(
        &self,
    ) -> impl ExactSizeIterator<Item = CompiledEntry<'_>> + DoubleEndedIterator {
        self.compilation
            .entry_metadata()
            .map(|metadata| CompiledEntry {
                project: self,
                metadata,
            })
    }

    /// Returns the handle for the project's package facade.
    ///
    /// Fails with `ErrorKind::Build` when the project has no `@package.moth` facade at the project
    /// root.
    pub fn require_package(&self) -> Result<ProjectPackage<'_>, Error> {
        if self.compilation.package_assembly().is_none() {
            return Err(Error::build(NO_PACKAGE_FACADE_MESSAGE));
        }

        Ok(ProjectPackage {
            _compiled_project: PhantomData,
        })
    }

    /// Returns typed reads of the builder's declared configuration section.
    ///
    /// A read returns the project's authored value, or the default the builder declared for a
    /// field the project omitted. A definition without a section, an undeclared field, a field
    /// declared with a different type, or an omitted field with no default reads `None`. The
    /// automatic `dev_output` and `release_output` roots stay with output resolution and are not
    /// readable here.
    pub fn settings(&self) -> Settings<'_> {
        Settings {
            section: self.config_section.as_deref(),
            values: &self.builder_settings,
        }
    }
}

impl fmt::Debug for CompiledProject {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CompiledProject")
            .finish_non_exhaustive()
    }
}

/// Typed reads of one builder's configuration section for the current `build` call.
///
/// WHAT: resolves a field the builder declared through `BuilderDefinitionDraft::config` to the
/// value the project authored or the default the builder declared.
/// WHY: a builder reads its own section only. The automatic output roots have their own owner, so
/// a view over the declared fields needs no general config surface.
pub struct Settings<'project> {
    section: Option<&'project str>,
    values: &'project BuilderSettings,
}

impl Settings<'_> {
    /// Returns the value of the string field `name`.
    ///
    /// The value is the project's authored text or the default the builder declared. `None` when
    /// the builder declared no string field named `name`, including a field declared with another
    /// type, or the project omitted the field and it has no default.
    pub fn string(&self, name: &str) -> Option<&str> {
        self.values.string(self.section?, name)
    }

    /// Returns the value of the bool field `name`.
    ///
    /// The value is the project's authored flag or the default the builder declared. `None` when
    /// the builder declared no bool field named `name`, including a field declared with another
    /// type, or the project omitted the field and it has no default.
    pub fn bool(&self, name: &str) -> Option<bool> {
        self.values.bool(self.section?, name)
    }
}

impl fmt::Debug for Settings<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Settings")
            .field("section", &self.section)
            .finish_non_exhaustive()
    }
}

/// Owner-bound handle to the project's package facade.
///
/// WHY: the lifetime ties the handle to the `CompiledProject` that owns the facade's assembly.
/// The handle has no public methods yet; native lowering will carry that assembly through it.
#[derive(Debug)]
pub struct ProjectPackage<'project> {
    _compiled_project: PhantomData<&'project CompiledProject>,
}

/// Per-build state passed to `ProjectBuilder::build`.
///
/// WHAT: carries the selected build profile into the builder's `build` step.
/// WHY: builders can apply their own profile policy without re-deriving the build system's choice.
#[derive(Debug)]
pub struct BuildContext {
    profile: BuildProfile,
}

impl BuildContext {
    pub(crate) fn new(profile: BuildProfile) -> Self {
        Self { profile }
    }

    /// Returns the profile selected for this build.
    pub fn profile(&self) -> BuildProfile {
        self.profile
    }

    /// Requests the native WebAssembly module for the project's `package`.
    ///
    /// WHAT: the SDK's native lowering entry point. A successful module converts into the bytes
    /// [`BuildArtifacts::add`] publishes under the builder's output root.
    /// WHY: a builder asks for validated Wasm output instead of assembling module bytes itself.
    ///
    /// Native Wasm compilation of a project package is not available in this compiler yet. It
    /// needs the accepted native host ABI lowering, so this method currently returns
    /// [`ErrorKind::UnsupportedCapability`](super::ErrorKind::UnsupportedCapability) and never a
    /// placeholder module. A builder can match that gap and publish a different artefact, which
    /// keeps the rest of its build honest.
    pub fn compile_wasm(&mut self, package: ProjectPackage<'_>) -> Result<WasmModule, Error> {
        // The accepted native host ABI will lower this handle. Until it does, the request fails
        // before it reads the handle, so no empty module can stand in for a real one.
        let _ = package;
        Err(Error::unsupported_capability(
            "Native Wasm compilation of a project package is not available in this compiler yet.",
        ))
    }
}

/// The bytes of one compiled native WebAssembly module.
///
/// WHAT: the success value of [`BuildContext::compile_wasm`]. It converts into the bytes
/// [`BuildArtifacts::add`] records, so a builder publishes it under a relative output path.
/// WHY: a module exists only when the compiler produced one from the accepted native host ABI.
/// There is no public constructor and no empty or placeholder module, so a builder cannot invent
/// one and a dropped request leaves no output behind.
///
/// `Debug` reports the byte length only, so it never prints the module bytes.
pub struct WasmModule {
    bytes: Vec<u8>,
}

impl From<WasmModule> for Vec<u8> {
    fn from(module: WasmModule) -> Self {
        module.bytes
    }
}

impl fmt::Debug for WasmModule {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WasmModule")
            .field("byte_len", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

/// The outputs one `ProjectBuilder::build` call produces.
///
/// WHAT: records artefacts under validated relative output paths. `write_outputs` publishes them
/// through the compiler's central writer and manifest.
/// WHY: a build returns its outputs through this type; no file is written until the caller
/// publishes, so a dropped build leaves the output root untouched.
#[derive(Default)]
pub struct BuildArtifacts {
    artifacts: Vec<BuildArtifact>,
    resource_owner: Option<Arc<()>>,
    resource_count: usize,
}

struct BuildArtifact {
    path: PathBuf,
    content: ArtifactContent,
}

enum ArtifactContent {
    Bytes(Vec<u8>),
    Resource(Box<ResourceClaim>),
}

struct ResourceClaim {
    origin: StableResourceOriginId,
    site: Option<DiagnosticSite>,
}

impl BuildArtifacts {
    /// Creates an empty artefact set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records `bytes` under the relative output path `path`.
    ///
    /// The path is relative to the builder's selected output root. It must be portable, may not
    /// be empty or absolute, may not contain `.` or `..` components, and may not collide with an
    /// earlier artefact by case-folded path identity. A path that would place a file above or
    /// below another artefact (for example `asset` and `asset/child.bin`) is rejected in either
    /// insertion order. The compiler's reserved build-manifest path is rejected too. A rejected
    /// path returns [`ErrorKind::Build`](super::ErrorKind::Build) and names the conflicting
    /// paths.
    ///
    /// This records bytes only. It does not write a file or decide the output root; the central
    /// output writer validates destinations, writes the batch and applies manifest cleanup.
    pub fn add(&mut self, path: impl AsRef<Path>, bytes: impl Into<Vec<u8>>) -> Result<(), Error> {
        self.reserve(path.as_ref(), None, || ArtifactContent::Bytes(bytes.into()))
    }

    /// Reserve a resource at a portable relative path. Repeating the same origin and
    /// destination emits one file. Other collisions follow [`Self::add`].
    ///
    /// This does not read the resource or render a URL. The central writer resolves
    /// its bytes after destination preflight. Reservations belong to one compilation.
    pub fn add_resource(
        &mut self,
        path: impl AsRef<Path>,
        origin: ResourceOrigin<'_>,
    ) -> Result<(), Error> {
        self.check_owner(origin.1)?;
        self.reserve(path.as_ref(), Some(origin), || {
            ArtifactContent::Resource(Box::new(ResourceClaim {
                origin: origin.0.clone(),
                site: origin.2.map(DiagnosticSite::from),
            }))
        })
    }

    fn check_owner(&self, project: &CompiledProject) -> Result<(), Error> {
        if let Some(owner) = &self.resource_owner
            && !Arc::ptr_eq(owner, &project.resource_owner)
        {
            return Err(Error::build(
                "Cannot publish resources from different compilations.",
            ));
        }
        Ok(())
    }

    fn reserve(
        &mut self,
        path: &Path,
        resource: Option<ResourceOrigin<'_>>,
        content: impl FnOnce() -> ArtifactContent,
    ) -> Result<(), Error> {
        let raw = path.to_str().ok_or_else(|| {
            Error::build(format!(
                "The build artefact path {path:?} is not valid UTF-8."
            ))
        })?;
        let portable = parse_relative_path(raw).map_err(|reason| {
            Error::build(format!(
                "The build artefact path '{}' cannot be used: {}.",
                portable_path_text(path),
                describe_rejected_artefact_path(reason)
            ))
        })?;
        let relative_path = portable.to_path_buf();
        if path_starts_with_component_identity(&relative_path, Path::new(BUILD_MANIFEST_FILENAME)) {
            return Err(Error::build(format!(
                "The build artefact path '{}' is reserved for the compiler's build manifest.",
                portable_path_text(&relative_path)
            )));
        }

        for existing in &self.artifacts {
            // The first unequal component decides whether two subtrees are disjoint.
            // A case-only difference is a conflict even when the leaf names differ.
            let difference = relative_path
                .iter()
                .zip(existing.path.iter())
                .find(|(a, b)| a != b);
            if let Some((left, right)) = difference
                && !left.eq_ignore_ascii_case(right)
            {
                continue;
            }
            if relative_path == existing.path
                && let (Some(origin), ArtifactContent::Resource(other)) =
                    (resource, &existing.content)
                && origin.0 == &other.origin
            {
                return Ok(());
            }
            let path = portable_path_text(&relative_path);
            let previous = portable_path_text(&existing.path);
            let reason = if difference.is_some() {
                "shared files and directories must have one spelling"
            } else if relative_path == existing.path {
                "the path is already in use"
            } else {
                "one path is a file and the other is its descendant"
            };
            if let (Some(origin), ArtifactContent::Resource(other)) = (resource, &existing.content)
            {
                let previous_origin = ResourceOrigin(&other.origin, origin.1, None);
                let sites = origin
                    .2
                    .map(DiagnosticSite::from)
                    .into_iter()
                    .chain(other.site.clone())
                    .collect();
                return Err(Error::build_with_sites(
                    format!(
                        "Resource '{}' at '{path}' conflicts with '{}' at '{previous}': {reason}.",
                        origin.describe(),
                        previous_origin.describe(),
                    ),
                    sites,
                ));
            }
            return Err(Error::build(format!(
                "The build artefact path '{path}' conflicts with '{previous}': {reason}."
            )));
        }

        if let Some(ResourceOrigin(_, project, _)) = resource {
            self.resource_owner
                .get_or_insert_with(|| Arc::clone(&project.resource_owner));
            self.resource_count += 1;
        }
        self.artifacts.push(BuildArtifact {
            path: relative_path,
            content: content(),
        });
        Ok(())
    }

    /// Resolve only through the issuing registry. The writer still owns every physical read.
    pub(super) fn into_outputs(
        self,
        project: &CompiledProject,
    ) -> Result<(Vec<OutputFile>, Vec<DeferredResourceOutput>), Error> {
        self.check_owner(project)?;
        let mut files = Vec::with_capacity(self.artifacts.len() - self.resource_count);
        let mut resources = Vec::with_capacity(self.resource_count);
        for artifact in self.artifacts {
            match artifact.content {
                ArtifactContent::Bytes(bytes) => {
                    files.push(OutputFile::new(artifact.path, FileKind::Bytes(bytes)));
                }
                ArtifactContent::Resource(claim) => {
                    let origin = &claim.origin;
                    let source_id = project.compilation.resource_inputs.source_for_origin(origin)
                        .ok_or_else(|| Error::from_infrastructure_errors(InfrastructureFailure::internal(
                            CompilerStage::ProjectBuildAssembly,
                            format!("SDK resource origin {origin:?} has no registered source attachment"),
                        ).into()))?;
                    resources.push(DeferredResourceOutput {
                        relative_output_path: artifact.path,
                        source_id,
                    });
                }
            }
        }
        Ok((files, resources))
    }
}

impl fmt::Debug for BuildArtifacts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_list()
            .entries(self.artifacts.iter().map(|artifact| &artifact.path))
            .finish()
    }
}

/// One builder-facing sentence explaining why a portable relative path was rejected.
fn describe_rejected_artefact_path(reason: InvalidOutputFolderReason) -> &'static str {
    match reason {
        InvalidOutputFolderReason::Empty => "the path is empty",
        InvalidOutputFolderReason::NonUtf8 => "the path is not valid UTF-8",
        InvalidOutputFolderReason::AbsolutePath => "an absolute path is not allowed",
        InvalidOutputFolderReason::RootOrPrefix => "a drive or root prefix is not allowed",
        InvalidOutputFolderReason::ParentDirectorySegment => "'..' path components are not allowed",
        InvalidOutputFolderReason::CurrentDirectory => "'.' path components are not allowed",
        InvalidOutputFolderReason::InvalidPathComponent => {
            "the path contains a component that is not portable"
        }
        InvalidOutputFolderReason::VisibleDirectoryOutputPath
        | InvalidOutputFolderReason::ResolvesOutsideProjectRoot => "the path must stay relative",
    }
}
