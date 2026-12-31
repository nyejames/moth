//! WHAT: proves exact stable-origin union ownership and ordering for entry/package planning.
//! WHY: inversion tests make unreachable and site-root structural values fail the union if a
//! planner accidentally scans every interned origin or treats SiteRoot as a resource.

use crate::build_system::resource_unions::{
    ResourceOriginUnion, append_entry_module_resources, append_exported_interface_resources,
    append_public_folded_value, append_reachable_resource_uses,
};
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckReport;
use crate::compiler_frontend::analysis::numeric_proofs::NumericProofs;
use crate::compiler_frontend::builder_root_slots::{BuilderRootSlotName, ConstFragmentDestination};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::folded_template::{
    SlotDefaultKind, SlotReceiver, SlotReceiverDefault, SlotReceiverValue, SlotValue,
    TemplateOutput,
};
use crate::compiler_frontend::folded_value::{
    FoldedAllocationDefinition, OwnedFoldedString, OwnedFoldedStringPiece, PublicConstTemplate,
    PublicConstTemplateKind, PublicConstTemplatePiece, PublicConstTemplateSlot, PublicFoldedField,
    PublicFoldedValue, PublicTemplateSlotKey,
};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::reachability::{HirReachability, ReachableResourceUse};
use crate::compiler_frontend::module_compilation::Module;
use crate::compiler_frontend::module_compilation::artefact::{
    EntryRootMetadata, ModuleCompilerMetadata, ModuleExecutable, ModuleLinkFacts,
    ResolvedConstFragment, ResolvedConstFragmentValue, ResolvedTypedConstant,
};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOriginId, StableResourceOwnerId,
};
use crate::compiler_frontend::public_interface::{
    PublicChoiceVariantSurface, PublicConstantSemantics, PublicCustomSemantics,
    PublicDeclarationRecord, PublicDeclarationSemantics, PublicFieldTypeSlot,
    PublicSemanticInterface,
};
use crate::compiler_frontend::semantic_identity::{
    ConstSiteOrigin, ConstSiteOwner, CustomTypeMemberRouteSegment, ExportBinding, ModuleRootRole,
    OriginConstantId, OriginDeclarationId, OriginTypeCategory, OriginTypeId, PublicExportRoute,
    StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use std::path::PathBuf;
use std::sync::Arc;

fn origin(path: &str) -> StableResourceOriginId {
    StableResourceOriginId::module_owned(
        StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local("resource-union-tests"),
            String::new(),
            ModuleRootRole::Normal,
        ),
        PortableResourcePath::from_relative_logical_path(std::path::Path::new(&path))
            .expect("test resource path should be valid"),
    )
}

fn module_with_resource_table(resources: ModuleResourceTable) -> Module {
    Module {
        executable: ModuleExecutable {
            hir: HirModule::new(),
            resource_table: resources,
            type_environment: TypeEnvironment::new(),
            borrow_analysis: BorrowCheckReport::default(),
            numeric_proofs: NumericProofs::default(),
            path_table: Arc::new(PathInternerFork::empty().snapshot_table()),
        },
        link_facts: ModuleLinkFacts {
            external_package_registry: Arc::new(ExternalPackageRegistry::new()),
            external_import_candidates: Vec::new(),
            functions: Default::default(),
        },
        metadata: ModuleCompilerMetadata {
            entry: None,
            doc_fragments: Vec::new(),
            materialisation_context: None,
        },
    }
}

#[test]
fn reachable_resource_use_reads_only_live_origins_through_its_table() {
    let live = origin("assets/live.svg");
    let unreachable = origin("assets/unreachable.svg");
    let mut resources = ModuleResourceTable::new();
    let live_id = resources.intern_origin(live.clone(), None);
    let _unreachable_id = resources.intern_origin(unreachable.clone(), None);
    let module = module_with_resource_table(resources);
    let mut reachability = HirReachability::default();
    reachability
        .reachable_resource_uses
        .push(ReachableResourceUse {
            resource_id: live_id,
            owner: crate::compiler_frontend::hir::ids::FunctionId(0),
            span: None,
        });

    let mut union = ResourceOriginUnion::new();
    append_reachable_resource_uses(&mut union, &module, &reachability, None)
        .expect("the supplied module owns the reachable resource handle");

    assert_eq!(union.origins(), &[live]);
    assert!(!union.origins().contains(&unreachable));
}

