//! Focused publication-invariant tests for completed public semantic interfaces.
//!
//! WHAT: verifies that malformed successful surfaces fail before provider publication when a
//! binding lacks its declaration, declaration categories disagree, concrete free or receiver
//! summaries are missing, or a generic declaration carries an impossible concrete summary. Local
//! reusable evidence is judged before closure; evidence that joins a provider trait waits for it.
//! WHY: consumers treat a successful provider interface as trusted compiler-owned input, so
//! these failures belong at the publication boundary rather than in source dependency diagnostics.

use super::super::model::{
    ConcreteCallSummaryRecord, PublicBindingExport, PublicCallableReturnContract,
    PublicEvidenceOwnership, PublicEvidenceRecord, PublicEvidenceRequirementMapping,
    PublicFieldTypeSlot, PublicFunctionSemantics, PublicParameterTypeSlot, PublicReturnTypeSlot,
    PublicTraitReceiverAccess, PublicTraitRequirementSurface, PublicTraitReturnContract,
};
use super::super::{
    LocalPublicInterface, PublicCustomSemantics, PublicDeclarationRecord,
    PublicDeclarationSemantics, PublicFunctionCategory, PublicGenericTemplateDescriptor,
    PublicInterfaceDraft, PublicReceiverMethodCategory, PublicReceiverMethodSemantics,
    PublicSemanticInterface, PublicTraitSemantics, SourceProviderDependency,
    SourceProviderDependencySet,
};
use super::test_support::{module_origin, struct_origin};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalCoreTraitIdentity, CanonicalEvidenceIdentity,
    CanonicalTraitIdentity, CanonicalTypeIdentity, ExportedGenericParameterIdentity,
    ExternalOpaqueTypeIdentity, GenericDeclarationOrigin, ModulePrivateNominalIdentity,
    StableTraitRequirementIdentity,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::external_packages::{
    CanonicalBindingSymbolIdentity, ExternalAbiType, ExternalNumericContract,
    ExternalPackageRegistry, ExternalSuspension, ExternalSymbolCategory, ExternalSymbolId,
    ExternalSymbolPath, ExternalTypeDef, ExternalTypeId,
};
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, CellPost, Coverage, EntryPort, ExportPort, ObjectRef, OpaqueClause,
    OpaqueDestination, OpaqueSources, OutputPort, PathAccess, PortId, Post, ScalarSource,
    SupportId, TypedCallAllocationFacts, ValueRef, ValueSource,
    lane::{Component, Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{
    CallField, CallResultPath, FunctionReturnAliasSummary, PublicCallMutationEffect,
    PublicCallParameterAccess, PublicCallParameterSummary, PublicCallSummary,
};
use crate::compiler_frontend::semantic_identity::{
    ExportBinding, ModuleRootRole, OriginDeclarationId, OriginFunctionId, OriginTraitId,
    OriginTypeCategory, OriginTypeId, PublicExportRoute, StableModuleOriginIdentity,
    StablePackageIdentity,
};
use crate::compiler_frontend::source::SourceId;
use crate::compiler_frontend::symbols::identity::DependencyShellId;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

fn empty_summary() -> PublicCallSummary {
    PublicCallSummary {
        parameters: Vec::new(),
        return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            success: Lane::Returning(Product::default()),
            ..Default::default()
        })),
        escapes_builtin_failure: false,
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: false,
        may_suspend: false,
    }
}

fn returning_post(post: Post) -> Lane {
    Lane::Returning(
        Product::new(vec![Component {
            support: SupportId(0),
            alternatives: vec![post],
        }])
        .unwrap(),
    )
}

fn value(source: ValueSource) -> ValueRef {
    ValueRef {
        source,
        access: PathAccess {
            restriction: None,
            derived_from: None,
        },
        dependencies: Vec::new(),
    }
}

fn result_object() -> ObjectRef {
    ObjectRef::Exact(ExportPort::Result(CallResultPath {
        slot: 0,
        path: Vec::new(),
    }))
}

fn shared_summary(parameter_count: usize) -> PublicCallSummary {
    PublicCallSummary {
        parameters: (0..parameter_count)
            .map(|_| PublicCallParameterSummary {
                access: PublicCallParameterAccess::Shared,
                mutation: PublicCallMutationEffect::NoWrite,
            })
            .collect(),
        ..empty_summary()
    }
}

fn source_trait_origin(name: &str) -> OriginTraitId {
    OriginTraitId::new(module_origin(), name.to_owned())
}

fn evidence_interface(requirement_names: &[&str]) -> PublicSemanticInterface {
    let target_origin = struct_origin("Widget");
    let trait_origin = source_trait_origin("DISPLAY_TEXT");
    let trait_identity = CanonicalTraitIdentity::Source(trait_origin.clone());

    let mut methods = Vec::new();
    let mut mappings = Vec::new();
    let mut summaries = Vec::new();
    for requirement_name in requirement_names {
        let method_origin = OriginFunctionId::new_receiver(
            module_origin(),
            (*requirement_name).to_owned(),
            target_origin.clone(),
        );
        methods.push(PublicReceiverMethodSemantics {
            constraints: Default::default(),
            evaluation: CallableEvaluation::Runtime,
            method_origin: method_origin.clone(),
            category: PublicReceiverMethodCategory::ConcreteLocal,
            parameters: vec![PublicParameterTypeSlot {
                default_sites: Default::default(),
                name: Some("this".to_owned()),
                type_identity: CanonicalTypeIdentity::SourceNominal(target_origin.clone()),
                access: PublicCallParameterAccess::Shared,
                folded_default: None,
                callback: None,
            }],
            return_contract: PublicCallableReturnContract::Returns {
                success: Vec::new(),
                error: None,
            },
        });
        mappings.push(PublicEvidenceRequirementMapping {
            requirement_identity: StableTraitRequirementIdentity::new(
                trait_identity.clone(),
                (*requirement_name).to_owned(),
            ),
            method_origin: method_origin.clone(),
        });
        summaries.push(ConcreteCallSummaryRecord {
            origin: method_origin,
            summary: shared_summary(1),
        });
    }

    PublicSemanticInterface {
        module_origin: module_origin(),
        export_bindings: Vec::new(),
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![
            PublicDeclarationRecord {
                origin: OriginDeclarationId::Type(target_origin.clone()),
                synthetic_interface_provenance: Default::default(),
                semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
                    generic_parameters: Vec::new(),
                    fields: Vec::new(),
                    variants: Vec::new(),
                    receiver_methods: methods,
                }),
            },
            PublicDeclarationRecord {
                origin: OriginDeclarationId::Trait(trait_origin),
                synthetic_interface_provenance: Default::default(),
                semantics: PublicDeclarationSemantics::Trait(PublicTraitSemantics {
                    requirements: requirement_names
                        .iter()
                        .map(|name| PublicTraitRequirementSurface {
                            constraints: Default::default(),
                            name: (*name).to_owned(),
                            receiver_access: PublicTraitReceiverAccess::Immutable,
                            parameters: Vec::new(),
                            return_contract: PublicTraitReturnContract::Returns {
                                success: Vec::new(),
                                error: None,
                            },
                        })
                        .collect(),
                    incompatibilities: Vec::new(),
                }),
            },
        ],
        reusable_evidence: vec![PublicEvidenceRecord {
            identity: CanonicalEvidenceIdentity::new(
                CanonicalTypeIdentity::SourceNominal(target_origin),
                trait_identity,
            ),
            ownership: PublicEvidenceOwnership::SourceCanonical,
            requirement_mappings: mappings,
        }],
        concrete_call_summaries: summaries,
        ordered_call_descriptors: Vec::new(),
    }
}

fn function_record(
    origin: OriginFunctionId,
    category: PublicFunctionCategory,
) -> PublicDeclarationRecord {
    PublicDeclarationRecord {
        origin: OriginDeclarationId::Function(origin),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Function(PublicFunctionSemantics {
            constraints: Default::default(),
            evaluation: CallableEvaluation::Runtime,
            category,
            parameters: Vec::new(),
            return_contract: PublicCallableReturnContract::Returns {
                success: Vec::new(),
                error: None,
            },
        }),
    }
}

