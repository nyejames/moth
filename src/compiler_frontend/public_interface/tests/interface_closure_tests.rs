//! Focused invariants for indexed interface closure.
//!
//! WHAT: proves the transient interface view and declaration/evidence work queue close deep
//! re-export chains exactly once, copy no unrelated provider facts, fail deterministically on
//! disagreeing publishers and duplicate keys, and publish in an order independent of provider
//! dependency order.
//! WHY: these hidden join invariants are not visible through end-to-end output.

use super::super::model::{
    ConcreteCallSummaryRecord, PublicAliasSemantics, PublicChoiceVariantSurface,
    PublicConstantSemantics, PublicCustomSemantics, PublicFieldTypeSlot,
    PublicGenericParameterSurface,
};
use super::super::{
    LocalPublicInterface, PublicCallableReturnContract, PublicDeclarationRecord,
    PublicDeclarationSemantics, PublicEvidenceOwnership, PublicEvidenceRecord,
    PublicEvidenceRequirementMapping, PublicFunctionCategory, PublicFunctionSemantics,
    PublicInterfaceDraft, PublicParameterTypeSlot, PublicSemanticInterface, PublicTraitSemantics,
    SourceProviderDependency, SourceProviderDependencySet,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalEvidenceIdentity, CanonicalTraitIdentity, CanonicalTypeIdentity,
    ExportedGenericParameterIdentity, GenericDeclarationOrigin, StableTraitRequirementIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::folded_value::{
    FoldedAllocationDefinition, PublicFoldedField, PublicFoldedValue,
};
use crate::compiler_frontend::public_call_summary::typed::{
    TypedCallAllocationFacts,
    lane::{Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{
    FunctionReturnAliasSummary, PublicCallSummary,
};
use crate::compiler_frontend::semantic_identity::{
    ConstSiteOrigin, ConstSiteOwner, CustomTypeMemberRouteSegment, ExportBinding, ModuleRootRole,
    OriginConstantId, OriginDeclarationId, OriginFunctionId, OriginTraitId, OriginTypeCategory,
    OriginTypeId, PublicExportRoute, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::SourceId;
use crate::compiler_frontend::symbols::identity::DependencyShellId;
use crate::compiler_frontend::synthetic_interface_provenance::{
    SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity, SyntheticInterfaceProvenance,
};
use moth_lexical::numeric::fixed_scalar::FixedScalar;

fn provider_origin(module_name: &str) -> StableModuleOriginIdentity {
    StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local(module_name),
        module_name.to_owned(),
        ModuleRootRole::Normal,
    )
}

fn type_origin(module: &StableModuleOriginIdentity, name: &str) -> OriginTypeId {
    OriginTypeId::new(module.clone(), name.to_owned(), OriginTypeCategory::Custom)
}

fn choice_origin(module: &StableModuleOriginIdentity, name: &str) -> OriginTypeId {
    OriginTypeId::new(module.clone(), name.to_owned(), OriginTypeCategory::Custom)
}

fn alias_type_origin(module: &StableModuleOriginIdentity, name: &str) -> OriginTypeId {
    OriginTypeId::new(
        module.clone(),
        name.to_owned(),
        OriginTypeCategory::TransparentAlias,
    )
}

fn function_origin(module: &StableModuleOriginIdentity, name: &str) -> OriginFunctionId {
    OriginFunctionId::new_free(module.clone(), name.to_owned())
}

fn trait_origin(module: &StableModuleOriginIdentity, name: &str) -> OriginTraitId {
    OriginTraitId::new(module.clone(), name.to_owned())
}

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

fn function_record(
    module: &StableModuleOriginIdentity,
    name: &str,
    parameter_count: usize,
) -> PublicDeclarationRecord {
    PublicDeclarationRecord { origin: OriginDeclarationId::Function(function_origin(module, name)), synthetic_interface_provenance: Default::default(), semantics: PublicDeclarationSemantics::Function(PublicFunctionSemantics {
        constraints: Default::default(),
        evaluation: CallableEvaluation::Runtime,
        category: PublicFunctionCategory::ConcreteLocal,
        parameters: (0..parameter_count)
            .map(|index| PublicParameterTypeSlot {
    default_sites: Default::default(),
                name: Some(format!("arg{index}")),
                type_identity: CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(
                    FixedScalar::I32,
                )),
                access: crate::compiler_frontend::public_call_summary::PublicCallParameterAccess::Shared,
                folded_default: None,
                callback: None,
            })
            .collect(),
        return_contract: PublicCallableReturnContract::Returns {
            success: Vec::new(),
            error: None,
        },
    }) }
}

fn struct_record(
    module: &StableModuleOriginIdentity,
    name: &str,
    fields: Vec<PublicFieldTypeSlot>,
) -> PublicDeclarationRecord {
    PublicDeclarationRecord {
        origin: OriginDeclarationId::Type(type_origin(module, name)),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
            generic_parameters: Vec::new(),
            fields,
            variants: Vec::new(),
            receiver_methods: Vec::new(),
        }),
    }
}

