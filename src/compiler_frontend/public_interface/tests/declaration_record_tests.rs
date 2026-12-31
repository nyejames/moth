//! Focused hidden-invariant tests for the per-binding declaration-record projection.
//!
//! WHAT: exercises the final [`PublicDeclarationRecord`] semantics produced by
//! [`PublicInterfaceDraftBuilder`] that integration output cannot inspect: ordered stable
//! generic identities and ordered slots with source/core limits on generic free functions,
//! stability of generic identity across donor-local allocation differences, nested
//! option/collection and imported public nominal references projecting to canonical
//! identities, the `InfrastructureFailure` totality failures for missing nominal origin, category
//! mismatch and unregistered generic parameters, and the
//! receiver-method join invariants: same-named methods on distinct receivers join by exact
//! stable origin, and duplicate receiver seed, path and category mismatches are rejected.
//! WHY: these are projection invariants owned by `compiler_frontend::public_interface`, so
//! they own a focused test beside the module rather than an end-to-end case.

use super::super::receiver_projection::{CallableSeedLookup, build_callable_seed_table};
use super::super::type_projection::RootIndex;
use super::super::{
    DirectExportSeed, PublicDeclarationRecord, PublicInterfaceDraftBuilder,
    PublicInterfaceDraftBuilderInput,
};
use super::test_support::{flat_fixture_origins, path, receiver_entry, register_struct};
use crate::compiler_frontend::ast::ast_nodes::DeclarationValue;

