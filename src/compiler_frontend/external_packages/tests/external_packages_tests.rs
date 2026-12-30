//! Host function metadata regression tests.
//!
//! WHAT: exercises host return-slot derivation and registry uniqueness rules.
//! WHY: host metadata feeds both AST lowering and borrow-check call summaries, so small
//! regressions here can break multiple frontend stages at once.

use crate::builder_surface::PackageOrigin;
use crate::builder_surface::core_packages::TEST_BINDING;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::external_packages::{
    CanonicalBindingSymbolIdentity, ExternalAbiType, ExternalAccessKind, ExternalConstEvalOp,
    ExternalConstantDef, ExternalConstantId, ExternalConstantRawValue, ExternalConstantValue,
    ExternalFunctionDef, ExternalFunctionId, ExternalFunctionLowerings, ExternalJsLowering,
    ExternalNumericContract, ExternalPackageRegistry, ExternalParameter, ExternalRegistrationError,
    ExternalReturnAlias, ExternalReturnSlot, ExternalReturnsMut, ExternalReturnsView,
    ExternalSignatureType, ExternalSuspension, ExternalSymbolId, ExternalSymbolPath,
    ExternalTypeDef, ExternalTypeId, IO_INPUT_EXTERNAL_TYPE_ID, TextConstEvalOp,
    external_success_returns,
};
use crate::compiler_frontend::external_packages::{external_never, external_returns};
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

fn ordinary_returns(function: &ExternalFunctionDef) -> ExternalReturnsView<'_> {
    function
        .return_contract
        .ordinary()
        .expect("test external function has an ordinary return contract")
}

fn ordinary_returns_mut(function: &mut ExternalFunctionDef) -> ExternalReturnsMut<'_> {
    function
        .return_contract
        .ordinary_mut()
        .expect("test external function has an ordinary return contract")
}

