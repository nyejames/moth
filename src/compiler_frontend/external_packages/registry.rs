//! External package registry and lookup APIs.
//!
//! WHAT: owns all registered virtual packages and provides resolution from package-scoped
//! paths to stable IDs, and from stable IDs to definitions.
//! WHY: the frontend needs one canonical source for external symbol metadata. Keeping
//! registration and lookup in one place ensures consistency between the package surface maps,
//! the ID-indexed maps, and the prelude.
use crate::builder_surface::core_packages::OfficialBinding;
use crate::builder_surface::core_packages::scalar_files::{NumericKernel, ScalarWatAdapter};
use crate::builder_surface::{PackageBacking, PackageOrigin};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::generic_parameters::NumericFamily;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use moth_lexical::numeric::{decimal::NumberScale, fixed_scalar::FixedScalar};

use super::abi::{ExternalAccessKind, ExternalReturnAlias};
use super::definitions::{
    ExternalConstantDef, ExternalFunctionDef, ExternalFunctionReturnContract, ExternalFunctionSpec,
    ExternalNumericContract, ExternalPackage, ExternalSuspension, ExternalTypeDef,
    ExternalTypeSpec, PackageAccess,
};
use super::ids::{
    CanonicalBindingSymbolIdentity, CanonicalScalarBindingInstanceIdentity, ExternalConstantId,
    ExternalFunctionId, ExternalPackageId, ExternalSymbolCategory, ExternalSymbolId,
    ExternalTypeId,
};
use super::scalar_bindings::is_privileged_scalar_type;
use super::{
    ExternalJsLowering, ExternalSymbolPath, ExternalSymbolPathError, ScalarBindingContract,
    ScalarBindingTarget, ScalarJsAdapter, ScalarJsImplementation, ScalarPhysicalIdentity,
    ScalarWasmProjection,
};
use super::{NumericInstanceId, SCALAR_ADAPTER_VERSION, ScalarMappings, UnmappedScalarId};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::{Arc, LazyLock, OnceLock};

/// Atomic reverse-identity record for one registered external symbol.
///
/// WHAT: carries the build-local owning package handle plus the owned structured symbol path
/// for a single `ExternalTypeId`. The stable identity exposed to callers remains the package
/// path plus symbol path; this record never surfaces the build-local `ExternalPackageId`.
/// WHY: a single atomic record makes duplicate-ExternalTypeId rejection and clone consistency
/// one ownership decision instead of two parallel maps (`type_package_by_id` and
/// `type_symbol_path_by_id`) that could disagree if one insert succeeded and the other failed.
/// `resolve_type_package_and_symbol_path` reads through this record and the package table in O(1)
/// without scanning the package surface map.
#[derive(Debug, Clone)]
struct ExternalSymbolReverseIdentity {
    package_id: ExternalPackageId,
    symbol_path: ExternalSymbolPath,
}

/// Match between a dependency path and the longest registered external package prefix.
///
/// WHAT: records the package that matched plus how many dependency-path components belong to it.
/// WHY: dependency clauses, namespace bindings, and Stage 0 discovery all need the same
///      package-prefix rule before they decide how to handle any remaining symbol components.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExternalPackagePathMatch {
    pub(crate) package_path: String,
    pub(crate) package_id: ExternalPackageId,
    pub(crate) matched_component_count: usize,
}

/// Why an external registration was refused.
///
/// Descriptor admission rejects invalid paths and signatures separately from reserved or
/// occupied identities and inconsistent registry state. Owning boundaries can classify
/// caller-defined descriptors without disguising internal registration failures.
#[derive(Debug)]
pub enum ExternalRegistrationError {
    /// A package path, symbol path or signature violates descriptor admission rules.
    InvalidDefinition(String),
    /// A reserved or occupied identity, or a registry invariant, prevented registration.
    Infrastructure(InfrastructureFailure),
}

impl From<InfrastructureFailure> for ExternalRegistrationError {
    fn from(failure: InfrastructureFailure) -> Self {
        Self::Infrastructure(failure)
    }
}

#[derive(Debug, Clone)]
struct ScalarBindingDeclaration {
    identity: Arc<CanonicalBindingSymbolIdentity>,
    instance_ids: FxHashMap<Arc<[NumericScalar]>, ExternalFunctionId>,
    numeric: Option<Arc<NumericInstances>>,
}

#[derive(Debug, Clone)]
struct ScalarBindingInstance {
    declaration: ExternalFunctionId,
    identity: CanonicalScalarBindingInstanceIdentity,
    js: Option<ScalarJsImplementation>,
    wasm: Option<ScalarWasmProjection>,
    asset: Option<ScalarWatAdapter>,
}

#[derive(Debug)]
struct NumericInstance {
    binding: ScalarBindingInstance,
    function: ExternalFunctionDef,
}

type InstanceCell = OnceLock<Box<NumericInstance>>;

/// Registry clones share the immutable declarations and their completed definitions.
/// Fixed operands do not allocate the decimal table. Each populated cell owns one exact
/// signature, and its address stays stable while other scales are being completed.
#[derive(Debug)]
struct NumericInstances {
    kernel: NumericKernel,
    fixed: [InstanceCell; FixedScalar::ALL.len()],
    decimals: LazyLock<Box<[InstanceCell]>>,
}

impl NumericInstances {
    fn cell(&self, scalar: NumericScalar) -> &InstanceCell {
        match scalar {
            NumericScalar::Fixed(scalar) => &self.fixed[scalar as usize],
            NumericScalar::Number(scale) => &self.decimals[scale.get() as usize],
        }
    }
}

#[derive(Debug, Default)]
pub struct ExternalPackageRegistry {
    packages: FxHashMap<ExternalPackageId, ExternalPackage>,
    /// Path-to-ID index so package lookup by readable dependency path still works.
    package_id_by_path: FxHashMap<String, ExternalPackageId>,
    functions_by_id: FxHashMap<ExternalFunctionId, ExternalFunctionDef>,
    // Private tuples share the ordinary function/ID lane but never enter package surface maps.
    scalar_declarations: FxHashMap<ExternalFunctionId, ScalarBindingDeclaration>,
    scalar_instances: FxHashMap<ExternalFunctionId, ScalarBindingInstance>,
    types_by_id: FxHashMap<ExternalTypeId, ExternalTypeDef>,
    constants_by_id: FxHashMap<ExternalConstantId, ExternalConstantDef>,
    /// Atomic reverse identities for functions, types and constants.
    function_reverse_identity_by_id: FxHashMap<ExternalFunctionId, ExternalSymbolReverseIdentity>,
    /// Atomic reverse-identity lookup: type ID -> owning package handle plus symbol path.
    ///
    /// WHAT: one record keyed by `ExternalTypeId` carrying the build-local package handle and
    /// the owned structured symbol path. The stable identity exposed to callers is derived from
    /// this record and the package table, never from the build-local IDs directly.
    /// WHY: `ExternalTypeDef` stores its package ID, but the canonical identity must not embed
    /// the build-local `ExternalPackageId` or `ExternalTypeId`. One atomic record keeps the
    /// registry as the single owner of type reverse identity, makes duplicate-ExternalTypeId
    /// rejection mutation-free and keeps clone consistency in one place.
    type_reverse_identity_by_id: FxHashMap<ExternalTypeId, ExternalSymbolReverseIdentity>,
    constant_reverse_identity_by_id: FxHashMap<ExternalConstantId, ExternalSymbolReverseIdentity>,
    /// Prelude symbols that are implicitly bound into every module.
    /// Bare-name lookup is only valid for the prelude.
    prelude_symbols_by_name: FxHashMap<&'static str, ExternalSymbolId>,
    /// Prelude namespace aliases that expose an external package surface under a
    /// bare name without an explicit dependency clause.
    ///
    /// WHAT: maps the local alias name to the target external package path (e.g.
    ///       `io` -> `@core/io`). The binding environment resolves collisions with
    ///       same-file declarations and explicit dependencies before injecting the record.
    /// WHY: keeps the prelude namespace model in the registry alongside the
    ///      existing prelude symbol model, so header preparation owns both.
    prelude_namespace_aliases_by_name: FxHashMap<&'static str, &'static str>,
    /// Counter for package IDs.
    next_package_id: u32,
    /// Counter for dynamically assigned synthetic IDs.
    next_synthetic_id: u32,
}

impl Clone for ExternalPackageRegistry {
    fn clone(&self) -> Self {
        increment_frontend_counter(FrontendCounter::ExternalPackageRegistryCloneCount);
        Self {
            packages: self.packages.clone(),
            package_id_by_path: self.package_id_by_path.clone(),
            functions_by_id: self.functions_by_id.clone(),
            scalar_declarations: self.scalar_declarations.clone(),
            scalar_instances: self.scalar_instances.clone(),
            types_by_id: self.types_by_id.clone(),
            constants_by_id: self.constants_by_id.clone(),
            function_reverse_identity_by_id: self.function_reverse_identity_by_id.clone(),
            type_reverse_identity_by_id: self.type_reverse_identity_by_id.clone(),
            constant_reverse_identity_by_id: self.constant_reverse_identity_by_id.clone(),
            prelude_symbols_by_name: self.prelude_symbols_by_name.clone(),
            prelude_namespace_aliases_by_name: self.prelude_namespace_aliases_by_name.clone(),
            next_package_id: self.next_package_id,
            next_synthetic_id: self.next_synthetic_id,
        }
    }
}

