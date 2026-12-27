//! Focused hidden-invariant tests for direct trait-root and trait-requirement projection.
//!
//! WHAT: exercises the invariants of [`DirectTraitProjection`] that integration output
//! cannot inspect: ordered field and method requirements with immutable and mutable receivers,
//! trait-local `SelfType` for direct `this_type` parameter and return occurrences,
//! ordinary builtin and source-nominal concrete-type projection, `ValueMode` and
//! success/error return fact retention, the trait-receiver `this_type` invariant and totality
//! failures for missing, duplicate, unmatched, wrong-origin, builtin and wrong-name inputs.
//! WHY: these are projection invariants owned by
//! `compiler_frontend::public_interface::trait_projection`, so they own a focused test
//! beside the module rather than an end-to-end case.

use super::super::model::PublicTraitMethodRequirement;
use super::super::{
    DirectTraitProjection, DirectTraitProjectionInput, PublicTraitReceiverAccess,
    PublicTraitRequirementKind, PublicTraitRequirementSurface, PublicTraitReturnContract,
    PublicTraitSemantics, TraitSurfaceTypeIdentity,
};
use super::test_support::{
    empty_fields, module_origin, nominal_origins_map, path, register_struct, struct_origin,
    this_type, trait_binding, trait_origin, trait_origins_map, trait_root,
};
use crate::compiler_frontend::ast::ResolvedPublicTraitRoot;
use crate::compiler_frontend::ast::statements::functions::FunctionParameter;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::FunctionReturnContract;
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::semantic_identity::{
    ExportBinding, OriginDeclarationId, OriginFunctionId, OriginTraitId, OriginTypeId,
    PublicExportRoute,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::traits::definitions::{
    ResolvedTraitRequirement, TraitMethodRequirement, TraitReceiverRequirement,
    TraitRequirementKind,
};
use crate::compiler_frontend::traits::ids::TraitRequirementId;
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

use rustc_hash::FxHashMap;

fn requirement(
    name: &str,
    receiver: TraitReceiverRequirement,
    parameters: Vec<FunctionParameter>,
    return_contract: FunctionReturnContract,
    string_table: &mut StringTable,
) -> ResolvedTraitRequirement {
    ResolvedTraitRequirement {
        id: TraitRequirementId(0),
        span: None,
        name: string_table.intern(name),
        kind: TraitRequirementKind::Method(TraitMethodRequirement {
            receiver,
            parameters,
            return_contract,
            constraints: Default::default(),
            constraint_sites: Default::default(),
        }),
    }
}

fn method(requirement: &PublicTraitRequirementSurface) -> &PublicTraitMethodRequirement {
    let PublicTraitRequirementKind::Method(method) = &requirement.kind else {
        panic!("expected method requirement {}", requirement.name);
    };
    method
}

fn receiver_immutable(this_type: TypeId) -> TraitReceiverRequirement {
    TraitReceiverRequirement::Immutable { this_type }
}

fn receiver_mutable(this_type: TypeId) -> TraitReceiverRequirement {
    TraitReceiverRequirement::Mutable { this_type }
}

fn param(
    name: &str,
    value_mode: ValueMode,
    type_id: TypeId,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> FunctionParameter {
    FunctionParameter {
        id: path(name, string_table, path_fork),
        value_mode,
        type_id,
        default: None,
        binding_span: None,
        callback: None,
    }
}

fn build_traits(
    trait_roots: &[ResolvedPublicTraitRoot],
    bindings: Vec<ExportBinding>,
    nominal_origins: &FxHashMap<PathId, OriginTypeId>,
    trait_origins: &FxHashMap<PathId, OriginTraitId>,
    env: &TypeEnvironment,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Result<Vec<PublicTraitSemantics>, InfrastructureFailure> {
    let registry = ExternalPackageRegistry::new();
    let mut projection = DirectTraitProjection::new(DirectTraitProjectionInput {
        trait_roots,
        public_source_nominal_type_origins: nominal_origins,
        public_source_trait_origins: trait_origins,
        type_environment: env,
        external_registry: &registry,
        string_table,
        path_fork,
    })?;
    let mut semantics = Vec::new();
    for binding in &bindings {
        if matches!(binding.origin(), OriginDeclarationId::Trait(_)) {
            semantics.push(projection.project_binding(binding)?);
        }
    }
    // The builder rejects a trait root with no matching export binding through its leftover
    // check in `project_declaration_records`. Mirror that check here so the focused trait
    // helper proves the same totality invariant without the full declaration join.
    let leftover_traits = projection.remaining_names();
    if !leftover_traits.is_empty() {
        let mut names: Vec<String> = leftover_traits.into_iter().map(String::from).collect();
        names.sort();
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "public-interface draft trait projection: the trait root '{}' has no matching export binding; every direct trait root must join exactly one binding",
                names.join(", ")
            ),
        ));
    }
    Ok(semantics)
}

