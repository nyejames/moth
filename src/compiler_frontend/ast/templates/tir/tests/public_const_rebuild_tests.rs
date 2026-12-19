//! Reference-time const-template rebuild tests.
//!
//! WHAT: checks that imported public const-template projections rebuild into the consumer's TIR
//!       with slot defaults, structural pieces and synthetic provenance intact.
//! WHY: head composition and slot routing only attach their semantics to rebuilt template
//!      expressions, so the projection-to-TIR conversion is its own invariant boundary.

use std::path::Path;

use super::super::FoldedConstTemplatePiece;
use super::super::TemplateIrBuilder;
use super::super::collect_tir_slot_schema_with_context;
use super::super::construction_output::ConstructionOutput;
use super::super::ids::TemplateIrId;
use super::super::node::{TemplateIrNode, TemplateIrNodeKind, TirSlotPlaceholder};
use super::super::overlays::TemplateViewContext;
use super::super::public_const_rebuild::{
    LocalPatternRebuild, rebuild_const_template_reference, rebuild_local_pattern,
};
use super::super::refs::{TemplateTirChildReference, TemplateWrapperReference};
use super::super::slot_composition::TirSlotContributions;
use super::super::slot_composition::schema::{
    attach_conditional_wrapper_set, expand_tir_slot_placeholders_into,
};
use super::super::slot_layout::collect_tir_slot_layout;
use super::super::store::TemplateIrStore;
use super::super::summary::TemplateIrSummary;
use super::super::view::TemplateTirPhase;
use crate::compiler_frontend::ast::ast_nodes::{LoopBindings, RangeEndKind, RangeLoopSpec};
use crate::compiler_frontend::ast::const_eval::FoldServices;
use crate::compiler_frontend::ast::const_values::ConstValueId;
use crate::compiler_frontend::ast::const_values::binding::{
    ProjectedConstTemplateValue, project_const_template_value,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValuePayload, ConstValueStore, ConstValueStoreError,
    StoredConstTemplate,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOperationView,
};
use crate::compiler_frontend::ast::module_ast::environment::builder::import_projection::values::{
    FoldedValueMaterialiser, materialize_owned_const_template, materialize_public_folded_value,
};
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, Style, Template, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity, CanonicalTypeProjectionContext,
    NominalOriginResolver, intern_canonical_builtin,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    InvalidTemplateStructureCode, InvalidTemplateStructureView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{CompilerStage, DiagnosticBag};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{NominalTypeId, TypeId, builtin_type_ids};
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::folded_template::{
    ConstTemplatePattern, LocalLeaves, SlotDefault, SlotReceiver, TemplateOutput,
    TemplatePatternKind, TemplatePiece, TemplateReceiverSite, TemplateSites, TemplateSlot,
};
use crate::compiler_frontend::folded_value::{
    FoldedValueGenericParameterResolver, FoldedValueProjectionContext, OwnedFoldedString,
    OwnedFoldedStringPiece, PublicConstTemplate, PublicConstTemplateKind, PublicConstTemplatePiece,
    PublicConstTemplateSlot, PublicFoldedValue, PublicTemplateSlotKey,
    convert_const_value_to_folded_value_with_sites, resolve_const_string_value,
};
use crate::compiler_frontend::module_compilation::DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS;
use crate::compiler_frontend::paths::module_resources::{ModuleResourceTable, ResourceId};
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOriginId,
};
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, OriginTypeId, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, FrozenIdentityHandle, LocalSpan, SourceId, SourceSpan,
};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::synthetic_interface_provenance::{
    SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity, SyntheticInterfaceProvenance,
};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

fn public_slot_default(default: Option<OwnedFoldedString>) -> PublicConstTemplate {
    public_slot_default_with_provenance(default, SyntheticInterfaceProvenance::empty())
}

fn public_slot_default_with_provenance(
    default: Option<OwnedFoldedString>,
    provenance: SyntheticInterfaceProvenance,
) -> PublicConstTemplate {
    PublicConstTemplate {
        kind: PublicConstTemplateKind::Wrapper,
        output: TemplateOutput::Text,
        receivers: vec![SlotReceiver {
            key: PublicTemplateSlotKey::Default,
            output: TemplateOutput::Text,
            consumes_value: true,
            replay_condition: None,
        }],
        pieces: vec![PublicConstTemplatePiece::Slot(PublicConstTemplateSlot {
            key: PublicTemplateSlotKey::Default,
            default: default.map(|text| SlotDefault {
                type_id: CanonicalTypeIdentity::Collection {
                    element: Box::new(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Char)),
                    fixed_capacity: None,
                },
                value: PublicFoldedValue::String(text),
                provenance,
            }),
            applied_child_wrappers: Vec::new(),
            child_wrappers: Vec::new(),
            skip_parent_child_wrappers: false,
        })],
        conditional_child_wrappers: Vec::new(),
        folded_provenance: Default::default(),
    }
}

/// Consumer services for importing a public template before rebuild reads it.
struct ImportFixture {
    types: TypeEnvironment,
    resources: ModuleResourceTable,
    paths: PathInternerFork,
}

impl ImportFixture {
    fn new() -> Self {
        Self {
            types: TypeEnvironment::new(),
            resources: ModuleResourceTable::new(),
            paths: PathInternerFork::empty(),
        }
    }

    fn import(
        &mut self,
        template: PublicConstTemplate,
        const_values: &mut ConstValueStore,
        strings: &mut StringTable,
    ) -> ConstValueId {
        materialize_public_folded_value(
            self,
            &PublicFoldedValue::ConstTemplate {
                template: Box::new(template),
                folded: None,
            },
            builtin_type_ids::STRING,
            const_values,
            strings,
            None,
        )
        .expect("public template imports")
    }
}

impl FoldedValueMaterialiser for ImportFixture {
    fn intern_resource_origin(
        &mut self,
        origin: &StableResourceOriginId,
        span: Option<SourceSpan>,
    ) -> Result<ResourceId, InfrastructureFailure> {
        Ok(self.resources.intern_origin(origin.clone(), span))
    }

    fn intern_canonical_type(
        &mut self,
        identity: &CanonicalTypeIdentity,
        _strings: &mut StringTable,
    ) -> Result<TypeId, ConstValueStoreError> {
        match identity {
            CanonicalTypeIdentity::Builtin(builtin) => {
                intern_canonical_builtin(*builtin, &mut self.types).ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "fixture builtin interns",
                    )
                    .into()
                })
            }
            CanonicalTypeIdentity::Collection {
                element,
                fixed_capacity,
            } => {
                let element = self.intern_canonical_type(element, _strings)?;
                Ok(self.types.intern_collection(element, *fixed_capacity))
            }
            _ => Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "fixture templates use only text types",
            )
            .into()),
        }
    }

    fn path_fork(&mut self) -> &mut PathInternerFork {
        &mut self.paths
    }

    fn type_environment(&self) -> &TypeEnvironment {
        &self.types
    }
}

fn text_piece(strings: &mut StringTable, text: &str) -> TemplatePiece<LocalLeaves> {
    TemplatePiece::Text(ConstStringValue::Text(strings.intern(text)))
}

/// Stores a projected local pattern exactly as module finalization publishes it.
fn store_projected(
    const_values: &mut ConstValueStore,
    pattern: ConstTemplatePattern<LocalLeaves>,
    folded: Option<ConstStringValue>,
) -> ConstValueId {
    const_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::Template {
                template: StoredConstTemplate::Portable {
                    pattern: Box::new(pattern),
                    authored_insert: None,
                    sites: None,
                },
                folded,
            },
            None,
        )
        .expect("projected template payload inserts")
}

fn rebuilt_placeholder(template: &Template, store: &TemplateIrStore) -> TirSlotPlaceholder {
    let template_ir = store
        .get_template(template.tir_reference.root)
        .expect("rebuilt template exists");
    let root = store
        .get_node(template_ir.root)
        .expect("rebuilt root exists");
    let TemplateIrNodeKind::Sequence { children } = &root.kind else {
        panic!("rebuilt const template root must be a sequence");
    };
    let [slot_id] = children.as_slice() else {
        panic!("rebuilt const template must contain exactly the authored slot");
    };
    match &store.get_node(*slot_id).expect("rebuilt slot exists").kind {
        TemplateIrNodeKind::Slot { placeholder } => placeholder.clone(),
        _ => panic!("rebuilt const template child must be a slot"),
    }
}