fn alias_record(
    module: &StableModuleOriginIdentity,
    name: &str,
    target: CanonicalTypeIdentity,
) -> PublicDeclarationRecord {
    PublicDeclarationRecord {
        origin: OriginDeclarationId::Type(alias_type_origin(module, name)),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::TransparentAlias(PublicAliasSemantics {
            target_type_identity: target,
        }),
    }
}

fn trait_record(module: &StableModuleOriginIdentity, name: &str) -> PublicDeclarationRecord {
    PublicDeclarationRecord {
        origin: OriginDeclarationId::Trait(trait_origin(module, name)),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Trait(PublicTraitSemantics {
            requirements: Vec::new(),
            incompatibilities: Vec::new(),
        }),
    }
}

fn evidence_record(
    target: OriginTypeId,
    trait_identity: CanonicalTraitIdentity,
) -> PublicEvidenceRecord {
    PublicEvidenceRecord {
        identity: CanonicalEvidenceIdentity::new(
            CanonicalTypeIdentity::SourceNominal(target),
            trait_identity,
        ),
        ownership: PublicEvidenceOwnership::SourceCanonical,
        requirement_mappings: Vec::new(),
    }
}

fn provider_interface(
    module: &StableModuleOriginIdentity,
    declarations: Vec<PublicDeclarationRecord>,
    summaries: Vec<ConcreteCallSummaryRecord>,
    evidence: Vec<PublicEvidenceRecord>,
) -> PublicSemanticInterface {
    PublicSemanticInterface {
        module_origin: module.clone(),
        export_bindings: Vec::new(),
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations,
        reusable_evidence: evidence,
        concrete_call_summaries: summaries,
        ordered_call_descriptors: Vec::new(),
    }
}

fn local_interface(bindings: Vec<ExportBinding>) -> LocalPublicInterface {
    LocalPublicInterface {
        draft: PublicInterfaceDraft {
            module_origin: provider_origin("facade"),
            export_bindings: bindings,
            export_diagnostic_provenance: Vec::new(),
            binding_exports: Vec::new(),
            declarations: Vec::new(),
            reusable_evidence: Vec::new(),
        },
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    }
}

fn close(
    bindings: Vec<ExportBinding>,
    providers: Vec<&PublicSemanticInterface>,
) -> Result<PublicSemanticInterface, InfrastructureFailure> {
    let provider_dependencies = SourceProviderDependencySet::new(
        providers
            .into_iter()
            .enumerate()
            .map(|(index, interface)| SourceProviderDependency {
                kind:
                    crate::compiler_frontend::public_interface::ProviderDependencyKind::Authored {
                        shell: DependencyShellId::new(SourceId::from_index(0), index as u32),
                        route: crate::compiler_frontend::semantic_identity::PublicExportRoute::ROOT,
                    },
                interface,
            })
            .collect(),
    )
    .expect("distinct provider shells should register");

    PublicSemanticInterface::close_from_local(
        local_interface(bindings),
        &provider_dependencies,
        &ExternalPackageRegistry::default(),
    )
}

/// One deep re-export fixture: the facade exports `Card` and `make_card` from the `alpha`
/// provider, whose struct field references the hidden `Label` alias in `beta` and whose
/// evidence names the `DISPLAY_TEXT` trait declared by `alpha`.
struct DeepReexportFixture {
    alpha: PublicSemanticInterface,
    beta: PublicSemanticInterface,
    card_origin: OriginTypeId,
    make_origin: OriginFunctionId,
    label_origin: OriginTypeId,
    display_text_origin: OriginTraitId,
    card_evidence_identity: CanonicalEvidenceIdentity,
}

