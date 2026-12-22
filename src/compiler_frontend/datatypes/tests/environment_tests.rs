//! Unit tests for `TypeEnvironment`.

use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::definitions::{
    CustomTypeDefinition, CustomVariantDefinition, FieldDefinition, FunctionParameterDefinition,
    FunctionTypeDefinition, TypeDefinition,
};
use crate::compiler_frontend::datatypes::display::display_type;
use crate::compiler_frontend::datatypes::environment::{
    CopyRestriction, TypeEnvironment, TypeEnvironmentRemapCache,
};
use crate::compiler_frontend::datatypes::generic_parameters::TypeParameterId;
use crate::compiler_frontend::datatypes::ids::{
    BuiltinTypeConstructor, FunctionTypeKey, GenericInstanceKey, GenericParameterId, NominalTypeId,
    TypeConstructor, TypeId, builtin_type_ids,
};
use crate::compiler_frontend::datatypes::{BuiltinScalarReceiver, ReceiverKey};
use crate::compiler_frontend::external_packages::ExternalTypeId;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerBuilder, PathTable};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use rustc_hash::FxHashMap;

fn single_generic_parameter_list(name: StringId) -> [(TypeParameterId, StringId); 1] {
    [(TypeParameterId(0), name)]
}

fn empty_path_table() -> PathTable {
    PathInternerBuilder::new().freeze()
}

fn test_path(
    path_builder: &mut PathInternerBuilder,
    string_table: &mut StringTable,
    spelling: &str,
) -> PathId {
    path_builder
        .try_intern_portable_path(spelling, string_table)
        .expect("test path fits")
}

#[test]
fn builtin_seeding_creates_all_expected_ids() {
    let env = TypeEnvironment::new();
    let builtins = env.builtins();

    assert!(matches!(
        env.get(builtins.bool),
        Some(TypeDefinition::Builtin(_))
    ));
    assert!(matches!(
        env.get(builtin_type_ids::fixed_scalar(FixedScalar::I32)),
        Some(TypeDefinition::Builtin(_))
    ));
    assert!(matches!(
        env.get(builtin_type_ids::fixed_scalar(FixedScalar::F64)),
        Some(TypeDefinition::Builtin(_))
    ));
    assert!(matches!(
        env.get(builtins.string),
        Some(TypeDefinition::Constructed(_))
    ));
    assert!(matches!(
        env.get(builtins.char),
        Some(TypeDefinition::Builtin(_))
    ));
    assert!(matches!(
        env.get(builtins.range),
        Some(TypeDefinition::Builtin(_))
    ));
    assert!(matches!(
        env.get(builtins.none),
        Some(TypeDefinition::Builtin(_))
    ));
    assert!(matches!(
        env.get(builtin_type_ids::fixed_scalar(FixedScalar::U32)),
        Some(TypeDefinition::Builtin(_))
    ));
}

#[test]
fn fresh_environments_seed_matching_builtin_ids() {
    let env_a = TypeEnvironment::new();
    let env_b = TypeEnvironment::new();

    // Deterministic seeding makes fresh environments agree on the builtin ids.
    // Fixed scalars have no per-environment handle, so the agreement is checked
    // through the deterministic id itself.
    let i32_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    assert!(matches!(
        env_a.get(i32_id),
        Some(TypeDefinition::Builtin(_))
    ));
    assert!(matches!(
        env_b.get(i32_id),
        Some(TypeDefinition::Builtin(_))
    ));
}

#[test]
fn constructed_type_interning_reuses_ids() {
    let mut env = TypeEnvironment::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let collection_a = env.intern_constructed(
        TypeConstructor::Builtin(BuiltinTypeConstructor::Collection {
            fixed_capacity: None,
        }),
        Box::new([int]),
    );
    let collection_b = env.intern_constructed(
        TypeConstructor::Builtin(BuiltinTypeConstructor::Collection {
            fixed_capacity: None,
        }),
        Box::new([int]),
    );

    assert_eq!(
        collection_a, collection_b,
        "same constructed key should reuse TypeId"
    );
}

#[test]
fn distinct_constructed_types_get_distinct_ids() {
    let mut env = TypeEnvironment::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let string = env.builtins().string;

    let collection_int = env.intern_constructed(
        TypeConstructor::Builtin(BuiltinTypeConstructor::Collection {
            fixed_capacity: None,
        }),
        Box::new([int]),
    );
    let collection_string = env.intern_constructed(
        TypeConstructor::Builtin(BuiltinTypeConstructor::Collection {
            fixed_capacity: None,
        }),
        Box::new([string]),
    );

    assert_ne!(
        collection_int, collection_string,
        "different element types should produce different TypeIds"
    );
}

#[test]
fn function_result_slots_intern_deterministically() {
    let mut env = TypeEnvironment::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let string = env.builtins().string;
    let key = FunctionTypeKey {
        parameters: Box::new([]),
        return_contract: (CallableReturnShape::from_slots([int, string], Some(string))).into(),
    };
    let first = env.intern_function(key.clone());
    let second = env.intern_function(key);
    assert_eq!(first, second);
}

#[test]
fn generic_instance_key_equality() {
    let key_a = GenericInstanceKey {
        base: NominalTypeId(0),
        arguments: Box::new([TypeId(1), TypeId(2)]),
    };
    let key_b = GenericInstanceKey {
        base: NominalTypeId(0),
        arguments: Box::new([TypeId(1), TypeId(2)]),
    };
    let key_c = GenericInstanceKey {
        base: NominalTypeId(0),
        arguments: Box::new([TypeId(2), TypeId(1)]),
    };

    assert_eq!(key_a, key_b);
    assert_ne!(key_a, key_c);
}

#[test]
fn display_renders_builtin_names() {
    let env = TypeEnvironment::new();
    let table = StringTable::new();

    assert_eq!(
        display_type(
            builtin_type_ids::fixed_scalar(FixedScalar::I32),
            &env,
            &table,
            &empty_path_table()
        ),
        "I32"
    );
    assert_eq!(
        display_type(
            builtin_type_ids::fixed_scalar(FixedScalar::F64),
            &env,
            &table,
            &empty_path_table()
        ),
        "F64"
    );
    assert_eq!(
        display_type(env.builtins().bool, &env, &table, &empty_path_table()),
        "Bool"
    );
    assert_eq!(
        display_type(env.builtins().string, &env, &table, &empty_path_table()),
        "String"
    );
    assert_eq!(
        display_type(env.builtins().char, &env, &table, &empty_path_table()),
        "Char"
    );
}

#[test]
fn display_renders_collection_with_brackets() {
    let mut env = TypeEnvironment::new();
    let table = StringTable::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let collection = env.intern_constructed(
        TypeConstructor::Builtin(BuiltinTypeConstructor::Collection {
            fixed_capacity: None,
        }),
        Box::new([int]),
    );

    assert_eq!(
        display_type(collection, &env, &table, &empty_path_table()),
        "[I32]"
    );
}

#[test]
fn display_renders_option_with_question_mark() {
    let mut env = TypeEnvironment::new();
    let table = StringTable::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let option = env.intern_constructed(
        TypeConstructor::Builtin(BuiltinTypeConstructor::Option),
        Box::new([int]),
    );

    assert_eq!(
        display_type(option, &env, &table, &empty_path_table()),
        "I32?"
    );
}

#[test]
fn display_renders_single_success_fallible_function_signature() {
    let mut env = TypeEnvironment::new();
    let table = StringTable::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let error_type = env.builtins().string;

    let result = env.intern_function(FunctionTypeKey {
        parameters: Box::new([]),
        return_contract: (CallableReturnShape::from_slots([int], Some(error_type))).into(),
    });

    assert_eq!(
        display_type(result, &env, &table, &empty_path_table()),
        "Function( -> I32, String!)"
    );
}

#[test]
fn display_renders_multi_success_fallible_function_signature() {
    let mut env = TypeEnvironment::new();
    let table = StringTable::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let string = env.builtins().string;
    let error_type = env.builtins().string;

    let result = env.intern_function(FunctionTypeKey {
        parameters: Box::new([]),
        return_contract: (CallableReturnShape::from_slots([int, string], Some(error_type))).into(),
    });

    assert_eq!(
        display_type(result, &env, &table, &empty_path_table()),
        "Function( -> I32, String, String!)"
    );
}

#[test]
fn display_renders_error_only_function_signature() {
    let mut env = TypeEnvironment::new();
    let table = StringTable::new();
    let error_type = env.builtins().string;

    let result = env.intern_function(FunctionTypeKey {
        parameters: Box::new([]),
        return_contract: (CallableReturnShape::from_slots([], Some(error_type))).into(),
    });

    assert_eq!(
        display_type(result, &env, &table, &empty_path_table()),
        "Function( -> String!)"
    );
}