/// Sparse semantic instances owned by a single type environment. A registered mapping
/// already owns its concrete definition. Only missing tuples need local storage.
#[derive(Debug, Default, Clone)]
pub(crate) struct UnmappedScalarInstances {
    by_declaration: FxHashMap<u32, FxHashMap<Arc<[NumericScalar]>, u32>>,
    rows: Vec<(CanonicalScalarBindingInstanceIdentity, ExternalFunctionDef)>,
}

impl ExternalPackageRegistry {
    /// Builds the builtin external package registry used by normal frontend compilation.
    pub fn new() -> Self {
        super::build_builtin_registry()
    }

    /// Attaches test packages to this registry for integration-test coverage.
    pub fn with_test_packages_for_integration(mut self) -> Self {
        super::packages::test_packages::register_test_packages_for_integration(&mut self);
        crate::builder_surface::core_packages::register_test_scalar_packages(&mut self);
        self
    }

    // ------------------------------------------------------------------
    // Package registration
    // ------------------------------------------------------------------

    /// Registers a new virtual package in the registry, assigning a stable package ID.
    ///
    /// WHAT: creates the owned package identity and path-to-ID index entry.
    /// The registry always constructs `PackageMetadata::binding(origin)` so a
    /// `MothSource`-backed package is unrepresentable through this API.
    /// WHY: built-in packages and later dynamic provider results must flow through the
    /// same identity path.
    pub fn register_package(
        &mut self,
        path: impl Into<String>,
        origin: crate::builder_surface::PackageOrigin,
    ) -> Result<ExternalPackageId, ExternalRegistrationError> {
        self.register_package_with_metadata(
            path,
            crate::builder_surface::PackageMetadata::binding(origin),
            PackageAccess::Virtual,
        )
    }

    pub(crate) fn register_file_provider(
        &mut self,
        path: impl Into<String>,
    ) -> Result<ExternalPackageId, ExternalRegistrationError> {
        self.register_package_with_metadata(
            path,
            crate::builder_surface::PackageMetadata::binding(PackageOrigin::ProjectLocal),
            PackageAccess::FileProvider,
        )
    }

    /// Publish a function-only provider surface atomically. Undo only this new package's
    /// insertions on failure; cloning the entire build registry would also copy unrelated
    /// packages and concrete mappings for every imported file.
    pub(crate) fn register_provider_functions(
        &mut self,
        path: String,
        functions: impl ExactSizeIterator<Item = ExternalFunctionSpec>,
    ) -> Result<(ExternalPackageId, Vec<ExternalFunctionId>), ExternalRegistrationError> {
        let next_package = self.next_package_id;
        let next_function = self.next_synthetic_id;
        let package_id = self.register_file_provider(path)?;
        let mut ids = Vec::with_capacity(functions.len());
        for function in functions {
            match self.register_external_function(package_id, function) {
                Ok(id) => ids.push(id),
                Err(error) => {
                    let package = self
                        .packages
                        .remove(&package_id)
                        .expect("new provider package");
                    self.package_id_by_path.remove(&package.path);
                    for id in ids {
                        self.functions_by_id.remove(&id);
                        self.function_reverse_identity_by_id.remove(&id);
                    }
                    self.next_package_id = next_package;
                    self.next_synthetic_id = next_function;
                    return Err(error);
                }
            }
        }
        Ok((package_id, ids))
    }

    /// Registers a compiler-owned package that no source dependency clause may name.
    ///
    /// WHAT: keeps the package registered for compiler-owned syntax while marking it implicit
    ///       for source binding.
    /// WHY: collection receiver methods resolve `@core/collections` directly, but an authored
    ///      dependency clause has no source-visible surface to bind.
    pub(crate) fn register_implicit_package(
        &mut self,
        path: impl Into<String>,
        origin: crate::builder_surface::PackageOrigin,
    ) -> Result<ExternalPackageId, ExternalRegistrationError> {
        self.register_package_with_metadata(
            path,
            crate::builder_surface::PackageMetadata::binding(origin),
            PackageAccess::Implicit,
        )
    }

    /// Registers a package whose implementation the native host provides.
    ///
    /// WHAT: the registration path for the builder SDK's host packages.
    /// WHY: host requirement production must name exactly the bindings a native Rust host
    /// implements. The backing keeps those packages distinguishable from backend-provided binding
    /// packages that share the `Builder` origin, such as a first-party JavaScript package.
    pub(crate) fn register_host_package(
        &mut self,
        path: impl Into<String>,
        origin: crate::builder_surface::PackageOrigin,
    ) -> Result<ExternalPackageId, ExternalRegistrationError> {
        self.register_package_with_metadata(
            path,
            crate::builder_surface::PackageMetadata::host_binding(origin),
            PackageAccess::Virtual,
        )
    }

    fn register_package_with_metadata(
        &mut self,
        path: impl Into<String>,
        metadata: crate::builder_surface::PackageMetadata,
        access: PackageAccess,
    ) -> Result<ExternalPackageId, ExternalRegistrationError> {
        let path = path.into();
        let origin = metadata.origin;
        let Some(path_without_introducer) = path.strip_prefix('@') else {
            return Err(ExternalRegistrationError::InvalidDefinition(format!(
                "External package '{path}' must start with '@'."
            )));
        };
        if let Err(reason) = crate::builder_surface::package_metadata::validate_package_path(
            path_without_introducer,
            origin,
        ) {
            return Err(ExternalRegistrationError::InvalidDefinition(format!(
                "External package '{path}' {reason}."
            )));
        }
        if self.package_id_by_path.keys().any(|registered| {
            crate::builder_surface::package_metadata::package_paths_overlap(registered, &path)
        }) {
            return Err(ExternalRegistrationError::Infrastructure(
                InfrastructureFailure::internal(
                    CompilerStage::DependencyResolution,
                    format!(
                        "External package '{}' overlaps an already registered package.",
                        path
                    ),
                ),
            ));
        }
        let id = ExternalPackageId(self.next_package_id);
        self.next_package_id += 1;
        let package = ExternalPackage::new(id, path.clone(), metadata, access);
        self.packages.insert(id, package);
        self.package_id_by_path.insert(path, id);
        Ok(id)
    }

    // ------------------------------------------------------------------
    // Function registration
    // ------------------------------------------------------------------

    /// Accept ordinary descriptors, including copies of existing definitions, without ever
    /// transferring the original implementation's authority.
    pub fn register_function_at_path(
        &mut self,
        package_id: ExternalPackageId,
        path: ExternalSymbolPath,
        id: ExternalFunctionId,
        function: ExternalFunctionDef,
    ) -> Result<(), ExternalRegistrationError> {
        self.insert_function(package_id, path, id, function, None)
    }

    /// The implementation owner supplies the complete definition, including its lowering,
    /// in one call. Fixed builtins also supply their structured path and stable ID.
    pub(crate) fn register_official_function(
        &mut self,
        authority: OfficialBinding,
        package_id: ExternalPackageId,
        builtin: Option<(ExternalFunctionId, ExternalSymbolPath)>,
        function: impl Into<ExternalFunctionDef>,
    ) -> Result<ExternalFunctionId, ExternalRegistrationError> {
        let function = function.into();
        let mut next_id = self.next_synthetic_id;
        let (id, path) = self.function_registration_identity(builtin, &function, &mut next_id)?;
        self.insert_function(package_id, path, id, function, Some(authority))?;
        self.next_synthetic_id = next_id;
        Ok(id)
    }

