//! Builder surface definition.
//!
//! WHAT: bundles the external packages and source-backed packages that a builder exposes,
//! along with config schemas, import providers and source file kinds.
//! WHY: builders provide both binding-backed package metadata and source-backed package roots;
//!      the compiler needs both during different stages.

use crate::build_system::output::{
    DEV_OUTPUT_FIELD, RELEASE_OUTPUT_FIELD, ensure_single_output_root_owner,
};
use crate::builder_surface::config_schema::{
    ConfigFieldShape, ConfigSchema, ConfigSchemaField, ConfigSchemas, UnknownFieldPolicy,
};
use crate::builder_surface::external_import_providers::cache::ExternalImportProviderCache;
use crate::builder_surface::external_import_providers::provider::BuilderRuntimePackageMetadata;
use crate::builder_surface::external_import_providers::registry::ExternalImportProviderRegistry;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportResolutionTable;
use crate::builder_surface::package_metadata::{PackageSetMembership, package_paths_overlap};
use crate::builder_surface::source_file_kind_registry::SourceFileKindRegistry;
use crate::builder_surface::source_package_registry::ProvidedSourceRoot;
use crate::builder_surface::{PackageOrigin, SourcePackageRegistry};
use crate::compiler_frontend::build_config::{
    BuildInputName, BuilderConfigGlobalError, BuilderConfigGlobalSet, PrimitiveBuildValue,
};
use crate::compiler_frontend::builder_root_slots::BuilderRootSlotSchema;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use moth_lexical::identifier::is_identifier;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use moth_lexical::words::classify_source_word;
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

/// The complete builder surface a backend exposes to a project.
///
/// WHAT: collects every package kind the frontend and backends need.
/// WHY: one unified builder return type instead of separate APIs for binding-backed
#[derive(Clone, Debug)]
pub struct BuilderSurface {
    pub binding_packages: ExternalPackageRegistry,
    pub source_packages: SourcePackageRegistry,
    pub config_schemas: ConfigSchemas,
    /// Typed, platform-neutral primitive globals available during config folding.
    config_globals: BuilderConfigGlobalSet,
    pub external_import_providers: ExternalImportProviderRegistry,
    pub external_import_cache: ExternalImportProviderCache,
    pub external_dependency_resolution_table: ExternalImportResolutionTable,
    pub builder_runtime_packages: Vec<BuilderRuntimePackageMetadata>,
    pub source_file_kinds: SourceFileKindRegistry,
    /// Statically known named destinations for direct top-level const contributions.
    ///
    /// WHAT: read-only builder input to frontend root-fragment routing.
    /// WHY: the compiler validates `[$in name: ...]` targets and assigns the destination without
    ///      knowing any builder's slot names.
    builder_root_slots: BuilderRootSlotSchema,
}
/// Validation failures for a complete builder surface.
#[derive(Debug)]
pub(crate) enum BuilderSurfaceValidationError {
    InvalidDefinition(String),
    Infrastructure(InfrastructureFailure),
}

const BUILTIN_PACKAGES_DIR: &str = "packages";

/// Directory holding every compiler-shipped package file for this process: the source packages
/// (`@core/html`, `@core/css`, `@builder/web/site`) and the `@builder/web/*` binding assets the
/// HTML builder emits.
///
/// WHAT: `packages/` beside the canonical executable when that directory exists, which is the
///       release archive layout; otherwise the `packages/` directory of the source checkout that
///       compiled this binary (cargo builds, tests and hosts built from source).
/// WHY: released binaries run without the checkout, so the installed copy must win. The choice
///      is made once for the whole set, never per package or file, so an installation can't mix
///      its files with another version's from the checkout. Every registration, the
///      official-root check and asset reads join onto this one path. The selected directory is
///      canonicalized once so every shipped registration and byte source shares one physical
///      spelling. Classification follows explicit registration provenance, never path
///      containment, so a symlinked installation does not turn its own shipped packages into
///      third-party roots.
pub(crate) static BUILTIN_PACKAGES_ROOT: LazyLock<PathBuf> = LazyLock::new(|| {
    let installed = std::env::current_exe()
        .and_then(fs::canonicalize)
        .ok()
        .and_then(|executable| Some(executable.parent()?.join(BUILTIN_PACKAGES_DIR)))
        .filter(|installed| installed.is_dir());
    let selected = installed
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(BUILTIN_PACKAGES_DIR));
    fs::canonicalize(&selected).unwrap_or(selected)
});

/// Explains a failed read or missing structure for a compiler-shipped package registration.
///
/// WHAT: returns the damaged-installation report for a registration the compiler contributes
///       from its release package set, or `None` for every ordinary registration.
/// WHY: one selected package root backs the whole shipped set, so a missing file registered as
///      part of it means that set is incomplete. Registration provenance decides, never a path
///      check: a custom or project-local package may live under the installed `packages/`
///      directory or reach its root through a symlink without joining the shipped set.
pub(crate) fn damaged_package_set_report(membership: PackageSetMembership) -> Option<String> {
    membership.is_compiler_shipped().then(|| {
        format!(
            "The compiler-shipped package set at '{}' is incomplete. Reinstall Moth with the \
             complete `packages/` directory from its release archive beside the executable.",
            portable_path_text(&*BUILTIN_PACKAGES_ROOT)
        )
    })
}