impl DeepReexportFixture {
    fn new() -> Self {
        let alpha = provider_origin("alpha");
        let beta = provider_origin("beta");
        let card_origin = type_origin(&alpha, "Card");
        let make_origin = function_origin(&alpha, "make_card");
        let label_origin = alias_type_origin(&beta, "Label");
        let display_text_origin = trait_origin(&alpha, "DISPLAY_TEXT");
        let card_evidence_identity = CanonicalEvidenceIdentity::new(
            CanonicalTypeIdentity::SourceNominal(card_origin.clone()),
            CanonicalTraitIdentity::Source(display_text_origin.clone()),
        );

        let alpha = provider_interface(
            &alpha,
            vec![
                struct_record(
                    &alpha,
                    "Card",
                    vec![PublicFieldTypeSlot {
                        default_sites: Default::default(),
                        binding_span: None,
                        name: "label".to_owned(),
                        type_identity: CanonicalTypeIdentity::SourceNominal(label_origin.clone()),
                        folded_default: None,
                    }],
                ),
                function_record(&alpha, "make_card", 0),
                trait_record(&alpha, "DISPLAY_TEXT"),
                struct_record(&alpha, "Unused", Vec::new()),
                function_record(&alpha, "unused_fn", 0),
            ],
            vec![
                ConcreteCallSummaryRecord {
                    origin: make_origin.clone(),
                    summary: empty_summary(),
                },
                ConcreteCallSummaryRecord {
                    origin: function_origin(&alpha, "unused_fn"),
                    summary: empty_summary(),
                },
            ],
            vec![
                evidence_record(
                    card_origin.clone(),
                    CanonicalTraitIdentity::Source(display_text_origin.clone()),
                ),
                evidence_record(
                    type_origin(&alpha, "Unused"),
                    CanonicalTraitIdentity::Source(display_text_origin.clone()),
                ),
            ],
        );

        let beta = provider_interface(
            &beta,
            vec![
                alias_record(&beta, "Label", CanonicalTypeIdentity::string()),
                alias_record(
                    &beta,
                    "Other",
                    CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(
                        FixedScalar::I32,
                    )),
                ),
            ],
            Vec::new(),
            Vec::new(),
        );

        Self {
            alpha,
            beta,
            card_origin,
            make_origin,
            label_origin,
            display_text_origin,
            card_evidence_identity,
        }
    }

    fn facade_bindings(&self) -> Vec<ExportBinding> {
        vec![
            ExportBinding::new(
                provider_origin("facade"),
                PublicExportRoute::ROOT,
                "Card".to_owned(),
                OriginDeclarationId::Type(self.card_origin.clone()),
            ),
            ExportBinding::new(
                provider_origin("facade"),
                PublicExportRoute::ROOT,
                "make_card".to_owned(),
                OriginDeclarationId::Function(self.make_origin.clone()),
            ),
        ]
    }
}

#[test]
fn deep_reexport_closure_visits_each_record_once() {
    let fixture = DeepReexportFixture::new();
    let closed = close(
        fixture.facade_bindings(),
        vec![&fixture.alpha, &fixture.beta],
    )
    .expect("deep re-export closure should succeed");

    let declaration_origins = closed
        .declarations
        .iter()
        .map(|declaration| declaration.origin.clone())
        .collect::<Vec<_>>();
    for origin in [
        OriginDeclarationId::Type(fixture.card_origin.clone()),
        OriginDeclarationId::Function(fixture.make_origin.clone()),
        OriginDeclarationId::Type(fixture.label_origin.clone()),
        OriginDeclarationId::Trait(fixture.display_text_origin.clone()),
    ] {
        assert_eq!(
            declaration_origins
                .iter()
                .filter(|candidate| **candidate == origin)
                .count(),
            1,
            "each reachable declaration must be closed exactly once: {declaration_origins:?}"
        );
    }

    assert_eq!(
        closed
            .concrete_call_summaries
            .iter()
            .filter(|summary| summary.origin == fixture.make_origin)
            .count(),
        1,
        "the reachable concrete summary must be copied exactly once"
    );
    assert_eq!(
        closed
            .reusable_evidence
            .iter()
            .filter(|evidence| evidence.identity == fixture.card_evidence_identity)
            .count(),
        1,
        "the reachable evidence record must be copied exactly once"
    );
}