use crate::compiler_frontend::ast::AstPublicInterfaceProjectionInput;
use crate::compiler_frontend::ast::ast_nodes::Declaration;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringValue, ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::generic_functions::GenericFunctionTemplate;
use crate::compiler_frontend::ast::statements::functions::{FunctionParameter, FunctionSignature};
use crate::compiler_frontend::ast::{
    ReceiverMethodEntry, ResolvedPublicTypeRoot, ResolvedPublicTypeRootKind,
    ResolvedPublicTypeRootTable,
};
use crate::compiler_frontend::builtins::casts::targets::{
    BuiltinCastFallibility, BuiltinCastTarget,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalCoreTraitIdentity, CanonicalTraitIdentity,
    CanonicalTypeIdentity, ExportedGenericParameterIdentity, GenericDeclarationOrigin,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::ReceiverKey;
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::definitions::{
    CustomTypeDefinition, CustomVariantDefinition, FieldDefinition,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::generic_parameters::{
    GenericLimit, NumericFamily, TypeParameterId,
};
use crate::compiler_frontend::datatypes::ids::{GenericParameterListId, NominalTypeId, TypeId};
use crate::compiler_frontend::datatypes::{CallableReturnShape, FunctionReturnContract};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::public_call_summary::PublicCallParameterAccess;
use crate::compiler_frontend::public_interface::{
    CallableSeed, CallableSeedKind, PublicCallableReturnContract, PublicCustomSemantics,
    PublicDeclarationSemantics, PublicFunctionCategory, PublicGenericParameterSurface,
    PublicInterfaceDraftBuildFailure,
};
use crate::compiler_frontend::semantic_identity::{
    ExportBinding, ModuleRootRole, OriginConstantId, OriginDeclarationId, OriginFunctionId,
    OriginTraitId, OriginTypeCategory, OriginTypeId, PublicExportRoute, StableModuleOriginIdentity,
    StablePackageIdentity,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::traits::ids::TraitId;
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

use rustc_hash::FxHashMap;
use std::collections::HashSet;
use std::rc::Rc;

// ---------------------------------------------------------------------------
//  Fixtures
// ---------------------------------------------------------------------------

fn module_origin(logical_path: &str) -> StableModuleOriginIdentity {
    StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("test-project"),
        logical_path.to_owned(),
        ModuleRootRole::Normal,
    )
}

fn active_module_origin() -> StableModuleOriginIdentity {
    module_origin("shapes")
}

fn struct_origin(name: &str) -> OriginTypeId {
    OriginTypeId::new(
        active_module_origin(),
        name.to_owned(),
        OriginTypeCategory::Custom,
    )
}

fn imported_struct_origin(name: &str) -> OriginTypeId {
    OriginTypeId::new(
        module_origin("imports"),
        name.to_owned(),
        OriginTypeCategory::Custom,
    )
}

fn choice_origin(name: &str) -> OriginTypeId {
    OriginTypeId::new(
        active_module_origin(),
        name.to_owned(),
        OriginTypeCategory::Custom,
    )
}

fn free_function_origin(name: &str) -> OriginFunctionId {
    OriginFunctionId::new_free(module_origin("functions"), name.to_owned())
}

fn constant_origin(name: &str) -> OriginConstantId {
    OriginConstantId::new(module_origin("constants"), name.to_owned())
}

fn trait_origin(name: &str) -> OriginTraitId {
    OriginTraitId::new(module_origin("traits"), name.to_owned())
}

fn empty_fields() -> Box<[FieldDefinition]> {
    Box::new([])
}

fn param_declaration(
    name: &str,
    type_id: TypeId,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> FunctionParameter {
    FunctionParameter {
        id: path(name, string_table, path_fork),
        type_id,
        value_mode: ValueMode::default(),
        default: None,
        binding_span: None,
        callback: None,
    }
}

fn mutable_param_declaration(
    name: &str,
    type_id: TypeId,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> FunctionParameter {
    let mut declaration = param_declaration(name, type_id, string_table, path_fork);
    declaration.value_mode = ValueMode::MutableReference;
    declaration
}

fn field_declaration(
    name: &str,
    type_id: TypeId,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Declaration {
    Declaration {
        id: path(name, string_table, path_fork),
        type_id,
        type_syntax: None,
        value_mode: ValueMode::ImmutableOwned,
        value: DeclarationValue::Absent,
        binding_span: None,
        config_contract: None,
    }
}

fn field_def(
    name: &str,
    type_id: TypeId,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> FieldDefinition {
    FieldDefinition {
        name: path(name, string_table, path_fork),
        type_id,
        span: None,
    }
}

fn free_function_signature(
    parameters: Vec<FunctionParameter>,
    return_type_ids: Vec<TypeId>,
) -> FunctionSignature {
    FunctionSignature {
        parameters,
        return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
            return_type_ids,
            None,
        )),
    }
}

struct FixtureRoot {
    root: ResolvedPublicTypeRoot,
    fields: Vec<Declaration>,
    variants: Vec<crate::compiler_frontend::ast::ast_nodes::ChoiceVariant>,
}

impl From<ResolvedPublicTypeRoot> for FixtureRoot {
    fn from(root: ResolvedPublicTypeRoot) -> Self {
        Self {
            root,
            fields: Vec::new(),
            variants: Vec::new(),
        }
    }
}

fn function_root(
    name: &str,
    signature: FunctionSignature,
    generic_parameter_list_id: Option<GenericParameterListId>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> FixtureRoot {
    ResolvedPublicTypeRoot {
        path: path(name, string_table, path_fork),
        kind: ResolvedPublicTypeRootKind::Function {
            signature,
            generic_parameter_list_id,
            evaluation: CallableEvaluation::Runtime,
        },
    }
    .into()
}

fn struct_root(
    name: &str,
    type_id: TypeId,
    fields: Vec<Declaration>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> FixtureRoot {
    FixtureRoot {
        root: ResolvedPublicTypeRoot {
            path: path(name, string_table, path_fork),
            kind: ResolvedPublicTypeRootKind::Custom { type_id },
        },
        fields,
        variants: Vec::new(),
    }
}

fn choice_root(
    name: &str,
    type_id: TypeId,
    variants: Vec<crate::compiler_frontend::ast::ast_nodes::ChoiceVariant>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> FixtureRoot {
    FixtureRoot {
        root: ResolvedPublicTypeRoot {
            path: path(name, string_table, path_fork),
            kind: ResolvedPublicTypeRootKind::Custom { type_id },
        },
        fields: Vec::new(),
        variants,
    }
}

fn constant_root(
    name: &str,
    type_id: TypeId,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> FixtureRoot {
    ResolvedPublicTypeRoot {
        path: path(name, string_table, path_fork),
        kind: ResolvedPublicTypeRootKind::Constant { type_id },
    }
    .into()
}

fn export_binding(name: &str, origin: OriginDeclarationId) -> ExportBinding {
    ExportBinding::new(
        origin.module_origin().clone(),
        PublicExportRoute::ROOT,
        name.to_owned(),
        origin,
    )
}

fn nominal_origins_map(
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

fn register_choice(
    env: &mut TypeEnvironment,
    string_table: &mut StringTable,
    name: &str,
    variants: Box<[CustomVariantDefinition]>,
    generic_parameters: Option<GenericParameterListId>,
    path_fork: &mut PathInternerFork,
) -> (NominalTypeId, TypeId) {
    let path = path_fork
        .try_intern_portable_path(name, string_table)
        .expect("test path fits");
    env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path,
        fields: Box::new([]),
        variants,
        generic_parameters,
    })
}

fn register_struct_at_path(
    env: &mut TypeEnvironment,
    path: PathId,
    fields: Box<[FieldDefinition]>,
    generic_parameters: Option<GenericParameterListId>,
) -> (NominalTypeId, TypeId) {
    env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path,
        fields,
        generic_parameters,
        variants: Box::new([]),
    })
}

fn record_variant(
    name: &str,
    fields: Box<[FieldDefinition]>,
    string_table: &mut StringTable,
) -> CustomVariantDefinition {
    CustomVariantDefinition {
        name: string_table.intern(name),
        tag: 0,
        payload: fields,
        span: None,
    }
}

fn register_param_list(
    env: &mut TypeEnvironment,
    string_table: &mut StringTable,
    param_names: &[&str],
) -> GenericParameterListId {
    env.register_generic_parameter_list(
        param_names
            .iter()
            .enumerate()
            .map(|(position, name)| (TypeParameterId(position as u32), string_table.intern(name))),
        &FxHashMap::default(),
    )
    .list_id
}

fn register_single_param_list(
    env: &mut TypeEnvironment,
    string_table: &mut StringTable,
    param_name: &str,
) -> GenericParameterListId {
    register_param_list(env, string_table, &[param_name])
}

fn register_param_list_with_limits(
    env: &mut TypeEnvironment,
    string_table: &mut StringTable,
    parameters: &[(&str, GenericLimit<TraitId>)],
) -> GenericParameterListId {
    let limits = parameters
        .iter()
        .enumerate()
        .map(|(position, (_, limit))| (TypeParameterId(position as u32), *limit))
        .collect();
    env.register_generic_parameter_list(
        parameters.iter().enumerate().map(|(position, (name, _))| {
            (TypeParameterId(position as u32), string_table.intern(name))
        }),
        &limits,
    )
    .list_id
}

fn root_table(
    roots: Vec<FixtureRoot>,
    receiver_methods: Vec<ReceiverMethodEntry>,
    trait_source_facts: FxHashMap<TraitId, crate::compiler_frontend::ast::ResolvedTraitSourceFact>,
) -> ResolvedPublicTypeRootTable {
    let mut fields = FxHashMap::default();
    let mut variants = FxHashMap::default();
    let roots = roots
        .into_iter()
        .map(|fixture| {
            fields.insert(fixture.root.path, fixture.fields);
            variants.insert(fixture.root.path, fixture.variants);
            fixture.root
        })
        .collect();
    ResolvedPublicTypeRootTable {
        declared_constraints: Default::default(),
        roots,
        representation_nominals: Vec::new(),
        stored_definitions: Vec::new(),
        representation_traits: Vec::new(),
        receiver_methods,
        unselected_method_sites: Default::default(),
        trait_source_facts,
        resolved_struct_fields_by_path: Rc::new(fields),
        choice_variant_shells_by_path: Rc::new(variants),
    }
}

/// Run the draft builder over the given roots and bindings, returning the projected
/// declaration records. This is the test entry point for the per-binding declaration-record
/// projection: the builder produces one `PublicDeclarationRecord` per stable origin.
struct DraftRefs<'a> {
    nominal_origins: &'a FxHashMap<PathId, OriginTypeId>,
    trait_origins: &'a FxHashMap<PathId, OriginTraitId>,
    env: &'a TypeEnvironment,
    string_table: &'a StringTable,
    path_fork: &'a PathInternerFork,
}

fn build_draft(
    roots: Vec<FixtureRoot>,
    receiver_methods: Vec<ReceiverMethodEntry>,
    bindings: Vec<ExportBinding>,
    trait_source_facts: FxHashMap<TraitId, crate::compiler_frontend::ast::ResolvedTraitSourceFact>,
    refs: &DraftRefs<'_>,
) -> Result<Vec<PublicDeclarationRecord>, PublicInterfaceDraftBuildFailure> {
    build_draft_with_constants(
        roots,
        receiver_methods,
        bindings,
        trait_source_facts,
        &ConstValueStore::default(),
        refs,
    )
}

fn build_draft_with_constants(
    roots: Vec<FixtureRoot>,
    receiver_methods: Vec<ReceiverMethodEntry>,
    bindings: Vec<ExportBinding>,
    trait_source_facts: FxHashMap<TraitId, crate::compiler_frontend::ast::ResolvedTraitSourceFact>,
    module_constants: &ConstValueStore,
    refs: &DraftRefs<'_>,
) -> Result<Vec<PublicDeclarationRecord>, PublicInterfaceDraftBuildFailure> {
    let table = root_table(roots, receiver_methods, trait_source_facts);
    // Model the paired callable contracts that accompany generic roots. These
    // declaration-only fixtures have no bodies or selected symbolic calls.
    let mut templates = FxHashMap::default();
    for root in &table.roots {
        if let ResolvedPublicTypeRootKind::Function {
            signature,
            generic_parameter_list_id: Some(list),
            ..
        } = &root.kind
        {
            templates.insert(
                root.path,
                GenericFunctionTemplate {
                    external_binding: None,
                    function_path: root.path,
                    source_file: PathId::ROOT,
                    declaration_identity: None,
                    generic_parameter_owner: None,
                    generic_parameter_list_id: *list,
                    signature: signature.clone(),
                    fast_math: false,
                    required_constraints: Default::default(),
                    symbolic_guarantee_dependencies: Default::default(),
                    body_tokens: None,
                    declaration_span: None,
                },
            );
        }
    }
    let local_origins =
        flat_fixture_origins(&table.roots, &bindings, refs.string_table, refs.path_fork);
    let export_seed = DirectExportSeed::new(active_module_origin(), bindings, local_origins);
    let projection_input = AstPublicInterfaceProjectionInput {
        root_table: table,
        trait_roots: Vec::new(),
        callable_body_provenance: Default::default(),
    };
    let registry = ExternalPackageRegistry::new();
    PublicInterfaceDraftBuilder::new(PublicInterfaceDraftBuilderInput {
        path_fork: refs.path_fork,
        export_seed,
        public_interface_projection_input: projection_input,
        public_source_nominal_type_origins: refs.nominal_origins,
        public_source_trait_origins: refs.trait_origins,
        type_environment: refs.env,
        external_registry: &registry,
        string_table: refs.string_table,
        generic_function_templates: &templates,
        const_values: module_constants,
        module_resources: None,
    })
    .build(&mut Default::default())
    .map(|result| result.draft.declarations)
}

fn expect_infrastructure_failure(
    failure: PublicInterfaceDraftBuildFailure,
) -> InfrastructureFailure {
    match failure {
        PublicInterfaceDraftBuildFailure::Infrastructure(error) => error,
        PublicInterfaceDraftBuildFailure::Diagnostic(_) => {
            panic!("expected an infrastructure failure")
        }
    }
}

fn field_declaration_with_default(
    name: &str,
    type_id: TypeId,
    default: ConstValueId,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Declaration {
    Declaration {
        id: path(name, string_table, path_fork),
        type_id,
        type_syntax: None,
        value_mode: ValueMode::ImmutableOwned,
        value: DeclarationValue::Default(default),
        binding_span: None,
        config_contract: None,
    }
}

fn project_struct_record(
    env: &mut TypeEnvironment,
    string_table: &mut StringTable,
    field_definitions: Box<[FieldDefinition]>,
    retained_fields: Vec<Declaration>,
    constants: &ConstValueStore,
    path_fork: &mut PathInternerFork,
) -> Result<Vec<PublicDeclarationRecord>, PublicInterfaceDraftBuildFailure> {
    let struct_path = path("Widget", string_table, path_fork);
    let (_, type_id) = register_struct_at_path(env, struct_path, field_definitions, None);
    let root = struct_root("Widget", type_id, retained_fields, string_table, path_fork);
    let nominal_origins = nominal_origins_map(
        vec![("Widget", struct_origin("Widget"))],
        string_table,
        path_fork,
    );

    build_draft_with_constants(
        vec![root],
        Vec::new(),
        vec![export_binding(
            "Widget",
            OriginDeclarationId::Type(struct_origin("Widget")),
        )],
        FxHashMap::default(),
        constants,
        &DraftRefs {
            nominal_origins: &nominal_origins,
            trait_origins: &FxHashMap::default(),
            env,
            string_table,
            path_fork: &*path_fork,
        },
    )
}

// ---------------------------------------------------------------------------
//  Generic free-function ordered identities and limits
// ---------------------------------------------------------------------------

#[test]
fn generic_free_function_exposes_ordered_generic_parameter_identities() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let param_list_id = register_param_list(&mut env, &mut string_table, &["Key", "Value"]);

    let key_type_id = env
        .type_id_for_generic_parameter(
            env.generic_parameters(param_list_id).unwrap().parameters[0].id,
        )
        .expect("first generic parameter must have a TypeId");
    let value_type_id = env
        .type_id_for_generic_parameter(
            env.generic_parameters(param_list_id).unwrap().parameters[1].id,
        )
        .expect("second generic parameter must have a TypeId");

    let key_param = param_declaration("key", key_type_id, &mut string_table, &mut path_fork);
    let value_param = param_declaration("value", value_type_id, &mut string_table, &mut path_fork);
    let signature = free_function_signature(vec![key_param, value_param], vec![value_type_id]);
    let root = function_root(
        "pair",
        signature,
        Some(param_list_id),
        &mut string_table,
        &mut path_fork,
    );

    let binding = export_binding(
        "pair",
        OriginDeclarationId::Function(free_function_origin("pair")),
    );

    let declarations = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        FxHashMap::default(),
        &DraftRefs {
            nominal_origins: &FxHashMap::default(),
            trait_origins: &FxHashMap::default(),
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    )
    .expect("generic function projection should succeed");

    let function = declaration_function(&declarations, "pair");
    let expected_origin = GenericDeclarationOrigin::free_function(free_function_origin("pair"))
        .expect("free function must be a valid generic declaration owner");
    let expected_first =
        ExportedGenericParameterIdentity::new(expected_origin.clone(), 0, "Key".to_owned());
    let expected_second =
        ExportedGenericParameterIdentity::new(expected_origin.clone(), 1, "Value".to_owned());

    assert_eq!(
        generic_identity_list(function),
        &[&expected_first, &expected_second],
        "the generic free function must expose its parameters in declaration-local order"
    );
}

#[test]
fn generic_choice_exposes_ordered_generic_parameter_identities() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let param_list_id = register_param_list(&mut env, &mut string_table, &["T", "U"]);

    let first_type_id = env
        .type_id_for_generic_parameter(
            env.generic_parameters(param_list_id).unwrap().parameters[0].id,
        )
        .expect("first generic parameter must have a TypeId");
    let second_type_id = env
        .type_id_for_generic_parameter(
            env.generic_parameters(param_list_id).unwrap().parameters[1].id,
        )
        .expect("second generic parameter must have a TypeId");

    let variant_fields = Box::new([
        field_def("first", first_type_id, &mut string_table, &mut path_fork),
        field_def("second", second_type_id, &mut string_table, &mut path_fork),
    ]);
    let variant = record_variant("Pair", variant_fields, &mut string_table);
    let (_nominal_id, type_id) = register_choice(
        &mut env,
        &mut string_table,
        "Result",
        Box::new([variant]),
        Some(param_list_id),
        &mut path_fork,
    );

    let root = choice_root(
        "Result",
        type_id,
        vec![crate::compiler_frontend::ast::ast_nodes::ChoiceVariant {
            id: string_table.intern("Pair"),
            payload: crate::compiler_frontend::ast::ast_nodes::ChoiceVariantPayload::Record {
                fields: vec![
                    field_declaration("first", first_type_id, &mut string_table, &mut path_fork),
                    field_declaration("second", second_type_id, &mut string_table, &mut path_fork),
                ],
            },
            span: None,
        }],
        &mut string_table,
        &mut path_fork,
    );
    let binding = export_binding("Result", OriginDeclarationId::Type(choice_origin("Result")));
    let nominal_map = nominal_origins_map(
        vec![("Result", choice_origin("Result"))],
        &mut string_table,
        &mut path_fork,
    );

    let declarations = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        FxHashMap::default(),
        &DraftRefs {
            nominal_origins: &nominal_map,
            trait_origins: &FxHashMap::default(),
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    )
    .expect("generic choice projection should succeed");

    let choice = declaration_choice(&declarations, "Result");
    let expected_origin = GenericDeclarationOrigin::nominal_type(choice_origin("Result"))
        .expect("choice origin must be a valid generic declaration owner");
    let expected_first =
        ExportedGenericParameterIdentity::new(expected_origin.clone(), 0, "T".to_owned());
    let expected_second =
        ExportedGenericParameterIdentity::new(expected_origin.clone(), 1, "U".to_owned());

    assert_eq!(
        choice
            .generic_parameters
            .iter()
            .map(|surface| &surface.identity)
            .collect::<Vec<_>>(),
        &[&expected_first, &expected_second],
        "the generic choice must expose its parameters in declaration-local order"
    );
}

#[test]
fn generic_parameter_identities_are_stable_across_donor_local_allocation() {
    // Two independent TypeEnvironments register the same single-parameter generic list, but one
    // environment first registers a throwaway generic parameter list through the ordinary
    // registration owner so its target parameter is allocated from a higher donor-local counter.
    // The donor-local GenericParameterId allocations must differ, yet the projected
    // ExportedGenericParameterIdentity must be identical because it derives from the stable
    // declaration origin and declaration-local position, not the donor-local id.
    let function_name = "identity";
    let make_draft = |perturb: bool| {
        let mut env = TypeEnvironment::new();
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        if perturb {
            let _ = register_single_param_list(&mut env, &mut string_table, "Perturb");
        }
        let param_list_id = register_single_param_list(&mut env, &mut string_table, "T");
        let target_local_id = env
            .generic_parameters(param_list_id)
            .expect("target generic parameter list must resolve")
            .parameters[0]
            .id;
        let generic_type_id = env
            .type_id_for_generic_parameter(target_local_id)
            .expect("generic parameter must have a TypeId");

        let param = param_declaration("value", generic_type_id, &mut string_table, &mut path_fork);
        let signature = free_function_signature(vec![param], vec![generic_type_id]);
        let root = function_root(
            function_name,
            signature,
            Some(param_list_id),
            &mut string_table,
            &mut path_fork,
        );

        let binding = export_binding(
            function_name,
            OriginDeclarationId::Function(free_function_origin(function_name)),
        );

        let declarations = build_draft(
            vec![root],
            Vec::new(),
            vec![binding],
            FxHashMap::default(),
            &DraftRefs {
                nominal_origins: &FxHashMap::default(),
                trait_origins: &FxHashMap::default(),
                env: &env,
                string_table: &string_table,
                path_fork: &path_fork,
            },
        )
        .expect("projection should succeed");
        (declarations, target_local_id)
    };

    let (declarations_a, local_id_a) = make_draft(false);
    let (declarations_b, local_id_b) = make_draft(true);

    assert_ne!(
        local_id_a, local_id_b,
        "the two environments must allocate different donor-local GenericParameterIds so the \
         stability premise is real"
    );
    assert_eq!(
        generic_identity_list(declaration_function(&declarations_a, function_name)),
        generic_identity_list(declaration_function(&declarations_b, function_name)),
        "exported generic parameter identities must be stable across donor-local \
         GenericParameterId allocation"
    );
}

#[test]
fn unrestricted_and_numeric_slots_project_distinct_public_limits() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let param_list_id = register_param_list_with_limits(
        &mut env,
        &mut string_table,
        &[
            ("Item", GenericLimit::Unrestricted),
            ("Number", GenericLimit::Numeric(NumericFamily::Float)),
        ],
    );
    let slots = &env.generic_parameters(param_list_id).unwrap().parameters;
    let item_type = env.type_id_for_generic_parameter(slots[0].id).unwrap();
    let number_type = env.type_id_for_generic_parameter(slots[1].id).unwrap();

    let item = param_declaration("item", item_type, &mut string_table, &mut path_fork);
    let number = param_declaration("number", number_type, &mut string_table, &mut path_fork);
    let signature = free_function_signature(vec![item, number], vec![item_type, number_type]);
    let root = function_root(
        "identity",
        signature,
        Some(param_list_id),
        &mut string_table,
        &mut path_fork,
    );

    let binding = export_binding(
        "identity",
        OriginDeclarationId::Function(free_function_origin("identity")),
    );

    let declarations = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        FxHashMap::default(),
        &DraftRefs {
            nominal_origins: &FxHashMap::default(),
            trait_origins: &FxHashMap::default(),
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    )
    .expect("limits without trait dependencies should project");

    let function = declaration_function(&declarations, "identity");
    let slots = generic_parameters(function);
    assert_eq!(slots[0].limit, GenericLimit::Unrestricted);
    assert_eq!(slots[1].limit, GenericLimit::Numeric(NumericFamily::Float));
    let mut changed = slots[1].clone();
    changed.limit = GenericLimit::Numeric(NumericFamily::Float32Plus);
    assert_ne!(slots[1], changed);
}

#[test]
fn generic_parameter_with_source_trait_bound_projects_canonical_source_identity() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let source_trait_id = TraitId(0);
    let param_list_id = register_param_list_with_limits(
        &mut env,
        &mut string_table,
        &[(
            "T",
            GenericLimit::Trait {
                identity: source_trait_id,
                direct: false,
            },
        )],
    );

    let generic_type_id = env
        .type_id_for_generic_parameter(
            env.generic_parameters(param_list_id).unwrap().parameters[0].id,
        )
        .unwrap();

    let param = param_declaration("value", generic_type_id, &mut string_table, &mut path_fork);
    let signature = free_function_signature(vec![param], vec![generic_type_id]);
    let root = function_root(
        "render",
        signature,
        Some(param_list_id),
        &mut string_table,
        &mut path_fork,
    );

    let trait_path = path("RENDERABLE", &mut string_table, &mut path_fork);
    let mut trait_source_facts = FxHashMap::default();
    trait_source_facts.insert(
        source_trait_id,
        crate::compiler_frontend::ast::ResolvedTraitSourceFact::Source(trait_path),
    );

    let mut trait_origins = FxHashMap::default();
    trait_origins.insert(trait_path, trait_origin("RENDERABLE"));

    let binding = export_binding(
        "render",
        OriginDeclarationId::Function(free_function_origin("render")),
    );

    let declarations = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        trait_source_facts,
        &DraftRefs {
            nominal_origins: &FxHashMap::default(),
            trait_origins: &trait_origins,
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    )
    .expect("source trait bound should project");

    let function = declaration_function(&declarations, "render");
    assert_eq!(
        generic_parameters(function)[0].limit,
        GenericLimit::Trait {
            identity: CanonicalTraitIdentity::Source(trait_origin("RENDERABLE")),
            direct: false,
        },
        "a source trait bound must project to its canonical source identity"
    );
}

#[test]
fn generic_parameter_with_displayable_core_bound_projects_canonical_core_identity() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let displayable_trait_id = TraitId(0);
    let param_list_id = register_param_list_with_limits(
        &mut env,
        &mut string_table,
        &[(
            "T",
            GenericLimit::Trait {
                identity: displayable_trait_id,
                direct: false,
            },
        )],
    );

    let generic_type_id = env
        .type_id_for_generic_parameter(
            env.generic_parameters(param_list_id).unwrap().parameters[0].id,
        )
        .unwrap();

    let param = param_declaration("value", generic_type_id, &mut string_table, &mut path_fork);
    let signature = free_function_signature(vec![param], vec![generic_type_id]);
    let root = function_root(
        "display",
        signature,
        Some(param_list_id),
        &mut string_table,
        &mut path_fork,
    );

    let mut trait_source_facts = FxHashMap::default();
    trait_source_facts.insert(
        displayable_trait_id,
        crate::compiler_frontend::ast::ResolvedTraitSourceFact::Core(
            crate::compiler_frontend::traits::environment::CoreTraitKind::Displayable,
        ),
    );

    let binding = export_binding(
        "display",
        OriginDeclarationId::Function(free_function_origin("display")),
    );

    let declarations = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        trait_source_facts,
        &DraftRefs {
            nominal_origins: &FxHashMap::default(),
            trait_origins: &FxHashMap::default(),
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    )
    .expect("displayable core bound should project");

    let function = declaration_function(&declarations, "display");
    assert_eq!(
        generic_parameters(function)[0].limit,
        GenericLimit::Trait {
            identity: CanonicalTraitIdentity::Core(CanonicalCoreTraitIdentity::Displayable),
            direct: false,
        },
        "a Displayable core bound must project to its canonical core identity"
    );
}