    /// Admits one trusted declaration and all exact mapping rows as a single transaction.
    /// No package surface, definition, reverse identity or cursor is changed during staging.
    pub(crate) fn register_official_scalar_function(
        &mut self,
        _authority: OfficialBinding,
        package_id: ExternalPackageId,
        builtin: Option<(ExternalFunctionId, ExternalSymbolPath)>,
        mut function: ExternalFunctionDef,
        limits: Vec<NumericFamily>,
        mappings: impl Into<ScalarMappings>,
    ) -> Result<ExternalFunctionId, ExternalRegistrationError> {
        let mut next_id = self.next_synthetic_id;
        let (id, path) = self.function_registration_identity(builtin, &function, &mut next_id)?;
        let package = self.function_registration_package(package_id, &path)?;
        self.check_function_identity(package_id, &package.path, &path, id)?;
        let invalid = |reason: &str| {
            ExternalRegistrationError::InvalidDefinition(format!(
                "Scalar function '{path}' in package '{}' {reason}.",
                package.path
            ))
        };
        if package.metadata.backing != PackageBacking::ExternalBinding
            || !matches!(
                package.metadata.origin,
                PackageOrigin::Core | PackageOrigin::Builder
            )
        {
            return Err(invalid(
                "requires a compiler-owned Core or Builder binding package",
            ));
        }

        function.name.clear();
        function.name.push_str(path.leaf());
        if !matches!(id, ExternalFunctionId::Synthetic(_)) {
            return Err(invalid("cannot replace a dedicated builtin operation"));
        }
        let contract = ScalarBindingContract::admit(&mut function, limits).map_err(invalid)?;
        let (mappings, numeric) = match mappings.into() {
            ScalarMappings::Exact(rows) => (rows, None),
            ScalarMappings::Numeric(kernel) => {
                contract
                    .validate_numeric_kernel(&function, kernel)
                    .map_err(invalid)?;
                (
                    Vec::new(),
                    Some(Arc::new(NumericInstances {
                        kernel,
                        fixed: Default::default(),
                        decimals: LazyLock::new(|| {
                            (0..=NumberScale::MAX).map(|_| OnceLock::new()).collect()
                        }),
                    })),
                )
            }
        };
        let mut tuples = FxHashSet::with_capacity_and_hasher(mappings.len(), Default::default());
        let mut concrete_functions = Vec::with_capacity(mappings.len());
        for row in &mappings {
            if !tuples.insert(row.arguments.as_slice()) {
                return Err(invalid(&format!(
                    "maps tuple {:?} more than once",
                    row.arguments
                )));
            }
            let concrete = contract
                .instantiate(&function, row)
                .map_err(|reason| invalid(&format!("mapping {:?} {reason}", row.arguments)))?;
            let instance_id = self.next_free_function_id(&mut next_id, Some(id))?;
            concrete_functions.push((instance_id, concrete));
        }
        drop(tuples);

        let identity = Arc::new(CanonicalBindingSymbolIdentity {
            package: StablePackageIdentity::binding(package.metadata.origin, &package.path),
            symbol_path: path.clone(),
            category: function_symbol_category(&function),
            scalar_contract: Some(Arc::new(contract)),
        });
        self.publish_function(package_id, path, id, function);
        let mut instance_ids =
            FxHashMap::with_capacity_and_hasher(mappings.len(), Default::default());
        for (row, (instance_id, concrete)) in mappings.into_iter().zip(concrete_functions) {
            let arguments: Arc<[NumericScalar]> = row.arguments.into();
            instance_ids.insert(arguments.clone(), instance_id);
            self.functions_by_id.insert(instance_id, concrete);
            self.scalar_instances.insert(
                instance_id,
                ScalarBindingInstance {
                    declaration: id,
                    identity: CanonicalScalarBindingInstanceIdentity {
                        declaration: identity.clone(),
                        arguments,
                    },
                    js: row.js,
                    wasm: row.wasm,
                    asset: None,
                },
            );
        }
        self.scalar_declarations.insert(
            id,
            ScalarBindingDeclaration {
                identity,
                instance_ids,
                numeric,
            },
        );
        self.next_synthetic_id = next_id;
        Ok(id)
    }

    fn function_registration_identity(
        &self,
        builtin: Option<(ExternalFunctionId, ExternalSymbolPath)>,
        function: &ExternalFunctionDef,
        next_id: &mut u32,
    ) -> Result<(ExternalFunctionId, ExternalSymbolPath), ExternalRegistrationError> {
        match builtin {
            Some(binding) => Ok(binding),
            None => {
                let path = one_component_symbol_path("function", &function.name)?;
                Ok((self.next_free_function_id(next_id, None)?, path))
            }
        }
    }