/// Builds the public eight-character collection output used by typed guard fixtures.
fn public_fixed_char_output() -> TemplateOutput<CanonicalTypeIdentity> {
    TemplateOutput::FixedText(CanonicalTypeIdentity::Collection {
        element: Box::new(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Char)),
        fixed_capacity: Some(8),
    })
}

#[test]
fn rebuilt_supplied_guard_body_inherits_the_receiving_output() {
    let mut store = TemplateIrStore::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let output = public_fixed_char_output();
    let template = PublicConstTemplate {
        kind: PublicConstTemplateKind::Wrapper,
        output: output.clone(),
        receivers: vec![SlotReceiver {
            key: PublicTemplateSlotKey::Positional(1),
            output: output.clone(),
            consumes_value: true,
            replay_condition: Some(vec![vec![PublicTemplateSlotKey::Named("show".to_owned())]]),
        }],
        pieces: vec![PublicConstTemplatePiece::SuppliedGuard {
            key: PublicTemplateSlotKey::Named("show".to_owned()),
            body: vec![PublicConstTemplatePiece::Slot(PublicConstTemplateSlot {
                key: PublicTemplateSlotKey::Positional(1),
                default: None,
                applied_child_wrappers: Vec::new(),
                child_wrappers: Vec::new(),
                skip_parent_child_wrappers: false,
            })],
        }],
        conditional_child_wrappers: Vec::new(),
        folded_provenance: Default::default(),
    };
    let value = ImportFixture::new().import(template, &mut const_values, &mut string_table);
    let rebuilt = rebuild_const_template_reference(
        value,
        &mut store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut PathInternerFork::empty(),
        None,
    )
    .expect("template payload rebuilds")
    .expect("template payload produces a template expression");
    let root_template = store
        .get_template(rebuilt.tir_reference.root)
        .expect("rebuilt template exists");
    assert!(matches!(
        root_template.output,
        ConstructionOutput::FixedText(_)
    ));
    let root_children = match &store
        .get_node(root_template.root)
        .expect("rebuilt root exists")
        .kind
    {
        TemplateIrNodeKind::Sequence { children } => children.clone(),
        other => panic!("rebuilt guard wrapper root must be a sequence, found {other:?}"),
    };
    let [guard_id] = root_children.as_slice() else {
        panic!("the rebuilt wrapper must keep its single guard piece");
    };
    let body_id = match &store.get_node(*guard_id).expect("guard exists").kind {
        TemplateIrNodeKind::SuppliedGuard { body, .. } => *body,
        other => panic!("rebuilt guard node expected, found {other:?}"),
    };
    let edge = store.get_node(body_id).expect("guard body edge exists");
    assert!(
        edge.inherits_slot_contract,
        "a rebuilt guard body must inherit its enclosing slot contract"
    );
    let TemplateIrNodeKind::ChildTemplate { reference, .. } = &edge.kind else {
        panic!("guard body must be a child-template edge");
    };
    let body_template = store
        .get_template(reference.root)
        .expect("guard body template exists");
    assert!(
        matches!(body_template.output, ConstructionOutput::FixedText(_)),
        "the guard body must keep the wrapper's typed output, found {:?}",
        body_template.output
    );
    assert_eq!(body_template.output, root_template.output);
    let schema = collect_tir_slot_schema_with_context(
        &store,
        rebuilt.tir_reference.root,
        TemplateViewContext::default(),
    )
    .expect("rebuilt guard wrapper schema collects");
    let receiver = schema
        .receiving_type(&SlotKey::Positional(1))
        .expect("the guard body slot keeps its receiver");
    assert_eq!(receiver.output, root_template.output);
}

#[test]
fn rebuilt_schema_restores_a_selected_away_value_consumer() {
    let mut store = TemplateIrStore::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let flag = SlotKey::Named(string_table.intern("flag"));
    let body = ConstStringValue::Text(string_table.intern("Y"));
    let owner_handle = FrozenIdentityHandle::new();
    let declaration_span = synthetic_guard_span(0, 4);
    let receiver_span = synthetic_guard_span(10, 4);
    let mut fixture = ImportFixture::new();
    let fixed_type = fixture
        .intern_canonical_type(
            &CanonicalTypeIdentity::Collection {
                element: Box::new(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Char)),
                fixed_capacity: Some(8),
            },
            &mut string_table,
        )
        .expect("fixture type interns");
    let pattern = ConstTemplatePattern::<LocalLeaves> {
        kind: TemplatePatternKind::Wrapper,
        output: TemplateOutput::Text,
        receivers: vec![SlotReceiver {
            key: flag,
            output: TemplateOutput::FixedText(fixed_type),
            consumes_value: true,
            replay_condition: None,
        }],
        pieces: vec![TemplatePiece::SuppliedGuard {
            key: flag,
            body: vec![TemplatePiece::Text(body)],
        }],
        conditional_child_wrappers: Vec::new(),
        folded_provenance: Default::default(),
    };
    let sites = TemplateSites {
        declaration: Some(declaration_span),
        receivers: vec![TemplateReceiverSite {
            span: Some(receiver_span),
            owner: Some(owner_handle.clone()),
        }]
        .into_boxed_slice(),
        owner: Some(owner_handle.clone()),
    };
    let value = const_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::Template {
                template: StoredConstTemplate::Portable {
                    pattern: Box::new(pattern),
                    authored_insert: None,
                    sites: Some(Box::new(sites)),
                },
                folded: None,
            },
            None,
        )
        .expect("projected template payload inserts");
    let rebuilt = rebuild_const_template_reference(
        value,
        &mut store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut PathInternerFork::empty(),
        None,
    )
    .expect("template payload rebuilds")
    .expect("template payload produces a template expression");
    let completed = store
        .completed_slot_schema(rebuilt.tir_reference.root, TemplateViewContext::default())
        .expect("rebuild remembers the completed schema");
    let receiving = completed
        .receiving_type(&flag)
        .expect("the completed schema keeps the published key");
    assert!(
        receiving.consumes_value(),
        "the declared value consumer must survive a pattern that kept only its guard"
    );
    assert!(
        matches!(receiving.output, ConstructionOutput::FixedText(_)),
        "the declared receiver output must survive a guard-only rebuilt key, found {:?}",
        receiving.output
    );
    assert_eq!(receiving.site().span, Some(receiver_span));
    let owner = receiving
        .site()
        .owner
        .expect("donor owner survives rebuild");
    assert_eq!(store.site_owners().handle(owner), owner_handle);
}

#[test]
fn rebuilt_receiver_sites_keep_their_own_donor_owner() {
    let mut store = TemplateIrStore::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let tone = SlotKey::Named(string_table.intern("tone"));
    let provider_handle =
        FrozenIdentityHandle::for_domain(StablePackageIdentity::project_local("provider"));
    let declaration_span = synthetic_guard_span(0, 4);
    let receiver_span = synthetic_guard_span(10, 4);
    let pattern = ConstTemplatePattern::<LocalLeaves> {
        kind: TemplatePatternKind::Wrapper,
        output: TemplateOutput::Text,
        receivers: vec![SlotReceiver {
            key: tone,
            output: TemplateOutput::Text,
            consumes_value: true,
            replay_condition: None,
        }],
        pieces: Vec::new(),
        conditional_child_wrappers: Vec::new(),
        folded_provenance: Default::default(),
    };
    let sites = TemplateSites {
        declaration: Some(declaration_span),
        receivers: vec![TemplateReceiverSite {
            span: Some(receiver_span),
            owner: Some(provider_handle.clone()),
        }]
        .into_boxed_slice(),
        owner: None,
    };
    let value = const_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::Template {
                template: StoredConstTemplate::Portable {
                    pattern: Box::new(pattern),
                    authored_insert: None,
                    sites: Some(Box::new(sites)),
                },
                folded: None,
            },
            None,
        )
        .expect("projected template payload inserts");
    let rebuilt = rebuild_const_template_reference(
        value,
        &mut store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut PathInternerFork::empty(),
        None,
    )
    .expect("template payload rebuilds")
    .expect("template payload produces a template expression");
    let template = store
        .get_template(rebuilt.tir_reference.root)
        .expect("rebuilt template exists");
    let declaration = template
        .declaration_site
        .expect("the rebuilt template keeps its declaration site");
    assert_eq!(declaration.span, Some(declaration_span));
    assert!(
        declaration.owner.is_none(),
        "a local declaration has no donor owner"
    );
    let completed = store
        .completed_slot_schema(rebuilt.tir_reference.root, TemplateViewContext::default())
        .expect("rebuild remembers the completed schema");
    let receiving = completed
        .receiving_type(&tone)
        .expect("the completed schema keeps the published key");
    assert_eq!(receiving.site().span, Some(receiver_span));
    let owner = receiving
        .site()
        .owner
        .expect("the receiver keeps its imported owner");
    assert_eq!(store.site_owners().handle(owner), provider_handle);
}

