//! Proves that facade publication carries complete private representations without binding them.

use super::entry_api_stability_tests::{interface_fingerprint_content, normal_interface_for};
use super::package_materialisation_tests::diagnostic_sites;
use super::*;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::compiler_frontend::public_interface::{
    PublicCustomSemantics, PublicDeclarationRecord, PublicDeclarationSemantics,
    PublicSemanticInterface,
};
use crate::compiler_frontend::semantic_identity::{
    CustomTypeMemberRouteSegment, OriginDeclarationId, OriginTypeId,
};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

const ENTRY: &str = "\
@library/api/counters Counter as DirectCounter, make_counter as make_direct
@relay/public/stats RelayedCounter as ImportedCounter, new_counter as make_relayed

direct #ImportedCounter = make_direct()
relayed #DirectCounter = make_relayed()
matched #= if direct is relayed then \"same\" else \"different\"
[:[direct.read()]/[relayed.read()]/[matched]]
";

const FACTORY_ENTRY: &str = "\
@relay/public/stats new_counter

counter #= new_counter()
[:[counter.read()]]
";

const MODEL: &str = "\
@cache/left State as LeftState, make_left
@cache/right State as RightState, make_right
@operations mark

Counter = (
    _first LeftState,
    _again LeftState,
    _second RightState,
)

make_counter #{
    -> Counter
:
    return Counter(make_left(), make_left(), make_right())
}
";

const READ_METHOD: &str = "\
read #{
    this Counter -> String
:
    first = this._first.sample()
    again = this._again.snapshot.detail.amount
    second = this._second.snapshot.detail.amount
    return [:[first]:[again]:[second][mark()]]
}
";

const OPERATIONS: &str = "\
@model Counter

mark #{
    -> String
:
    return \"!\"
}
";

const LEFT_STATE: &str = "\
@cache/detail Detail

State = (snapshot = (detail Detail))

make_left #{
    -> State
:
    return State(snapshot = (detail = Detail()))
}

sample #{
    this State -> String
:
    return [:[this.snapshot.detail.amount]]
}
";

const RIGHT_STATE: &str = "\
@cache/detail Detail

State = (snapshot = (detail Detail))

make_right #{
    -> State
:
    return State(snapshot = (detail = Detail()))
}
";

const DETAIL: &str = "Detail = (amount I32 = 4)\n";

fn fixture<'a>(
    entry: &'a str,
    model: &'a str,
    operations: &'a str,
    detail: &'a str,
) -> [(&'static str, &'a str); 10] {
    [
        ("src/@entry.moth", entry),
        (
            "src/library/@mod.moth",
            "$export @api/counters\n@model Counter, make_counter\n\n$export\nCounter.read\n",
        ),
        (
            "src/library/@package.moth",
            "$export @support/counters\n@model Counter as SupportedCounter, make_counter as build_counter\n\n$export\nSupportedCounter.read\n",
        ),
        ("src/library/model.moth", model),
        ("src/library/operations.moth", operations),
        ("src/library/cache/left.moth", LEFT_STATE),
        ("src/library/cache/right.moth", RIGHT_STATE),
        ("src/library/cache/detail.moth", detail),
        (
            "src/relay/bridge/@mod.moth",
            "$export @forwarded/counts\n@library/support/counters SupportedCounter as ForwardedCounter, build_counter as forward_counter\n",
        ),
        (
            "src/relay/@mod.moth",
            "$export @public/stats\n@bridge/forwarded/counts ForwardedCounter as RelayedCounter, forward_counter as new_counter\n",
        ),
    ]
}

fn representation_interfaces(
    compiled: &ProjectFrontendCompilation,
) -> [&PublicSemanticInterface; 4] {
    let normal = normal_interface_for(compiled, "src/library");
    let support = compiled
        .project
        .successful_artefacts_in_module_id_order()
        .filter_map(|artifact| artifact.support_interface.as_ref())
        .find(|interface| {
            interface.module_origin.logical_module_path()
                == normal.module_origin.logical_module_path()
        })
        .expect("the library also publishes its support interface");
    [
        normal,
        support,
        normal_interface_for(compiled, "src/relay/bridge"),
        normal_interface_for(compiled, "src/relay"),
    ]
}