/// The mandatory Core source roots, which are also the fixed `.mtf` constant prelude providers.
///
/// WHAT: every builder surface registers one Core/MothSource root per prefix, and the compiler
///       merges public compile-time constants from the same roots into the flat `.mtf` prelude.
/// WHY: one owner keeps the roots a builder cannot replace identical to the packages whose
///      exported constants a template may name without an import.
pub const CORE_SOURCE_PACKAGE_PREFIXES: [&str; 2] = ["core/html", "core/css"];

impl BuilderSurface {
    /// Builds a builder surface with mandatory compiler core packages.
    ///
    /// WHAT: the minimal default every builder starts from, including the source-only
    ///       `@core/html` and `@core/css` packages.
    /// WHY: user-facing optional core packages such as `@core/math` and `@core/text`
    /// must be explicit builder opt-ins.
    pub fn with_mandatory_core() -> Self {
        let mut source_packages = SourcePackageRegistry::new();
        for prefix in CORE_SOURCE_PACKAGE_PREFIXES {
            source_packages
                .register_compiler_shipped_filesystem_root(
                    prefix,
                    Self::builtin_source_package_root(prefix),
                    PackageOrigin::Core,
                )
                .expect("the mandatory Core source package paths are distinct and valid");
        }
        Self {
            binding_packages: ExternalPackageRegistry::new(),
            source_packages,
            config_schemas: ConfigSchemas::new(compiler_project_record_schema()),
            config_globals: BuilderConfigGlobalSet::new(),
            external_import_providers: ExternalImportProviderRegistry::empty(),
            external_import_cache: ExternalImportProviderCache::new(),
            external_dependency_resolution_table: ExternalImportResolutionTable::new(),
            builder_runtime_packages: Vec::new(),
            source_file_kinds: SourceFileKindRegistry::new(),
            builder_root_slots: BuilderRootSlotSchema::default(),
        }
    }

    /// Validates the complete surface after the selected builder finishes registering.
    ///
    /// WHAT: checks root-slot spellings, project-section storage and output ownership, then rejects
    /// overlapping source-backed and binding-backed package paths.
    /// WHY: definition errors must fail before authored config or project source is compiled.
    pub(crate) fn validate(&self) -> Result<(), BuilderSurfaceValidationError> {
        // `_` is a wildcard token. `$in` accepts symbols even when declaration naming policy
        // reserves their spelling, so use exact source-word classification rather than that policy.
        for name in self.builder_root_slots.names() {
            if name == "_" || !is_identifier(name) || classify_source_word(name).is_some() {
                return Err(BuilderSurfaceValidationError::InvalidDefinition(format!(
                    "Builder root slot {name:?} is not an addressable source symbol."
                )));
            }
        }
        self.config_schemas
            .validate()
            .map_err(BuilderSurfaceValidationError::Infrastructure)?;
        let sections = self.config_schemas.project_sections();
        ensure_single_output_root_owner(sections).map_err(|error| {
            BuilderSurfaceValidationError::InvalidDefinition(error.message.into())
        })?;
        // The generic project-section store retains only one optional layer around strings/bools.
        // Entry and compiler-owned project schemas have different consumers and stay recursive.
        for section in sections {
            let schema = &section.schema;
            let root = schema.node(schema.root());
            if root.unknown_fields == UnknownFieldPolicy::Preserve {
                return Err(BuilderSurfaceValidationError::InvalidDefinition(format!(
                    "Builder section '{}' cannot preserve unknown fields in the settings store.",
                    section.name
                )));
            }
            for field_id in root.field_ids() {
                let field = schema.field(*field_id);
                let is_output =
                    matches!(field.name.as_ref(), DEV_OUTPUT_FIELD | RELEASE_OUTPUT_FIELD);
                // Output roots have shared string storage, not optional generic settings.
                let mut shape = &field.shape;
                if !is_output && let ConfigFieldShape::Optional(inner) = shape {
                    shape = inner;
                }
                if !matches!(shape, ConfigFieldShape::String)
                    && (is_output || !matches!(shape, ConfigFieldShape::Bool))
                {
                    return Err(BuilderSurfaceValidationError::InvalidDefinition(format!(
                        "Builder section '{}' field '{}' has an unstorable shape: {}.",
                        section.name,
                        field.name,
                        field.shape.describe()
                    )));
                }
            }
        }
        for prefix in CORE_SOURCE_PACKAGE_PREFIXES {
            let Some(root) = self.source_packages.get_root(prefix) else {
                return Err(BuilderSurfaceValidationError::InvalidDefinition(format!(
                    "Mandatory Core source package '@{prefix}' is missing."
                )));
            };
            let ProvidedSourceRoot::Filesystem(path) = &root.root;
            if root.metadata.origin != PackageOrigin::Core
                || path != &Self::builtin_source_package_root(prefix)
            {
                return Err(BuilderSurfaceValidationError::InvalidDefinition(format!(
                    "Core source package '@{prefix}' must use its official source root and Core origin."
                )));
            }
        }
        let binding_paths = self
            .binding_packages
            .package_paths()
            .map(|path| path.strip_prefix('@').unwrap_or(path))
            .collect::<BTreeSet<_>>();
        for source in self.source_packages.iter() {
            let source_path = source.package_prefix.as_str();
            for &binding_path in &binding_paths {
                if package_paths_overlap(source_path, binding_path) {
                    return Err(BuilderSurfaceValidationError::InvalidDefinition(format!(
                        "Source package '@{source_path}' overlaps host package '@{binding_path}'."
                    )));
                }
            }
        }
        Ok(())
    }

