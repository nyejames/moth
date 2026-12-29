//! Shared test fixtures for the focused public-interface test modules.
//!
//! WHAT: owns the construction helpers used by two or more focused public-interface test
//! modules: stable module/trait/struct origins, export bindings, interned paths, synthetic
//! generic-parameter registration, trait-root construction, struct registration, nominal and
//! origin index maps, constant/free-function/choice origins, struct roots, receiver
//! entries, default synthetic spans and the immutable value mode.
//! WHY: these fixtures are genuinely shared across the trait-projection, direct-projection,
//! evidence-projection, local-finalization, declaration-record and folded-value test owners.
//! One-owner fixtures remain in their owning module; only cross-owner helpers live here.

use crate::compiler_frontend::ast::ast_nodes::Declaration;
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::ast::{
    ReceiverMethodEntry, ResolvedPublicTraitRoot, ResolvedPublicTypeRoot,
    ResolvedPublicTypeRootKind,
};
use crate::compiler_frontend::datatypes::ReceiverKey;
use crate::compiler_frontend::datatypes::definitions::{CustomTypeDefinition, FieldDefinition};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{GenericParameterListId, NominalTypeId, TypeId};
use crate::compiler_frontend::semantic_identity::{
    ExportBinding, ModuleRootRole, OriginConstantId, OriginDeclarationId, OriginFunctionId,
    OriginTraitId, OriginTypeCategory, OriginTypeId, PublicExportRoute, StableModuleOriginIdentity,
    StablePackageIdentity,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::traits::definitions::ResolvedTraitRequirement;

use rustc_hash::FxHashMap;

pub(crate) fn module_origin() -> StableModuleOriginIdentity {
    StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("test-project"),
        "shapes".to_owned(),
        ModuleRootRole::Normal,
    )
}

pub(crate) fn trait_origin(name: &str) -> OriginTraitId {
    OriginTraitId::new(module_origin(), name.to_owned())
}

pub(crate) fn struct_origin(name: &str) -> OriginTypeId {
    OriginTypeId::new(module_origin(), name.to_owned(), OriginTypeCategory::Custom)
}

pub(crate) fn trait_binding(name: &str) -> ExportBinding {
    ExportBinding::new(
        module_origin(),
        PublicExportRoute::ROOT,
        name.to_owned(),
        OriginDeclarationId::Trait(trait_origin(name)),
    )
}

pub(crate) fn path(
    name: &str,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PathId {
    path_fork
        .try_intern_portable_path(name, string_table)
        .expect("test path fits")
}

pub(crate) fn this_type(env: &mut TypeEnvironment, string_table: &mut StringTable) -> TypeId {
    env.register_synthetic_generic_parameter(string_table.intern("This"))
}

pub(crate) fn trait_root(
    name: &str,
    this_type: TypeId,
    requirements: Vec<ResolvedTraitRequirement>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> ResolvedPublicTraitRoot {
    ResolvedPublicTraitRoot {
        canonical_path: path(name, string_table, path_fork),
        this_type,
        requirements,
    }
}

pub(crate) fn empty_fields() -> Box<[FieldDefinition]> {
    Box::new([])
}

pub(crate) fn register_struct(
    env: &mut TypeEnvironment,
    string_table: &mut StringTable,
    name: &str,
    fields: Box<[FieldDefinition]>,
    generic_parameters: Option<GenericParameterListId>,
    path_fork: &mut PathInternerFork,
) -> (NominalTypeId, TypeId) {
    let path = path_fork
        .try_intern_portable_path(name, string_table)
        .expect("test path fits");
    env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path,
        fields,
        generic_parameters,
        variants: Box::new([]),
    })
}

pub(crate) fn nominal_origins_map(
    entries: Vec<(&str, OriginTypeId)>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> FxHashMap<PathId, OriginTypeId> {
    let mut map = FxHashMap::default();
    for (name, origin) in entries {
        map.insert(path(name, string_table, path_fork), origin);
    }
    map
}

/// The hand-built flat fixtures have no headers to associate binding origins with their paths.
pub(super) fn flat_fixture_origins(
    roots: &[ResolvedPublicTypeRoot],
    bindings: &[ExportBinding],
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> FxHashMap<PathId, OriginDeclarationId> {
    roots
        .iter()
        .filter_map(|root| {
            let leaf = string_table.resolve(path_fork.component(root.path)?);
            let binding = bindings
                .iter()
                .find(|binding| binding.origin().defining_name() == leaf)?;
            Some((root.path, binding.origin().clone()))
        })
        .collect()
}

pub(crate) fn trait_origins_map(
    entries: Vec<(&str, OriginTraitId)>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> FxHashMap<PathId, OriginTraitId> {
    let mut map = FxHashMap::default();
    for (name, origin) in entries {
        map.insert(path(name, string_table, path_fork), origin);
    }
    map
}

pub(crate) fn constant_origin(name: &str) -> OriginConstantId {
    OriginConstantId::new(module_origin(), name.to_owned())
}

pub(crate) fn free_function_origin(name: &str) -> OriginFunctionId {
    OriginFunctionId::new_free(module_origin(), name.to_owned())
}

pub(crate) fn choice_origin(name: &str) -> OriginTypeId {
    OriginTypeId::new(module_origin(), name.to_owned(), OriginTypeCategory::Custom)
}

pub(crate) fn struct_root(
    name: &str,
    type_id: TypeId,
    fields: Vec<Declaration>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> (ResolvedPublicTypeRoot, Vec<Declaration>) {
    (
        ResolvedPublicTypeRoot {
            path: path(name, string_table, path_fork),
            kind: ResolvedPublicTypeRootKind::Custom { type_id },
        },
        fields,
    )
}

pub(crate) fn receiver_entry(
    function_path: PathId,
    receiver: ReceiverKey,
    signature: FunctionSignature,
) -> ReceiverMethodEntry {
    ReceiverMethodEntry {
        function_path,
        receiver,
        source_file: PathId::ROOT,
        declaration_span: None,
        receiver_mutable: false,
        evaluation: crate::compiler_frontend::datatypes::CallableEvaluation::Runtime,
        imported_origin: None,
        value_carried: true,
        signature,
    }
}

// ---------------------------------------------------------------------------
