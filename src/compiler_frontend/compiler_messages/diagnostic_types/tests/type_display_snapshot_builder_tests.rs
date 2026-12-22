//! Builder tests for the frozen type-display snapshot.
//!
//! WHAT: proves that the builder returns stable display ids, stays finite on recursive
//! definitions and distinguishes unknown children from unresolved roots.
//! WHY: diagnostics preserve `TypeId(N)` for unresolved roots while unknown nested types remain
//! visibly unknown; recursive types must not hang rendering.
//! OWNERSHIP: tests only. Each test builds its own environment, string table and path table.

use super::{choice_definition, empty_path_table, struct_definition, test_path};
use crate::compiler_frontend::compiler_messages::diagnostic_types::type_display_snapshot_builder::TypeDisplaySnapshotBuilder;
use crate::compiler_frontend::datatypes::definitions::{CustomVariantDefinition, FieldDefinition};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{GenericParameterId, TypeId};
use crate::compiler_frontend::symbols::path_interner::PathInternerBuilder;
use crate::compiler_frontend::symbols::string_interning::StringTable;

#[test]
fn builder_returns_one_display_id_per_type_id() {
    let environment = TypeEnvironment::new();
    let string_type = environment.builtins().string;
    let mut builder = TypeDisplaySnapshotBuilder::new(Some(&environment));
    let first = builder.display_id(string_type).expect("test snapshot fits");
    let second = builder.display_id(string_type).expect("test snapshot fits");
    let snapshot = builder.finish();
    assert_eq!(first, second);
    assert_eq!(
        snapshot.records.len(),
        2,
        "String includes its Char element type"
    );
}