fn local_interface(
    bindings: Vec<ExportBinding>,
    declarations: Vec<PublicDeclarationRecord>,
    concrete_call_summaries: Vec<ConcreteCallSummaryRecord>,
) -> LocalPublicInterface {
    LocalPublicInterface {
        draft: PublicInterfaceDraft {
            module_origin: module_origin(),
            export_bindings: bindings,
            export_diagnostic_provenance: Vec::new(),
            binding_exports: Vec::new(),
            declarations,
            reusable_evidence: Vec::new(),
        },
        concrete_call_summaries,
        ordered_call_descriptors: Vec::new(),
    }
}

fn provider_module_origin() -> StableModuleOriginIdentity {
    StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("test-project"),
        "provider".to_owned(),
        ModuleRootRole::Normal,
    )
}

fn binding_interface(target: CanonicalBindingSymbolIdentity) -> PublicSemanticInterface {
    PublicSemanticInterface {
        module_origin: module_origin(),
        export_bindings: Vec::new(),
        export_diagnostic_provenance: Vec::new(),
        binding_exports: vec![PublicBindingExport {
            exporting_module: module_origin(),
            route: PublicExportRoute::ROOT,
            public_name: "binding".to_owned(),
            target,
        }],
        declarations: Vec::new(),
        reusable_evidence: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    }
}

const UNCLASSIFIED_FUNCTION: ExternalSymbolCategory = ExternalSymbolCategory::Function {
    numeric_contract: ExternalNumericContract::Unknown,
    suspension: ExternalSuspension::Unknown,
};

#[test]
fn a_reexport_cannot_rebind_to_a_same_signature_replacement_without_its_evidence() {
    let mut provider = ExternalPackageRegistry::default();
    crate::builder_surface::core_packages::register_core_math_package(&mut provider);
    let (id, original) = provider
        .resolve_package_function("@core/math", "sin")
        .unwrap();
    let symbol = ExternalSymbolId::Function(id);
    let published = binding_interface(provider.canonical_symbol_identity(symbol).unwrap());
    published
        .validate_binding_targets(&provider.clone())
        .unwrap();

    for remove_numeric in [true, false] {
        let mut consumer = ExternalPackageRegistry::default();
        let package = consumer
            .register_package("@core/math", crate::builder_surface::PackageOrigin::Core)
            .unwrap();
        let mut copy = original.clone();
        if remove_numeric {
            copy.numeric_contract = ExternalNumericContract::Unknown;
        } else {
            copy.suspension = ExternalSuspension::Unknown;
        }
        consumer
            .register_official_function(
                crate::builder_surface::core_packages::TEST_BINDING,
                package,
                Some((id, ExternalSymbolPath::from_single("sin"))),
                copy,
            )
            .unwrap();
        let replacement = binding_interface(consumer.canonical_symbol_identity(symbol).unwrap());
        assert_ne!(published, replacement);
        assert!(published.validate_binding_targets(&consumer).is_err());
        assert!(replacement.validate_binding_targets(&provider).is_err());
    }
}

#[test]
fn binding_export_duplicates_are_scoped_to_the_route() {
    let target = CanonicalBindingSymbolIdentity {
        package: StablePackageIdentity::binding(
            crate::builder_surface::PackageOrigin::Core,
            "@core/math",
        ),
        symbol_path: ExternalSymbolPath::from_single("sin"),
        category: UNCLASSIFIED_FUNCTION,
    };
    let mut interface = binding_interface(target);
    let forms = PublicExportRoute::from_canonical_spelling("forms".to_owned());
    interface.binding_exports.push(PublicBindingExport {
        exporting_module: module_origin(),
        route: forms.clone(),
        public_name: "binding".to_owned(),
        target: CanonicalBindingSymbolIdentity {
            package: StablePackageIdentity::binding(
                crate::builder_surface::PackageOrigin::Core,
                "@core/math",
            ),
            symbol_path: ExternalSymbolPath::from_single("cos"),
            category: UNCLASSIFIED_FUNCTION,
        },
    });
    interface
        .validate_for_publication()
        .expect("the same leaf in different routes is not a duplicate");

    interface.binding_exports.push(PublicBindingExport {
        exporting_module: module_origin(),
        route: forms,
        public_name: "binding".to_owned(),
        target: CanonicalBindingSymbolIdentity {
            package: StablePackageIdentity::binding(
                crate::builder_surface::PackageOrigin::Core,
                "@core/math",
            ),
            symbol_path: ExternalSymbolPath::from_single("tan"),
            category: UNCLASSIFIED_FUNCTION,
        },
    });
    let error = interface
        .validate_for_publication()
        .expect_err("one leaf cannot be published twice in the same route");
    assert!(
        error
            .message
            .contains("duplicate public export 'binding' in route 'forms'"),
        "unexpected publication error: {:?}",
        error
    );
}

#[test]
fn rejects_export_binding_without_declaration() {
    let origin = OriginFunctionId::new_free(module_origin(), "render".to_owned());
    let binding = ExportBinding::new(
        module_origin(),
        PublicExportRoute::ROOT,
        "render".to_owned(),
        OriginDeclarationId::Function(origin),
    );

    let error = PublicSemanticInterface::close_from_local(
        local_interface(vec![binding], Vec::new(), Vec::new()),
        &SourceProviderDependencySet::default(),
        &ExternalPackageRegistry::default(),
    )
    .expect_err("a successful interface cannot publish a dangling binding");

    assert!(error.message.contains("reachable declaration origin"));
}

#[test]
fn rejects_binding_export_owned_by_another_module() {
    let interface = PublicSemanticInterface {
        module_origin: module_origin(),
        export_bindings: Vec::new(),
        export_diagnostic_provenance: Vec::new(),
        binding_exports: vec![PublicBindingExport {
            exporting_module: provider_module_origin(),
            route: PublicExportRoute::ROOT,
            public_name: "sine".to_owned(),
            target: CanonicalBindingSymbolIdentity {
                package: StablePackageIdentity::binding(
                    crate::builder_surface::PackageOrigin::Core,
                    "@core/math",
                ),
                symbol_path: ExternalSymbolPath::from_single("sin"),
                category: UNCLASSIFIED_FUNCTION,
            },
        }],
        declarations: Vec::new(),
        reusable_evidence: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };

    let error = interface
        .validate_for_publication()
        .expect_err("a binding export must be owned by the publishing module");

    assert!(
        error
            .message
            .contains("binding export 'sine' belongs to module"),
        "unexpected publication error: {:?}",
        error
    );
}

#[test]
fn rejects_nonempty_unresolved_binding_target_before_publication() {
    let interface = binding_interface(CanonicalBindingSymbolIdentity {
        package: StablePackageIdentity::binding(
            crate::builder_surface::PackageOrigin::Core,
            "@core/missing",
        ),
        symbol_path: ExternalSymbolPath::from_single("present_but_unregistered"),
        category: UNCLASSIFIED_FUNCTION,
    });

    let error = interface
        .validate_binding_targets(&ExternalPackageRegistry::new())
        .expect_err("a nonempty but unresolved binding identity must not publish");

    assert!(error.message.contains("unresolved canonical target"));
}

#[test]
fn rejects_binding_target_with_wrong_symbol_category_on_consumer_admission() {
    let interface = binding_interface(CanonicalBindingSymbolIdentity {
        package: StablePackageIdentity::binding(
            crate::builder_surface::PackageOrigin::Core,
            "@core/io",
        ),
        symbol_path: ExternalSymbolPath::from_single("line"),
        category: ExternalSymbolCategory::Type,
    });
    let provider_dependencies = SourceProviderDependencySet::new(vec![SourceProviderDependency {
        kind: crate::compiler_frontend::public_interface::ProviderDependencyKind::Authored {
            shell: DependencyShellId::new(SourceId::from_index(0), 0),
            route: crate::compiler_frontend::semantic_identity::PublicExportRoute::ROOT,
        },
        interface: &interface,
    }])
    .expect("one authored provider should register");

    let error = provider_dependencies
        .validate_binding_targets(&ExternalPackageRegistry::new())
        .expect_err("a category mismatch in a trusted provider interface must fail admission");

    assert!(error.message.contains("unresolved canonical target"));
}