#[test]
fn display_renders_function_error_return_slot() {
    let mut env = TypeEnvironment::new();
    let table = StringTable::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let string = env.builtins().string;
    let error_type = env.builtins().string;

    let function = env.intern_function(FunctionTypeKey {
        parameters: Box::new([int]),
        return_contract: (CallableReturnShape::from_slots([string], Some(error_type))).into(),
    });

    assert_eq!(
        display_type(function, &env, &table, &empty_path_table()),
        "Function(I32 -> String, String!)"
    );
}

#[test]
fn display_renders_choice_variants() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();
    let path = test_path(&mut path_builder, &mut table, "Status");
    let ready = table.get_or_intern("Ready".to_string());
    let failed = table.get_or_intern("Failed".to_string());

    let reason = test_path(&mut path_builder, &mut table, "reason");
    let (_, type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path,
        generic_parameters: None,
        fields: Box::new([]),
        variants: vec![
            CustomVariantDefinition {
                name: ready,
                tag: 0,
                payload: Box::new([]),
                span: None,
            },
            CustomVariantDefinition {
                name: failed,
                tag: 1,
                payload: vec![FieldDefinition {
                    name: reason,
                    type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
                    span: None,
                }]
                .into_boxed_slice(),
                span: None,
            },
        ]
        .into_boxed_slice(),
    });

    assert_eq!(
        display_type(type_id, &env, &table, path_builder.paths()),
        "Status::{Ready, Failed(...)}"
    );
}

#[test]
fn display_renders_generic_parameter_names() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let name = table.get_or_intern("T".to_string());
    let type_id = env.intern_generic_parameter(GenericParameterId(0), name);

    assert_eq!(
        display_type(type_id, &env, &table, &empty_path_table()),
        "T"
    );
}

#[test]
fn custom_shapes_have_distinct_identities_and_split_member_lookup() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();
    let value_name = test_path(&mut path_builder, &mut table, "value");
    let detail_name = test_path(&mut path_builder, &mut table, "detail");
    let int_type = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let string_type = env.builtins().string;

    let point_path = test_path(&mut path_builder, &mut table, "Point");
    let (point_nominal, point_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: point_path,
        generic_parameters: None,
        fields: vec![FieldDefinition {
            name: value_name,
            type_id: int_type,
            span: None,
        }]
        .into_boxed_slice(),
        variants: Box::new([]),
    });

    let ready_name = table.intern("Ready");
    let status_path = test_path(&mut path_builder, &mut table, "Status");
    let (status_nominal, status_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: status_path,
        generic_parameters: None,
        fields: Box::new([]),
        variants: vec![CustomVariantDefinition {
            name: ready_name,
            tag: 0,
            payload: Box::new([]),
            span: None,
        }]
        .into_boxed_slice(),
    });

    let full_name = table.intern("Full");
    let envelope_path = test_path(&mut path_builder, &mut table, "Envelope");
    let (envelope_nominal, envelope_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: envelope_path,
        generic_parameters: None,
        fields: vec![FieldDefinition {
            name: value_name,
            type_id: int_type,
            span: None,
        }]
        .into_boxed_slice(),
        variants: vec![CustomVariantDefinition {
            name: full_name,
            tag: 0,
            payload: vec![FieldDefinition {
                name: detail_name,
                type_id: string_type,
                span: None,
            }]
            .into_boxed_slice(),
            span: None,
        }]
        .into_boxed_slice(),
    });

    assert_ne!(point_nominal, status_nominal);
    assert_ne!(status_nominal, envelope_nominal);
    assert_ne!(point_nominal, envelope_nominal);
    assert_ne!(point_type_id, status_type_id);
    assert_ne!(status_type_id, envelope_type_id);
    assert_ne!(point_type_id, envelope_type_id);
    for (path, nominal, type_id) in [
        (point_path, point_nominal, point_type_id),
        (status_path, status_nominal, status_type_id),
        (envelope_path, envelope_nominal, envelope_type_id),
    ] {
        assert_eq!(env.nominal_id_for_path(&path), Some(nominal));
        assert_eq!(env.nominal_path_by_id(nominal), Some(&path));
        assert!(matches!(env.get(type_id), Some(TypeDefinition::Custom(_))));
    }

    let point_fields = env
        .fields_for(point_type_id)
        .expect("field-only type should expose common fields");
    assert_eq!(point_fields.len(), 1);
    assert_eq!(point_fields[0].type_id, int_type);
    assert_eq!(
        env.variants_for(point_type_id)
            .map(|variants| variants.len()),
        Some(0),
        "field-only variants_for is an empty slice, not None"
    );

    assert_eq!(
        env.fields_for(status_type_id).map(|fields| fields.len()),
        Some(0),
        "variant-only fields_for is an empty slice, not None"
    );
    let status_variants = env
        .variants_for(status_type_id)
        .expect("variant-only type should expose variants");
    assert_eq!(status_variants.len(), 1);
    assert!(status_variants[0].payload.is_empty());
    assert_eq!(status_variants[0].name, ready_name);

    let envelope_fields = env
        .fields_for(envelope_type_id)
        .expect("mixed type should expose common fields");
    assert_eq!(envelope_fields.len(), 1);
    assert_eq!(envelope_fields[0].name, value_name);
    assert_eq!(envelope_fields[0].type_id, int_type);
    let envelope_variants = env
        .variants_for(envelope_type_id)
        .expect("mixed type should expose variants");
    assert_eq!(envelope_variants.len(), 1);
    assert_eq!(envelope_variants[0].name, full_name);
    assert_eq!(envelope_variants[0].payload.len(), 1);
    assert_eq!(envelope_variants[0].payload[0].name, detail_name);
    assert_eq!(envelope_variants[0].payload[0].type_id, string_type);

    let path_fork = path_builder.fork_source().fork_for_module();
    let value_id = table.intern("value");
    let value_field = env
        .field_for(point_type_id, value_id, &path_fork)
        .expect("direct field lookup should find the common field");
    assert_eq!(value_field.type_id, int_type);
    assert!(
        env.field_for(envelope_type_id, table.intern("detail"), &path_fork)
            .is_none(),
        "payload fields are not common-field lookups"
    );
}

#[test]
fn generic_member_definition_queries_return_substituted_borrowed_views() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();

    let box_parameter_name = table.intern("T");
    let box_parameters = single_generic_parameter_list(box_parameter_name);
    let registered_box_parameters =
        env.register_generic_parameter_list(box_parameters.into_iter(), &Default::default());
    let box_parameter_list = registered_box_parameters.list_id;
    let box_parameter_id = registered_box_parameters.canonical_by_local[&TypeParameterId(0)];
    let box_parameter_type_id = env
        .type_id_for_generic_parameter(box_parameter_id)
        .expect("registered struct parameter should have a TypeId");

    let item_name = test_path(&mut path_builder, &mut table, "item");
    let box_path = test_path(&mut path_builder, &mut table, "Box");
    let (box_nominal_id, _) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: box_path,
        generic_parameters: Some(box_parameter_list),
        fields: vec![FieldDefinition {
            name: item_name,
            type_id: box_parameter_type_id,
            span: None,
        }]
        .into_boxed_slice(),
        variants: Box::new([]),
    });

    let box_of_int = env.intern_generic_instance(
        box_nominal_id,
        Box::new([builtin_type_ids::fixed_scalar(FixedScalar::I32)]),
    );
    let borrowed_fields: Option<&[FieldDefinition]> = env.fields_for(box_of_int);
    assert_eq!(borrowed_fields.map(|fields| fields.len()), Some(1));

    let path_fork = path_builder.fork_source().fork_for_module();
    let item_id = table.intern("item");
    let item_field = env
        .field_for(box_of_int, item_id, &path_fork)
        .expect("direct field lookup should find substituted generic field");
    assert_eq!(
        item_field.type_id,
        builtin_type_ids::fixed_scalar(FixedScalar::I32)
    );

    let state_parameter_name = table.intern("U");
    let state_parameters = single_generic_parameter_list(state_parameter_name);
    let registered_state_parameters =
        env.register_generic_parameter_list(state_parameters.into_iter(), &Default::default());
    let state_parameter_list = registered_state_parameters.list_id;
    let state_parameter_id = registered_state_parameters.canonical_by_local[&TypeParameterId(0)];
    let state_parameter_type_id = env
        .type_id_for_generic_parameter(state_parameter_id)
        .expect("registered choice parameter should have a TypeId");

    let state_path = test_path(&mut path_builder, &mut table, "State");
    let full_name = table.intern("Full");
    let inner_name = test_path(&mut path_builder, &mut table, "inner");
    let (state_nominal_id, _) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: state_path,
        generic_parameters: Some(state_parameter_list),
        fields: Box::new([]),
        variants: vec![CustomVariantDefinition {
            name: full_name,
            tag: 0,
            payload: vec![FieldDefinition {
                name: inner_name,
                type_id: state_parameter_type_id,
                span: None,
            }]
            .into_boxed_slice(),
            span: None,
        }]
        .into_boxed_slice(),
    });

    let state_of_string =
        env.intern_generic_instance(state_nominal_id, Box::new([env.builtins().string]));
    let borrowed_variants: Option<&[CustomVariantDefinition]> = env.variants_for(state_of_string);
    assert_eq!(borrowed_variants.map(|variants| variants.len()), Some(1));

    let full_variant = env
        .variants_for(state_of_string)
        .and_then(|variants| variants.iter().find(|variant| variant.name == full_name))
        .expect("direct variant lookup should find substituted generic variant");
    assert_eq!(full_variant.payload[0].type_id, env.builtins().string);
}