#[test]
fn rebuilt_owned_default_becomes_local_string_constant() {
    let mut store = TemplateIrStore::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let value = ImportFixture::new().import(
        public_slot_default(Some(OwnedFoldedString::Text("fallback".to_owned()))),
        &mut const_values,
        &mut string_table,
    );

    let template = rebuild_const_template_reference(
        value,
        &mut store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut PathInternerFork::empty(),
        None,
    )
    .expect("template payload rebuilds")
    .expect("template payload produces a template expression");
    let placeholder = rebuilt_placeholder(&template, &store);
    let default = placeholder.default.expect("rebuilt slot keeps its default");
    let (value, _) = resolve_const_string_value(&const_values, default)
        .expect("rebuilt default resolves through the local constant store");
    assert_eq!(
        value,
        &ConstStringValue::Text(string_table.intern("fallback"))
    );
}

#[test]
fn rebuilt_structural_default_preserves_piece_identity() {
    let mut store = TemplateIrStore::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let origin = StableResourceOriginId::module_owned(
        StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local("rebuild-test"),
            "pages".to_owned(),
            ModuleRootRole::Normal,
        ),
        PortableResourcePath::from_relative_logical_path(Path::new("assets/logo.svg"))
            .expect("test resource path is portable"),
    );
    let value = ImportFixture::new().import(
        public_slot_default(Some(OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Text("open".to_owned()),
            OwnedFoldedStringPiece::Resource(origin.clone()),
            OwnedFoldedStringPiece::SiteRoot,
        ]))),
        &mut const_values,
        &mut string_table,
    );

    let template = rebuild_const_template_reference(
        value,
        &mut store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut PathInternerFork::empty(),
        None,
    )
    .expect("structural template payload rebuilds")
    .expect("template payload produces a template expression");
    let placeholder = rebuilt_placeholder(&template, &store);
    let default = placeholder.default.expect("rebuilt slot keeps its default");
    let (value, _) = resolve_const_string_value(&const_values, default)
        .expect("rebuilt structural default resolves through the local store");
    let ConstStringValue::Pieces(pieces) = value else {
        panic!("structural default must stay piece-bearing");
    };
    assert!(matches!(
        pieces.as_slice(),
        [
            ConstStringPiece::Text(_),
            ConstStringPiece::Resource(_),
            ConstStringPiece::SiteRoot
        ]
    ));
}

#[test]
fn rebuilt_default_retains_synthetic_interface_provenance() {
    let mut store = TemplateIrStore::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let member = SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "source-config",
        "site_name",
    );
    let provenance = SyntheticInterfaceProvenance::single(member.clone());
    let value = ImportFixture::new().import(
        public_slot_default_with_provenance(
            Some(OwnedFoldedString::Text("fallback".to_owned())),
            provenance,
        ),
        &mut const_values,
        &mut string_table,
    );

    let template = rebuild_const_template_reference(
        value,
        &mut store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut PathInternerFork::empty(),
        None,
    )
    .expect("template payload rebuilds")
    .expect("template payload produces a template expression");
    let placeholder = rebuilt_placeholder(&template, &store);
    let default = placeholder.default.expect("rebuilt slot keeps its default");
    let (_, resolved) = resolve_const_string_value(&const_values, default)
        .expect("rebuilt default resolves through the local constant store");
    assert_eq!(
        resolved.members(),
        &[member],
        "the rebuilt local default must retain the donor constant's stable provenance"
    );
}

#[test]
fn rebuilt_explicit_empty_default_stays_present() {
    let mut store = TemplateIrStore::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let value = ImportFixture::new().import(
        public_slot_default(Some(OwnedFoldedString::Text(String::new()))),
        &mut const_values,
        &mut string_table,
    );

    let template = rebuild_const_template_reference(
        value,
        &mut store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut PathInternerFork::empty(),
        None,
    )
    .expect("template payload rebuilds")
    .expect("template payload produces a template expression");
    let placeholder = rebuilt_placeholder(&template, &store);
    let default = placeholder
        .default
        .expect("an authored empty default stays present rather than becoming absent");
    let (value, provenance) = resolve_const_string_value(&const_values, default)
        .expect("rebuilt empty default resolves through the local constant store");
    assert_eq!(value, &ConstStringValue::Text(string_table.intern("")));
    assert!(provenance.is_empty());
}

#[test]
fn rebuilt_supplied_guard_resolves_on_application() {
    let mut store = TemplateIrStore::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let disabled = string_table.intern("disabled");
    let template = PublicConstTemplate {
        kind: PublicConstTemplateKind::Wrapper,
        output: TemplateOutput::Text,
        receivers: vec![SlotReceiver {
            key: PublicTemplateSlotKey::Named("disabled".to_owned()),
            output: TemplateOutput::Text,
            consumes_value: false,
            replay_condition: None,
        }],
        pieces: vec![
            PublicConstTemplatePiece::Text(OwnedFoldedString::Text("before".to_owned())),
            PublicConstTemplatePiece::SuppliedGuard {
                key: PublicTemplateSlotKey::Named("disabled".to_owned()),
                body: vec![PublicConstTemplatePiece::Text(OwnedFoldedString::Text(
                    " disabled".to_owned(),
                ))],
            },
            PublicConstTemplatePiece::Text(OwnedFoldedString::Text("after".to_owned())),
        ],
        conditional_child_wrappers: Vec::new(),
        folded_provenance: Default::default(),
    };
    let value = ImportFixture::new().import(template, &mut const_values, &mut string_table);

    let rebuilt = rebuild_const_template_reference(
        value,
        &mut store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut PathInternerFork::empty(),
        None,
    )
    .expect("template payload rebuilds")
    .expect("template payload produces a template expression");
    let root = store
        .get_template(rebuilt.tir_reference.root)
        .expect("rebuilt template exists")
        .root;
    let children = match &store.get_node(root).expect("rebuilt root exists").kind {
        TemplateIrNodeKind::Sequence { children } => children.clone(),
        other => panic!("rebuilt const template root must be a sequence, found {other:?}"),
    };
    let [_, guard_id, _] = children.as_slice() else {
        panic!("rebuilt const template must keep the guard between its text runs");
    };
    let (key, body_id) = match &store.get_node(*guard_id).expect("guard exists").kind {
        TemplateIrNodeKind::SuppliedGuard { key, body } => (*key, *body),
        other => panic!("rebuilt guard node expected, found {other:?}"),
    };
    assert_eq!(key, SlotKey::Named(disabled));
    let body_reference = match &store
        .get_node(body_id)
        .expect("guard body edge exists")
        .kind
    {
        TemplateIrNodeKind::ChildTemplate { reference, .. } => *reference,
        other => panic!("guard body must be a child-template edge, found {other:?}"),
    };
    let body_root = store
        .get_template(body_reference.root)
        .expect("guard body template exists")
        .root;
    let body_children = match &store
        .get_node(body_root)
        .expect("guard body root exists")
        .kind
    {
        TemplateIrNodeKind::Sequence { children } => children.clone(),
        other => panic!("guard body root must be a sequence, found {other:?}"),
    };
    let [body_text] = body_children.as_slice() else {
        panic!("guard body must keep its authored text as its only piece");
    };
    let TemplateIrNodeKind::Text { text, .. } = &store
        .get_node(*body_text)
        .expect("guard body text exists")
        .kind
    else {
        panic!("guard body must keep its authored text");
    };
    assert_eq!(string_table.resolve(*text), " disabled");

    let (absent, _) = expand_tir_slot_placeholders_into(
        &mut store,
        &expression_builder,
        &const_values,
        rebuilt.tir_reference.root,
        &TirSlotContributions::default().replay_buckets(),
        &string_table,
    )
    .expect("an unrouted application should expand the rebuilt wrapper");
    let absent_children = match &store.get_node(absent).expect("expanded root exists").kind {
        TemplateIrNodeKind::Sequence { children } => children.clone(),
        other => panic!("expanded rebuilt wrapper root must be a sequence, found {other:?}"),
    };
    assert_eq!(
        absent_children.len(),
        2,
        "an unrouted guard must contribute no node, leaving only the surrounding text"
    );

    let mut routed = TirSlotContributions::default();
    routed.extend_nodes(&SlotKey::Named(disabled), []);
    let (present, _) = expand_tir_slot_placeholders_into(
        &mut store,
        &expression_builder,
        &const_values,
        rebuilt.tir_reference.root,
        &routed.replay_buckets(),
        &string_table,
    )
    .expect("a routed application should expand the rebuilt wrapper");
    let present_children = match &store.get_node(present).expect("expanded root exists").kind {
        TemplateIrNodeKind::Sequence { children } => children.clone(),
        other => panic!("expanded rebuilt wrapper root must be a sequence, found {other:?}"),
    };
    assert_eq!(
        present_children.len(),
        3,
        "a routed guard must select its authored body at the authored position"
    );
    let selected_reference = match &store
        .get_node(present_children[1])
        .expect("selected guard body exists")
        .kind
    {
        TemplateIrNodeKind::ChildTemplate { reference, .. } => *reference,
        other => panic!("selected guard body must be a child-template edge, found {other:?}"),
    };
    assert_eq!(
        selected_reference.root, body_reference.root,
        "the routed application must replay the rebuilt guard body"
    );
}