fn import_path(
    components: &[&str],
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> PathId {
    path_fork
        .try_intern_components(
            &components
                .iter()
                .map(|component| string_table.intern(component))
                .collect::<Vec<_>>(),
        )
        .expect("test path fits")
}

#[test]
fn return_slots_preserve_alias_metadata() {
    let mut host_function = ExternalFunctionDef {
        name: "concat_like".to_owned(),
        parameters: vec![
            ExternalParameter {
                language_type: ExternalSignatureType::Abi(ExternalAbiType::Utf8Str),
                access_kind: ExternalAccessKind::Shared,
            },
            ExternalParameter {
                language_type: ExternalSignatureType::Abi(ExternalAbiType::Utf8Str),
                access_kind: ExternalAccessKind::Shared,
            },
        ],
        return_contract: external_returns(
            vec![ExternalReturnSlot::alias_args(
                ExternalAbiType::Utf8Str,
                vec![1],
            )],
            None,
        ),
        const_eval: None,
        numeric_contract: ExternalNumericContract::Unknown,
        suspension: ExternalSuspension::Unknown,
        lowerings: ExternalFunctionLowerings::default(),
    };

    let success = host_function.hir_return_sources();
    assert_eq!(success.len(), 1);
    assert_eq!(
        success[0].value_type,
        ExternalSignatureType::Abi(ExternalAbiType::Utf8Str)
    );
    assert_eq!(success[0].alias, ExternalReturnAlias::AliasArgs(vec![1]));
    *ordinary_returns_mut(&mut host_function).error = Some(ExternalSignatureType::BuiltinError);
    assert_eq!(
        host_function.hir_return_sources()[0].alias,
        ExternalReturnAlias::AliasArgs(vec![1]),
    );
    ordinary_returns_mut(&mut host_function).success.extend([
        ExternalReturnSlot::fresh(ExternalAbiType::Utf8Str),
        ExternalReturnSlot::alias_args(ExternalAbiType::Utf8Str, vec![0, 1]),
    ]);
    assert_eq!(
        host_function
            .hir_return_sources()
            .iter()
            .map(|slot| &slot.alias)
            .collect::<Vec<_>>(),
        [
            &ExternalReturnAlias::AliasArgs(vec![1]),
            &ExternalReturnAlias::Fresh,
            &ExternalReturnAlias::AliasArgs(vec![0, 1]),
        ],
    );
    *ordinary_returns_mut(&mut host_function).success = vec![
        ExternalReturnSlot::fresh(ExternalAbiType::Utf8Str),
        ExternalReturnSlot::fresh(ExternalAbiType::Utf8Str),
    ];
    assert_eq!(host_function.hir_return_sources().len(), 2);
    ordinary_returns_mut(&mut host_function).success.clear();
    assert!(host_function.hir_return_sources().is_empty());
}

#[test]
fn register_function_rejects_duplicates() {
    let mut registry = ExternalPackageRegistry::new();
    registry
        .register_function(ExternalFunctionDef {
            name: "test_func".to_owned(),
            parameters: Vec::new(),
            return_contract: external_returns(
                external_success_returns(ExternalAbiType::Void, ExternalReturnAlias::Fresh),
                None,
            ),
            const_eval: None,
            numeric_contract: ExternalNumericContract::Unknown,
            suspension: ExternalSuspension::Unknown,
            lowerings: ExternalFunctionLowerings::default(),
        })
        .unwrap();

    let result = registry.register_function(ExternalFunctionDef {
        name: "test_func".to_owned(),
        parameters: Vec::new(),
        return_contract: external_returns(
            external_success_returns(ExternalAbiType::Void, ExternalReturnAlias::Fresh),
            None,
        ),
        const_eval: None,
        numeric_contract: ExternalNumericContract::Unknown,
        suspension: ExternalSuspension::Unknown,
        lowerings: ExternalFunctionLowerings::default(),
    });

    assert!(result.is_err());
}

#[test]
fn const_eval_registration_requires_trusted_core_origin_and_exact_signature() {
    #[derive(Clone, Copy)]
    enum SignatureChange {
        None,
        MutableParameter,
        AliasArgsSlot,
        ErrorSlot,
        WrongReturnType,
        WrongParameterCount,
        OptionalParameter,
        OptionalReturn,
        NestedOptionalReturn,
        ExtraReturnSlot,
        MissingReturnSlot,
    }

    struct Scenario {
        name: &'static str,
        package_path: &'static str,
        origin: PackageOrigin,
        signature_change: SignatureChange,
        accepted: bool,
    }

    let scenarios = [
        Scenario {
            name: "Builder origin",
            package_path: "@builder/test/constant-eval",
            origin: PackageOrigin::Builder,
            signature_change: SignatureChange::None,
            accepted: false,
        },
        Scenario {
            name: "Dependency origin",
            package_path: "@dependency/test/constant-eval",
            origin: PackageOrigin::Dependency,
            signature_change: SignatureChange::None,
            accepted: false,
        },
        Scenario {
            name: "ProjectLocal origin",
            package_path: "@local/test/constant-eval",
            origin: PackageOrigin::ProjectLocal,
            signature_change: SignatureChange::None,
            accepted: false,
        },
        Scenario {
            name: "Mutable parameter",
            package_path: "@core/test/constant-eval",
            origin: PackageOrigin::Core,
            signature_change: SignatureChange::MutableParameter,
            accepted: false,
        },
        Scenario {
            name: "AliasArgs success slot",
            package_path: "@core/test/constant-eval",
            origin: PackageOrigin::Core,
            signature_change: SignatureChange::AliasArgsSlot,
            accepted: false,
        },
        Scenario {
            name: "error slot",
            package_path: "@core/test/constant-eval",
            origin: PackageOrigin::Core,
            signature_change: SignatureChange::ErrorSlot,
            accepted: false,
        },
        Scenario {
            name: "wrong return type",
            package_path: "@core/test/constant-eval",
            origin: PackageOrigin::Core,
            signature_change: SignatureChange::WrongReturnType,
            accepted: false,
        },
        Scenario {
            name: "wrong parameter count",
            package_path: "@core/test/constant-eval",
            origin: PackageOrigin::Core,
            signature_change: SignatureChange::WrongParameterCount,
            accepted: false,
        },
        Scenario {
            name: "optional parameter",
            package_path: "@core/test/constant-eval",
            origin: PackageOrigin::Core,
            signature_change: SignatureChange::OptionalParameter,
            accepted: false,
        },
        Scenario {
            name: "optional return",
            package_path: "@core/test/constant-eval",
            origin: PackageOrigin::Core,
            signature_change: SignatureChange::OptionalReturn,
            accepted: false,
        },
        Scenario {
            name: "nested optional return",
            package_path: "@core/test/constant-eval",
            origin: PackageOrigin::Core,
            signature_change: SignatureChange::NestedOptionalReturn,
            accepted: false,
        },
        Scenario {
            name: "extra return slot",
            package_path: "@core/test/constant-eval",
            origin: PackageOrigin::Core,
            signature_change: SignatureChange::ExtraReturnSlot,
            accepted: false,
        },
        Scenario {
            name: "missing return slot",
            package_path: "@core/test/constant-eval",
            origin: PackageOrigin::Core,
            signature_change: SignatureChange::MissingReturnSlot,
            accepted: false,
        },
        Scenario {
            name: "valid Core registration",
            package_path: "@core/test/constant-eval",
            origin: PackageOrigin::Core,
            signature_change: SignatureChange::None,
            accepted: true,
        },
    ];

    for (index, scenario) in scenarios.iter().enumerate() {
        let mut registry = ExternalPackageRegistry::default();
        let package_id = match registry.register_package(scenario.package_path, scenario.origin) {
            Ok(package_id) => package_id,
            Err(error) => panic!("scenario package registration failed: {error:?}"),
        };
        let mut function = ExternalFunctionDef {
            name: "contains".to_owned(),
            parameters: vec![
                ExternalParameter {
                    language_type: ExternalSignatureType::Abi(ExternalAbiType::Utf8Str),
                    access_kind: ExternalAccessKind::Shared,
                },
                ExternalParameter {
                    language_type: ExternalSignatureType::Abi(ExternalAbiType::Utf8Str),
                    access_kind: ExternalAccessKind::Shared,
                },
            ],
            return_contract: external_returns(
                vec![ExternalReturnSlot::fresh(ExternalAbiType::Bool)],
                None,
            ),
            const_eval: Some(ExternalConstEvalOp::Text(TextConstEvalOp::Contains)),
            numeric_contract: ExternalNumericContract::Unknown,
            suspension: ExternalSuspension::Unknown,
            lowerings: ExternalFunctionLowerings::default(),
        };

        match scenario.signature_change {
            SignatureChange::None => {}
            SignatureChange::MutableParameter => {
                function.parameters[0].access_kind = ExternalAccessKind::Mutable;
            }
            SignatureChange::AliasArgsSlot => {
                *ordinary_returns_mut(&mut function).success =
                    vec![ExternalReturnSlot::alias_args(
                        ExternalAbiType::Bool,
                        vec![0],
                    )];
            }
            SignatureChange::ErrorSlot => {
                *ordinary_returns_mut(&mut function).error =
                    Some(ExternalSignatureType::BuiltinError);
            }
            SignatureChange::WrongReturnType => {
                *ordinary_returns_mut(&mut function).success =
                    vec![ExternalReturnSlot::fresh(ExternalAbiType::Utf8Str)];
            }
            SignatureChange::WrongParameterCount => {
                function.parameters.truncate(1);
            }
            SignatureChange::OptionalParameter => {
                function.parameters[0].language_type = ExternalSignatureType::Optional(Box::new(
                    ExternalSignatureType::Abi(ExternalAbiType::Utf8Str),
                ));
            }
            SignatureChange::OptionalReturn => {
                *ordinary_returns_mut(&mut function).success =
                    vec![ExternalReturnSlot::fresh(ExternalSignatureType::Optional(
                        Box::new(ExternalSignatureType::Abi(ExternalAbiType::Bool)),
                    ))];
            }
            SignatureChange::NestedOptionalReturn => {
                *ordinary_returns_mut(&mut function).success = vec![ExternalReturnSlot::fresh(
                    ExternalSignatureType::Optional(Box::new(ExternalSignatureType::Optional(
                        Box::new(ExternalSignatureType::Abi(ExternalAbiType::Bool)),
                    ))),
                )];
            }
            SignatureChange::ExtraReturnSlot => {
                ordinary_returns_mut(&mut function)
                    .success
                    .push(ExternalReturnSlot::fresh(ExternalAbiType::Bool));
            }
            SignatureChange::MissingReturnSlot => {
                ordinary_returns_mut(&mut function).success.clear();
            }
        }

        let symbol_path = ExternalSymbolPath::from_single("contains");
        let result = registry.register_function_at_path(
            package_id,
            symbol_path.clone(),
            ExternalFunctionId::Synthetic(20_000 + index as u32),
            function,
        );
        assert_eq!(
            result.is_ok(),
            scenario.accepted,
            "{}: registration result was {result:?}",
            scenario.name
        );
        assert_eq!(
            registry
                .resolve_package_function_by_path(scenario.package_path, &symbol_path)
                .is_some(),
            scenario.accepted,
            "{}: package lookup must reflect only successful installation",
            scenario.name
        );
    }
}

/// Unwraps a registry rejection that must be a Lappet-validated invalid definition.
///
/// WHAT: returns the diagnostic text carried by `ExternalRegistrationError::InvalidDefinition`.
/// WHY: Lappet's own package path, signature slot, and symbol path rules must surface as
/// diagnostics rather than compiler bugs; an infrastructure failure here fails the test.
fn invalid_definition_message(error: ExternalRegistrationError) -> String {
    match error {
        ExternalRegistrationError::InvalidDefinition(message) => message,
        ExternalRegistrationError::Infrastructure(failure) => {
            panic!("expected an invalid definition, got an infrastructure failure: {failure:?}")
        }
    }
}

/// Unwraps a registry rejection that must be an infrastructure failure.
///
/// WHAT: returns the message of the `InfrastructureFailure` carried by
/// `ExternalRegistrationError::Infrastructure`.
/// WHY: collisions, occupied symbol slots, and identity reuse keep main's internal failure lane, so
/// they must not surface as user-authored invalid definitions.
fn infrastructure_message(error: ExternalRegistrationError) -> String {
    match error {
        ExternalRegistrationError::Infrastructure(failure) => failure.message().to_owned(),
        ExternalRegistrationError::InvalidDefinition(message) => {
            panic!("expected an infrastructure failure, got an invalid definition: {message}")
        }
    }
}

#[test]
fn register_package_rejects_reserved_project_namespace() {
    let mut registry = ExternalPackageRegistry::new();
    // Exact and case-folded spellings share the shared package-path validator, so both keep the
    // user-facing invalid definition lane instead of reporting an internal collision.
    for path in ["@project", "@project/details", "@Project"] {
        let error = registry
            .register_package(path, crate::builder_surface::PackageOrigin::Builder)
            .expect_err("binding packages must not claim the @project namespace");
        let message = invalid_definition_message(error);
        assert!(
            message.contains("reserved for the @project project-globals interface"),
            "{path}: {message}"
        );
    }
}

#[test]
fn register_package_reserves_core_namespace_for_core_origin() {
    let mut registry = ExternalPackageRegistry::new();
    for (path, origin) in [
        ("@core/extra", PackageOrigin::Builder),
        ("@core", PackageOrigin::ProjectLocal),
        ("@Core/extra", PackageOrigin::Builder),
    ] {
        registry
            .register_package(path, origin)
            .expect_err(&format!("only Core origin may claim {path}"));
    }
    registry
        .register_package("@core/extra", PackageOrigin::Core)
        .expect("Core origin owns @core paths");
}

#[test]
fn register_package_rejects_malformed_paths() {
    let mut registry = ExternalPackageRegistry::new();
    for path in ["@", "@game//ui", "@game/", "@game#ui", "game"] {
        registry
            .register_package(path, PackageOrigin::Builder)
            .expect_err(&format!("malformed package path {path:?} must be rejected"));
    }
}

#[test]
fn register_package_rejects_duplicate_without_consuming_package_id() {
    let mut registry = ExternalPackageRegistry::new();
    let first = registry
        .register_package("@builder/test/atomic", PackageOrigin::Builder)
        .expect("first package should register");
    for path in ["@builder/test/atomic", "@builder/test/ATOMIC"] {
        let duplicate = registry
            .register_package(path, PackageOrigin::Builder)
            .expect_err("an exact or case-only duplicate package path must be rejected");
        assert!(matches!(
            duplicate,
            ExternalRegistrationError::Infrastructure(_)
        ));
    }
    assert_eq!(
        registry.resolve_package_id("@builder/test/atomic"),
        Some(first)
    );
    assert_eq!(registry.resolve_package_id("@builder/test/ATOMIC"), None);

    let next = registry
        .register_package("@builder/test/after", PackageOrigin::Builder)
        .expect("a valid package after a rejected duplicate should register");
    assert_eq!(next.0, first.0 + 1);
}

#[test]
fn register_function_rejects_slots_without_a_moth_value() {
    let shared = |language_type: ExternalSignatureType| ExternalParameter {
        language_type,
        access_kind: ExternalAccessKind::Shared,
    };
    let with_signature = |parameters: Vec<ExternalParameter>, returns: Vec<ExternalReturnSlot>| {
        ExternalFunctionDef {
            name: "invalid".to_owned(),
            parameters,
            return_contract: external_returns(returns, None),
            const_eval: None,
            numeric_contract: ExternalNumericContract::Unknown,
            suspension: ExternalSuspension::Unknown,
            lowerings: ExternalFunctionLowerings::default(),
        }
    };
    let invalid_signatures = [
        with_signature(
            vec![shared(ExternalSignatureType::BuiltinError)],
            Vec::new(),
        ),
        with_signature(vec![shared(ExternalAbiType::Void.into())], Vec::new()),
        with_signature(
            Vec::new(),
            vec![ExternalReturnSlot::fresh(ExternalAbiType::Void)],
        ),
        with_signature(
            Vec::new(),
            vec![ExternalReturnSlot::fresh(ExternalAbiType::Handle)],
        ),
        with_signature(
            Vec::new(),
            vec![ExternalReturnSlot::fresh(
                ExternalSignatureType::BuiltinError,
            )],
        ),
        with_signature(
            vec![shared(ExternalAbiType::Utf8Str.into())],
            vec![ExternalReturnSlot::alias_args(
                ExternalAbiType::Utf8Str,
                vec![1],
            )],
        ),
    ];

    for function in invalid_signatures {
        let mut registry = ExternalPackageRegistry::new();
        let package_id = registry
            .register_package("@builder/test/signature", PackageOrigin::Builder)
            .expect("test package should register");
        let error = registry
            .register_function_at_path(
                package_id,
                ExternalSymbolPath::from_components(vec!["invalid".to_owned()]),
                ExternalFunctionId::Synthetic(0),
                function.clone(),
            )
            .expect_err(&format!("signature should be rejected: {function:?}"));
        let message = invalid_definition_message(error);
        assert!(
            message.contains("in package '@builder/test/signature'"),
            "{message}"
        );
        assert!(
            registry
                .resolve_package_function("@builder/test/signature", "invalid")
                .is_none(),
            "a rejected registration must not publish a function"
        );
    }
}

#[test]
fn collection_helpers_keep_receiver_parameter_access_modes() {
    let registry = ExternalPackageRegistry::new();

    let growable_push = registry
        .get_function_by_id(ExternalFunctionId::CollectionPushGrowable)
        .unwrap();
    let fixed_push = registry
        .get_function_by_id(ExternalFunctionId::CollectionPushFixed)
        .unwrap();

    for push in [growable_push, fixed_push] {
        assert_eq!(push.parameters.len(), 2);
        assert_eq!(push.parameters[0].access_kind, ExternalAccessKind::Mutable);
        assert_eq!(
            push.parameters[0].language_type,
            ExternalSignatureType::Abi(ExternalAbiType::Inferred)
        );
        assert_eq!(push.parameters[1].access_kind, ExternalAccessKind::Shared);
        assert_eq!(
            push.parameters[1].language_type,
            ExternalSignatureType::Abi(ExternalAbiType::Inferred)
        );
        let returns = ordinary_returns(push);
        assert_eq!(
            returns.success,
            external_success_returns(ExternalAbiType::Void, ExternalReturnAlias::Fresh)
        );
        assert!(returns.error.is_none());
    }

    assert!(matches!(
        &growable_push.lowerings.js,
        Some(ExternalJsLowering::RuntimeFunction(name))
            if name.as_str() == "__moth_collection_push_growable"
    ));
    assert!(matches!(
        &fixed_push.lowerings.js,
        Some(ExternalJsLowering::RuntimeFunction(name))
            if name.as_str() == "__moth_collection_push_fixed"
    ));
    assert_ne!(growable_push.name, fixed_push.name);

    let set = registry
        .get_function_by_id(ExternalFunctionId::CollectionSet)
        .unwrap();
    assert_eq!(set.parameters[0].access_kind, ExternalAccessKind::Mutable);

    let length = registry
        .get_function_by_id(ExternalFunctionId::CollectionLength)
        .unwrap();
    assert_eq!(length.parameters[0].access_kind, ExternalAccessKind::Shared);
}

#[test]
fn byte_encoding_helpers_return_fresh_scalars_and_take_shared_inputs() {
    use crate::compiler_frontend::builtins::{ByteOrder, CollectionBuiltinOp};
    let registry = ExternalPackageRegistry::new();
    for order in [ByteOrder::Little, ByteOrder::Big] {
        let read = registry
            .get_function_by_id(ExternalFunctionId::CollectionByteGet(order))
            .unwrap();
        assert_eq!(read.parameters[0].access_kind, ExternalAccessKind::Shared);
        assert_eq!(
            ordinary_returns(read).success,
            external_success_returns(ExternalAbiType::Inferred, ExternalReturnAlias::Fresh)
        );
        for (operation, value_index) in [
            (CollectionBuiltinOp::BytePushGrowable(order), 1),
            (CollectionBuiltinOp::BytePushFixed(order), 1),
            (CollectionBuiltinOp::ByteSet(order), 2),
        ] {
            let write = registry
                .get_function_by_id(operation.external_function_id())
                .unwrap();
            assert_eq!(write.parameters[0].access_kind, ExternalAccessKind::Mutable);
            assert_eq!(
                write.parameters[value_index].access_kind,
                ExternalAccessKind::Shared
            );
            assert!(ordinary_returns(write).success.is_empty());
        }
    }
}

#[test]
fn same_symbol_name_across_packages_is_allowed() {
    let registry = ExternalPackageRegistry::new().with_test_packages_for_integration();

    // Both @builder/test/pkg-a and @builder/test/pkg-b expose a function named "open".
    let a_result = registry.resolve_package_function("@builder/test/pkg-a", "open");
    assert!(
        a_result.is_some(),
        "@builder/test/pkg-a/open should resolve"
    );

    let b_result = registry.resolve_package_function("@builder/test/pkg-b", "open");
    assert!(
        b_result.is_some(),
        "@builder/test/pkg-b/open should resolve"
    );

    // They must map to distinct IDs.
    let (a_id, _) = a_result.unwrap();
    let (b_id, _) = b_result.unwrap();
    assert_ne!(
        a_id, b_id,
        "same symbol in different packages must have distinct IDs"
    );
}

#[test]
fn resolve_package_function_selects_correct_package() {
    let registry = ExternalPackageRegistry::new().with_test_packages_for_integration();

    let (a_id, a_def) = registry
        .resolve_package_function("@builder/test/pkg-a", "open")
        .unwrap();
    let (b_id, b_def) = registry
        .resolve_package_function("@builder/test/pkg-b", "open")
        .unwrap();

    assert_eq!(a_def.name, "open");
    assert_eq!(b_def.name, "open");
    assert_ne!(a_id, b_id);
}

// ------------------------------------------------------------------
// Package identity tests
// ------------------------------------------------------------------

#[test]
fn builtin_packages_resolve_by_path_and_symbol_name() {
    let registry = ExternalPackageRegistry::new();

    let io = registry.resolve_package_function("@core/io", "line");
    assert!(
        io.is_some(),
        "@core/io/line should resolve by path and name"
    );

    let get = registry.resolve_package_function("@core/collections", "__moth_collection_get");
    assert!(
        get.is_some(),
        "@core/collections/__moth_collection_get should resolve"
    );
}

#[test]
fn package_ids_are_stable_within_one_registry_build() {
    let registry_a = ExternalPackageRegistry::new();
    let registry_b = ExternalPackageRegistry::new();

    let io_a = registry_a.get_package("@core/io").unwrap();
    let io_b = registry_b.get_package("@core/io").unwrap();

    assert_eq!(
        io_a.id, io_b.id,
        "builtin package IDs must be deterministic"
    );
}

#[test]
fn package_origin_recorded_for_builtins() {
    let registry = ExternalPackageRegistry::new();

    let io = registry.get_package("@core/io").unwrap();
    assert_eq!(
        io.metadata,
        crate::builder_surface::PackageMetadata::binding(
            crate::builder_surface::PackageOrigin::Core
        )
    );
    assert_eq!(io.path, "@core/io");

    let collections = registry.get_package("@core/collections").unwrap();
    assert_eq!(
        collections.metadata,
        crate::builder_surface::PackageMetadata::binding(
            crate::builder_surface::PackageOrigin::Core
        )
    );
}

#[test]
fn package_origin_recorded_for_integration_test_packages() {
    let registry = ExternalPackageRegistry::new().with_test_packages_for_integration();

    let pkg_a = registry.get_package("@builder/test/pkg-a").unwrap();
    assert_eq!(
        pkg_a.metadata,
        crate::builder_surface::PackageMetadata::binding(
            crate::builder_surface::PackageOrigin::Builder
        )
    );

    let pkg_b = registry.get_package("@builder/test/pkg-b").unwrap();
    assert_eq!(
        pkg_b.metadata,
        crate::builder_surface::PackageMetadata::binding(
            crate::builder_surface::PackageOrigin::Builder
        )
    );
}

#[test]
fn resolve_function_package_returns_readable_path() {
    let registry = ExternalPackageRegistry::new();

    let package_path = registry.resolve_function_package(ExternalFunctionId::IoLine);
    assert_eq!(package_path, Some("@core/io"));
}

#[test]
fn package_path_to_id_index_is_consistent() {
    let registry = ExternalPackageRegistry::new();

    let io_id = registry.resolve_package_id("@core/io");
    assert!(io_id.is_some());

    let by_id = registry.get_package_by_id(io_id.unwrap());
    assert!(by_id.is_some());
    assert_eq!(by_id.unwrap().path, "@core/io");
}

#[test]
fn package_prefix_lookup_matches_registered_package_at_path_boundary() {
    // External registrations reject nested package paths, so a dependency matches exactly one
    // complete registered prefix. A sibling sharing only a textual prefix must not match.
    let mut registry = ExternalPackageRegistry::new();
    registry
        .register_package(
            "@builder/test/pkg",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package should register");
    registry
        .register_package(
            "@builder/test_extra",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("sibling package should register");

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = import_path(
        &["builder", "test", "pkg", "open"],
        &mut path_fork,
        &mut string_table,
    );
    let matched = registry
        .longest_package_prefix_for_dependency(path, &path_fork, &string_table)
        .expect("package prefix should match");

    assert_eq!(matched.package_path, "@builder/test/pkg");
    assert_eq!(matched.matched_component_count, 3);
}

#[test]
fn package_prefix_lookup_supports_exact_namespace_bindings() {
    let mut registry = ExternalPackageRegistry::new();
    crate::builder_surface::core_packages::register_core_math_package(&mut registry);

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = import_path(&["core", "math"], &mut path_fork, &mut string_table);
    let matched = registry
        .longest_package_prefix_for_dependency(path, &path_fork, &string_table)
        .expect("core math package should match");

    assert_eq!(matched.package_path, "@core/math");
    assert_eq!(
        matched.matched_component_count,
        path_fork.depth(path) as usize
    );
}

#[test]
fn virtual_package_detection_uses_symbol_suffixes() {
    let mut registry = ExternalPackageRegistry::new();
    crate::builder_surface::core_packages::register_core_math_package(&mut registry);

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let package_symbol = import_path(&["core", "math", "sin"], &mut path_fork, &mut string_table);
    let source_path = import_path(
        &["core", "missing", "sin"],
        &mut path_fork,
        &mut string_table,
    );

    assert!(registry.is_virtual_package_dependency(package_symbol, &path_fork, &string_table));
    assert!(!registry.is_virtual_package_dependency(source_path, &path_fork, &string_table));
}

// ------------------------------------------------------------------
// Path-aware external package surface tests
// ------------------------------------------------------------------

fn empty_void_function(name: &str) -> ExternalFunctionDef {
    ExternalFunctionDef {
        name: name.to_owned(),
        parameters: Vec::new(),
        return_contract: external_returns(
            external_success_returns(ExternalAbiType::Void, ExternalReturnAlias::Fresh),
            None,
        ),
        const_eval: None,
        numeric_contract: ExternalNumericContract::Unknown,
        suspension: ExternalSuspension::Unknown,
        lowerings: ExternalFunctionLowerings::default(),
    }
}

fn scalar_int_constant(name: &str, value: i32) -> ExternalConstantDef {
    ExternalConstantDef {
        name: name.to_owned(),
        data_type: ExternalAbiType::Fixed(FixedScalar::I32).into(),
        value: fixed_constant_value(FixedScalarValue::signed(FixedScalar::I32, i64::from(value))),
    }
}

fn fixed_constant_value(value: Option<FixedScalarValue>) -> ExternalConstantValue {
    ExternalConstantValue::Fixed(value.expect("test fixed constant payload is in range"))
}

#[test]
fn constant_registration_rejects_mismatched_numeric_payload_types_without_publishing() {
    let mut registry = ExternalPackageRegistry::default();
    let package_id = registry
        .register_package(
            "@builder/test/constant_types",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package should register");
    let mismatches = [
        (
            "F64_WITH_I32",
            ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::F64)),
            fixed_constant_value(FixedScalarValue::signed(FixedScalar::I32, 7)),
        ),
        (
            "I32_WITH_F64",
            ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::I32)),
            ExternalConstantValue::Registered {
                scalar: FixedScalar::F64,
                raw: ExternalConstantRawValue::BinaryFloat(1.5),
            },
        ),
        (
            "U32_WITH_I32_PAYLOAD",
            ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::U32)),
            fixed_constant_value(FixedScalarValue::signed(FixedScalar::I32, 7)),
        ),
        (
            "I32_WITH_U32_PAYLOAD",
            ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::I32)),
            ExternalConstantValue::Registered {
                scalar: FixedScalar::U32,
                raw: ExternalConstantRawValue::Unsigned(7),
            },
        ),
        (
            "I32_WITH_OUT_OF_RANGE_U32",
            ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::I32)),
            ExternalConstantValue::Registered {
                scalar: FixedScalar::U32,
                raw: ExternalConstantRawValue::Unsigned(u64::MAX),
            },
        ),
        (
            "I32_WITH_NON_FINITE_F64",
            ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::I32)),
            ExternalConstantValue::Registered {
                scalar: FixedScalar::F64,
                raw: ExternalConstantRawValue::BinaryFloat(f64::INFINITY),
            },
        ),
        (
            "U32_WITH_BINARY_FLOAT",
            ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::U32)),
            ExternalConstantValue::Registered {
                scalar: FixedScalar::U32,
                raw: ExternalConstantRawValue::BinaryFloat(7.0),
            },
        ),
        (
            "F64_WITH_UNSIGNED",
            ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::F64)),
            ExternalConstantValue::Registered {
                scalar: FixedScalar::F64,
                raw: ExternalConstantRawValue::Unsigned(7),
            },
        ),
    ];

    for (index, (name, data_type, value)) in mismatches.iter().enumerate() {
        let name = *name;
        let data_type = (*data_type).clone();
        let value = *value;
        let path = ExternalSymbolPath::from_single(name);
        let error = registry
            .register_constant_at_path(
                package_id,
                path.clone(),
                ExternalConstantId(702 + index as u32),
                ExternalConstantDef {
                    name: name.to_owned(),
                    data_type: data_type.clone(),
                    value,
                },
            )
            .expect_err("a numeric payload must match its declared semantic type");
        let message = infrastructure_message(error);
        assert!(message.contains("declares semantic type"), "{message}");

        assert!(
            registry
                .resolve_package_constant_by_path("@builder/test/constant_types", &path)
                .is_none(),
            "a mismatched constant must not be published"
        );
    }

    for (index, value) in [
        FixedScalarValue::signed(FixedScalar::I32, i64::from(i32::MIN)),
        FixedScalarValue::unsigned(FixedScalar::U32, u64::from(u32::MAX)),
        FixedScalarValue::binary_float(FixedScalar::F32, -0.0),
        FixedScalarValue::binary_float(FixedScalar::F64, 3.25),
    ]
    .into_iter()
    .enumerate()
    {
        let value = value.expect("fixed test value is exact and in range");
        let scalar = value.scalar();
        let valid_path = ExternalSymbolPath::from_single(scalar.name());
        let valid_value = ExternalConstantValue::Fixed(value);
        let signature = ExternalSignatureType::Abi(ExternalAbiType::Fixed(scalar));
        registry
            .register_constant_at_path(
                package_id,
                valid_path.clone(),
                ExternalConstantId(730 + index as u32),
                ExternalConstantDef {
                    name: scalar.name().to_owned(),
                    data_type: signature.clone(),
                    value: valid_value,
                },
            )
            .expect("matching fixed constant registers");
        let (_, valid_constant) = registry
            .resolve_package_constant_by_path("@builder/test/constant_types", &valid_path)
            .expect("matching fixed constant resolves");
        assert_eq!(valid_constant.data_type, signature);
        assert_eq!(valid_constant.value, valid_value);
    }

    let uint_path = ExternalSymbolPath::from_single("RAW_U32");
    registry
        .register_constant_at_path(
            package_id,
            uint_path.clone(),
            ExternalConstantId(721),
            ExternalConstantDef {
                name: "RAW_U32".to_owned(),
                data_type: ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::U32)),
                value: ExternalConstantValue::Registered {
                    scalar: FixedScalar::U32,
                    raw: ExternalConstantRawValue::Unsigned(u64::MAX),
                },
            },
        )
        .expect("a raw U32 payload should register before source-level range checking");
    let (_, uint_constant) = registry
        .resolve_package_constant_by_path("@builder/test/constant_types", &uint_path)
        .expect("the matching U32 constant should resolve");
    assert_eq!(
        uint_constant.data_type,
        ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::U32))
    );
    assert_eq!(
        uint_constant.value,
        ExternalConstantValue::Registered {
            scalar: FixedScalar::U32,
            raw: ExternalConstantRawValue::Unsigned(u64::MAX),
        }
    );
}