#[test]
fn receiver_key_queries_use_type_id_semantics() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();

    assert_eq!(
        env.receiver_key_for_type_id(builtin_type_ids::fixed_scalar(FixedScalar::I32)),
        None,
        "fixed scalars have no member receiver"
    );
    assert_eq!(env.receiver_key_for_type_id(env.builtins().string), None);
    assert_eq!(
        env.receiver_key_for_type_id(env.builtins().char),
        Some(ReceiverKey::BuiltinScalar(BuiltinScalarReceiver::Char))
    );

    let mut path_builder = PathInternerBuilder::new();
    let point_path = test_path(&mut path_builder, &mut table, "Point");
    let (_, point_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: point_path,
        generic_parameters: None,
        fields: Box::new([]),
        variants: Box::new([]),
    });
    assert_eq!(
        env.receiver_key_for_type_id(point_type_id),
        Some(ReceiverKey::Custom(point_path))
    );

    let external_type = ExternalTypeId(42);
    let external_type_id = env.intern_external(external_type);
    assert_eq!(
        env.receiver_key_for_type_id(external_type_id),
        Some(ReceiverKey::External(external_type)),
        "external opaque types keep receiver keys for builder-owned external member metadata"
    );

    let box_parameter_name = table.intern("T");
    let box_parameters = single_generic_parameter_list(box_parameter_name);
    let registered_box_parameters =
        env.register_generic_parameter_list(box_parameters.into_iter(), &Default::default());
    let box_parameter_list = registered_box_parameters.list_id;
    let box_path = test_path(&mut path_builder, &mut table, "Box");
    let (box_nominal_id, _) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: box_path,
        generic_parameters: Some(box_parameter_list),
        fields: Box::new([]),
        variants: Box::new([]),
    });
    let box_of_int = env.intern_generic_instance(
        box_nominal_id,
        Box::new([builtin_type_ids::fixed_scalar(FixedScalar::I32)]),
    );
    assert_eq!(
        env.receiver_key_for_type_id(box_of_int),
        Some(ReceiverKey::Custom(box_path)),
        "generic instances use their constructor key for receiver-method lookup"
    );
}

#[test]
fn updating_choice_variants_preserves_generic_parameter_list() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();
    let path = test_path(&mut path_builder, &mut table, "ResultShape");
    let parameter_name = table.intern("T");

    let parameter_ids = single_generic_parameter_list(parameter_name);
    let parameter_list = env
        .register_generic_parameter_list(parameter_ids.into_iter(), &Default::default())
        .list_id;

    let (_, shape_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path,
        generic_parameters: Some(parameter_list),
        fields: Box::new([]),
        variants: Box::new([]),
    });

    env.update_nominal_members(
        shape_type_id,
        Box::new([]),
        vec![CustomVariantDefinition {
            name: table.intern("Empty"),
            tag: 0,
            payload: Box::new([]),
            span: None,
        }]
        .into_boxed_slice(),
    );

    assert_eq!(
        env.generic_parameter_list_id_for_type(shape_type_id),
        Some(parameter_list)
    );
}

#[test]
fn updating_nominal_members_refreshes_mixed_generic_instance_views() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();
    let path = test_path(&mut path_builder, &mut table, "Envelope");
    let parameter_name = table.intern("T");

    let parameter_ids = single_generic_parameter_list(parameter_name);
    let registered_parameters =
        env.register_generic_parameter_list(parameter_ids.into_iter(), &Default::default());
    let parameter_list = registered_parameters.list_id;
    let parameter_id = registered_parameters.canonical_by_local[&TypeParameterId(0)];
    let parameter_type_id = env
        .type_id_for_generic_parameter(parameter_id)
        .expect("registered generic parameter should have a TypeId");

    let full = table.intern("Full");
    let (nominal_id, type_id) = env.register_nominal_shell(CustomTypeDefinition {
        id: NominalTypeId(0),
        path,
        generic_parameters: Some(parameter_list),
        fields: Box::new([]),
        variants: Box::new([CustomVariantDefinition {
            name: full,
            tag: 0,
            payload: Box::new([]),
            span: None,
        }]),
    });

    let instance_of_parameter =
        env.intern_generic_instance(nominal_id, Box::new([parameter_type_id]));
    let int_type_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let mut mapping = FxHashMap::default();
    mapping.insert(parameter_id, int_type_id);

    let instance_of_int = env.substitute_type_id(instance_of_parameter, &mapping);
    assert!(
        env.custom_type_for(instance_of_int)
            .is_some_and(CustomTypeDefinition::has_variants)
    );
    assert!(!env.custom_members_published(instance_of_int));
    assert_eq!(
        env.fields_for(instance_of_int).map(|fields| fields.len()),
        Some(0),
        "the pre-update instance starts with the shell's empty common fields"
    );
    assert_eq!(
        env.variants_for(instance_of_int)
            .map(|variants| variants.len()),
        Some(0),
        "the pre-update instance keeps untyped variant identities out of payload lookups"
    );

    let common_name = test_path(&mut path_builder, &mut table, "common");
    let payload_name = test_path(&mut path_builder, &mut table, "payload");
    env.update_nominal_members(
        type_id,
        vec![FieldDefinition {
            name: common_name,
            type_id: parameter_type_id,
            span: None,
        }]
        .into_boxed_slice(),
        vec![CustomVariantDefinition {
            name: full,
            tag: 0,
            payload: vec![FieldDefinition {
                name: payload_name,
                type_id: parameter_type_id,
                span: None,
            }]
            .into_boxed_slice(),
            span: None,
        }]
        .into_boxed_slice(),
    );
    assert!(env.custom_members_published(instance_of_int));

    let fields = env
        .fields_for(instance_of_int)
        .expect("updated mixed instance should expose the substituted common field");
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].name, common_name);
    assert_eq!(fields[0].type_id, int_type_id);

    let variants = env
        .variants_for(instance_of_int)
        .expect("updated mixed instance should expose the substituted variant");
    assert_eq!(variants.len(), 1);
    assert_eq!(variants[0].payload.len(), 1);
    assert_eq!(variants[0].payload[0].name, payload_name);
    assert_eq!(variants[0].payload[0].type_id, int_type_id);

    assert_eq!(
        env.substitute_type_id(instance_of_parameter, &mapping),
        instance_of_int,
        "nominal patching should preserve the canonical generic instance TypeId"
    );
}