/// Builds one wrapper whose ordinary nested child contains only an open guard.
///
/// WHAT: with `nested`, the outer guard's body template contains a second open guard instead of
///       text, exercising the child boundary inside a guard body as well as beside it.
/// WHY: public projection must retain composition structure that renders no output, and the
///      nested guard is the smallest shape where two such boundaries meet.
fn nested_guard_projection_fixture(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    nested: bool,
) -> (TemplateIrId, StringId, StringId) {
    let flag = string_table.intern("flag");
    let inner = string_table.intern("inner");
    let body_text = string_table.intern("X");
    let before = string_table.intern("[");
    let after = string_table.intern("]");

    let mut builder = TemplateIrBuilder::new(store);
    let body_text_node =
        builder.push_text_node(body_text, "X".len(), TemplateSegmentOrigin::Body, None);
    let inner_body = builder.finish_template(
        body_text_node,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    let inner_body_edge = builder.push_child_template_node_with_reference(
        TemplateTirChildReference::new(
            inner_body,
            TemplateTirPhase::Composed,
            TemplateViewContext::default(),
        ),
        None,
    );
    let inner_guard =
        builder.push_supplied_guard_node(SlotKey::Named(inner), inner_body_edge, None);

    let outer_body_root = if nested {
        let body_guard_root = builder.push_sequence_node(vec![inner_guard], None);
        builder.finish_template(
            body_guard_root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    } else {
        let body_text_node =
            builder.push_text_node(body_text, "X".len(), TemplateSegmentOrigin::Body, None);
        builder.finish_template(
            body_text_node,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    let outer_body_edge = builder.push_child_template_node_with_reference(
        TemplateTirChildReference::new(
            outer_body_root,
            TemplateTirPhase::Composed,
            TemplateViewContext::default(),
        ),
        None,
    );
    let outer_guard = builder.push_supplied_guard_node(SlotKey::Named(flag), outer_body_edge, None);

    // The guard is nested one ordinary child template below the exported wrapper.
    let child_root = builder.push_sequence_node(vec![outer_guard], None);
    let child = builder.finish_template(
        child_root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    let child_edge = builder.push_child_template_node_with_reference(
        TemplateTirChildReference::new(
            child,
            TemplateTirPhase::Composed,
            TemplateViewContext::default(),
        ),
        None,
    );
    let before_node = builder.push_text_node(before, "[".len(), TemplateSegmentOrigin::Body, None);
    let after_node = builder.push_text_node(after, "]".len(), TemplateSegmentOrigin::Body, None);
    let root = builder.push_sequence_node(vec![before_node, child_edge, after_node], None);
    let wrapper = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    (wrapper, flag, inner)
}

#[test]
fn projected_no_output_child_guard_survives_projection_and_rebuild() {
    for nested in [false, true] {
        let mut store = TemplateIrStore::new();
        let mut expression_builder = AstExpressionBuilder::new().unwrap();
        let mut const_values = ConstValueStore::default();
        let mut string_table = StringTable::new();
        let (wrapper, flag, inner) =
            nested_guard_projection_fixture(&mut store, &mut string_table, nested);
        let projected = project_fixture(
            wrapper,
            &store,
            &mut expression_builder,
            &mut const_values,
            &mut string_table,
        )
        .expect("the wrapper should project publicly");
        let pattern = projected
            .pattern
            .expect("a wrapper template with an unresolved guard should publish a pattern");

        let x = text_piece(&mut string_table, "X");
        let expected_inner_body = if nested {
            vec![TemplatePiece::SuppliedGuard {
                key: SlotKey::Named(inner),
                body: vec![x],
            }]
        } else {
            vec![x]
        };
        assert_eq!(
            pattern.pieces,
            vec![
                text_piece(&mut string_table, "["),
                TemplatePiece::SuppliedGuard {
                    key: SlotKey::Named(flag),
                    body: expected_inner_body,
                },
                text_piece(&mut string_table, "]"),
            ],
            "a guard behind a no-output child boundary must keep its key and body (nested={nested})"
        );

        let value = store_projected(&mut const_values, pattern, projected.folded);
        let rebuilt = rebuild_const_template_reference(
            value,
            &mut store,
            &mut expression_builder,
            &mut const_values,
            &mut string_table,
            &mut PathInternerFork::empty(),
            None,
        )
        .expect("template payload rebuilds")
        .expect("template payload produces a template expression");
        let root = store
            .get_template(rebuilt.tir_reference.root)
            .expect("rebuilt template exists")
            .root;
        let children = match &store.get_node(root).expect("rebuilt root exists").kind {
            TemplateIrNodeKind::Sequence { children } => children.clone(),
            other => panic!("rebuilt wrapper root must be a sequence, found {other:?}"),
        };
        let [_, guard_id, _] = children.as_slice() else {
            panic!("the rebuilt wrapper must keep the guard between its text runs");
        };
        let (key, body_id) = match &store.get_node(*guard_id).expect("guard exists").kind {
            TemplateIrNodeKind::SuppliedGuard { key, body } => (*key, *body),
            other => panic!("rebuilt guard node expected, found {other:?}"),
        };
        assert_eq!(key, SlotKey::Named(flag));
        let body_reference = match &store
            .get_node(body_id)
            .expect("guard body edge exists")
            .kind
        {
            TemplateIrNodeKind::ChildTemplate { reference, .. } => *reference,
            other => panic!("guard body must be a child-template edge, found {other:?}"),
        };
        let body_root = store
            .get_template(body_reference.root)
            .expect("guard body template exists")
            .root;
        let body_children = match &store
            .get_node(body_root)
            .expect("guard body root exists")
            .kind
        {
            TemplateIrNodeKind::Sequence { children } => children.clone(),
            other => panic!("guard body root must be a sequence, found {other:?}"),
        };
        if nested {
            let [inner_guard_id] = body_children.as_slice() else {
                panic!("the nested guard body must contain exactly the inner guard");
            };
            let (inner_key, inner_body_id) = match &store
                .get_node(*inner_guard_id)
                .expect("inner guard exists")
                .kind
            {
                TemplateIrNodeKind::SuppliedGuard { key, body } => (*key, *body),
                other => panic!("rebuilt inner guard node expected, found {other:?}"),
            };
            assert_eq!(inner_key, SlotKey::Named(inner));
            assert!(matches!(
                &store
                    .get_node(inner_body_id)
                    .expect("inner guard body exists")
                    .kind,
                TemplateIrNodeKind::ChildTemplate { .. }
            ));
        } else {
            let [text_id] = body_children.as_slice() else {
                panic!("the guard body must keep its authored text as its only piece");
            };
            let TemplateIrNodeKind::Text { text, .. } = &store
                .get_node(*text_id)
                .expect("guard body text exists")
                .kind
            else {
                panic!("guard body must keep its authored text");
            };
            assert_eq!(string_table.resolve(*text), "X");
        }
    }
}

/// Builds a wrapper whose only content is an unresolved guard around one provenance-bearing
/// dynamic expression.
///
/// WHAT: the guard body template is exactly a dynamic constant expression tagged with a
///       project-context member; the guard renders nothing at compile time.
/// WHY: the expression is the projection's only provenance source, and it can reach the
///      export-boundary checks only through the retained guard body.
fn guarded_expression_projection_fixture(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    member: SyntheticInterfaceMemberIdentity,
) -> TemplateIrId {
    let flag = string_table.intern("flag");
    let guarded = string_table.intern("guarded");
    let mut builder = TemplateIrBuilder::new(store);
    let expression = expression_builder
        .string_slice(const_values, guarded, None, ValueMode::ImmutableOwned)
        .expect("the guarded expression constructs")
        .id();
    let expression = expression_builder
        .with_synthetic_interface_provenance(
            expression_builder.own(expression),
            SyntheticInterfaceProvenance::single(member),
        )
        .expect("the guarded expression accepts synthetic provenance")
        .id();
    let expression_node =
        builder.push_dynamic_expression_node(expression, TemplateSegmentOrigin::Body, None);
    let guard_body = builder.finish_template(
        expression_node,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    let guard_body_edge = builder.push_child_template_node_with_reference(
        TemplateTirChildReference::new(
            guard_body,
            TemplateTirPhase::Composed,
            TemplateViewContext::default(),
        ),
        None,
    );
    let guard = builder.push_supplied_guard_node(SlotKey::Named(flag), guard_body_edge, None);
    let root = builder.push_sequence_node(vec![guard], None);
    builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    )
}

#[test]
fn projected_guard_body_expression_provenance_reaches_projection() {
    let mut store = TemplateIrStore::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let member = SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "source-config",
        "guarded_site_name",
    );
    let wrapper = guarded_expression_projection_fixture(
        &mut store,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
        member.clone(),
    );
    let projected = project_fixture(
        wrapper,
        &store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
    )
    .expect("the guard-only wrapper should project publicly");
    assert_eq!(
        projected.provenance.members(),
        std::slice::from_ref(&member),
        "an expression used only inside an unresolved guard body must still contribute its \
         synthetic-interface provenance to the projection"
    );
    let pattern = projected
        .pattern
        .expect("the wrapper should publish a pattern");
    assert!(pattern.folded_provenance.is_empty());
    assert_eq!(
        pattern.pieces,
        vec![TemplatePiece::SuppliedGuard {
            key: SlotKey::Named(string_table.intern("flag")),
            body: vec![
                TemplatePiece::Provenance(SyntheticInterfaceProvenance::single(member)),
                text_piece(&mut string_table, "guarded"),
            ],
        }],
        "the guard keeps its key and its folded expression body"
    );
}

/// Creates a synthetic, source-qualified span for a hand-built TIR guard.
fn synthetic_guard_span(start: u32, length: u32) -> SourceSpan {
    let mut span_builder = ExtendedSpanBuilder::new();
    SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::exact(start, length, &mut span_builder).expect("synthetic test span should fit"),
    )
}

/// Builds a wrapper whose conditional child owns an `IfChildEmits` wrapper set and holds only
/// an unresolved guard.
///
/// WHAT: the exported wrapper is `[ [if true: <guarded child>] ]`, and the child template carries
///       a conditional child-wrapper set that renders `<i>` around anything it emits.
/// WHY: the guard renders nothing at compile time, so the conditional child wrappers are skipped;
///      the public projection must refuse to promote the guard out of that skipped wrapper.
fn conditioned_child_guard_projection_fixture(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> (TemplateIrId, SourceSpan) {
    let flag = string_table.intern("flag");
    let open_bracket = string_table.intern("[");
    let close_bracket = string_table.intern("]");
    let open_tag = string_table.intern("<i>");
    let close_tag = string_table.intern("</i>");
    let x = string_table.intern("X");
    let guard_span = synthetic_guard_span(10, 6);

    let mut builder = TemplateIrBuilder::new(store);

    // The wrapper set that would apply around the child whenever it emits output.
    let wrapper_slot = builder.push_slot_node(SlotKey::Default, None);
    let wrapper_open = builder.push_text_node(open_tag, 3, TemplateSegmentOrigin::Body, None);
    let wrapper_close = builder.push_text_node(close_tag, 4, TemplateSegmentOrigin::Body, None);
    let wrapper_root =
        builder.push_sequence_node(vec![wrapper_open, wrapper_slot, wrapper_close], None);
    let wrapper_template = builder.finish_template(
        wrapper_root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    let wrapper_set = builder
        .store
        .push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
            wrapper_template,
            TemplateTirPhase::Composed,
            TemplateViewContext::default(),
        )]);

    // The guarded child renders nothing unless `flag` is supplied; its body is `X`.
    let x_node = builder.push_text_node(x, 1, TemplateSegmentOrigin::Body, None);
    let guard_body = builder.finish_template(
        x_node,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    let guard_body_edge = builder.push_child_template_node_with_reference(
        TemplateTirChildReference::new(
            guard_body,
            TemplateTirPhase::Composed,
            TemplateViewContext::default(),
        ),
        None,
    );
    let guard =
        builder.push_supplied_guard_node(SlotKey::Named(flag), guard_body_edge, Some(guard_span));
    let guard_template = builder.finish_template(
        guard,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    let guard_child = builder.push_child_template_node_with_reference(
        TemplateTirChildReference::new(
            guard_template,
            TemplateTirPhase::Composed,
            TemplateViewContext::default(),
        ),
        None,
    );
    let conditioned_child = attach_conditional_wrapper_set(builder.store, guard_child, wrapper_set)
        .expect("the guard child accepts a conditional wrapper set");

    let condition = expression_builder
        .bool(const_values, true, None, ValueMode::ImmutableOwned)
        .expect("the test condition constructs")
        .id();
    let conditional = builder.push_conditional_node(
        TemplateBranchSelector::Bool(condition),
        conditioned_child,
        None,
    );

    let open_node = builder.push_text_node(open_bracket, 1, TemplateSegmentOrigin::Body, None);
    let close_node = builder.push_text_node(close_bracket, 1, TemplateSegmentOrigin::Body, None);
    let root = builder.push_sequence_node(vec![open_node, conditional, close_node], None);
    let wrapper = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    (wrapper, guard_span)
}

/// Builds a wrapper whose loop body is only an unresolved guard and whose aggregate wrapper
/// carries the head prefix.
///
/// WHAT: models `["prefix", loop 0 to 1 |i|: [$supplied flag: X]]`: the loop emits nothing at
///       compile time, so its aggregate wrapper (`prefix` + aggregate output) is skipped.
/// WHY: the guard still reaches the projection, and the public pieces cannot carry the skipped
///      aggregate wrapper.
fn loop_guard_projection_fixture(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> (TemplateIrId, SourceSpan) {
    let flag = string_table.intern("flag");
    let prefix = string_table.intern("prefix");
    let x = string_table.intern("X");
    let guard_span = synthetic_guard_span(20, 6);

    let mut builder = TemplateIrBuilder::new(store);

    let x_node = builder.push_text_node(x, 1, TemplateSegmentOrigin::Body, None);
    let guard_body = builder.finish_template(
        x_node,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    let guard_body_edge = builder.push_child_template_node_with_reference(
        TemplateTirChildReference::new(
            guard_body,
            TemplateTirPhase::Composed,
            TemplateViewContext::default(),
        ),
        None,
    );
    let guard =
        builder.push_supplied_guard_node(SlotKey::Named(flag), guard_body_edge, Some(guard_span));

    let aggregate_output = builder.store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::AggregateOutput,
        None,
    ));
    let prefix_node = builder.push_text_node(prefix, 6, TemplateSegmentOrigin::Body, None);
    let aggregate_wrapper = builder.push_sequence_node(vec![prefix_node, aggregate_output], None);
    let header = TemplateLoopHeader::Range {
        bindings: Box::new(LoopBindings {
            item: None,
            index: None,
        }),
        range: Box::new(RangeLoopSpec {
            start: i32_expression(expression_builder, const_values, 0),
            end: i32_expression(expression_builder, const_values, 1),
            step: None,
            end_kind: RangeEndKind::Exclusive,
            domain: NumericScalar::Fixed(FixedScalar::I32),
            fast_math: false,
        }),
    };
    let loop_node = builder.push_loop_node(header, guard, Some(aggregate_wrapper), None);
    let wrapper = builder.finish_template(
        loop_node,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    (wrapper, guard_span)
}

fn i32_expression(
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    value: i64,
) -> crate::compiler_frontend::ast::expressions::expression_store::ExprId {
    let value =
        FixedScalarValue::signed(FixedScalar::I32, value).expect("the test loop bound fits I32");
    expression_builder
        .fixed_scalar(const_values, value, None, ValueMode::ImmutableOwned)
        .expect("the test loop bound constructs")
        .id()
}

fn project_fixture(
    wrapper: TemplateIrId,
    store: &TemplateIrStore,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
) -> Result<ProjectedConstTemplateValue, ConstValueStoreError> {
    let template = Template {
        tir_reference: super::super::refs::TemplateTirReference {
            root: wrapper,
            phase: TemplateTirPhase::Composed,
            context: TemplateViewContext::default(),
        },
        span: None,
        body_only_directive_span: None,
    };
    project_const_template_value(
        &template,
        store,
        expression_builder,
        const_values,
        FoldServices::new(string_table, None, None),
        DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS,
        None,
    )
}

/// Asserts that projection refused a guard that would cross a skipped output-conditioned wrapper.
///
/// WHAT: requires the template-structure diagnostic, its reason code and the guard's authored span.
/// WHY: the refusal must stay a typed source diagnostic; a generic infrastructure error or a
///      silent projection would both rebuild a template with different output.
fn assert_guard_projection_refusal(
    result: Result<ProjectedConstTemplateValue, ConstValueStoreError>,
    expected_span: SourceSpan,
    shape: &str,
) {
    let Err(error) = result else {
        panic!("{shape}: a guard promoted across a skipped wrapper must not project");
    };
    let ConstValueStoreError::Diagnostic(diagnostic) = error else {
        panic!("{shape}: the refusal must use the source-diagnostic lane, got {error:?}");
    };
    let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let view = compact
        .first()
        .expect("the projection refusal should compact into one diagnostic");
    let facts = view
        .family_view::<InvalidTemplateStructureView>()
        .expect("the refusal should use the template-structure family");
    assert_eq!(
        facts.reason,
        InvalidTemplateStructureCode::SuppliedGuardAcrossSkippedWrapper,
        "{shape}: the refusal should name the skipped-wrapper guard rule"
    );
    assert!(
        matches!(view.primary_site(), SiteRef::Local(span) if span == expected_span),
        "{shape}: the refusal should point at the guard's authored span"
    );
}

#[test]
fn suppressed_child_wrapper_guard_projection_is_rejected() {
    let mut store = TemplateIrStore::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let (wrapper, guard_span) = conditioned_child_guard_projection_fixture(
        &mut store,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );
    let result = project_fixture(
        wrapper,
        &store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
    );
    assert_guard_projection_refusal(result, guard_span, "conditional child wrapper");
}

#[test]
fn skipped_loop_aggregate_guard_projection_is_rejected() {
    let mut store = TemplateIrStore::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let (wrapper, guard_span) = loop_guard_projection_fixture(
        &mut store,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );
    let result = project_fixture(
        wrapper,
        &store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
    );
    assert_guard_projection_refusal(result, guard_span, "loop aggregate wrapper");
}

#[test]
fn root_conditional_wrapper_guard_projection_keeps_published_wrappers() {
    // The projection root republishes its own conditional wrapper set, so a guard it would have
    // wrapped may still project: rebuild restores the wrapper set and the application applies it
    // around whatever the guard emits. Only wrappers that exist inside the fold are refused.
    let mut store = TemplateIrStore::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let flag = string_table.intern("flag");
    let open_tag = string_table.intern("<i>");
    let close_tag = string_table.intern("</i>");
    let x = string_table.intern("X");

    let wrapper = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot = builder.push_slot_node(SlotKey::Default, None);
        let open = builder.push_text_node(open_tag, 3, TemplateSegmentOrigin::Body, None);
        let close = builder.push_text_node(close_tag, 4, TemplateSegmentOrigin::Body, None);
        let wrapper_root = builder.push_sequence_node(vec![open, slot, close], None);
        let wrapper_template = builder.finish_template(
            wrapper_root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        );
        let wrapper_set =
            builder
                .store
                .push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
                    wrapper_template,
                    TemplateTirPhase::Composed,
                    TemplateViewContext::default(),
                )]);

        let x_node = builder.push_text_node(x, 1, TemplateSegmentOrigin::Body, None);
        let guard_body = builder.finish_template(
            x_node,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        );
        let guard_body_edge = builder.push_child_template_node_with_reference(
            TemplateTirChildReference::new(
                guard_body,
                TemplateTirPhase::Composed,
                TemplateViewContext::default(),
            ),
            None,
        );
        let guard = builder.push_supplied_guard_node(SlotKey::Named(flag), guard_body_edge, None);
        // The guard is the root's only content, so the root emits no output and its
        // conditional wrapper set is skipped by the fold.
        let root = builder.push_sequence_node(vec![guard], None);
        let wrapper = builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        );
        builder
            .store
            .set_conditional_child_wrapper_set(wrapper, wrapper_set)
            .expect("the projection root accepts a conditional wrapper set");
        wrapper
    };

    let projected = project_fixture(
        wrapper,
        &store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
    )
    .expect("a root-level conditional wrapper does not lose structure");
    let pattern = projected
        .pattern
        .expect("the wrapper should publish a pattern");
    assert_eq!(
        pattern.pieces,
        vec![TemplatePiece::SuppliedGuard {
            key: SlotKey::Named(flag),
            body: vec![text_piece(&mut string_table, "X")],
        }],
        "the guard keeps its authored position at the projection root"
    );
    assert_eq!(
        pattern.conditional_child_wrappers.len(),
        1,
        "the root's skipped conditional wrapper set must stay in the published pattern"
    );

    let value = store_projected(&mut const_values, pattern, projected.folded);
    let rebuilt = rebuild_const_template_reference(
        value,
        &mut store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut PathInternerFork::empty(),
        None,
    )
    .expect("template payload rebuilds")
    .expect("template payload produces a template expression");
    let rebuilt_template = store
        .get_template(rebuilt.tir_reference.root)
        .expect("rebuilt template exists");
    let rebuilt_wrapper_set = rebuilt_template
        .conditional_child_wrapper_set
        .expect("rebuild restores the published conditional wrapper set");
    assert_eq!(
        store
            .get_wrapper_set(rebuilt_wrapper_set)
            .expect("the rebuilt wrapper set exists")
            .wrappers
            .len(),
        1,
        "the rebuilt template keeps exactly the authored conditional wrapper"
    );
}

