//! Resolve authored exact package builds before Stage 0 indexes any source tree.
//!
//! A selected instance carries its own configuration and source owner into Stage 0. Root
//! bindings are local to the declaring boundary; the canonical package key never acts as an
//! import spelling.

use super::build::BootstrapFailure;
use super::create_project_modules::source_package_discovery::canonical_registered_source_root;
use super::package_libraries::ValidatedPackageLibrary;
use super::path_validation::exact_entry_exists;
use super::project_config::{
    LoadedProjectConfig, ProjectConfigParseServices, compile_selected_package_config,
};
use crate::builder_surface::SourcePackageRegistry;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, DiagnosticBag, InvalidConfigReason, PreparedFailure,
};
use crate::compiler_frontend::headers::ExternalPackageDeclaration;
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::source::{SourceDatabase, SourceDatabaseBuilder, SourceSpan};
use crate::compiler_frontend::source_packages::root_file::SUPPORT_ROOT_FILE_NAME;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::projects::settings::{CONFIG_FILE_NAME, Config};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::{fs, io};

#[derive(Default)]
pub(crate) struct SelectedSourcePackages {
    pub(crate) project_bindings: PackageRootBindings,
    pub(crate) packages: BTreeMap<String, SelectedSourcePackage>,
    pub(super) registered_roots: Option<BTreeMap<String, PathBuf>>,
}

pub(crate) struct SelectedSourcePackage {
    pub(crate) identity: StablePackageIdentity,
    pub(crate) root: PathBuf,
    pub(crate) config: Config,
    pub(crate) sources: SourceDatabaseBuilder,
    pub(crate) bindings: PackageRootBindings,
}

pub(crate) type PackageRootBindings = BTreeMap<String, PackageRootBinding>;

#[derive(Debug)]
pub(crate) struct PackageRootBinding {
    pub(crate) boundary_key: String,
    pub(crate) span: SourceSpan,
    pub(crate) declaration_index: usize,
}

/// Resolve the exact dependency closure. The pending list holds only unprocessed declarations;
/// Stage 0 owns graph construction and scheduling from the completed catalogue.
pub(super) fn select_source_packages(
    project_root: &Path,
    declarations: Vec<ExternalPackageDeclaration>,
    libraries: &[ValidatedPackageLibrary],
    services: &ProjectConfigParseServices<'_>,
    project_sources: &mut Option<SourceDatabaseBuilder>,
    strings: &mut StringTable,
) -> Result<SelectedSourcePackages, BootstrapFailure> {
    let mut catalogue = SelectedSourcePackages::default();
    if declarations.is_empty() {
        return Ok(catalogue);
    }
    let mut search_roots: Vec<_> = libraries
        .iter()
        .map(|library| library.canonical.as_path())
        .collect();
    search_roots.sort_unstable();
    let mut pending = VecDeque::from([(None, declarations)]);
    while let Some((owner, declarations)) = pending.pop_front() {
        let resolution = select_boundary(
            &mut catalogue,
            &search_roots,
            &services.frontend_surface.source_packages,
            declarations,
            probe_candidate,
            strings,
        );
        let (bindings, new_packages) = resolution.map_err(|failure| {
            selection_failure(
                failure,
                owner.as_deref(),
                &mut catalogue,
                project_sources,
                strings,
            )
        })?;
        if let Some(key) = &owner {
            catalogue
                .packages
                .get_mut(key)
                .expect("queued package owns its config")
                .bindings = bindings;
        } else {
            catalogue.project_bindings = bindings;
        }
        for candidate in new_packages {
            let mut config = Config::new(candidate.root.clone());
            let mut sources = Some(SourceDatabaseBuilder::new(SourceDatabase::empty()));
            let LoadedProjectConfig { declarations, .. } = compile_selected_package_config(
                &mut config,
                &candidate.config_path,
                services,
                &mut sources,
                strings,
                candidate.identity.name(),
                candidate
                    .identity
                    .exact_build()
                    .expect("only exact packages are selected"),
                project_root,
            )
            .map_err(|failure| BootstrapFailure::from_config(failure, sources.take(), strings))?;
            let sources = sources.expect("successful config loading returns its source owner");
            if !declarations.is_empty() {
                pending.push_back((Some(candidate.boundary_key.clone()), declarations));
            }
            catalogue.packages.insert(
                candidate.boundary_key,
                SelectedSourcePackage {
                    identity: candidate.identity,
                    root: candidate.root,
                    config,
                    sources,
                    bindings: BTreeMap::new(),
                },
            );
        }
    }
    Ok(catalogue)
}