#[test]
fn nested_canonical_and_folded_identities_select_origins() {
    let module = provider_origin("nested");
    let container_origin = type_origin(&module, "Container");
    let hidden_origin = container_origin.with_member(CustomTypeMemberRouteSegment::CommonField(
        "child".to_owned(),
    ));
    let hidden_record = PublicDeclarationRecord {
        origin: OriginDeclarationId::Type(hidden_origin.clone()),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
            generic_parameters: Vec::new(),
            fields: Vec::new(),
            variants: Vec::new(),
            receiver_methods: Vec::new(),
        }),
    };
    let box_origin = type_origin(&module, "Box");
    let argument_origin = type_origin(&module, "Argument");
    let folded_only_origin = type_origin(&module, "FoldedOnly");
    let choice_origin = choice_origin(&module, "FoldedChoice");
    let map_value_origin = type_origin(&module, "MapValue");
    let payload_default_origin = type_origin(&module, "PayloadDefaultOnly");
    let constant_origin = OriginConstantId::new(module.clone(), "NESTED".to_owned());
    let const_origin = OriginTypeId::from_const_site(ConstSiteOrigin {
        owner: ConstSiteOwner::Declaration(OriginDeclarationId::Constant(constant_origin.clone())),
        ordinal: 1,
    });
    let nested_const_origin = OriginTypeId::from_const_site(ConstSiteOrigin {
        owner: ConstSiteOwner::Declaration(OriginDeclarationId::Constant(constant_origin.clone())),
        ordinal: 0,
    });
    let display_text = trait_origin(&module, "DISPLAY_TEXT");

    let nested_field_identity = CanonicalTypeIdentity::Collection {
        element: Box::new(CanonicalTypeIdentity::GenericInstance {
            base: box_origin.clone(),
            arguments: vec![CanonicalTypeIdentity::Option(Box::new(
                CanonicalTypeIdentity::SourceNominal(argument_origin.clone()),
            ))]
            .into_boxed_slice(),
        }),
        fixed_capacity: None,
    };
    let folded_only_identity = CanonicalTypeIdentity::Option(Box::new(
        CanonicalTypeIdentity::SourceNominal(folded_only_origin.clone()),
    ));
    let shared_record_type = CanonicalTypeIdentity::Collection {
        element: Box::new(CanonicalTypeIdentity::SourceNominal(
            nested_const_origin.clone(),
        )),
        fixed_capacity: None,
    };
    let nested_map_identity = CanonicalTypeIdentity::OrderedMap {
        key: Box::new(CanonicalTypeIdentity::string()),
        value: Box::new(CanonicalTypeIdentity::SourceNominal(
            map_value_origin.clone(),
        )),
    };
    let optional_map_identity =
        CanonicalTypeIdentity::Option(Box::new(nested_map_identity.clone()));
    let folded_choice_identity = CanonicalTypeIdentity::SourceNominal(choice_origin.clone());
    let provider_interface = provider_interface(
        &module,
        vec![
            struct_record(
                &module,
                "Container",
                vec![PublicFieldTypeSlot {
                    default_sites: Default::default(),
                    binding_span: None,
                    name: "child".to_owned(),
                    type_identity: CanonicalTypeIdentity::SourceNominal(hidden_origin.clone()),
                    folded_default: None,
                }],
            ),
            hidden_record,
            PublicDeclarationRecord {
                origin: OriginDeclarationId::Type(const_origin.clone()),
                synthetic_interface_provenance: Default::default(),
                semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
                    generic_parameters: Vec::new(),
                    fields: Vec::new(),
                    variants: Vec::new(),
                    receiver_methods: Vec::new(),
                }),
            },
            PublicDeclarationRecord {
                origin: OriginDeclarationId::Type(nested_const_origin.clone()),
                synthetic_interface_provenance: Default::default(),
                semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
                    generic_parameters: Vec::new(),
                    fields: Vec::new(),
                    variants: Vec::new(),
                    receiver_methods: Vec::new(),
                }),
            },
            PublicDeclarationRecord {
                origin: OriginDeclarationId::Constant(constant_origin.clone()),
                synthetic_interface_provenance: Default::default(),
                semantics: PublicDeclarationSemantics::Constant(PublicConstantSemantics {
                    sites: Default::default(),
                    type_identity: CanonicalTypeIdentity::SourceNominal(const_origin.clone()),
                    folded_value: PublicFoldedValue::Record(vec![
                        PublicFoldedField {
                            name: "nested".to_owned(),
                            type_identity: nested_field_identity,
                            value: PublicFoldedValue::Collection(Vec::new()),
                        },
                        PublicFoldedField {
                            name: "definition".to_owned(),
                            type_identity: shared_record_type.clone(),
                            value: PublicFoldedValue::AllocationDefinition {
                                index: 0,
                                definition: Box::new(FoldedAllocationDefinition {
                                    type_identity: shared_record_type.clone(),
                                    value: PublicFoldedValue::Collection(vec![
                                        PublicFoldedValue::Record(vec![PublicFoldedField {
                                            name: "optional".to_owned(),
                                            type_identity: folded_only_identity,
                                            value: PublicFoldedValue::OptionSome(Box::new(
                                                PublicFoldedValue::Record(Vec::new()),
                                            )),
                                        }]),
                                    ]),
                                    provenance: SyntheticInterfaceProvenance::empty(),
                                }),
                            },
                        },
                        PublicFoldedField {
                            name: "reference".to_owned(),
                            type_identity: shared_record_type,
                            value: PublicFoldedValue::AllocationReference {
                                index: 0,
                                provenance: SyntheticInterfaceProvenance::empty(),
                            },
                        },
                        PublicFoldedField {
                            name: "choice".to_owned(),
                            type_identity: folded_choice_identity.clone(),
                            value: PublicFoldedValue::Choice {
                                type_identity: Box::new(folded_choice_identity),
                                variant_name: "WithMap".to_owned(),
                                fields: vec![PublicFoldedField {
                                    name: "entries".to_owned(),
                                    type_identity: optional_map_identity.clone(),
                                    value: PublicFoldedValue::OptionNone,
                                }],
                            },
                        },
                    ]),
                    template_sites: Vec::new(),
                }),
            },
            PublicDeclarationRecord {
                origin: OriginDeclarationId::Type(box_origin.clone()),
                synthetic_interface_provenance: Default::default(),
                semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
                    generic_parameters: vec![PublicGenericParameterSurface {
                        identity: ExportedGenericParameterIdentity::new(
                            GenericDeclarationOrigin::nominal_type(box_origin.clone())
                                .expect("struct generic origin should be valid"),
                            0,
                            "T".to_owned(),
                        ),
                        bounds: Vec::new(),
                    }],
                    fields: Vec::new(),
                    variants: Vec::new(),
                    receiver_methods: Vec::new(),
                }),
            },
            struct_record(&module, "Argument", Vec::new()),
            struct_record(&module, "FoldedOnly", Vec::new()),
            PublicDeclarationRecord {
                origin: OriginDeclarationId::Type(choice_origin.clone()),
                synthetic_interface_provenance: Default::default(),
                semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
                    generic_parameters: Vec::new(),
                    fields: Vec::new(),
                    variants: vec![PublicChoiceVariantSurface {
                        name: "WithMap".to_owned(),
                        payload_fields: vec![
                            PublicFieldTypeSlot {
                                default_sites: Default::default(),
                                binding_span: None,
                                name: "entries".to_owned(),
                                type_identity: optional_map_identity,
                                folded_default: None,
                            },
                            PublicFieldTypeSlot {
                                default_sites: Default::default(),
                                binding_span: None,
                                name: "defaulted".to_owned(),
                                type_identity: CanonicalTypeIdentity::SourceNominal(
                                    nested_const_origin.clone(),
                                ),
                                folded_default: Some(PublicFoldedValue::Record(vec![
                                    PublicFoldedField {
                                        name: "child".to_owned(),
                                        type_identity: CanonicalTypeIdentity::SourceNominal(
                                            payload_default_origin.clone(),
                                        ),
                                        value: PublicFoldedValue::Record(Vec::new()),
                                    },
                                ])),
                            },
                        ],
                    }],
                    receiver_methods: Vec::new(),
                }),
            },
            struct_record(&module, "MapValue", Vec::new()),
            struct_record(&module, "PayloadDefaultOnly", Vec::new()),
            trait_record(&module, "DISPLAY_TEXT"),
        ],
        Vec::new(),
        vec![evidence_record(
            container_origin.clone(),
            CanonicalTraitIdentity::Source(display_text),
        )],
    );

    let closed = close(
        vec![
            ExportBinding::new(
                provider_origin("facade"),
                PublicExportRoute::ROOT,
                "Container".to_owned(),
                OriginDeclarationId::Type(container_origin.clone()),
            ),
            ExportBinding::new(
                provider_origin("facade"),
                PublicExportRoute::ROOT,
                "NESTED".to_owned(),
                OriginDeclarationId::Constant(constant_origin.clone()),
            ),
        ],
        vec![&provider_interface],
    )
    .expect("nested canonical and folded identities should close");

    let declaration_origins = closed
        .declarations
        .iter()
        .map(|declaration| declaration.origin.clone())
        .collect::<Vec<_>>();
    let mut expected_origins = vec![
        OriginDeclarationId::Type(container_origin),
        OriginDeclarationId::Type(hidden_origin),
        OriginDeclarationId::Type(const_origin),
        OriginDeclarationId::Type(nested_const_origin),
        OriginDeclarationId::Type(box_origin),
        OriginDeclarationId::Type(argument_origin),
        OriginDeclarationId::Type(folded_only_origin),
        OriginDeclarationId::Type(choice_origin),
        OriginDeclarationId::Type(map_value_origin),
        OriginDeclarationId::Type(payload_default_origin),
        OriginDeclarationId::Constant(constant_origin),
        OriginDeclarationId::Trait(trait_origin(&module, "DISPLAY_TEXT")),
    ];
    expected_origins.sort();
    assert_eq!(
        declaration_origins, expected_origins,
        "nested canonical and folded identities should retain stable selected order",
    );
    assert_eq!(
        closed.reusable_evidence.len(),
        1,
        "only evidence attached to the selected public origin should be closed",
    );
}