fn custom(semantics: &PublicDeclarationSemantics) -> &PublicCustomSemantics {
    let PublicDeclarationSemantics::Custom(custom) = semantics else {
        panic!("expected a Custom Type, got {semantics:?}");
    };
    custom
}

fn nominal(identity: &CanonicalTypeIdentity) -> &OriginTypeId {
    let CanonicalTypeIdentity::SourceNominal(origin) = identity else {
        panic!("expected a portable source nominal, got {identity:?}");
    };
    origin
}

fn custom_record<'a>(
    interface: &'a PublicSemanticInterface,
    origin: &OriginTypeId,
) -> &'a PublicDeclarationRecord {
    interface
        .declaration(&OriginDeclarationId::Type(origin.clone()))
        .unwrap_or_else(|| panic!("expected one retained record for {origin:?}"))
}

/// Follows the canonical field edges, not the display names, to the one shared leaf definition.
fn hidden_detail(interface: &PublicSemanticInterface) -> &PublicDeclarationRecord {
    let counter = interface
        .declarations
        .iter()
        .find(|record| record.origin.defining_name() == "Counter")
        .expect("provider's Counter origin survives the re-export names");
    let OriginDeclarationId::Type(counter_origin) = &counter.origin else {
        panic!("Counter must retain its public type origin");
    };
    assert!(counter_origin.private_source().is_none());
    let counter = custom(&counter.semantics);
    let [read] = counter.receiver_methods.as_slice() else {
        panic!("only the explicitly selected method may be published");
    };
    assert_eq!(read.method_origin.defining_name(), "read");
    let [first, again, second] = counter.fields.as_slice() else {
        panic!("Counter must retain all three private fields");
    };
    assert_eq!(
        [
            first.name.as_str(),
            again.name.as_str(),
            second.name.as_str()
        ],
        ["_first", "_again", "_second"]
    );
    assert!(first.private && again.private && second.private);
    assert_eq!(
        first.type_identity, again.type_identity,
        "repeated State uses share an origin"
    );
    assert_ne!(
        first.type_identity, second.type_identity,
        "equal-shaped State declarations are distinct"
    );

    let details =
        [(first, "cache/left.moth"), (second, "cache/right.moth")].map(|(field, path)| {
            let state = nominal(&field.type_identity);
            assert_private_origin(state, "State", path);
            assert_eq!(state.module_origin(), counter_origin.module_origin());
            let state_shape = custom(&custom_record(interface, state).semantics);
            assert!(
                state_shape.receiver_methods.is_empty(),
                "State.sample is implementation-only"
            );
            let [snapshot] = state_shape.fields.as_slice() else {
                panic!("State must retain its anonymous snapshot");
            };
            assert_eq!(snapshot.name, "snapshot");
            let snapshot_origin = nominal(&snapshot.type_identity);
            assert_eq!(
                *snapshot_origin,
                state.with_member(CustomTypeMemberRouteSegment::CommonField("snapshot".into())),
                "the inline child is owned by its original State, not by Counter or the importer",
            );
            let snapshot = custom(&custom_record(interface, snapshot_origin).semantics);
            let [detail] = snapshot.fields.as_slice() else {
                panic!("snapshot must retain its private representation dependency");
            };
            assert_eq!(detail.name, "detail");
            nominal(&detail.type_identity)
        });

    assert_eq!(
        details[0], details[1],
        "both State shapes share the original Detail"
    );
    assert_private_origin(details[0], "Detail", "cache/detail.moth");
    assert_eq!(details[0].module_origin(), counter_origin.module_origin());
    // Counter, its factory, two States, their two inline children and one shared Detail.
    assert_eq!(
        interface.declarations.len(),
        7,
        "one record per reachable declaration, with no private callables"
    );
    custom_record(interface, details[0])
}

fn assert_private_origin(origin: &OriginTypeId, name: &str, path: &str) {
    assert_eq!(origin.defining_name(), name);
    assert_eq!(
        origin
            .private_source()
            .expect("private named origin retains its owned source")
            .relative_source_path(),
        path
    );
}