#[test]
fn local_open_initializer_publishes_its_ordered_run_once() {
    use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;
    let source = "Record = |value I32|\n\
        number #{this Record -> I32: return this.value}\n\
        divide #{n I32 -> I32: return 6 // n}\n\
        frame #[I32] = [:[divide(2)][$slot key]]\n\
        out #[I32] = [frame:[$in key:[divide(1)]]]\n\
        result = out\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let mut published_members = None;
    for index in 0..ast.const_values.value_count() {
        let id = ast.const_values.value_id_at(index).expect("value index");
        let Some(ConstValuePayload::Template {
            template: StoredConstTemplate::Local { pattern, .. },
            ..
        }) = ast.const_values.payload(id)
        else {
            continue;
        };
        let splice = pattern
            .pieces
            .iter()
            .find_map(|piece| match piece {
                TemplatePiece::Splice(value) => Some(*value),
                _ => None,
            })
            .expect("local open initializer stores its ordered run as a splice");
        let Some(ConstValuePayload::Collection(members)) = ast.const_values.payload(splice) else {
            panic!("local open initializer staged a non-collection splice");
        };
        published_members = Some(members.clone());
        break;
    }
    let members = published_members.expect("local open initializer template is stored");
    assert_eq!(members.len(), 1, "fixture contributes one ordered member");
    let matching_collections = (0..ast.const_values.value_count())
        .filter_map(|index| {
            let id = ast.const_values.value_id_at(index).expect("value index");
            match ast.const_values.payload(id)? {
                ConstValuePayload::Collection(items) if items.as_slice() == members.as_slice() => {
                    Some(id)
                }
                _ => None,
            }
        })
        .count();
    assert_eq!(
        matching_collections, 1,
        "the selected ordered run publishes one collection membership"
    );
}