#[test]
fn closure_clones_provider_declaration_provenance() {
    let provider = provider_origin("provider");
    let origin = function_origin(&provider, "project_value");
    let member = SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "project",
        "project_value",
    );
    let mut declaration = function_record(&provider, "project_value", 0);
    declaration.synthetic_interface_provenance =
        SyntheticInterfaceProvenance::single(member.clone());
    let provider_interface = provider_interface(
        &provider,
        vec![declaration],
        vec![ConcreteCallSummaryRecord {
            origin: origin.clone(),
            summary: empty_summary(),
        }],
        Vec::new(),
    );

    let closed = close(
        vec![ExportBinding::new(
            provider_origin("facade"),
            PublicExportRoute::ROOT,
            "project_value".to_owned(),
            OriginDeclarationId::Function(origin.clone()),
        )],
        vec![&provider_interface],
    )
    .expect("provider declaration with provenance should close");

    let closed_record = closed
        .declarations
        .iter()
        .find(|record| record.origin == OriginDeclarationId::Function(origin.clone()))
        .expect("closed interface should retain the provider declaration");
    assert_eq!(
        closed_record.synthetic_interface_provenance.members(),
        &[member],
        "ordinary interface closure must clone declaration provenance",
    );
}

#[test]
fn unrelated_provider_facts_are_not_copied() {
    let fixture = DeepReexportFixture::new();
    let closed = close(
        fixture.facade_bindings(),
        vec![&fixture.alpha, &fixture.beta],
    )
    .expect("deep re-export closure should succeed");

    let declaration_origins = closed
        .declarations
        .iter()
        .map(|declaration| declaration.origin.clone())
        .collect::<Vec<_>>();
    assert!(
        !declaration_origins.contains(&OriginDeclarationId::Type(type_origin(
            &fixture.alpha.module_origin,
            "Unused"
        ))),
        "unrelated provider declarations must not be copied"
    );
    assert!(
        !declaration_origins.contains(&OriginDeclarationId::Type(type_origin(
            &fixture.beta.module_origin,
            "Other"
        ))),
        "unrelated provider aliases must not be copied"
    );
    assert!(
        closed
            .concrete_call_summaries
            .iter()
            .all(|summary| summary.origin
                != function_origin(&fixture.alpha.module_origin, "unused_fn")),
        "unrelated provider summaries must not be copied"
    );
    assert_eq!(
        closed.reusable_evidence.len(),
        1,
        "only the evidence for the closed card surface may be copied"
    );
}