#[test]
fn independent_source_and_core_limits_preserve_slot_order() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let source_trait_id = TraitId(0);
    let displayable_trait_id = TraitId(1);
    let cast_trait_id = TraitId(2);

    let param_list_id = register_param_list_with_limits(
        &mut env,
        &mut string_table,
        &[
            (
                "Render",
                GenericLimit::Trait {
                    identity: source_trait_id,
                    direct: false,
                },
            ),
            (
                "Display",
                GenericLimit::Trait {
                    identity: displayable_trait_id,
                    direct: false,
                },
            ),
            (
                "Convert",
                GenericLimit::Trait {
                    identity: cast_trait_id,
                    direct: false,
                },
            ),
        ],
    );

    let parameters = ["source", "display", "cast"]
        .into_iter()
        .zip(&env.generic_parameters(param_list_id).unwrap().parameters)
        .map(|(name, parameter)| {
            let type_id = env.type_id_for_generic_parameter(parameter.id).unwrap();
            param_declaration(name, type_id, &mut string_table, &mut path_fork)
        })
        .collect();
    let signature = free_function_signature(parameters, Vec::new());
    let root = function_root(
        "multi",
        signature,
        Some(param_list_id),
        &mut string_table,
        &mut path_fork,
    );

    let source_trait_path = path("RENDERABLE", &mut string_table, &mut path_fork);
    let mut trait_source_facts = FxHashMap::default();
    trait_source_facts.insert(
        source_trait_id,
        crate::compiler_frontend::ast::ResolvedTraitSourceFact::Source(source_trait_path),
    );
    trait_source_facts.insert(
        displayable_trait_id,
        crate::compiler_frontend::ast::ResolvedTraitSourceFact::Core(
            crate::compiler_frontend::traits::environment::CoreTraitKind::Displayable,
        ),
    );
    trait_source_facts.insert(
        cast_trait_id,
        crate::compiler_frontend::ast::ResolvedTraitSourceFact::Core(
            crate::compiler_frontend::traits::environment::CoreTraitKind::Castable {
                target: BuiltinCastTarget::String,
                fallibility: BuiltinCastFallibility::Infallible,
            },
        ),
    );

    let mut trait_origins = FxHashMap::default();
    trait_origins.insert(source_trait_path, trait_origin("RENDERABLE"));

    let binding = export_binding(
        "multi",
        OriginDeclarationId::Function(free_function_origin("multi")),
    );

    let declarations = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        trait_source_facts,
        &DraftRefs {
            nominal_origins: &FxHashMap::default(),
            trait_origins: &trait_origins,
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    )
    .expect("independent limits should project in slot order");

    let function = declaration_function(&declarations, "multi");
    let expected = [
        CanonicalTraitIdentity::Source(trait_origin("RENDERABLE")),
        CanonicalTraitIdentity::Core(CanonicalCoreTraitIdentity::Displayable),
        CanonicalTraitIdentity::Core(CanonicalCoreTraitIdentity::Castable {
            target: BuiltinCastTarget::String,
            fallibility: BuiltinCastFallibility::Infallible,
        }),
    ];
    for (position, identity) in expected.into_iter().enumerate() {
        let parameter = &generic_parameters(function)[position];
        assert_eq!(
            parameter.limit,
            GenericLimit::Trait {
                identity,
                direct: false
            }
        );
        assert_eq!(
            function.parameters[position].type_identity,
            CanonicalTypeIdentity::GenericParameter(parameter.identity.clone()),
        );
    }
}

