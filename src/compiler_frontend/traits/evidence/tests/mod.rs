//! Tests for selection and conversion conflicts on applied receivers and symbolic implication.

use super::environment::SelectedMember;
use super::requirement_matching::{MemberSelection, builtin_member, implies, select_members};
use crate::compiler_frontend::ast::generic_bounds::BoundLookup;
use crate::compiler_frontend::ast::statements::functions::{
    CallbackContract, FunctionParameter, FunctionSignature,
};
use crate::compiler_frontend::ast::{ReceiverMethodCatalog, ReceiverMethodEntry};
use crate::compiler_frontend::builtins::casts::conventions::Conversions;
use crate::compiler_frontend::builtins::casts::targets::{
    BuiltinCastFallibility, BuiltinCastTarget,
};
use crate::compiler_frontend::builtins::casts::traits::CoreCastTrait;
use crate::compiler_frontend::builtins::{ByteOrder, CollectionBuiltinOp};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data::{
    ConversionConflictCode, ConversionConflictView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::render::{
    DiagnosticRenderContext, compact_label_message_text,
};
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, InvalidTraitConformanceReason};
use crate::compiler_frontend::datatypes::definitions::{CustomTypeDefinition, FieldDefinition};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::generic_parameters::TypeParameterId;
use crate::compiler_frontend::datatypes::ids::{
    FunctionTypeKey, NominalTypeId, TypeId, builtin_type_ids,
};
use crate::compiler_frontend::datatypes::{
    CallableEvaluation, FunctionReturnContract, ReceiverKey,
};
use crate::compiler_frontend::execution_constraints::ExecutionConstraint;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tests::parse_support::{
    LayoutSite, parse_single_file_ast_build_result, source_end_span,
};
use crate::compiler_frontend::traits::definitions::{
    ResolvedTraitDefinition, ResolvedTraitRequirement, TraitMethodRequirement,
    TraitReceiverRequirement, TraitRequirementKind, TraitVisibility,
};
use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::traits::ids::{TraitId, TraitRequirementId};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use std::sync::Arc;

fn parameter(id: PathId, type_id: TypeId) -> FunctionParameter {
    FunctionParameter {
        id,
        type_id,
        value_mode: ValueMode::ImmutableOwned,
        default: None,
        binding_span: None,
        callback: None,
    }
}

fn limit(
    id: u32,
    name: StringId,
    path: PathId,
    this_type: TypeId,
    member_name: StringId,
    signature: FunctionSignature,
) -> ResolvedTraitDefinition {
    ResolvedTraitDefinition {
        id: TraitId(id),
        name,
        canonical_path: path,
        source_file: path,
        this_type,
        requirements: vec![ResolvedTraitRequirement {
            id: TraitRequirementId(id),
            name: member_name,
            span: None,
            kind: TraitRequirementKind::Method(TraitMethodRequirement {
                receiver: TraitReceiverRequirement::Immutable { this_type },
                parameters: signature.parameters,
                return_contract: signature.return_contract,
                constraints: Default::default(),
                constraint_sites: Default::default(),
            }),
        }],
        declaration_span: None,
        visibility: TraitVisibility::Source { exported: false },
    }
}

fn method_requirement(definition: &mut ResolvedTraitDefinition) -> &mut TraitMethodRequirement {
    let TraitRequirementKind::Method(method) = &mut definition.requirements[0].kind else {
        panic!("fixture begins with a method requirement");
    };
    method
}