#[test]
fn closure_output_is_independent_of_provider_dependency_order() {
    let fixture = DeepReexportFixture::new();
    let first = close(
        fixture.facade_bindings(),
        vec![&fixture.alpha, &fixture.beta],
    )
    .expect("closure with alpha first should succeed");
    let second = close(
        fixture.facade_bindings(),
        vec![&fixture.beta, &fixture.alpha],
    )
    .expect("closure with beta first should succeed");

    assert_eq!(first.declarations, second.declarations);
    assert_eq!(first.reusable_evidence, second.reusable_evidence);
    assert_eq!(
        first.concrete_call_summaries,
        second.concrete_call_summaries
    );
}

#[test]
fn disagreeing_provider_declarations_fail_deterministically() {
    let module = provider_origin("shared");
    let first = provider_interface(
        &module,
        vec![function_record(&module, "make_card", 1)],
        Vec::new(),
        Vec::new(),
    );
    let second = provider_interface(
        &module,
        vec![function_record(&module, "make_card", 0)],
        Vec::new(),
        Vec::new(),
    );

    let error = SourceProviderDependencySet::new(vec![
        SourceProviderDependency {
            kind: crate::compiler_frontend::public_interface::ProviderDependencyKind::Authored {
                shell: DependencyShellId::new(SourceId::from_index(0), 0),
                route: crate::compiler_frontend::semantic_identity::PublicExportRoute::ROOT,
            },
            interface: &first,
        },
        SourceProviderDependency {
            kind: crate::compiler_frontend::public_interface::ProviderDependencyKind::Authored {
                shell: DependencyShellId::new(SourceId::from_index(0), 1),
                route: crate::compiler_frontend::semantic_identity::PublicExportRoute::ROOT,
            },
            interface: &second,
        },
    ])
    .expect_err("two providers cannot publish different contents for one origin");

    assert!(
        error
            .message
            .contains("disagrees with an equal-origin provider interface"),
        "unexpected error: {}",
        error.message
    );
}