#[test]
fn missing_trait_source_fact_is_infrastructure_failure() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let unknown_trait_id = TraitId(99);
    let param_list_id = register_param_list_with_limits(
        &mut env,
        &mut string_table,
        &[(
            "T",
            GenericLimit::Trait {
                identity: unknown_trait_id,
                direct: false,
            },
        )],
    );

    let generic_type_id = env
        .type_id_for_generic_parameter(
            env.generic_parameters(param_list_id).unwrap().parameters[0].id,
        )
        .unwrap();

    let param = param_declaration("value", generic_type_id, &mut string_table, &mut path_fork);
    let signature = free_function_signature(vec![param], vec![generic_type_id]);
    let root = function_root(
        "missing",
        signature,
        Some(param_list_id),
        &mut string_table,
        &mut path_fork,
    );

    let binding = export_binding(
        "missing",
        OriginDeclarationId::Function(free_function_origin("missing")),
    );

    let result = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        FxHashMap::default(),
        &DraftRefs {
            nominal_origins: &FxHashMap::default(),
            trait_origins: &FxHashMap::default(),
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    );

    let error = expect_infrastructure_failure(result.expect_err("missing trait source fact"));
    assert!(error.message.contains("has no retained trait source fact"));
}

#[test]
fn direct_and_named_inputs_share_contract_only_when_their_relationships_match() {
    let project = |names: [&str; 3], direct, same_input| {
        let mut env = TypeEnvironment::new();
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let trait_id = TraitId(0);
        let trait_limit = GenericLimit::Trait {
            identity: trait_id,
            direct,
        };
        let parameters = [
            (names[0], trait_limit),
            (names[1], GenericLimit::Unrestricted),
            (names[2], trait_limit),
        ];
        let parameters = if same_input {
            &parameters[..2]
        } else {
            &parameters[..]
        };
        let list_id = register_param_list_with_limits(&mut env, &mut string_table, parameters);
        let parameter_type = |position: usize| {
            let parameter = &env.generic_parameters(list_id).unwrap().parameters[position];
            env.type_id_for_generic_parameter(parameter.id).unwrap()
        };
        let last_position = if same_input { 0 } else { 2 };
        let arguments = [0, 1, last_position, 1]
            .into_iter()
            .zip(["first", "second", "third", "fourth"])
            .map(|(position, name)| {
                param_declaration(
                    name,
                    parameter_type(position),
                    &mut string_table,
                    &mut path_fork,
                )
            })
            .collect();
        let root = function_root(
            "render",
            free_function_signature(arguments, vec![parameter_type(1)]),
            Some(list_id),
            &mut string_table,
            &mut path_fork,
        );
        let source_fact = crate::compiler_frontend::ast::ResolvedTraitSourceFact::Imported(
            trait_origin("RENDERABLE"),
        );
        build_draft(
            vec![root],
            Vec::new(),
            vec![export_binding(
                "render",
                OriginDeclarationId::Function(free_function_origin("render")),
            )],
            FxHashMap::from_iter([(trait_id, source_fact)]),
            &DraftRefs {
                nominal_origins: &FxHashMap::default(),
                trait_origins: &FxHashMap::default(),
                env: &env,
                string_table: &string_table,
                path_fork: &path_fork,
            },
        )
        .expect("valid generic parameters project")
    };

    let direct = project(["RENDERABLE", "Item", "RENDERABLE"], true, false);
    let direct = declaration_function(&direct, "render");
    let named = project(["Text", "Element", "Other"], false, false);
    let named = declaration_function(&named, "render");
    let linked = project(["Text", "Element", "Other"], false, true);
    let linked = declaration_function(&linked, "render");
    assert_eq!(direct, named);
    assert_ne!(direct, linked);
    let slots = generic_parameters(direct);
    assert_eq!(slots[0].identity.authored_name(), "RENDERABLE");
    assert_eq!(slots[2].identity.authored_name(), "RENDERABLE");
    assert!(slots[0].limit.is_direct());
    assert!(slots[2].limit.is_direct());
    assert_ne!(slots[0].identity, slots[2].identity);
    let named_slots = generic_parameters(named);
    let direct_slots: HashSet<_> = slots.iter().collect();
    assert!(named_slots.iter().all(|slot| direct_slots.contains(slot)));
}

