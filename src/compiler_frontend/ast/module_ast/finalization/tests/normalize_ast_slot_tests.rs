use super::*;
use crate::compiler_frontend::ast::const_eval::FoldServices;
use crate::compiler_frontend::ast::const_values::store::{ConstValueMetadata, StoredConstTemplate};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeProjectionContext;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::folded_template::{ConstTemplatePattern, LocalLeaves, TemplatePiece};
use crate::compiler_frontend::folded_value::{
    FoldedValueGenericParameterResolver, FoldedValueProjectionContext, PublicConstTemplate,
    convert_const_value_to_folded_value,
};

// ------------------------------
//  Slot-bearing template classification uses effective view
// ------------------------------

/// Builds a finalized slot template whose effective overlay resolves one fill.
///
/// WHAT: gives the resolver a module-local root plus the slot-resolution
///       overlay that makes the template an effective wrapper value.
/// WHY: template classification must preserve the overlay-backed wrapper
///      category rather than reading only the structural root.
fn build_resolved_slot_template_store() -> (Template, Rc<RefCell<TemplateIrStore>>) {
    let location = None;
    let store_handle = Rc::new(RefCell::new(TemplateIrStore::new()));

    let (template_id, fill_template_id) = {
        let mut store = store_handle.borrow_mut();

        let mut fill_builder = TemplateIrBuilder::new(&mut store);
        let fill_root = fill_builder.push_sequence_node(Vec::new(), location);
        let fill_template_id = fill_builder.finish_template(
            fill_root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            location,
        );

        let mut wrapper_builder = TemplateIrBuilder::new(&mut store);
        let slot_node = wrapper_builder.push_slot_node(SlotKey::Default, location);
        let template_id = wrapper_builder.finish_template(
            slot_node,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            location,
        );

        (template_id, fill_template_id)
    };

    let slot_overlay_id = store_handle
        .borrow_mut()
        .allocate_slot_resolution_overlay(TirSlotResolutionOverlay {
            resolutions: vec![(
                SlotOccurrenceId::new(0),
                TirSlotResolution::resolved(SlotKey::Default, vec![fill_template_id]),
            )],
        })
        .expect("test overlay allocation");
    let context = TemplateViewContext {
        expression_overlay: None,
        slot_resolution: Some(slot_overlay_id),
        wrapper_context: None,
    };

    let template = Template {
        tir_reference: TemplateTirReference {
            root: template_id,
            phase: TemplateTirPhase::Finalized,
            context,
        },
        span: None,
        body_only_directive_span: None,
    };

    (template, store_handle)
}

#[test]
fn resolved_slot_module_constant_publishes_as_ordinary_text() {
    let mut string_table = StringTable::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();

    let (template, registry) = build_resolved_slot_template_store();
    let projected = project_const_template_value(
        &template,
        &registry.borrow(),
        &mut expression_builder,
        &mut const_values,
        FoldServices::new(&mut string_table, None, None),
        DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS,
        None,
    )
    .expect("slot template should project as a const template value");

    assert_eq!(
        projected.kind,
        TemplateConstValueKind::RenderableString,
        "resolved-slot module constants must classify through the effective TIR view"
    );

    let value = const_template_value_from_projection(projected, &template)
        .expect("the resolved template should publish as a value");
    let ConstTemplateValue::Folded {
        value: ConstStringValue::Text(text),
        ..
    } = value
    else {
        panic!("the settled slot should publish as ordinary text, not a portable wrapper");
    };
    assert_eq!(string_table.resolve(text), "");
}