#[test]
fn duplicate_explicit_function_id_is_rejected_without_mutation() {
    let mut registry = ExternalPackageRegistry::default();
    let package_id = registry
        .register_package(
            "@builder/test/functions",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package should register");
    let function_id = ExternalFunctionId::Synthetic(700);
    let original_path =
        ExternalSymbolPath::from_components(vec!["nested".to_owned(), "original".to_owned()]);
    let duplicate_path = ExternalSymbolPath::from_single("duplicate");

    registry
        .register_function_at_path(
            package_id,
            original_path.clone(),
            function_id,
            empty_void_function("original"),
        )
        .expect("the original function should register");
    let result = registry.register_function_at_path(
        package_id,
        duplicate_path.clone(),
        function_id,
        empty_void_function("duplicate"),
    );

    assert!(result.is_err(), "an explicit function ID must be injective");
    assert!(
        registry
            .resolve_package_function_by_path("@builder/test/functions", &duplicate_path)
            .is_none(),
        "the rejected path must not mutate the package surface"
    );
    let identity = registry
        .canonical_symbol_identity(ExternalSymbolId::Function(function_id))
        .expect("the original reverse identity must remain intact");
    assert_eq!(identity.symbol_path, original_path);
}

#[test]
fn duplicate_explicit_constant_id_is_rejected_without_mutation() {
    let mut registry = ExternalPackageRegistry::default();
    let package_id = registry
        .register_package(
            "@core/test/constants",
            crate::builder_surface::PackageOrigin::Core,
        )
        .expect("test package should register");
    let constant_id = ExternalConstantId(701);
    let original_path =
        ExternalSymbolPath::from_components(vec!["nested".to_owned(), "ORIGINAL".to_owned()]);
    let duplicate_path = ExternalSymbolPath::from_single("DUPLICATE");

    registry
        .register_constant_at_path(
            package_id,
            original_path.clone(),
            constant_id,
            scalar_int_constant("ORIGINAL", 1),
        )
        .expect("the original constant should register");
    let result = registry.register_constant_at_path(
        package_id,
        duplicate_path.clone(),
        constant_id,
        scalar_int_constant("DUPLICATE", 2),
    );

    assert!(result.is_err(), "an explicit constant ID must be injective");
    assert!(
        registry
            .resolve_package_constant_by_path("@core/test/constants", &duplicate_path)
            .is_none(),
        "the rejected path must not mutate the package surface"
    );
    let identity = registry
        .canonical_symbol_identity(ExternalSymbolId::Constant(constant_id))
        .expect("the original reverse identity must remain intact");
    assert_eq!(identity.symbol_path, original_path);
}

#[test]
fn canonical_binding_identity_resolves_across_independent_registries() {
    let function_path =
        ExternalSymbolPath::from_components(vec!["nested".to_owned(), "call".to_owned()]);
    let type_path =
        ExternalSymbolPath::from_components(vec!["nested".to_owned(), "Thing".to_owned()]);
    let constant_path =
        ExternalSymbolPath::from_components(vec!["nested".to_owned(), "VALUE".to_owned()]);
    let mut provider = ExternalPackageRegistry::default();
    let provider_package = provider
        .register_package(
            "@builder/test/shared",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("provider package should register");
    provider
        .register_function_at_path(
            provider_package,
            function_path.clone(),
            ExternalFunctionId::Synthetic(702),
            empty_void_function("call"),
        )
        .expect("provider function should register");
    provider
        .register_type_at_path(
            provider_package,
            type_path.clone(),
            ExternalTypeId(704),
            ExternalTypeDef {
                name: "Thing".to_owned(),
                package_id: provider_package,
                abi_type: ExternalAbiType::Handle,
            },
        )
        .expect("provider type should register");
    provider
        .register_constant_at_path(
            provider_package,
            constant_path.clone(),
            ExternalConstantId(705),
            scalar_int_constant("VALUE", 1),
        )
        .expect("provider constant should register");

    let function_identity = provider
        .canonical_symbol_identity(ExternalSymbolId::Function(ExternalFunctionId::Synthetic(
            702,
        )))
        .expect("provider should publish a canonical identity");
    let type_identity = provider
        .canonical_symbol_identity(ExternalSymbolId::Type(ExternalTypeId(704)))
        .expect("provider should publish a canonical type identity");
    let constant_identity = provider
        .canonical_symbol_identity(ExternalSymbolId::Constant(ExternalConstantId(705)))
        .expect("provider should publish a canonical constant identity");

    let mut consumer = ExternalPackageRegistry::default();
    consumer
        .register_package(
            "@core/test/unrelated",
            crate::builder_surface::PackageOrigin::Core,
        )
        .expect("unrelated package should shift the local package ID");
    let consumer_package = consumer
        .register_package(
            "@builder/test/shared",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("consumer package should register independently");
    consumer
        .register_function_at_path(
            consumer_package,
            function_path.clone(),
            ExternalFunctionId::Synthetic(703),
            empty_void_function("call"),
        )
        .expect("consumer function should register with a different local ID");
    consumer
        .register_type_at_path(
            consumer_package,
            type_path,
            ExternalTypeId(706),
            ExternalTypeDef {
                name: "Thing".to_owned(),
                package_id: consumer_package,
                abi_type: ExternalAbiType::Handle,
            },
        )
        .expect("consumer type should register with a different local ID");
    consumer
        .register_constant_at_path(
            consumer_package,
            constant_path,
            ExternalConstantId(707),
            scalar_int_constant("VALUE", 1),
        )
        .expect("consumer constant should register with a different local ID");
    let other_function_path =
        ExternalSymbolPath::from_components(vec!["nested".to_owned(), "other".to_owned()]);
    consumer
        .register_function_at_path(
            consumer_package,
            other_function_path,
            ExternalFunctionId::Synthetic(702),
            empty_void_function("other"),
        )
        .expect("consumer function should reuse the provider's raw ID at another path");

    assert_eq!(
        consumer.resolve_canonical_symbol(&function_identity),
        Some(ExternalSymbolId::Function(ExternalFunctionId::Synthetic(
            703
        )))
    );
    assert_eq!(
        consumer.resolve_canonical_symbol(&type_identity),
        Some(ExternalSymbolId::Type(ExternalTypeId(706)))
    );
    assert_eq!(
        consumer.resolve_canonical_symbol(&constant_identity),
        Some(ExternalSymbolId::Constant(ExternalConstantId(707)))
    );
    let reused_id_identity = consumer
        .canonical_symbol_identity(ExternalSymbolId::Function(ExternalFunctionId::Synthetic(
            702,
        )))
        .expect("consumer should publish a canonical identity for the reused raw ID");
    assert!(
        provider
            .resolve_canonical_symbol(&reused_id_identity)
            .is_none(),
        "the same raw function ID at another path must not resolve"
    );

    let mismatched_origin = CanonicalBindingSymbolIdentity {
        package: StablePackageIdentity::binding(
            crate::builder_surface::PackageOrigin::ProjectLocal,
            "@test/shared",
        ),
        symbol_path: function_path,
        category: function_identity.category,
        scalar_contract: None,
    };
    assert!(
        consumer
            .resolve_canonical_symbol(&mismatched_origin)
            .is_none(),
        "the same symbol path from another origin must not resolve"
    );
}

#[test]
fn register_function_at_path_rejects_duplicate_path() {
    let mut registry = ExternalPackageRegistry::new();
    let package_id = registry
        .register_package(
            "@builder/test/path",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package registration should not collide");

    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_single("foo"),
            ExternalFunctionId::Synthetic(10),
            empty_void_function("foo"),
        )
        .expect("first registration at foo should succeed");

    let result = registry.register_function_at_path(
        package_id,
        ExternalSymbolPath::from_single("foo"),
        ExternalFunctionId::Synthetic(11),
        empty_void_function("foo"),
    );

    assert!(
        result.is_err(),
        "duplicate function path in one package must be rejected"
    );
}

#[test]
fn same_function_leaf_under_different_namespaces_allowed() {
    let mut registry = ExternalPackageRegistry::new();
    let package_id = registry
        .register_package(
            "@builder/test/path",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package registration should not collide");

    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_components(vec!["a".to_owned(), "foo".to_owned()]),
            ExternalFunctionId::Synthetic(20),
            empty_void_function("foo"),
        )
        .expect("a.foo should register");

    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_components(vec!["b".to_owned(), "foo".to_owned()]),
            ExternalFunctionId::Synthetic(21),
            empty_void_function("foo"),
        )
        .expect("b.foo should register");

    let a_foo = registry
        .resolve_package_function_by_path(
            "@builder/test/path",
            &ExternalSymbolPath::from_components(vec!["a".to_owned(), "foo".to_owned()]),
        )
        .map(|(id, _)| id);
    let b_foo = registry
        .resolve_package_function_by_path(
            "@builder/test/path",
            &ExternalSymbolPath::from_components(vec!["b".to_owned(), "foo".to_owned()]),
        )
        .map(|(id, _)| id);

    assert_eq!(a_foo, Some(ExternalFunctionId::Synthetic(20)));
    assert_eq!(b_foo, Some(ExternalFunctionId::Synthetic(21)));
    assert_ne!(
        a_foo, b_foo,
        "same leaf under different namespaces must have distinct IDs"
    );
}

#[test]
fn function_type_collision_at_same_path_rejected() {
    let mut registry = ExternalPackageRegistry::new();
    let package_id = registry
        .register_package(
            "@builder/test/path",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package registration should not collide");

    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_single("foo"),
            ExternalFunctionId::Synthetic(30),
            empty_void_function("foo"),
        )
        .expect("function at foo should register");

    let result = registry.register_type_at_path(
        package_id,
        ExternalSymbolPath::from_single("foo"),
        ExternalTypeId(31),
        ExternalTypeDef {
            name: "foo".to_owned(),
            package_id,
            abi_type: ExternalAbiType::Handle,
        },
    );

    assert!(
        result.is_err(),
        "function and type at the same path must be rejected"
    );
}

#[test]
fn function_constant_collision_at_same_path_rejected() {
    let mut registry = ExternalPackageRegistry::new();
    let package_id = registry
        .register_package(
            "@builder/test/path",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package registration should not collide");

    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_single("foo"),
            ExternalFunctionId::Synthetic(40),
            empty_void_function("foo"),
        )
        .expect("function at foo should register");

    let result = registry.register_constant_at_path(
        package_id,
        ExternalSymbolPath::from_single("foo"),
        ExternalConstantId(41),
        ExternalConstantDef {
            name: "foo".to_owned(),
            data_type: ExternalAbiType::Fixed(FixedScalar::F64).into(),
            value: fixed_constant_value(FixedScalarValue::binary_float(FixedScalar::F64, 1.0)),
        },
    );

    assert!(
        result.is_err(),
        "function and constant at the same path must be rejected"
    );
}

#[test]
fn nested_function_path_registers_and_resolves() {
    let mut registry = ExternalPackageRegistry::new();
    let package_id = registry
        .register_package(
            "@builder/test/path",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package registration should not collide");

    let path = ExternalSymbolPath::from_components(vec![
        "io".to_owned(),
        "input".to_owned(),
        "new".to_owned(),
    ]);

    registry
        .register_function_at_path(
            package_id,
            path.clone(),
            ExternalFunctionId::Synthetic(50),
            empty_void_function("new"),
        )
        .expect("nested path registration should succeed");

    let resolved = registry
        .resolve_package_function_by_path("@builder/test/path", &path)
        .map(|(id, _)| id);
    assert_eq!(resolved, Some(ExternalFunctionId::Synthetic(50)));

    // One-component lookup for the same leaf should not find the nested symbol.
    let flat = registry.resolve_package_function("@builder/test/path", "new");
    assert!(
        flat.is_none(),
        "nested symbol must not resolve through flat leaf lookup"
    );
}

#[test]
fn one_component_external_imports_still_resolve_by_path() {
    let registry = ExternalPackageRegistry::new();

    let io = registry
        .resolve_package_function_by_path("@core/io", &ExternalSymbolPath::from_single("line"))
        .map(|(id, _)| id);
    assert_eq!(io, Some(ExternalFunctionId::IoLine));

    let io_flat = registry.resolve_package_function("@core/io", "line");
    assert!(io_flat.is_some(), "one-component lookup must still resolve");
}

#[test]
fn package_surface_iteration_exposes_one_component_paths_only() {
    let mut registry = ExternalPackageRegistry::new();
    let package_id = registry
        .register_package(
            "@builder/test/path",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package registration should not collide");

    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_single("line"),
            ExternalFunctionId::Synthetic(60),
            empty_void_function("line"),
        )
        .unwrap();
    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_components(vec!["input".to_owned(), "new".to_owned()]),
            ExternalFunctionId::Synthetic(61),
            empty_void_function("new"),
        )
        .unwrap();

    let package = registry.get_package("@builder/test/path").unwrap();
    let flat_names: Vec<&str> = package
        .function_symbol_ids()
        .filter(|(path, _)| path.is_single())
        .map(|(path, _)| path.leaf())
        .collect();
    assert_eq!(flat_names, vec!["line"]);
}

// ------------------------------------------------------------------
// StringContent signature tests
// ------------------------------------------------------------------

#[test]
fn fixed_numeric_signatures_project_to_exact_fixed_scalar_ids() {
    let mut type_environment = TypeEnvironment::new();
    let builtin_error_type_id = type_environment.builtins().none;

    // Every fixed foreign slot resolves to the same seeded TypeId a source-authored spelling of
    // that scalar uses, so `U32` and `F32` keep their own exact identities.
    for scalar in [
        FixedScalar::I32,
        FixedScalar::U32,
        FixedScalar::F32,
        FixedScalar::F64,
    ] {
        let fixed = ExternalSignatureType::Abi(ExternalAbiType::Fixed(scalar));
        let source_type_id = builtin_type_ids::fixed_scalar(scalar);
        assert_eq!(
            fixed.to_type_id(&mut type_environment, builtin_error_type_id),
            Some(source_type_id),
        );
        assert_eq!(
            fixed.to_parameter_type_id(&mut type_environment),
            Some(source_type_id),
        );
    }
    let float_returns = external_success_returns(
        ExternalAbiType::Fixed(FixedScalar::F64),
        ExternalReturnAlias::Fresh,
    );
    assert_eq!(float_returns.len(), 1);
    assert_eq!(
        float_returns[0].value_type,
        ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::F64))
    );
    assert!(
        external_success_returns(ExternalAbiType::Void, ExternalReturnAlias::Fresh).is_empty(),
        "Void must continue to produce no success-return slot",
    );
}