    fn next_free_function_id(
        &self,
        next_id: &mut u32,
        reserved: Option<ExternalFunctionId>,
    ) -> Result<ExternalFunctionId, InfrastructureFailure> {
        loop {
            let id = ExternalFunctionId::Synthetic(*next_id);
            *next_id = next_id.checked_add(1).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::DependencyResolution,
                    "External function ID space is exhausted.",
                )
            })?;
            if Some(id) != reserved && !self.functions_by_id.contains_key(&id) {
                return Ok(id);
            }
        }
    }

    fn insert_function(
        &mut self,
        package_id: ExternalPackageId,
        path: ExternalSymbolPath,
        id: ExternalFunctionId,
        mut function: ExternalFunctionDef,
        authority: Option<OfficialBinding>,
    ) -> Result<(), ExternalRegistrationError> {
        let package = self.function_registration_package(package_id, &path)?;
        let package_path_str = &package.path;

        if let Some(ExternalJsLowering::RuntimeFunction(name)) = &function.lowerings.js
            && !super::is_plain_js_identifier(name)
        {
            return Err(ExternalRegistrationError::InvalidDefinition(format!(
                "External function '{path}' in package '{package_path_str}' needs a plain JavaScript runtime helper name."
            )));
        }

        // Even official ordinary functions cannot claim the scalar profile through a descriptor.
        // Its semantic slots and adapters are admitted only as one validated mapping.
        if function
            .parameters
            .iter()
            .any(|parameter| is_privileged_scalar_type(&parameter.language_type))
            || function.return_contract.ordinary().is_some_and(|returns| {
                returns
                    .success
                    .iter()
                    .any(|slot| is_privileged_scalar_type(&slot.value_type))
                    || returns.error.is_some_and(is_privileged_scalar_type)
            })
            || function
                .lowerings
                .js
                .as_ref()
                .is_some_and(ScalarJsAdapter::references_private_helper)
        {
            return Err(ExternalRegistrationError::InvalidDefinition(format!(
                "External function '{path}' in package '{package_path_str}' requires official scalar registration for its signature or adapter."
            )));
        }

        if let Some(op) = function.const_eval {
            let valid_registration = package.metadata.origin
                == crate::builder_surface::PackageOrigin::Core
                && function
                    .parameters
                    .iter()
                    .all(|parameter| parameter.access_kind == ExternalAccessKind::Shared)
                && match &function.return_contract {
                    ExternalFunctionReturnContract::Returns { success, error } => {
                        error.is_none()
                            && success
                                .iter()
                                .all(|slot| matches!(&slot.alias, ExternalReturnAlias::Fresh))
                            && op.matches_signature(&function.parameters, success)
                    }
                    ExternalFunctionReturnContract::Never => false,
                };
            if !valid_registration {
                return Err(ExternalRegistrationError::Infrastructure(
                    InfrastructureFailure::internal(
                        CompilerStage::DependencyResolution,
                        format!(
                            "Invalid trusted external constant-evaluation registration for '{}' in package '{}': {:?} does not match its Core signature (compiler bug).",
                            path.display_text(),
                            package_path_str,
                            op
                        ),
                    ),
                ));
            }
        }

        // The authority belongs to this registration, never to the cloneable definition.
        // Host descriptors and external modules do not pin the implementation being called.
        let supplies_evidence = function.numeric_contract != ExternalNumericContract::Unknown
            || function.suspension != ExternalSuspension::Unknown;
        if supplies_evidence
            && (authority.is_none()
                || package.metadata.backing
                    != crate::builder_surface::PackageBacking::ExternalBinding
                || matches!(
                    function.lowerings.js,
                    Some(super::ExternalJsLowering::ExternalModuleExport { .. })
                ))
        {
            return Err(ExternalRegistrationError::Infrastructure(
                InfrastructureFailure::internal(
                    CompilerStage::DependencyResolution,
                    format!(
                        "Constraint evidence for '{}' in package '{}' requires official registration with a compiler-owned adapter.",
                        path.display_text(),
                        package_path_str
                    ),
                ),
            ));
        }

        if let ExternalNumericContract::Trusted(contract) = function.numeric_contract
            && contract.may_fail
            && !function.return_contract.is_fallible()
        {
            return Err(ExternalRegistrationError::Infrastructure(
                InfrastructureFailure::internal(
                    CompilerStage::DependencyResolution,
                    format!(
                        "Official function '{}' in package '{}' requires a fallible return contract for may_fail.",
                        path.display_text(),
                        package_path_str
                    ),
                ),
            ));
        }

        if function.suspension != ExternalSuspension::Unknown
            && package.metadata.origin != crate::builder_surface::PackageOrigin::Core
        {
            return Err(ExternalRegistrationError::Infrastructure(
                InfrastructureFailure::internal(
                    CompilerStage::DependencyResolution,
                    format!(
                        "Invalid external suspension registration for '{}' in package '{}': Core origin is required (compiler bug).",
                        path.display_text(),
                        package_path_str
                    ),
                ),
            ));
        }

        if let Err(reason) = validate_signature_slots(&function) {
            return Err(ExternalRegistrationError::InvalidDefinition(format!(
                "External function '{}' in package '{}' {reason}.",
                path.display_text(),
                package_path_str
            )));
        }

        self.check_function_identity(package_id, package_path_str, &path, id)?;
        function.name.clear();
        function.name.push_str(path.leaf());
        self.publish_function(package_id, path, id, function);
        Ok(())
    }

    fn function_registration_package(
        &self,
        package_id: ExternalPackageId,
        path: &ExternalSymbolPath,
    ) -> Result<&ExternalPackage, InfrastructureFailure> {
        self.packages.get(&package_id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::DependencyResolution,
                format!("Cannot register function '{path}' in unknown package '{package_id:?}'."),
            )
        })
    }

    fn check_function_identity(
        &self,
        package_id: ExternalPackageId,
        package_path: &str,
        path: &ExternalSymbolPath,
        id: ExternalFunctionId,
    ) -> Result<(), ExternalRegistrationError> {
        if id.registry_id() != id {
            return Err(ExternalRegistrationError::InvalidDefinition(
                "A scalar instance cannot be registered as a declaration".into(),
            ));
        }
        self.reject_duplicate_path(package_path, package_id, path, path.leaf(), "host function")?;
        if let Some(existing_identity) = self.function_reverse_identity(id) {
            return Err(self.duplicate_symbol_id_error(
                "function",
                id,
                existing_identity,
                package_path,
                path,
            ));
        }
        Ok(())
    }

    fn publish_function(
        &mut self,
        package_id: ExternalPackageId,
        path: ExternalSymbolPath,
        id: ExternalFunctionId,
        function: ExternalFunctionDef,
    ) {
        let package = self
            .packages
            .get_mut(&package_id)
            .expect("package that was just looked up disappeared during function registration");
        package.function_ids.insert(path.clone(), id);
        self.functions_by_id.insert(id, function);
        self.function_reverse_identity_by_id.insert(
            id,
            ExternalSymbolReverseIdentity {
                package_id,
                symbol_path: path,
            },
        );
    }

    /// Registers an external function within a specific package using its leaf name as a
    /// one-component path.
    ///
    /// WHAT: convenience wrapper for the common case where the package symbol has no namespace.
    /// WHY: keeps ordinary provider registrations readable.
    pub fn register_function_in_package(
        &mut self,
        package_id: ExternalPackageId,
        id: ExternalFunctionId,
        function: ExternalFunctionDef,
    ) -> Result<(), ExternalRegistrationError> {
        let path = one_component_symbol_path("function", &function.name)?;
        self.register_function_at_path(package_id, path, id, function)
    }

    // ------------------------------------------------------------------
    // Type registration
    // ------------------------------------------------------------------

    /// Registers an external type at a structured path within a specific package.
    pub fn register_type_at_path(
        &mut self,
        package_id: ExternalPackageId,
        path: ExternalSymbolPath,
        id: ExternalTypeId,
        mut type_def: ExternalTypeDef,
    ) -> Result<(), ExternalRegistrationError> {
        let package_path_str = self
            .packages
            .get(&package_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::DependencyResolution,
                    format!(
                        "Cannot register type '{}' in unknown package '{:?}'.",
                        path.display_text(),
                        package_id
                    ),
                )
            })?
            .path
            .clone();

        // Ensure the definition's leaf name matches the path leaf. This keeps the ID-indexed
        // definition consistent with the package surface map.
        type_def.name = path.leaf().to_owned();
        type_def.package_id = package_id;

        self.reject_duplicate_path(&package_path_str, package_id, &path, &type_def.name, "type")?;

        // Reject a duplicate ExternalTypeId before mutating any registry state. A type already
        // registered at one path must not be re-registered at another; the failure leaves the
        // original type definition, package surface and reverse identity untouched.
        if let Some(existing_identity) = self.type_reverse_identity_by_id.get(&id) {
            let existing_package_path = self
                .packages
                .get(&existing_identity.package_id)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(CompilerStage::DependencyResolution, format!(
                        "External type id {id:?} has reverse identity for missing package {:?}.",
                        existing_identity.package_id
                    ))
                })?
                .path
                .as_str();
            return Err(ExternalRegistrationError::Infrastructure(
                InfrastructureFailure::internal(
                    CompilerStage::DependencyResolution,
                    format!(
                        "External type id {:?} is already registered as '{}.{}'; it cannot be reused as \
                 '{}.{}'.",
                        id,
                        existing_package_path,
                        existing_identity.symbol_path,
                        package_path_str,
                        path
                    ),
                ),
            ));
        }

        let package = self
            .packages
            .get_mut(&package_id)
            .expect("package that was just looked up disappeared during type registration");
        package.type_ids.insert(path.clone(), id);
        self.types_by_id.insert(id, type_def);
        self.type_reverse_identity_by_id.insert(
            id,
            ExternalSymbolReverseIdentity {
                package_id,
                symbol_path: path,
            },
        );
        Ok(())
    }

    /// Registers an external type within a specific package using its leaf name as a
    /// one-component path.
    pub fn register_type_in_package(
        &mut self,
        package_id: ExternalPackageId,
        id: ExternalTypeId,
        type_def: ExternalTypeDef,
    ) -> Result<(), ExternalRegistrationError> {
        let path = one_component_symbol_path("type", &type_def.name)?;
        self.register_type_at_path(package_id, path, id, type_def)
    }

    // ------------------------------------------------------------------
    // Constant registration
    // ------------------------------------------------------------------

    /// Registers an external constant at a structured path within a specific package.
    pub fn register_constant_at_path(
        &mut self,
        package_id: ExternalPackageId,
        path: ExternalSymbolPath,
        id: ExternalConstantId,
        mut constant: ExternalConstantDef,
    ) -> Result<(), ExternalRegistrationError> {
        let package_path_str = self
            .packages
            .get(&package_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::DependencyResolution,
                    format!(
                        "Cannot register constant '{}' in unknown package '{:?}'.",
                        path.display_text(),
                        package_id
                    ),
                )
            })?
            .path
            .clone();

        constant.name = path.leaf().to_owned();

        if is_privileged_scalar_type(&constant.data_type) {
            return Err(ExternalRegistrationError::InvalidDefinition(format!(
                "External constant '{path}' in package '{package_path_str}' cannot use a privileged scalar signature."
            )));
        }
        if !constant.value.matches_signature_type(&constant.data_type) {
            return Err(ExternalRegistrationError::Infrastructure(
                InfrastructureFailure::internal(
                    CompilerStage::DependencyResolution,
                    format!(
                        "External constant '{}' declares semantic type {:?} incompatible with payload {:?}.",
                        constant.name, constant.data_type, constant.value
                    ),
                ),
            ));
        }

        self.reject_duplicate_path(
            &package_path_str,
            package_id,
            &path,
            &constant.name,
            "constant",
        )?;

        if let Some(existing_identity) = self.constant_reverse_identity_by_id.get(&id) {
            return Err(self.duplicate_symbol_id_error(
                "constant",
                id,
                existing_identity,
                &package_path_str,
                &path,
            ));
        }

        let package = self
            .packages
            .get_mut(&package_id)
            .expect("package that was just looked up disappeared during constant registration");
        package.constant_ids.insert(path.clone(), id);
        self.constants_by_id.insert(id, constant);
        self.constant_reverse_identity_by_id.insert(
            id,
            ExternalSymbolReverseIdentity {
                package_id,
                symbol_path: path,
            },
        );
        Ok(())
    }

    /// Registers an external constant within a specific package using its leaf name as a
    /// one-component path.
    pub fn register_constant_in_package(
        &mut self,
        package_id: ExternalPackageId,
        id: ExternalConstantId,
        constant: ExternalConstantDef,
    ) -> Result<(), ExternalRegistrationError> {
        let path = one_component_symbol_path("constant", &constant.name)?;
        self.register_constant_at_path(package_id, path, id, constant)
    }

    // ------------------------------------------------------------------
    // Cross-kind duplicate detection
    // ------------------------------------------------------------------

    /// Rejects a symbol path that is already occupied by any kind of symbol in the package.
    ///
    /// WHAT: a single namespace slot cannot hold a function, type, and constant with the same
    /// path, because namespace records would be ambiguous.
    /// WHY: pushing this check into the registry keeps the package surface consistent and lets
    /// tests and later phases rely on the invariant.
    fn reject_duplicate_path(
        &self,
        package_path: &str,
        package_id: ExternalPackageId,
        path: &ExternalSymbolPath,
        symbol_name: &str,
        kind: &str,
    ) -> Result<(), InfrastructureFailure> {
        if self.has_symbol_at_path(package_id, path) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::DependencyResolution,
                format!(
                    "External {} '{}' at path '{}' in package '{}' collides with another symbol at the same namespace slot.",
                    kind,
                    symbol_name,
                    path.display_text(),
                    package_path
                ),
            ));
        }
        Ok(())
    }

    fn duplicate_symbol_id_error(
        &self,
        category: &str,
        id: impl std::fmt::Debug,
        existing_identity: &ExternalSymbolReverseIdentity,
        new_package_path: &str,
        new_symbol_path: &ExternalSymbolPath,
    ) -> ExternalRegistrationError {
        let existing_package_path = self
            .packages
            .get(&existing_identity.package_id)
            .map(|package| package.path.as_str())
            .unwrap_or("<missing-package>");

        ExternalRegistrationError::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::DependencyResolution,
            format!(
                "External {category} id {id:?} is already registered as \
             '{existing_package_path}.{}'; it cannot be reused as \
             '{new_package_path}.{new_symbol_path}'.",
                existing_identity.symbol_path,
            ),
        ))
    }

    /// Returns true if any symbol (function, type, or constant) is registered at the path.
    pub fn has_symbol_at_path(
        &self,
        package_id: ExternalPackageId,
        path: &ExternalSymbolPath,
    ) -> bool {
        self.packages.get(&package_id).is_some_and(|package| {
            package.function_ids.contains_key(path)
                || package.type_ids.contains_key(path)
                || package.constant_ids.contains_key(path)
        })
    }

    // ------------------------------------------------------------------
    // Prelude
    // ------------------------------------------------------------------

    /// Registers a prelude symbol that is implicitly bound into every module.
    // Kept covered by registry tests while the current builtin prelude only exposes namespace
    // aliases; the binding environment still owns both prelude-symbol and prelude-namespace paths.
    #[allow(dead_code)]
    pub(crate) fn register_prelude_symbol(
        &mut self,
        public_name: &'static str,
        symbol_id: ExternalSymbolId,
    ) -> Result<(), InfrastructureFailure> {
        if matches!(symbol_id, ExternalSymbolId::Function(id) if self.scalar_instances.contains_key(&id) || id.registry_id() != id)
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::DependencyResolution,
                format!("Prelude symbol '{public_name}' cannot expose a private scalar tuple."),
            ));
        }
        if self.prelude_symbols_by_name.contains_key(public_name) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::DependencyResolution,
                format!("Prelude symbol '{}' is already registered.", public_name),
            ));
        }
        if self
            .prelude_namespace_aliases_by_name
            .contains_key(public_name)
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::DependencyResolution,
                format!(
                    "Prelude symbol '{}' collides with an existing prelude namespace alias.",
                    public_name
                ),
            ));
        }
        self.prelude_symbols_by_name.insert(public_name, symbol_id);
        Ok(())
    }

    /// Registers a prelude namespace alias that exposes an external package under a
    /// bare name without an explicit dependency clause.
    ///
    /// WHAT: adds `local_name` to every module's visible namespace records, backed by
    ///       the same recursive external package record as `@package`.
    /// WHY: keeps the registry as the single owner of prelude surface metadata.
    ///
    pub(crate) fn register_prelude_namespace_alias(
        &mut self,
        local_name: &'static str,
        package_path: &'static str,
    ) -> Result<(), InfrastructureFailure> {
        if self
            .prelude_namespace_aliases_by_name
            .contains_key(local_name)
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::DependencyResolution,
                format!(
                    "Prelude namespace alias '{}' is already registered.",
                    local_name
                ),
            ));
        }
        if self.prelude_symbols_by_name.contains_key(local_name) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::DependencyResolution,
                format!(
                    "Prelude namespace alias '{}' collides with an existing prelude symbol.",
                    local_name
                ),
            ));
        }
        self.prelude_namespace_aliases_by_name
            .insert(local_name, package_path);
        Ok(())
    }

    // ------------------------------------------------------------------
    // Lookup by stable ID (always safe, no visibility involved)
    // ------------------------------------------------------------------

    /// Declaration-level effect, access and lowering facts. For exact slots use `resolved_function`.
    pub fn get_function_by_id(&self, id: ExternalFunctionId) -> Option<&ExternalFunctionDef> {
        if let ExternalFunctionId::NumericInstance(key) = id {
            return Some(&self.numeric_instance(key)?.function);
        }
        self.functions_by_id.get(&id.registry_id())
    }

    /// Only declarations expose limits. Completed tuples are ordinary concrete call targets.
    pub(crate) fn scalar_limits(
        &self,
        declaration: ExternalFunctionId,
    ) -> Option<&[NumericFamily]> {
        let declaration = self.scalar_declarations.get(&declaration)?;
        let contract = declaration.identity.scalar_contract.as_deref()?;
        Some(&contract.limits)
    }

    /// Physical lookup is partial: lack of a mapping never changes inferred types.
    pub(crate) fn scalar_instance_id(
        &self,
        declaration: ExternalFunctionId,
        arguments: &[NumericScalar],
    ) -> Option<ExternalFunctionId> {
        let binding = self.scalar_declarations.get(&declaration)?;
        if binding.numeric.is_some() {
            let (ExternalFunctionId::Synthetic(declaration), &[scalar]) = (declaration, arguments)
            else {
                return None;
            };
            return NumericFamily::Numeric.contains(scalar).then_some(
                ExternalFunctionId::NumericInstance(NumericInstanceId {
                    declaration,
                    scalar,
                }),
            );
        }
        binding.instance_ids.get(arguments).copied()
    }

    fn numeric_instance(&self, key: NumericInstanceId) -> Option<&NumericInstance> {
        let declaration = ExternalFunctionId::Synthetic(key.declaration);
        let binding = self.scalar_declarations.get(&declaration)?;
        let family = binding.numeric.as_ref()?;
        Some(family.cell(key.scalar).get_or_init(|| {
            let fixed = match key.scalar {
                NumericScalar::Fixed(scalar) => Some(scalar),
                NumericScalar::Number(_) => None,
            };
            let implementation = ScalarJsImplementation {
                adapter: family.kernel.js(fixed),
                version: SCALAR_ADAPTER_VERSION,
            };
            let mut function = ScalarBindingContract::substitute(
                &self.functions_by_id[&declaration],
                &[key.scalar],
            );
            function.lowerings.js = Some(implementation.lowering());
            Box::new(NumericInstance {
                function,
                binding: ScalarBindingInstance {
                    declaration,
                    identity: CanonicalScalarBindingInstanceIdentity {
                        declaration: Arc::clone(&binding.identity),
                        arguments: Arc::from([key.scalar]),
                    },
                    js: Some(implementation),
                    wasm: None,
                    asset: fixed.and_then(|scalar| ScalarWatAdapter::new(family.kernel, scalar)),
                },
            })
        }))
    }

    fn scalar_instance(&self, id: ExternalFunctionId) -> Option<&ScalarBindingInstance> {
        match id {
            ExternalFunctionId::NumericInstance(key) => Some(&self.numeric_instance(key)?.binding),
            _ => self.scalar_instances.get(&id),
        }
    }

    /// Resolve an already inferred tuple. Unsupported calls still need a concrete HIR
    /// contract and must remain distinguishable until reachability is final.
    pub(crate) fn resolve_scalar_call(
        &self,
        declaration: ExternalFunctionId,
        arguments: &[NumericScalar],
        types: &mut TypeEnvironment,
    ) -> ExternalFunctionId {
        if let Some(id) = self.scalar_instance_id(declaration, arguments) {
            return id;
        }
        let ExternalFunctionId::Synthetic(key) = declaration else {
            unreachable!("scalar declarations use registry-local IDs")
        };
        let store = types.unmapped_scalars.get_or_insert_with(Default::default);
        let index_by_tuple = store.by_declaration.entry(key).or_default();
        let index = if let Some(&index) = index_by_tuple.get(arguments) {
            index
        } else {
            let identity = CanonicalScalarBindingInstanceIdentity {
                declaration: self.scalar_declarations[&declaration].identity.clone(),
                arguments: arguments.into(),
            };
            let index = u32::try_from(store.rows.len())
                .expect("scalar instances are bounded by AST call sites");
            index_by_tuple.insert(identity.arguments.clone(), index);
            store.rows.push((
                identity,
                ScalarBindingContract::substitute(&self.functions_by_id[&declaration], arguments),
            ));
            index
        };
        ExternalFunctionId::UnmappedScalar(UnmappedScalarId {
            declaration: key,
            index,
        })
    }

    pub(crate) fn resolved_function<'a>(
        &'a self,
        id: ExternalFunctionId,
        types: &'a TypeEnvironment,
    ) -> Option<&'a ExternalFunctionDef> {
        let ExternalFunctionId::UnmappedScalar(slot) = id else {
            return self.get_function_by_id(id);
        };
        let (identity, definition) = types
            .unmapped_scalars
            .as_ref()?
            .rows
            .get(slot.index as usize)?;
        let declaration = self.scalar_declarations.get(&id.registry_id())?;
        (identity.declaration == declaration.identity).then_some(definition)
    }

    #[cfg(test)]
    pub(crate) fn canonical_scalar_instance_identity(
        &self,
        id: ExternalFunctionId,
    ) -> Option<&CanonicalScalarBindingInstanceIdentity> {
        Some(&self.scalar_instance(id)?.identity)
    }

    /// Physical compatibility combines exact semantic work and the selected adapter identity.
    pub(crate) fn scalar_physical_identity(
        &self,
        id: ExternalFunctionId,
        target: ScalarBindingTarget,
    ) -> Option<(
        &CanonicalScalarBindingInstanceIdentity,
        ScalarPhysicalIdentity,
    )> {
        let instance = self.scalar_instance(id)?;
        let adapter = match target {
            ScalarBindingTarget::Js => {
                let implementation = instance.js?;
                let file = implementation.adapter.file();
                match instance.asset {
                    Some(asset) => ScalarPhysicalIdentity::JsWithAsset(
                        implementation,
                        file,
                        asset,
                        asset.source(),
                    ),
                    None => ScalarPhysicalIdentity::Js(implementation, file),
                }
            }
            ScalarBindingTarget::Wasm => ScalarPhysicalIdentity::Wasm(instance.wasm?),
        };
        Some((&instance.identity, adapter))
    }

    /// Wasm can lower only the registered projection, never any arbitrary equal-signature call.
    pub(crate) fn wasm_scalar_projection(&self, id: ExternalFunctionId) -> Option<usize> {
        match self.scalar_physical_identity(id, ScalarBindingTarget::Wasm)? {
            (_, ScalarPhysicalIdentity::Wasm(projection)) => Some(projection.argument),
            _ => None,
        }
    }

    /// Runtime discovery uses referenced, validated IDs instead of package or function spellings.
    pub(crate) fn scalar_js_adapter(&self, id: ExternalFunctionId) -> Option<ScalarJsAdapter> {
        match self
            .scalar_physical_identity(id, ScalarBindingTarget::Js)?
            .1
        {
            ScalarPhysicalIdentity::Js(implementation, _)
            | ScalarPhysicalIdentity::JsWithAsset(implementation, ..) => {
                Some(implementation.adapter)
            }
            ScalarPhysicalIdentity::Wasm(_) => None,
        }
    }

    /// HTML asset support is not direct Wasm lowering support.
    pub(crate) fn scalar_wat_adapter(&self, id: ExternalFunctionId) -> Option<ScalarWatAdapter> {
        let ExternalFunctionId::NumericInstance(key) = id else {
            return None;
        };
        self.numeric_instance(key)?.binding.asset
    }

    /// Iterates registered functions as `(id, definition)` pairs.
    pub(crate) fn functions(
        &self,
    ) -> impl Iterator<Item = (ExternalFunctionId, &ExternalFunctionDef)> {
        self.functions_by_id
            .iter()
            .map(|(id, definition)| (*id, definition))
    }

    /// Looks up an external type by its stable ID.
    pub fn get_type_by_id(&self, id: ExternalTypeId) -> Option<&ExternalTypeDef> {
        self.types_by_id.get(&id)
    }

    /// Looks up an external constant by its stable ID.
    pub fn get_constant_by_id(&self, id: ExternalConstantId) -> Option<&ExternalConstantDef> {
        self.constants_by_id.get(&id)
    }

    // ------------------------------------------------------------------
    // Dynamic registration (alpha: assigns Synthetic IDs)
    // ------------------------------------------------------------------

    /// Registers an external function at a path, assigning the next available
    /// synthetic ID automatically.
    pub fn register_external_function_at_path(
        &mut self,
        package_id: ExternalPackageId,
        path: ExternalSymbolPath,
        spec: ExternalFunctionSpec,
    ) -> Result<ExternalFunctionId, ExternalRegistrationError> {
        let mut next_id = self.next_synthetic_id;
        let id = self.next_free_function_id(&mut next_id, None)?;
        self.register_function_at_path(package_id, path, id, spec.into())?;
        self.next_synthetic_id = next_id;
        Ok(id)
    }

    /// Registers an external function in a package, assigning the next available
    /// synthetic ID automatically and using the spec name as a one-component path.
    ///
    /// WHAT: builder-friendly entry point that does not require hardcoding an
    /// `ExternalFunctionId` enum variant.
    /// WHY: the backend does not support fully dynamic host imports, so the path is derived
    /// from the spec name.
    pub fn register_external_function(
        &mut self,
        package_id: ExternalPackageId,
        spec: ExternalFunctionSpec,
    ) -> Result<ExternalFunctionId, ExternalRegistrationError> {
        let path = one_component_symbol_path("function", &spec.name)?;
        self.register_external_function_at_path(package_id, path, spec)
    }

    /// Registers an external type at a path, assigning the next available
    /// dynamic ID automatically.
    pub fn register_external_type_at_path(
        &mut self,
        package_id: ExternalPackageId,
        path: ExternalSymbolPath,
        spec: ExternalTypeSpec,
    ) -> Result<ExternalTypeId, ExternalRegistrationError> {
        let id = ExternalTypeId(self.next_synthetic_id);
        self.next_synthetic_id += 1;
        self.register_type_at_path(
            package_id,
            path,
            id,
            ExternalTypeDef {
                name: spec.name,
                package_id,
                abi_type: spec.abi_type,
            },
        )?;
        Ok(id)
    }

    /// Registers an external type in a package, assigning the next available
    /// dynamic ID automatically and using the spec name as a one-component path.
    pub fn register_external_type(
        &mut self,
        package_id: ExternalPackageId,
        spec: ExternalTypeSpec,
    ) -> Result<ExternalTypeId, ExternalRegistrationError> {
        let path = one_component_symbol_path("type", &spec.name)?;
        self.register_external_type_at_path(package_id, path, spec)
    }

    /// Registers an external constant at a path, assigning the next available
    /// dynamic ID automatically.
    pub fn register_external_constant_at_path(
        &mut self,
        package_id: ExternalPackageId,
        path: ExternalSymbolPath,
        constant: ExternalConstantDef,
    ) -> Result<ExternalConstantId, ExternalRegistrationError> {
        let mut next_id = self.next_synthetic_id;
        let id = loop {
            let candidate = ExternalConstantId(next_id);
            next_id = next_id.checked_add(1).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::DependencyResolution,
                    "External constant ID space is exhausted.",
                )
            })?;
            if !self.constants_by_id.contains_key(&candidate) {
                break candidate;
            }
        };
        self.register_constant_at_path(package_id, path, id, constant)?;
        self.next_synthetic_id = next_id;
        Ok(id)
    }

    /// Registers an external constant in a package, assigning the next available
    /// dynamic ID automatically and using the constant name as a one-component path.
    pub fn register_external_constant(
        &mut self,
        package_id: ExternalPackageId,
        constant: ExternalConstantDef,
    ) -> Result<ExternalConstantId, ExternalRegistrationError> {
        let path = one_component_symbol_path("constant", &constant.name)?;
        self.register_external_constant_at_path(package_id, path, constant)
    }

    // ------------------------------------------------------------------
    // Test-only registration
    // ------------------------------------------------------------------

    /// Registers a synthetic external function for test-only lowering and borrow-check scenarios.
    #[cfg(test)]
    pub fn register_function(
        &mut self,
        function: ExternalFunctionDef,
    ) -> Result<ExternalFunctionId, ExternalRegistrationError> {
        let test_package_path = "@builder/test/default";
        let package_id = match self.package_id_by_path.get(test_package_path).copied() {
            Some(id) => id,
            None => self.register_package(
                test_package_path,
                crate::builder_surface::PackageOrigin::Builder,
            )?,
        };

        let path = one_component_symbol_path("host function", &function.name)?;
        let mut next_id = self.next_synthetic_id;
        let id = self.next_free_function_id(&mut next_id, None)?;
        self.register_function_at_path(package_id, path, id, function)?;
        self.next_synthetic_id = next_id;
        Ok(id)
    }

    // ------------------------------------------------------------------
    // Package-scoped resolution (used by dependency binding)
    // ------------------------------------------------------------------

    /// Resolves a package path to its stable ID.
    pub fn resolve_package_id(&self, path: &str) -> Option<ExternalPackageId> {
        self.package_id_by_path.get(path).copied()
    }

    /// Looks up a specific package by path.
    pub fn get_package(&self, path: &str) -> Option<&ExternalPackage> {
        let id = self.package_id_by_path.get(path)?;
        self.packages.get(id)
    }

    /// Looks up a specific package by its stable ID.
    pub fn get_package_by_id(&self, id: ExternalPackageId) -> Option<&ExternalPackage> {
        self.packages.get(&id)
    }

    /// Whether a source dependency clause may bind symbols from the named package.
    ///
    /// WHAT: implicit compiler-owned packages return `false`.
    /// WHY: authored dependency clauses must agree with the documented package surface, so the
    ///      rejection owner reads the registration fact instead of matching a package path.
    pub(crate) fn package_is_source_bindable(&self, package_path: &str) -> bool {
        self.get_package(package_path)
            .is_some_and(ExternalPackage::source_bindable)
    }

    /// Resolves any symbol (function, type, or constant) at a structured path within a
    /// specific package.
    pub fn resolve_package_symbol_by_path(
        &self,
        package_path: &str,
        path: &ExternalSymbolPath,
    ) -> Option<ExternalSymbolId> {
        self.resolve_package_function_by_path(package_path, path)
            .map(|(id, _)| ExternalSymbolId::Function(id))
            .or_else(|| {
                self.resolve_package_type_by_path(package_path, path)
                    .map(|(id, _)| ExternalSymbolId::Type(id))
            })
            .or_else(|| {
                self.resolve_package_constant_by_path(package_path, path)
                    .map(|(id, _)| ExternalSymbolId::Constant(id))
            })
    }

    fn symbol_category(&self, id: ExternalSymbolId) -> Option<ExternalSymbolCategory> {
        Some(match id {
            ExternalSymbolId::Function(id) => {
                function_symbol_category(self.get_function_by_id(id)?)
            }
            ExternalSymbolId::Type(_) => ExternalSymbolCategory::Type,
            ExternalSymbolId::Constant(_) => ExternalSymbolCategory::Constant,
        })
    }

    /// Resolves a build-local symbol ID to its canonical binding identity.
    ///
    /// WHAT: returns the declaring package path and structured package-local symbol path.
    /// WHY: public source interfaces must not retain `ExternalSymbolId`, whose dynamically
    /// assigned variants are meaningful only inside one registry construction.
    pub(crate) fn canonical_symbol_identity(
        &self,
        symbol_id: ExternalSymbolId,
    ) -> Option<CanonicalBindingSymbolIdentity> {
        let reverse_identity = match symbol_id {
            ExternalSymbolId::Function(id) => {
                if let Some(binding) = self.scalar_declarations.get(&id) {
                    return Some(binding.identity.as_ref().clone());
                }
                // Private tuples only have an instance identity, not a publisher-visible symbol.
                self.function_reverse_identity_by_id.get(&id)?
            }
            ExternalSymbolId::Type(id) => self.type_reverse_identity_by_id.get(&id)?,
            ExternalSymbolId::Constant(id) => self.constant_reverse_identity_by_id.get(&id)?,
        };
        let package = self.packages.get(&reverse_identity.package_id)?;

        Some(CanonicalBindingSymbolIdentity {
            package: StablePackageIdentity::binding(package.metadata.origin, &package.path),
            symbol_path: reverse_identity.symbol_path.clone(),
            category: self.symbol_category(symbol_id)?,
            scalar_contract: None,
        })
    }

    /// Resolves a canonical binding identity through this registry's local IDs.
    pub(crate) fn resolve_canonical_symbol(
        &self,
        identity: &CanonicalBindingSymbolIdentity,
    ) -> Option<ExternalSymbolId> {
        let package = self.get_package(identity.package.name())?;
        if package.metadata.origin != identity.package.origin() {
            return None;
        }

        let symbol_id =
            self.resolve_package_symbol_by_path(identity.package.name(), &identity.symbol_path)?;
        let scalar_contract = match symbol_id {
            ExternalSymbolId::Function(id) => self
                .scalar_declarations
                .get(&id)
                .and_then(|binding| binding.identity.scalar_contract.as_ref()),
            _ => None,
        };
        // Compare against admitted facts, never install evidence supplied by the donor.
        (self.symbol_category(symbol_id)? == identity.category
            && scalar_contract == identity.scalar_contract.as_ref())
        .then_some(symbol_id)
    }

    /// Resolves any symbol at a one-component path within a specific package.
    pub fn resolve_package_symbol(
        &self,
        package_path: &str,
        symbol_name: &str,
    ) -> Option<ExternalSymbolId> {
        let path = ExternalSymbolPath::try_from_single(symbol_name).ok()?;
        self.resolve_package_symbol_by_path(package_path, &path)
    }

    /// Resolves a function symbol at a structured path within a specific package,
    /// returning its ID and definition.
    pub fn resolve_package_function_by_path(
        &self,
        package_path: &str,
        path: &ExternalSymbolPath,
    ) -> Option<(ExternalFunctionId, &ExternalFunctionDef)> {
        let package_id = self.resolve_package_id(package_path)?;
        let id = *self.packages.get(&package_id)?.function_ids.get(path)?;
        let def = self.functions_by_id.get(&id)?;
        Some((id, def))
    }

    /// Resolves a function symbol within a specific package, returning its ID and definition.
    pub fn resolve_package_function(
        &self,
        package_path: &str,
        symbol_name: &str,
    ) -> Option<(ExternalFunctionId, &ExternalFunctionDef)> {
        let path = ExternalSymbolPath::try_from_single(symbol_name).ok()?;
        self.resolve_package_function_by_path(package_path, &path)
    }

    /// Resolves a type symbol at a structured path within a specific package,
    /// returning its ID and definition.
    pub fn resolve_package_type_by_path(
        &self,
        package_path: &str,
        path: &ExternalSymbolPath,
    ) -> Option<(ExternalTypeId, &ExternalTypeDef)> {
        let package_id = self.resolve_package_id(package_path)?;
        let id = *self.packages.get(&package_id)?.type_ids.get(path)?;
        let def = self.types_by_id.get(&id)?;
        Some((id, def))
    }

    /// Resolves a type symbol within a specific package, returning its ID and definition.
    pub fn resolve_package_type(
        &self,
        package_path: &str,
        type_name: &str,
    ) -> Option<(ExternalTypeId, &ExternalTypeDef)> {
        let path = ExternalSymbolPath::try_from_single(type_name).ok()?;
        self.resolve_package_type_by_path(package_path, &path)
    }

    /// Resolves a constant symbol at a structured path within a specific package,
    /// returning its ID and definition.
    pub fn resolve_package_constant_by_path(
        &self,
        package_path: &str,
        path: &ExternalSymbolPath,
    ) -> Option<(ExternalConstantId, &ExternalConstantDef)> {
        let package_id = self.resolve_package_id(package_path)?;
        let id = *self.packages.get(&package_id)?.constant_ids.get(path)?;
        let def = self.constants_by_id.get(&id)?;
        Some((id, def))
    }

    /// Resolves a constant symbol within a specific package, returning its ID and definition.
    pub fn resolve_package_constant(
        &self,
        package_path: &str,
        constant_name: &str,
    ) -> Option<(ExternalConstantId, &ExternalConstantDef)> {
        let path = ExternalSymbolPath::try_from_single(constant_name).ok()?;
        self.resolve_package_constant_by_path(package_path, &path)
    }

    /// Returns true if the registry contains a package with the given path.
    pub fn has_package(&self, path: &str) -> bool {
        self.package_id_by_path.contains_key(path)
    }

    /// Iterate the registered package paths.
    ///
    /// Callers that require deterministic order must collect into an ordered set; the registry's
    /// hash index remains optimized for lookup and is the sole owner of package registration.
    pub(crate) fn package_paths(&self) -> impl Iterator<Item = &str> {
        self.package_id_by_path.keys().map(String::as_str)
    }

    /// Finds the longest registered external package prefix for a dependency path.
    ///
    /// WHAT: for a dependency such as `@core/math/sin`, checks `@core/math/sin`,
    ///      then `@core/math`, then `@core` and returns the first registered package.
    /// WHY: virtual packages share the same `@` syntax as source dependencies. Keeping the
    ///      longest-prefix rule here prevents Stage 0, namespace bindings, and direct-selection
    ///      dependencies from reimplementing subtly different package matching.
    pub(crate) fn longest_package_prefix_for_dependency(
        &self,
        import_path: PathId,
        path_fork: &PathInternerFork,
        string_table: &StringTable,
    ) -> Option<ExternalPackagePathMatch> {
        let mut components = Vec::new();
        let components = path_fork.resolve_components(import_path, &mut components);
        if components.is_empty() {
            return None;
        }

        for package_len in (1..=components.len()).rev() {
            let package_path =
                external_package_path_from_components(&components[..package_len], string_table);

            if let Some(package_id) = self.package_id_by_path.get(&package_path).copied()
                && self.packages[&package_id].access != PackageAccess::FileProvider
            {
                return Some(ExternalPackagePathMatch {
                    package_path,
                    package_id,
                    matched_component_count: package_len,
                });
            }
        }

        None
    }

    fn function_reverse_identity(
        &self,
        id: ExternalFunctionId,
    ) -> Option<&ExternalSymbolReverseIdentity> {
        if let Some(identity) = self.function_reverse_identity_by_id.get(&id.registry_id()) {
            return Some(identity);
        }
        let declaration = self.scalar_instances.get(&id)?.declaration;
        self.function_reverse_identity_by_id.get(&declaration)
    }

    /// Returns the package path that owns the given external function ID.
    ///
    /// WHAT: reverse lookup from stable function ID to its declaring package path.
    /// WHY: diagnostics need to name the package when a backend does not support a function.
    pub fn resolve_function_package(&self, id: ExternalFunctionId) -> Option<&str> {
        let package_id = &self.function_reverse_identity(id)?.package_id;
        self.packages
            .get(package_id)
            .map(|package| package.path.as_str())
    }

    /// Returns the package-local symbol path for a registered external function.
    ///
    /// WHAT: reverse lookup from stable function ID to the structured symbol path used in the
    /// package surface map.
    /// WHY: diagnostics should name nested external functions as `input.new`, not only by their
    /// leaf name, while HIR and backends still carry stable function IDs rather than source syntax.
    pub fn resolve_function_symbol_path(
        &self,
        id: ExternalFunctionId,
    ) -> Option<&ExternalSymbolPath> {
        self.function_reverse_identity(id)
            .map(|identity| &identity.symbol_path)
    }

    /// Returns the package ID that owns the given external function ID.
    ///
    /// WHAT: reverse lookup from stable function ID to its declaring package ID.
    /// WHY: backend glue generation needs the package ID to find runtime assets and to
    ///      construct deterministic wrapper names.
    pub fn resolve_function_package_id(&self, id: ExternalFunctionId) -> Option<ExternalPackageId> {
        self.function_reverse_identity(id)
            .map(|identity| identity.package_id)
    }

    /// Returns the owned stable external type identity for a build-local `ExternalTypeId`.
    ///
    /// WHAT: O(1) reverse lookup from a stable type ID to the owning stable package identity and
    /// structured package-local symbol path. The caller can construct an owned canonical identity
    /// without embedding `ExternalPackageId` or `ExternalTypeId`.
    /// WHY: package path alone cannot distinguish identically named packages from different
    /// origins. A missing entry means the type was never registered through the single
    /// registration path, which is an inconsistent-registry invariant, not a user failure.
    pub(crate) fn resolve_type_package_and_symbol_path(
        &self,
        id: ExternalTypeId,
    ) -> Option<(StablePackageIdentity, &ExternalSymbolPath)> {
        let reverse_identity = self.type_reverse_identity_by_id.get(&id)?;
        let package = self.packages.get(&reverse_identity.package_id)?;
        Some((
            StablePackageIdentity::binding(package.metadata.origin, &package.path),
            &reverse_identity.symbol_path,
        ))
    }

    /// Resolves an opaque type through its exact stable package identity.
    ///
    /// The origin check prevents an independently constructed registry from accepting a
    /// same-spelling package supplied by a different owner.
    pub(crate) fn resolve_canonical_package_type_by_path(
        &self,
        package_identity: &StablePackageIdentity,
        path: &ExternalSymbolPath,
    ) -> Option<(ExternalTypeId, &ExternalTypeDef)> {
        let package = self.get_package(package_identity.name())?;
        if package.metadata.origin != package_identity.origin() {
            return None;
        }

        self.resolve_package_type_by_path(package_identity.name(), path)
    }

    /// Checks whether a dependency path should be treated as a virtual package dependency
    /// rather than a filesystem dependency.
    ///
    /// WHAT: tries progressively shorter prefixes of the dependency path against known packages.
    pub fn is_virtual_package_dependency(
        &self,
        import_path: PathId,
        path_fork: &PathInternerFork,
        string_table: &StringTable,
    ) -> bool {
        self.longest_package_prefix_for_dependency(import_path, path_fork, string_table)
            .is_some()
    }

    /// Returns a known optional package path when a dependency targets a package this builder
    /// did not expose.
    ///
    /// WHAT: recognizes compiler-known optional core package prefixes before path resolution falls
    /// back to filesystem dependencies.
    /// WHY: `@core/text` missing from a builder is a package-surface error, not a confusing
    /// missing source file.
    pub fn unsupported_known_package_dependency(
        &self,
        import_path: PathId,
        path_fork: &PathInternerFork,
        string_table: &StringTable,
    ) -> Option<&'static str> {
        let mut components = Vec::new();
        let components = path_fork.resolve_components(import_path, &mut components);
        for package_path in crate::builder_surface::core_packages::OPTIONAL_CORE_PACKAGE_PATHS {
            if self.has_package(package_path) {
                continue;
            }

            let package_components = package_path
                .strip_prefix('@')
                .unwrap_or(package_path)
                .split('/')
                .collect::<Vec<_>>();
            if components.len() < package_components.len() {
                continue;
            }

            let matches_prefix = package_components
                .iter()
                .enumerate()
                .all(|(index, expected)| string_table.resolve(components[index]) == *expected);
            if matches_prefix {
                return Some(*package_path);
            }
        }

        None
    }

    // ------------------------------------------------------------------
    // Prelude
    // ------------------------------------------------------------------

    /// Returns the prelude symbol map.
    /// Bare-name lookup is only valid for the prelude.
    pub fn prelude_symbols_by_name(&self) -> &FxHashMap<&'static str, ExternalSymbolId> {
        &self.prelude_symbols_by_name
    }

    /// Returns the prelude namespace alias map.
    pub fn prelude_namespace_aliases_by_name(&self) -> &FxHashMap<&'static str, &'static str> {
        &self.prelude_namespace_aliases_by_name
    }

    /// Returns true if the given name is a prelude function.
    pub fn is_prelude_function(&self, name: &str) -> bool {
        self.prelude_symbols_by_name
            .get(name)
            .is_some_and(|symbol_id| matches!(symbol_id, ExternalSymbolId::Function(_)))
    }

    /// Returns true if the given name is a prelude type.
    pub fn is_prelude_type(&self, name: &str) -> bool {
        self.prelude_symbols_by_name
            .get(name)
            .is_some_and(|symbol_id| matches!(symbol_id, ExternalSymbolId::Type(_)))
    }
}