fn assert_detail(record: &PublicDeclarationRecord, width: FixedScalar, amount: i64) {
    let [field] = custom(&record.semantics).fields.as_slice() else {
        panic!("Detail must retain exactly its amount field");
    };
    assert_eq!(field.name, "amount");
    assert_eq!(
        field.type_identity,
        CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(width))
    );
    let value = FixedScalarValue::signed(width, amount).expect("the fixture uses a fitting value");
    assert_eq!(
        field.folded_default,
        Some(PublicFoldedValue::FixedScalar(value))
    );
}

#[test]
fn private_representation_keeps_original_nominals_across_paired_facades_and_reexports() {
    let model = format!("{MODEL}\n{READ_METHOD}");
    let mut files = fixture(ENTRY, &model, OPERATIONS, DETAIL);
    let baseline = compile_fixture(&files);
    files.reverse();
    let other_checkout = compile_fixture(&files);
    assert_eq!(entry_folded_output(&baseline), "4:4:4!/4:4:4!/same");
    assert_eq!(entry_folded_output(&other_checkout), "4:4:4!/4:4:4!/same");

    let interfaces = representation_interfaces(&baseline);
    let [normal, support, bridge, relay] = interfaces;
    assert_detail(hidden_detail(normal), FixedScalar::I32, 4);
    for interface in [support, bridge, relay] {
        assert_eq!(
            interface.declarations, normal.declarations,
            "the complete original closure must survive in {:?}",
            interface.module_origin
        );
    }
    let expected_bindings = [
        ("api/counters", "Counter", "make_counter"),
        ("support/counters", "SupportedCounter", "build_counter"),
        ("forwarded/counts", "ForwardedCounter", "forward_counter"),
        ("public/stats", "RelayedCounter", "new_counter"),
    ];
    for ((interface, other_checkout), (route, type_name, factory_name)) in interfaces
        .into_iter()
        .zip(representation_interfaces(&other_checkout))
        .zip(expected_bindings)
    {
        assert_eq!(
            interface_fingerprint_content(interface),
            interface_fingerprint_content(other_checkout),
            "{route} must not depend on the checkout or file creation order"
        );
        assert_eq!(
            interface.export_bindings.len(),
            2,
            "nothing in the representation may become a binding"
        );
        assert!(interface.binding_exports.is_empty());
        for (leaf, origin_name) in [(type_name, "Counter"), (factory_name, "make_counter")] {
            let binding = interface
                .export_bindings
                .iter()
                .find(|binding| binding.public_name() == leaf)
                .expect("the authored alias is the exported leaf");
            let original = normal
                .declarations
                .iter()
                .find(|record| record.origin.defining_name() == origin_name)
                .expect("the donor owns this declaration");
            assert_eq!(binding.origin(), &original.origin);
            assert_eq!(binding.route().as_str(), route);
        }
    }

    // Do not let a mixed import fill gaps in the other route's closure.
    for entry in [
        FACTORY_ENTRY,
        "@library/api/counters make_counter\ncounter #= make_counter()\n[:[counter.read()]]\n",
    ] {
        let factory_only = compile_fixture(&fixture(entry, &model, OPERATIONS, DETAIL));
        assert_eq!(entry_folded_output(&factory_only), "4:4:4!");
    }
}