struct UnloadedPackage {
    boundary_key: String,
    identity: StablePackageIdentity,
    root: PathBuf,
    config_path: PathBuf,
}

fn select_boundary(
    catalogue: &mut SelectedSourcePackages,
    search_roots: &[&Path],
    registered_packages: &SourcePackageRegistry,
    declarations: Vec<ExternalPackageDeclaration>,
    mut probe: impl FnMut(&Path, &str, &str) -> Result<Candidate, InfrastructureFailure>,
    strings: &mut StringTable,
) -> Result<(PackageRootBindings, Vec<UnloadedPackage>), PreparedFailure> {
    let mut errors = DiagnosticBag::new();
    let mut bindings = BTreeMap::new();
    let mut new_packages: Vec<UnloadedPackage> = Vec::new();
    for (declaration_index, declaration) in declarations.into_iter().enumerate() {
        let ExternalPackageDeclaration {
            package_name,
            build,
            alias,
            path_span,
            qualifier_span,
        } = declaration;
        let identity = StablePackageIdentity::external_package(package_name, build);
        let boundary_key = identity.source_package_key().into_owned();
        let root = if catalogue.packages.contains_key(&boundary_key) {
            None
        } else {
            let Some(root) = find_installation(
                search_roots,
                &identity,
                qualifier_span,
                &mut probe,
                strings,
                &mut errors,
            )?
            else {
                continue;
            };
            Some(root)
        };
        let (name, span) = alias.map_or_else(
            || (identity.name().to_owned(), path_span),
            |alias| (alias.name, alias.span),
        );
        if let Some(root) = root {
            // Reuse these canonical roots during Stage 0. Checking them here also keeps a
            // transitive overlap diagnostic in the config source domain that requested it.
            if catalogue.registered_roots.is_none() {
                catalogue.registered_roots = Some(
                    registered_packages
                        .iter()
                        .map(|package| {
                            canonical_registered_source_root(
                                &package.root,
                                package.package_set_membership,
                            )
                            .map(|root| (package.package_prefix.clone(), root))
                        })
                        .collect::<Result<_, _>>()?,
                );
            }
            let other_root = catalogue
                .packages
                .values()
                .map(|package| (package.root.as_path(), None))
                .chain(
                    new_packages
                        .iter()
                        .map(|package| (package.root.as_path(), None)),
                )
                .chain(catalogue.registered_roots.iter().flat_map(|roots| {
                    roots
                        .iter()
                        .map(|(prefix, path)| (path.as_path(), Some(prefix)))
                }))
                .find(|(other, _)| root.starts_with(other) || other.starts_with(&root));
            if let Some((other_root, registered_prefix)) = other_root {
                let mut diagnostic_strings = DiagnosticStringBuilder::new(strings);
                let value = diagnostic_strings.intern_path(&root);
                let other_root = diagnostic_strings.intern_path(other_root);
                let other_root = diagnostic_strings.strings().resolve(other_root);
                let expected = match registered_prefix {
                    Some(prefix) => format!(
                        "a package build directory that does not overlap registered source package '@{prefix}' at '{other_root}'",
                    ),
                    None => format!(
                        "a package build directory that does not overlap the selected package build at '{other_root}'",
                    ),
                };
                let expected = diagnostic_strings.get_or_intern(expected);
                errors.push(invalid_installation(
                    &mut diagnostic_strings,
                    &identity,
                    qualifier_span,
                    value,
                    expected,
                ));
                continue;
            }

            let config_path = root.join(CONFIG_FILE_NAME);
            let config_target = match probe_required_file(&root, CONFIG_FILE_NAME)? {
                RequiredPackageFile::Regular(target) => target,
                failure => {
                    let mut diagnostic_strings = DiagnosticStringBuilder::new(strings);
                    let value = diagnostic_strings.intern_path(&config_path);
                    let expected = diagnostic_strings.intern(match failure {
                        RequiredPackageFile::OutsideBuild(_) => {
                            "an authored @config.moth file contained in the selected package build"
                        }
                        RequiredPackageFile::InvalidPath => REQUIRED_FILE_PATH_EXPECTATION,
                        _ => "an authored @config.moth file in the selected package build",
                    });
                    errors.push(invalid_installation(
                        &mut diagnostic_strings,
                        &identity,
                        qualifier_span,
                        value,
                        expected,
                    ));
                    continue;
                }
            };
            if let Some(diagnostic) =
                invalid_package_facade(&root, &config_target, &identity, qualifier_span, strings)?
            {
                errors.push(diagnostic);
                continue;
            }
            new_packages.push(UnloadedPackage {
                boundary_key: boundary_key.clone(),
                identity,
                root,
                config_path,
            });
        }
        bindings.insert(
            name,
            PackageRootBinding {
                boundary_key,
                span,
                declaration_index,
            },
        );
    }
    if errors.has_errors() {
        Err(capture_selection_errors(errors, strings))
    } else {
        Ok((bindings, new_packages))
    }
}