struct NoNominalOrigins;

impl NominalOriginResolver for NoNominalOrigins {
    fn resolve_nominal_origin(
        &self,
        nominal_id: NominalTypeId,
    ) -> Result<OriginTypeId, InfrastructureFailure> {
        Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            format!("fixture nominal {nominal_id:?} has no exported origin"),
        ))
    }
}

#[test]
fn published_nested_decorator_keeps_donor_site_through_export_import_and_rebuild() {
    let mut string_table = StringTable::new();
    let task = SlotKey::Named(string_table.intern("task"));
    let tone = SlotKey::Named(string_table.intern("tone"));
    let declaration_span = synthetic_guard_span(0, 4);
    let task_span = synthetic_guard_span(10, 4);
    let tone_span = synthetic_guard_span(20, 4);
    let donor_package = StablePackageIdentity::project_local("tones");
    let donor_handle = FrozenIdentityHandle::for_domain(donor_package.clone());

    let mut fixture = ImportFixture::new();
    let fixed_type = fixture
        .intern_canonical_type(
            &CanonicalTypeIdentity::Collection {
                element: Box::new(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Char)),
                fixed_capacity: Some(8),
            },
            &mut string_table,
        )
        .expect("fixture fixed type interns");
    let decorator_pattern = ConstTemplatePattern::<LocalLeaves> {
        kind: TemplatePatternKind::Wrapper,
        output: TemplateOutput::Text,
        receivers: vec![SlotReceiver {
            key: tone,
            output: TemplateOutput::FixedText(fixed_type),
            consumes_value: true,
            replay_condition: None,
        }],
        pieces: vec![TemplatePiece::Slot(TemplateSlot {
            key: tone,
            default: None,
            applied_child_wrappers: Vec::new(),
            child_wrappers: Vec::new(),
            skip_parent_child_wrappers: false,
        })],
        conditional_child_wrappers: Vec::new(),
        folded_provenance: Default::default(),
    };
    let outer_pattern = ConstTemplatePattern::<LocalLeaves> {
        kind: TemplatePatternKind::Wrapper,
        output: TemplateOutput::Text,
        receivers: vec![
            SlotReceiver {
                key: task,
                output: TemplateOutput::Text,
                consumes_value: true,
                replay_condition: None,
            },
            SlotReceiver {
                key: tone,
                output: TemplateOutput::FixedText(fixed_type),
                consumes_value: true,
                replay_condition: None,
            },
        ],
        pieces: vec![TemplatePiece::Slot(TemplateSlot {
            key: task,
            default: None,
            applied_child_wrappers: Vec::new(),
            child_wrappers: vec![decorator_pattern],
            skip_parent_child_wrappers: false,
        })],
        conditional_child_wrappers: Vec::new(),
        folded_provenance: Default::default(),
    };
    let donor_sites = TemplateSites {
        declaration: Some(declaration_span),
        receivers: vec![
            TemplateReceiverSite {
                span: Some(task_span),
                owner: Some(donor_handle.clone()),
            },
            TemplateReceiverSite {
                span: Some(tone_span),
                owner: Some(donor_handle.clone()),
            },
        ]
        .into_boxed_slice(),
        owner: Some(donor_handle.clone()),
    };
    let mut donor_values = ConstValueStore::default();
    let donor_value = donor_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::Template {
                template: StoredConstTemplate::Portable {
                    pattern: Box::new(outer_pattern.clone()),
                    authored_insert: None,
                    sites: Some(Box::new(donor_sites)),
                },
                folded: None,
            },
            None,
        )
        .expect("donor template payload inserts");
    let external_registry = ExternalPackageRegistry::new();
    let nominal_origins = NoNominalOrigins;
    let projection = CanonicalTypeProjectionContext::new(
        &nominal_origins,
        &FoldedValueGenericParameterResolver,
        &external_registry,
    );
    let export_context = FoldedValueProjectionContext {
        type_environment: &fixture.types,
        string_table: &string_table,
        projection_context: &projection,
        resources: None,
        path_fork: &fixture.paths,
    };
    let (public_value, _, published_sites) =
        convert_const_value_to_folded_value_with_sites(&donor_values, donor_value, &export_context)
            .expect("donor template exports");
    assert_eq!(
        published_sites.len(),
        1,
        "one template value publishes its sites once"
    );
    let published_sites = published_sites
        .into_iter()
        .next()
        .expect("the template value published sites");
    assert_eq!(published_sites.declaration, Some(declaration_span));
    let receiver_spans = published_sites
        .receivers
        .iter()
        .map(|site| site.span)
        .collect::<Vec<_>>();
    assert_eq!(receiver_spans, vec![Some(task_span), Some(tone_span)]);
    assert!(
        published_sites
            .receivers
            .iter()
            .all(|site| site.owner.as_ref() == Some(&donor_package)),
        "published receiver sites keep their donor package"
    );
    let PublicFoldedValue::ConstTemplate {
        template: public_template,
        folded,
    } = public_value
    else {
        panic!("expected the exported set to hold one const template");
    };
    let imported_site_owner = published_sites
        .owner
        .as_ref()
        .map(|package| FrozenIdentityHandle::for_domain(package.clone()));
    let imported_sites = TemplateSites {
        declaration: published_sites.declaration,
        receivers: published_sites
            .receivers
            .iter()
            .map(|site| TemplateReceiverSite {
                span: site.span,
                owner: site
                    .owner
                    .as_ref()
                    .map(|package| FrozenIdentityHandle::for_domain(package.clone())),
            })
            .collect::<Vec<_>>()
            .into_boxed_slice(),
        owner: imported_site_owner,
    };
    let mut const_values = ConstValueStore::default();
    let (_, payload) = materialize_owned_const_template(
        &mut fixture,
        &public_template,
        Some(Box::new(imported_sites)),
        folded.as_ref(),
        &mut const_values,
        &mut string_table,
        None,
    )
    .expect("exported template materialises into the consumer store");
    let imported_value = const_values
        .insert_resolved(builtin_type_ids::STRING, payload, None)
        .expect("materialised template payload inserts");
    let mut store = TemplateIrStore::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let rebuilt = rebuild_const_template_reference(
        imported_value,
        &mut store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut PathInternerFork::empty(),
        None,
    )
    .expect("imported template rebuilds")
    .expect("imported template produces a template expression");

    let outer = store
        .get_template(rebuilt.tir_reference.root)
        .expect("rebuilt outer template exists");
    let TemplateIrNodeKind::Sequence { children } = &store
        .get_node(outer.root)
        .expect("rebuilt outer root exists")
        .kind
    else {
        panic!("rebuilt outer template root should be a sequence");
    };
    let inner_set = children
        .iter()
        .find_map(
            |child| match &store.get_node(*child).expect("child node exists").kind {
                TemplateIrNodeKind::Slot { placeholder } => placeholder.child_wrapper_set,
                _ => None,
            },
        )
        .expect("the rebuilt task occurrence keeps its decorator wrapper set");
    let inner_root = store
        .get_wrapper_set(inner_set)
        .expect("the decorator wrapper set exists")
        .wrappers
        .first()
        .expect("the decorator wrapper set holds one wrapper")
        .root;
    let inner_completed = store
        .completed_slot_schema(inner_root, TemplateViewContext::default())
        .expect("the rebuilt decorator keeps its completed schema");
    assert!(
        inner_completed
            .receiving_type(&tone)
            .expect("the decorator declares its named tone slot")
            .site()
            .span
            .is_none(),
        "the nested wrapper pattern is rebuilt without its own receiver sites"
    );

    let wrapper_set = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        rebuilt.tir_reference.root,
        TemplateTirPhase::Finalized,
        TemplateViewContext::default(),
    )]);
    let placeholder = TirSlotPlaceholder::with_wrapper_sets(
        SlotKey::Default,
        store.next_slot_occurrence_id(),
        None,
        None,
        Some(wrapper_set),
        false,
    );
    let consumer_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_tir_slot_placeholder_node(placeholder, None)
    };
    let consumer = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.finish_template(
            consumer_root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    let schema = collect_tir_slot_layout(&store, consumer)
        .expect("consumer schema collects")
        .schema;
    assert!(schema.conflict().is_none());
    let harvested_tone = schema
        .receiving_type(&tone)
        .expect("the nested decorator's named slot is harvested");
    assert_eq!(
        harvested_tone.output,
        ConstructionOutput::FixedText(fixed_type)
    );
    assert_eq!(
        harvested_tone.site().span,
        Some(tone_span),
        "the nested site falls back to the enclosing published receiver site"
    );
    let owner = harvested_tone
        .site()
        .owner
        .expect("the nested receiver keeps its donor owner");
    assert_eq!(
        store.site_owners().handle(owner).domain(),
        Some(&donor_package)
    );
}