#[test]
fn builder_preserves_hidden_owner_routes_when_snapshots_are_appended() {
    use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
    use crate::compiler_frontend::semantic_identity::{
        ConstSiteOrigin, ConstSiteOwner, CustomTypeMemberRouteSegment,
        GeneratedDeclarationIdentity, GeneratedFunctionIdentity, ModuleRootRole, OriginFunctionId,
        OriginTypeCategory, OriginTypeId, StableModuleOriginIdentity, StablePackageIdentity,
    };

    let mut strings = StringTable::new();
    let mut paths = PathInternerBuilder::new();
    let first_path = test_path(&mut paths, &mut strings, "first");
    let second_path = test_path(&mut paths, &mut strings, "second");
    let mut environment = TypeEnvironment::new();
    let (first_nominal, first) =
        environment.register_inline_shell(struct_definition(first_path), None);
    let (_, second) = environment.register_inline_shell(struct_definition(second_path), None);
    let module = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("test-project"),
        "library".to_owned(),
        ModuleRootRole::Normal,
    );
    for (type_id, owner) in [(first, "Left"), (second, "Right")] {
        let origin =
            OriginTypeId::new(module.clone(), owner.to_owned(), OriginTypeCategory::Custom)
                .with_member(CustomTypeMemberRouteSegment::CommonField(
                    "child".to_owned(),
                ));
        environment
            .register_canonical_identity(CanonicalTypeIdentity::SourceNominal(origin), type_id)
            .expect("distinct origins");
    }
    let mut first_builder = TypeDisplaySnapshotBuilder::new(Some(&environment));
    let first_id = first_builder.display_id(first).expect("first type fits");
    let mut snapshot = first_builder.finish();
    let mut second_builder = TypeDisplaySnapshotBuilder::new(Some(&environment));
    let second_id = second_builder.display_id(second).expect("second type fits");
    let offset = snapshot
        .append(second_builder.finish())
        .expect("snapshots fit");
    let merged_second =
        crate::compiler_frontend::compiler_messages::diagnostic_types::TypeDisplayId::from_index(
            second_id.index() + offset as usize,
        )
        .expect("merged type fits");
    assert!(
        snapshot
            .anonymous_origin(first_id)
            .expect("first origin")
            .contains("Left.child")
    );
    assert!(
        snapshot
            .anonymous_origin(merged_second)
            .expect("second origin")
            .contains("Right.child")
    );

    // Substitution interns a concrete instance without registering a second canonical identity.
    let argument = environment.builtins().string;
    let instance =
        environment.intern_generic_instance(first_nominal, vec![argument].into_boxed_slice());
    let mut builder = TypeDisplaySnapshotBuilder::new(Some(&environment));
    let instance = builder.display_id(instance).expect("substituted type fits");
    let snapshot = builder.finish();
    assert!(
        snapshot
            .anonymous_origin(instance)
            .expect("base origin")
            .contains("Left.child")
    );

    use crate::compiler_frontend::canonical_type_identity::CanonicalBuiltinType;
    let mut generated = TypeEnvironment::new();
    let (_, first) = generated.register_inline_shell(struct_definition(first_path), None);
    let (_, second) = generated.register_inline_shell(struct_definition(second_path), None);
    let function = OriginFunctionId::new_free(module, "make".to_owned());
    for (type_id, argument) in [
        (first, CanonicalBuiltinType::Bool),
        (second, CanonicalBuiltinType::Char),
    ] {
        let origin = OriginTypeId::from_const_site(ConstSiteOrigin {
            owner: ConstSiteOwner::GeneratedFunction(GeneratedFunctionIdentity::new(
                GeneratedDeclarationIdentity::Public(function.clone()),
                vec![CanonicalTypeIdentity::Builtin(argument)].into_boxed_slice(),
                Box::new([]),
            )),
            ordinal: 0,
        });
        generated
            .register_canonical_identity(CanonicalTypeIdentity::SourceNominal(origin), type_id)
            .expect("distinct generated origins");
    }
    let mut builder = TypeDisplaySnapshotBuilder::new(Some(&generated));
    let first = builder
        .display_id(first)
        .expect("first generated type fits");
    let second = builder
        .display_id(second)
        .expect("second generated type fits");
    let snapshot = builder.finish();
    assert!(
        snapshot
            .anonymous_origin(first)
            .expect("first generated origin")
            .contains("specialised with Bool")
    );
    assert!(
        snapshot
            .anonymous_origin(second)
            .expect("second generated origin")
            .contains("specialised with Char")
    );

    use crate::compiler_frontend::semantic_identity::{OriginConstantId, OriginDeclarationId};
    let mut imported = TypeEnvironment::new();
    let (_, first) = imported.register_inline_shell(struct_definition(first_path), None);
    let (_, second) = imported.register_inline_shell(struct_definition(second_path), None);
    for (type_id, path) in [(first, "left"), (second, "right")] {
        let module = StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local("test-project"),
            path.to_owned(),
            ModuleRootRole::Normal,
        );
        let origin = OriginTypeId::from_const_site(ConstSiteOrigin {
            owner: ConstSiteOwner::Declaration(OriginDeclarationId::Constant(
                OriginConstantId::new(module, "settings".to_owned()),
            )),
            ordinal: 0,
        });
        imported
            .register_canonical_identity(CanonicalTypeIdentity::SourceNominal(origin), type_id)
            .expect("distinct imported origins");
    }
    let mut builder = TypeDisplaySnapshotBuilder::new(Some(&imported));
    let first = builder.display_id(first).expect("first imported type fits");
    let second = builder
        .display_id(second)
        .expect("second imported type fits");
    let snapshot = builder.finish();
    let first = snapshot
        .anonymous_origin(first)
        .expect("first imported origin");
    let second = snapshot
        .anonymous_origin(second)
        .expect("second imported origin");
    assert!(first.contains(":left ") && first.contains("::settings"));
    assert!(second.contains(":right ") && second.contains("::settings"));
    assert_ne!(first, second);

    use crate::compiler_frontend::semantic_identity::{
        ModulePrivateExecutableCategory, ModulePrivateExecutableIdentity,
    };
    let module = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("test-project"),
        "shared".to_owned(),
        ModuleRootRole::Normal,
    );
    let mut generated = TypeEnvironment::new();
    let (_, first) = generated.register_inline_shell(struct_definition(first_path), None);
    let (_, second) = generated.register_inline_shell(struct_definition(second_path), None);
    for (type_id, source) in [(first, "one.moth"), (second, "two.moth")] {
        let function = ModulePrivateExecutableIdentity::new(
            module.clone(),
            source.to_owned(),
            ModulePrivateExecutableCategory::GenericFunction,
            "make".to_owned(),
            None,
        );
        let origin = OriginTypeId::from_const_site(ConstSiteOrigin {
            owner: ConstSiteOwner::GeneratedFunction(GeneratedFunctionIdentity::new(
                GeneratedDeclarationIdentity::ModulePrivate(function),
                Box::new([]),
                Box::new([]),
            )),
            ordinal: 0,
        });
        generated
            .register_canonical_identity(CanonicalTypeIdentity::SourceNominal(origin), type_id)
            .expect("distinct private generated origins");
    }
    let mut builder = TypeDisplaySnapshotBuilder::new(Some(&generated));
    let first = builder.display_id(first).expect("first private type fits");
    let second = builder
        .display_id(second)
        .expect("second private type fits");
    let snapshot = builder.finish();
    assert!(
        snapshot
            .anonymous_origin(first)
            .expect("first private origin")
            .contains("one.moth")
    );
    assert!(
        snapshot
            .anonymous_origin(second)
            .expect("second private origin")
            .contains("two.moth")
    );

    let mut generated = TypeEnvironment::new();
    let (_, first) = generated.register_inline_shell(struct_definition(first_path), None);
    let (_, second) = generated.register_inline_shell(struct_definition(second_path), None);
    for (type_id, receiver) in [(first, "Alpha"), (second, "Beta")] {
        let receiver = OriginTypeId::new(
            module.clone(),
            receiver.to_owned(),
            OriginTypeCategory::Custom,
        );
        let function = OriginFunctionId::new_receiver(module.clone(), "make".to_owned(), receiver);
        let origin = OriginTypeId::from_const_site(ConstSiteOrigin {
            owner: ConstSiteOwner::GeneratedFunction(GeneratedFunctionIdentity::new(
                GeneratedDeclarationIdentity::Public(function),
                Box::new([]),
                Box::new([]),
            )),
            ordinal: 0,
        });
        generated
            .register_canonical_identity(CanonicalTypeIdentity::SourceNominal(origin), type_id)
            .expect("distinct receiver origins");
    }
    let mut builder = TypeDisplaySnapshotBuilder::new(Some(&generated));
    let first = builder.display_id(first).expect("first receiver type fits");
    let second = builder
        .display_id(second)
        .expect("second receiver type fits");
    let snapshot = builder.finish();
    assert!(
        snapshot
            .anonymous_origin(first)
            .expect("first receiver")
            .contains("::Alpha")
    );
    assert!(
        snapshot
            .anonymous_origin(second)
            .expect("second receiver")
            .contains("::Beta")
    );

    let mut long = TypeEnvironment::new();
    let (_, type_id) = long.register_inline_shell(struct_definition(first_path), None);
    let origin = OriginTypeId::new(module, "x".repeat(10_000), OriginTypeCategory::Custom)
        .with_member(CustomTypeMemberRouteSegment::CommonField(
            "y".repeat(10_000),
        ));
    long.register_canonical_identity(CanonicalTypeIdentity::SourceNominal(origin), type_id)
        .expect("long origin");
    let mut builder = TypeDisplaySnapshotBuilder::new(Some(&long));
    let type_id = builder.display_id(type_id).expect("long type fits");
    let snapshot = builder.finish();
    let origin = snapshot.anonymous_origin(type_id).expect("long origin");
    assert!(origin.len() < 1024 && origin.contains('…'));
}