#[test]
fn disagreeing_provider_summaries_fail_deterministically() {
    let module = provider_origin("shared");
    let origin = function_origin(&module, "make_card");
    let mut differing_summary = empty_summary();
    differing_summary.return_alias = FunctionReturnAliasSummary::Known(Box::default());

    let first = provider_interface(
        &module,
        vec![function_record(&module, "make_card", 0)],
        vec![ConcreteCallSummaryRecord {
            origin: origin.clone(),
            summary: empty_summary(),
        }],
        Vec::new(),
    );
    let second = provider_interface(
        &module,
        vec![function_record(&module, "make_card", 0)],
        vec![ConcreteCallSummaryRecord {
            origin: origin.clone(),
            summary: differing_summary,
        }],
        Vec::new(),
    );

    let error = SourceProviderDependencySet::new(vec![
        SourceProviderDependency {
            kind: crate::compiler_frontend::public_interface::ProviderDependencyKind::Authored {
                shell: DependencyShellId::new(SourceId::from_index(0), 0),
                route: crate::compiler_frontend::semantic_identity::PublicExportRoute::ROOT,
            },
            interface: &first,
        },
        SourceProviderDependency {
            kind: crate::compiler_frontend::public_interface::ProviderDependencyKind::Authored {
                shell: DependencyShellId::new(SourceId::from_index(0), 1),
                route: crate::compiler_frontend::semantic_identity::PublicExportRoute::ROOT,
            },
            interface: &second,
        },
    ])
    .expect_err("two providers cannot publish different summaries for one callable");

    assert!(
        error
            .message
            .contains("disagrees with an equal-origin provider interface"),
        "unexpected error: {}",
        error.message
    );
}

#[test]
fn duplicate_keys_in_one_interface_fail_at_view_construction() {
    let module = provider_origin("duplicate");
    let duplicate = provider_interface(
        &module,
        vec![
            function_record(&module, "make_card", 0),
            function_record(&module, "make_card", 0),
        ],
        Vec::new(),
        Vec::new(),
    );

    let error = SourceProviderDependencySet::new(vec![SourceProviderDependency {
        kind: crate::compiler_frontend::public_interface::ProviderDependencyKind::Authored {
            shell: DependencyShellId::new(SourceId::from_index(0), 0),
            route: crate::compiler_frontend::semantic_identity::PublicExportRoute::ROOT,
        },
        interface: &duplicate,
    }])
    .expect_err("a malformed successful interface must fail while its binding view is built");

    assert!(
        error.message.contains("duplicate declaration origin"),
        "unexpected error: {}",
        error.message
    );
}

#[test]
fn disagreeing_evidence_records_fail_in_both_provider_orders() {
    let alpha = provider_origin("alpha");
    let beta = provider_origin("beta");
    let card = type_origin(&alpha, "Card");
    let trait_id = CanonicalTraitIdentity::Source(trait_origin(&alpha, "DISPLAY_TEXT"));
    let first = evidence_record(card.clone(), trait_id.clone());
    let mut second = evidence_record(card.clone(), trait_id.clone());
    second
        .requirement_mappings
        .push(PublicEvidenceRequirementMapping {
            requirement_identity: StableTraitRequirementIdentity::new(
                trait_id.clone(),
                "show".to_owned(),
            ),
            method_origin: function_origin(&alpha, "show"),
        });

    let alpha_provider = provider_interface(
        &alpha,
        vec![
            struct_record(&alpha, "Card", Vec::new()),
            trait_record(&alpha, "DISPLAY_TEXT"),
        ],
        Vec::new(),
        vec![first],
    );
    let beta_provider = provider_interface(
        &beta,
        vec![struct_record(&beta, "Card", Vec::new())],
        Vec::new(),
        vec![second],
    );
    let bindings = vec![ExportBinding::new(
        provider_origin("facade"),
        PublicExportRoute::ROOT,
        "Card".to_owned(),
        OriginDeclarationId::Type(card),
    )];

    for providers in [
        vec![&alpha_provider, &beta_provider],
        vec![&beta_provider, &alpha_provider],
    ] {
        let error = close(bindings.clone(), providers)
            .expect_err("differing evidence records with one identity must fail in either order");
        assert!(
            error
                .message
                .contains("disagree on reusable evidence identity"),
            "unexpected error: {}",
            error.message
        );
    }
}