#[test]
fn published_guard_ancestry_round_trips_through_export_and_import() {
    let mut string_table = StringTable::new();
    let flag = SlotKey::Named(string_table.intern("flag"));
    let show = SlotKey::Named(string_table.intern("show"));
    let pattern = ConstTemplatePattern::<LocalLeaves> {
        kind: TemplatePatternKind::Wrapper,
        output: TemplateOutput::Text,
        receivers: vec![SlotReceiver {
            key: flag,
            output: TemplateOutput::Text,
            consumes_value: true,
            replay_condition: Some(vec![vec![show]]),
        }],
        pieces: vec![TemplatePiece::SuppliedGuard {
            key: show,
            body: Vec::new(),
        }],
        conditional_child_wrappers: Vec::new(),
        folded_provenance: Default::default(),
    };
    let mut donor_values = ConstValueStore::default();
    let donor_value = donor_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::Template {
                template: StoredConstTemplate::Portable {
                    pattern: Box::new(pattern),
                    authored_insert: None,
                    sites: None,
                },
                folded: None,
            },
            None,
        )
        .expect("donor template inserts");
    let mut fixture = ImportFixture::new();
    let external_registry = ExternalPackageRegistry::new();
    let nominal_origins = NoNominalOrigins;
    let projection = CanonicalTypeProjectionContext::new(
        &nominal_origins,
        &FoldedValueGenericParameterResolver,
        &external_registry,
    );
    let export_context = FoldedValueProjectionContext {
        type_environment: &fixture.types,
        string_table: &string_table,
        projection_context: &projection,
        resources: None,
        path_fork: &fixture.paths,
    };
    let (public_value, _, _) =
        convert_const_value_to_folded_value_with_sites(&donor_values, donor_value, &export_context)
            .expect("donor template exports");
    let PublicFoldedValue::ConstTemplate {
        template: public_template,
        folded,
    } = public_value
    else {
        panic!("exported template must remain a const template");
    };
    assert_eq!(
        public_template.receivers[0].replay_condition,
        Some(vec![vec![PublicTemplateSlotKey::Named("show".to_owned())]])
    );
    assert!(public_template.receivers[0].consumes_value);

    let mut imported_values = ConstValueStore::default();
    let (_, payload) = materialize_owned_const_template(
        &mut fixture,
        &public_template,
        None,
        folded.as_ref(),
        &mut imported_values,
        &mut string_table,
        None,
    )
    .expect("public template materializes");
    let ConstValuePayload::Template {
        template: StoredConstTemplate::Portable { pattern, .. },
        ..
    } = payload
    else {
        panic!("imported value must be a portable template");
    };
    assert_eq!(pattern.receivers[0].key, flag);
    assert_eq!(
        pattern.receivers[0].replay_condition,
        Some(vec![vec![show]]),
        "the authored guard ancestry survives export and import"
    );
    assert!(pattern.receivers[0].consumes_value);
}