#[test]
fn const_template_projection_keeps_per_occurrence_public_defaults() {
    let location = None;
    let mut strings = StringTable::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let name = strings.intern("title");
    let member = SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "source-config",
        "title",
    );
    let provenance = SyntheticInterfaceProvenance::single(member.clone());
    let first_default = const_values
        .insert_value(
            ConstValueMetadata {
                synthetic_interface_provenance: provenance.clone(),
                ..ConstValueMetadata::resolved(
                    builtin_type_ids::STRING,
                    location,
                    ValueMode::ImmutableOwned,
                )
            },
            ConstValuePayload::String(ConstStringValue::Text(strings.intern("first"))),
        )
        .expect("first default inserts");
    let second_default = const_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Text(strings.intern("second"))),
            location,
        )
        .expect("second default inserts");

    let mut producer_store = TemplateIrStore::new();
    let template_id = {
        let mut builder = TemplateIrBuilder::new(&mut producer_store);
        let first_slot =
            builder.push_slot_node_with_default(SlotKey::Named(name), first_default, location);
        let second_slot =
            builder.push_slot_node_with_default(SlotKey::Named(name), second_default, location);
        let root = builder.push_sequence_node(vec![first_slot, second_slot], location);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            location,
        )
    };
    let template = template_with_reference(
        TemplateTirReference {
            root: template_id,
            phase: TemplateTirPhase::Composed,
            context: TemplateViewContext::default(),
        },
        location,
    );

    let projected = project_const_template_value(
        &template,
        &producer_store,
        &mut expression_builder,
        &mut const_values,
        FoldServices::new(&mut strings, None, None),
        DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS,
        None,
    )
    .expect("defaulted template should project");
    let pattern = projected
        .pattern
        .expect("foldable defaulted template should publish a pattern");

    let [TemplatePiece::Slot(first), TemplatePiece::Slot(second)] = pattern.pieces.as_slice()
    else {
        panic!("the published pattern must retain both occurrences");
    };
    let first = first
        .default
        .as_ref()
        .expect("the first occurrence keeps a fallback");
    let second = second
        .default
        .as_ref()
        .expect("the second occurrence keeps a fallback");
    assert_eq!(
        (first.value, second.value),
        (first_default, second_default),
        "repeated occurrences of one key keep independent fallbacks"
    );
    assert_eq!(
        first.provenance.members(),
        &[member],
        "the first occurrence keeps its default constant's stable provenance"
    );
    assert!(
        second.provenance.is_empty(),
        "an occurrence default with no synthetic dependency keeps empty provenance"
    );
}

/// Exports one projected pattern through the public folded-value boundary.
fn export_projected(
    pattern: ConstTemplatePattern<LocalLeaves>,
    const_values: &mut ConstValueStore,
    strings: &StringTable,
    resources: &ModuleResourceTable,
) -> PublicConstTemplate {
    let value = const_values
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
        .expect("projected template inserts");
    let types = TypeEnvironment::new();
    let registry = ExternalPackageRegistry::new();
    let projection = CanonicalTypeProjectionContext::new(
        &types,
        &FoldedValueGenericParameterResolver,
        &registry,
    );
    let paths = PathInternerFork::empty();
    let PublicFoldedValue::ConstTemplate { template, .. } = convert_const_value_to_folded_value(
        const_values,
        value,
        &FoldedValueProjectionContext {
            type_environment: &types,
            string_table: strings,
            projection_context: &projection,
            resources: Some(resources),
            path_fork: &paths,
        },
    )
    .expect("projected template exports") else {
        panic!("a stored pattern exports as a public template");
    };
    *template
}

#[test]
fn const_template_projection_keeps_structural_default_resource_identity() {
    let location = None;
    let mut strings = StringTable::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut producer_resources = ModuleResourceTable::new();
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("slot-default-projection-test"),
        "pages".to_owned(),
        ModuleRootRole::Normal,
    );
    let resource_origin = StableResourceOriginId::module_owned(
        module_origin,
        PortableResourcePath::from_relative_logical_path(Path::new("assets/logo.svg"))
            .expect("test resource path should be portable"),
    );
    let resource_id = producer_resources.intern_origin(resource_origin.clone(), location);
    let default = const_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Pieces(vec![
                ConstStringPiece::Resource(resource_id),
                ConstStringPiece::SiteRoot,
            ])),
            location,
        )
        .expect("structural default inserts");

    let mut producer_store = TemplateIrStore::new();
    let template_id = {
        let mut builder = TemplateIrBuilder::new(&mut producer_store);
        let slot = builder.push_slot_node_with_default(SlotKey::Default, default, location);
        builder.finish_template(
            slot,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            location,
        )
    };
    let template = template_with_reference(
        TemplateTirReference {
            root: template_id,
            phase: TemplateTirPhase::Composed,
            context: TemplateViewContext::default(),
        },
        location,
    );

    let projected = project_const_template_value(
        &template,
        &producer_store,
        &mut expression_builder,
        &mut const_values,
        FoldServices::new(&mut strings, None, None),
        DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS,
        None,
    )
    .expect("structural default should project");
    let public = export_projected(
        projected
            .pattern
            .expect("defaulted template should publish a pattern"),
        &mut const_values,
        &strings,
        &producer_resources,
    );

    let [PublicConstTemplatePiece::Slot(slot)] = public.pieces.as_slice() else {
        panic!("the public template must retain the defaulted occurrence");
    };
    assert_eq!(
        slot.default.as_ref().map(|default| &default.value),
        Some(&PublicFoldedValue::String(OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Resource(resource_origin),
            OwnedFoldedStringPiece::SiteRoot,
        ]))),
        "the occurrence fallback must keep its structural resource identity"
    );
}