#[test]
fn source_trait_bound_resolves_to_provider_module_origin_not_active_origin() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let source_trait_id = TraitId(0);
    let param_list_id = register_param_list_with_limits(
        &mut env,
        &mut string_table,
        &[(
            "T",
            GenericLimit::Trait {
                identity: source_trait_id,
                direct: false,
            },
        )],
    );

    let generic_type_id = env
        .type_id_for_generic_parameter(
            env.generic_parameters(param_list_id).unwrap().parameters[0].id,
        )
        .unwrap();

    let param = param_declaration("value", generic_type_id, &mut string_table, &mut path_fork);
    let signature = free_function_signature(vec![param], vec![generic_type_id]);
    let root = function_root(
        "render",
        signature,
        Some(param_list_id),
        &mut string_table,
        &mut path_fork,
    );

    let trait_path = path("RENDERABLE", &mut string_table, &mut path_fork);
    let mut trait_source_facts = FxHashMap::default();
    trait_source_facts.insert(
        source_trait_id,
        crate::compiler_frontend::ast::ResolvedTraitSourceFact::Source(trait_path),
    );

    // The trait is defined by an imported provider module whose origin differs from the
    // active module that owns the generic function. The projection must resolve the bound to
    // the trait's provider module origin, never the active function module origin.
    let provider_origin = module_origin("provider");
    let provider_trait_origin = OriginTraitId::new(provider_origin, "RENDERABLE".to_owned());

    let mut trait_origins = FxHashMap::default();
    trait_origins.insert(trait_path, provider_trait_origin.clone());

    let binding = export_binding(
        "render",
        OriginDeclarationId::Function(free_function_origin("render")),
    );

    let declarations = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        trait_source_facts,
        &DraftRefs {
            nominal_origins: &FxHashMap::default(),
            trait_origins: &trait_origins,
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    )
    .expect("a source trait bound from a provider module should project");

    let function = declaration_function(&declarations, "render");
    assert_eq!(
        generic_parameters(function)[0].limit,
        GenericLimit::Trait {
            identity: CanonicalTraitIdentity::Source(provider_trait_origin),
            direct: false,
        },
        "a source-bound trait must resolve to its provider module origin, not the active module origin"
    );
}

// ---------------------------------------------------------------------------
//  Declaration-owned free-function parameter access
// ---------------------------------------------------------------------------

/// Build and project one exported non-generic free function with the given single parameter
/// declaration, returning the projected function semantics so the access contract can be
/// asserted on the final declaration record.
fn project_free_function_with_parameter(
    parameter: FunctionParameter,
    env: &TypeEnvironment,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> crate::compiler_frontend::public_interface::PublicFunctionSemantics {
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let signature = free_function_signature(vec![parameter], vec![int_id]);
    let root = function_root("render", signature, None, string_table, path_fork);
    let binding = export_binding(
        "render",
        OriginDeclarationId::Function(free_function_origin("render")),
    );
    let declarations = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        FxHashMap::default(),
        &DraftRefs {
            nominal_origins: &FxHashMap::default(),
            trait_origins: &FxHashMap::default(),
            env,
            string_table,
            path_fork: &*path_fork,
        },
    )
    .expect("free function projection should succeed");
    declaration_function(&declarations, "render").clone()
}

#[test]
fn shared_free_function_parameter_projects_shared_access() {
    let env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let function = project_free_function_with_parameter(
        param_declaration("value", int_id, &mut string_table, &mut path_fork),
        &env,
        &mut string_table,
        &mut path_fork,
    );

    assert_eq!(
        function.parameters[0].access,
        PublicCallParameterAccess::Shared,
        "an immutable parameter projects declaration-owned shared access"
    );
    assert!(
        matches!(function.category, PublicFunctionCategory::ConcreteLocal),
        "a non-generic free function remains a concrete-local declaration"
    );
}

#[test]
fn mutable_free_function_parameter_projects_mutable_access() {
    let env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let function = project_free_function_with_parameter(
        mutable_param_declaration("value", int_id, &mut string_table, &mut path_fork),
        &env,
        &mut string_table,
        &mut path_fork,
    );

    assert_eq!(
        function.parameters[0].access,
        PublicCallParameterAccess::Mutable,
        "a mutable parameter projects declaration-owned mutable access"
    );
    assert!(
        matches!(function.category, PublicFunctionCategory::ConcreteLocal),
        "a non-generic free function remains a concrete-local declaration"
    );
}

#[test]
fn generic_free_function_retains_mutable_parameter_access_without_concrete_summary() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let param_list_id = register_single_param_list(&mut env, &mut string_table, "T");
    let generic_type_id = env
        .type_id_for_generic_parameter(
            env.generic_parameters(param_list_id).unwrap().parameters[0].id,
        )
        .expect("generic parameter must have a TypeId");

    let parameter =
        mutable_param_declaration("value", generic_type_id, &mut string_table, &mut path_fork);
    let signature = free_function_signature(vec![parameter], vec![generic_type_id]);
    let root = function_root(
        "identity",
        signature,
        Some(param_list_id),
        &mut string_table,
        &mut path_fork,
    );
    let binding = export_binding(
        "identity",
        OriginDeclarationId::Function(free_function_origin("identity")),
    );
    let declarations = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        FxHashMap::default(),
        &DraftRefs {
            nominal_origins: &FxHashMap::default(),
            trait_origins: &FxHashMap::default(),
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    )
    .expect("generic function projection should succeed");

    let function = declaration_function(&declarations, "identity");
    assert!(
        matches!(
            function.category,
            PublicFunctionCategory::GenericTemplate(_)
        ),
        "a generic free function remains a generic-template declaration, not a concrete callable"
    );
    assert_eq!(
        function.parameters[0].access,
        PublicCallParameterAccess::Mutable,
        "a generic declaration retains declaration-owned mutable access before a concrete generated summary exists"
    );
}

// ---------------------------------------------------------------------------
//  Nested option/collection and imported public nominal references
// ---------------------------------------------------------------------------

#[test]
fn projects_nested_collection_and_option_types() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let collection_id = env.intern_collection(int_id, None);
    let option_id = env.intern_option(collection_id);

    let param = param_declaration("items", option_id, &mut string_table, &mut path_fork);
    let signature = free_function_signature(vec![param], vec![collection_id]);
    let root = function_root(
        "collect",
        signature,
        None,
        &mut string_table,
        &mut path_fork,
    );

    let binding = export_binding(
        "collect",
        OriginDeclarationId::Function(free_function_origin("collect")),
    );

    let declarations = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        FxHashMap::default(),
        &DraftRefs {
            nominal_origins: &FxHashMap::default(),
            trait_origins: &FxHashMap::default(),
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    )
    .expect("nested constructed type projection should succeed");

    let function = declaration_function(&declarations, "collect");
    assert_eq!(
        &function.parameters[0].type_identity,
        &CanonicalTypeIdentity::Option(Box::new(CanonicalTypeIdentity::Collection {
            element: Box::new(CanonicalTypeIdentity::Builtin(
                CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
            )),
            fixed_capacity: None,
        })),
        "nested option(collection(int)) must project recursively"
    );

    let PublicCallableReturnContract::Returns { success, .. } = &function.return_contract else {
        panic!("an ordinary success slot must project an ordinary return contract");
    };
    assert_eq!(
        &success[0].type_identity,
        &CanonicalTypeIdentity::Collection {
            element: Box::new(CanonicalTypeIdentity::Builtin(
                CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
            )),
            fixed_capacity: None,
        }
    );
}