#[test]
fn entry_union_includes_named_const_fragment_resource_without_executable_use() {
    let fragment_resource = origin("assets/fragment.svg");
    let mut module = module_with_resource_table(ModuleResourceTable::new());
    module.metadata.entry = Some(EntryRootMetadata {
        entry_point: PathBuf::from("test/@entry.moth"),
        entry_source: SourceId::from_index(0),
        const_top_level_fragments: Vec::new(),
        missing_required_slots: Vec::new(),
        root_activity: Default::default(),
    });
    module
        .metadata
        .entry
        .as_mut()
        .expect("fixture module represents an entry root")
        .const_top_level_fragments
        .push(ResolvedConstFragment {
            runtime_insertion_index: 0,
            destination: ConstFragmentDestination::Named(BuilderRootSlotName::new("stylesheets")),
            span: None,
            value: ResolvedConstFragmentValue::Text(OwnedFoldedString::Pieces(vec![
                OwnedFoldedStringPiece::Resource(fragment_resource.clone(), 0),
            ])),
        });

    let mut union = ResourceOriginUnion::new();
    append_entry_module_resources(&mut union, &module, &HirReachability::default(), None)
        .expect("an empty executable reachability still permits metadata planning");

    assert_eq!(union.origins(), &[fragment_resource]);
}

#[test]
fn typed_const_fragment_elements_keep_one_occurrence_per_use_and_site() {
    let shared = origin("assets/shared.svg");
    let nested = origin("assets/nested.svg");
    let text = |origin: &StableResourceOriginId| {
        PublicFoldedValue::String(OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Resource(origin.clone(), 0),
        ]))
    };
    let reference = || PublicFoldedValue::AllocationReference {
        index: 0,
        provenance: SyntheticInterfaceProvenance::empty(),
    };
    let site = |start| {
        Some(SourceSpan::new(
            SourceId::COMPILATION_ROOT,
            LocalSpan::exact_inline(start, 1).expect("an inline span"),
        ))
    };
    let elements = PublicFoldedValue::Collection(vec![
        PublicFoldedValue::AllocationDefinition {
            index: 0,
            definition: Box::new(FoldedAllocationDefinition {
                type_identity: CanonicalTypeIdentity::string(),
                value: PublicFoldedValue::Collection(vec![text(&shared)]),
                provenance: SyntheticInterfaceProvenance::empty(),
            }),
        },
        // One element is one site, however often it repeats a shared value.
        PublicFoldedValue::Collection(vec![
            reference(),
            reference(),
            PublicFoldedValue::Choice {
                type_identity: Box::new(CanonicalTypeIdentity::string()),
                variant_name: "Image".to_owned(),
                fields: vec![PublicFoldedField {
                    name: "file".to_owned(),
                    type_identity: CanonicalTypeIdentity::string(),
                    value: text(&nested),
                }],
            },
        ]),
        reference(),
    ]);
    let mut module = module_with_resource_table(ModuleResourceTable::new());
    module.metadata.entry = Some(EntryRootMetadata {
        entry_point: PathBuf::from("test/@entry.moth"),
        entry_source: SourceId::from_index(0),
        const_top_level_fragments: vec![ResolvedConstFragment {
            runtime_insertion_index: 0,
            destination: ConstFragmentDestination::Named(BuilderRootSlotName::new("assets")),
            span: site(0),
            value: ResolvedConstFragmentValue::Typed(Box::new(ResolvedTypedConstant {
                sites: Default::default(),
                value: PublicFoldedValue::OptionSome(Box::new(elements)),
                type_identity: CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool),
                element_spans: vec![site(1), site(2), site(3)],
            })),
        }],
        missing_required_slots: Vec::new(),
        root_activity: Default::default(),
    });

    let mut union = ResourceOriginUnion::for_entry();
    append_entry_module_resources(&mut union, &module, &HirReachability::default(), None)
        .expect("metadata planning needs no executable reachability");

    assert_eq!(union.origins(), &[shared.clone(), nested.clone()]);
    let occurrences = union.occurrences().expect("entry unions keep their sites");
    let sites = |origin| {
        occurrences[origin]
            .metadata
            .iter()
            .map(|occurrence| occurrence.span)
            .collect::<Vec<_>>()
    };
    assert_eq!(sites(&shared), [site(1), site(2), site(3)]);
    assert_eq!(sites(&nested), [site(2)]);
}