#[test]
fn private_representation_edits_change_fingerprint_content_but_bodies_and_moves_do_not() {
    // This frontend has no cross-build artefact cache. Compare the actual canonical fingerprint
    // contents and recompile the unchanged consumer against each edited source graph.
    let model = format!("{MODEL}\n{READ_METHOD}");
    let baseline = compile_fixture(&fixture(ENTRY, &model, OPERATIONS, DETAIL));
    let baseline = representation_interfaces(&baseline);

    let moved_method = format!("{OPERATIONS}\n{READ_METHOD}");
    let changed_body = OPERATIONS.replace("\"!\"", "\"?\"");
    for (model, operations, output) in [
        (MODEL, moved_method.as_str(), "4:4:4!/4:4:4!/same"),
        (model.as_str(), changed_body.as_str(), "4:4:4?/4:4:4?/same"),
    ] {
        let edited = compile_fixture(&fixture(ENTRY, model, operations, DETAIL));
        assert_eq!(entry_folded_output(&edited), output);
        for (original, edited) in baseline.into_iter().zip(representation_interfaces(&edited)) {
            assert_eq!(
                interface_fingerprint_content(original),
                interface_fingerprint_content(edited)
            );
        }
    }

    for (detail, width, amount, output) in [
        (
            "Detail = (amount I64 = 4)\n",
            FixedScalar::I64,
            4,
            "4:4:4!/4:4:4!/same",
        ),
        (
            "Detail = (amount I32 = 6)\n",
            FixedScalar::I32,
            6,
            "6:6:6!/6:6:6!/same",
        ),
    ] {
        let edited = compile_fixture(&fixture(ENTRY, &model, OPERATIONS, detail));
        assert_eq!(entry_folded_output(&edited), output);
        for (original, edited) in baseline.into_iter().zip(representation_interfaces(&edited)) {
            let leaf = hidden_detail(edited);
            assert_detail(leaf, width, amount);
            assert_eq!(original.export_bindings, edited.export_bindings);
            assert_eq!(original.declarations.len(), edited.declarations.len());
            for (before, after) in original.declarations.iter().zip(&edited.declarations) {
                assert_eq!(
                    before.origin, after.origin,
                    "a representation edit must not mint a new origin"
                );
                if after.origin == leaf.origin {
                    assert_ne!(before, after, "the hidden leaf record must carry the edit");
                } else {
                    assert_eq!(before, after, "only the hidden leaf's contract changed");
                }
            }
            assert_ne!(
                interface_fingerprint_content(original),
                interface_fingerprint_content(edited)
            );
        }
    }
}

#[test]
fn private_representation_closes_detached_inline_children_and_typed_slots() {
    let compiled = compile_fixture(&[
        ("src/@entry.moth", "@relay mirror\n[:[mirror.visible]]\n"),
        (
            "src/relay/@mod.moth",
            "@provider packet\n$export\nmirror #= packet\n",
        ),
        (
            "src/relay/provider/@mod.moth",
            "\
State = (count I32)
render #String = [loop from rows [State] |row|:x]
LOCAL = { count I32 }
Entry = LOCAL
Unused of Entry = (row Entry)
Item = {}
Owner of Item = (child = (value Item), _other Unused of State)
original #Owner of I32 = Owner(child = (value = 17), _other = Unused(State(2)))

$export
packet #= (visible = 1, _saved = original.child, _wrapper = render)
",
        ),
    ]);
    assert_eq!(entry_folded_output(&compiled), "1");
    let provider = normal_interface_for(&compiled, "src/relay");
    assert!(
        !provider
            .declarations
            .iter()
            .any(|row| row.origin.defining_name() == "Unused")
    );
    let stored = |name: &str| {
        provider
            .declarations
            .iter()
            .find_map(|record| {
                let OriginDeclarationId::Type(origin) = &record.origin else {
                    return None;
                };
                (origin.defining_name() == name).then_some(origin)
            })
            .unwrap()
    };
    let child = stored("Owner");
    assert_eq!(
        child.member_route(),
        &[CustomTypeMemberRouteSegment::CommonField("child".into())]
    );
    assert_eq!(
        custom(&custom_record(provider, child).semantics).fields[0].name,
        "value"
    );
    assert!(stored("State").private_source().is_some());
    assert_eq!(provider.export_bindings.len(), 1);
}

#[test]
fn private_representation_reexport_preserves_the_folded_leaf() {
    let compiled = compile_fixture(&[
        (
            "src/@entry.moth",
            "@depot manifest\n[:[manifest.available]]\n",
        ),
        ("src/depot/@mod.moth", "$export\n@warehouse manifest\n"),
        (
            "src/depot/warehouse/@mod.moth",
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/cases/private_representation_const_only/input/depot/warehouse/@mod.moth"
            )),
        ),
    ]);
    let relay = normal_interface_for(&compiled, "src/depot");
    let PublicDeclarationSemantics::Constant(manifest) = &relay
        .declaration(relay.export_bindings[0].origin())
        .unwrap()
        .semantics
    else {
        panic!("the relay must publish the original constant");
    };
    let mut leaf = &manifest.folded_value;
    for name in ["_review", "record", "units"] {
        let PublicFoldedValue::Record(fields) = leaf else {
            panic!("missing stored record for {name}: {leaf:?}");
        };
        let field = fields.iter().find(|field| field.name == name).unwrap();
        if name == "record" {
            let state = nominal(&field.type_identity);
            assert!(state.private_source().is_some());
            assert_eq!(
                custom(&custom_record(relay, state).semantics).fields[0].name,
                "units"
            );
        }
        leaf = &field.value;
    }
    assert_eq!(
        *leaf,
        PublicFoldedValue::FixedScalar(FixedScalarValue::signed(FixedScalar::I32, 13).unwrap())
    );
}