#[test]
fn rebuilt_guarded_receiver_keeps_inert_false_occurrence_and_harvest_replay() {
    let mut string_table = StringTable::new();
    let flag = SlotKey::Named(string_table.intern("flag"));
    let show = SlotKey::Named(string_table.intern("show"));
    let mut store = TemplateIrStore::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let pattern = ConstTemplatePattern::<LocalLeaves> {
        kind: TemplatePatternKind::Wrapper,
        output: TemplateOutput::Text,
        receivers: vec![SlotReceiver {
            key: flag,
            output: TemplateOutput::Text,
            consumes_value: true,
            replay_condition: Some(vec![vec![show]]),
        }],
        pieces: vec![TemplatePiece::SuppliedGuard {
            key: show,
            body: Vec::new(),
        }],
        conditional_child_wrappers: Vec::new(),
        folded_provenance: Default::default(),
    };
    let value = store_projected(&mut const_values, pattern, None);
    let rebuilt = rebuild_const_template_reference(
        value,
        &mut store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut PathInternerFork::empty(),
        None,
    )
    .expect("guarded template rebuilds")
    .expect("guarded template produces a template expression");
    let completed = store
        .completed_slot_schema(rebuilt.tir_reference.root, TemplateViewContext::default())
        .expect("rebuild remembers the completed schema");
    assert!(completed.has_guarded_consumers());
    assert!(
        completed.replays_slot(flag, |key| key == show),
        "the receiver replays when its authored guard is present"
    );
    assert!(
        !completed.replays_slot(flag, |_| false),
        "the receiver does not replay when its authored guard is absent"
    );

    let root_template = store
        .get_template(rebuilt.tir_reference.root)
        .expect("rebuilt template exists");
    let root_node = store
        .get_node(root_template.root)
        .expect("rebuilt root exists");
    let TemplateIrNodeKind::Sequence { children } = &root_node.kind else {
        panic!("rebuilt guarded wrapper root must be a sequence");
    };
    let guard_id = children
        .iter()
        .find_map(|child| {
            matches!(
                &store.get_node(*child).expect("child exists").kind,
                TemplateIrNodeKind::SuppliedGuard { .. }
            )
            .then_some(*child)
        })
        .expect("the selected-away guard shell survives rebuild");
    let guard_node = store.get_node(guard_id).expect("guard node exists");
    let TemplateIrNodeKind::SuppliedGuard { key, body } = &guard_node.kind else {
        panic!("expected supplied guard");
    };
    assert_eq!(*key, show);
    let body_node = store.get_node(*body).expect("guard body exists");
    let TemplateIrNodeKind::ChildTemplate { reference, .. } = &body_node.kind else {
        panic!("guard body is a child template edge");
    };
    let guard_template = store
        .get_template(reference.root)
        .expect("guard body template exists");
    let guard_root = store
        .get_node(guard_template.root)
        .expect("guard body root exists");
    let TemplateIrNodeKind::Sequence { children } = &guard_root.kind else {
        panic!("guard body root is a sequence");
    };
    let conditional_id = children
        .iter()
        .find(|child| {
            matches!(
                &store.get_node(**child).expect("child exists").kind,
                TemplateIrNodeKind::Conditional { .. }
            )
        })
        .copied()
        .expect("the inert occurrence is an authored conditional");
    let conditional_node = store
        .get_node(conditional_id)
        .expect("conditional node exists");
    let TemplateIrNodeKind::Conditional { selector, .. } = &conditional_node.kind else {
        panic!("expected conditional node");
    };
    let TemplateBranchSelector::Bool(condition) = selector.as_ref() else {
        panic!("the inert occurrence has a boolean selector");
    };
    let condition_view = expression_builder
        .view(*condition)
        .expect("false condition expression exists");
    let ExpressionOperationView::Constant(constant) = condition_view.operation() else {
        panic!("the inert occurrence selector is a constant");
    };
    assert!(matches!(
        const_values.payload(constant),
        Some(ConstValuePayload::Bool(false))
    ));

    let wrapper_set = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        rebuilt.tir_reference.root,
        TemplateTirPhase::Finalized,
        TemplateViewContext::default(),
    )]);
    let placeholder = TirSlotPlaceholder::with_wrapper_sets(
        SlotKey::Default,
        store.next_slot_occurrence_id(),
        None,
        None,
        Some(wrapper_set),
        false,
    );
    let consumer_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_tir_slot_placeholder_node(placeholder, None)
    };
    let consumer = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.finish_template(
            consumer_root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    let harvested = collect_tir_slot_layout(&store, consumer)
        .expect("consumer schema collects")
        .schema;
    assert!(harvested.has_guarded_consumers());
    assert!(
        harvested.replays_slot(flag, |key| key == show),
        "harvesting the rebuilt wrapper keeps replay with the guard present"
    );
    assert!(
        !harvested.replays_slot(flag, |_| false),
        "harvesting the rebuilt wrapper keeps replay absent when the guard is absent"
    );
}

#[test]
fn local_rebuild_keeps_a_selected_away_guarded_occurrence_inert() {
    let mut string_table = StringTable::new();
    let flag = SlotKey::Named(string_table.intern("flag"));
    let show = SlotKey::Named(string_table.intern("show"));
    let mut store = TemplateIrStore::new();
    let source_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_sequence_node(Vec::new(), None)
    };
    let source_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.finish_template(
            source_root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    let template = Template {
        tir_reference: super::super::refs::TemplateTirReference {
            root: source_template,
            phase: TemplateTirPhase::Finalized,
            context: TemplateViewContext::default(),
        },
        span: None,
        body_only_directive_span: None,
    };
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let receivers = [SlotReceiver {
        key: flag,
        output: TemplateOutput::Text,
        consumes_value: true,
        replay_condition: Some(vec![vec![show]]),
    }];
    let rebuilt = rebuild_local_pattern(
        &mut store,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &template,
        LocalPatternRebuild {
            pieces: vec![FoldedConstTemplatePiece::SuppliedGuard {
                key: show,
                body: Vec::new(),
                span: None,
            }],
            receivers: &receivers,
            published_runs: Vec::new(),
        },
    )
    .expect("local pattern rebuilds");
    let schema =
        collect_tir_slot_schema_with_context(&store, rebuilt.root, TemplateViewContext::default())
            .expect("rebuilt local schema collects");
    assert!(schema.has_guarded_consumers());
    assert!(schema.replays_slot(flag, |key| key == show));
    assert!(!schema.replays_slot(flag, |_| false));
}