#[test]
fn resource_root_reachable_origins_deduplicate_across_consumer_tables_not_directories() {
    let [first, second] = ["examples", "art"].map(|directory| {
        StableResourceOriginId::new(
            StableResourceOwnerId::ResourceRoot {
                package: StablePackageIdentity::project_local("site"),
                directory: directory.to_owned(),
            },
            PortableResourcePath::from_relative_logical_path(std::path::Path::new("logo.svg"))
                .unwrap(),
        )
    });
    let mut union = ResourceOriginUnion::new();
    for live in [&first, &second, &first] {
        let mut resources = ModuleResourceTable::new();
        let resource_id = resources.intern_origin(live.clone(), None);
        let module = module_with_resource_table(resources);
        let mut reachability = HirReachability::default();
        reachability
            .reachable_resource_uses
            .push(ReachableResourceUse {
                resource_id,
                owner: crate::compiler_frontend::hir::ids::FunctionId(0),
                span: None,
            });
        append_reachable_resource_uses(&mut union, &module, &reachability, None).unwrap();
    }
    assert_eq!(union.origins(), &[first, second]);
}

#[test]
fn site_root_piece_is_not_a_resource_union_member() {
    let live = origin("assets/live.svg");
    let mut union = ResourceOriginUnion::new();
    append_public_folded_value(
        &mut union,
        &PublicFoldedValue::String(OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::SiteRoot(0),
            OwnedFoldedStringPiece::Resource(live.clone(), 0),
        ])),
    );

    assert_eq!(union.origins(), &[live]);
}

#[test]
fn shared_folded_definition_contributes_its_structural_resources_in_authored_order() {
    let first = origin("assets/shared.svg");
    let second = origin("assets/next.svg");
    let string = |origin| {
        PublicFoldedValue::String(OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::SiteRoot(0),
            OwnedFoldedStringPiece::Resource(origin, 0),
        ]))
    };
    let folded = PublicFoldedValue::Collection(vec![
        PublicFoldedValue::AllocationDefinition {
            index: 0,
            definition: Box::new(FoldedAllocationDefinition {
                type_identity: CanonicalTypeIdentity::Collection {
                    element: Box::new(CanonicalTypeIdentity::string()),
                    fixed_capacity: None,
                },
                value: PublicFoldedValue::Collection(vec![string(first.clone())]),
                provenance: SyntheticInterfaceProvenance::empty(),
            }),
        },
        PublicFoldedValue::Collection(vec![string(second.clone())]),
        PublicFoldedValue::AllocationReference {
            index: 0,
            provenance: SyntheticInterfaceProvenance::empty(),
        },
    ]);
    let mut union = ResourceOriginUnion::new();
    append_public_folded_value(&mut union, &folded);
    assert_eq!(union.origins(), &[first, second]);
}