    /// Register one statically known named destination for direct top-level const contributions.
    ///
    /// The name must tokenize as a source symbol. Surface validation rejects invalid names.
    pub fn register_root_slot(&mut self, name: impl Into<Arc<str>>) {
        self.builder_root_slots.register(name);
    }

    /// Read-only named destination schema handed to frontend module compilation.
    pub(crate) fn builder_root_slots(&self) -> &BuilderRootSlotSchema {
        &self.builder_root_slots
    }
    /// Typed primitive globals this surface contributes while compiler config constants fold.
    pub(crate) fn config_globals(&self) -> &BuilderConfigGlobalSet {
        &self.config_globals
    }

    /// Register one typed, platform-neutral builder global.
    ///
    /// The underlying carrier rejects backend and platform identity names before they can enter
    /// the builder surface.
    #[allow(dead_code)]
    pub(crate) fn register_config_global(
        &mut self,
        name: BuildInputName,
        value: PrimitiveBuildValue,
    ) -> Result<Option<PrimitiveBuildValue>, BuilderConfigGlobalError> {
        self.config_globals.insert(name, value)
    }

    /// Root of one compiler-shipped source package, such as `@core/html`, `@core/css` or
    /// `@builder/web/site`.
    ///
    /// The registered prefix's `/`-separated components become nested directories below the
    /// selected package set, so a grouped Core name keeps one directory per namespace level.
    pub fn builtin_source_package_root(prefix: &str) -> PathBuf {
        let mut root = BUILTIN_PACKAGES_ROOT.clone();
        for component in prefix.split('/') {
            root.push(component);
        }
        root
    }
}

/// The grouped `project #= (...)` record schema with compiler-owned fields only.
///
/// WHAT: `name` and the remaining compiler-owned project fields are optional. An omitted name
///       defaults to the selected directory name. Version absence stays optional.
/// WHY: project settings and their publication through `@project` are compiler-owned.
fn compiler_project_record_schema() -> ConfigSchema {
    let mut schema = ConfigSchema::new("project record", UnknownFieldPolicy::Reject);
    let root = schema.root();

    schema
        .register_field(root, ConfigSchemaField::string("name"))
        .expect("project schema is under construction");
    schema
        .register_field(
            root,
            ConfigSchemaField::optional("version", ConfigFieldShape::String).configurable(),
        )
        .expect("project schema is under construction");
    schema
        .register_field(
            root,
            ConfigSchemaField::string_collection("package_libraries"),
        )
        .expect("project schema is under construction");
    schema
        .register_field(
            root,
            ConfigSchemaField::optional("author", ConfigFieldShape::String).configurable(),
        )
        .expect("project schema is under construction");
    schema
        .register_field(
            root,
            ConfigSchemaField::optional("license", ConfigFieldShape::String).configurable(),
        )
        .expect("project schema is under construction");
    // Keep the template-loop limit fixed-only: it controls compiler expansion work rather than
    // ordinary project metadata, so configuration must not alter compilation topology/resources.
    schema
        .register_field(
            root,
            ConfigSchemaField::fixed_scalar(
                "template_const_loop_iteration_limit",
                FixedScalar::I32,
            ),
        )
        .expect("project schema is under construction");
    // Const execution limits are compiler controls, so they stay fixed-only and bounded.
    for name in ["const_work_limit", "const_memory_limit_mb"] {
        schema
            .register_field(
                root,
                ConfigSchemaField::fixed_scalar(name, FixedScalar::I32),
            )
            .expect("project schema is under construction");
    }
    // Diagnostic limits are compiler controls, so they stay fixed-only like the loop limit.
    // No schema default: an omitted setting must stay distinguishable from an authored `none`.
    schema
        .register_field(
            root,
            ConfigSchemaField::optional(
                "max_errors_per_module",
                ConfigFieldShape::FixedScalar(FixedScalar::I32),
            ),
        )
        .expect("project schema is under construction");
    schema
        .register_field(
            root,
            ConfigSchemaField::optional(
                "max_errors_per_project",
                ConfigFieldShape::FixedScalar(FixedScalar::I32),
            ),
        )
        .expect("project schema is under construction");
    schema
        .validate_and_freeze()
        .expect("project schema is valid");
    schema
}