#[test]
fn byte_encoding_builtin_evidence_matches_exact_slots_and_receiver_shapes() {
    let mut types = TypeEnvironment::new();
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let error_path = paths
        .try_intern_portable_path("Error", &mut strings)
        .unwrap();
    let trait_path = paths
        .try_intern_portable_path("HEADER_IO", &mut strings)
        .unwrap();
    let argument_path = paths
        .try_intern_portable_path("argument", &mut strings)
        .unwrap();

    let (_, error) = types.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: error_path,
        generic_parameters: None,
        fields: Box::new([]),
        variants: Box::new([]),
    });
    types
        .register_canonical_identity(
            CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Error),
            error,
        )
        .unwrap();

    let byte = builtin_type_ids::fixed_scalar(FixedScalar::Byte);
    let unsigned_octet = builtin_type_ids::fixed_scalar(FixedScalar::U8);
    let count = builtin_type_ids::fixed_scalar(FixedScalar::U16);
    let index = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let growable = types.intern_collection(byte, None);
    let fixed = types.intern_collection(byte, Some(4));
    let octets_as_integers = types.intern_collection(unsigned_octet, None);
    let this_type = types.register_synthetic_generic_parameter(strings.intern("This"));
    let trait_name = strings.intern("HEADER_IO");
    let get_name = strings.intern("get_be");
    let push_name = strings.intern("push_le");

    let mut reader = limit(
        0,
        trait_name,
        trait_path,
        this_type,
        get_name,
        FunctionSignature {
            parameters: vec![parameter(argument_path, index)],
            return_contract: FunctionReturnContract::from_slots([count], Some(error)),
        },
    );
    let match_builtin = |receiver, definition: &ResolvedTraitDefinition| {
        builtin_member(receiver, &definition.requirements[0], &types, &strings)
    };
    for receiver in [growable, fixed] {
        assert_eq!(
            match_builtin(receiver, &reader),
            Some(Ok(SelectedMember::Collection(
                CollectionBuiltinOp::ByteGet(ByteOrder::Big,)
            ))),
        );
    }
    assert_eq!(match_builtin(octets_as_integers, &reader), None);

    // An eligible scalar in the offset slot does not change the fixed I32 requirement.
    method_requirement(&mut reader).parameters[0].type_id = count;
    assert_eq!(
        match_builtin(growable, &reader),
        Some(Err(InvalidTraitConformanceReason::ParameterTypeMismatch {
            requirement_name: get_name,
            parameter_index: 1,
            expected_type: count,
            found_type: index,
        })),
    );
    let method = method_requirement(&mut reader);
    method.parameters[0].type_id = index;
    method.return_contract = FunctionReturnContract::from_slots([count, error], None);
    assert_eq!(
        match_builtin(growable, &reader),
        Some(Err(InvalidTraitConformanceReason::ReturnChannelMismatch {
            requirement_name: get_name,
            return_index: 2,
        })),
    );
    method_requirement(&mut reader).return_contract =
        FunctionReturnContract::from_slots([byte], Some(error));
    assert_eq!(match_builtin(growable, &reader), None);

    let mut writer = limit(
        1,
        trait_name,
        trait_path,
        this_type,
        push_name,
        FunctionSignature {
            parameters: vec![parameter(argument_path, count)],
            return_contract: FunctionReturnContract::from_slots([], None),
        },
    );
    assert_eq!(
        match_builtin(growable, &writer),
        Some(Err(
            InvalidTraitConformanceReason::ReceiverMutabilityMismatch {
                requirement_name: push_name,
            }
        )),
    );
    method_requirement(&mut writer).receiver = TraitReceiverRequirement::Mutable { this_type };
    assert_eq!(
        match_builtin(growable, &writer),
        Some(Ok(SelectedMember::Collection(
            CollectionBuiltinOp::BytePushGrowable(ByteOrder::Little),
        ))),
    );
    assert_eq!(
        match_builtin(fixed, &writer),
        Some(Err(InvalidTraitConformanceReason::ReturnCountMismatch {
            requirement_name: push_name,
            expected: 0,
            found: 1,
        })),
    );
    method_requirement(&mut writer).return_contract =
        FunctionReturnContract::from_slots([], Some(error));
    assert_eq!(
        match_builtin(fixed, &writer),
        Some(Ok(SelectedMember::Collection(
            CollectionBuiltinOp::BytePushFixed(ByteOrder::Little),
        ))),
    );
}