#[test]
fn remap_string_ids_updates_definitions_indexes_and_generic_instance_caches() {
    let mut env = TypeEnvironment::new();
    let mut local_table = StringTable::new();
    let source_id = SourceId::from_index(7);
    let source_span = {
        let mut builder = ExtendedSpanBuilder::new();
        SourceSpan::new(
            source_id,
            LocalSpan::exact(12, 4, &mut builder).expect("test field span should encode"),
        )
    };

    let mut path_builder = PathInternerBuilder::new();
    let box_path = test_path(&mut path_builder, &mut local_table, "Box");
    let box_parameter_name = local_table.intern("T");
    let box_parameter_ids = single_generic_parameter_list(box_parameter_name);
    let box_registered_parameters =
        env.register_generic_parameter_list(box_parameter_ids.into_iter(), &Default::default());
    let box_parameter_list = box_registered_parameters.list_id;
    let box_parameter_id = box_registered_parameters.canonical_by_local[&TypeParameterId(0)];
    let box_parameter_type_id = env
        .type_id_for_generic_parameter(box_parameter_id)
        .expect("registered box parameter should have a TypeId");

    let value_name = test_path(&mut path_builder, &mut local_table, "value");
    let (box_nominal_id, box_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: box_path,
        generic_parameters: Some(box_parameter_list),
        fields: vec![FieldDefinition {
            name: value_name,
            type_id: box_parameter_type_id,
            span: Some(source_span),
        }]
        .into_boxed_slice(),
        variants: Box::new([]),
    });
    let box_of_int = env.intern_generic_instance(
        box_nominal_id,
        Box::new([builtin_type_ids::fixed_scalar(FixedScalar::I32)]),
    );

    let state_path = test_path(&mut path_builder, &mut local_table, "State");
    let state_parameter_name = local_table.intern("U");
    let state_parameter_ids = single_generic_parameter_list(state_parameter_name);
    let state_registered_parameters =
        env.register_generic_parameter_list(state_parameter_ids.into_iter(), &Default::default());
    let state_parameter_list = state_registered_parameters.list_id;
    let state_parameter_id = state_registered_parameters.canonical_by_local[&TypeParameterId(0)];
    let state_parameter_type_id = env
        .type_id_for_generic_parameter(state_parameter_id)
        .expect("registered state parameter should have a TypeId");

    let item_name = test_path(&mut path_builder, &mut local_table, "item");
    let (state_nominal_id, _state_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: state_path,
        generic_parameters: Some(state_parameter_list),
        fields: Box::new([]),
        variants: vec![CustomVariantDefinition {
            name: local_table.intern("Full"),
            tag: 0,
            payload: vec![FieldDefinition {
                name: item_name,
                type_id: state_parameter_type_id,
                span: Some(source_span),
            }]
            .into_boxed_slice(),
            span: Some(source_span),
        }]
        .into_boxed_slice(),
    });
    let state_of_string =
        env.intern_generic_instance(state_nominal_id, Box::new([env.builtins().string]));

    let named_parameter = local_table.intern("input");
    let function_type_id = env.insert_function_type_for_test(FunctionTypeDefinition {
        parameters: vec![FunctionParameterDefinition {
            name: Some(named_parameter),
            type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
        }]
        .into_boxed_slice(),
        return_contract: (CallableReturnShape::from_slots(vec![env.builtins().string], None))
            .into(),
    });

    let mut merged_table = StringTable::new();
    merged_table.intern("preexisting-name");
    let remap = merged_table.merge_from(&local_table);

    let mut remap_cache = TypeEnvironmentRemapCache::default();
    env.remap_string_ids_with_cache(&remap, &mut remap_cache);

    let remapped_box_path = box_path;
    assert_eq!(
        env.nominal_id_for_path(&remapped_box_path),
        Some(box_nominal_id)
    );
    let mut remapped_path_builder = PathInternerBuilder::new();
    let remapped_box_path = test_path(&mut remapped_path_builder, &mut merged_table, "Box");
    assert_eq!(
        env.nominal_id_for_path(&remapped_box_path),
        Some(box_nominal_id)
    );
    assert_eq!(
        display_type(
            box_type_id,
            &env,
            &merged_table,
            remapped_path_builder.paths()
        ),
        "Box"
    );
    assert_eq!(
        display_type(
            box_of_int,
            &env,
            &merged_table,
            remapped_path_builder.paths()
        ),
        "Box of I32"
    );

    let generic_parameters = env
        .generic_parameters(box_parameter_list)
        .expect("generic parameter list should survive remapping");
    assert_eq!(
        merged_table.resolve(generic_parameters.parameters[0].name),
        "T"
    );

    let Some(TypeDefinition::GenericParameter(parameter)) = env.get(box_parameter_type_id) else {
        panic!("generic parameter TypeId should still point to a generic parameter definition");
    };
    assert_eq!(merged_table.resolve(parameter.name), "T");

    let Some(TypeDefinition::Function(function)) = env.get(function_type_id) else {
        panic!("function TypeId should still point to a function definition");
    };
    assert_eq!(
        function.parameters[0]
            .name
            .map(|name| merged_table.resolve(name)),
        Some("input")
    );

    let fields = env
        .fields_for(box_of_int)
        .expect("generic struct substituted fields should survive remapping");
    assert_eq!(
        path_builder
            .paths()
            .component(fields[0].name)
            .map(|name| local_table.resolve(name)),
        Some("value")
    );
    assert_eq!(fields[0].span, Some(source_span));

    let variants = env
        .variants_for(state_of_string)
        .expect("generic choice substituted variants should survive remapping");
    assert_eq!(merged_table.resolve(variants[0].name), "Full");

    let fields = &variants[0].payload;
    assert_eq!(
        path_builder
            .paths()
            .component(fields[0].name)
            .map(|name| local_table.resolve(name)),
        Some("item")
    );
    assert_eq!(fields[0].span, Some(source_span));
}

#[test]
fn custom_type_definition_resolves_registered_nominals_and_rejects_missing_ids() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();
    let struct_path = test_path(&mut path_builder, &mut table, "Point");
    let choice_path = test_path(&mut path_builder, &mut table, "Status");

    let (struct_nominal, struct_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: struct_path,
        generic_parameters: None,
        fields: Box::new([]),
        variants: Box::new([]),
    });
    let interleaved_collection =
        env.intern_collection(builtin_type_ids::fixed_scalar(FixedScalar::I32), None);

    let (choice_nominal, choice_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: choice_path,
        generic_parameters: None,
        fields: Box::new([]),
        variants: vec![CustomVariantDefinition {
            name: table.intern("Ready"),
            tag: 0,
            payload: Box::new([]),
            span: None,
        }]
        .into_boxed_slice(),
    });

    assert_eq!(
        env.type_id_for_nominal_id(struct_nominal),
        Some(struct_type_id)
    );
    assert_eq!(
        env.type_id_for_nominal_id(choice_nominal),
        Some(choice_type_id)
    );
    assert!(matches!(
        env.get(interleaved_collection),
        Some(TypeDefinition::Constructed(_))
    ));
    assert!(env.custom_type_for(interleaved_collection).is_none());
    let generated = env.fork_for_generated();
    assert_eq!(
        generated
            .custom_type_definition(struct_nominal)
            .map(|definition| definition.path),
        Some(struct_path)
    );
    assert_eq!(
        generated
            .custom_type_definition(choice_nominal)
            .map(|definition| definition.path),
        Some(choice_path)
    );
    assert!(
        generated
            .custom_type_definition(choice_nominal)
            .is_some_and(CustomTypeDefinition::has_variants)
    );
    assert!(
        env.custom_type_definition(NominalTypeId(u32::MAX))
            .is_none()
    );
    assert_eq!(env.type_id_for_nominal_id(NominalTypeId(u32::MAX)), None);
}

#[test]
fn generated_fork_appends_local_nominals_after_inherited_prefix() {
    let mut requester = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();
    let inherited_path = test_path(&mut path_builder, &mut table, "Inherited");
    let (inherited_nominal, inherited_type_id) =
        requester.register_nominal_custom(CustomTypeDefinition {
            id: NominalTypeId(0),
            path: inherited_path,
            generic_parameters: None,
            fields: Box::new([]),
            variants: Box::new([]),
        });

    let mut generated = requester.fork_for_generated();
    let interleaved_type_id =
        generated.intern_collection(builtin_type_ids::fixed_scalar(FixedScalar::I32), None);
    let local_path = test_path(&mut path_builder, &mut table, "Local");
    let (local_nominal, local_type_id) = generated.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: local_path,
        generic_parameters: None,
        fields: Box::new([]),
        variants: vec![CustomVariantDefinition {
            name: table.intern("Ready"),
            tag: 0,
            payload: Box::new([]),
            span: None,
        }]
        .into_boxed_slice(),
    });

    assert_eq!(
        local_nominal,
        NominalTypeId(inherited_nominal.0 + 1),
        "local nominal IDs must continue after the inherited prefix"
    );
    assert_eq!(
        generated.type_id_for_nominal_id(inherited_nominal),
        Some(inherited_type_id)
    );
    assert_eq!(
        generated.type_id_for_nominal_id(local_nominal),
        Some(local_type_id)
    );
    assert!(matches!(
        generated.get(interleaved_type_id),
        Some(TypeDefinition::Constructed(_))
    ));
    assert_eq!(
        generated.nominal_path_by_id(local_nominal),
        Some(&local_path)
    );
}