#[test]
fn private_representation_closes_reached_children_of_a_selected_facade() {
    let project = write_project_fixture(&[
        (
            "src/@mod.moth",
            "\
@child/api Record
@other OtherState

$export
Wrapper = (_record Record, _other OtherState)
",
        ),
        (
            "src/child/@mod.moth",
            "$export @api\n@model Snapshot as Record, State as PublicState\n",
        ),
        (
            "src/child/model.moth",
            "\
Detail = (amount I32 = 4)
Unused = (amount I32 = 0)
State = (_detail Detail)
Snapshot = (
    state State,
    _mirror State,
    _nested = (state State),
)
",
        ),
        (
            "src/other/@mod.moth",
            "$export\n@model State as OtherState\n",
        ),
        ("src/other/model.moth", "State = (amount I64 = 9)\n"),
    ]);

    for selected in [false, true] {
        let compiled = successful_compilation_value(
            super::receiver_facade_visibility_tests::direct_or_directory(
                project.path(),
                selected.then_some("src/@mod.moth"),
            ),
        );
        let interface = normal_interface_for(&compiled, if selected { "" } else { "src" });
        let [binding] = interface.export_bindings.as_slice() else {
            panic!("storage must not add public names");
        };
        assert_eq!(binding.public_name(), "Wrapper");
        let wrapper = custom(&interface.declaration(binding.origin()).unwrap().semantics);

        let [record_field, other_field] = wrapper.fields.as_slice() else {
            panic!("Wrapper must preserve both private children");
        };
        assert!(record_field.private && other_field.private);
        let record = nominal(&record_field.type_identity);
        assert_eq!(record.defining_name(), "Snapshot");
        assert!(record.private_source().is_none());
        let record_shape = custom(&custom_record(interface, record).semantics);
        let [state_field, mirror, nested] = record_shape.fields.as_slice() else {
            panic!("Snapshot must preserve the public and private paths to State");
        };
        assert!(!state_field.private && mirror.private && nested.private);
        let state = nominal(&state_field.type_identity);
        assert_eq!(state, nominal(&mirror.type_identity));
        let nested_origin = nominal(&nested.type_identity);
        assert_eq!(
            *nested_origin,
            record.with_member(CustomTypeMemberRouteSegment::CommonField("_nested".into()))
        );
        let nested_shape = custom(&custom_record(interface, nested_origin).semantics);
        assert_eq!(state, nominal(&nested_shape.fields[0].type_identity));

        let other = nominal(&other_field.type_identity);
        for origin in [state, other] {
            assert_eq!(origin.defining_name(), "State");
            assert!(origin.private_source().is_none());
        }
        assert_eq!(state.module_origin(), record.module_origin());
        assert!(
            state
                .module_origin()
                .logical_module_path()
                .ends_with("child"),
            "{:?}",
            state.module_origin()
        );
        assert!(
            other
                .module_origin()
                .logical_module_path()
                .ends_with("other"),
            "{:?}",
            other.module_origin()
        );
        assert_ne!(state, other, "same-named child types have distinct owners");

        let state_shape = custom(&custom_record(interface, state).semantics);
        let detail = nominal(&state_shape.fields[0].type_identity);
        assert_private_origin(detail, "Detail", "model.moth");
        assert_eq!(detail.module_origin(), state.module_origin());
        assert_detail(custom_record(interface, detail), FixedScalar::I32, 4);
        assert_detail(custom_record(interface, other), FixedScalar::I64, 9);
        assert!(
            !interface
                .declarations
                .iter()
                .any(|record| record.origin.defining_name() == "Unused")
        );

        if !selected {
            // The directory path gets the records from provider interfaces. Aliases must
            // preserve the same originals used by the parent's storage fields.
            for (module, name, origin) in [
                ("src/child", "Record", record),
                ("src/child", "PublicState", state),
                ("src/other", "OtherState", other),
            ] {
                let provider = normal_interface_for(&compiled, module);
                let exported = provider
                    .export_bindings
                    .iter()
                    .find(|binding| binding.public_name() == name)
                    .unwrap();
                assert_eq!(
                    exported.origin(),
                    &OriginDeclarationId::Type(origin.clone())
                );
            }
        }
    }
}