#[test]
fn selection_substitutes_nested_types_and_the_whole_receiver() {
    let mut types = TypeEnvironment::new();
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let nominal_path = paths
        .try_intern_portable_path("Queue", &mut strings)
        .unwrap();
    let method_path = paths
        .try_intern_portable_path("take", &mut strings)
        .unwrap();
    let trait_path = paths
        .try_intern_portable_path("BOOL_QUEUE", &mut strings)
        .unwrap();
    let item_name = strings.intern("Item");
    let parameter_list = types.register_generic_parameter_list(
        [(TypeParameterId(0), item_name)].into_iter(),
        &Default::default(),
    );
    let (base, base_type) = types.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: nominal_path,
        generic_parameters: Some(parameter_list.list_id),
        fields: Box::new([]),
        variants: Box::new([]),
    });
    // The method's parameter has its own identity, not the nominal declaration's Item slot.
    let method_item = types.register_synthetic_generic_parameter(item_name);
    let declared_receiver = types.intern_generic_instance(base, Box::new([method_item]));
    let bool_type = types.builtins().bool;
    let char_type = types.builtins().char;
    let checked_receiver = types.intern_generic_instance(base, Box::new([bool_type]));
    let wrong_receiver = types.intern_generic_instance(base, Box::new([char_type]));
    let bools = types.intern_collection(bool_type, None);
    let method_items = types.intern_collection(method_item, None);
    let this_type = types.register_synthetic_generic_parameter(strings.intern("This"));
    let member_name = strings.intern("take");
    let requirement = limit(
        0,
        strings.intern("BOOL_QUEUE"),
        trait_path,
        this_type,
        member_name,
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::from_slots([bools, this_type], None),
        },
    );
    let entry = ReceiverMethodEntry {
        function_path: method_path,
        receiver: ReceiverKey::Custom(nominal_path),
        source_file: nominal_path,
        declaration_span: None,
        receiver_mutable: false,
        evaluation: CallableEvaluation::Runtime,
        imported_origin: None,
        value_carried: true,
        signature: FunctionSignature {
            parameters: vec![parameter(nominal_path, declared_receiver)],
            return_contract: FunctionReturnContract::from_slots(
                [method_items, declared_receiver],
                None,
            ),
        },
    };
    let traits = TraitEnvironment::new();
    let select = |types: &TypeEnvironment, receiver, methods| {
        select_members(
            receiver,
            &requirement,
            &traits,
            (methods, None),
            (types, &paths, &strings),
            None,
            |_| Ok(true),
        )
    };

    let mut catalog = ReceiverMethodCatalog::default();
    catalog.insert_unique(member_name, entry.clone());
    let MemberSelection::Matched(selected) = select(&types, checked_receiver, &catalog).unwrap()
    else {
        panic!("expected applied method")
    };
    assert_eq!(
        selected.requirements[0].member,
        SelectedMember::Source(method_path)
    );
    assert!(select(&types, wrong_receiver, &catalog).is_err());
    assert!(select(&types, declared_receiver, &catalog).is_err());

    let mut const_catalog = ReceiverMethodCatalog::default();
    const_catalog.insert_unique(
        member_name,
        ReceiverMethodEntry {
            evaluation: CallableEvaluation::Const,
            ..entry.clone()
        },
    );
    assert!(select(&types, checked_receiver, &const_catalog).is_err());

    let mut captured_catalog = ReceiverMethodCatalog::default();
    captured_catalog.insert_unique(
        member_name,
        ReceiverMethodEntry {
            value_carried: false,
            ..entry
        },
    );
    assert!(matches!(
        select(&types, checked_receiver, &captured_catalog).unwrap(),
        MemberSelection::Missing(member) if member.name == member_name
    ));

    let mut field_limit = requirement.clone();
    field_limit.requirements[0].kind = TraitRequirementKind::Field(bool_type);
    let select_field = |types: &TypeEnvironment, methods| {
        select_members(
            checked_receiver,
            &field_limit,
            &traits,
            (methods, None),
            (types, &paths, &strings),
            None,
            |_| Ok(true),
        )
    };
    assert!(matches!(
        select_field(&types, &captured_catalog).unwrap(),
        MemberSelection::Missing(member) if member.name == member_name
    ));

    // Source declarations reject the collision. At the matcher boundary, even a catalogue
    // containing both kinds must not let opposite-kind evidence shadow the required kind.
    types.update_nominal_members(
        base_type,
        Box::new([FieldDefinition {
            name: method_path,
            type_id: bool_type,
            span: None,
        }]),
        Box::new([]),
    );
    let MemberSelection::Matched(selected) = select_field(&types, &catalog).unwrap() else {
        panic!("expected common field")
    };
    assert_eq!(selected.requirements[0].member, SelectedMember::CommonField);

    let MemberSelection::Matched(selected) = select(&types, checked_receiver, &catalog).unwrap()
    else {
        panic!("expected applied method when a field has the same name")
    };
    assert_eq!(
        selected.requirements[0].member,
        SelectedMember::Source(method_path)
    );
}