#[test]
fn core_numeric_package_signatures_use_exact_fixed_scalars() {
    let mut registry = ExternalPackageRegistry::new();
    crate::builder_surface::core_packages::register_core_math_package(&mut registry);
    crate::builder_surface::core_packages::register_core_random_package(&mut registry);
    crate::builder_surface::core_packages::register_core_text_package(&mut registry);
    crate::builder_surface::core_packages::register_core_time_package(&mut registry);

    let fixed_f64 = ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::F64));
    let fixed_i32 = ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::I32));

    let (_, sin) = registry
        .resolve_package_function("@core/math", "sin")
        .expect("core math function should be registered");
    assert_eq!(sin.parameters[0].language_type, fixed_f64);
    assert_eq!(ordinary_returns(sin).success[0].value_type, fixed_f64);
    let (_, pi) = registry
        .resolve_package_constant("@core/math", "pi")
        .expect("core math constant should be registered");
    assert_eq!(pi.data_type, fixed_f64);
    for (name, old_name) in [
        ("pi", "PI"),
        ("tau", "TAU"),
        ("e", "E"),
        ("sqrt_2", "SQRT_2"),
        ("ln_2", "LN_2"),
        ("ln_10", "LN_10"),
    ] {
        let (_, constant) = registry
            .resolve_package_constant("@core/math", name)
            .expect("core math constant should be registered");
        assert_eq!(constant.data_type, fixed_f64);
        assert!(
            registry
                .resolve_package_constant("@core/math", old_name)
                .is_none()
        );
    }

    let (_, random_int) = registry
        .resolve_package_function("@core/random", "random_int")
        .expect("core random function should be registered");
    assert!(
        random_int
            .parameters
            .iter()
            .all(|parameter| parameter.language_type == fixed_i32)
    );
    assert_eq!(
        ordinary_returns(random_int).success[0].value_type,
        fixed_i32
    );

    let (_, text_length) = registry
        .resolve_package_function("@core/text", "length")
        .expect("core text length function should be registered");
    assert_eq!(
        ordinary_returns(text_length).success[0].value_type,
        fixed_i32
    );
    let collection_length = registry
        .get_function_by_id(ExternalFunctionId::CollectionLength)
        .expect("core collection length function should be registered");
    assert_eq!(
        ordinary_returns(collection_length).success[0].value_type,
        fixed_i32
    );
    let pointer_x = registry
        .get_function_by_id(ExternalFunctionId::IoInputPointerX)
        .expect("core pointer_x function should be registered");
    assert_eq!(ordinary_returns(pointer_x).success[0].value_type, fixed_f64);
    let (_, as_seconds) = registry
        .resolve_package_function("@core/time", "as_seconds")
        .expect("core time function should be registered");
    assert_eq!(
        ordinary_returns(as_seconds).success[0].value_type,
        fixed_f64
    );
}