fn find_installation(
    search_roots: &[&Path],
    request: &StablePackageIdentity,
    span: SourceSpan,
    probe: &mut impl FnMut(&Path, &str, &str) -> Result<Candidate, InfrastructureFailure>,
    strings: &mut StringTable,
    errors: &mut DiagnosticBag,
) -> Result<Option<PathBuf>, InfrastructureFailure> {
    let build = request
        .exact_build()
        .expect("only exact packages are requested")
        .as_str();
    let mut root = None;
    let mut duplicate = None;
    let mut invalid = None;
    for library in search_roots {
        match probe(library, request.name(), build)? {
            Candidate::Missing => {}
            Candidate::Invalid { path, expected } => {
                invalid.get_or_insert((path, expected));
            }
            Candidate::Installed(canonical) => {
                if root.is_none() {
                    root = Some(canonical);
                } else {
                    duplicate.get_or_insert(canonical);
                }
            }
        }
    }

    // A malformed candidate prevents selection even when other roots contain the build. Native
    // search-root order makes both the first invalid path and the first two matches reproducible.
    if let Some((path, expected)) = invalid {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(strings);
        let value = diagnostic_strings.intern_path(&path);
        let expected = diagnostic_strings.intern(expected);
        errors.push(invalid_installation(
            &mut diagnostic_strings,
            request,
            span,
            value,
            expected,
        ));
        return Ok(None);
    }
    if let (Some(first), Some(second)) = (&root, duplicate) {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(strings);
        let value = diagnostic_strings.intern_path(first);
        let second = diagnostic_strings.intern_path(&second);
        let expected = format!(
            "one installation of {build}, but it also exists at '{}'",
            diagnostic_strings.strings().resolve(second),
        );
        let expected = diagnostic_strings.get_or_intern(expected);
        errors.push(invalid_installation(
            &mut diagnostic_strings,
            request,
            span,
            value,
            expected,
        ));
        return Ok(None);
    }
    if root.is_none() {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(strings);
        let value = diagnostic_strings.intern(build);
        let expected = diagnostic_strings.intern(if search_roots.is_empty() {
            "an installed exact package build; project.package_libraries disables package lookup"
        } else {
            "the exact package build installed in a configured package library"
        });
        errors.push(invalid_installation(
            &mut diagnostic_strings,
            request,
            span,
            value,
            expected,
        ));
    }
    Ok(root)
}

fn invalid_installation(
    strings: &mut DiagnosticStringBuilder<'_>,
    request: &StablePackageIdentity,
    span: SourceSpan,
    value: StringId,
    expected: StringId,
) -> DiagnosticDraft {
    let key = strings.intern(request.name());
    project_config::invalid_config_reason(
        Some(key),
        InvalidConfigReason::InvalidProjectSettingValue { value, expected },
        Some(span),
    )
}

enum Candidate {
    Missing,
    Invalid {
        path: PathBuf,
        expected: &'static str,
    },
    Installed(PathBuf),
}