#[test]
fn rejects_nested_external_type_from_same_path_but_different_package_origin() {
    let mut registry = ExternalPackageRegistry::default();
    let package_id = registry
        .register_package(
            "@shared/api",
            crate::builder_surface::PackageOrigin::ProjectLocal,
        )
        .expect("consumer package should register");
    registry
        .register_type_in_package(
            package_id,
            ExternalTypeId(31),
            ExternalTypeDef {
                name: "Handle".to_owned(),
                package_id,
                abi_type: ExternalAbiType::Handle,
            },
        )
        .expect("consumer type should register");

    let external_identity = CanonicalTypeIdentity::ExternalOpaque(ExternalOpaqueTypeIdentity::new(
        StablePackageIdentity::binding(
            crate::builder_surface::PackageOrigin::Dependency,
            "@shared/api",
        ),
        ExternalSymbolPath::from_single("Handle"),
    ));
    let interface = PublicSemanticInterface {
        module_origin: module_origin(),
        export_bindings: Vec::new(),
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![PublicDeclarationRecord {
            origin: OriginDeclarationId::Type(struct_origin("Wrapper")),
            synthetic_interface_provenance: Default::default(),
            semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
                generic_parameters: Vec::new(),
                fields: vec![PublicFieldTypeSlot {
                    default_sites: Default::default(),
                    binding_span: None,
                    name: "handle".to_owned(),
                    type_identity: CanonicalTypeIdentity::Option(Box::new(external_identity)),
                    folded_default: None,
                }],
                variants: Vec::new(),
                receiver_methods: Vec::new(),
            }),
        }],
        reusable_evidence: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };

    let error = interface
        .validate_binding_targets(&registry)
        .expect_err("package origin must participate in nested opaque type identity");

    assert!(error.message.contains("unresolved canonical external type"));
}

#[test]
fn accepts_external_type_with_same_stable_identity_and_different_local_ids() {
    let mut registry = ExternalPackageRegistry::default();
    registry
        .register_package(
            "@builder/test/dummy/first",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("dummy package should shift local package allocation");
    let package_id = registry
        .register_package(
            "@builder/test/shared/api",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("consumer package should register");
    registry
        .register_type_in_package(
            package_id,
            ExternalTypeId(901),
            ExternalTypeDef {
                name: "Handle".to_owned(),
                package_id,
                abi_type: ExternalAbiType::Handle,
            },
        )
        .expect("consumer type should register with an unrelated local ID");

    let interface = PublicSemanticInterface {
        module_origin: module_origin(),
        export_bindings: Vec::new(),
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![PublicDeclarationRecord {
            origin: OriginDeclarationId::Function(OriginFunctionId::new_free(
                module_origin(),
                "open".to_owned(),
            )),
            synthetic_interface_provenance: Default::default(),
            semantics: PublicDeclarationSemantics::Function(PublicFunctionSemantics {
                constraints: Default::default(),
                evaluation: CallableEvaluation::Runtime,
                category: PublicFunctionCategory::GenericTemplate(
                    PublicGenericTemplateDescriptor {
                        generic_parameters: Vec::new(),
                    },
                ),
                parameters: Vec::new(),
                return_contract: PublicCallableReturnContract::Returns {
                    success: vec![PublicReturnTypeSlot {
                        type_identity: CanonicalTypeIdentity::ExternalOpaque(
                            ExternalOpaqueTypeIdentity::new(
                                StablePackageIdentity::binding(
                                    crate::builder_surface::PackageOrigin::Builder,
                                    "@builder/test/shared/api",
                                ),
                                ExternalSymbolPath::from_single("Handle"),
                            ),
                        ),
                    }],
                    error: None,
                },
            }),
        }],
        reusable_evidence: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };

    interface
        .validate_binding_targets(&registry)
        .expect("stable package/type identity must not depend on consumer-local IDs");
}

#[test]
fn rejects_declaration_category_mismatch() {
    let origin = OriginFunctionId::new_free(module_origin(), "render".to_owned());
    let declaration = PublicDeclarationRecord {
        origin: OriginDeclarationId::Function(origin),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Trait(PublicTraitSemantics {
            requirements: Vec::new(),
            incompatibilities: Vec::new(),
        }),
    };

    let error = PublicSemanticInterface::close_from_local(
        local_interface(Vec::new(), vec![declaration], Vec::new()),
        &SourceProviderDependencySet::default(),
        &ExternalPackageRegistry::default(),
    )
    .expect_err("semantic category drift must fail publication");

    assert!(error.message.contains("disagrees with semantic category"));
}

#[test]
fn rejects_direct_private_nominal_before_interface_closure() {
    let origin = OriginFunctionId::new_free(module_origin(), "expose_private".to_owned());
    let declaration = PublicDeclarationRecord {
        origin: OriginDeclarationId::Function(origin),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Function(PublicFunctionSemantics {
            constraints: Default::default(),
            evaluation: CallableEvaluation::Runtime,
            category: PublicFunctionCategory::GenericTemplate(PublicGenericTemplateDescriptor {
                generic_parameters: Vec::new(),
            }),
            parameters: Vec::new(),
            return_contract: PublicCallableReturnContract::Returns {
                success: vec![PublicReturnTypeSlot {
                    type_identity: CanonicalTypeIdentity::ModulePrivateNominal(
                        ModulePrivateNominalIdentity::new(
                            module_origin(),
                            "Hidden".to_owned(),
                            OriginTypeCategory::Custom,
                        ),
                    ),
                }],
                error: None,
            },
        }),
    };

    let error = PublicSemanticInterface::close_from_local(
        local_interface(Vec::new(), vec![declaration], Vec::new()),
        &SourceProviderDependencySet::default(),
        &ExternalPackageRegistry::default(),
    )
    .expect_err("artefact-private nominals cannot enter provider closure");

    assert!(error.message.contains("artefact-private type identity"));
}

#[test]
fn rejects_nested_private_generic_instance_before_publication() {
    let private_instance = CanonicalTypeIdentity::ModulePrivateGenericInstance {
        base: ModulePrivateNominalIdentity::new(
            module_origin(),
            "HiddenBox".to_owned(),
            OriginTypeCategory::Custom,
        ),
        arguments: vec![CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
        )]
        .into_boxed_slice(),
    };
    let origin = OriginFunctionId::new_free(module_origin(), "expose_nested_private".to_owned());
    let interface = PublicSemanticInterface {
        module_origin: module_origin(),
        export_bindings: Vec::new(),
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![PublicDeclarationRecord {
            origin: OriginDeclarationId::Function(origin),
            synthetic_interface_provenance: Default::default(),
            semantics: PublicDeclarationSemantics::Function(PublicFunctionSemantics {
                constraints: Default::default(),
                evaluation: CallableEvaluation::Runtime,
                category: PublicFunctionCategory::GenericTemplate(
                    PublicGenericTemplateDescriptor {
                        generic_parameters: Vec::new(),
                    },
                ),
                parameters: Vec::new(),
                return_contract: PublicCallableReturnContract::Returns {
                    success: vec![PublicReturnTypeSlot {
                        type_identity: CanonicalTypeIdentity::Option(Box::new(private_instance)),
                    }],
                    error: None,
                },
            }),
        }],
        reusable_evidence: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };

    let error = interface
        .validate_for_publication()
        .expect_err("nested artefact-private instances cannot publish");

    assert!(error.message.contains("artefact-private type identity"));
}

#[test]
fn rejects_missing_concrete_free_function_summary() {
    let origin = OriginFunctionId::new_free(module_origin(), "render".to_owned());
    let declaration = function_record(origin, PublicFunctionCategory::ConcreteLocal);

    let error = PublicSemanticInterface::close_from_local(
        local_interface(Vec::new(), vec![declaration], Vec::new()),
        &SourceProviderDependencySet::default(),
        &ExternalPackageRegistry::default(),
    )
    .expect_err("each concrete callable needs exactly one summary");

    assert!(error.message.contains("missing concrete call summary"));
}

#[test]
fn rejects_concrete_summary_for_generic_template() {
    let origin = OriginFunctionId::new_free(module_origin(), "render".to_owned());
    let declaration = function_record(
        origin.clone(),
        PublicFunctionCategory::GenericTemplate(PublicGenericTemplateDescriptor {
            generic_parameters: Vec::new(),
        }),
    );
    let summary = ConcreteCallSummaryRecord {
        origin,
        summary: empty_summary(),
    };

    let error = PublicSemanticInterface::close_from_local(
        local_interface(Vec::new(), vec![declaration], vec![summary]),
        &SourceProviderDependencySet::default(),
        &ExternalPackageRegistry::default(),
    )
    .expect_err("generic base declarations cannot carry concrete summaries");

    assert!(error.message.contains("unexpected concrete call summary"));
}

#[test]
fn rejects_missing_concrete_receiver_summary() {
    let receiver_origin = struct_origin("Widget");
    let method_origin = OriginFunctionId::new_receiver(
        module_origin(),
        "render".to_owned(),
        receiver_origin.clone(),
    );
    let declaration = PublicDeclarationRecord {
        origin: OriginDeclarationId::Type(receiver_origin),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
            generic_parameters: Vec::new(),
            fields: Vec::new(),
            variants: Vec::new(),
            receiver_methods: vec![PublicReceiverMethodSemantics {
                constraints: Default::default(),
                evaluation: CallableEvaluation::Runtime,
                method_origin,
                category: PublicReceiverMethodCategory::ConcreteLocal,
                parameters: Vec::new(),
                return_contract: PublicCallableReturnContract::Returns {
                    success: Vec::new(),
                    error: None,
                },
            }],
        }),
    };

    let error = PublicSemanticInterface::close_from_local(
        local_interface(Vec::new(), vec![declaration], Vec::new()),
        &SourceProviderDependencySet::default(),
        &ExternalPackageRegistry::default(),
    )
    .expect_err("receiver surfaces require their concrete summary closure");

    assert!(error.message.contains("missing concrete call summary"));
}