#[test]
fn an_imported_insert_child_keeps_its_resource_live() {
    let resource = origin("assets/child.svg");
    let mut union = ResourceOriginUnion::new();
    append_public_folded_value(
        &mut union,
        &PublicFoldedValue::ConstTemplate {
            template: Box::new(PublicConstTemplate {
                kind: PublicConstTemplateKind::SlotInsert(PublicTemplateSlotKey::Named(
                    "icon".into(),
                )),
                output: TemplateOutput::Text,
                receivers: Vec::new(),
                declarations: Vec::new(),
                checks: Default::default(),
                pieces: vec![PublicConstTemplatePiece::InsertChild {
                    body: vec![PublicConstTemplatePiece::Text(OwnedFoldedString::Pieces(
                        vec![OwnedFoldedStringPiece::Resource(resource.clone(), 0)],
                    ))],
                }],
                formatted_insert: false,
                folded_provenance: Default::default(),
            }),
            folded: None,
        },
    );
    assert_eq!(union.origins(), &[resource]);
}

#[test]
fn an_imported_loop_head_keeps_the_resources_of_both_parts() {
    let aggregate = origin("assets/item.svg");
    let wrapper = origin("assets/frame.svg");
    let text = |resource: &StableResourceOriginId| {
        PublicConstTemplatePiece::Text(OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Resource(resource.clone(), 0),
        ]))
    };
    let mut union = ResourceOriginUnion::new();
    append_public_folded_value(
        &mut union,
        &PublicFoldedValue::ConstTemplate {
            template: Box::new(PublicConstTemplate {
                kind: PublicConstTemplateKind::Wrapper,
                output: TemplateOutput::Text,
                receivers: Vec::new(),
                declarations: Vec::new(),
                checks: Default::default(),
                pieces: vec![PublicConstTemplatePiece::LoopHead {
                    output: TemplateOutput::Text,
                    aggregate: vec![text(&aggregate)],
                    wrapper: vec![text(&wrapper), PublicConstTemplatePiece::LoopAggregate],
                }],
                formatted_insert: false,
                folded_provenance: Default::default(),
            }),
            folded: None,
        },
    );
    assert_eq!(union.origins(), &[aggregate, wrapper]);
}

#[test]
fn occurrence_default_resource_is_selected_from_a_public_const_template() {
    let default_resource = origin("assets/default.svg");
    let template = PublicConstTemplate {
        kind: PublicConstTemplateKind::Wrapper,
        output: TemplateOutput::Text,
        receivers: vec![SlotReceiver {
            key: PublicTemplateSlotKey::Default,
            output: TemplateOutput::Text,
            consumes_value: true,
            replay_condition: None,
            value: None,
        }],
        declarations: Vec::new(),
        checks: Default::default(),
        pieces: vec![PublicConstTemplatePiece::Slot(PublicConstTemplateSlot {
            key: PublicTemplateSlotKey::Default,
            default: Some(SlotValue {
                type_id: CanonicalTypeIdentity::Collection {
                    element: Box::new(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Char)),
                    fixed_capacity: None,
                },
                value: PublicFoldedValue::String(OwnedFoldedString::Pieces(vec![
                    OwnedFoldedStringPiece::Resource(default_resource.clone(), 0),
                ])),
                provenance: SyntheticInterfaceProvenance::empty(),
            }),
        })],
        formatted_insert: false,
        folded_provenance: Default::default(),
    };
    let mut union = ResourceOriginUnion::new();
    append_public_folded_value(
        &mut union,
        &PublicFoldedValue::ConstTemplate {
            template: Box::new(template),
            folded: None,
        },
    );

    assert_eq!(
        union.origins(),
        &[default_resource],
        "a resource used only by an occurrence fallback must stay live"
    );
}