#[test]
fn projects_imported_public_nominal_reference_to_provider_origin() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    // An imported public struct "Imported" owned by a different module origin.
    let (_imported_nominal_id, imported_type_id) = register_struct(
        &mut env,
        &mut string_table,
        "Imported",
        empty_fields(),
        None,
        &mut path_fork,
    );

    // A directly-defined public struct "Widget" with a field of the imported type.
    let fields = Box::new([field_def(
        "value",
        imported_type_id,
        &mut string_table,
        &mut path_fork,
    )]);
    let (_widget_nominal_id, widget_type_id) = register_struct(
        &mut env,
        &mut string_table,
        "Widget",
        fields,
        None,
        &mut path_fork,
    );

    let root = struct_root(
        "Widget",
        widget_type_id,
        vec![field_declaration(
            "value",
            imported_type_id,
            &mut string_table,
            &mut path_fork,
        )],
        &mut string_table,
        &mut path_fork,
    );

    let binding = export_binding("Widget", OriginDeclarationId::Type(struct_origin("Widget")));

    // The expanded nominal origin index carries both the active-root nominal (Widget) and the
    // imported project-graph nominal (Imported) with its provider module origin.
    let nominal_map = nominal_origins_map(
        vec![
            ("Widget", struct_origin("Widget")),
            ("Imported", imported_struct_origin("Imported")),
        ],
        &mut string_table,
        &mut path_fork,
    );

    let declarations = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        FxHashMap::default(),
        &DraftRefs {
            nominal_origins: &nominal_map,
            trait_origins: &FxHashMap::default(),
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    )
    .expect("imported nominal projection should succeed");

    let nominal = declaration_struct(&declarations, "Widget");
    assert_eq!(nominal.fields[0].name.as_str(), "value");
    assert_eq!(
        &nominal.fields[0].type_identity,
        &CanonicalTypeIdentity::SourceNominal(imported_struct_origin("Imported")),
        "a directly-defined public field referencing an imported public nominal must project \
         to SourceNominal(provider_origin), not the active module origin"
    );
}

#[test]
fn imported_nominal_required_but_absent_from_index_is_infrastructure_failure() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let (_imported_nominal_id, imported_type_id) = register_struct(
        &mut env,
        &mut string_table,
        "Imported",
        empty_fields(),
        None,
        &mut path_fork,
    );

    let fields = Box::new([field_def(
        "value",
        imported_type_id,
        &mut string_table,
        &mut path_fork,
    )]);
    let (_widget_nominal_id, widget_type_id) = register_struct(
        &mut env,
        &mut string_table,
        "Widget",
        fields,
        None,
        &mut path_fork,
    );

    let root = struct_root(
        "Widget",
        widget_type_id,
        vec![field_declaration(
            "value",
            imported_type_id,
            &mut string_table,
            &mut path_fork,
        )],
        &mut string_table,
        &mut path_fork,
    );

    let binding = export_binding("Widget", OriginDeclarationId::Type(struct_origin("Widget")));

    // The index carries only the active-root nominal; "Imported" is absent, so its required
    // nominal reference cannot resolve and must fail with a precise InfrastructureFailure rather than a
    // path/display identity fallback.
    let nominal_map = nominal_origins_map(
        vec![("Widget", struct_origin("Widget"))],
        &mut string_table,
        &mut path_fork,
    );

    let result = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        FxHashMap::default(),
        &DraftRefs {
            nominal_origins: &nominal_map,
            trait_origins: &FxHashMap::default(),
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    );
    assert!(
        result.is_err(),
        "a public field referencing an imported nominal absent from the source-nominal origin \
         index (None owner) must be an InfrastructureFailure"
    );
}

// ---------------------------------------------------------------------------
//  InfrastructureFailure totality failures
// ---------------------------------------------------------------------------

#[test]
fn missing_nominal_origin_is_infrastructure_failure() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let fields = Box::new([field_def("x", int_id, &mut string_table, &mut path_fork)]);
    let (_nominal_id, type_id) = register_struct(
        &mut env,
        &mut string_table,
        "Point",
        fields,
        None,
        &mut path_fork,
    );

    let root = struct_root(
        "Point",
        type_id,
        Vec::new(),
        &mut string_table,
        &mut path_fork,
    );
    let binding = export_binding("Point", OriginDeclarationId::Type(struct_origin("Point")));

    // Empty nominal map: the struct is not a registered public nominal origin.
    let result = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        FxHashMap::default(),
        &DraftRefs {
            nominal_origins: &FxHashMap::default(),
            trait_origins: &FxHashMap::default(),
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    );
    assert!(
        result.is_err(),
        "a struct whose nominal path is not in the public nominal-type origin index must fail"
    );
}

#[test]
fn category_mismatch_between_root_and_binding_is_infrastructure_failure() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let (_nominal_id, type_id) = register_struct(
        &mut env,
        &mut string_table,
        "Widget",
        empty_fields(),
        None,
        &mut path_fork,
    );

    let root = struct_root(
        "Widget",
        type_id,
        Vec::new(),
        &mut string_table,
        &mut path_fork,
    );

    // The root is a struct but the binding origin says it is a constant.
    let binding = export_binding(
        "Widget",
        OriginDeclarationId::Constant(constant_origin("Widget")),
    );
    let nominal_map = nominal_origins_map(
        vec![("Widget", struct_origin("Widget"))],
        &mut string_table,
        &mut path_fork,
    );

    let result = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        FxHashMap::default(),
        &DraftRefs {
            nominal_origins: &nominal_map,
            trait_origins: &FxHashMap::default(),
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    );
    assert!(
        result.is_err(),
        "a struct root matched to a constant binding must fail"
    );
}

#[test]
fn unregistered_generic_parameter_in_signature_is_infrastructure_failure() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let param_list_id = register_single_param_list(&mut env, &mut string_table, "T");
    let generic_type_id = env
        .type_id_for_generic_parameter(
            env.generic_parameters(param_list_id).unwrap().parameters[0].id,
        )
        .expect("generic parameter must have a TypeId");

    let param = param_declaration("value", generic_type_id, &mut string_table, &mut path_fork);
    let signature = free_function_signature(vec![param], vec![generic_type_id]);

    // Create the root WITHOUT the generic_parameter_list_id, so the resolver won't register it.
    let root = function_root(
        "missing_generic",
        signature,
        None,
        &mut string_table,
        &mut path_fork,
    );
    let binding = export_binding(
        "missing_generic",
        OriginDeclarationId::Function(free_function_origin("missing_generic")),
    );

    let result = build_draft(
        vec![root],
        Vec::new(),
        vec![binding],
        FxHashMap::default(),
        &DraftRefs {
            nominal_origins: &FxHashMap::default(),
            trait_origins: &FxHashMap::default(),
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    );
    assert!(
        result.is_err(),
        "a generic parameter whose owner was not registered must be an InfrastructureFailure"
    );
}

#[test]
fn non_trait_binding_without_matching_root_is_infrastructure_failure() {
    let env = TypeEnvironment::new();
    let string_table = StringTable::new();
    let path_fork = PathInternerFork::empty();
    // A binding with no matching root in the root table.
    let binding = export_binding(
        "orphan",
        OriginDeclarationId::Function(free_function_origin("orphan")),
    );

    let result = build_draft(
        Vec::new(),
        Vec::new(),
        vec![binding],
        FxHashMap::default(),
        &DraftRefs {
            nominal_origins: &FxHashMap::default(),
            trait_origins: &FxHashMap::default(),
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    );
    assert!(
        result.is_err(),
        "a non-trait binding with no matching root must be an InfrastructureFailure"
    );
}

#[test]
fn unmatched_extra_root_is_infrastructure_failure() {
    let env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    // A root with no matching export binding.
    let root = constant_root("extra", int_id, &mut string_table, &mut path_fork);

    let result = build_draft(
        vec![root],
        Vec::new(),
        Vec::new(),
        FxHashMap::default(),
        &DraftRefs {
            nominal_origins: &FxHashMap::default(),
            trait_origins: &FxHashMap::default(),
            env: &env,
            string_table: &string_table,
            path_fork: &path_fork,
        },
    );
    assert!(
        result.is_err(),
        "a root with no matching export binding must be an InfrastructureFailure"
    );
}

#[test]
fn distinct_type_root_paths_cannot_share_a_canonical_origin() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let first_path = path("first/box", &mut string_table, &mut path_fork);
    let second_path = path("second/box", &mut string_table, &mut path_fork);
    let constant_type = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let roots = [first_path, second_path].map(|path| ResolvedPublicTypeRoot {
        path,
        kind: ResolvedPublicTypeRootKind::Constant {
            type_id: constant_type,
        },
    });
    let origin = OriginDeclarationId::Constant(constant_origin("box"));
    let local_origins = FxHashMap::from_iter([(first_path, origin.clone()), (second_path, origin)]);

    let Err(error) = RootIndex::new(&roots, &local_origins) else {
        panic!("two roots claimed one canonical origin");
    };
    assert!(error.message.contains("share the canonical origin"));
}

// ---------------------------------------------------------------------------
//  Declaration-owned receiver-method parameter access (non-generic)
// ---------------------------------------------------------------------------

/// Build and project one exported non-generic struct with a single receiver method, returning
/// the projected receiver-method semantics so the receiver parameter access contract can be
/// asserted on the final declaration record.
enum ReceiverAccessFixture {
    Shared,
    Mutable,
}