#[test]
fn mutually_referring_nominal_shells_patch_the_canonical_payloads() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();
    let left_path = test_path(&mut path_builder, &mut table, "Left");
    let right_path = test_path(&mut path_builder, &mut table, "Right");
    let left_field_name = test_path(&mut path_builder, &mut table, "right");
    let right_field_name = test_path(&mut path_builder, &mut table, "left");

    let (_, left_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: left_path,
        generic_parameters: None,
        fields: Box::new([]),
        variants: Box::new([]),
    });
    let (_, right_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: right_path,
        generic_parameters: None,
        fields: vec![FieldDefinition {
            name: right_field_name,
            type_id: left_type_id,
            span: None,
        }]
        .into_boxed_slice(),
        variants: Box::new([]),
    });

    env.update_nominal_members(
        left_type_id,
        vec![FieldDefinition {
            name: left_field_name,
            type_id: right_type_id,
            span: None,
        }]
        .into_boxed_slice(),
        Box::new([]),
    );

    assert_eq!(
        env.fields_for(left_type_id)
            .and_then(|fields| fields.first())
            .map(|field| field.type_id),
        Some(right_type_id)
    );
    assert_eq!(
        env.fields_for(right_type_id)
            .and_then(|fields| fields.first())
            .map(|field| field.type_id),
        Some(left_type_id)
    );
}

#[test]
fn collection_element_type_query_works() {
    let mut env = TypeEnvironment::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let collection = env.intern_constructed(
        TypeConstructor::Builtin(BuiltinTypeConstructor::Collection {
            fixed_capacity: None,
        }),
        Box::new([int]),
    );

    assert_eq!(env.collection_element_type(collection), Some(int));
}

#[test]
fn option_inner_type_query_works() {
    let mut env = TypeEnvironment::new();
    let string = env.builtins().string;

    let option = env.intern_option(string);

    assert_eq!(env.option_inner_type(option), Some(string));
}

#[test]
fn option_interning_is_deterministic() {
    let mut env = TypeEnvironment::new();
    let string = env.builtins().string;

    let option_a = env.intern_option(string);
    let option_b = env.intern_option(string);

    assert_eq!(option_a, option_b);
    assert!(env.is_option(option_a));
}

#[test]
fn copy_eligibility_checks_inactive_payloads_and_nested_containers() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut paths = PathInternerBuilder::new();
    let response_path = test_path(&mut paths, &mut table, "Response");
    let common_path = test_path(&mut paths, &mut table, "code");
    let payload_path = test_path(&mut paths, &mut table, "handle");
    let scalar = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let opaque = env.intern_external(ExternalTypeId(42));
    let nested = env.intern_option(opaque);
    let callback = env.intern_function(FunctionTypeKey {
        parameters: Box::new([]),
        return_contract: (CallableReturnShape::from_slots([], None)).into(),
    });
    let (_, response) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: response_path,
        generic_parameters: None,
        fields: vec![FieldDefinition {
            name: common_path,
            type_id: scalar,
            span: None,
        }]
        .into_boxed_slice(),
        variants: vec![
            CustomVariantDefinition {
                name: table.intern("Ready"),
                tag: 0,
                payload: Box::new([]),
                span: None,
            },
            CustomVariantDefinition {
                name: table.intern("Failed"),
                tag: 1,
                payload: vec![FieldDefinition {
                    name: payload_path,
                    type_id: nested,
                    span: None,
                }]
                .into_boxed_slice(),
                span: None,
            },
        ]
        .into_boxed_slice(),
    });
    assert_eq!(env.check_explicit_copy(scalar), Ok(()));
    for ineligible in [opaque, nested, callback, response] {
        assert_eq!(
            env.check_explicit_copy(ineligible),
            Err(CopyRestriction::NonCopyableType)
        );
    }
}

#[test]
fn copy_eligibility_checks_substituted_inactive_generic_payload() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut paths = PathInternerBuilder::new();
    let name = table.intern("T");
    let registered = env.register_generic_parameter_list(
        single_generic_parameter_list(name).into_iter(),
        &Default::default(),
    );
    let parameter = env
        .type_id_for_generic_parameter(registered.canonical_by_local[&TypeParameterId(0)])
        .expect("registered parameter has a type");
    let choice_path = test_path(&mut paths, &mut table, "Choice");
    let payload_path = test_path(&mut paths, &mut table, "value");
    let (nominal, _) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: choice_path,
        generic_parameters: Some(registered.list_id),
        fields: Box::new([]),
        variants: vec![
            CustomVariantDefinition {
                name: table.intern("Ready"),
                tag: 0,
                payload: Box::new([]),
                span: None,
            },
            CustomVariantDefinition {
                name: table.intern("Stored"),
                tag: 1,
                payload: vec![FieldDefinition {
                    name: payload_path,
                    type_id: parameter,
                    span: None,
                }]
                .into_boxed_slice(),
                span: None,
            },
        ]
        .into_boxed_slice(),
    });
    let callback = env.intern_function(FunctionTypeKey {
        parameters: Box::new([]),
        return_contract: CallableReturnShape::from_slots([], None).into(),
    });
    let symbolic = env.intern_generic_instance(nominal, Box::new([parameter]));
    let eligible = env.intern_generic_instance(
        nominal,
        Box::new([builtin_type_ids::fixed_scalar(FixedScalar::I32)]),
    );
    let ineligible = env.intern_generic_instance(nominal, Box::new([callback]));

    assert_eq!(
        env.check_explicit_copy(symbolic),
        Err(CopyRestriction::MissingCopyGuarantee)
    );
    assert_eq!(env.check_explicit_copy(eligible), Ok(()));
    assert_eq!(
        env.check_explicit_copy(ineligible),
        Err(CopyRestriction::NonCopyableType)
    );
}

#[test]
fn runtime_equality_query_accepts_supported_scalar_types() {
    let env = TypeEnvironment::new();

    assert!(env.supports_runtime_equality(env.builtins().bool));
    assert!(env.supports_runtime_equality(env.builtins().char));
    assert!(env.supports_runtime_equality(env.builtins().string));

    for scalar in FixedScalar::ALL {
        assert!(
            env.supports_runtime_equality(builtin_type_ids::fixed_scalar(scalar)),
            "{} supports runtime equality",
            scalar.name()
        );
    }
}

#[test]
fn runtime_equality_accepts_empty_custom_types_but_not_collections_functions_or_externals() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();
    let struct_path = test_path(&mut path_builder, &mut table, "Point");
    let int_type_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let (_, struct_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: struct_path,
        generic_parameters: None,
        fields: Box::new([]),
        variants: Box::new([]),
    });
    let collection_type_id = env.intern_constructed(
        TypeConstructor::Builtin(BuiltinTypeConstructor::Collection {
            fixed_capacity: None,
        }),
        Box::new([int_type_id]),
    );
    let function_type_id = env.intern_function(FunctionTypeKey {
        parameters: Box::new([]),
        return_contract: (CallableReturnShape::from_slots([], None)).into(),
    });
    let external_type_id = env.intern_external(ExternalTypeId(42));

    assert!(env.supports_runtime_equality(struct_type_id));
    assert!(!env.supports_runtime_equality(collection_type_id));
    assert!(!env.supports_runtime_equality(function_type_id));
    assert!(!env.supports_runtime_equality(external_type_id));
}

#[test]
fn runtime_equality_query_accepts_unit_choices() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();
    let path = test_path(&mut path_builder, &mut table, "Status");

    let (_, choice_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path,
        generic_parameters: None,
        fields: Box::new([]),
        variants: vec![CustomVariantDefinition {
            name: table.intern("Ready"),
            tag: 0,
            payload: Box::new([]),
            span: None,
        }]
        .into_boxed_slice(),
    });

    assert!(env.supports_runtime_equality(choice_type_id));
}

#[test]
fn runtime_equality_query_accepts_choice_payloads_when_fields_do() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();
    let path = test_path(&mut path_builder, &mut table, "Response");
    let int_type_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let value_name = test_path(&mut path_builder, &mut table, "value");
    let (_, choice_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path,
        generic_parameters: None,
        fields: Box::new([]),
        variants: vec![CustomVariantDefinition {
            name: table.intern("Ok"),
            tag: 0,
            payload: vec![FieldDefinition {
                name: value_name,
                type_id: int_type_id,
                span: None,
            }]
            .into_boxed_slice(),
            span: None,
        }]
        .into_boxed_slice(),
    });

    assert!(env.supports_runtime_equality(choice_type_id));
}