#[test]
fn typed_receiver_default_resource_survives_without_a_selected_read() {
    let default_resource = origin("assets/typed-default.svg");
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("resource-union-tests"),
        String::new(),
        ModuleRootRole::Normal,
    );
    let default_author = ConstSiteOrigin {
        owner: ConstSiteOwner::Declaration(OriginDeclarationId::Constant(OriginConstantId::new(
            module_origin,
            "wrapper".to_owned(),
        ))),
        ordinal: 0,
    };
    let resource_value = |resource: &StableResourceOriginId| {
        PublicFoldedValue::String(OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Resource(resource.clone(), 0),
        ]))
    };
    let value_type = CanonicalTypeIdentity::Collection {
        element: Box::new(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Char)),
        fixed_capacity: None,
    };
    let template = PublicConstTemplate {
        kind: PublicConstTemplateKind::Wrapper,
        output: TemplateOutput::Text,
        receivers: vec![SlotReceiver {
            key: PublicTemplateSlotKey::Default,
            output: TemplateOutput::Text,
            consumes_value: true,
            replay_condition: None,
            value: Some(SlotReceiverValue {
                type_id: value_type,
                body: None,
                default: Some(Box::new(SlotReceiverDefault {
                    value: resource_value(&default_resource),
                    provenance: SyntheticInterfaceProvenance::empty(),
                    kind: SlotDefaultKind::Authored(Arc::new(default_author)),
                })),
            }),
        }],
        declarations: Vec::new(),
        checks: Default::default(),
        pieces: vec![],
        formatted_insert: false,
        folded_provenance: Default::default(),
    };
    let mut union = ResourceOriginUnion::new();
    append_public_folded_value(
        &mut union,
        &PublicFoldedValue::ConstTemplate {
            template: Box::new(template),
            folded: None,
        },
    );

    assert_eq!(union.origins(), &[default_resource]);
}

#[test]
fn package_exported_folded_resource_is_selected_but_private_unused_origin_is_not() {
    let exported_resource = origin("assets/exported.svg");
    let private_resource = origin("assets/private.svg");
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("resource-union-tests"),
        String::new(),
        ModuleRootRole::Normal,
    );
    let exported_constant = OriginConstantId::new(module_origin.clone(), "exported".to_owned());
    let private_constant = OriginConstantId::new(module_origin.clone(), "private".to_owned());
    let interface = PublicSemanticInterface {
        module_origin: module_origin.clone(),
        export_bindings: vec![ExportBinding::new(
            module_origin.clone(),
            PublicExportRoute::ROOT,
            "exported".to_owned(),
            OriginDeclarationId::Constant(exported_constant.clone()),
        )],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![
            PublicDeclarationRecord {
                origin: OriginDeclarationId::Constant(exported_constant.clone()),
                synthetic_interface_provenance: Default::default(),
                semantics: PublicDeclarationSemantics::Constant(PublicConstantSemantics {
                    sites: Default::default(),
                    type_identity: CanonicalTypeIdentity::string(),
                    folded_value: PublicFoldedValue::String(OwnedFoldedString::Pieces(vec![
                        OwnedFoldedStringPiece::Resource(exported_resource.clone(), 0),
                    ])),
                    template_sites: Vec::new(),
                }),
            },
            PublicDeclarationRecord {
                origin: OriginDeclarationId::Constant(private_constant),
                synthetic_interface_provenance: Default::default(),
                semantics: PublicDeclarationSemantics::Constant(PublicConstantSemantics {
                    sites: Default::default(),
                    type_identity: CanonicalTypeIdentity::string(),
                    folded_value: PublicFoldedValue::String(OwnedFoldedString::Pieces(vec![
                        OwnedFoldedStringPiece::Resource(private_resource.clone(), 0),
                    ])),
                    template_sites: Vec::new(),
                }),
            },
        ],
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };

    let mut union = ResourceOriginUnion::new();
    append_exported_interface_resources(&mut union, &interface)
        .expect("well-formed exports should have declarations");

    assert_eq!(union.origins(), &[exported_resource]);
    assert!(!union.origins().contains(&private_resource));
}