#[test]
fn projects_fields_and_methods_in_requirement_order() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let this_id = this_type(&mut env, &mut string_table);
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let bool_id = env.builtins().bool;

    let requirements = vec![
        requirement(
            "read",
            receiver_immutable(this_id),
            vec![param(
                "value",
                ValueMode::MutableOwned,
                int_id,
                &mut string_table,
                &mut path_fork,
            )],
            FunctionReturnContract::from_slots([bool_id], None),
            &mut string_table,
        ),
        ResolvedTraitRequirement {
            id: TraitRequirementId(1),
            name: string_table.intern("value"),
            span: None,
            kind: TraitRequirementKind::Field(int_id),
        },
        requirement(
            "write",
            receiver_mutable(this_id),
            vec![],
            FunctionReturnContract::from_slots([bool_id], None),
            &mut string_table,
        ),
    ];

    let root = trait_root(
        "Shape",
        this_id,
        requirements,
        &mut string_table,
        &mut path_fork,
    );
    let binding = trait_binding("Shape");
    let trait_origins = trait_origins_map(
        vec![("Shape", trait_origin("Shape"))],
        &mut string_table,
        &mut path_fork,
    );

    let surfaces = build_traits(
        &[root],
        vec![binding],
        &FxHashMap::default(),
        &trait_origins,
        &env,
        &string_table,
        &path_fork,
    )
    .expect("trait projection succeeds");

    let [read, field, write] = surfaces[0].requirements.as_slice() else {
        panic!("expected three requirements");
    };
    assert_eq!(&read.name, "read");
    assert_eq!(
        method(read).receiver_access,
        PublicTraitReceiverAccess::Immutable
    );
    assert_eq!(&field.name, "value");
    assert_eq!(
        field.kind,
        PublicTraitRequirementKind::Field(CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::FixedScalar(FixedScalar::I32)
        ))
    );
    assert_eq!(&write.name, "write");
    assert_eq!(
        method(write).receiver_access,
        PublicTraitReceiverAccess::Mutable
    );
}

#[test]
fn projects_never_requirement_without_a_type_identity() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let this_id = this_type(&mut env, &mut string_table);

    let requirements = vec![requirement(
        "stop",
        receiver_mutable(this_id),
        vec![],
        FunctionReturnContract::Never,
        &mut string_table,
    )];

    let root = trait_root(
        "Shape",
        this_id,
        requirements,
        &mut string_table,
        &mut path_fork,
    );
    let trait_origins = trait_origins_map(
        vec![("Shape", trait_origin("Shape"))],
        &mut string_table,
        &mut path_fork,
    );

    let surfaces = build_traits(
        &[root],
        vec![trait_binding("Shape")],
        &FxHashMap::default(),
        &trait_origins,
        &env,
        &string_table,
        &path_fork,
    )
    .expect("trait Never requirement projects");

    assert_eq!(surfaces.len(), 1);
    assert_eq!(surfaces[0].requirements.len(), 1);
    assert_eq!(
        method(&surfaces[0].requirements[0]).return_contract,
        PublicTraitReturnContract::Never
    );
}

#[test]
fn aliased_trait_binding_joins_the_defining_trait_root() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let this_id = this_type(&mut env, &mut string_table);
    let root = trait_root(
        "Shape",
        this_id,
        Vec::new(),
        &mut string_table,
        &mut path_fork,
    );
    let origin = trait_origin("Shape");
    let binding = ExportBinding::new(
        module_origin(),
        PublicExportRoute::ROOT,
        "PublicShape".to_owned(),
        OriginDeclarationId::Trait(origin.clone()),
    );
    let trait_origins =
        trait_origins_map(vec![("Shape", origin)], &mut string_table, &mut path_fork);

    let surfaces = build_traits(
        &[root],
        vec![binding],
        &FxHashMap::default(),
        &trait_origins,
        &env,
        &string_table,
        &path_fork,
    )
    .expect("an alias preserves the defining trait root identity");

    assert_eq!(surfaces.len(), 1);
}