fn probe_candidate(
    library: &Path,
    package_name: &str,
    build: &str,
) -> Result<Candidate, InfrastructureFailure> {
    // A missing version cannot hide an escaping package-directory symlink.
    let package_directory = match probe_directory(library, library, package_name)? {
        Candidate::Installed(directory) => directory,
        other => return Ok(other),
    };
    probe_directory(library, &package_directory, build)
}

fn probe_directory(
    library: &Path,
    parent: &Path,
    name: &str,
) -> Result<Candidate, InfrastructureFailure> {
    let path = parent.join(name);
    let invalid = |path, expected| Ok(Candidate::Invalid { path, expected });
    let valid_path = "a package installation path with names supported by the filesystem";
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Candidate::Missing),
        Err(error) if error.kind() == ErrorKind::InvalidFilename => {
            return invalid(path, valid_path);
        }
        Err(error) => {
            return Err(package_io(
                &path,
                "inspect package installation directory",
                &error,
            ));
        }
    };
    let exact_names = "exact canonical package and build directory names";
    if !exact_entry_exists(parent, name.as_ref())? {
        return invalid(path, exact_names);
    }
    if !metadata.is_symlink() && !metadata.is_dir() {
        return invalid(path, "a package installation directory");
    }

    let canonical = match fs::canonicalize(&path) {
        Ok(canonical) => canonical,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return invalid(
                path,
                "a package installation directory, not a dangling symlink",
            );
        }
        Err(error) if error.kind() == ErrorKind::InvalidFilename => {
            return invalid(path, valid_path);
        }
        Err(error) => {
            return Err(package_io(
                &path,
                "canonicalize package installation directory",
                &error,
            ));
        }
    };
    if canonical == library || !canonical.starts_with(library) {
        return invalid(
            path,
            "a package installation directory located inside its package library",
        );
    }
    let canonical_parent = canonical
        .parent()
        .expect("the target descends from the library");
    if canonical.file_name() != Some(OsStr::new(name))
        || (canonical != path && !exact_entry_exists(canonical_parent, name.as_ref())?)
    {
        return invalid(path, exact_names);
    }
    // A version alias may preserve the package name under another directory. Verify its stored
    // spelling too: the resolved symlink spelling has the same casefold caveat as a direct lookup.
    if parent != library && canonical_parent != parent {
        let (Some(grandparent), Some(package_name)) =
            (canonical_parent.parent(), parent.file_name())
        else {
            return invalid(path, exact_names);
        };
        if canonical_parent.file_name() != Some(package_name)
            || !exact_entry_exists(grandparent, package_name)?
        {
            return invalid(path, exact_names);
        }
    }
    if metadata.is_symlink() {
        match fs::metadata(&canonical) {
            Ok(target) if target.is_dir() => {}
            Ok(_) => return invalid(path, "a package installation directory"),
            Err(error) if error.kind() == ErrorKind::InvalidFilename => {
                return invalid(path, valid_path);
            }
            Err(error) => {
                return Err(package_io(
                    &canonical,
                    "inspect package installation directory",
                    &error,
                ));
            }
        }
    }
    Ok(Candidate::Installed(canonical))
}

/// Admit the selected installation before compiling its build-only source. Stage 0 still owns
/// the facade's module structure, parsing and publication.
fn invalid_package_facade(
    root: &Path,
    config_target: &Path,
    request: &StablePackageIdentity,
    span: SourceSpan,
    strings: &mut StringTable,
) -> Result<Option<DiagnosticDraft>, InfrastructureFailure> {
    let path = root.join(SUPPORT_ROOT_FILE_NAME);
    let candidate = probe_required_file(root, SUPPORT_ROOT_FILE_NAME)?;
    let mut strings = DiagnosticStringBuilder::new(strings);
    let diagnostic = match candidate {
        RequiredPackageFile::Missing => project_config::invalid_config_reason(
            None,
            InvalidConfigReason::SourcePackageMissingRoot {
                prefix: strings.intern(request.name()),
                root: strings.intern_path(root),
            },
            Some(span),
        ),
        RequiredPackageFile::InvalidPath => {
            let value = strings.intern_path(&path);
            let expected = strings.intern(REQUIRED_FILE_PATH_EXPECTATION);
            invalid_installation(&mut strings, request, span, value, expected)
        }
        RequiredPackageFile::NotRegular(target) => project_config::invalid_config_reason(
            None,
            InvalidConfigReason::ModuleRootFileNotRegularFile {
                root_file: strings.intern_path(&path),
                directory: strings.intern_path(root),
                target: strings.intern_path(&target),
            },
            Some(span),
        ),
        RequiredPackageFile::Regular(target)
            if target != config_target && target.file_name() != Some(CONFIG_FILE_NAME.as_ref()) =>
        {
            return Ok(None);
        }
        RequiredPackageFile::OutsideBuild(target) | RequiredPackageFile::Regular(target) => {
            project_config::invalid_config_reason(
                None,
                InvalidConfigReason::ModuleRootFileOutsideClaimingModule {
                    root_file: strings.intern_path(&path),
                    claiming_directory: strings.intern_path(root),
                    target: strings.intern_path(&target),
                },
                Some(span),
            )
        }
    };
    Ok(Some(diagnostic))
}