#[test]
fn applied_conversion_selection_reports_both_conflicting_methods() {
    let source = r#"
 Item = {}
 Flag = {}
 Box of Item, Flag = (value Item, enabled Flag)
 
 to_string {
     this Box of Item, Flag -> Item
 :
     return this.value
 }
 
 try_to_string {
     this Box of Item, Flag -> String, Error!
 :
     return "fallback"
 }
"#;
    let (mut build, paths, strings) =
        parse_single_file_ast_build_result(source).expect("the open declaration has no conflict");
    let declarations = build
        .materialisation_context
        .as_ref()
        .expect("the AST retains the completed method catalogue")
        .context();
    let box_name = strings.existing("Box").expect("the source declares Box");
    let box_type = declarations
        .nominal_type_ids_by_path
        .iter()
        .find_map(|(&path, &type_id)| (paths.component(path) == Some(box_name)).then_some(type_id))
        .expect("the declarations retain the Box type");

    // Source applications are checked before reaching cast or bound selection. Intern the
    // application after parsing to exercise all three lookup modes on the same conflicting pair.
    let types = &mut build.ast.type_environment;
    let nominal = types.custom_type_for(box_type).expect("Box is nominal").id;
    let builtins = types.builtins();
    let receiver =
        types.intern_generic_instance(nominal, Box::new([builtins.string, builtins.bool]));
    let conversions = Conversions {
        types,
        traits: &declarations.trait_environment,
        strings: &strings,
        lookup: BoundLookup::declarations(
            &declarations.trait_evidence_environment,
            &declarations.receiver_methods,
            &paths,
            &declarations.generic_function_templates_by_path,
            None,
        ),
    };
    let site = source_end_span(source);
    let diagnostic_paths = paths.shared_table();
    let expected_labels = [
        (
            CoreCastTrait::CastableToString,
            LayoutSite::first("to_string").span_in(source),
        ),
        (
            CoreCastTrait::TryCastableToString,
            LayoutSite::first("try_to_string").span_in(source),
        ),
    ];

    for requested in [
        None,
        Some(BuiltinCastFallibility::Infallible),
        Some(BuiltinCastFallibility::Fallible),
    ] {
        let Err(diagnostic) =
            conversions.select(receiver, BuiltinCastTarget::String, requested, Some(site))
        else {
            panic!("{requested:?} lookup must reject the applied conflict");
        };
        let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), Some(types));
        let diagnostic = compact.first().expect("the lookup emits one diagnostic");
        let conflict = diagnostic
            .family_view::<ConversionConflictView>()
            .unwrap_or_else(|| panic!("{requested:?} lookup must report a conversion conflict"));
        assert_eq!(
            conflict.reason,
            ConversionConflictCode::Application,
            "{requested:?} lookup"
        );
        assert_eq!(conflict.target, BuiltinCastTarget::String);
        assert_eq!(
            diagnostic
                .types()
                .display(conflict.source, &strings, &diagnostic_paths),
            "Box of String, Bool"
        );
        assert!(matches!(diagnostic.primary_site(), SiteRef::Local(span) if span == site));
        let primary_label = diagnostic
            .primary_label_message()
            .expect("the conflicting application shows its generic bindings");
        let render_context =
            DiagnosticRenderContext::new(&strings).with_path_table(&diagnostic_paths);
        assert_eq!(
            compact_label_message_text(primary_label, diagnostic.types(), render_context)
                .as_deref(),
            Some("generic substitution: Item = String, Flag = Bool")
        );
        assert_eq!(diagnostic.durable_labels().count(), expected_labels.len());
        for (expected_method, expected_site) in expected_labels {
            assert!(
                diagnostic.durable_labels().any(|label| {
                    matches!(label.site, SiteRef::Local(span) if span == expected_site)
                        && matches!(
                            label.message,
                            DurableLabelMessage::ConversionMethod {
                                method,
                                receiver_type: Some(receiver_type),
                            } if method == expected_method && receiver_type == conflict.source
                        )
                }),
                "{requested:?} lookup must label {expected_method:?} at its declaration"
            );
        }
    }
}