#[test]
fn projects_self_type_for_direct_this_type_parameter_and_return_occurrences() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let this_id = this_type(&mut env, &mut string_table);

    let requirements = vec![requirement(
        "transform",
        receiver_immutable(this_id),
        vec![param(
            "other",
            ValueMode::default(),
            this_id,
            &mut string_table,
            &mut path_fork,
        )],
        FunctionReturnContract::from_slots([this_id], None),
        &mut string_table,
    )];

    let root = trait_root(
        "Shape",
        this_id,
        requirements,
        &mut string_table,
        &mut path_fork,
    );
    let binding = trait_binding("Shape");
    let trait_origins = trait_origins_map(
        vec![("Shape", trait_origin("Shape"))],
        &mut string_table,
        &mut path_fork,
    );

    let surfaces = build_traits(
        &[root],
        vec![binding],
        &FxHashMap::default(),
        &trait_origins,
        &env,
        &string_table,
        &path_fork,
    )
    .expect("trait projection succeeds");

    let requirement = method(&surfaces[0].requirements[0]);
    assert_eq!(
        requirement.parameters[0].type_identity,
        TraitSurfaceTypeIdentity::SelfType
    );
    assert_eq!(
        requirement.return_contract,
        PublicTraitReturnContract::Returns {
            success: vec![TraitSurfaceTypeIdentity::SelfType],
            error: None,
        }
    );
}

#[test]
fn projects_ordinary_builtin_and_source_nominal_types_as_concrete() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let this_id = this_type(&mut env, &mut string_table);
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let (_, widget_id) = register_struct(
        &mut env,
        &mut string_table,
        "Widget",
        empty_fields(),
        None,
        &mut path_fork,
    );

    let requirements = vec![requirement(
        "build",
        receiver_immutable(this_id),
        vec![param(
            "count",
            ValueMode::default(),
            int_id,
            &mut string_table,
            &mut path_fork,
        )],
        FunctionReturnContract::from_slots([widget_id], None),
        &mut string_table,
    )];

    let root = trait_root(
        "Shape",
        this_id,
        requirements,
        &mut string_table,
        &mut path_fork,
    );
    let binding = trait_binding("Shape");
    let nominal_origins = nominal_origins_map(
        vec![("Widget", struct_origin("Widget"))],
        &mut string_table,
        &mut path_fork,
    );
    let trait_origins = trait_origins_map(
        vec![("Shape", trait_origin("Shape"))],
        &mut string_table,
        &mut path_fork,
    );

    let surfaces = build_traits(
        &[root],
        vec![binding],
        &nominal_origins,
        &trait_origins,
        &env,
        &string_table,
        &path_fork,
    )
    .expect("trait projection succeeds");

    let requirement = method(&surfaces[0].requirements[0]);
    assert_eq!(
        requirement.parameters[0].type_identity,
        TraitSurfaceTypeIdentity::Concrete(Box::new(CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
        )))
    );
    let PublicTraitReturnContract::Returns { success, .. } = &requirement.return_contract else {
        panic!("expected an ordinary return contract");
    };
    assert!(matches!(
        &success[0],
        TraitSurfaceTypeIdentity::Concrete(canonical) if matches!(canonical.as_ref(), CanonicalTypeIdentity::SourceNominal(_))
    ));
}

#[test]
fn retains_value_mode_and_return_channel_facts() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let this_id = this_type(&mut env, &mut string_table);
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let bool_id = env.builtins().bool;

    let requirements = vec![requirement(
        "parse",
        receiver_immutable(this_id),
        vec![param(
            "input",
            ValueMode::MutableOwned,
            int_id,
            &mut string_table,
            &mut path_fork,
        )],
        FunctionReturnContract::from_slots([bool_id], Some(int_id)),
        &mut string_table,
    )];

    let root = trait_root(
        "Shape",
        this_id,
        requirements,
        &mut string_table,
        &mut path_fork,
    );
    let binding = trait_binding("Shape");
    let trait_origins = trait_origins_map(
        vec![("Shape", trait_origin("Shape"))],
        &mut string_table,
        &mut path_fork,
    );

    let surfaces = build_traits(
        &[root],
        vec![binding],
        &FxHashMap::default(),
        &trait_origins,
        &env,
        &string_table,
        &path_fork,
    )
    .expect("trait projection succeeds");

    let requirement = method(&surfaces[0].requirements[0]);
    assert_eq!(
        requirement.parameters[0].value_mode,
        ValueMode::MutableOwned
    );
    let PublicTraitReturnContract::Returns { success, error } = &requirement.return_contract else {
        panic!("expected an ordinary return contract");
    };
    assert_eq!(success.len(), 1);
    assert!(error.is_some());
}