#[test]
fn string_content_resolves_to_canonical_string_type_id() {
    let mut type_environment = TypeEnvironment::new();
    let string_type_id = type_environment.builtins().string;

    assert_eq!(
        ExternalSignatureType::StringContent.to_parameter_type_id(&mut type_environment),
        Some(string_type_id)
    );

    let none_type_id = type_environment.builtins().none;
    let return_type_id =
        ExternalSignatureType::StringContent.to_type_id(&mut type_environment, none_type_id);
    assert_eq!(return_type_id, Some(string_type_id));
}

#[test]
fn prelude_symbols_and_namespace_aliases_cannot_share_public_name() {
    let mut registry = ExternalPackageRegistry::new();

    registry
        .register_prelude_namespace_alias("shared", "@core/io")
        .expect("first prelude namespace alias should register");
    let symbol_result =
        registry.register_prelude_symbol("shared", ExternalSymbolId::Type(ExternalTypeId(9000)));
    assert!(
        symbol_result.is_err(),
        "prelude symbol should reject a namespace alias name"
    );

    let mut registry = ExternalPackageRegistry::new();
    registry
        .register_prelude_symbol("shared", ExternalSymbolId::Type(ExternalTypeId(9001)))
        .expect("first prelude symbol should register");
    let alias_result = registry.register_prelude_namespace_alias("shared", "@core/io");
    assert!(
        alias_result.is_err(),
        "prelude namespace alias should reject a symbol name"
    );
}

// ------------------------------------------------------------------
// Core IO console namespace tests
// ------------------------------------------------------------------

/// Verifies that the five V1 console functions are registered under `@core/io`.
/// WHAT: ensures the public `io.print/line/debug/warn/error` surface is present.
/// WHY: the flat `io(...)` function and `IO` type are not part of the `@core/io` surface.
#[test]
fn core_io_console_functions_are_registered_at_namespace_path() {
    let registry = ExternalPackageRegistry::new();

    let print = registry
        .resolve_package_function_by_path("@core/io", &ExternalSymbolPath::from_single("print"))
        .map(|(id, _)| id);
    let line = registry
        .resolve_package_function_by_path("@core/io", &ExternalSymbolPath::from_single("line"))
        .map(|(id, _)| id);
    let debug = registry
        .resolve_package_function_by_path("@core/io", &ExternalSymbolPath::from_single("debug"))
        .map(|(id, _)| id);
    let warn = registry
        .resolve_package_function_by_path("@core/io", &ExternalSymbolPath::from_single("warn"))
        .map(|(id, _)| id);
    let error = registry
        .resolve_package_function_by_path("@core/io", &ExternalSymbolPath::from_single("error"))
        .map(|(id, _)| id);

    assert_eq!(print, Some(ExternalFunctionId::IoPrint));
    assert_eq!(line, Some(ExternalFunctionId::IoLine));
    assert_eq!(debug, Some(ExternalFunctionId::IoDebug));
    assert_eq!(warn, Some(ExternalFunctionId::IoWarn));
    assert_eq!(error, Some(ExternalFunctionId::IoError));
}

/// Verifies that each console function accepts only string-content input.
/// WHAT: console output must reject non-string values at the external boundary.
/// WHY: console output validates through the reusable `StringContent` signature path
/// rather than an IO-specific scalar-rendering branch.
#[test]
fn core_io_console_functions_use_string_content_parameter() {
    let registry = ExternalPackageRegistry::new();

    for function_id in [
        ExternalFunctionId::IoPrint,
        ExternalFunctionId::IoLine,
        ExternalFunctionId::IoDebug,
        ExternalFunctionId::IoWarn,
        ExternalFunctionId::IoError,
    ] {
        let function = registry
            .get_function_by_id(function_id)
            .expect("console function should be registered");
        assert_eq!(
            function.parameters.len(),
            1,
            "{} should take exactly one argument",
            function_id.name()
        );
        assert_eq!(
            function.parameters[0].language_type,
            ExternalSignatureType::StringContent,
            "{} should use StringContent parameter",
            function_id.name()
        );
    }
}

/// Verifies that console functions return Void and have no error slot.
/// WHAT: V1 console output is infallible and produces no value.
/// WHY: callers must not be able to postfix `!` or `catch` these calls.
#[test]
fn core_io_console_functions_return_void() {
    let registry = ExternalPackageRegistry::new();

    for function_id in [
        ExternalFunctionId::IoPrint,
        ExternalFunctionId::IoLine,
        ExternalFunctionId::IoDebug,
        ExternalFunctionId::IoWarn,
        ExternalFunctionId::IoError,
    ] {
        let function = registry
            .get_function_by_id(function_id)
            .expect("console function should be registered");
        let returns = ordinary_returns(function);
        assert!(
            returns.success.is_empty(),
            "{} should return no slots because Void maps to zero returns, got {}",
            function_id.name(),
            returns.success.len()
        );
        assert!(
            returns.error.is_none(),
            "{} should have no error slot",
            function_id.name()
        );
    }
}