#[test]
fn const_template_projection_round_trips_structural_resource_and_site_root() {
    let location = None;
    let mut producer_strings = StringTable::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut producer_resources = ModuleResourceTable::new();
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("const-template-test"),
        "pages".to_owned(),
        ModuleRootRole::Normal,
    );
    let resource_origin = StableResourceOriginId::module_owned(
        module_origin,
        PortableResourcePath::from_relative_logical_path(Path::new("assets/logo.svg"))
            .expect("test resource path should be portable"),
    );
    let resource_id = producer_resources.intern_origin(resource_origin.clone(), location);
    let before = producer_strings.intern("before");
    let after = producer_strings.intern("after");
    let structural_value = const_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Pieces(vec![
                ConstStringPiece::Text(before),
                ConstStringPiece::Resource(resource_id),
                ConstStringPiece::SiteRoot,
                ConstStringPiece::Text(after),
            ])),
            None,
        )
        .expect("fixture structural string content");
    let structural_expression = expression_builder
        .constant(
            structural_value,
            builtin_type_ids::STRING,
            location,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture structural string occurrence")
        .id();

    let mut producer_store = TemplateIrStore::new();
    let template_id = {
        let mut builder = TemplateIrBuilder::new(&mut producer_store);
        let dynamic_node = builder.push_dynamic_expression_node(
            structural_expression,
            TemplateSegmentOrigin::Body,
            location,
        );
        let slot = builder.push_slot_node(SlotKey::Default, location);
        let root = builder.push_sequence_node(vec![dynamic_node, slot], location);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            location,
        )
    };
    let template = template_with_reference(
        TemplateTirReference {
            root: template_id,
            phase: TemplateTirPhase::Composed,
            context: TemplateViewContext::default(),
        },
        location,
    );

    let projected = project_const_template_value(
        &template,
        &producer_store,
        &mut expression_builder,
        &mut const_values,
        FoldServices::new(&mut producer_strings, None, None),
        DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS,
        None,
    )
    .expect("structural const-template projection should succeed");
    let public = export_projected(
        projected
            .pattern
            .expect("foldable structural template should publish a pattern"),
        &mut const_values,
        &producer_strings,
        &producer_resources,
    );
    assert_eq!(
        public.pieces,
        vec![
            PublicConstTemplatePiece::Text(OwnedFoldedString::Pieces(vec![
                OwnedFoldedStringPiece::Text("before".to_owned()),
                OwnedFoldedStringPiece::Resource(resource_origin.clone()),
                OwnedFoldedStringPiece::SiteRoot,
                OwnedFoldedStringPiece::Text("after".to_owned()),
            ])),
            PublicConstTemplatePiece::Slot(
                crate::compiler_frontend::folded_value::PublicConstTemplateSlot {
                    key: crate::compiler_frontend::folded_value::PublicTemplateSlotKey::Default,
                    default: None,
                    applied_child_wrappers: vec![],
                    child_wrappers: vec![],
                    skip_parent_child_wrappers: false,
                }
            ),
        ],
        "projection must keep structural anchors inside one owned text run",
    );

    let mut consumer = ConstTemplateProjectionMaterializer::new();
    let mut consumer_strings = StringTable::new();
    let mut consumer_constants = ConstValueStore::default();
    let imported = materialize_public_folded_value(
        &mut consumer,
        &PublicFoldedValue::ConstTemplate {
            template: Box::new(public.clone()),
            folded: None,
        },
        builtin_type_ids::STRING,
        &mut consumer_constants,
        &mut consumer_strings,
        location,
    )
    .expect("consumer const-template materialization should succeed");
    let Some(ConstValuePayload::Template {
        template: imported_template,
        folded: None,
    }) = consumer_constants.payload(imported)
    else {
        panic!("consumer const-template materialization should keep the template payload");
    };
    let [
        TemplatePiece::Text(ConstStringValue::Pieces(pieces)),
        TemplatePiece::Slot(_),
    ] = imported_template.pattern().pieces.as_slice()
    else {
        panic!("import should keep the structural content as one string run");
    };
    let [
        ConstStringPiece::Text(consumer_before),
        ConstStringPiece::Resource(consumer_resource),
        ConstStringPiece::SiteRoot,
        ConstStringPiece::Text(consumer_after),
    ] = pieces.as_slice()
    else {
        panic!("consumer materialization changed structural piece order");
    };
    assert_eq!(consumer_strings.resolve(*consumer_before), "before");
    assert_eq!(consumer_strings.resolve(*consumer_after), "after");
    assert_eq!(
        consumer
            .module_resources
            .try_origin(*consumer_resource)
            .expect("consumer resource handle should resolve")
            .origin,
        resource_origin,
    );
}