// ---------------------------------------------------------------------------
//  Trait receiver this_type invariant
// ---------------------------------------------------------------------------

#[test]
fn rejects_requirement_receiver_this_type_mismatch() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let this_id = this_type(&mut env, &mut string_table);
    let other_id = this_type(&mut env, &mut string_table);

    let requirements = vec![requirement(
        "read",
        receiver_immutable(other_id),
        vec![],
        FunctionReturnContract::default(),
        &mut string_table,
    )];

    let root = trait_root(
        "Shape",
        this_id,
        requirements,
        &mut string_table,
        &mut path_fork,
    );
    let binding = trait_binding("Shape");
    let trait_origins = trait_origins_map(
        vec![("Shape", trait_origin("Shape"))],
        &mut string_table,
        &mut path_fork,
    );

    let result = build_traits(
        &[root],
        vec![binding],
        &FxHashMap::default(),
        &trait_origins,
        &env,
        &string_table,
        &path_fork,
    );

    assert!(result.is_err());
    let message = result.unwrap_err().message.clone();
    assert!(
        message.contains("does not equal the owning trait this_type"),
        "expected a receiver this_type mismatch diagnostic, got: {message}"
    );
}

#[test]
fn rejects_mutable_receiver_this_type_mismatch() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let this_id = this_type(&mut env, &mut string_table);
    let other_id = this_type(&mut env, &mut string_table);

    let requirements = vec![requirement(
        "write",
        receiver_mutable(other_id),
        vec![],
        FunctionReturnContract::default(),
        &mut string_table,
    )];

    let root = trait_root(
        "Shape",
        this_id,
        requirements,
        &mut string_table,
        &mut path_fork,
    );
    let binding = trait_binding("Shape");
    let trait_origins = trait_origins_map(
        vec![("Shape", trait_origin("Shape"))],
        &mut string_table,
        &mut path_fork,
    );

    let result = build_traits(
        &[root],
        vec![binding],
        &FxHashMap::default(),
        &trait_origins,
        &env,
        &string_table,
        &path_fork,
    );

    assert!(result.is_err());
}

// ---------------------------------------------------------------------------
//  Inclusion boundaries: only direct, matched traits are projected
// ---------------------------------------------------------------------------

#[test]
fn ignores_non_trait_export_bindings() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let this_id = this_type(&mut env, &mut string_table);

    let root = trait_root("Shape", this_id, vec![], &mut string_table, &mut path_fork);
    // A free-function binding must not produce a trait surface and must not block the trait.
    let function_binding = ExportBinding::new(
        module_origin(),
        PublicExportRoute::ROOT,
        "helper".to_owned(),
        OriginDeclarationId::Function(OriginFunctionId::new_free(
            module_origin(),
            "helper".to_owned(),
        )),
    );
    let trait_binding = trait_binding("Shape");
    let trait_origins = trait_origins_map(
        vec![("Shape", trait_origin("Shape"))],
        &mut string_table,
        &mut path_fork,
    );

    let surfaces = build_traits(
        &[root],
        vec![function_binding, trait_binding],
        &FxHashMap::default(),
        &trait_origins,
        &env,
        &string_table,
        &path_fork,
    )
    .expect("non-trait bindings are skipped");

    assert_eq!(surfaces.len(), 1);
}

// ---------------------------------------------------------------------------
//  Totality failures
// ---------------------------------------------------------------------------

#[test]
fn rejects_trait_binding_without_matching_root() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let env = TypeEnvironment::new();

    let binding = trait_binding("Missing");
    let trait_origins = trait_origins_map(vec![], &mut string_table, &mut path_fork);

    let result = build_traits(
        &[],
        vec![binding],
        &FxHashMap::default(),
        &trait_origins,
        &env,
        &string_table,
        &path_fork,
    );

    assert!(result.is_err());
    let message = result.unwrap_err().message.clone();
    assert!(message.contains("no matching trait root"));
}

#[test]
fn rejects_duplicate_trait_roots_sharing_a_name() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let this_id = this_type(&mut env, &mut string_table);

    let root = trait_root("Shape", this_id, vec![], &mut string_table, &mut path_fork);
    let duplicate = trait_root("Shape", this_id, vec![], &mut string_table, &mut path_fork);
    let binding = trait_binding("Shape");
    let trait_origins = trait_origins_map(
        vec![("Shape", trait_origin("Shape"))],
        &mut string_table,
        &mut path_fork,
    );

    let result = build_traits(
        &[root, duplicate],
        vec![binding],
        &FxHashMap::default(),
        &trait_origins,
        &env,
        &string_table,
        &path_fork,
    );

    assert!(result.is_err());
    let message = result.unwrap_err().message.clone();
    assert!(message.contains("two trait roots share the public name"));
}