/// Verifies that every Core IO V1 function uses its matching JS runtime helper.
#[test]
fn core_io_functions_have_matching_js_lowerings() {
    let registry = ExternalPackageRegistry::new();

    for function_id in [
        ExternalFunctionId::IoPrint,
        ExternalFunctionId::IoLine,
        ExternalFunctionId::IoDebug,
        ExternalFunctionId::IoWarn,
        ExternalFunctionId::IoError,
        ExternalFunctionId::IoInputNew,
        ExternalFunctionId::IoInputUpdate,
        ExternalFunctionId::IoInputClose,
        ExternalFunctionId::IoInputKeyDown,
        ExternalFunctionId::IoInputKeyPressed,
        ExternalFunctionId::IoInputKeyReleased,
        ExternalFunctionId::IoInputPointerX,
        ExternalFunctionId::IoInputPointerY,
        ExternalFunctionId::IoInputPointerDown,
        ExternalFunctionId::IoInputPointerPressed,
        ExternalFunctionId::IoInputPointerReleased,
        ExternalFunctionId::IoInputLastKeyPressed,
        ExternalFunctionId::IoInputLastKeyReleased,
        ExternalFunctionId::IoInputLastPointerPressed,
        ExternalFunctionId::IoInputLastPointerReleased,
    ] {
        let function = registry
            .get_function_by_id(function_id)
            .expect("core IO function should be registered");
        match function.lowerings.js.as_ref() {
            Some(ExternalJsLowering::RuntimeFunction(helper_name)) => {
                assert_eq!(
                    helper_name,
                    function_id.name(),
                    "{} should lower to the matching JS runtime helper",
                    function_id.name()
                );
            }
            other => panic!(
                "{} should lower to a JS runtime helper, got {other:?}",
                function_id.name()
            ),
        }
    }
}

/// Verifies that the public `IO` type is not registered in `@core/io`.
/// WHAT: @core/io exposes namespace functions, not a callable io value or public IO opaque type.
/// WHY: the prelude's io binding must remain a namespace alias.
#[test]
fn core_io_public_type_is_not_registered() {
    let registry = ExternalPackageRegistry::new();
    let io_type = registry.resolve_package_type("@core/io", "IO");
    assert!(
        io_type.is_none(),
        "public IO type should no longer be registered in @core/io"
    );
}

/// Verifies that the prelude registers `io` as a namespace alias to `@core/io`.
/// WHAT: source files can write `io.line(...)` without an explicit dependency clause.
/// WHY: the prelude must expose the lowercase namespace, not a bare function or type.
#[test]
fn prelude_registers_io_namespace_alias_to_core_io() {
    let registry = ExternalPackageRegistry::new();
    let aliases = registry.prelude_namespace_aliases_by_name();
    assert!(
        aliases.contains_key("io"),
        "prelude should register io namespace alias"
    );
    assert_eq!(aliases["io"], "@core/io");
}

// ------------------------------------------------------------------
// Optional external signature tests
// ------------------------------------------------------------------

/// Verifies that an external `String?` signature interns the canonical option TypeId.
///
/// WHAT: optional external returns share the same `TypeId` as source-authored `String?`.
/// WHY: pattern matching and type annotations must treat external and source options as
///      the same type.
#[test]
fn optional_external_resolves_to_canonical_option_type_id() {
    let mut type_environment = TypeEnvironment::new();
    let string_type_id = type_environment.builtins().string;
    let ordinary_option = type_environment.intern_option(string_type_id);
    let none_type_id = type_environment.builtins().none;

    let optional_string = ExternalSignatureType::Optional(Box::new(ExternalSignatureType::Abi(
        ExternalAbiType::Utf8Str,
    )));
    let external_option = optional_string
        .to_type_id(&mut type_environment, none_type_id)
        .expect("external String? should resolve to a TypeId");

    assert_eq!(
        external_option, ordinary_option,
        "external String? must use the same TypeId as ordinary String?"
    );
}

/// Verifies that an external `String?` parameter also resolves to the canonical option TypeId.
///
/// WHAT: parameter and return contexts share the same optional signature conversion.
/// WHY: keeps parameter compatibility and return typing consistent at host boundaries.
#[test]
fn optional_external_parameter_resolves_to_canonical_option_type_id() {
    let mut type_environment = TypeEnvironment::new();
    let string_type_id = type_environment.builtins().string;
    let ordinary_option = type_environment.intern_option(string_type_id);

    let optional_string = ExternalSignatureType::Optional(Box::new(ExternalSignatureType::Abi(
        ExternalAbiType::Utf8Str,
    )));
    let parameter_option = optional_string
        .to_parameter_type_id(&mut type_environment)
        .expect("external String? parameter should resolve to a TypeId");

    assert_eq!(
        parameter_option, ordinary_option,
        "external String? parameter must use the same TypeId as ordinary String?"
    );
}

// ------------------------------------------------------------------
// Core IO input metadata tests
// ------------------------------------------------------------------

/// Verifies that `io.input.Input` is registered as a nested external type.
///
/// WHAT: the opaque input handle type lives under the `input` namespace in `@core/io`.
/// WHY: HIR and backends must refer to one stable external type ID, not path text.
#[test]
fn core_io_input_type_is_registered_at_nested_path() {
    let registry = ExternalPackageRegistry::new();
    let input_type = registry
        .resolve_package_type_by_path(
            "@core/io",
            &ExternalSymbolPath::from_components(vec!["input".to_owned(), "Input".to_owned()]),
        )
        .map(|(id, _)| id);

    assert_eq!(input_type, Some(IO_INPUT_EXTERNAL_TYPE_ID));
}

/// Verifies that the input functions are registered under `input.*` nested paths.
///
/// WHAT: each polling helper is reachable through `io.input.<name>` namespace traversal.
/// WHY: stable IDs and nested paths replace any flat or IO-special-cased lookup.
#[test]
fn core_io_input_functions_are_registered_at_nested_paths() {
    let registry = ExternalPackageRegistry::new();

    let cases = [
        ("new", ExternalFunctionId::IoInputNew),
        ("update", ExternalFunctionId::IoInputUpdate),
        ("close", ExternalFunctionId::IoInputClose),
        ("key_down", ExternalFunctionId::IoInputKeyDown),
        ("key_pressed", ExternalFunctionId::IoInputKeyPressed),
        ("key_released", ExternalFunctionId::IoInputKeyReleased),
        ("pointer_x", ExternalFunctionId::IoInputPointerX),
        ("pointer_y", ExternalFunctionId::IoInputPointerY),
        ("pointer_down", ExternalFunctionId::IoInputPointerDown),
        ("pointer_pressed", ExternalFunctionId::IoInputPointerPressed),
        (
            "pointer_released",
            ExternalFunctionId::IoInputPointerReleased,
        ),
        (
            "last_key_pressed",
            ExternalFunctionId::IoInputLastKeyPressed,
        ),
        (
            "last_key_released",
            ExternalFunctionId::IoInputLastKeyReleased,
        ),
        (
            "last_pointer_pressed",
            ExternalFunctionId::IoInputLastPointerPressed,
        ),
        (
            "last_pointer_released",
            ExternalFunctionId::IoInputLastPointerReleased,
        ),
    ];

    for (leaf_name, expected_id) in cases {
        let path =
            ExternalSymbolPath::from_components(vec!["input".to_owned(), leaf_name.to_owned()]);
        let actual_id = registry
            .resolve_package_function_by_path("@core/io", &path)
            .map(|(id, _)| id);
        assert_eq!(
            actual_id,
            Some(expected_id),
            "input.{leaf_name} should resolve to {expected_id:?}"
        );
    }
}

/// Verifies that diagnostics can recover the package-local path from a stable input function ID.
///
/// WHAT: `IoInputNew` is stored in HIR/backend reachability as a stable ID, but diagnostics should
/// render its package path as `input.new`.
/// WHY: nested external package symbols often share leaf names, so backend errors need the full
/// package-local path to stay unambiguous.
#[test]
fn core_io_input_function_id_resolves_to_nested_symbol_path() {
    let registry = ExternalPackageRegistry::new();
    let path = registry
        .resolve_function_symbol_path(ExternalFunctionId::IoInputNew)
        .expect("input.new should have a package-local symbol path");

    assert_eq!(path.display_text(), "input.new");
}

/// Verifies that `input.new` is fallible and returns the input handle type.
///
/// WHAT: creation returns `io.input.Input` on success and `Error!` on failure.
/// WHY: callers must use postfix `!` or `catch`; the function cannot be treated as infallible.
#[test]
fn core_io_input_new_is_fallible_input_return() {
    let registry = ExternalPackageRegistry::new();
    let new_function = registry
        .get_function_by_id(ExternalFunctionId::IoInputNew)
        .expect("input.new should be registered");

    assert!(new_function.parameters.is_empty());
    let returns = ordinary_returns(new_function);
    assert_eq!(returns.success.len(), 1);
    assert_eq!(
        returns.success[0].value_type,
        ExternalSignatureType::External(IO_INPUT_EXTERNAL_TYPE_ID)
    );
    assert_eq!(returns.error, Some(&ExternalSignatureType::BuiltinError));
}

/// Verifies that `input.last_key_pressed` returns `String?` using the canonical option shape.
///
/// WHAT: the `last_*` helpers expose optional string results.
/// WHY: confirms the reusable optional external signature is wired for input metadata.
#[test]
fn core_io_input_last_key_pressed_returns_optional_string() {
    let registry = ExternalPackageRegistry::new();
    let last_key = registry
        .get_function_by_id(ExternalFunctionId::IoInputLastKeyPressed)
        .expect("input.last_key_pressed should be registered");

    let returns = ordinary_returns(last_key);
    assert_eq!(returns.success.len(), 1);
    assert_eq!(
        returns.success[0].value_type,
        ExternalSignatureType::Optional(Box::new(ExternalSignatureType::Abi(
            ExternalAbiType::Utf8Str,
        )))
    );
    assert!(returns.error.is_none());
}

/// Verifies that an external function with no success slots stays ordinary completion.
///
/// WHAT: an ordinary empty success/error contract is distinct from an explicit `-> !` contract.
/// WHY: external Never is provider metadata, not inferred from zero results, so a void binding
///      must never become a terminating contract by accident.
#[test]
fn zero_success_external_contract_remains_ordinary_completion() {
    let ordinary = external_returns(Vec::new(), None);
    assert!(!ordinary.is_never());
    let returns = ordinary
        .ordinary()
        .expect("zero success slots remain an ordinary contract");
    assert!(returns.success.is_empty());
    assert!(returns.error.is_none());

    let never = external_never();
    assert!(never.is_never());
    assert!(
        never.ordinary().is_none(),
        "an explicit Never binding owns no ordinary completion channels"
    );
}