#[test]
fn runtime_equality_query_rejects_choice_payloads_when_fields_do_not() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();
    let path = test_path(&mut path_builder, &mut table, "Response");
    let function_type_id = env.intern_function(FunctionTypeKey {
        parameters: Box::new([]),
        return_contract: (CallableReturnShape::from_slots([], None)).into(),
    });

    let callback_name = test_path(&mut path_builder, &mut table, "callback");
    let (_, choice_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path,
        generic_parameters: None,
        fields: Box::new([]),
        variants: vec![CustomVariantDefinition {
            name: table.intern("Ok"),
            tag: 0,
            payload: vec![FieldDefinition {
                name: callback_name,
                type_id: function_type_id,
                span: None,
            }]
            .into_boxed_slice(),
            span: None,
        }]
        .into_boxed_slice(),
    });

    assert!(!env.supports_runtime_equality(choice_type_id));
}

#[test]
fn runtime_equality_query_rejects_recursive_choice_payloads() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();
    let path = test_path(&mut path_builder, &mut table, "Recursive");

    let (_, choice_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path,
        generic_parameters: None,
        fields: Box::new([]),
        variants: Box::new([]),
    });

    let next_name = test_path(&mut path_builder, &mut table, "next");
    env.update_nominal_members(
        choice_type_id,
        Box::new([]),
        vec![CustomVariantDefinition {
            name: table.intern("Next"),
            tag: 0,
            payload: vec![FieldDefinition {
                name: next_name,
                type_id: choice_type_id,
                span: None,
            }]
            .into_boxed_slice(),
            span: None,
        }]
        .into_boxed_slice(),
    );

    assert!(!env.supports_runtime_equality(choice_type_id));
}
#[test]
fn external_type_interning_reuses_ids() {
    let mut env = TypeEnvironment::new();
    let external_type = ExternalTypeId(42);

    let first = env.intern_external(external_type);
    let second = env.intern_external(external_type);

    assert_eq!(first, second);
}

#[test]
fn external_type_interning_distinguishes_external_ids() {
    let mut env = TypeEnvironment::new();

    let first = env.intern_external(ExternalTypeId(1));
    let second = env.intern_external(ExternalTypeId(2));

    assert_ne!(first, second);
}

#[test]
fn external_type_id_interns_canonical_environment_identity() {
    let mut env = TypeEnvironment::new();
    let external_type = ExternalTypeId(7);

    let type_id = env.intern_external(external_type);

    assert!(matches!(
        env.get(type_id),
        Some(TypeDefinition::External(definition)) if definition.type_id == external_type
    ));
}

#[test]
fn intern_generic_instance_reuses_ids() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();

    let mut path_builder = PathInternerBuilder::new();
    let box_path = test_path(&mut path_builder, &mut table, "Box");
    let box_parameter_name = table.intern("T");
    let box_parameter_ids = single_generic_parameter_list(box_parameter_name);
    let box_registered_parameters =
        env.register_generic_parameter_list(box_parameter_ids.into_iter(), &Default::default());
    let box_parameter_list = box_registered_parameters.list_id;
    let box_parameter_id = box_registered_parameters.canonical_by_local[&TypeParameterId(0)];
    let box_parameter_type_id = env
        .type_id_for_generic_parameter(box_parameter_id)
        .expect("registered generic parameter should have a TypeId");

    let value_name = test_path(&mut path_builder, &mut table, "value");
    let (box_nominal, box_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: box_path,
        generic_parameters: Some(box_parameter_list),
        fields: Box::new([]),
        variants: Box::new([]),
    });
    env.update_nominal_members(
        box_type_id,
        vec![FieldDefinition {
            name: value_name,
            type_id: box_parameter_type_id,
            span: None,
        }]
        .into_boxed_slice(),
        Box::new([]),
    );

    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let instance_a = env.intern_generic_instance(box_nominal, Box::new([int]));
    let count_after_first_intern = env.type_count();
    let instance_b = env.intern_generic_instance(box_nominal, Box::new([int]));

    assert_eq!(
        instance_a, instance_b,
        "same generic instance key should reuse TypeId"
    );
    assert_eq!(
        env.type_count(),
        count_after_first_intern,
        "re-interning a known key should not add another definition"
    );
    assert!(matches!(
        env.get(instance_b),
        Some(TypeDefinition::GenericInstance(def))
            if def.base == box_nominal && def.arguments == Box::new([int])
    ));

    let fields = env
        .fields_for(instance_b)
        .expect("generic struct instance should expose substituted fields");
    assert_eq!(fields.len(), 1);
    assert_eq!(
        fields[0].type_id, int,
        "the substituted field should resolve the parameter to the concrete argument"
    );
}

#[test]
fn intern_generic_instance_distinguishes_different_arguments() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();

    let mut path_builder = PathInternerBuilder::new();
    let pair_path = test_path(&mut path_builder, &mut table, "Pair");
    let pair_parameter_ids = [
        (TypeParameterId(0), table.intern("First")),
        (TypeParameterId(1), table.intern("Second")),
    ];
    let pair_registered_parameters =
        env.register_generic_parameter_list(pair_parameter_ids.into_iter(), &Default::default());
    let pair_parameter_list = pair_registered_parameters.list_id;
    let first_parameter_type_id = env
        .type_id_for_generic_parameter(
            pair_registered_parameters.canonical_by_local[&TypeParameterId(0)],
        )
        .expect("registered generic parameter should have a TypeId");
    let second_parameter_type_id = env
        .type_id_for_generic_parameter(
            pair_registered_parameters.canonical_by_local[&TypeParameterId(1)],
        )
        .expect("registered generic parameter should have a TypeId");

    let first_name = test_path(&mut path_builder, &mut table, "first");
    let second_name = test_path(&mut path_builder, &mut table, "second");
    let (pair_nominal, pair_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: pair_path,
        generic_parameters: Some(pair_parameter_list),
        fields: Box::new([]),
        variants: Box::new([]),
    });
    env.update_nominal_members(
        pair_type_id,
        vec![
            FieldDefinition {
                name: first_name,
                type_id: first_parameter_type_id,
                span: None,
            },
            FieldDefinition {
                name: second_name,
                type_id: second_parameter_type_id,
                span: None,
            },
        ]
        .into_boxed_slice(),
        Box::new([]),
    );

    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let string = env.builtins().string;

    let pair_of_int_string = env.intern_generic_instance(pair_nominal, Box::new([int, string]));
    let pair_of_string_int = env.intern_generic_instance(pair_nominal, Box::new([string, int]));

    assert_ne!(
        pair_of_int_string, pair_of_string_int,
        "argument order is part of the generic instance identity"
    );

    let fields = env
        .fields_for(pair_of_int_string)
        .expect("generic struct instance should expose substituted fields");
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].type_id, int);
    assert_eq!(fields[1].type_id, string);

    let swapped_fields = env
        .fields_for(pair_of_string_int)
        .expect("generic struct instance should expose substituted fields");
    assert_eq!(swapped_fields[0].type_id, string);
    assert_eq!(swapped_fields[1].type_id, int);
}

#[test]
fn intern_generic_instance_distinguishes_identically_shaped_bases() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();

    let mut register_generic_box = |spelling: &str| -> NominalTypeId {
        let path = test_path(&mut path_builder, &mut table, spelling);
        let parameter_ids = single_generic_parameter_list(table.intern("T"));
        let registered_parameters =
            env.register_generic_parameter_list(parameter_ids.into_iter(), &Default::default());
        let parameter_type_id = env
            .type_id_for_generic_parameter(
                registered_parameters.canonical_by_local[&TypeParameterId(0)],
            )
            .expect("registered generic parameter should have a TypeId");

        let value_name = test_path(&mut path_builder, &mut table, "value");
        let (nominal_id, struct_type_id) = env.register_nominal_custom(CustomTypeDefinition {
            id: NominalTypeId(0),
            path,
            generic_parameters: Some(registered_parameters.list_id),
            fields: Box::new([]),
            variants: Box::new([]),
        });
        env.update_nominal_members(
            struct_type_id,
            vec![FieldDefinition {
                name: value_name,
                type_id: parameter_type_id,
                span: None,
            }]
            .into_boxed_slice(),
            Box::new([]),
        );
        nominal_id
    };

    let box_a_nominal = register_generic_box("BoxA");
    let box_b_nominal = register_generic_box("BoxB");

    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let box_a_of_int = env.intern_generic_instance(box_a_nominal, Box::new([int]));
    let box_b_of_int = env.intern_generic_instance(box_b_nominal, Box::new([int]));

    assert_ne!(
        box_a_of_int, box_b_of_int,
        "instances of different nominal bases must not share a TypeId, even with identical field shapes and arguments"
    );

    let box_a_fields = env
        .fields_for(box_a_of_int)
        .expect("generic struct instance should expose substituted fields");
    let box_b_fields = env
        .fields_for(box_b_of_int)
        .expect("generic struct instance should expose substituted fields");
    assert_eq!(box_a_fields[0].type_id, int);
    assert_eq!(box_b_fields[0].type_id, int);

    assert_eq!(
        env.intern_generic_instance(box_a_nominal, Box::new([int])),
        box_a_of_int
    );
    assert_eq!(
        env.intern_generic_instance(box_b_nominal, Box::new([int])),
        box_b_of_int
    );
}