#[test]
fn forwarding_checks_callback_variance_against_one_symbolic_receiver() {
    use ExecutionConstraint::{NotFail, NotUseFastMath};

    let mut types = TypeEnvironment::new();
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let supplied_name = strings.intern("SUPPLIED");
    let demanded_name = strings.intern("DEMANDED");
    let supplied_path = paths
        .try_intern_portable_path("SUPPLIED", &mut strings)
        .unwrap();
    let demanded_path = paths
        .try_intern_portable_path("DEMANDED", &mut strings)
        .unwrap();
    let this_name = strings.intern("This");
    let supplied_this = types.register_synthetic_generic_parameter(this_name);
    let demanded_this = types.register_synthetic_generic_parameter(this_name);
    let member_name = strings.intern("run");
    let mut callback = |id, input: FunctionParameter, guarantee: Option<ExecutionConstraint>| {
        let type_id = types.intern_function(FunctionTypeKey {
            parameters: Box::new([input.type_id]),
            return_contract: FunctionReturnContract::Never,
        });
        FunctionParameter {
            callback: Some(Arc::new(CallbackContract {
                signature: FunctionSignature {
                    parameters: vec![input],
                    return_contract: FunctionReturnContract::Never,
                },
                constraints: guarantee.into_iter().collect(),
                constraint_sites: Default::default(),
            })),
            ..parameter(id, type_id)
        }
    };
    let supplied_inner = callback(
        supplied_path,
        parameter(supplied_path, supplied_this),
        Some(NotFail),
    );
    let demanded_inner = callback(demanded_path, parameter(demanded_path, demanded_this), None);
    let supplied_outer = callback(supplied_path, supplied_inner, None);
    let demanded_outer = callback(demanded_path, demanded_inner, Some(NotUseFastMath));
    let mut supplied = limit(
        0,
        supplied_name,
        supplied_path,
        supplied_this,
        member_name,
        FunctionSignature {
            parameters: vec![supplied_outer],
            return_contract: FunctionReturnContract::Never,
        },
    );
    let mut demanded = limit(
        1,
        demanded_name,
        demanded_path,
        demanded_this,
        member_name,
        FunctionSignature {
            parameters: vec![demanded_outer],
            return_contract: FunctionReturnContract::Never,
        },
    );
    method_requirement(&mut supplied).constraints = [NotFail, NotUseFastMath].into_iter().collect();
    method_requirement(&mut demanded).constraints = [NotFail].into_iter().collect();
    supplied.requirements.push(ResolvedTraitRequirement {
        id: TraitRequirementId(2),
        name: strings.intern("ready"),
        span: None,
        kind: TraitRequirementKind::Field(types.builtins().bool),
    });
    assert!(implies(&supplied, &demanded, &types));

    let mut weaker = supplied.clone();
    method_requirement(&mut weaker).constraints = [NotUseFastMath].into_iter().collect();
    assert!(
        !implies(&weaker, &demanded, &types),
        "the method must promise NotFail"
    );

    let mut stronger_input = supplied.clone();
    let outer = method_requirement(&mut stronger_input).parameters[0]
        .callback
        .as_mut()
        .unwrap();
    Arc::make_mut(outer).constraints = [NotFail].into_iter().collect();
    assert!(
        !implies(&stronger_input, &demanded, &types),
        "the caller's outer callback does not promise NotFail"
    );

    let mut weaker_nested_input = supplied.clone();
    let outer = method_requirement(&mut weaker_nested_input).parameters[0]
        .callback
        .as_mut()
        .unwrap();
    let inner = Arc::make_mut(outer).signature.parameters[0]
        .callback
        .as_mut()
        .unwrap();
    Arc::make_mut(inner).constraints = Default::default();
    let outer = method_requirement(&mut demanded).parameters[0]
        .callback
        .as_mut()
        .unwrap();
    let inner = Arc::make_mut(outer).signature.parameters[0]
        .callback
        .as_mut()
        .unwrap();
    Arc::make_mut(inner).constraints = [NotFail].into_iter().collect();
    assert!(
        !implies(&weaker_nested_input, &demanded, &types),
        "nested callbacks reverse variance again"
    );

    method_requirement(&mut supplied).return_contract = FunctionReturnContract::default();
    assert!(
        !implies(&supplied, &demanded, &types),
        "ordinary zero results do not imply Never"
    );
}