/// Verifies that every package registered through `register_package` always carries
/// `PackageBacking::ExternalBinding` and preserves the supplied origin.
///
/// WHAT: the `ExternalPackageRegistry` API only accepts `PackageOrigin`, constructing
///       `PackageMetadata::binding(origin)` internally so a `MothSource`-backed
///       package is unrepresentable through this API.
/// WHY: protects the boundary between source-backed packages (owned by
///      `SourcePackageRegistry`) and binding-backed packages (owned here).
#[test]
fn register_host_package_uses_shared_origin_path_contract() {
    // Native host packages flow through the same `validate_package_path` owner as both other
    // backings: Builder packages need an explicit builder group, Core packages stay below
    // `core/`, and flat, exact-root, case-variant and cross-origin claims are rejected.
    let mut registry = ExternalPackageRegistry::new();

    for (path, origin) in [
        ("@core/test/toolkit", PackageOrigin::Core),
        ("@builder/game/input", PackageOrigin::Builder),
    ] {
        let id = registry
            .register_host_package(path, origin)
            .expect("valid host package path should register");
        let package = registry
            .get_package_by_id(id)
            .expect("registered host package should be retrievable");
        assert_eq!(package.metadata.origin, origin, "{path}");
        assert_eq!(
            package.metadata.backing,
            crate::builder_surface::package_metadata::PackageBacking::HostBinding,
            "{path}: host packages must retain HostBinding backing"
        );
    }

    for (path, origin, expected) in [
        (
            "@input",
            PackageOrigin::Builder,
            "must register below the 'builder' namespace root",
        ),
        (
            "@builder",
            PackageOrigin::Builder,
            "is a reserved namespace root, not an importable package",
        ),
        (
            "@core",
            PackageOrigin::Core,
            "is a reserved namespace root, not an importable package",
        ),
        (
            "@core/game",
            PackageOrigin::Builder,
            "is reserved for official Core packages",
        ),
        (
            "@builder/game/input",
            PackageOrigin::Core,
            "must register below the 'core' namespace root",
        ),
        (
            "@core/Game",
            PackageOrigin::Builder,
            "is reserved for official Core packages",
        ),
    ] {
        let message = invalid_definition_message(
            registry
                .register_host_package(path, origin)
                .expect_err(&format!("{path} must be rejected for {origin:?}")),
        );
        assert!(
            message.contains(expected),
            "{path} ({origin:?}): expected '{expected}' in {message}"
        );
    }
}

#[test]
fn external_registration_rejects_overlapping_binding_and_host_packages() {
    #[derive(Clone, Copy)]
    enum Kind {
        Binding,
        Host,
    }

    fn register(
        registry: &mut ExternalPackageRegistry,
        kind: Kind,
        path: &str,
    ) -> Result<(), ExternalRegistrationError> {
        match kind {
            Kind::Binding => registry
                .register_package(path, PackageOrigin::Builder)
                .map(|_| ()),
            Kind::Host => registry
                .register_host_package(path, PackageOrigin::Builder)
                .map(|_| ()),
        }
    }

    for (case, first_kind, first_path, second_kind, second_path) in [
        (
            "host parent then host child",
            Kind::Host,
            "@builder/game/input",
            Kind::Host,
            "@builder/game/input/keyboard",
        ),
        (
            "host child then host parent",
            Kind::Host,
            "@builder/game/input/keyboard",
            Kind::Host,
            "@builder/game/input",
        ),
        (
            "binding parent then binding child",
            Kind::Binding,
            "@builder/game/input",
            Kind::Binding,
            "@builder/game/input/keyboard",
        ),
        (
            "binding child then binding parent",
            Kind::Binding,
            "@builder/game/input/keyboard",
            Kind::Binding,
            "@builder/game/input",
        ),
        (
            "binding parent then host child",
            Kind::Binding,
            "@builder/game/input",
            Kind::Host,
            "@builder/game/input/keyboard",
        ),
        (
            "host child then binding parent",
            Kind::Host,
            "@builder/game/input/keyboard",
            Kind::Binding,
            "@builder/game/input",
        ),
        (
            "host parent then binding child",
            Kind::Host,
            "@builder/game/input",
            Kind::Binding,
            "@builder/game/input/keyboard",
        ),
        (
            "binding then host at one path",
            Kind::Binding,
            "@builder/game/input",
            Kind::Host,
            "@builder/game/input",
        ),
        (
            "host then binding at one path",
            Kind::Host,
            "@builder/game/input",
            Kind::Binding,
            "@builder/game/input",
        ),
        (
            "case-variant host parent then binding child",
            Kind::Host,
            "@builder/game/Input",
            Kind::Binding,
            "@builder/game/input/keyboard",
        ),
        (
            "case-variant binding child then host parent",
            Kind::Binding,
            "@builder/game/input/keyboard",
            Kind::Host,
            "@builder/game/Input",
        ),
    ] {
        let mut registry = ExternalPackageRegistry::new();
        register(&mut registry, first_kind, first_path)
            .unwrap_or_else(|error| panic!("{case}: first registration failed: {error:?}"));
        let error = register(&mut registry, second_kind, second_path).expect_err(&format!(
            "{case}: overlapping registration must be rejected"
        ));
        assert!(
            matches!(error, ExternalRegistrationError::Infrastructure(_)),
            "{case}: overlap should keep the registry collision lane: {error:?}"
        );
    }

    // Siblings sharing a prefix without a path boundary remain legal in either order.
    let mut registry = ExternalPackageRegistry::new();
    register(&mut registry, Kind::Host, "@builder/game/input")
        .expect("host sibling should register");
    register(&mut registry, Kind::Binding, "@builder/game/input_extra")
        .expect("a sibling that only shares a textual prefix must register");
}