#[test]
fn validates_const_receiver_contracts_without_runtime_summaries() {
    let mut interface = evidence_interface(&["value"]);
    interface.reusable_evidence.clear();
    interface.concrete_call_summaries.clear();
    let PublicDeclarationSemantics::Custom(target) = &mut interface.declarations[0].semantics
    else {
        panic!("expected the receiver fixture");
    };
    let method = &mut target.receiver_methods[0];
    method.evaluation = CallableEvaluation::Const;
    method.return_contract = PublicCallableReturnContract::Returns {
        success: vec![PublicReturnTypeSlot {
            type_identity: CanonicalTypeIdentity::string(),
        }],
        error: None,
    };
    interface
        .validate_for_publication()
        .expect("valid const receiver");

    let reject = |mutate: fn(&mut Vec<PublicReceiverMethodSemantics>), reason: &str| {
        let mut invalid = interface.clone();
        let PublicDeclarationSemantics::Custom(target) = &mut invalid.declarations[0].semantics
        else {
            unreachable!("receiver fixture");
        };
        mutate(&mut target.receiver_methods);
        for result in [
            invalid.validate_closure_input(),
            invalid.validate_for_publication(),
        ] {
            let error = result.expect_err("invalid const receiver must fail before import");
            assert!(error.message.contains(reason), "{}", error.message);
        }
    };
    reject(
        |methods| methods.push(methods[0].clone()),
        "duplicate receiver method",
    );
    reject(
        |methods| {
            methods[0].method_origin = OriginFunctionId::new_receiver(
                provider_module_origin(),
                "value".to_owned(),
                struct_origin("Widget"),
            );
        },
        "incompatible receiver",
    );
    reject(
        |methods| {
            let mut same_origin = methods[0].clone();
            same_origin.evaluation = CallableEvaluation::Runtime;
            methods.push(same_origin);
        },
        "duplicate receiver method",
    );
    reject(
        |methods| {
            methods[0].category =
                PublicReceiverMethodCategory::GenericTemplate(PublicGenericTemplateDescriptor {
                    generic_parameters: Vec::new(),
                })
        },
        "generic const receiver",
    );
    reject(
        |methods| methods[0].parameters.clear(),
        "receiver parameter",
    );
    reject(
        |methods| methods[0].parameters[0].type_identity = CanonicalTypeIdentity::string(),
        "receiver parameter",
    );
    reject(
        |methods| methods[0].parameters[0].access = PublicCallParameterAccess::Mutable,
        "shared value parameters",
    );
    reject(
        |methods| methods[0].return_contract = PublicCallableReturnContract::Never,
        "success results",
    );
    reject(
        |methods| {
            methods[0].return_contract = PublicCallableReturnContract::Returns {
                success: Vec::new(),
                error: None,
            }
        },
        "success results",
    );
    reject(
        |methods| {
            let PublicCallableReturnContract::Returns { error, .. } =
                &mut methods[0].return_contract
            else {
                unreachable!("fixture has ordinary results");
            };
            *error = Some(CanonicalTypeIdentity::string());
        },
        "success results",
    );
}

#[test]
fn validates_nested_generic_call_path_ordinals_against_the_closed_layout() {
    let envelope = struct_origin("Envelope");
    let parameter = ExportedGenericParameterIdentity::new(
        GenericDeclarationOrigin::nominal_type(envelope.clone()).unwrap(),
        0,
        "T".to_owned(),
    );
    let layout = PublicDeclarationRecord {
        origin: OriginDeclarationId::Type(envelope.clone()),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
            generic_parameters: vec![super::super::model::PublicGenericParameterSurface {
                identity: parameter.clone(),
                bounds: Vec::new(),
            }],
            fields: vec![PublicFieldTypeSlot {
                default_sites: Default::default(),
                binding_span: None,
                name: "payload".to_owned(),
                type_identity: CanonicalTypeIdentity::Option(Box::new(
                    CanonicalTypeIdentity::GenericParameter(parameter),
                )),
                folded_default: None,
            }],
            variants: Vec::new(),
            receiver_methods: Vec::new(),
        }),
    };
    let origin = OriginFunctionId::new_free(module_origin(), "unwrap_first".to_owned());
    let mut declaration = function_record(origin.clone(), PublicFunctionCategory::ConcreteLocal);
    let PublicDeclarationSemantics::Function(function) = &mut declaration.semantics else {
        unreachable!("function declaration fixture");
    };
    let string = CanonicalTypeIdentity::string();
    function.parameters.push(PublicParameterTypeSlot {
        default_sites: Default::default(),
        name: None,
        type_identity: CanonicalTypeIdentity::GenericInstance {
            base: envelope,
            arguments: Box::new([CanonicalTypeIdentity::Collection {
                element: Box::new(string.clone()),
                fixed_capacity: None,
            }]),
        },
        access: PublicCallParameterAccess::Shared,
        folded_default: None,
        callback: None,
    });
    function.return_contract = PublicCallableReturnContract::Returns {
        success: vec![PublicReturnTypeSlot {
            type_identity: string,
        }],
        error: None,
    };
    let make_summary = |path: Vec<_>| PublicCallSummary {
        return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            ports: vec![EntryPort::Value {
                parameter: 0,
                path: path.into_boxed_slice(),
            }],
            support_count: 1,
            success: returning_post(Post {
                results: vec![(
                    0,
                    value(ValueSource::Allocation(ObjectRef::Entry(PortId(0)))),
                )],
                ..Default::default()
            }),
            ..Default::default()
        })),
        ..shared_summary(1)
    };
    let mut interface = PublicSemanticInterface {
        module_origin: module_origin(),
        export_bindings: Vec::new(),
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![declaration, layout],
        reusable_evidence: Vec::new(),
        ordered_call_descriptors: Vec::new(),
        concrete_call_summaries: vec![ConcreteCallSummaryRecord {
            origin,
            summary: make_summary(vec![
                CallField::Field(0),
                CallField::Payload {
                    variant: 1,
                    field: 0,
                },
                CallField::Elem,
            ]),
        }],
    };
    interface
        .validate_for_publication()
        .expect("instantiated payload matches String");
    for path in [
        vec![CallField::Field(1)],
        vec![CallField::Field(0)],
        vec![
            CallField::Field(0),
            CallField::Payload {
                variant: 0,
                field: 0,
            },
        ],
        vec![
            CallField::Field(0),
            CallField::Payload {
                variant: 1,
                field: 0,
            },
            CallField::MapKey,
        ],
        vec![
            CallField::Field(0),
            CallField::Payload {
                variant: 1,
                field: 0,
            },
        ],
    ] {
        interface.concrete_call_summaries[0].summary = make_summary(path);
        assert!(interface.validate_for_publication().is_err());
    }

    interface.concrete_call_summaries[0].summary = make_summary(vec![CallField::Field(0)]);
    let PublicDeclarationSemantics::Function(function) = &mut interface.declarations[0].semantics
    else {
        unreachable!("function declaration fixture");
    };
    let CanonicalTypeIdentity::GenericInstance { arguments, .. } =
        &function.parameters[0].type_identity
    else {
        unreachable!("generic parameter fixture");
    };
    function.return_contract = PublicCallableReturnContract::Returns {
        success: vec![PublicReturnTypeSlot {
            type_identity: CanonicalTypeIdentity::Option(Box::new(arguments[0].clone())),
        }],
        error: None,
    };
    interface
        .validate_for_publication()
        .expect("compound generic leaf is exactly substituted");

    interface.declarations.pop();
    interface
        .validate_closure_input()
        .expect("a provider may still supply the projected layout");
    assert!(interface.validate_for_publication().is_err());
}