fn function_symbol_category(function: &ExternalFunctionDef) -> ExternalSymbolCategory {
    ExternalSymbolCategory::Function {
        numeric_contract: function.numeric_contract,
        suspension: function.suspension,
    }
}

fn external_package_path_from_components(
    components: &[StringId],
    string_table: &StringTable,
) -> String {
    let mut package_path = String::from("@");

    for (index, component) in components.iter().enumerate() {
        if index > 0 {
            package_path.push('/');
        }
        package_path.push_str(string_table.resolve(*component));
    }

    package_path
}

fn one_component_symbol_path(
    kind: &str,
    name: &str,
) -> Result<ExternalSymbolPath, ExternalRegistrationError> {
    ExternalSymbolPath::try_from_single(name)
        .map_err(|error| invalid_external_symbol_path_error(kind, name, error))
}

fn invalid_external_symbol_path_error(
    kind: &str,
    name: &str,
    error: ExternalSymbolPathError,
) -> ExternalRegistrationError {
    ExternalRegistrationError::InvalidDefinition(format!(
        "Invalid external {kind} symbol path '{name}': {error:?}"
    ))
}

/// Rejects signature slots that cannot carry a Moth value.
///
/// WHAT: every parameter and success slot names a Moth value, and every alias names an existing
/// parameter.
/// WHY: later projections skip slots without a `TypeId`, which would misalign ordered success
/// slots with their aliases and skip parameter compatibility checks. A `Never` contract has no
/// slots or aliases by construction, so only the ordinary variant validates slots.
fn validate_signature_slots(function: &ExternalFunctionDef) -> Result<(), &'static str> {
    if function
        .parameters
        .iter()
        .any(|parameter| !parameter.language_type.represents_moth_value())
    {
        return Err("declares a parameter without a Moth value");
    }
    let Some(returns) = function.return_contract.ordinary() else {
        return Ok(());
    };
    for slot in returns.success {
        if !slot.value_type.represents_moth_value() {
            return Err("declares a success slot without a Moth value");
        }
        if let ExternalReturnAlias::AliasArgs(indices) = &slot.alias
            && indices
                .iter()
                .any(|&index| index >= function.parameters.len())
        {
            return Err("aliases a parameter it does not declare");
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::super::abi::{
        ExternalAbiType, ExternalAccessKind, ExternalParameter, ExternalReturnAlias,
        ExternalSignatureType,
    };
    use super::super::definitions::{
        ExternalFunctionDef, ExternalFunctionLowerings, ExternalNumericContract,
        ExternalSuspension, external_returns, external_success_returns,
    };
    use super::super::ids::ExternalFunctionId;
    use super::ExternalPackageRegistry;
    use super::ExternalRegistrationError;
    use moth_lexical::numeric::fixed_scalar::FixedScalar;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum TestExternalReturnType {
        Fixed(FixedScalar),
        Void,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum TestExternalAccessKind {
        Shared,
        Mutable,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Hash)]
    pub enum TestExternalReturnAlias {
        Fresh,
        AliasArgs(Vec<usize>),
    }

    impl From<TestExternalReturnType> for ExternalSignatureType {
        fn from(value: TestExternalReturnType) -> Self {
            match value {
                TestExternalReturnType::Fixed(scalar) => {
                    ExternalSignatureType::Abi(ExternalAbiType::Fixed(scalar))
                }
                TestExternalReturnType::Void => ExternalSignatureType::Abi(ExternalAbiType::Void),
            }
        }
    }

    impl From<TestExternalAccessKind> for ExternalAccessKind {
        fn from(value: TestExternalAccessKind) -> Self {
            match value {
                TestExternalAccessKind::Shared => ExternalAccessKind::Shared,
                TestExternalAccessKind::Mutable => ExternalAccessKind::Mutable,
            }
        }
    }

    impl From<TestExternalReturnAlias> for ExternalReturnAlias {
        fn from(value: TestExternalReturnAlias) -> Self {
            match value {
                TestExternalReturnAlias::Fresh => ExternalReturnAlias::Fresh,
                TestExternalReturnAlias::AliasArgs(indices) => {
                    ExternalReturnAlias::AliasArgs(indices)
                }
            }
        }
    }

    /// Registers a synthetic external function using test-local metadata wrappers.
    pub fn register_test_external_function(
        registry: &mut ExternalPackageRegistry,
        name: impl Into<String>,
        parameters: Vec<(ExternalSignatureType, TestExternalAccessKind)>,
        return_alias: TestExternalReturnAlias,
        return_type: TestExternalReturnType,
    ) -> Result<ExternalFunctionId, ExternalRegistrationError> {
        registry.register_function(ExternalFunctionDef {
            name: name.into(),
            parameters: parameters
                .into_iter()
                .map(|(language_type, access_kind)| ExternalParameter {
                    language_type,
                    access_kind: access_kind.into(),
                })
                .collect(),
            return_contract: external_returns(
                external_success_returns(return_type, return_alias.into()),
                None,
            ),
            const_eval: None,
            numeric_contract: ExternalNumericContract::Unknown,
            suspension: ExternalSuspension::Unknown,
            lowerings: ExternalFunctionLowerings::default(),
        })
    }

    /// Corrupts a registered test function's return alias after signature admission.
    ///
    /// Borrow-checker tests use this hook to exercise the caller's internal guard without
    /// weakening the registry's production descriptor validation.
    pub fn set_test_external_function_return_alias(
        registry: &mut ExternalPackageRegistry,
        id: ExternalFunctionId,
        return_alias: TestExternalReturnAlias,
    ) {
        let function = registry
            .functions_by_id
            .get_mut(&id)
            .expect("test external function should be registered");
        let super::super::definitions::ExternalFunctionReturnContract::Returns { success, .. } =
            &mut function.return_contract
        else {
            panic!("test external function should have an ordinary return contract");
        };
        let return_slot = success
            .first_mut()
            .expect("test external function should have a success slot");
        return_slot.alias = return_alias.into();
    }
}