#[test]
fn register_package_always_produces_binding_backed_metadata() {
    let mut registry = ExternalPackageRegistry::new();

    let id = registry
        .register_package(
            "@builder/test/binding-only",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package should register");

    let package = registry
        .get_package_by_id(id)
        .expect("registered package should be retrievable by ID");

    assert_eq!(
        package.metadata.backing,
        crate::builder_surface::package_metadata::PackageBacking::ExternalBinding,
        "register_package must always produce ExternalBinding backing"
    );
    assert_eq!(
        package.metadata.origin,
        crate::builder_surface::PackageOrigin::Builder,
        "register_package must preserve the supplied origin"
    );
}

// ---------------------------------------------------------------------------
//  Reverse lookup: ExternalTypeId -> owned stable package/symbol path
// ---------------------------------------------------------------------------

/// Verifies the O(1) reverse lookup from `ExternalTypeId` to the owned stable package path and
/// structured symbol path for the built-in `io.input.Input` type.
///
/// WHAT: `IO_INPUT_EXTERNAL_TYPE_ID` resolves to `@core/io` and the structured path
/// `input.Input`, never exposing `ExternalPackageId` or `ExternalTypeId` in the returned
/// identity.
/// WHY: canonical binding-backed type identity embeds the owned package path and symbol path,
/// not build-local IDs.
#[test]
fn reverse_lookup_resolves_builtin_external_type_to_owned_identity() {
    let registry = ExternalPackageRegistry::new();

    let (package, symbol_path) = registry
        .resolve_type_package_and_symbol_path(IO_INPUT_EXTERNAL_TYPE_ID)
        .expect("io.input.Input must resolve to its stable identity");

    assert_eq!(package.name(), "@core/io");
    assert_eq!(
        package.origin(),
        crate::builder_surface::PackageOrigin::Core
    );
    assert_eq!(
        symbol_path.display_text(),
        "input.Input",
        "the structured symbol path must preserve namespace components"
    );
}

/// Verifies that a dynamically registered external type populates the reverse lookup through the
/// single registration path.
#[test]
fn reverse_lookup_resolves_dynamically_registered_external_type() {
    let mut registry = ExternalPackageRegistry::default();
    let package_id = registry
        .register_package(
            "@builder/test/canvas",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package should register");

    let path = ExternalSymbolPath::from_components(vec!["render".to_owned(), "Context".to_owned()]);
    registry
        .register_type_at_path(
            package_id,
            path,
            ExternalTypeId(42),
            ExternalTypeDef {
                name: "Context".to_owned(),
                package_id,
                abi_type: ExternalAbiType::Handle,
            },
        )
        .expect("test type should register at a structured path");

    let (package, symbol_path) = registry
        .resolve_type_package_and_symbol_path(ExternalTypeId(42))
        .expect("dynamically registered type must resolve through the reverse lookup");

    assert_eq!(package.name(), "@builder/test/canvas");
    assert_eq!(
        package.origin(),
        crate::builder_surface::PackageOrigin::Builder
    );
    assert_eq!(symbol_path.display_text(), "render.Context");
}

/// Verifies that an unregistered `ExternalTypeId` returns `None` from the reverse lookup rather
/// than panicking or inventing an identity.
#[test]
fn reverse_lookup_returns_none_for_unregistered_external_type() {
    let registry = ExternalPackageRegistry::new();
    assert!(
        registry
            .resolve_type_package_and_symbol_path(ExternalTypeId(9999))
            .is_none(),
        "an unregistered ExternalTypeId must not resolve to a stable identity"
    );
}

/// Verifies that cloning the registry preserves the type reverse lookup so a cloned registry
/// remains self-consistent.
#[test]
fn clone_preserves_type_reverse_lookup() {
    let mut registry = ExternalPackageRegistry::default();
    let package_id = registry
        .register_package(
            "@builder/test/clone",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package should register");
    registry
        .register_type_in_package(
            package_id,
            ExternalTypeId(7),
            ExternalTypeDef {
                name: "Handle".to_owned(),
                package_id,
                abi_type: ExternalAbiType::Handle,
            },
        )
        .expect("test type should register");

    let cloned = registry.clone();
    let (package, symbol_path) = cloned
        .resolve_type_package_and_symbol_path(ExternalTypeId(7))
        .expect("cloned registry must preserve the type reverse lookup");

    assert_eq!(package.name(), "@builder/test/clone");
    assert_eq!(symbol_path.display_text(), "Handle");
}

/// Verifies that duplicate type registration at the same path remains an `InfrastructureFailure`, so the
/// reverse lookup never observes inconsistent state.
#[test]
fn duplicate_type_registration_remains_infrastructure_failure() {
    let mut registry = ExternalPackageRegistry::default();
    let package_id = registry
        .register_package(
            "@builder/test/dup",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package should register");

    let first = registry.register_type_in_package(
        package_id,
        ExternalTypeId(1),
        ExternalTypeDef {
            name: "Thing".to_owned(),
            package_id,
            abi_type: ExternalAbiType::Handle,
        },
    );
    assert!(first.is_ok(), "first registration should succeed");

    let second = registry.register_type_in_package(
        package_id,
        ExternalTypeId(2),
        ExternalTypeDef {
            name: "Thing".to_owned(),
            package_id,
            abi_type: ExternalAbiType::Handle,
        },
    );
    assert!(
        matches!(second, Err(ExternalRegistrationError::Infrastructure(_))),
        "duplicate type registration at the same path must remain an InfrastructureFailure"
    );
}

/// Verifies that reusing one `ExternalTypeId` at a second distinct path is an `InfrastructureFailure` and
/// leaves the original reverse identity intact. The duplicate is rejected before any registry
/// state mutates, so the first registration's package path and symbol path survive unchanged.
#[test]
fn duplicate_external_type_id_at_distinct_path_is_rejected_and_preserves_original_identity() {
    let mut registry = ExternalPackageRegistry::default();
    let package_id = registry
        .register_package(
            "@builder/test/reuse",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package should register");

    let first_path =
        ExternalSymbolPath::from_components(vec!["shapes".to_owned(), "Origin".to_owned()]);
    registry
        .register_type_at_path(
            package_id,
            first_path,
            ExternalTypeId(11),
            ExternalTypeDef {
                name: "Origin".to_owned(),
                package_id,
                abi_type: ExternalAbiType::Handle,
            },
        )
        .expect("first type registration should succeed");

    // Reuse the same ExternalTypeId at a different path in the same package.
    let second_path =
        ExternalSymbolPath::from_components(vec!["render".to_owned(), "Duplicate".to_owned()]);
    let duplicate = registry.register_type_at_path(
        package_id,
        second_path,
        ExternalTypeId(11),
        ExternalTypeDef {
            name: "Duplicate".to_owned(),
            package_id,
            abi_type: ExternalAbiType::Handle,
        },
    );
    assert!(
        matches!(duplicate, Err(ExternalRegistrationError::Infrastructure(_))),
        "reusing an ExternalTypeId at a second path must be an InfrastructureFailure"
    );

    // The original reverse identity must remain intact after the failed duplicate.
    let (package, symbol_path) = registry
        .resolve_type_package_and_symbol_path(ExternalTypeId(11))
        .expect("the original reverse identity must survive the failed duplicate");
    assert_eq!(package.name(), "@builder/test/reuse");
    assert_eq!(
        symbol_path.display_text(),
        "shapes.Origin",
        "the original symbol path must not be overwritten by the failed duplicate"
    );

    // The second path must not resolve to any registered type identity.
    assert!(
        registry
            .resolve_type_package_and_symbol_path(ExternalTypeId(12))
            .is_none(),
        "no new ExternalTypeId should have been created by the rejected duplicate"
    );
}

/// Verifies that reusing one `ExternalTypeId` across two distinct packages is an `InfrastructureFailure`
/// and preserves the first package's reverse identity.
#[test]
fn duplicate_external_type_id_across_distinct_packages_is_rejected() {
    let mut registry = ExternalPackageRegistry::default();
    let alpha_id = registry
        .register_package(
            "@builder/test/alpha",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("alpha package should register");
    let beta_id = registry
        .register_package(
            "@builder/test/beta",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("beta package should register");

    registry
        .register_type_in_package(
            alpha_id,
            ExternalTypeId(5),
            ExternalTypeDef {
                name: "Handle".to_owned(),
                package_id: alpha_id,
                abi_type: ExternalAbiType::Handle,
            },
        )
        .expect("alpha type registration should succeed");

    let duplicate = registry.register_type_in_package(
        beta_id,
        ExternalTypeId(5),
        ExternalTypeDef {
            name: "Handle".to_owned(),
            package_id: beta_id,
            abi_type: ExternalAbiType::Handle,
        },
    );
    assert!(
        matches!(duplicate, Err(ExternalRegistrationError::Infrastructure(_))),
        "reusing an ExternalTypeId in a second package must be an InfrastructureFailure"
    );

    let (package, symbol_path) = registry
        .resolve_type_package_and_symbol_path(ExternalTypeId(5))
        .expect("the original alpha reverse identity must survive the failed duplicate");
    assert_eq!(package.name(), "@builder/test/alpha");
    assert_eq!(symbol_path.display_text(), "Handle");
}

#[test]
fn copying_a_callable_cannot_transfer_its_authority_even_at_the_original_path() {
    let mut official = ExternalPackageRegistry::default();
    crate::builder_surface::core_packages::register_core_math_package(&mut official);
    for name in ["sin", "fast_hypot"] {
        let (id, original) = official
            .resolve_package_function("@core/math", name)
            .unwrap();
        assert_copy_requires_authority(id, original);
    }
}

fn assert_copy_requires_authority(id: ExternalFunctionId, original: &ExternalFunctionDef) {
    for (path, origin) in [
        ("@core/math", PackageOrigin::Core),
        ("@builder/math", PackageOrigin::Builder),
        ("@dependency/math", PackageOrigin::Dependency),
        ("@local/math", PackageOrigin::ProjectLocal),
    ] {
        let mut registry = ExternalPackageRegistry::default();
        let package = registry.register_package(path, origin).unwrap();
        for replacement in [false, true] {
            let mut copy = original.clone();
            // Isolate numeric authority from the independent Core suspension policy.
            copy.suspension = ExternalSuspension::Unknown;
            if replacement {
                copy.lowerings.js = Some(ExternalJsLowering::InlineExpression("#0".to_owned()));
            }
            assert!(matches!(
                registry.register_function_in_package(package, id, copy),
                Err(ExternalRegistrationError::Infrastructure(_))
            ));
            assert!(registry.get_function_by_id(id).is_none());
        }

        let mut unknown = original.clone();
        unknown.numeric_contract = ExternalNumericContract::Unknown;
        unknown.suspension = ExternalSuspension::Unknown;
        registry
            .register_function_in_package(package, id, unknown)
            .unwrap();
        assert_eq!(
            registry.get_function_by_id(id).unwrap().numeric_contract,
            ExternalNumericContract::Unknown
        );
    }
}

#[test]
fn official_registration_keeps_each_members_numeric_facts_independent() {
    use crate::compiler_frontend::external_packages::trusted_numeric_contract;

    let mut registry = ExternalPackageRegistry::default();
    let package = registry
        .register_package("@core/test", PackageOrigin::Core)
        .unwrap();
    for (name, contract) in [
        ("total", trusted_numeric_contract(false, false, false)),
        ("fast", trusted_numeric_contract(true, false, false)),
        ("trap", trusted_numeric_contract(false, true, false)),
        ("fail", trusted_numeric_contract(false, false, true)),
        ("all", trusted_numeric_contract(true, true, true)),
        ("unknown", ExternalNumericContract::Unknown),
    ] {
        let mut function = empty_void_function(name);
        function.numeric_contract = contract;
        if matches!(name, "fail" | "all") {
            function.return_contract =
                external_returns(Vec::new(), Some(ExternalSignatureType::BuiltinError));
        }
        registry
            .register_official_function(TEST_BINDING, package, None, function)
            .unwrap();
        let (_, stored) = registry
            .resolve_package_function("@core/test", name)
            .unwrap();
        assert_eq!(stored.numeric_contract, contract);
        assert_eq!(stored.suspension, ExternalSuspension::Unknown);
    }
}

#[test]
fn official_registration_rejects_replaceable_adapters_and_missing_error_channels() {
    use crate::compiler_frontend::external_packages::trusted_numeric_contract;

    let mut registry = ExternalPackageRegistry::default();
    crate::builder_surface::core_packages::register_core_math_package(&mut registry);
    let (_, original) = registry
        .resolve_package_function("@core/math", "sin")
        .unwrap();
    let mut function = original.clone();
    let package = registry
        .register_package("@core/test", PackageOrigin::Core)
        .unwrap();
    let host = registry
        .register_host_package("@core/host", PackageOrigin::Core)
        .unwrap();
    assert!(matches!(
        registry.register_official_function(TEST_BINDING, host, None, function.clone()),
        Err(ExternalRegistrationError::Infrastructure(_))
    ));
    let mut module = function.clone();
    module.lowerings.js = Some(ExternalJsLowering::ExternalModuleExport {
        export_name: "sin".to_owned(),
    });
    assert!(matches!(
        registry.register_official_function(TEST_BINDING, package, None, module),
        Err(ExternalRegistrationError::Infrastructure(_))
    ));
    function.numeric_contract = trusted_numeric_contract(false, false, true);
    assert!(matches!(
        registry.register_official_function(TEST_BINDING, package, None, function),
        Err(ExternalRegistrationError::Infrastructure(_))
    ));
}

#[test]
fn core_math_registers_ordinary_and_fast_f64_contracts() {
    use crate::compiler_frontend::external_packages::trusted_numeric_contract;

    let mut registry = ExternalPackageRegistry::default();
    crate::builder_surface::core_packages::register_core_math_package(&mut registry);

    let (fast_hypot, fast_definition) = registry
        .resolve_package_function("@core/math", "fast_hypot")
        .expect("Core Math must register fast_hypot");
    let float = ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::F64));
    assert_eq!(
        fast_definition.numeric_contract,
        trusted_numeric_contract(true, true, false)
    );
    assert_eq!(fast_definition.parameters.len(), 2);
    for parameter in &fast_definition.parameters {
        assert_eq!(parameter.language_type, float);
        assert_eq!(parameter.access_kind, ExternalAccessKind::Shared);
    }

    let mut ordinary_count = 0;
    for (id, definition) in registry.functions() {
        if registry.scalar_limits(id).is_some() {
            continue; // The numeric declarations have their own fault and provenance contracts.
        }
        for parameter in &definition.parameters {
            assert_eq!(parameter.language_type, float);
            assert_eq!(parameter.access_kind, ExternalAccessKind::Shared);
        }
        if id != fast_hypot {
            assert_eq!(
                definition.numeric_contract,
                trusted_numeric_contract(false, false, false),
                "Core Math `{}` must certify ordinary semantics, no trap and no error channel",
                definition.name
            );
            ordinary_count += 1;
        }
        let returns = ordinary_returns(definition);
        assert_eq!(returns.success.len(), 1);
        assert!(returns.error.is_none());
        assert_eq!(returns.success[0].value_type, float);
        assert_eq!(returns.success[0].alias, ExternalReturnAlias::Fresh);
    }
    assert_eq!(ordinary_count, 27);
}

#[test]
fn core_io_registers_total_reads_and_a_fallible_open() {
    use crate::compiler_frontend::external_packages::trusted_numeric_contract;

    let mut registry = ExternalPackageRegistry::default();
    crate::builder_surface::core_packages::register_core_io_package(&mut registry);

    let contract = |id: ExternalFunctionId| {
        registry
            .get_function_by_id(id)
            .unwrap_or_else(|| panic!("{id:?} must be registered"))
            .numeric_contract
    };
    for id in [
        ExternalFunctionId::IoPrint,
        ExternalFunctionId::IoLine,
        ExternalFunctionId::IoDebug,
        ExternalFunctionId::IoWarn,
        ExternalFunctionId::IoError,
        ExternalFunctionId::IoInputUpdate,
        ExternalFunctionId::IoInputClose,
        ExternalFunctionId::IoInputKeyDown,
        ExternalFunctionId::IoInputPointerX,
        ExternalFunctionId::IoInputLastKeyPressed,
    ] {
        assert_eq!(
            contract(id),
            trusted_numeric_contract(false, false, false),
            "{id:?} must be a trusted total callable"
        );
    }
    assert_eq!(
        contract(ExternalFunctionId::IoInputNew),
        trusted_numeric_contract(false, false, true),
        "input.new must certify its recoverable unsupported-host error"
    );
    assert!(
        registry
            .get_function_by_id(ExternalFunctionId::IoInputNew)
            .expect("input.new must be registered")
            .return_contract
            .is_fallible(),
        "the trusted may_fail claim needs the registered fallible return contract"
    );
}

#[test]
fn suspension_facts_require_both_official_registration_and_core_origin() {
    let definition = |suspension| ExternalFunctionDef {
        name: "poll".to_owned(),
        parameters: Vec::new(),
        return_contract: external_returns(
            external_success_returns(ExternalAbiType::Void, ExternalReturnAlias::Fresh),
            None,
        ),
        const_eval: None,
        numeric_contract: ExternalNumericContract::Unknown,
        suspension,
        lowerings: ExternalFunctionLowerings::default(),
    };
    let register = |origin, suspension, official| {
        let mut registry = ExternalPackageRegistry::default();
        let path = match origin {
            PackageOrigin::Core => "@core/test/suspension",
            _ => "@builder/test/suspension",
        };
        let package = registry
            .register_package(path, origin)
            .expect("test package should register");
        if official {
            registry
                .register_official_function(TEST_BINDING, package, None, definition(suspension))
                .map(|_| ())
        } else {
            registry.register_function_in_package(
                package,
                ExternalFunctionId::Synthetic(9_100),
                definition(suspension),
            )
        }
    };

    for suspension in [ExternalSuspension::Never, ExternalSuspension::Possible] {
        for (origin, official) in [
            (PackageOrigin::Builder, false),
            (PackageOrigin::Builder, true),
            (PackageOrigin::Core, false),
        ] {
            assert!(
                matches!(
                    register(origin, suspension, official),
                    Err(ExternalRegistrationError::Infrastructure(_))
                ),
                "{suspension:?} for {origin:?}, official={official}"
            );
        }
        assert!(register(PackageOrigin::Core, suspension, true).is_ok());
    }
    assert!(register(PackageOrigin::Builder, ExternalSuspension::Unknown, false).is_ok());
}