#[test]
fn import_checks_allocation_shape_before_deferring_a_hidden_layout() {
    let provider_module = provider_module_origin();
    let hidden = OriginTypeId::new(
        provider_module.clone(),
        "Hidden".to_owned(),
        OriginTypeCategory::Custom,
    );
    let string = CanonicalTypeIdentity::string();
    let layout = PublicDeclarationRecord {
        origin: OriginDeclarationId::Type(hidden.clone()),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
            generic_parameters: Vec::new(),
            fields: vec![PublicFieldTypeSlot {
                default_sites: Default::default(),
                binding_span: None,
                name: "field".to_owned(),
                type_identity: string.clone(),
                folded_default: None,
            }],
            variants: Vec::new(),
            receiver_methods: Vec::new(),
        }),
    };
    let origin = OriginFunctionId::new_free(provider_module.clone(), "select".to_owned());
    let mut declaration = function_record(origin.clone(), PublicFunctionCategory::ConcreteLocal);
    let PublicDeclarationSemantics::Function(function) = &mut declaration.semantics else {
        unreachable!("function declaration fixture");
    };
    function.parameters.extend(
        [
            CanonicalTypeIdentity::SourceNominal(hidden),
            string.clone(),
            string.clone(),
        ]
        .into_iter()
        .map(|type_identity| PublicParameterTypeSlot {
            default_sites: Default::default(),
            name: None,
            type_identity,
            access: PublicCallParameterAccess::Shared,
            folded_default: None,
            callback: None,
        }),
    );
    function.return_contract = PublicCallableReturnContract::Returns {
        success: vec![PublicReturnTypeSlot {
            type_identity: string,
        }],
        error: None,
    };

    // The first port requires a hidden layout but does not contribute to the result.
    let ports = vec![
        EntryPort::Value {
            parameter: 0,
            path: Box::new([CallField::Field(0)]),
        },
        EntryPort::Value {
            parameter: 1,
            path: Box::new([]),
        },
        EntryPort::Value {
            parameter: 2,
            path: Box::new([]),
        },
    ];
    let returned = |port| Post {
        results: vec![(0, value(ValueSource::Allocation(ObjectRef::Entry(port))))],
        ..Post::default()
    };
    let row = |port| {
        FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            ports: ports.clone(),
            support_count: 1,
            success: returning_post(returned(port)),
            ..Default::default()
        }))
    };
    let summary = PublicCallSummary {
        return_alias: row(PortId(1)),
        ..shared_summary(3)
    };
    let export = |module| {
        ExportBinding::new(
            module,
            PublicExportRoute::ROOT,
            "select".to_owned(),
            OriginDeclarationId::Function(origin.clone()),
        )
    };
    let mut provider = PublicSemanticInterface {
        module_origin: provider_module.clone(),
        export_bindings: vec![export(provider_module)],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![declaration, layout],
        reusable_evidence: Vec::new(),
        ordered_call_descriptors: Vec::new(),
        concrete_call_summaries: vec![ConcreteCallSummaryRecord {
            origin: origin.clone(),
            summary,
        }],
    };
    let close_import = |provider: &PublicSemanticInterface| {
        let dependencies = SourceProviderDependencySet::new(vec![SourceProviderDependency {
            kind: crate::compiler_frontend::public_interface::ProviderDependencyKind::Authored {
                shell: DependencyShellId::new(SourceId::from_index(0), 0),
                route: PublicExportRoute::ROOT,
            },
            interface: provider,
        }])
        .expect("one authored provider should register");
        PublicSemanticInterface::close_from_local(
            local_interface(vec![export(module_origin())], Vec::new(), Vec::new()),
            &dependencies,
            &ExternalPackageRegistry::default(),
        )
    };

    let imported = close_import(&provider).expect("closure supplies the hidden layout");
    assert_eq!(
        imported.concrete_call_summaries,
        provider.concrete_call_summaries
    );

    provider.concrete_call_summaries[0].summary.return_alias = row(PortId(2));
    close_import(&provider).expect("either String source is layout-valid");
    provider.declarations.pop();
    provider
        .validate_closure_input()
        .expect("the missing hidden layout can be deferred");
    let FunctionReturnAliasSummary::Known(facts) =
        &mut provider.concrete_call_summaries[0].summary.return_alias
    else {
        unreachable!("the provider row was constructed with allocation facts");
    };
    facts.may_retain.push(3);
    let deferred = provider
        .validate_closure_input()
        .expect_err("deferring layout must not defer allocation shape validation");
    assert!(deferred.message.contains("invalid executed retention set"));
}