#[test]
fn recursive_generic_instance_members_resolve_to_the_same_instance_id() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();
    let list_path = test_path(&mut path_builder, &mut table, "List");
    let parameter_name = table.intern("T");

    let parameter_ids = single_generic_parameter_list(parameter_name);
    let registered_parameters =
        env.register_generic_parameter_list(parameter_ids.into_iter(), &Default::default());
    let parameter_list = registered_parameters.list_id;
    let parameter_type_id = env
        .type_id_for_generic_parameter(
            registered_parameters.canonical_by_local[&TypeParameterId(0)],
        )
        .expect("registered generic parameter should have a TypeId");

    let (list_nominal, list_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: list_path,
        generic_parameters: Some(parameter_list),
        fields: Box::new([]),
        variants: Box::new([]),
    });

    // The canonical member shell refers back to `List of T` itself.
    let list_of_parameter =
        env.intern_generic_instance(list_nominal, Box::new([parameter_type_id]));
    let head_name = test_path(&mut path_builder, &mut table, "head");
    let tail_name = test_path(&mut path_builder, &mut table, "tail");
    env.update_nominal_members(
        list_type_id,
        Box::new([]),
        vec![CustomVariantDefinition {
            name: table.intern("Cons"),
            tag: 0,
            payload: vec![
                FieldDefinition {
                    name: head_name,
                    type_id: parameter_type_id,
                    span: None,
                },
                FieldDefinition {
                    name: tail_name,
                    type_id: list_of_parameter,
                    span: None,
                },
            ]
            .into_boxed_slice(),
            span: None,
        }]
        .into_boxed_slice(),
    );

    // Substituting the recursive tail member re-enters `intern_generic_instance`
    // with the key of the instance currently being populated. This only
    // terminates because the key is registered before substitution runs.
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let list_of_int = env.intern_generic_instance(list_nominal, Box::new([int]));

    let variants = env
        .variants_for(list_of_int)
        .expect("generic choice instance should expose substituted variants");
    assert_eq!(variants.len(), 1);
    let fields = &variants[0].payload;
    assert_eq!(fields[0].type_id, int);
    assert_eq!(
        fields[1].type_id, list_of_int,
        "the recursive member must resolve to the instance being populated"
    );

    let parameter_variants = env
        .variants_for(list_of_parameter)
        .expect("generic choice instance should expose substituted variants");
    let fields = &parameter_variants[0].payload;
    assert_eq!(
        fields[1].type_id, list_of_parameter,
        "the parameter instance's own recursive member resolves to itself"
    );
}

#[test]
fn generic_instance_display_uses_of_syntax() {
    let mut env = TypeEnvironment::new();
    let mut table = StringTable::new();

    let mut path_builder = PathInternerBuilder::new();
    let box_path = test_path(&mut path_builder, &mut table, "Box");
    let (box_nominal, _) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: box_path,
        generic_parameters: None,
        fields: Box::new([]),
        variants: Box::new([]),
    });

    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let box_of_int = env.intern_generic_instance(box_nominal, Box::new([int]));

    assert_eq!(
        display_type(box_of_int, &env, &table, path_builder.paths()),
        "Box of I32"
    );
}

// -----------------------------------------------------------
//  Fixed-capacity collection tests
// -----------------------------------------------------------

#[test]
fn fixed_capacity_collection_interns_to_distinct_type_id() {
    let mut env = TypeEnvironment::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let growable = env.intern_collection(int, None);
    let fixed_64 = env.intern_collection(int, Some(64));

    assert_ne!(
        growable, fixed_64,
        "growable and fixed-capacity collections must be distinct types"
    );
}

#[test]
fn same_fixed_capacity_reuses_type_id() {
    let mut env = TypeEnvironment::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let fixed_a = env.intern_collection(int, Some(64));
    let fixed_b = env.intern_collection(int, Some(64));

    assert_eq!(
        fixed_a, fixed_b,
        "same element + capacity must reuse TypeId"
    );
}

#[test]
fn different_fixed_capacities_are_distinct() {
    let mut env = TypeEnvironment::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let fixed_32 = env.intern_collection(int, Some(32));
    let fixed_64 = env.intern_collection(int, Some(64));

    assert_ne!(
        fixed_32, fixed_64,
        "different capacities must be distinct types"
    );
}

#[test]
fn collection_shape_queries_work() {
    let mut env = TypeEnvironment::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let growable = env.intern_collection(int, None);
    let fixed_64 = env.intern_collection(int, Some(64));

    let shape = env
        .collection_shape(growable)
        .expect("growable should have a shape");
    assert_eq!(shape.element_type, int);
    assert_eq!(shape.fixed_capacity, None);

    let shape = env
        .collection_shape(fixed_64)
        .expect("fixed should have a shape");
    assert_eq!(shape.element_type, int);
    assert_eq!(shape.fixed_capacity, Some(64));

    assert_eq!(env.collection_element_type(growable), Some(int));
    assert_eq!(env.collection_element_type(fixed_64), Some(int));

    assert_eq!(env.collection_fixed_capacity(growable), None);
    assert_eq!(env.collection_fixed_capacity(fixed_64), Some(64));

    // Non-collection returns None
    assert_eq!(env.collection_shape(int), None);
    assert_eq!(env.collection_element_type(int), None);
    assert_eq!(env.collection_fixed_capacity(int), None);
}

#[test]
fn is_collection_works_for_fixed_and_growable() {
    let mut env = TypeEnvironment::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let growable = env.intern_collection(int, None);
    let fixed_64 = env.intern_collection(int, Some(64));

    assert!(env.is_collection(growable));
    assert!(env.is_collection(fixed_64));
    assert!(!env.is_collection(int));
}

#[test]
fn display_type_renders_growable_and_fixed_collections() {
    let mut env = TypeEnvironment::new();
    let table = StringTable::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let growable = env.intern_collection(int, None);
    let fixed_64 = env.intern_collection(int, Some(64));

    assert_eq!(
        display_type(growable, &env, &table, &empty_path_table()),
        "[I32]"
    );
    assert_eq!(
        display_type(fixed_64, &env, &table, &empty_path_table()),
        "[64 I32]"
    );
}

#[test]
fn display_type_renders_nested_fixed_collections() {
    let mut env = TypeEnvironment::new();
    let table = StringTable::new();
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let inner_fixed = env.intern_collection(int, Some(8));
    let outer_fixed = env.intern_collection(inner_fixed, Some(4));

    assert_eq!(
        display_type(outer_fixed, &env, &table, &empty_path_table()),
        "[4 [8 I32]]"
    );
}

#[test]
fn map_interning_reuses_ids() {
    let mut env = TypeEnvironment::new();
    let string = env.builtins().string;
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let map_a = env.intern_map(string, int);
    let map_b = env.intern_map(string, int);

    assert_eq!(map_a, map_b, "same map key/value should reuse TypeId");
}

#[test]
fn distinct_map_types_get_distinct_ids() {
    let mut env = TypeEnvironment::new();
    let string = env.builtins().string;
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let bool = env.builtins().bool;

    let map_string_int = env.intern_map(string, int);
    let map_string_bool = env.intern_map(string, bool);

    assert_ne!(
        map_string_int, map_string_bool,
        "different value types should produce different TypeIds"
    );
}

#[test]
fn map_shape_queries_work() {
    let mut env = TypeEnvironment::new();
    let string = env.builtins().string;
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let map_type = env.intern_map(string, int);

    assert!(env.is_map_type(map_type));
    let shape = env.map_shape(map_type).expect("should have a shape");
    assert_eq!(shape.key_type, string);
    assert_eq!(shape.value_type, int);

    assert!(!env.is_map_type(string));
    assert_eq!(env.map_shape(string), None);
}

#[test]
fn display_renders_map_type() {
    let mut env = TypeEnvironment::new();
    let table = StringTable::new();
    let string = env.builtins().string;
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let map_type = env.intern_map(string, int);

    assert_eq!(
        display_type(map_type, &env, &table, &empty_path_table()),
        "[String = I32]"
    );
}

#[test]
fn display_renders_nested_map_type() {
    let mut env = TypeEnvironment::new();
    let table = StringTable::new();
    let string = env.builtins().string;
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let inner_map = env.intern_map(string, int);
    let outer_map = env.intern_map(string, inner_map);

    assert_eq!(
        display_type(outer_map, &env, &table, &empty_path_table()),
        "[String = [String = I32]]"
    );
}