const REQUIRED_FILE_PATH_EXPECTATION: &str =
    "a required package file with path names supported by the filesystem";

enum RequiredPackageFile {
    Missing,
    InvalidPath,
    OutsideBuild(PathBuf),
    NotRegular(PathBuf),
    Regular(PathBuf),
}

/// Check only the selected build's required entries. Do not follow an escaping alias to read
/// metadata or source text from a different build.
fn probe_required_file(
    root: &Path,
    name: &str,
) -> Result<RequiredPackageFile, InfrastructureFailure> {
    let path = root.join(name);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(RequiredPackageFile::Missing);
        }
        Err(error) if error.kind() == ErrorKind::InvalidFilename => {
            return Ok(RequiredPackageFile::InvalidPath);
        }
        Err(error) => return Err(package_io(&path, "inspect required package file", &error)),
    };
    if !exact_entry_exists(root, name.as_ref())? {
        return Ok(RequiredPackageFile::Missing);
    }
    let (target, metadata) = if metadata.is_symlink() {
        let target = match fs::canonicalize(&path) {
            Ok(target) => target,
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                return Ok(RequiredPackageFile::Missing);
            }
            Err(error) if error.kind() == ErrorKind::InvalidFilename => {
                return Ok(RequiredPackageFile::InvalidPath);
            }
            Err(error) => {
                return Err(package_io(
                    &path,
                    "canonicalize required package file",
                    &error,
                ));
            }
        };
        if !target.starts_with(root) {
            return Ok(RequiredPackageFile::OutsideBuild(target));
        }
        let metadata = match fs::metadata(&target) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::InvalidFilename => {
                return Ok(RequiredPackageFile::InvalidPath);
            }
            Err(error) => return Err(package_io(&target, "inspect required package file", &error)),
        };
        (target, metadata)
    } else {
        (path, metadata)
    };
    Ok(if metadata.is_file() {
        RequiredPackageFile::Regular(target)
    } else {
        RequiredPackageFile::NotRegular(target)
    })
}

fn package_io(path: &Path, operation: &str, error: &io::Error) -> InfrastructureFailure {
    InfrastructureFailure::filesystem(
        CompilerStage::ProjectBuildAssembly,
        path,
        format!("Failed to {operation}: {error}"),
    )
}

fn capture_selection_errors(errors: DiagnosticBag, strings: &StringTable) -> PreparedFailure {
    match PreparedDiagnosticBatch::capture_from_root_string_table(errors, strings, None, || None) {
        Ok(batch) => PreparedFailure::Diagnosed(batch),
        Err(error) => error.into(),
    }
}

fn selection_failure(
    failure: PreparedFailure,
    owner: Option<&str>,
    catalogue: &mut SelectedSourcePackages,
    project_sources: &mut Option<SourceDatabaseBuilder>,
    strings: &mut StringTable,
) -> BootstrapFailure {
    let source = match owner {
        Some(key) => catalogue
            .packages
            .remove(key)
            .map(|package| package.sources),
        None => project_sources.take(),
    };
    BootstrapFailure::from_config(failure.into(), source, strings)
}

#[cfg(test)]
#[path = "tests/package_selection_tests.rs"]
mod tests;