#[test]
fn ordered_writer_defers_only_hidden_provider_layouts() {
    use crate::compiler_frontend::public_call_summary::typed::{
        PermissionRequirement, PermissionTarget,
        guard::Guard,
        lane::{
            OrderedDescriptor, OrderedFactor, OrderedFreshRecipe, OrderedOperation,
            OrderedProvider, OrderedStream,
        },
    };
    use std::sync::Arc;

    let provider_module = provider_module_origin();
    let provider_struct = |name: &str| {
        OriginTypeId::new(
            provider_module.clone(),
            name.to_owned(),
            OriginTypeCategory::Custom,
        )
    };
    let holder = provider_struct("Holder");
    let boxed = provider_struct("Boxed");
    let local_holder = struct_origin("LocalHolder");
    let boolean = CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool);
    let boxed_bool = CanonicalTypeIdentity::GenericInstance {
        base: boxed.clone(),
        arguments: Box::new([boolean.clone()]),
    };
    let generic = ExportedGenericParameterIdentity::new(
        GenericDeclarationOrigin::nominal_type(boxed.clone()).unwrap(),
        0,
        "T".to_owned(),
    );
    let structure = |origin, type_identity| PublicDeclarationRecord {
        origin: OriginDeclarationId::Type(origin),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
            generic_parameters: Vec::new(),
            fields: vec![PublicFieldTypeSlot {
                default_sites: Default::default(),
                binding_span: None,
                name: "field".to_owned(),
                type_identity,
                folded_default: None,
            }],
            variants: Vec::new(),
            receiver_methods: Vec::new(),
        }),
    };
    let mut leaf = structure(
        boxed.clone(),
        CanonicalTypeIdentity::GenericParameter(generic.clone()),
    );
    let PublicDeclarationSemantics::Custom(layout) = &mut leaf.semantics else {
        unreachable!()
    };
    layout
        .generic_parameters
        .push(super::super::model::PublicGenericParameterSurface {
            identity: generic,
            bounds: Vec::new(),
        });
    let provider = PublicSemanticInterface {
        module_origin: provider_module,
        export_bindings: Vec::new(),
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![structure(holder.clone(), boxed_bool.clone()), leaf],
        reusable_evidence: Vec::new(),
        ordered_call_descriptors: Vec::new(),
        concrete_call_summaries: Vec::new(),
    };

    let origin = OriginFunctionId::new_free(module_origin(), "writer".to_owned());
    let mut declaration = function_record(origin.clone(), PublicFunctionCategory::ConcreteLocal);
    let PublicDeclarationSemantics::Function(function) = &mut declaration.semantics else {
        unreachable!()
    };
    function
        .parameters
        .extend(
            [holder, local_holder.clone()].map(|origin| PublicParameterTypeSlot {
                default_sites: Default::default(),
                name: None,
                type_identity: CanonicalTypeIdentity::SourceNominal(origin),
                access: PublicCallParameterAccess::Mutable,
                folded_default: None,
                callback: None,
            }),
        );
    let new_direct = |allocation, fields| {
        let ports = vec![
            EntryPort::Value {
                parameter: 0,
                path: Box::new([]),
            },
            EntryPort::Edge(PortId(0), CallField::Field(0)),
            EntryPort::Value {
                parameter: 1,
                path: Box::new([]),
            },
            EntryPort::Edge(PortId(2), CallField::Field(0)),
        ];
        let permissions = [PortId(1), PortId(3)].map(|port| PermissionRequirement {
            target: PermissionTarget::Cell(port),
            guard: Guard::default(),
            prefix: None,
        });
        let recipe = Arc::new(OrderedFreshRecipe { allocation, fields });
        let descriptor = Arc::new(OrderedDescriptor {
            provider: OrderedProvider::Public(origin.clone()),
            ports: ports.clone().into_boxed_slice(),
            support_count: 1,
            streams: Box::new([OrderedStream::Qualified {
                support: SupportId(0),
                operations: Box::new([
                    OrderedOperation::Fresh(PortId(1), Arc::clone(&recipe)),
                    OrderedOperation::Fresh(PortId(1), recipe),
                    OrderedOperation::Scalar(PortId(3)),
                ]),
                permissions: Box::new(permissions.clone()),
            }]),
            snapshot_cells: Box::new([]),
            result_supports: Box::new([]),
            helpers: Box::new([]),
        });
        let summary = PublicCallSummary {
            parameters: vec![
                PublicCallParameterSummary {
                    access: PublicCallParameterAccess::Mutable,
                    mutation: PublicCallMutationEffect::Writes,
                };
                2
            ],
            return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                ports,
                support_count: 1,
                success: Lane::Ordered(Arc::new(OrderedFactor {
                    descriptor: Arc::clone(&descriptor),
                    stream: 0,
                })),
                permissions: permissions.into(),
                ..Default::default()
            })),
            ..empty_summary()
        };
        PublicSemanticInterface {
            module_origin: module_origin(),
            export_bindings: vec![ExportBinding::new(
                module_origin(),
                PublicExportRoute::ROOT,
                "writer".to_owned(),
                OriginDeclarationId::Function(origin.clone()),
            )],
            export_diagnostic_provenance: Vec::new(),
            binding_exports: Vec::new(),
            declarations: vec![
                declaration.clone(),
                structure(local_holder.clone(), boolean.clone()),
            ],
            reusable_evidence: Vec::new(),
            ordered_call_descriptors: vec![(origin.clone(), descriptor)],
            concrete_call_summaries: vec![ConcreteCallSummaryRecord {
                origin: origin.clone(),
                summary,
            }],
        }
    };
    let close = |direct: &PublicSemanticInterface, provider: &PublicSemanticInterface| {
        let dependencies = SourceProviderDependencySet::new(vec![SourceProviderDependency {
            kind: crate::compiler_frontend::public_interface::ProviderDependencyKind::Authored {
                shell: DependencyShellId::new(SourceId::from_index(0), 0),
                route: PublicExportRoute::ROOT,
            },
            interface: provider,
        }])
        .unwrap();
        let mut local = local_interface(
            direct.export_bindings.clone(),
            direct.declarations.clone(),
            direct.concrete_call_summaries.clone(),
        );
        local.ordered_call_descriptors = direct.ordered_call_descriptors.clone();
        PublicSemanticInterface::close_from_local(
            local,
            &dependencies,
            &ExternalPackageRegistry::default(),
        )
    };

    let direct = new_direct(boxed_bool.clone(), Box::from([boolean.clone()]));
    direct.validate_closure_input().unwrap();
    assert!(direct.validate_for_publication().is_err());
    let closed =
        close(&direct, &provider).expect("closure supplies the substituted provider layout");
    assert!(Arc::ptr_eq(
        direct.ordered_call_descriptor(&origin).unwrap(),
        closed.ordered_call_descriptor(&origin).unwrap(),
    ));
    let boxed_origin = OriginDeclarationId::Type(boxed);
    let mut incomplete = closed.clone();
    incomplete
        .declarations
        .retain(|row| row.origin != boxed_origin);
    incomplete.validate_closure_input().unwrap();
    assert!(
        incomplete
            .validate_for_publication()
            .unwrap_err()
            .message
            .contains("fresh destination has no declared struct layout")
    );

    let mut bad_shape = direct.clone();
    let FunctionReturnAliasSummary::Known(facts) =
        &mut bad_shape.concrete_call_summaries[0].summary.return_alias
    else {
        unreachable!()
    };
    facts.may_retain.push(0);
    assert!(
        bad_shape
            .validate_closure_input()
            .unwrap_err()
            .message
            .contains("cannot retain")
    );
    let mut stale = direct.clone();
    stale.ordered_call_descriptors[0].1 = Arc::new((*stale.ordered_call_descriptors[0].1).clone());
    assert!(
        stale
            .validate_closure_input()
            .unwrap_err()
            .message
            .contains("foreign or stale")
    );

    let mut bad_route = direct.clone();
    let PublicDeclarationSemantics::Custom(layout) = &mut bad_route.declarations[1].semantics
    else {
        unreachable!()
    };
    layout.fields.clear();
    assert!(
        bad_route
            .validate_closure_input()
            .unwrap_err()
            .message
            .contains("declaration route")
    );
    bad_route.declarations.pop();
    assert!(
        bad_route
            .validate_closure_input()
            .unwrap_err()
            .message
            .contains("declaration route")
    );
    let wrong_scalar = new_direct(
        boxed_bool,
        Box::from([CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Char)]),
    );
    assert!(
        close(&wrong_scalar, &provider)
            .unwrap_err()
            .message
            .contains("incompatible ordered fresh scalar field layout")
    );

    for imitation in [
        CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Range),
        CanonicalTypeIdentity::Collection {
            element: Box::new(boolean.clone()),
            fixed_capacity: None,
        },
        CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Error),
    ] {
        let mut provider = provider.clone();
        let PublicDeclarationSemantics::Custom(layout) = &mut provider.declarations[0].semantics
        else {
            unreachable!()
        };
        layout.fields[0].type_identity = imitation.clone();
        let draft = new_direct(imitation.clone(), Box::new([]));
        let error = close(&draft, &provider).unwrap_err();
        if imitation == CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Error) {
            assert!(error.message.contains("omits a declared field"));
        } else {
            assert!(error.message.contains("no declared struct layout"));
        }
    }
}

#[test]
fn scalar_result_cannot_publish_an_allocation_source() {
    let origin = OriginFunctionId::new_free(module_origin(), "flag".to_owned());
    let mut declaration = function_record(origin.clone(), PublicFunctionCategory::ConcreteLocal);
    let PublicDeclarationSemantics::Function(function) = &mut declaration.semantics else {
        unreachable!("function declaration fixture");
    };
    function.return_contract = PublicCallableReturnContract::Returns {
        success: vec![PublicReturnTypeSlot {
            type_identity: CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool),
        }],
        error: None,
    };
    let mut interface = evidence_interface(&[]);
    interface.declarations.push(declaration);
    let string = CanonicalTypeIdentity::string();
    let allocation = result_object();
    interface
        .concrete_call_summaries
        .push(ConcreteCallSummaryRecord {
            origin,
            summary: PublicCallSummary {
                return_alias: FunctionReturnAliasSummary::Known(Box::new(
                    TypedCallAllocationFacts {
                        support_count: 1,
                        success: returning_post(Post {
                            results: vec![(0, value(ValueSource::Allocation(allocation.clone())))],
                            retained: vec![(allocation, Some(string))],
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                )),
                ..empty_summary()
            },
        });
    assert!(interface.validate_for_publication().is_err());

    interface.concrete_call_summaries[0].summary.return_alias = empty_summary().return_alias;
    assert!(interface.validate_for_publication().is_err());

    interface.concrete_call_summaries[0].summary.return_alias =
        FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            support_count: 1,
            success: returning_post(Post {
                results: vec![(0, value(ValueSource::Scalar(ScalarSource::Independent)))],
                ..Default::default()
            }),
            ..Default::default()
        }));
    interface
        .validate_for_publication()
        .expect("a scalar postcondition matches the declaration");
}