#[test]
fn rejects_trait_root_without_matching_binding() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let this_id = this_type(&mut env, &mut string_table);

    let root = trait_root("Orphan", this_id, vec![], &mut string_table, &mut path_fork);
    let trait_origins = trait_origins_map(
        vec![("Orphan", trait_origin("Orphan"))],
        &mut string_table,
        &mut path_fork,
    );

    let result = build_traits(
        &[root],
        vec![],
        &FxHashMap::default(),
        &trait_origins,
        &env,
        &string_table,
        &path_fork,
    );

    assert!(result.is_err());
    let message = result.unwrap_err().message.clone();
    assert!(message.contains("has no matching export binding"));
}

#[test]
fn rejects_trait_binding_origin_mismatching_root_resolved_origin() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let this_id = this_type(&mut env, &mut string_table);

    let root = trait_root("Shape", this_id, vec![], &mut string_table, &mut path_fork);
    // The binding names a different trait origin than the root resolves to.
    let wrong_binding = ExportBinding::new(
        module_origin(),
        PublicExportRoute::ROOT,
        "Shape".to_owned(),
        OriginDeclarationId::Trait(OriginTraitId::new(module_origin(), "OtherShape".to_owned())),
    );
    let trait_origins = trait_origins_map(
        vec![("Shape", trait_origin("Shape"))],
        &mut string_table,
        &mut path_fork,
    );

    let result = build_traits(
        &[root],
        vec![wrong_binding],
        &FxHashMap::default(),
        &trait_origins,
        &env,
        &string_table,
        &path_fork,
    );

    assert!(result.is_err());
    let message = result.unwrap_err().message.clone();
    assert!(message.contains("disagrees with its root resolved origin"));
}

#[test]
fn rejects_trait_root_without_retained_source_trait_origin() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let this_id = this_type(&mut env, &mut string_table);

    let root = trait_root("Shape", this_id, vec![], &mut string_table, &mut path_fork);
    let binding = trait_binding("Shape");
    // The public source-trait origin index is empty, so the root canonical path has no origin.

    let result = build_traits(
        &[root],
        vec![binding],
        &FxHashMap::default(),
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    );

    assert!(result.is_err());
    let message = result.unwrap_err().message.clone();
    assert!(message.contains("no retained public source-trait origin"));
}

// ---------------------------------------------------------------------------
//  Trait root this_type validation
// ---------------------------------------------------------------------------

#[test]
fn rejects_trait_root_with_builtin_this_type() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let env = TypeEnvironment::new();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    // A builtin int TypeId is not a GenericParameter named "This".
    let root = trait_root("Shape", int_id, vec![], &mut string_table, &mut path_fork);
    let binding = trait_binding("Shape");
    let trait_origins = trait_origins_map(
        vec![("Shape", trait_origin("Shape"))],
        &mut string_table,
        &mut path_fork,
    );

    let result = build_traits(
        &[root],
        vec![binding],
        &FxHashMap::default(),
        &trait_origins,
        &env,
        &string_table,
        &path_fork,
    );

    assert!(result.is_err());
    let message = result.unwrap_err().message.clone();
    assert!(
        message.contains("not a GenericParameter"),
        "expected a malformed this_type diagnostic, got: {message}"
    );
}

#[test]
fn rejects_trait_root_with_wrong_name_generic_parameter() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();

    // Register a synthetic generic parameter with the wrong name.
    let wrong_id = env.register_synthetic_generic_parameter(string_table.intern("Other"));

    let root = trait_root("Shape", wrong_id, vec![], &mut string_table, &mut path_fork);
    let binding = trait_binding("Shape");
    let trait_origins = trait_origins_map(
        vec![("Shape", trait_origin("Shape"))],
        &mut string_table,
        &mut path_fork,
    );

    let result = build_traits(
        &[root],
        vec![binding],
        &FxHashMap::default(),
        &trait_origins,
        &env,
        &string_table,
        &path_fork,
    );

    assert!(result.is_err());
    let message = result.unwrap_err().message.clone();
    assert!(
        message.contains("not \"This\""),
        "expected a wrong-name this_type diagnostic, got: {message}"
    );
}