#[test]
fn equal_repeated_evidence_materialises_once() {
    let alpha = provider_origin("alpha");
    let beta = provider_origin("beta");
    let card = type_origin(&alpha, "Card");
    let evidence = evidence_record(
        card.clone(),
        CanonicalTraitIdentity::Source(trait_origin(&alpha, "DISPLAY_TEXT")),
    );
    let alpha_provider = provider_interface(
        &alpha,
        vec![
            struct_record(&alpha, "Card", Vec::new()),
            trait_record(&alpha, "DISPLAY_TEXT"),
        ],
        Vec::new(),
        vec![evidence.clone()],
    );
    let beta_provider = provider_interface(
        &beta,
        vec![struct_record(&beta, "Card", Vec::new())],
        Vec::new(),
        vec![evidence.clone()],
    );
    let bindings = vec![ExportBinding::new(
        provider_origin("facade"),
        PublicExportRoute::ROOT,
        "Card".to_owned(),
        OriginDeclarationId::Type(card),
    )];

    let closed = close(bindings, vec![&alpha_provider, &beta_provider])
        .expect("equal repeated evidence records should agree");
    assert_eq!(
        closed
            .reusable_evidence
            .iter()
            .filter(|record| record.identity == evidence.identity)
            .count(),
        1,
        "equal repeated evidence must materialise exactly once"
    );
}

/// WHAT: two providers publishing the same callable origin must agree on every constraint bit.
/// WHY: a stale provider contract that differs only in `uses_fast_semantics`, `may_trap` or
///      `may_fail` would otherwise let provider order select the guarantee a consumer sees.
#[test]
fn disagreeing_provider_summary_constraint_bits_fail_deterministically() {
    struct Widening {
        name: &'static str,
        apply: fn(&mut PublicCallSummary),
    }

    let module = provider_origin("shared");
    let origin = function_origin(&module, "make_card");
    let widenings = [
        Widening {
            name: "fast semantics",
            apply: |summary| summary.uses_fast_semantics = true,
        },
        Widening {
            name: "trap",
            apply: |summary| summary.may_trap = true,
        },
        Widening {
            name: "recoverable failure",
            apply: |summary| summary.may_fail = true,
        },
        Widening {
            name: "suspension",
            apply: |summary| summary.may_suspend = true,
        },
    ];

    for widening in widenings {
        let mut stale = empty_summary();
        (widening.apply)(&mut stale);
        let current = provider_interface(
            &module,
            vec![function_record(&module, "make_card", 0)],
            vec![ConcreteCallSummaryRecord {
                origin: origin.clone(),
                summary: empty_summary(),
            }],
            Vec::new(),
        );
        let refreshed = provider_interface(
            &module,
            vec![function_record(&module, "make_card", 0)],
            vec![ConcreteCallSummaryRecord {
                origin: origin.clone(),
                summary: stale,
            }],
            Vec::new(),
        );

        let error =
            SourceProviderDependencySet::new(vec![
            SourceProviderDependency {
                kind: crate::compiler_frontend::public_interface::ProviderDependencyKind::Authored {
                    shell: DependencyShellId::new(SourceId::from_index(0), 0),
                    route: crate::compiler_frontend::semantic_identity::PublicExportRoute::ROOT,
                },
                interface: &current,
            },
            SourceProviderDependency {
                kind: crate::compiler_frontend::public_interface::ProviderDependencyKind::Authored {
                    shell: DependencyShellId::new(SourceId::from_index(0), 1),
                    route: crate::compiler_frontend::semantic_identity::PublicExportRoute::ROOT,
                },
                interface: &refreshed,
            },
        ])
            .expect_err("providers must agree on every constraint bit");

        assert!(
            error
                .message
                .contains("disagrees with an equal-origin provider interface"),
            "unexpected {} disagreement error: {}",
            widening.name,
            error.message
        );
    }
}

/// WHAT: a facade re-export copies the provider call summary without dropping constraint bits.
/// WHY: cached consumers compare the facade interface, so a facade that reset a bit would keep
///      stale invalidation evidence for the public callable it re-exports.
#[test]
fn facade_reexport_preserves_constraint_bits() {
    let provider = provider_origin("provider");
    let origin = function_origin(&provider, "compute");
    let mut summary = empty_summary();
    summary.uses_fast_semantics = true;
    summary.may_trap = true;
    summary.may_fail = true;
    let provider_interface = provider_interface(
        &provider,
        vec![function_record(&provider, "compute", 0)],
        vec![ConcreteCallSummaryRecord {
            origin: origin.clone(),
            summary: summary.clone(),
        }],
        Vec::new(),
    );

    let closed = close(
        vec![ExportBinding::new(
            provider_origin("facade"),
            PublicExportRoute::ROOT,
            "compute".to_owned(),
            OriginDeclarationId::Function(origin.clone()),
        )],
        vec![&provider_interface],
    )
    .expect("a facade re-export should close the provider callable");

    let closed_summary = closed
        .concrete_call_summaries
        .iter()
        .find(|record| record.origin == origin)
        .expect("the re-exported callable summary must be published");
    assert_eq!(
        closed_summary.summary, summary,
        "facade closure must preserve every constraint bit"
    );
}