fn project_struct_with_receiver_method(
    method_name: &str,
    access: ReceiverAccessFixture,
    env: &mut TypeEnvironment,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> crate::compiler_frontend::public_interface::PublicReceiverMethodSemantics {
    let receiver_path = path("Counter", string_table, path_fork);
    let (_, struct_type_id) = register_struct_at_path(env, receiver_path, empty_fields(), None);
    let root = struct_root(
        "Counter",
        struct_type_id,
        Vec::new(),
        string_table,
        path_fork,
    );
    let binding = export_binding(
        "Counter",
        OriginDeclarationId::Type(struct_origin("Counter")),
    );
    let nominal_origins = nominal_origins_map(
        vec![("Counter", struct_origin("Counter"))],
        string_table,
        path_fork,
    );

    let mut receiver_parameter = param_declaration("this", struct_type_id, string_table, path_fork);
    let receiver_mutable = matches!(access, ReceiverAccessFixture::Mutable);
    if receiver_mutable {
        receiver_parameter.value_mode = ValueMode::MutableReference;
    }

    let mut entry = receiver_entry(
        path(method_name, string_table, path_fork),
        ReceiverKey::Custom(receiver_path),
        FunctionSignature {
            parameters: vec![receiver_parameter],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
    );
    entry.receiver_mutable = receiver_mutable;

    let table = root_table(vec![root], vec![entry], FxHashMap::default());
    let local_origins = FxHashMap::from_iter([(receiver_path, binding.origin().clone())]);
    let export_seed = DirectExportSeed::new(active_module_origin(), vec![binding], local_origins);
    let projection_input = AstPublicInterfaceProjectionInput {
        root_table: table,
        trait_roots: Vec::new(),
        callable_body_provenance: Default::default(),
    };
    let registry = ExternalPackageRegistry::new();
    let declarations = PublicInterfaceDraftBuilder::new(PublicInterfaceDraftBuilderInput {
        path_fork: &*path_fork,
        export_seed,
        public_interface_projection_input: projection_input,
        public_source_nominal_type_origins: &nominal_origins,
        public_source_trait_origins: &FxHashMap::default(),
        type_environment: env,
        external_registry: &registry,
        string_table,
        generic_function_templates: &FxHashMap::default(),
        const_values: &ConstValueStore::default(),
        module_resources: None,
    })
    .build(&mut Default::default())
    .map(|result| result.draft.declarations)
    .expect("receiver-method projection should succeed");

    let struct_semantics = declaration_struct(&declarations, "Counter");
    assert_eq!(
        struct_semantics.receiver_methods.len(),
        1,
        "one receiver method must attach to the struct declaration record"
    );
    struct_semantics.receiver_methods[0].clone()
}

#[test]
fn shared_receiver_method_projects_shared_access() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let method = project_struct_with_receiver_method(
        "value",
        ReceiverAccessFixture::Shared,
        &mut env,
        &mut string_table,
        &mut path_fork,
    );

    assert_eq!(
        method.parameters[0].access,
        PublicCallParameterAccess::Shared,
        "an immutable receiver projects declaration-owned shared access"
    );
    assert!(
        matches!(
            method.category,
            crate::compiler_frontend::public_interface::PublicReceiverMethodCategory::ConcreteLocal
        ),
        "a non-generic receiver method remains a concrete-local declaration"
    );
}

#[test]
fn mutable_receiver_method_projects_mutable_access() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let method = project_struct_with_receiver_method(
        "reset",
        ReceiverAccessFixture::Mutable,
        &mut env,
        &mut string_table,
        &mut path_fork,
    );

    assert_eq!(
        method.parameters[0].access,
        PublicCallParameterAccess::Mutable,
        "a mutable receiver projects declaration-owned mutable access"
    );
    assert!(
        matches!(
            method.category,
            crate::compiler_frontend::public_interface::PublicReceiverMethodCategory::ConcreteLocal
        ),
        "a non-generic receiver method remains a concrete-local declaration"
    );
}

// ---------------------------------------------------------------------------
//  Receiver-method exact-origin join and mismatch rejection
// ---------------------------------------------------------------------------

fn module_path(
    module: &str,
    name: &str,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PathId {
    let module_path = path_fork
        .try_intern_portable_path(module, string_table)
        .expect("test path fits");
    path_fork
        .try_intern_child(module_path, string_table.intern(name))
        .expect("test path fits")
}

#[test]
fn receiver_methods_join_by_exact_origin_not_rendered_name() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    // Two same-named nominals "Counter" in different modules, with distinct canonical paths.
    let shapes_path = module_path("shapes", "Counter", &mut string_table, &mut path_fork);
    let imports_path = module_path("imports", "Counter", &mut string_table, &mut path_fork);
    let (_shapes_nominal_id, _) =
        register_struct_at_path(&mut env, shapes_path, empty_fields(), None);
    let (_imports_nominal_id, _) =
        register_struct_at_path(&mut env, imports_path, empty_fields(), None);

    let shapes_origin = struct_origin("Counter");
    let imports_origin = imported_struct_origin("Counter");

    let local_origins = FxHashMap::from_iter([
        (
            shapes_path,
            OriginDeclarationId::Type(shapes_origin.clone()),
        ),
        (
            imports_path,
            OriginDeclarationId::Type(imports_origin.clone()),
        ),
    ]);

    // A "tick" method on each receiver. Rendered names collide ("Counter::tick"), so only the
    // exact stable origin can join the right entry.
    let tick_shapes_path = module_path("shapes", "tick", &mut string_table, &mut path_fork);
    let tick_imports_path = module_path("imports", "tick", &mut string_table, &mut path_fork);
    let mut make_entry =
        |method_path: PathId, receiver_path: PathId, string_table: &mut StringTable| {
            let param = param_declaration("delta", int_id, string_table, &mut path_fork);
            let signature = FunctionSignature {
                parameters: vec![param],
                return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                    [int_id],
                    None,
                )),
            };
            receiver_entry(method_path, ReceiverKey::Custom(receiver_path), signature)
        };
    let entry_shapes = make_entry(tick_shapes_path, shapes_path, &mut string_table);
    let entry_imports = make_entry(tick_imports_path, imports_path, &mut string_table);

    let table = root_table(
        vec![],
        vec![entry_shapes, entry_imports],
        FxHashMap::default(),
    );
    let roots = RootIndex::new(&table.roots, &local_origins).unwrap();
    let callable_seeds = build_callable_seed_table(
        &[],
        &roots,
        &local_origins,
        &table,
        &FxHashMap::default(),
        CallableSeedLookup {
            strings: &string_table,
            paths: &path_fork,
            types: &env,
            public_nominals: &FxHashMap::default(),
        },
    )
    .expect("callable seed table should build");

    let receiver_seeds: Vec<&CallableSeed> = callable_seeds
        .iter()
        .filter(|seed| matches!(seed.kind, CallableSeedKind::ReceiverMethod { .. }))
        .collect();
    assert_eq!(receiver_seeds.len(), 2);
    let by_receiver: FxHashMap<&OriginTypeId, &CallableSeed> = receiver_seeds
        .iter()
        .filter_map(|seed| {
            if let CallableSeedKind::ReceiverMethod {
                receiver_origin, ..
            } = &seed.kind
            {
                Some((receiver_origin, *seed))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        by_receiver
            .get(&shapes_origin)
            .unwrap()
            .origin
            .defining_name(),
        "tick",
        "the shapes receiver method must join its own origin"
    );
    assert_eq!(
        by_receiver
            .get(&imports_origin)
            .unwrap()
            .origin
            .defining_name(),
        "tick",
        "the imports receiver method must join its own origin"
    );
}

#[test]
fn duplicate_receiver_method_entry_is_infrastructure_failure() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let receiver_path = path("Counter", &mut string_table, &mut path_fork);
    let (_nominal_id, _) = register_struct(
        &mut env,
        &mut string_table,
        "Counter",
        empty_fields(),
        None,
        &mut path_fork,
    );
    let local_origins = FxHashMap::from_iter([(
        receiver_path,
        OriginDeclarationId::Type(struct_origin("Counter")),
    )]);

    let method_path = path("tick", &mut string_table, &mut path_fork);
    let param = param_declaration("delta", int_id, &mut string_table, &mut path_fork);
    let signature = FunctionSignature {
        parameters: vec![param],
        return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
            [int_id],
            None,
        )),
    };

    // Two entries with the same exact stable receiver origin and method name.
    let entry_a = receiver_entry(
        method_path,
        ReceiverKey::Custom(receiver_path),
        signature.clone(),
    );
    let entry_b = receiver_entry(method_path, ReceiverKey::Custom(receiver_path), signature);

    let table = root_table(vec![], vec![entry_a, entry_b], FxHashMap::default());
    let roots = RootIndex::new(&table.roots, &local_origins).unwrap();
    let result = build_callable_seed_table(
        &[],
        &roots,
        &local_origins,
        &table,
        &FxHashMap::default(),
        CallableSeedLookup {
            strings: &string_table,
            paths: &path_fork,
            types: &env,
            public_nominals: &FxHashMap::default(),
        },
    );
    assert!(
        result.is_err(),
        "two receiver-method entries sharing the exact stable receiver origin and method name \
         must be an InfrastructureFailure, not a silent overwrite"
    );
}