#[test]
fn exported_custom_type_keeps_only_selected_representation_defaults() {
    let common = origin("assets/common.svg");
    let first = origin("assets/first.svg");
    let second = origin("assets/second.svg");
    let nested = origin("assets/nested.svg");
    let state_default = origin("assets/state.svg");
    let unrelated = origin("assets/unrelated.svg");
    let sibling = origin("assets/sibling.svg");
    let package = StablePackageIdentity::project_local("resource-union-tests");
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        package.clone(),
        String::new(),
        ModuleRootRole::Support,
    );
    let shared_origin = StableModuleOriginIdentity::from_portable_path(
        package,
        String::new(),
        ModuleRootRole::Shared,
    );
    let state_origin = OriginTypeId::new(
        shared_origin.clone(),
        "State".to_owned(),
        OriginTypeCategory::Custom,
    );
    let sibling_origin = OriginTypeId::new(
        shared_origin,
        "Sibling".to_owned(),
        OriginTypeCategory::Custom,
    );
    let type_origin = OriginTypeId::new(
        module_origin.clone(),
        "Counter".to_owned(),
        OriginTypeCategory::Custom,
    );
    let details_origin = type_origin.with_member(CustomTypeMemberRouteSegment::CommonField(
        "details".to_owned(),
    ));
    let nested_origin = details_origin.with_member(CustomTypeMemberRouteSegment::CommonField(
        "metadata".to_owned(),
    ));
    let unrelated_origin = OriginTypeId::new(
        module_origin.clone(),
        "Unrelated".to_owned(),
        OriginTypeCategory::Custom,
    )
    .with_member(CustomTypeMemberRouteSegment::CommonField(
        "details".to_owned(),
    ));
    let field = |name: &str, resource: &StableResourceOriginId| PublicFieldTypeSlot {
        private: false,
        default_sites: Default::default(),
        binding_span: None,
        name: name.to_owned(),
        type_identity: CanonicalTypeIdentity::string(),
        folded_default: Some(PublicFoldedValue::String(OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Resource(resource.clone(), 0),
        ]))),
    };
    // The paired normal facade publishes State and Sibling. The support facade binds only
    // Counter and retains State under its original, non-hidden identity.
    let mut interface = PublicSemanticInterface {
        module_origin: module_origin.clone(),
        export_bindings: vec![ExportBinding::new(
            module_origin,
            PublicExportRoute::ROOT,
            "Counter".to_owned(),
            OriginDeclarationId::Type(type_origin.clone()),
        )],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![
            PublicDeclarationRecord {
                origin: OriginDeclarationId::Type(type_origin),
                synthetic_interface_provenance: Default::default(),
                semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
                    generic_parameters: Vec::new(),
                    fields: vec![
                        field("common", &common),
                        PublicFieldTypeSlot {
                            private: true,
                            default_sites: Default::default(),
                            binding_span: None,
                            name: "_state".to_owned(),
                            type_identity: CanonicalTypeIdentity::SourceNominal(
                                state_origin.clone(),
                            ),
                            folded_default: None,
                        },
                        PublicFieldTypeSlot {
                            private: false,
                            default_sites: Default::default(),
                            binding_span: None,
                            name: "details".to_owned(),
                            type_identity: CanonicalTypeIdentity::SourceNominal(
                                details_origin.clone(),
                            ),
                            folded_default: None,
                        },
                    ],
                    variants: vec![
                        PublicChoiceVariantSurface {
                            name: "First".to_owned(),
                            payload_fields: vec![field("image", &first)],
                        },
                        PublicChoiceVariantSurface {
                            name: "Second".to_owned(),
                            payload_fields: vec![field("image", &second)],
                        },
                    ],
                    receiver_methods: Vec::new(),
                    unselected_method_sites: Box::new([]),
                }),
            },
            PublicDeclarationRecord {
                origin: OriginDeclarationId::Type(details_origin),
                synthetic_interface_provenance: Default::default(),
                semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
                    generic_parameters: Vec::new(),
                    fields: vec![
                        PublicFieldTypeSlot {
                            private: false,
                            default_sites: Default::default(),
                            binding_span: None,
                            name: "name".to_owned(),
                            type_identity: CanonicalTypeIdentity::string(),
                            folded_default: None,
                        },
                        PublicFieldTypeSlot {
                            private: false,
                            default_sites: Default::default(),
                            binding_span: None,
                            name: "metadata".to_owned(),
                            type_identity: CanonicalTypeIdentity::SourceNominal(
                                nested_origin.clone(),
                            ),
                            folded_default: None,
                        },
                    ],
                    variants: Vec::new(),
                    receiver_methods: Vec::new(),
                    unselected_method_sites: Box::new([]),
                }),
            },
            PublicDeclarationRecord {
                origin: OriginDeclarationId::Type(nested_origin),
                synthetic_interface_provenance: Default::default(),
                semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
                    generic_parameters: Vec::new(),
                    fields: vec![field("image", &nested)],
                    variants: Vec::new(),
                    receiver_methods: Vec::new(),
                    unselected_method_sites: Box::new([]),
                }),
            },
            PublicDeclarationRecord {
                origin: OriginDeclarationId::Type(unrelated_origin),
                synthetic_interface_provenance: Default::default(),
                semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
                    generic_parameters: Vec::new(),
                    fields: vec![field("image", &unrelated)],
                    variants: Vec::new(),
                    receiver_methods: Vec::new(),
                    unselected_method_sites: Box::new([]),
                }),
            },
            PublicDeclarationRecord {
                origin: OriginDeclarationId::Type(state_origin.clone()),
                synthetic_interface_provenance: Default::default(),
                semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
                    generic_parameters: Vec::new(),
                    fields: vec![field("image", &state_default)],
                    variants: Vec::new(),
                    receiver_methods: Vec::new(),
                    unselected_method_sites: Box::new([]),
                }),
            },
            PublicDeclarationRecord {
                origin: OriginDeclarationId::Type(sibling_origin),
                synthetic_interface_provenance: Default::default(),
                semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
                    generic_parameters: Vec::new(),
                    fields: vec![field("image", &sibling)],
                    variants: Vec::new(),
                    receiver_methods: Vec::new(),
                    unselected_method_sites: Box::new([]),
                }),
            },
        ],
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };
    interface
        .declarations
        .sort_by(|left, right| left.origin.cmp(&right.origin));

    let mut union = ResourceOriginUnion::new();
    append_exported_interface_resources(&mut union, &interface)
        .expect("well-formed exports should have declarations");
    assert_eq!(
        union.origins(),
        &[common, first, second, nested, state_default],
        "State's default is live through Counter; unselected sibling records are not"
    );

    let state_origin = OriginDeclarationId::Type(state_origin);
    interface
        .declarations
        .retain(|declaration| declaration.origin != state_origin);
    let error = append_exported_interface_resources(&mut ResourceOriginUnion::new(), &interface)
        .expect_err("the selected representation must include State's declaration");
    assert_eq!(error.kind, InfrastructureFailureKind::Internal);
}

#[test]
fn package_export_join_rejects_export_without_public_declaration() {
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("resource-union-tests"),
        String::new(),
        ModuleRootRole::Normal,
    );
    let missing_constant = OriginConstantId::new(module_origin.clone(), "missing".to_owned());
    let interface = PublicSemanticInterface {
        module_origin: module_origin.clone(),
        export_bindings: vec![ExportBinding::new(
            module_origin,
            PublicExportRoute::ROOT,
            "missing".to_owned(),
            OriginDeclarationId::Constant(missing_constant),
        )],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };

    let mut union = ResourceOriginUnion::new();
    let error = append_exported_interface_resources(&mut union, &interface)
        .expect_err("an export binding without a declaration is malformed");

    assert_eq!(error.kind, InfrastructureFailureKind::Internal);
    assert!(error.message.contains("no matching public declaration"));
    assert!(union.is_empty());
}