#[test]
fn builder_keeps_equal_spellings_from_distinct_type_ids_distinct() {
    let mut strings = StringTable::new();
    let t_name = strings.intern("T");
    let mut environment = TypeEnvironment::new();
    let first_parameter = environment.intern_generic_parameter(GenericParameterId(0), t_name);
    let second_parameter = environment.intern_generic_parameter(GenericParameterId(1), t_name);
    assert_ne!(
        first_parameter, second_parameter,
        "fixture must hold two distinct TypeIds"
    );
    let paths = empty_path_table();
    let mut builder = TypeDisplaySnapshotBuilder::new(Some(&environment));
    let first = builder
        .display_id(first_parameter)
        .expect("test snapshot fits");
    let second = builder
        .display_id(second_parameter)
        .expect("test snapshot fits");
    let snapshot = builder.finish();
    assert_ne!(first, second);
    assert_eq!(snapshot.display(first, &strings, &paths), "T");
    assert_eq!(snapshot.display(second, &strings, &paths), "T");
}

#[test]
fn builder_terminates_on_recursive_struct_field_types() {
    let mut strings = StringTable::new();
    let mut paths = PathInternerBuilder::new();
    let node_path = test_path(&mut paths, &mut strings, "Node");
    let next_path = test_path(&mut paths, &mut strings, "next");
    let mut environment = TypeEnvironment::new();
    let (_, node) = environment.register_nominal_custom(struct_definition(node_path));
    environment.update_nominal_members(
        node,
        Box::new([FieldDefinition {
            name: next_path,
            type_id: node,
            span: None,
        }]),
        Box::new([]),
    );
    let table = paths.freeze();
    let mut builder = TypeDisplaySnapshotBuilder::new(Some(&environment));
    let display_id = builder.display_id(node).expect("test snapshot fits");
    let snapshot = builder.finish();
    assert_eq!(snapshot.records.len(), 1);
    assert_eq!(snapshot.display(display_id, &strings, &table), "Node");
}