#[test]
fn private_representation_detached_child_keeps_its_sibling_only_trait_bound() {
    let compiled = compile_fixture(&[
        (
            "src/@mod.moth",
            "@model original\n$export\npacket #= (_saved = original.child)\n",
        ),
        ("src/@package.moth", "$export\n@model Owner, COUNTED\n"),
        (
            "src/model.moth",
            "\
COUNTED = { count I32 }
Item = COUNTED
Data = (count I32)
Owner of Item = (child = (value Item))
original #Owner of Data = Owner(child = (value = Data(3)))
",
        ),
    ]);
    let normal = normal_interface_for(&compiled, "src");
    let [binding] = normal.export_bindings.as_slice() else {
        panic!("only the constant should have a binding");
    };
    assert_eq!(binding.public_name(), "packet");
    assert!(normal.declarations.iter().any(|row| {
        matches!(&row.origin, OriginDeclarationId::Trait(id) if id.defining_name() == "COUNTED")
    }));
    let mut owners = normal
        .declarations
        .iter()
        .filter_map(|row| match &row.origin {
            OriginDeclarationId::Type(origin) if origin.defining_name() == "Owner" => Some(origin),
            _ => None,
        });
    assert_eq!(
        owners.next().unwrap().member_route(),
        &[CustomTypeMemberRouteSegment::CommonField("child".into())]
    );
    assert!(owners.next().is_none(), "the parent is not stored");
}

#[test]
fn private_representation_uses_the_paired_facades_published_record() {
    let compiled = compile_fixture(&[
        (
            "src/@mod.moth",
            "@model State\n\n$export\nWrapper = (_state State)\n",
        ),
        (
            "src/@package.moth",
            "$export\n@model State as SupportedState\n\n$export\nSupportedState.read\n",
        ),
        (
            "src/model.moth",
            "\
State = (amount I32)

read #{
    this State -> I32
:
    return this.amount
}
",
        ),
    ]);

    let normal = normal_interface_for(&compiled, "src");
    let support = compiled
        .project
        .successful_artefacts_in_module_id_order()
        .find_map(|artifact| artifact.support_interface.as_ref())
        .expect("the paired module publishes a support facade");
    let [binding] = normal.export_bindings.as_slice() else {
        panic!("the normal facade must not bind State");
    };
    assert_eq!(binding.public_name(), "Wrapper");
    let wrapper = custom(&normal.declaration(binding.origin()).unwrap().semantics);
    let state = nominal(&wrapper.fields[0].type_identity);
    assert_eq!(
        support.export_bindings[0].origin(),
        &OriginDeclarationId::Type(state.clone())
    );
    let record = custom_record(normal, state);
    assert_eq!(record, custom_record(support, state));
    let [method] = custom(&record.semantics).receiver_methods.as_slice() else {
        panic!("storage must keep the sibling's selected method");
    };
    assert_eq!(method.method_origin.defining_name(), "read");
}

#[test]
fn private_representation_records_never_supply_an_import_binding() {
    let model = format!("{MODEL}\n{READ_METHOD}");
    for route in ["@library/api/counters", "@relay/public/stats"] {
        let entry = format!("{route} State\n");
        let result = compile_fixture_result(&fixture(&entry, &model, OPERATIONS, DETAIL), false);
        let (primary, _) = diagnostic_sites(&result, "MOTH-IMPORT-0011");
        assert!(primary.0.ends_with("@entry.moth"), "{primary:?}");
        assert_eq!((primary.1, primary.2), (0, route.len() as u32 + 1));
    }
}