#[test]
fn unpublished_error_channel_requires_the_private_builtin_failure_reservation() {
    let origin = OriginFunctionId::new_free(module_origin(), "helper".to_owned());
    let mut declaration = function_record(origin.clone(), PublicFunctionCategory::ConcreteLocal);
    let PublicDeclarationSemantics::Function(function) = &mut declaration.semantics else {
        unreachable!("function declaration fixture");
    };
    function.parameters.push(PublicParameterTypeSlot {
        default_sites: Default::default(),
        name: None,
        type_identity: CanonicalTypeIdentity::string(),
        access: PublicCallParameterAccess::Shared,
        folded_default: None,
        callback: None,
    });
    let mut interface = evidence_interface(&[]);
    interface.declarations.push(declaration);
    let error_facts = |field| {
        let error = result_object();
        FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            ports: vec![EntryPort::Value {
                parameter: 0,
                path: Box::new([]),
            }],
            support_count: 1,
            error: returning_post(Post {
                cells: vec![(
                    CellPort::Edge(error.clone(), field),
                    CellPost::Replace(vec![Some(value(ValueSource::Allocation(
                        ObjectRef::Entry(PortId(0)),
                    )))]),
                )],
                results: vec![(0, value(ValueSource::Allocation(error.clone())))],
                retained: vec![(
                    error,
                    Some(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Error)),
                )],
                ..Default::default()
            }),
            ..Default::default()
        }))
    };
    interface
        .concrete_call_summaries
        .push(ConcreteCallSummaryRecord {
            origin,
            summary: PublicCallSummary {
                return_alias: error_facts(CallField::Field(0)),
                ..shared_summary(1)
            },
        });
    assert!(interface.validate_for_publication().is_err());

    interface.concrete_call_summaries[0]
        .summary
        .escapes_builtin_failure = true;
    interface
        .validate_for_publication()
        .expect("a private builtin Error lane need not alter the canonical authored signature");

    interface.concrete_call_summaries[0].summary.return_alias = error_facts(CallField::Field(1));
    assert!(interface.validate_for_publication().is_err());
}

#[test]
fn closes_provider_reexport_over_nested_nominal_without_adding_a_public_binding() {
    let provider_module = provider_module_origin();
    let hidden_origin = OriginTypeId::new(
        provider_module.clone(),
        "HiddenLabel".to_owned(),
        OriginTypeCategory::Custom,
    );
    let card_origin = OriginTypeId::new(
        provider_module.clone(),
        "PublicCard".to_owned(),
        OriginTypeCategory::Custom,
    );
    let make_origin = OriginFunctionId::new_free(provider_module.clone(), "make_card".to_owned());

    let hidden_record = PublicDeclarationRecord {
        origin: OriginDeclarationId::Type(hidden_origin.clone()),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
            generic_parameters: Vec::new(),
            fields: vec![PublicFieldTypeSlot {
                default_sites: Default::default(),
                binding_span: None,
                name: "text".to_owned(),
                type_identity: CanonicalTypeIdentity::string(),
                folded_default: None,
            }],
            variants: Vec::new(),
            receiver_methods: Vec::new(),
        }),
    };
    let card_record = PublicDeclarationRecord {
        origin: OriginDeclarationId::Type(card_origin.clone()),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
            generic_parameters: Vec::new(),
            fields: vec![PublicFieldTypeSlot {
                default_sites: Default::default(),
                binding_span: None,
                name: "label".to_owned(),
                type_identity: CanonicalTypeIdentity::SourceNominal(hidden_origin.clone()),
                folded_default: None,
            }],
            variants: Vec::new(),
            receiver_methods: Vec::new(),
        }),
    };
    let make_record = PublicDeclarationRecord {
        origin: OriginDeclarationId::Function(make_origin.clone()),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Function(PublicFunctionSemantics {
            constraints: Default::default(),
            evaluation: CallableEvaluation::Runtime,
            category: PublicFunctionCategory::ConcreteLocal,
            parameters: Vec::new(),
            return_contract: PublicCallableReturnContract::Returns {
                success: vec![PublicReturnTypeSlot {
                    type_identity: CanonicalTypeIdentity::SourceNominal(card_origin.clone()),
                }],
                error: None,
            },
        }),
    };
    let make_summary = PublicCallSummary {
        return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            support_count: 1,
            success: returning_post(Post {
                coverage: Coverage::Unresolved(vec![OpaqueClause {
                    access: Default::default(),
                    destination: OpaqueDestination::Location(OutputPort::Result(0)),
                    sources: OpaqueSources::default(),
                }]),
                ..Default::default()
            }),
            ..Default::default()
        })),
        ..empty_summary()
    };
    let provider = PublicSemanticInterface {
        module_origin: provider_module.clone(),
        export_bindings: vec![
            ExportBinding::new(
                provider_module.clone(),
                PublicExportRoute::ROOT,
                "HiddenLabel".to_owned(),
                OriginDeclarationId::Type(hidden_origin.clone()),
            ),
            ExportBinding::new(
                provider_module.clone(),
                PublicExportRoute::ROOT,
                "PublicCard".to_owned(),
                OriginDeclarationId::Type(card_origin.clone()),
            ),
            ExportBinding::new(
                provider_module,
                PublicExportRoute::ROOT,
                "make_card".to_owned(),
                OriginDeclarationId::Function(make_origin.clone()),
            ),
        ],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![hidden_record, card_record, make_record],
        reusable_evidence: Vec::new(),
        ordered_call_descriptors: Vec::new(),
        concrete_call_summaries: vec![ConcreteCallSummaryRecord {
            origin: make_origin.clone(),
            summary: make_summary.clone(),
        }],
    };

    let facade_bindings = vec![
        ExportBinding::new(
            module_origin(),
            PublicExportRoute::ROOT,
            "Card".to_owned(),
            OriginDeclarationId::Type(card_origin.clone()),
        ),
        ExportBinding::new(
            module_origin(),
            PublicExportRoute::ROOT,
            "make_card".to_owned(),
            OriginDeclarationId::Function(make_origin.clone()),
        ),
    ];
    let provider_dependencies = SourceProviderDependencySet::new(vec![SourceProviderDependency {
        kind: crate::compiler_frontend::public_interface::ProviderDependencyKind::Authored {
            shell: DependencyShellId::new(SourceId::from_index(0), 0),
            route: crate::compiler_frontend::semantic_identity::PublicExportRoute::ROOT,
        },
        interface: &provider,
    }])
    .expect("one authored provider should register");

    let facade = PublicSemanticInterface::close_from_local(
        local_interface(facade_bindings, Vec::new(), Vec::new()),
        &provider_dependencies,
        &ExternalPackageRegistry::default(),
    )
    .expect("the facade should close over provider-owned nested nominal facts");

    assert!(
        facade
            .declaration(&OriginDeclarationId::Type(hidden_origin))
            .is_some()
    );
    assert!(
        !facade
            .export_bindings
            .iter()
            .any(|binding| binding.public_name() == "HiddenLabel")
    );
    assert_eq!(
        facade
            .concrete_call_summaries
            .iter()
            .find(|record| record.origin == make_origin)
            .map(|record| &record.summary),
        Some(&make_summary)
    );
}

#[test]
fn accepts_marker_and_multi_requirement_reusable_evidence() {
    evidence_interface(&[])
        .validate_for_publication()
        .expect("marker evidence has exact empty requirement coverage");
    evidence_interface(&["display", "identifier"])
        .validate_for_publication()
        .expect("each authored requirement maps once to an exact target method");
}

#[test]
fn accepts_source_owned_evidence_for_canonical_core_trait() {
    let mut interface = evidence_interface(&["display"]);
    interface
        .declarations
        .retain(|declaration| !matches!(declaration.origin, OriginDeclarationId::Trait(_)));

    let core_trait = CanonicalTraitIdentity::Core(CanonicalCoreTraitIdentity::Displayable);
    interface.reusable_evidence[0].identity = CanonicalEvidenceIdentity::new(
        CanonicalTypeIdentity::SourceNominal(struct_origin("Widget")),
        core_trait.clone(),
    );
    interface.reusable_evidence[0].requirement_mappings[0].requirement_identity =
        StableTraitRequirementIdentity::new(core_trait, "display".to_owned());

    let target_declaration = interface
        .declarations
        .iter_mut()
        .find(|declaration| {
            declaration.origin == OriginDeclarationId::Type(struct_origin("Widget"))
        })
        .expect("target declaration should exist");
    let PublicDeclarationSemantics::Custom(target) = &mut target_declaration.semantics else {
        unreachable!("target fixture is a struct");
    };
    target.receiver_methods[0].return_contract = PublicCallableReturnContract::Returns {
        success: vec![PublicReturnTypeSlot {
            type_identity: CanonicalTypeIdentity::string(),
        }],
        error: None,
    };
    let result = result_object();
    interface.concrete_call_summaries[0].summary.return_alias =
        FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            success: returning_post(Post {
                results: vec![(0, value(ValueSource::Allocation(result.clone())))],
                retained: vec![(result, Some(CanonicalTypeIdentity::string()))],
                ..Default::default()
            }),
            support_count: 1,
            ..Default::default()
        }));

    interface
        .validate_for_publication()
        .expect("source-owned core-trait evidence should validate against core metadata");
}