#[test]
fn duplicate_exact_seed_path_with_distinct_origins_is_infrastructure_failure() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    // Two receivers with distinct origins, but the method entries share the same function_path.
    // Same-named methods on distinct receivers must have distinct declaration paths; a shared
    // path is a duplicate that the seed construction boundary must reject.
    let alpha_path = path("Alpha", &mut string_table, &mut path_fork);
    let beta_path = path("Beta", &mut string_table, &mut path_fork);
    let (_alpha_id, _) = register_struct_at_path(&mut env, alpha_path, empty_fields(), None);
    let (_beta_id, _) = register_struct_at_path(&mut env, beta_path, empty_fields(), None);

    let shared_method_path = path("tick", &mut string_table, &mut path_fork);
    let param = param_declaration("delta", int_id, &mut string_table, &mut path_fork);
    let signature = FunctionSignature {
        parameters: vec![param],
        return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
            [int_id],
            None,
        )),
    };
    let entry_alpha = receiver_entry(
        shared_method_path,
        ReceiverKey::Custom(alpha_path),
        signature.clone(),
    );
    let entry_beta = receiver_entry(
        shared_method_path,
        ReceiverKey::Custom(beta_path),
        signature,
    );

    let local_origins = FxHashMap::from_iter([
        (
            alpha_path,
            OriginDeclarationId::Type(struct_origin("Alpha")),
        ),
        (beta_path, OriginDeclarationId::Type(struct_origin("Beta"))),
    ]);

    let table = root_table(vec![], vec![entry_alpha, entry_beta], FxHashMap::default());
    let roots = RootIndex::new(&table.roots, &local_origins).unwrap();
    let result = build_callable_seed_table(
        &[],
        &roots,
        &local_origins,
        &table,
        &FxHashMap::default(),
        CallableSeedLookup {
            strings: &string_table,
            paths: &path_fork,
            types: &env,
            public_nominals: &FxHashMap::default(),
        },
    );
    assert!(
        result.is_err(),
        "two receiver-method seeds sharing the exact declaration path must be an InfrastructureFailure \
         even when their stable origins differ"
    );
    let message = result.unwrap_err().message.clone();
    assert!(
        message.contains("duplicate public callable declaration path"),
        "expected a duplicate-path diagnostic, got: {message}"
    );
}

// ---------------------------------------------------------------------------
//  Declaration-record accessors
// ---------------------------------------------------------------------------

fn declaration_function<'a>(
    declarations: &'a [PublicDeclarationRecord],
    name: &str,
) -> &'a crate::compiler_frontend::public_interface::PublicFunctionSemantics {
    let record = declarations
        .iter()
        .find(|record| {
            matches!(&record.semantics, PublicDeclarationSemantics::Function(_))
                && origin_defining_name(&record.origin) == name
        })
        .unwrap_or_else(|| panic!("no function declaration record named `{name}`"));
    let PublicDeclarationSemantics::Function(semantics) = &record.semantics else {
        panic!("record `{name}` is not a function");
    };
    semantics
}

fn declaration_struct<'a>(
    declarations: &'a [PublicDeclarationRecord],
    name: &str,
) -> &'a PublicCustomSemantics {
    let record = declarations
        .iter()
        .find(|record| {
            matches!(&record.semantics, PublicDeclarationSemantics::Custom(_))
                && origin_defining_name(&record.origin) == name
        })
        .unwrap_or_else(|| panic!("no struct declaration record named `{name}`"));
    let PublicDeclarationSemantics::Custom(semantics) = &record.semantics else {
        panic!("record `{name}` is not a struct");
    };
    semantics
}

fn declaration_choice<'a>(
    declarations: &'a [PublicDeclarationRecord],
    name: &str,
) -> &'a crate::compiler_frontend::public_interface::PublicCustomSemantics {
    let record = declarations
        .iter()
        .find(|record| {
            matches!(&record.semantics, PublicDeclarationSemantics::Custom(_))
                && origin_defining_name(&record.origin) == name
        })
        .unwrap_or_else(|| panic!("no choice declaration record named `{name}`"));
    let PublicDeclarationSemantics::Custom(semantics) = &record.semantics else {
        panic!("record `{name}` is not a choice");
    };
    semantics
}

#[test]
fn struct_record_rejects_field_count_mismatch() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let bool_id = env.builtins().bool;

    let field_definitions = Box::new([
        field_def("x", int_id, &mut string_table, &mut path_fork),
        field_def("flag", bool_id, &mut string_table, &mut path_fork),
    ]);
    let retained_fields = vec![field_declaration(
        "x",
        int_id,
        &mut string_table,
        &mut path_fork,
    )];

    let error = project_struct_record(
        &mut env,
        &mut string_table,
        field_definitions,
        retained_fields,
        &ConstValueStore::default(),
        &mut path_fork,
    )
    .expect_err("a missing retained field declaration must be rejected");

    let error = expect_infrastructure_failure(error);
    assert!(
        error
            .message
            .contains("retained declaration count must match")
    );
}

#[test]
fn struct_record_rejects_field_name_or_order_mismatch() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let bool_id = env.builtins().bool;

    let field_definitions = Box::new([
        field_def("x", int_id, &mut string_table, &mut path_fork),
        field_def("flag", bool_id, &mut string_table, &mut path_fork),
    ]);
    let retained_fields = vec![
        field_declaration("flag", bool_id, &mut string_table, &mut path_fork),
        field_declaration("x", int_id, &mut string_table, &mut path_fork),
    ];

    let error = project_struct_record(
        &mut env,
        &mut string_table,
        field_definitions,
        retained_fields,
        &ConstValueStore::default(),
        &mut path_fork,
    )
    .expect_err("retained field order must match the canonical definition");

    let error = expect_infrastructure_failure(error);
    assert!(error.message.contains("field name or order mismatch"));
}

#[test]
fn struct_record_rejects_field_type_id_mismatch() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let string_id = env.builtins().string;

    let field_definitions = Box::new([field_def("x", int_id, &mut string_table, &mut path_fork)]);
    let mut constants = ConstValueStore::default();
    let default_value = constants
        .insert_resolved(
            string_id,
            ConstValuePayload::String(ConstStringValue::Text(string_table.intern("wrong"))),
            None,
        )
        .expect("fixture string constant inserts");
    let retained_fields = vec![field_declaration_with_default(
        "x",
        string_id,
        default_value,
        &mut string_table,
        &mut path_fork,
    )];

    let error = project_struct_record(
        &mut env,
        &mut string_table,
        field_definitions,
        retained_fields,
        &constants,
        &mut path_fork,
    )
    .expect_err("a retained field TypeId mismatch must be rejected");

    let error = expect_infrastructure_failure(error);
    assert!(error.message.contains("TypeId mismatch"));
}

#[test]
fn struct_record_rejects_duplicate_canonical_field_name() {
    let mut env = TypeEnvironment::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let bool_id = env.builtins().bool;

    let field_definitions = Box::new([
        field_def("x", int_id, &mut string_table, &mut path_fork),
        field_def("x", bool_id, &mut string_table, &mut path_fork),
    ]);
    let retained_fields = vec![
        field_declaration("x", int_id, &mut string_table, &mut path_fork),
        field_declaration("x", bool_id, &mut string_table, &mut path_fork),
    ];

    let error = project_struct_record(
        &mut env,
        &mut string_table,
        field_definitions,
        retained_fields,
        &ConstValueStore::default(),
        &mut path_fork,
    )
    .expect_err("duplicate canonical field names must be rejected");

    let error = expect_infrastructure_failure(error);
    assert!(error.message.contains("duplicate field name"));
}

fn origin_defining_name(origin: &OriginDeclarationId) -> &str {
    match origin {
        OriginDeclarationId::Function(function) => function.defining_name(),
        OriginDeclarationId::Type(type_id) => type_id.defining_name(),
        OriginDeclarationId::Constant(constant) => constant.defining_name(),
        OriginDeclarationId::Trait(trait_id) => trait_id.defining_name(),
    }
}

fn generic_identity_list(
    function: &crate::compiler_frontend::public_interface::PublicFunctionSemantics,
) -> Vec<&ExportedGenericParameterIdentity> {
    let PublicFunctionCategory::GenericTemplate(descriptor) = &function.category else {
        panic!("expected a generic-template function category");
    };
    descriptor
        .generic_parameters
        .iter()
        .map(|surface| &surface.identity)
        .collect()
}
fn generic_parameters(
    function: &crate::compiler_frontend::public_interface::PublicFunctionSemantics,
) -> &[PublicGenericParameterSurface] {
    let PublicFunctionCategory::GenericTemplate(descriptor) = &function.category else {
        panic!("expected a generic-template function category");
    };
    &descriptor.generic_parameters
}