#[test]
fn builder_terminates_on_recursive_choice_payload_types() {
    let mut strings = StringTable::new();
    let mut paths = PathInternerBuilder::new();
    let status_path = test_path(&mut paths, &mut strings, "Status");
    let field_path = test_path(&mut paths, &mut strings, "next");
    let ready = strings.intern("Ready");
    let mut environment = TypeEnvironment::new();
    let (_, status) =
        environment.register_nominal_custom(choice_definition(status_path, Box::new([])));
    environment.update_nominal_members(
        status,
        Box::new([]),
        Box::new([CustomVariantDefinition {
            name: ready,
            tag: 0,
            payload: Box::new([FieldDefinition {
                name: field_path,
                type_id: status,
                span: None,
            }]),
            span: None,
        }]),
    );
    let table = paths.freeze();
    let mut builder = TypeDisplaySnapshotBuilder::new(Some(&environment));
    let display_id = builder.display_id(status).expect("test snapshot fits");
    let snapshot = builder.finish();
    assert_eq!(snapshot.records.len(), 1);
    assert_eq!(
        snapshot.display(display_id, &strings, &table),
        "Status::{Ready(...)}"
    );
}

#[test]
fn builder_distinguishes_unknown_children_from_unresolved_roots() {
    let strings = StringTable::new();
    let paths = empty_path_table();
    let environment = TypeEnvironment::new();
    let type_id = TypeId(9_999);
    let mut builder = TypeDisplaySnapshotBuilder::new(Some(&environment));
    let unknown_child = builder.display_id(type_id).expect("test snapshot fits");
    let unresolved_root = builder
        .display_top_level(type_id)
        .expect("test snapshot fits");
    assert_eq!(
        builder.display_id(type_id).expect("test snapshot fits"),
        unknown_child
    );
    assert_eq!(
        builder
            .display_top_level(type_id)
            .expect("test snapshot fits"),
        unresolved_root
    );
    assert_ne!(unknown_child, unresolved_root);

    let snapshot = builder.finish();
    assert_eq!(snapshot.records.len(), 2);
    assert_eq!(
        snapshot.display(unknown_child, &strings, &paths),
        "<unknown type>"
    );
    assert_eq!(
        snapshot.display_for_render(unresolved_root, &strings, Some(&paths)),
        "TypeId(9999)"
    );
}