#[test]
fn rejects_reusable_evidence_with_unknown_target() {
    let mut interface = evidence_interface(&[]);
    let trait_identity = interface.reusable_evidence[0]
        .identity
        .trait_identity()
        .clone();
    interface.reusable_evidence[0].identity = CanonicalEvidenceIdentity::new(
        CanonicalTypeIdentity::SourceNominal(struct_origin("MissingWidget")),
        trait_identity,
    );

    let error = interface
        .validate_for_publication()
        .expect_err("evidence cannot name a target absent from the interface closure");

    assert!(error.message.contains("missing target declaration"));
}

#[test]
fn rejects_reusable_evidence_with_unknown_source_trait() {
    let mut interface = evidence_interface(&[]);
    interface.reusable_evidence[0].identity = CanonicalEvidenceIdentity::new(
        CanonicalTypeIdentity::SourceNominal(struct_origin("Widget")),
        CanonicalTraitIdentity::Source(source_trait_origin("MISSING_TRAIT")),
    );

    let error = interface
        .validate_for_publication()
        .expect_err("source evidence cannot name a trait absent from the closure");

    assert!(error.message.contains("missing source trait declaration"));
}

#[test]
fn rejects_reusable_evidence_mapping_owned_by_another_trait() {
    let mut interface = evidence_interface(&["display"]);
    interface.reusable_evidence[0].requirement_mappings[0].requirement_identity =
        StableTraitRequirementIdentity::new(
            CanonicalTraitIdentity::Source(source_trait_origin("OTHER_TRAIT")),
            "display".to_owned(),
        );

    let error = interface
        .validate_for_publication()
        .expect_err("a requirement mapping must belong to the evidence trait");

    assert!(error.message.contains("owned by another trait"));
}

#[test]
fn rejects_duplicate_and_missing_reusable_evidence_requirements() {
    let mut duplicate = evidence_interface(&["display", "identifier"]);
    duplicate.reusable_evidence[0].requirement_mappings[1].requirement_identity =
        duplicate.reusable_evidence[0].requirement_mappings[0]
            .requirement_identity
            .clone();
    let error = duplicate
        .validate_for_publication()
        .expect_err("one requirement cannot be mapped twice");
    assert!(error.message.contains("more than once"));

    let mut missing = evidence_interface(&["display", "identifier"]);
    missing.reusable_evidence[0].requirement_mappings.pop();
    let error = missing
        .validate_for_publication()
        .expect_err("each authored requirement needs one mapping");
    assert!(error.message.contains("maps 1 requirement"));
}

#[test]
fn rejects_malformed_local_evidence_before_closure() {
    evidence_interface(&["display", "identifier"])
        .validate_closure_input()
        .expect("well-formed local evidence passes before closure");

    let mut interface = evidence_interface(&["display", "identifier"]);
    interface.reusable_evidence[0].requirement_mappings.pop();
    let error = interface
        .validate_closure_input()
        .expect_err("local evidence joins only local declarations, so it is judged now");
    assert!(error.message.contains("maps 1 requirement"));
}

#[test]
fn rejects_malformed_core_trait_evidence_before_closure() {
    let mut interface = evidence_interface(&["display"]);
    interface
        .declarations
        .retain(|declaration| !matches!(declaration.origin, OriginDeclarationId::Trait(_)));
    interface.reusable_evidence[0].identity = CanonicalEvidenceIdentity::new(
        CanonicalTypeIdentity::SourceNominal(struct_origin("Widget")),
        CanonicalTraitIdentity::Core(CanonicalCoreTraitIdentity::Displayable),
    );
    interface.reusable_evidence[0].requirement_mappings.clear();

    let error = interface
        .validate_closure_input()
        .expect_err("core-trait evidence has no provider declaration to wait for");
    assert!(error.message.contains("maps 0 requirement"));
}

#[test]
fn defers_evidence_joining_provider_trait_until_closure_supplies_it() {
    let mut interface = evidence_interface(&["display"]);
    let trait_position = interface
        .declarations
        .iter()
        .position(|declaration| matches!(declaration.origin, OriginDeclarationId::Trait(_)))
        .expect("trait declaration should exist");
    let provider_trait = interface.declarations.remove(trait_position);
    interface.reusable_evidence[0].requirement_mappings.clear();

    interface
        .validate_closure_input()
        .expect("evidence whose trait closure has not supplied waits for the closed pass");

    interface.declarations.push(provider_trait);
    let error = interface
        .validate_for_publication()
        .expect_err("closure supplies the trait, so the empty mapping is judged then");
    assert!(error.message.contains("maps 0 requirement"));
}

#[test]
fn rejects_reusable_evidence_method_on_another_receiver() {
    let mut interface = evidence_interface(&["display"]);
    let target_declaration = interface
        .declarations
        .iter_mut()
        .find(|declaration| {
            declaration.origin == OriginDeclarationId::Type(struct_origin("Widget"))
        })
        .expect("target declaration should exist");
    let PublicDeclarationSemantics::Custom(target) = &mut target_declaration.semantics else {
        unreachable!("target fixture is a struct");
    };
    target.receiver_methods.clear();

    let other_origin = struct_origin("OtherWidget");
    let other_method_origin =
        OriginFunctionId::new_receiver(module_origin(), "display".to_owned(), other_origin.clone());
    interface.declarations.push(PublicDeclarationRecord {
        origin: OriginDeclarationId::Type(other_origin.clone()),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
            generic_parameters: Vec::new(),
            fields: Vec::new(),
            variants: Vec::new(),
            receiver_methods: vec![PublicReceiverMethodSemantics {
                constraints: Default::default(),
                evaluation: CallableEvaluation::Runtime,
                method_origin: other_method_origin.clone(),
                category: PublicReceiverMethodCategory::ConcreteLocal,
                parameters: vec![PublicParameterTypeSlot {
                    default_sites: Default::default(),
                    name: Some("this".to_owned()),
                    type_identity: CanonicalTypeIdentity::SourceNominal(other_origin),
                    access: PublicCallParameterAccess::Shared,
                    folded_default: None,
                    callback: None,
                }],
                return_contract: PublicCallableReturnContract::Returns {
                    success: Vec::new(),
                    error: None,
                },
            }],
        }),
    });
    interface.reusable_evidence[0].requirement_mappings[0].method_origin =
        other_method_origin.clone();
    interface.concrete_call_summaries[0].origin = other_method_origin;

    let error = interface
        .validate_for_publication()
        .expect_err("a method attached to another receiver cannot satisfy evidence");

    assert!(error.message.contains("not attached to target"));
}

#[test]
fn rejects_reusable_evidence_mapped_to_differently_named_method() {
    let mut interface = evidence_interface(&["display"]);
    let wrong_method_origin = OriginFunctionId::new_receiver(
        module_origin(),
        "identifier".to_owned(),
        struct_origin("Widget"),
    );

    let target_declaration = interface
        .declarations
        .iter_mut()
        .find(|declaration| {
            declaration.origin == OriginDeclarationId::Type(struct_origin("Widget"))
        })
        .expect("target declaration should exist");
    let PublicDeclarationSemantics::Custom(target) = &mut target_declaration.semantics else {
        unreachable!("target fixture is a struct");
    };
    target.receiver_methods[0].method_origin = wrong_method_origin.clone();
    interface.reusable_evidence[0].requirement_mappings[0].method_origin =
        wrong_method_origin.clone();
    interface.concrete_call_summaries[0].origin = wrong_method_origin;

    let error = interface
        .validate_for_publication()
        .expect_err("a differently named method cannot satisfy a requirement by shape alone");

    assert!(error.message.contains("differently named method"));
}

#[test]
fn rejects_reusable_evidence_with_incompatible_method_shape() {
    let mut interface = evidence_interface(&["display"]);
    let target_declaration = interface
        .declarations
        .iter_mut()
        .find(|declaration| {
            declaration.origin == OriginDeclarationId::Type(struct_origin("Widget"))
        })
        .expect("target declaration should exist");
    let PublicDeclarationSemantics::Custom(target) = &mut target_declaration.semantics else {
        unreachable!("target fixture is a struct");
    };
    target.receiver_methods[0].parameters[0].type_identity =
        CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(FixedScalar::I32));

    let error = interface
        .validate_for_publication()
        .expect_err("the mapped method receiver shape must match the evidence target");

    assert!(error.message.contains("incompatible receiver method"));
}