#[test]
fn generated_forks_share_inherited_types_and_keep_local_interning_independent() {
    let mut requester = TypeEnvironment::new();
    let inherited_collection =
        requester.intern_collection(builtin_type_ids::fixed_scalar(FixedScalar::I32), None);

    let preparation = requester.fork_for_generated();
    let mut first = preparation.clone();
    let mut second = preparation;

    assert_eq!(
        first.intern_collection(builtin_type_ids::fixed_scalar(FixedScalar::I32), None),
        inherited_collection
    );
    assert_eq!(
        second.intern_collection(builtin_type_ids::fixed_scalar(FixedScalar::I32), None),
        inherited_collection
    );

    let first_local = first.intern_option(first.builtins().bool);
    let second_local = second.intern_option(second.builtins().string);

    assert_eq!(first_local, second_local);
    assert_eq!(
        first.option_inner_type(first_local),
        Some(first.builtins().bool)
    );
    assert_eq!(
        second.option_inner_type(second_local),
        Some(second.builtins().string)
    );
}

#[test]
fn generated_forks_reuse_inherited_generic_instances_and_keep_local_misses_independent() {
    let mut requester = TypeEnvironment::new();
    let mut table = StringTable::new();
    let mut path_builder = PathInternerBuilder::new();
    let box_path = test_path(&mut path_builder, &mut table, "Box");
    let box_parameter_ids = single_generic_parameter_list(table.intern("T"));
    let box_registered_parameters = requester
        .register_generic_parameter_list(box_parameter_ids.into_iter(), &Default::default());
    let box_parameter_type_id = requester
        .type_id_for_generic_parameter(
            box_registered_parameters.canonical_by_local[&TypeParameterId(0)],
        )
        .expect("registered generic parameter should have a TypeId");

    let value_name = test_path(&mut path_builder, &mut table, "value");
    let (box_nominal, box_type_id) = requester.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: box_path,
        generic_parameters: Some(box_registered_parameters.list_id),
        fields: Box::new([]),
        variants: Box::new([]),
    });
    requester.update_nominal_members(
        box_type_id,
        vec![FieldDefinition {
            name: value_name,
            type_id: box_parameter_type_id,
            span: None,
        }]
        .into_boxed_slice(),
        Box::new([]),
    );

    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let string = requester.builtins().string;
    let bool = requester.builtins().bool;
    let inherited_instance = requester.intern_generic_instance(box_nominal, Box::new([int]));
    let requester_count = requester.type_count();

    let preparation = requester.fork_for_generated();
    let mut first = preparation.clone();
    let mut second = preparation;

    // Inherited hit: the requester's instance resolves through the snapshot and
    // creates no local duplicate.
    assert_eq!(
        first.intern_generic_instance(box_nominal, Box::new([int])),
        inherited_instance
    );
    assert_eq!(
        second.intern_generic_instance(box_nominal, Box::new([int])),
        inherited_instance
    );
    assert_eq!(
        first.type_count(),
        requester_count,
        "an inherited hit must not duplicate the definition in the fork"
    );
    let inherited_fields = first
        .fields_for(inherited_instance)
        .expect("generated fork should resolve inherited generic instance fields");
    assert_eq!(inherited_fields[0].type_id, int);

    // A miss interns one local definition; neither the base nor the sibling fork
    // inherits it.
    let first_local = first.intern_generic_instance(box_nominal, Box::new([string]));
    assert_ne!(first_local, inherited_instance);
    assert_eq!(
        first.type_count(),
        requester_count + 1,
        "a local miss adds exactly one definition to the fork"
    );
    assert_eq!(
        requester.type_count(),
        requester_count,
        "fork-local interning must not grow the base environment"
    );
    assert!(
        requester.get(first_local).is_none(),
        "the base environment must not contain the fork's local instance"
    );
    let first_local_fields = first
        .fields_for(first_local)
        .expect("fork should substitute fields for its own local instance");
    assert_eq!(first_local_fields[0].type_id, string);

    // Sibling forks share id arithmetic but not identity: the same local slot
    // holds each fork's own instance.
    let second_local = second.intern_generic_instance(box_nominal, Box::new([bool]));
    assert_eq!(
        second_local, first_local,
        "sibling forks allocate the same local slot for their first miss"
    );
    assert!(matches!(
        first.get(first_local),
        Some(TypeDefinition::GenericInstance(def))
            if def.base == box_nominal && def.arguments == Box::new([string])
    ));
    assert!(matches!(
        second.get(second_local),
        Some(TypeDefinition::GenericInstance(def))
            if def.base == box_nominal && def.arguments == Box::new([bool])
    ));
}

#[test]
fn generated_forks_remap_inherited_names_across_sibling_and_nested_layers() {
    let mut requester = TypeEnvironment::new();
    let mut local_table = StringTable::new();
    let source_id = SourceId::from_index(8);
    let source_span = {
        let mut builder = ExtendedSpanBuilder::new();
        SourceSpan::new(
            source_id,
            LocalSpan::exact(20, 5, &mut builder).expect("generated field span should encode"),
        )
    };

    let mut path_builder = PathInternerBuilder::new();
    let point_path = test_path(&mut path_builder, &mut local_table, "Point");
    let value_name = test_path(&mut path_builder, &mut local_table, "value");
    let (point_nominal_id, point_type_id) =
        requester.register_nominal_custom(CustomTypeDefinition {
            id: NominalTypeId(0),
            path: point_path,
            generic_parameters: None,
            fields: vec![FieldDefinition {
                name: value_name,
                type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
                span: Some(source_span),
            }]
            .into_boxed_slice(),
            variants: Box::new([]),
        });
    let point_alias_path = test_path(&mut path_builder, &mut local_table, "PointAlias");
    requester
        .register_nominal_path_alias(point_alias_path, point_type_id)
        .expect("point alias should target the registered nominal");

    let item_name = test_path(&mut path_builder, &mut local_table, "item");
    let state_path = test_path(&mut path_builder, &mut local_table, "State");
    let (state_nominal_id, state_type_id) =
        requester.register_nominal_custom(CustomTypeDefinition {
            id: NominalTypeId(0),
            path: state_path,
            generic_parameters: None,
            fields: Box::new([]),
            variants: vec![CustomVariantDefinition {
                name: local_table.intern("Ready"),
                tag: 0,
                payload: vec![FieldDefinition {
                    name: item_name,
                    type_id: requester.builtins().string,
                    span: Some(source_span),
                }]
                .into_boxed_slice(),
                span: Some(source_span),
            }]
            .into_boxed_slice(),
        });

    let preparation = requester.fork_for_generated();
    let mut sibling = preparation.clone();
    let mut nested = preparation.fork_for_generated();

    let mut merged_table = StringTable::new();
    merged_table.intern("preexisting-name");
    let remap = merged_table.merge_from(&local_table);
    assert!(
        !remap.is_identity(),
        "fixture must exercise a real ID remap"
    );

    let mut remap_cache = TypeEnvironmentRemapCache::default();
    sibling.remap_string_ids_with_cache(&remap, &mut remap_cache);
    nested.remap_string_ids_with_cache(&remap, &mut remap_cache);

    let remapped_point_path = point_path;
    let remapped_point_alias_path = point_alias_path;
    let remapped_state_path = state_path;
    for generated in [&sibling, &nested] {
        assert_eq!(
            generated.nominal_id_for_path(&remapped_point_path),
            Some(point_nominal_id)
        );
        assert_eq!(
            generated.nominal_id_for_path(&remapped_point_alias_path),
            Some(point_nominal_id)
        );
        assert_eq!(
            generated.nominal_id_for_path(&remapped_state_path),
            Some(state_nominal_id)
        );
        assert_eq!(
            display_type(point_type_id, generated, &local_table, path_builder.paths(),),
            "Point"
        );

        let fields = generated
            .fields_for(point_type_id)
            .expect("generated fork should resolve inherited struct fields");
        assert_eq!(
            path_builder
                .paths()
                .component(fields[0].name)
                .map(|name| local_table.resolve(name)),
            Some("value")
        );
        assert_eq!(fields[0].span, Some(source_span));

        let variants = generated
            .variants_for(state_type_id)
            .expect("generated fork should resolve inherited choice variants");
        assert_eq!(merged_table.resolve(variants[0].name), "Ready");
        let fields = &variants[0].payload;
        assert_eq!(
            path_builder
                .paths()
                .component(fields[0].name)
                .map(|name| local_table.resolve(name)),
            Some("item")
        );
        assert_eq!(fields[0].span, Some(source_span));
    }
}
