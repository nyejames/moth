//! Content graph invariants: exact scalars, structural strings, ordered fields and local imports.
use super::*;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOp,
};
use crate::compiler_frontend::ast::templates::template::SlotKey;
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrId, TemplateTirPhase, TemplateTirReference, TemplateViewContext,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::CompilerCapacityExceededView;
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{
    AstCapacityResource, CapacityResource, DiagnosticBag,
};
use crate::compiler_frontend::datatypes::definitions::{CustomTypeDefinition, FieldDefinition};
use crate::compiler_frontend::datatypes::generic_parameters::TypeParameterId;
use crate::compiler_frontend::datatypes::ids::{NominalTypeId, TypeId, builtin_type_ids};
use crate::compiler_frontend::folded_template::{
    ConstTemplatePattern, SlotReceiver, TemplateOutput, TemplatePatternKind, TemplatePiece,
};
use crate::compiler_frontend::paths::module_resources::{ModuleResourceTable, ResourceId};
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOriginId,
};
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::{LocalSpan, SourceId};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::{
    SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity,
};
use crate::compiler_tests::test_support::run_stack_budgeted_child;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use std::path::Path;

#[test]
fn compact_const_value_extent_checks_preserve_capacity_resource_and_span() {
    let span = Some(SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::source_start(),
    ));
    let max = u32::MAX as usize;
    assert_eq!(checked_const_value_index(max, 0, span).unwrap(), u32::MAX);
    assert_eq!(
        checked_const_value_index(max - 1, 1, span).unwrap(),
        u32::MAX
    );
    for (prefix, offset) in [(max, 1), (usize::MAX, 1)] {
        let diagnostic = checked_const_value_index(prefix, offset, span).unwrap_err();
        let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
        let diagnostic = compact.first().expect("the diagnostic is retained");
        let facts = diagnostic
            .family_view::<CompilerCapacityExceededView>()
            .expect("the diagnostic is a capacity failure");
        assert_eq!(
            facts.resource,
            CapacityResource::Ast(AstCapacityResource::ConstValues)
        );
        assert!(matches!(
            diagnostic.primary_site(),
            SiteRef::Local(actual) if Some(actual) == span
        ));
    }
}

fn occurrence_test_span(offset: u32) -> SourceSpan {
    SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::exact_inline(offset, 1).expect("test span is inline"),
    )
}

#[test]
fn staged_donor_sites_share_the_exact_publication_peak() {
    use super::super::const_execution::{EagerOrderedPublication, standalone_template_budget};

    let row_bytes = std::mem::size_of::<ConstValue>();
    let site_bytes = std::mem::size_of::<FoldedSite>();
    let staging = 4 * (row_bytes + site_bytes);
    let remapping =
        3 * std::mem::size_of::<ConstValueId>() + 2 * std::mem::size_of::<Option<NonZeroU32>>();
    let peak = 2 * staging + remapping;
    let owner = Arc::new(StablePackageIdentity::project_local("donor"));
    let site = |offset| FoldedSite {
        owner: Some(Arc::clone(&owner)),
        span: occurrence_test_span(offset),
    };

    for allowance in [staging - 1, peak - 1, peak] {
        let mut store = ConstValueStore::default();
        let meter = store.execution_meter();
        meter.borrow_mut().limits.max_attempt_memory_bytes = allowance;
        let (_, work) = standalone_template_budget(&store, None);
        let mut budget = EagerOrderedPublication::new(&work, None);
        let result = store.stage_values_with_budget(&mut budget, |candidate, budget| {
            let mut insert = |value| {
                candidate.reserve_staged_row(budget)?;
                let metadata = ConstValueMetadata::resolved(
                    builtin_type_ids::BOOL,
                    None,
                    ValueMode::ImmutableOwned,
                );
                let id = candidate.insert_value(metadata, ConstValuePayload::Bool(value))?;
                Ok::<_, TemplateError>(id)
            };
            let unused = insert(false)?;
            let source = insert(true)?;
            let root = insert(true)?;
            candidate.set_donor_site(unused, site(1), budget)?;
            candidate.set_donor_site(source, site(2), budget)?;
            candidate.inherit_site(root, source);
            Ok(Some(root))
        });
        if allowance == peak {
            let root = result.expect("exact site peak fits").expect("one root");
            budget.commit();
            assert_eq!(store.value_count(), 1);
            assert_eq!(store.donor_sites.as_slice(), &[site(2)]);
            assert_eq!(
                store.occurrence_site(store.value(root).unwrap()),
                Some(site(2))
            );
            assert_eq!(meter.borrow().retained_memory_bytes, staging);
        } else {
            drop(budget);
            assert!(matches!(
                result,
                Err(TemplateError::Budget(exhaustion))
                    if exhaustion.category == ConstBudgetCategory::Memory
            ));
            assert_eq!(store.value_count(), 0);
            assert!(store.donor_sites.is_empty());
            assert_eq!(meter.borrow().retained_memory_bytes, 0);
        }
    }
}

#[test]
fn detaching_donor_sites_checks_aggregate_growth_before_rebinding_rows() {
    use super::super::const_execution::{EagerOrderedPublication, standalone_template_budget};

    let donor = FrozenIdentityHandle::for_domain(StablePackageIdentity::project_local("donor"));
    let mut store = ConstValueStore::default();
    let meter = store.execution_meter();
    let site_bytes = std::mem::size_of::<FoldedSite>();
    let append = |store: &mut ConstValueStore, offset| {
        store
            .insert_resolved(
                builtin_type_ids::BOOL,
                ConstValuePayload::Bool(true),
                Some(occurrence_test_span(offset)),
            )
            .unwrap()
    };
    let detach = |store: &mut ConstValueStore, first| {
        let (_, work) = standalone_template_budget(store, None);
        let mut budget = EagerOrderedPublication::new(&work, None);
        store.detach_imported_spans(first, &donor, &mut budget)?;
        budget.commit();
        Ok::<_, TemplateError>(())
    };

    meter.borrow_mut().limits.max_total_memory_bytes = 4 * site_bytes;
    let first = append(&mut store, 1);
    detach(&mut store, 0).expect("first site funds four slots");
    for offset in 2..=4 {
        append(&mut store, offset);
    }
    detach(&mut store, 1).expect("the fresh attempt consumes already-funded spare");
    assert_eq!(meter.borrow().retained_memory_bytes, 4 * site_bytes);

    let latest = append(&mut store, 5);
    // All four occupied slots survive while the destination grows to eight.
    let peak = 12 * site_bytes;
    meter.borrow_mut().limits.max_total_memory_bytes = peak - 1;
    let failure = detach(&mut store, 4).expect_err("growth must not bypass the aggregate limit");
    assert!(matches!(
        failure,
        TemplateError::Budget(exhaustion) if exhaustion.category == ConstBudgetCategory::Memory
    ));
    assert_eq!(store.donor_sites.len(), 4);
    assert_eq!(
        store.metadata(latest).unwrap().span,
        Some(occurrence_test_span(5))
    );
    assert_eq!(meter.borrow().retained_memory_bytes, 4 * site_bytes);

    meter.borrow_mut().limits.max_total_memory_bytes = peak;
    detach(&mut store, 4).expect("the exact peak fits");
    assert_eq!(meter.borrow().retained_memory_bytes, 8 * site_bytes);
    for (id, offset) in [(first, 1), (latest, 5)] {
        let value = store.value(id).unwrap();
        assert_eq!(value.metadata.span, None);
        let site = store.occurrence_site(value).expect("detached donor site");
        assert_eq!(
            (site.owner.as_deref(), site.span),
            (donor.domain(), occurrence_test_span(offset))
        );
    }
}

#[test]
fn staged_template_defaults_remain_reachable_and_remap_after_dead_rows() {
    use crate::compiler_frontend::folded_template::{
        SlotDefaultKind, SlotReceiverDefault, SlotReceiverValue, SlotValue, TemplateSlot,
    };

    let mut store = ConstValueStore::default();
    let text = StringTable::new().intern("hidden");
    let root = store
        .stage_values(|candidate| {
            let metadata = || {
                ConstValueMetadata::resolved(
                    builtin_type_ids::BOOL,
                    None,
                    ValueMode::ImmutableReference,
                )
            };
            candidate.insert_value(metadata(), ConstValuePayload::Bool(false))?;
            let default = candidate.insert_value(metadata(), ConstValuePayload::Bool(true))?;
            let hidden = candidate.insert_value(
                ConstValueMetadata::resolved(
                    builtin_type_ids::STRING,
                    None,
                    ValueMode::ImmutableReference,
                ),
                ConstValuePayload::String(ConstStringValue::Text(text)),
            )?;
            let pattern = ConstTemplatePattern {
                kind: TemplatePatternKind::Wrapper,
                output: TemplateOutput::Text,
                receivers: vec![SlotReceiver {
                    key: SlotKey::Positional(1),
                    output: TemplateOutput::Text,
                    consumes_value: true,
                    replay_condition: None,
                    value: Some(SlotReceiverValue {
                        type_id: builtin_type_ids::STRING,
                        body: Some(TemplateOutput::Text),
                        default: Some(Box::new(SlotReceiverDefault {
                            kind: SlotDefaultKind::Local,
                            value: hidden,
                            provenance: SyntheticInterfaceProvenance::empty(),
                        })),
                    }),
                }],
                declarations: Vec::new(),
                checks: Default::default(),
                pieces: vec![TemplatePiece::Slot(TemplateSlot {
                    key: SlotKey::Default,
                    default: Some(SlotValue {
                        type_id: builtin_type_ids::BOOL,
                        value: default,
                        provenance: SyntheticInterfaceProvenance::empty(),
                    }),
                })],
                formatted_insert: false,
                folded_provenance: SyntheticInterfaceProvenance::empty(),
            };
            candidate
                .insert_value(
                    metadata(),
                    ConstValuePayload::Template {
                        template: StoredConstTemplate::Portable {
                            pattern: Box::new(pattern),
                            authored_insert: None,
                            sites: None,
                        },
                        folded: None,
                    },
                )
                .map(Some)
        })
        .unwrap()
        .unwrap();

    assert_eq!(store.value_count(), 3);
    let Some(ConstValuePayload::Template { template, .. }) = store.payload(root) else {
        panic!("staged template must survive");
    };
    let shared = template.pattern().receivers[0].value.as_ref().unwrap();
    assert_eq!(
        store.string_value(shared.default.as_ref().unwrap().value),
        Some(text)
    );
    let [TemplatePiece::Slot(slot)] = template.pattern().pieces.as_slice() else {
        panic!("template default must survive");
    };
    let default = slot.default.as_ref().unwrap().value;
    assert!(matches!(
        store.payload(default),
        Some(ConstValuePayload::Bool(true))
    ));
}

fn resource_id(table: &mut ModuleResourceTable, relative: &str) -> ResourceId {
    let module = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("site"),
        String::new(),
        ModuleRootRole::Normal,
    );
    let path = PortableResourcePath::from_relative_logical_path(Path::new(relative))
        .expect("portable resource");
    table.intern_origin(StableResourceOriginId::module_owned(module, path), None)
}

fn visit_string(store: &ConstValueStore, id: ConstValueId) -> ConstStringValue {
    store
        .fold_value(id, &mut |_, value| -> Result<_, InfrastructureFailure> {
            match value {
                ConstValueVisit::String(value) => Ok(value.clone()),
                _ => Err(InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Expected string payload.",
                )),
            }
        })
        .expect("string visitor")
}

#[test]
fn plain_text_stays_on_the_fast_path() {
    let mut strings = StringTable::new();
    let text = strings.intern("plain text");
    let mut store = ConstValueStore::default();
    let id = store
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Text(text)),
            None,
        )
        .expect("resolved string");
    assert_eq!(visit_string(&store, id), ConstStringValue::Text(text));
    assert_eq!(store.string_value(id), Some(text));
    assert!(matches!(
        store.payload(id),
        Some(ConstValuePayload::String(ConstStringValue::Text(_)))
    ));
}

#[test]
fn folded_string_read_retains_coercion_provenance_and_excludes_open_guards() {
    let member = |name| {
        SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
            SyntheticInterfaceClass::ProjectContext,
            "project",
            name,
        ))
    };
    let selected = member("selected");
    let wrapper = member("wrapper");
    let guard = member("open guard");
    let mut strings = StringTable::new();
    let text = strings.intern("selected text");
    let mut store = ConstValueStore::default();
    let mut insert = |payload, provenance, value_kind| {
        store
            .insert_value(
                ConstValueMetadata {
                    type_id: builtin_type_ids::STRING,
                    value_mode: ValueMode::ImmutableOwned,
                    span: None,
                    contains_regular_division: false,
                    synthetic_interface_provenance: provenance,
                    value_kind,
                },
                payload,
            )
            .expect("test row belongs to the value graph")
    };
    let inner = insert(
        ConstValuePayload::Template {
            template: StoredConstTemplate::Portable {
                pattern: Box::new(ConstTemplatePattern {
                    kind: TemplatePatternKind::Wrapper,
                    output: TemplateOutput::Text,
                    receivers: vec![SlotReceiver {
                        key: SlotKey::Default,
                        output: TemplateOutput::Text,
                        consumes_value: false,
                        replay_condition: None,
                        value: None,
                    }],
                    declarations: Vec::new(),
                    checks: Default::default(),
                    pieces: vec![TemplatePiece::SuppliedGuard {
                        key: SlotKey::Default,
                        body: vec![TemplatePiece::Provenance(guard.clone())],
                    }],
                    formatted_insert: false,
                    folded_provenance: selected.clone(),
                }),
                authored_insert: None,
                sites: None,
            },
            folded: Some(ConstStringValue::Text(text)),
        },
        guard.union(&selected),
        ConstValueKind::TemplateWrapper,
    );
    let empty_wrap = insert(
        ConstValuePayload::Coerced(inner),
        SyntheticInterfaceProvenance::empty(),
        ConstValueKind::Composite,
    );
    let wrapped = insert(
        ConstValuePayload::Coerced(empty_wrap),
        wrapper.clone(),
        ConstValueKind::Composite,
    );
    assert_eq!(
        store.folded_string_provenance(wrapped).unwrap().members(),
        selected.union(&wrapper).members()
    );
    let unchanged = store.folded_string_provenance(empty_wrap).unwrap();
    assert_eq!(unchanged.members(), selected.members());
    assert!(matches!(unchanged, Cow::Borrowed(_)));
}

#[test]
fn pieces_round_trip_through_the_visitor_in_order() {
    let mut resources = ModuleResourceTable::new();
    let resource = resource_id(&mut resources, "assets/logo.svg");
    let pieces = vec![
        ConstStringPiece::Resource(resource, 0),
        ConstStringPiece::SiteRoot(0),
    ];
    let mut store = ConstValueStore::default();
    let id = store
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Pieces(pieces.clone())),
            None,
        )
        .expect("pieces");
    assert_eq!(visit_string(&store, id), ConstStringValue::Pieces(pieces));
}

#[test]
fn mixed_pieces_keep_authored_order() {
    let mut strings = StringTable::new();
    let mut resources = ModuleResourceTable::new();
    let pieces = vec![
        ConstStringPiece::Text(strings.intern("prefix/")),
        ConstStringPiece::Resource(resource_id(&mut resources, "assets/logo.svg"), 0),
        ConstStringPiece::SiteRoot(0),
        ConstStringPiece::Text(strings.intern("/suffix")),
    ];
    let mut store = ConstValueStore::default();
    let id = store
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Pieces(pieces.clone())),
            None,
        )
        .expect("pieces");
    assert_eq!(visit_string(&store, id), ConstStringValue::Pieces(pieces));
}

fn ingest_template(folded: ConstStringValue) -> (ConstValueStore, ConstValueId) {
    let mut builder = AstExpressionBuilder::new().unwrap();
    let template = Template {
        tir_reference: TemplateTirReference {
            root: TemplateIrId::new(0),
            phase: TemplateTirPhase::Finalized,
            context: TemplateViewContext::default(),
        },
        span: None,
        body_only_directive_span: None,
    };
    let template = builder
        .append_template(template, None)
        .expect("template fact");
    let root = builder
        .append_expression(
            ExpressionOp::Template(template),
            None,
            builtin_type_ids::STRING,
            ValueMode::ImmutableOwned,
        )
        .expect("template occurrence")
        .id();
    let mut store = ConstValueStore::default();
    let id = store
        .ingest_view(
            builder.view(root).expect("bound root"),
            &TypeEnvironment::default(),
            &mut StringTable::default(),
            &mut |_| {
                Ok(ConstTemplateValue::Folded {
                    value: folded.clone(),
                    provenance: SyntheticInterfaceProvenance::empty(),
                })
            },
        )
        .expect("finalizer supplies exact template fold");
    (store, id)
}

#[test]
fn a_plain_text_template_fold_stays_on_the_text_fast_path() {
    let mut strings = StringTable::new();
    let text = strings.intern("rendered body");
    let (store, id) = ingest_template(ConstStringValue::Text(text));
    assert_eq!(visit_string(&store, id), ConstStringValue::Text(text));
    assert_eq!(store.string_value(id), Some(text));
    assert_eq!(
        store.metadata(id).expect("metadata").value_kind,
        ConstValueKind::RenderableTemplate
    );
}

#[test]
fn a_piece_bearing_template_fold_round_trips_its_pieces_in_order() {
    let mut strings = StringTable::new();
    let mut resources = ModuleResourceTable::new();
    let pieces = vec![
        ConstStringPiece::Text(strings.intern("docs/")),
        ConstStringPiece::Resource(resource_id(&mut resources, "assets/logo.svg"), 0),
        ConstStringPiece::SiteRoot(0),
    ];
    let (store, id) = ingest_template(ConstStringValue::Pieces(pieces.clone()));
    assert_eq!(visit_string(&store, id), ConstStringValue::Pieces(pieces));
    assert_eq!(store.string_value(id), None);
}

#[test]
fn the_text_only_accessor_refuses_pieces() {
    let mut store = ConstValueStore::default();
    let id = store
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Pieces(vec![ConstStringPiece::SiteRoot(
                0,
            )])),
            None,
        )
        .expect("pieces");
    assert_eq!(store.string_value(id), None);
}

#[test]
fn choice_default_applications_preserve_internal_sharing_without_cross_application_aliases() {
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let owner = paths
        .try_intern_portable_path("Status", &mut strings)
        .expect("nominal path");
    let common = paths
        .try_intern_portable_path("Status/common", &mut strings)
        .expect("common field");
    let payload = paths
        .try_intern_portable_path("Status/Failed/payload", &mut strings)
        .expect("payload field");
    let mut store = ConstValueStore::default();
    let child = store
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Text(strings.intern("shared"))),
            None,
        )
        .expect("shared child");
    let prototype = store
        .insert_resolved(
            builtin_type_ids::BOOL,
            ConstValuePayload::Choice {
                nominal_path: owner,
                tag: 1,
                fields: vec![
                    ConstValueField {
                        name: common,
                        value: child,
                    },
                    ConstValueField {
                        name: payload,
                        value: child,
                    },
                ],
            },
            None,
        )
        .expect("choice prototype");
    let first = store
        .instantiate_default(prototype, None, None)
        .expect("first default");
    let second = store
        .instantiate_default(prototype, None, None)
        .expect("second default");
    let child_of = |root| {
        let Some(ConstValuePayload::Choice { fields, .. }) = store.payload(root) else {
            panic!("choice default");
        };
        assert_eq!(fields[0].name, common);
        assert_eq!(fields[1].name, payload);
        assert_eq!(
            store.shared_allocation(fields[0].value),
            store.shared_allocation(fields[1].value)
        );
        store
            .shared_allocation(fields[0].value)
            .expect("child allocation")
    };
    let first_child = child_of(first);
    let second_child = child_of(second);
    assert_ne!(first_child, second_child);
    assert_ne!(first_child, child);
    assert_ne!(second_child, child);
}

#[test]
fn default_graph_depth_counts_shared_paths_and_refuses_atomically() {
    use crate::compiler_frontend::ast::const_values::const_execution::MAX_PROJECTION_DEPTH;

    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let field_name = paths
        .try_intern_portable_path("Default/child", &mut strings)
        .expect("field path");
    let span = Some(SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::source_start(),
    ));
    for depth in [
        MAX_PROJECTION_DEPTH - 1,
        MAX_PROJECTION_DEPTH,
        MAX_PROJECTION_DEPTH + 1,
    ] {
        let mut store = ConstValueStore::default();
        let leaf = store
            .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
            .expect("leaf");
        let mut deep = insert_graph_collection(&mut store, vec![leaf]);
        let shallow = deep;
        for _ in 1..depth - 1 {
            deep = insert_graph_collection(&mut store, vec![deep]);
        }
        // The stack visits the shallow edge first, then reaches the same allocation through
        // the long branch. Checking only the first occurrence misses the longer route.
        let root = insert_graph_collection(&mut store, vec![deep, shallow]);

        let before_count = store.value_count();
        let meter = store.execution_meter();
        let before_memory = meter.borrow().retained_memory_bytes;
        let before_values = meter.borrow().retained_values;
        let applied = store.instantiate_default(root, None, span);
        if depth <= MAX_PROJECTION_DEPTH {
            applied.expect("application at or below depth limit");
        } else {
            assert!(matches!(applied, Err(ConstValueStoreError::Diagnostic(_))));
            assert_eq!(store.value_count(), before_count);
            assert_eq!(meter.borrow().retained_memory_bytes, before_memory);
            assert_eq!(meter.borrow().retained_values, before_values);
        }

        let before_count = store.value_count();
        let before_memory = meter.borrow().retained_memory_bytes;
        let before_values = meter.borrow().retained_values;
        let composed = store.derive_record_default(
            ConstValueMetadata::resolved(builtin_type_ids::BOOL, span, ValueMode::ImmutableOwned),
            [ConstValueField {
                name: field_name,
                value: root,
            }],
        );
        if depth < MAX_PROJECTION_DEPTH {
            composed.expect("parent reaches depth limit exactly");
        } else {
            assert!(matches!(composed, Err(ConstValueStoreError::Diagnostic(_))));
            assert_eq!(store.value_count(), before_count);
            assert_eq!(meter.borrow().retained_memory_bytes, before_memory);
            assert_eq!(meter.borrow().retained_values, before_values);
        }
        assert!(matches!(
            store.payload(root),
            Some(ConstValuePayload::Collection(children))
                if children.as_slice() == [deep, shallow]
        ));
    }
}

#[test]
fn template_defaults_check_splice_depth_and_isolate_children() {
    use crate::compiler_frontend::ast::const_values::const_execution::MAX_PROJECTION_DEPTH;

    for child_depth in [MAX_PROJECTION_DEPTH - 2, MAX_PROJECTION_DEPTH - 1] {
        let mut store = ConstValueStore::default();
        let leaf = store
            .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
            .expect("leaf");
        let mut child = leaf;
        for _ in 0..child_depth {
            child = insert_graph_collection(&mut store, vec![child]);
        }
        let template = store
            .insert_resolved(
                builtin_type_ids::STRING,
                ConstValuePayload::Template {
                    template: StoredConstTemplate::Portable {
                        pattern: Box::new(ConstTemplatePattern {
                            kind: TemplatePatternKind::Wrapper,
                            output: TemplateOutput::Text,
                            receivers: vec![],
                            declarations: Vec::new(),
                            checks: Default::default(),
                            pieces: vec![TemplatePiece::Splice(child)],
                            formatted_insert: false,
                            folded_provenance: SyntheticInterfaceProvenance::empty(),
                        }),
                        authored_insert: None,
                        sites: None,
                    },
                    folded: None,
                },
                None,
            )
            .expect("template");
        let meter = store.execution_meter();
        let before_count = store.value_count();
        let before_memory = meter.borrow().retained_memory_bytes;
        let before_values = meter.borrow().retained_values;
        let applied = store.instantiate_default(template, None, None);
        if child_depth + 2 <= MAX_PROJECTION_DEPTH {
            let applied = applied.expect("template at depth limit");
            let Some(ConstValuePayload::Template { template, .. }) = store.payload(applied) else {
                panic!("applied template");
            };
            let [TemplatePiece::Splice(copied)] = template.pattern().pieces.as_slice() else {
                panic!("template splice");
            };
            assert_ne!(
                store.shared_allocation(*copied),
                store.shared_allocation(child)
            );
        } else {
            assert!(matches!(applied, Err(ConstValueStoreError::Diagnostic(_))));
            assert_eq!(store.value_count(), before_count);
            assert_eq!(meter.borrow().retained_memory_bytes, before_memory);
            assert_eq!(meter.borrow().retained_values, before_values);
        }
    }
}

#[test]
fn template_default_height_counts_nested_lists_fallbacks_and_coercions() {
    use crate::compiler_frontend::ast::const_values::const_execution::MAX_PROJECTION_DEPTH;
    use crate::compiler_frontend::folded_template::{
        SlotValue, TemplateLoopBindings, TemplateSlot,
    };

    for child_depth in [MAX_PROJECTION_DEPTH - 5, MAX_PROJECTION_DEPTH - 4] {
        let mut store = ConstValueStore::default();
        let mut child = store
            .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
            .unwrap();
        for _ in 0..child_depth {
            child = insert_graph_collection(&mut store, vec![child]);
        }
        let coerced = store
            .insert_resolved(
                builtin_type_ids::BOOL,
                ConstValuePayload::Coerced(child),
                None,
            )
            .unwrap();
        let pieces = vec![TemplatePiece::InsertChild {
            body: vec![TemplatePiece::SlotLoop {
                key: SlotKey::Default,
                output: TemplateOutput::Text,
                source: vec![TemplatePiece::Slot(TemplateSlot {
                    key: SlotKey::Default,
                    default: Some(SlotValue {
                        type_id: builtin_type_ids::BOOL,
                        value: coerced,
                        provenance: SyntheticInterfaceProvenance::empty(),
                    }),
                })],
                bindings: TemplateLoopBindings {
                    item: false,
                    index: false,
                },
                value_lane: false,
                step: crate::compiler_frontend::ast::templates::tir::FORWARD_SLOT_STEP,
                body: vec![TemplatePiece::Splice(coerced)],
            }],
        }];
        let root = store
            .insert_resolved(
                builtin_type_ids::STRING,
                ConstValuePayload::Template {
                    template: StoredConstTemplate::Portable {
                        pattern: Box::new(ConstTemplatePattern {
                            kind: TemplatePatternKind::Wrapper,
                            output: TemplateOutput::Text,
                            receivers: vec![],
                            declarations: Vec::new(),
                            checks: Default::default(),
                            pieces,
                            formatted_insert: false,
                            folded_provenance: SyntheticInterfaceProvenance::empty(),
                        }),
                        authored_insert: None,
                        sites: None,
                    },
                    folded: None,
                },
                None,
            )
            .unwrap();
        let meter = store.execution_meter();
        let before = (
            store.value_count(),
            meter.borrow().retained_memory_bytes,
            meter.borrow().retained_values,
        );
        let result = store.instantiate_default(root, None, None);
        if child_depth + 5 == MAX_PROJECTION_DEPTH {
            result.expect("nested fallback and splice reach the exact limit");
        } else {
            assert!(matches!(result, Err(ConstValueStoreError::Diagnostic(_))));
            assert_eq!(
                (
                    store.value_count(),
                    meter.borrow().retained_memory_bytes,
                    meter.borrow().retained_values,
                ),
                before
            );
        }
    }
}

#[test]
fn default_graph_charges_template_pieces_without_value_children() {
    let mut store = ConstValueStore::default();
    let root = store
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::Template {
                template: StoredConstTemplate::Portable {
                    pattern: Box::new(ConstTemplatePattern {
                        kind: TemplatePatternKind::Wrapper,
                        output: TemplateOutput::Text,
                        receivers: vec![],
                        declarations: Vec::new(),
                        checks: Default::default(),
                        pieces: vec![TemplatePiece::InsertChild { body: Vec::new() }; 64],
                        formatted_insert: false,
                        folded_provenance: SyntheticInterfaceProvenance::empty(),
                    }),
                    authored_insert: None,
                    sites: None,
                },
                folded: None,
            },
            None,
        )
        .unwrap();
    let meter = store.execution_meter();
    meter.borrow_mut().limits.max_attempt_steps = 16;
    let before = (
        store.value_count(),
        meter.borrow().retained_memory_bytes,
        meter.borrow().retained_values,
    );
    assert!(matches!(
        store.instantiate_default(root, None, None),
        Err(ConstValueStoreError::Diagnostic(_))
    ));
    assert_eq!(
        (
            store.value_count(),
            meter.borrow().retained_memory_bytes,
            meter.borrow().retained_values
        ),
        before
    );
    assert!(matches!(
        store.payload(root),
        Some(ConstValuePayload::Template { .. })
    ));
}

#[test]
fn derived_default_counts_empty_nested_template_lists_and_rolls_back() {
    use crate::compiler_frontend::ast::const_values::const_execution::MAX_PROJECTION_DEPTH;

    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let name = paths
        .try_intern_portable_path("Default/template", &mut strings)
        .unwrap();
    for list_depth in [MAX_PROJECTION_DEPTH - 1, MAX_PROJECTION_DEPTH] {
        let mut pieces = Vec::new();
        for _ in 1..list_depth {
            pieces = vec![TemplatePiece::InsertChild { body: pieces }];
        }
        let mut store = ConstValueStore::default();
        let root = store
            .insert_resolved(
                builtin_type_ids::STRING,
                ConstValuePayload::Template {
                    template: StoredConstTemplate::Portable {
                        pattern: Box::new(ConstTemplatePattern {
                            kind: TemplatePatternKind::Wrapper,
                            output: TemplateOutput::Text,
                            receivers: vec![],
                            declarations: Vec::new(),
                            checks: Default::default(),
                            pieces,
                            formatted_insert: false,
                            folded_provenance: SyntheticInterfaceProvenance::empty(),
                        }),
                        authored_insert: None,
                        sites: None,
                    },
                    folded: None,
                },
                None,
            )
            .unwrap();
        let meter = store.execution_meter();
        let before = (
            store.value_count(),
            meter.borrow().retained_memory_bytes,
            meter.borrow().retained_values,
        );
        let result = store.derive_record_default(
            resolved_bool_metadata(),
            [ConstValueField { name, value: root }],
        );
        if list_depth < MAX_PROJECTION_DEPTH {
            result.expect("parent and empty lists reach the exact limit");
        } else {
            assert!(matches!(result, Err(ConstValueStoreError::Diagnostic(_))));
            assert_eq!(
                (
                    store.value_count(),
                    meter.borrow().retained_memory_bytes,
                    meter.borrow().retained_values,
                ),
                before
            );
        }
    }
}

#[test]
fn const_graph_height_reports_projection_limit_and_span() {
    use crate::compiler_frontend::ast::const_values::const_execution::MAX_PROJECTION_DEPTH;

    let span = Some(SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::source_start(),
    ));
    assert!(check_const_graph_height(1, MAX_PROJECTION_DEPTH - 1, span).is_ok());
    assert!(matches!(
        check_const_graph_height(1, MAX_PROJECTION_DEPTH, span),
        Err(TemplateError::Budget(ConstBudgetExhaustion {
            category: ConstBudgetCategory::Work,
            unit: ConstBudgetUnit::ProjectionLevels,
            limit,
            span: actual,
            ..
        })) if limit == MAX_PROJECTION_DEPTH as u64 && actual == span
    ));
}

#[test]
fn derived_defaults_isolate_repeated_child_applications() {
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let first_name = paths
        .try_intern_portable_path("Root/first", &mut strings)
        .unwrap();
    let second_name = paths
        .try_intern_portable_path("Root/second", &mut strings)
        .unwrap();
    let mut store = ConstValueStore::default();
    let child = store
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Text(strings.intern("same"))),
            None,
        )
        .unwrap();
    let root = store
        .derive_record_default(
            resolved_bool_metadata(),
            [
                ConstValueField {
                    name: first_name,
                    value: child,
                },
                ConstValueField {
                    name: second_name,
                    value: child,
                },
            ],
        )
        .unwrap();
    let Some(ConstValuePayload::Record(fields)) = store.payload(root) else {
        panic!("derived record");
    };
    assert_ne!(
        store.shared_allocation(fields[0].value),
        store.shared_allocation(fields[1].value)
    );
    assert_ne!(
        store.shared_allocation(fields[0].value),
        store.shared_allocation(child)
    );
    assert_ne!(
        store.shared_allocation(fields[1].value),
        store.shared_allocation(child)
    );
}

#[test]
fn default_application_rebinds_nested_generic_nominal_identities() {
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let parent_path = paths
        .try_intern_portable_path("Owner/settings", &mut strings)
        .unwrap();
    let child_path = paths
        .try_intern_portable_path("Owner/settings/bounds", &mut strings)
        .unwrap();
    let leaf_path = paths
        .try_intern_portable_path("Owner/settings/bounds/visible", &mut strings)
        .unwrap();
    let mut environment = TypeEnvironment::new();
    let parameters = environment.register_generic_parameter_list(
        [(TypeParameterId(0), strings.intern("T"))].into_iter(),
        &Default::default(),
    );
    let parameter_type = environment
        .type_id_for_generic_parameter(parameters.canonical_by_local[&TypeParameterId(0)])
        .unwrap();
    let (child_nominal, _) = environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: child_path,
        generic_parameters: Some(parameters.list_id),
        fields: vec![FieldDefinition {
            name: leaf_path,
            type_id: builtin_type_ids::BOOL,
            span: None,
        }]
        .into_boxed_slice(),
        variants: Box::new([]),
    });
    let generic_child =
        environment.intern_generic_instance(child_nominal, Box::new([parameter_type]));
    let (parent_nominal, _) = environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: parent_path,
        generic_parameters: Some(parameters.list_id),
        fields: vec![FieldDefinition {
            name: child_path,
            type_id: generic_child,
            span: None,
        }]
        .into_boxed_slice(),
        variants: Box::new([]),
    });
    let generic_parent =
        environment.intern_generic_instance(parent_nominal, Box::new([parameter_type]));
    let concrete_parent =
        environment.intern_generic_instance(parent_nominal, Box::new([builtin_type_ids::BOOL]));
    let concrete_child = environment.fields_for(concrete_parent).unwrap()[0].type_id;

    let mut store = ConstValueStore::default();
    let leaf = store
        .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
        .unwrap();
    let child = store
        .insert_resolved(
            generic_child,
            ConstValuePayload::Record(vec![ConstValueField {
                name: leaf_path,
                value: leaf,
            }]),
            None,
        )
        .unwrap();
    let prototype = store
        .insert_resolved(
            generic_parent,
            ConstValuePayload::Record(vec![ConstValueField {
                name: child_path,
                value: child,
            }]),
            None,
        )
        .unwrap();
    let first = store
        .instantiate_default(prototype, Some((concrete_parent, &environment)), None)
        .unwrap();
    let second = store
        .instantiate_default(prototype, Some((concrete_parent, &environment)), None)
        .unwrap();
    assert_eq!(store.metadata(first).unwrap().type_id, concrete_parent);
    let Some(ConstValuePayload::Record(first_fields)) = store.payload(first) else {
        panic!("first default record");
    };
    let Some(ConstValuePayload::Record(second_fields)) = store.payload(second) else {
        panic!("second default record");
    };
    assert_eq!(
        store.metadata(first_fields[0].value).unwrap().type_id,
        concrete_child
    );
    assert_eq!(store.metadata(child).unwrap().type_id, generic_child);
    assert_ne!(
        store.shared_allocation(first_fields[0].value),
        store.shared_allocation(second_fields[0].value)
    );
}

fn record_type(path: PathId, fields: &[PathId]) -> TypeId {
    TypeEnvironment::new()
        .register_nominal_custom(CustomTypeDefinition {
            id: NominalTypeId(0),
            path,
            fields: fields
                .iter()
                .map(|name| FieldDefinition {
                    name: *name,
                    type_id: builtin_type_ids::BOOL,
                    span: None,
                })
                .collect(),
            generic_parameters: None,
            variants: Box::new([]),
        })
        .1
}

#[test]
fn record_fields_keep_authored_order() {
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let record_path = paths
        .try_intern_portable_path("Record", &mut strings)
        .expect("record path");
    let alpha = paths
        .try_intern_child(record_path, strings.intern("alpha"))
        .expect("field path");
    let beta = paths
        .try_intern_child(record_path, strings.intern("beta"))
        .expect("field path");
    let record_type = record_type(record_path, &[alpha, beta]);
    let mut store = ConstValueStore::default();
    let value = store
        .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
        .expect("field");
    let root = store
        .insert_resolved(
            record_type,
            ConstValuePayload::Record(vec![
                ConstValueField { name: alpha, value },
                ConstValueField { name: beta, value },
            ]),
            None,
        )
        .expect("record");
    let Some(ConstValuePayload::Record(fields)) = store.payload(root) else {
        panic!("record payload");
    };
    assert_eq!(
        fields.iter().map(|field| field.name).collect::<Vec<_>>(),
        vec![alpha, beta]
    );
    store
        .fold_value(root, &mut |_, visit| -> Result<(), InfrastructureFailure> {
            if let ConstValueVisit::Record(fields) = visit {
                assert_eq!(
                    fields.iter().map(|field| *field.name).collect::<Vec<_>>(),
                    vec![alpha, beta]
                );
                assert!(
                    fields
                        .iter()
                        .all(|field| field.type_id == builtin_type_ids::BOOL)
                );
            }
            Ok(())
        })
        .expect("record visitor");
}

#[test]
fn duplicate_record_field_name_is_a_construction_error() {
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let record_path = paths
        .try_intern_portable_path("Record", &mut strings)
        .expect("record path");
    let name = paths
        .try_intern_child(record_path, strings.intern("name"))
        .expect("field path");
    let record_type = record_type(record_path, &[name]);
    let mut store = ConstValueStore::default();
    let value = store
        .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
        .expect("field");
    let error = store
        .insert_resolved(
            record_type,
            ConstValuePayload::Record(vec![
                ConstValueField { name, value },
                ConstValueField { name, value },
            ]),
            None,
        )
        .expect_err("duplicate fields");
    assert!(matches!(error, ConstValueStoreError::Infrastructure(_)));
    assert_eq!(store.values.len(), 1, "failed parent is never committed");
}

#[test]
fn fixed_scalar_values_round_trip_with_exact_bits_and_type() {
    let values = [
        FixedScalarValue::unsigned(FixedScalar::U64, u64::MAX).expect("U64 maximum"),
        FixedScalarValue::signed(FixedScalar::I64, i64::MIN).expect("I64 minimum"),
        FixedScalarValue::binary_float(FixedScalar::F16, -0.0).expect("negative zero"),
        FixedScalarValue::binary_float(FixedScalar::F16, 2f64.powi(-24)).expect("F16 subnormal"),
    ];
    let mut store = ConstValueStore::default();
    for value in values {
        let type_id = builtin_type_ids::fixed_scalar(value.scalar());
        let id = store
            .insert_resolved(type_id, ConstValuePayload::FixedScalar(value), None)
            .expect("scalar");
        assert!(
            matches!(store.payload(id), Some(ConstValuePayload::FixedScalar(stored)) if *stored == value)
        );
        assert_eq!(store.metadata(id).expect("metadata").type_id, type_id);
        let visited = store
            .fold_value(id, &mut |_, visit| -> Result<_, InfrastructureFailure> {
                match visit {
                    ConstValueVisit::FixedScalar(value) => Ok(value),
                    _ => Err(InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "Expected fixed scalar.",
                    )),
                }
            })
            .expect("scalar visitor");
        assert_eq!(visited, value);
    }
    assert_eq!(
        values[2].as_f64().expect("float").to_bits(),
        (-0.0f64).to_bits()
    );
    assert_ne!(
        values[2],
        FixedScalarValue::binary_float(FixedScalar::F16, 0.0).expect("positive zero")
    );
}

#[test]
fn const_record_aliases_share_the_target_root() {
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let meta = paths
        .try_intern_portable_path("meta", &mut strings)
        .expect("path");
    let alias = paths
        .try_intern_portable_path("alias", &mut strings)
        .expect("path");
    let record_path = paths
        .try_intern_portable_path("Record", &mut strings)
        .expect("record path");
    let alpha = paths
        .try_intern_child(record_path, strings.intern("alpha"))
        .expect("field path");
    let record_type = record_type(record_path, &[alpha]);
    let mut store = ConstValueStore::default();
    let child = store
        .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
        .expect("field");
    let root = store
        .insert_resolved(
            record_type,
            ConstValuePayload::Record(vec![ConstValueField {
                name: alpha,
                value: child,
            }]),
            None,
        )
        .expect("record");
    store.bind_module_constant(meta, root).expect("target");
    store.bind_module_constant(alias, root).expect("alias");
    assert_eq!(store.value_for_path(&meta), store.value_for_path(&alias));
    let alpha = strings.intern("alpha");
    assert_eq!(store.field_value(root, alpha, &paths), Some(child));
}

/// Shared graph depth for the one-mebibyte traversal tests.
const DEEP_CHAIN_DEPTH: usize = 2048;

/// Marks the child copy that runs the bounded constant-graph worker.
const STACK_BUDGET_CHILD_ENV: &str = "MOTH_CONST_VALUE_STACK_BUDGET_CHILD";

/// Keep depth-sensitive graph walks on a bounded native stack inside their own child test.
fn on_one_mib_stack(test_suffix: &str, body: impl FnOnce() + Send + 'static) {
    if std::env::var_os(STACK_BUDGET_CHILD_ENV).is_none() {
        run_stack_budgeted_child(
            module_path!(),
            test_suffix,
            STACK_BUDGET_CHILD_ENV,
            "deep constant chain must fit a 1 MiB stack",
        );
        return;
    }

    std::thread::Builder::new()
        .name("const-graph-deep-chain".into())
        .stack_size(1024 * 1024)
        .spawn(body)
        .expect("spawn one mebibyte test thread")
        .join()
        .expect("deep constant chain completes");
}

/// Walks one single-child collection chain with a loop and checks the boolean leaf it ends on.
fn assert_collection_chain_leaf(store: &ConstValueStore, root: ConstValueId, depth: usize) {
    let mut id = root;
    for _ in 0..depth {
        let Some(ConstValuePayload::Collection(children)) = store.payload(id) else {
            panic!("chain level is a collection");
        };
        assert_eq!(children.len(), 1);
        id = children[0];
    }
    assert!(matches!(
        store.payload(id),
        Some(ConstValuePayload::Bool(true))
    ));
}

#[test]
fn stage_values_marks_a_deep_staged_chain_without_recursion() {
    on_one_mib_stack(
        "stage_values_marks_a_deep_staged_chain_without_recursion",
        || {
            let mut store = ConstValueStore::default();
            let root = store
                .stage_values(|candidate| -> Result<_, ConstValueStoreError> {
                    let mut id = candidate.insert_value(
                        ConstValueMetadata::resolved(
                            builtin_type_ids::BOOL,
                            None,
                            ValueMode::ImmutableOwned,
                        ),
                        ConstValuePayload::Bool(true),
                    )?;
                    for _ in 0..DEEP_CHAIN_DEPTH {
                        id = candidate.insert_value(
                            ConstValueMetadata::resolved(
                                builtin_type_ids::BOOL,
                                None,
                                ValueMode::ImmutableOwned,
                            ),
                            ConstValuePayload::Collection(vec![id]),
                        )?;
                    }
                    Ok(Some(id))
                })
                .expect("staged chain")
                .expect("selected root");
            assert_collection_chain_leaf(&store, root, DEEP_CHAIN_DEPTH);
        },
    );
}

/// Resolved `Bool` metadata for the staging tests, which only need distinct leaf rows.
fn resolved_bool_metadata() -> ConstValueMetadata {
    ConstValueMetadata::resolved(builtin_type_ids::BOOL, None, ValueMode::ImmutableOwned)
}

#[test]
fn stage_values_commits_each_root_of_a_multi_root_candidate_and_leaves_unreachable_rows_out() {
    let mut store = ConstValueStore::default();
    let roots = store
        .stage_values(|candidate| -> Result<_, ConstValueStoreError> {
            // Staged but never selected as a root, so it is unreachable and must not be committed.
            candidate.insert_value(resolved_bool_metadata(), ConstValuePayload::Bool(false))?;
            let first =
                candidate.insert_value(resolved_bool_metadata(), ConstValuePayload::Bool(true))?;
            let second =
                candidate.insert_value(resolved_bool_metadata(), ConstValuePayload::Bool(false))?;
            Ok(Some(vec![first, second]))
        })
        .expect("multi-root candidate should stage")
        .expect("the candidate should select its roots");
    assert_eq!(roots.len(), 2);
    assert!(matches!(
        store.payload(roots[0]),
        Some(ConstValuePayload::Bool(true))
    ));
    assert!(matches!(
        store.payload(roots[1]),
        Some(ConstValuePayload::Bool(false))
    ));
    // Only the two selected roots were committed, so no row exists at the next index.
    assert!(store.value(ConstValueId(2)).is_none());
}

#[test]
fn stage_values_discards_every_staged_row_when_a_multi_root_producer_fails() {
    let mut store = ConstValueStore::default();
    let failed = store.stage_values(
        |candidate| -> Result<Option<Vec<ConstValueId>>, ConstValueStoreError> {
            let staged =
                candidate.insert_value(resolved_bool_metadata(), ConstValuePayload::Bool(true))?;
            // The child belongs to no row of this candidate, so this insert fails after `staged`
            // is already staged: the partial state that staging must throw away.
            candidate.insert_value(
                resolved_bool_metadata(),
                ConstValuePayload::Collection(vec![ConstValueId(u32::MAX)]),
            )?;
            Ok(Some(vec![staged]))
        },
    );
    assert!(failed.is_err());
    assert!(
        store.value(ConstValueId(0)).is_none(),
        "a failed multi-root candidate must leave no committed row"
    );
}

#[test]
fn stage_values_refuses_a_root_that_names_no_row_and_commits_nothing() {
    let mut store = ConstValueStore::default();
    let refused = store.stage_values(
        |candidate| -> Result<Option<Vec<ConstValueId>>, ConstValueStoreError> {
            let staged =
                candidate.insert_value(resolved_bool_metadata(), ConstValuePayload::Bool(false))?;
            // Committed roots are valid without staging, so the refused root must resolve to
            // neither a committed row nor a candidate row: index 99 does neither.
            Ok(Some(vec![staged, ConstValueId(99)]))
        },
    );
    assert!(refused.is_err());
    assert!(
        store.value(ConstValueId(0)).is_none(),
        "a refused candidate must leave no committed row"
    );
}

#[test]
fn ingest_view_reads_a_deep_expression_chain_without_recursion() {
    on_one_mib_stack(
        "ingest_view_reads_a_deep_expression_chain_without_recursion",
        || {
            let mut store = ConstValueStore::default();
            let leaf = store
                .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
                .expect("leaf");
            let mut builder = AstExpressionBuilder::new().unwrap();
            let mut expression = builder
                .append_expression(
                    ExpressionOp::Constant(leaf),
                    None,
                    builtin_type_ids::BOOL,
                    ValueMode::ImmutableOwned,
                )
                .expect("constant leaf")
                .id();
            for _ in 0..DEEP_CHAIN_DEPTH {
                let items = builder
                    .append_children(vec![builder.own(expression)], None)
                    .expect("collection items");
                expression = builder
                    .append_expression(
                        ExpressionOp::Collection(items),
                        None,
                        builtin_type_ids::BOOL,
                        ValueMode::ImmutableOwned,
                    )
                    .expect("collection row")
                    .id();
            }
            let id = store
                .ingest_view(
                    builder.view(expression).expect("bound root"),
                    &TypeEnvironment::default(),
                    &mut StringTable::default(),
                    &mut |_| {
                        Err(InfrastructureFailure::internal(
                            CompilerStage::ConstantEvaluation,
                            "templates are absent",
                        )
                        .into())
                    },
                )
                .expect("deep collection ingests");
            assert_collection_chain_leaf(&store, id, DEEP_CHAIN_DEPTH);
        },
    );
}

#[test]
fn fold_value_traverses_a_deep_chain_without_recursion() {
    on_one_mib_stack(
        "fold_value_traverses_a_deep_chain_without_recursion",
        || {
            let mut store = ConstValueStore::default();
            let leaf = store
                .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
                .expect("chain leaf");
            let mut chain = leaf;
            let mut chain_ids = vec![leaf];
            for _ in 0..DEEP_CHAIN_DEPTH {
                chain = store
                    .insert_resolved(
                        builtin_type_ids::BOOL,
                        ConstValuePayload::Collection(vec![chain]),
                        None,
                    )
                    .expect("one chain level");
                chain_ids.push(chain);
            }
            let mut visited_depths = Vec::new();
            let root_depth = store
                .fold_value(
                    chain,
                    &mut |metadata, visit| -> Result<usize, InfrastructureFailure> {
                        let depth = match visit {
                            ConstValueVisit::Bool(true) => 0,
                            ConstValueVisit::Collection(mut children) => {
                                assert_eq!(children.len(), 1);
                                children.pop().expect("single child") + 1
                            }
                            _ => panic!("only the collection chain and its true leaf are visited"),
                        };
                        assert!(std::ptr::eq(
                            metadata,
                            store.metadata(chain_ids[depth]).expect("chain metadata")
                        ));
                        visited_depths.push(depth);
                        Ok(depth)
                    },
                )
                .expect("deep visitor completes");
            assert_eq!(root_depth, DEEP_CHAIN_DEPTH);
            assert_eq!(visited_depths, (0..=DEEP_CHAIN_DEPTH).collect::<Vec<_>>());
        },
    );
}

#[test]
fn fold_value_revisits_each_repeated_child_edge_independently() {
    // Deliberately not Clone: each shared edge must produce an independently owned output.
    struct Mapped(String);

    let mut store = ConstValueStore::default();
    let leaf = store
        .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
        .expect("shared leaf");
    let wrapper = store
        .insert_resolved(
            builtin_type_ids::BOOL,
            ConstValuePayload::Collection(vec![leaf]),
            None,
        )
        .expect("shared wrapper");
    let root = store
        .insert_resolved(
            builtin_type_ids::BOOL,
            ConstValuePayload::Collection(vec![wrapper, wrapper]),
            None,
        )
        .expect("repeated wrapper edges");
    let mut leaf_visits = 0;
    let mut callback_order = Vec::new();
    let mapped = store
        .fold_value(
            root,
            &mut |_, visit| -> Result<Mapped, InfrastructureFailure> {
                match visit {
                    ConstValueVisit::Bool(true) => {
                        leaf_visits += 1;
                        callback_order.push("leaf");
                        Ok(Mapped(format!("leaf{leaf_visits}")))
                    }
                    ConstValueVisit::Collection(children) => {
                        callback_order.push("collection");
                        let children = children
                            .into_iter()
                            .map(|child| child.0)
                            .collect::<Vec<_>>();
                        Ok(Mapped(format!("[{}]", children.join(","))))
                    }
                    _ => panic!("only collections and their shared leaf are visited"),
                }
            },
        )
        .expect("repeated edge visitor");
    assert_eq!(mapped.0, "[[leaf1],[leaf2]]");
    assert_eq!(
        callback_order,
        vec!["leaf", "collection", "leaf", "collection", "collection"]
    );
}

fn insert_graph_collection(
    store: &mut ConstValueStore,
    children: Vec<ConstValueId>,
) -> ConstValueId {
    store
        .insert_value(
            resolved_bool_metadata(),
            ConstValuePayload::Collection(children),
        )
        .unwrap()
}

#[derive(Debug, PartialEq, Eq)]
enum GraphEvent {
    Leaf(bool),
    Collection(Option<usize>),
    Reference(usize),
}

fn graph_event<T>(
    _: &super::ConstValue,
    event: ConstValueGraphVisit<'_, T>,
) -> Result<GraphEvent, InfrastructureFailure> {
    Ok(match event {
        ConstValueGraphVisit::Value {
            visit: ConstValueVisit::Bool(value),
            definition: None,
            ..
        } => GraphEvent::Leaf(value),
        ConstValueGraphVisit::Value {
            visit: ConstValueVisit::Collection(_),
            definition,
            ..
        } => GraphEvent::Collection(definition),
        ConstValueGraphVisit::Reference(index) => GraphEvent::Reference(index),
        _ => panic!("unexpected graph event"),
    })
}

fn record_graph_events(
    events: &mut Vec<GraphEvent>,
) -> impl FnMut(&super::ConstValue, ConstValueGraphVisit<'_, ()>) -> Result<(), InfrastructureFailure> + '_
{
    |metadata, event| {
        events.push(graph_event(metadata, event)?);
        Ok(())
    }
}

#[test]
fn fold_graph_roots_repeated_parent_does_not_repeat_its_child_edge() {
    use GraphEvent::*;

    let mut store = ConstValueStore::default();
    let child = insert_graph_collection(&mut store, vec![]);
    let parent = insert_graph_collection(&mut store, vec![child]);
    let mut events = Vec::new();
    store
        .fold_value_graph_roots(&[parent, parent], record_graph_events(&mut events))
        .try_for_each(|root| root)
        .unwrap();
    assert_eq!(
        events,
        [Collection(None), Collection(Some(0)), Reference(0)]
    );
}

#[test]
fn fold_graph_numbers_by_first_occurrence_and_completes_in_dependency_order() {
    use GraphEvent::*;

    let mut store = ConstValueStore::default();
    let earlier_id = insert_graph_collection(&mut store, vec![]);
    let later_id = insert_graph_collection(&mut store, vec![]);
    let parent =
        insert_graph_collection(&mut store, vec![later_id, later_id, earlier_id, earlier_id]);
    let mut events = Vec::new();
    store
        .fold_value_graph_roots(
            &[parent, earlier_id, parent],
            record_graph_events(&mut events),
        )
        .try_for_each(|root| root)
        .unwrap();
    let expected = [
        Collection(Some(1)),
        Reference(1),
        Collection(Some(2)),
        Reference(2),
        Collection(Some(0)),
        Reference(2),
        Reference(0),
    ];
    assert_eq!(events, expected);

    events.clear();
    let root = insert_graph_collection(&mut store, vec![parent, earlier_id, parent]);
    store
        .fold_value_graph(root, &mut record_graph_events(&mut events))
        .unwrap();
    assert_eq!(&events[..expected.len()], &expected);
    assert_eq!(events.last(), Some(&Collection(None)));
}

#[test]
fn fold_graph_roots_preserves_mixed_slots_and_distinct_allocations() {
    use GraphEvent::*;

    let mut store = ConstValueStore::default();
    let leaf = store
        .insert_value(resolved_bool_metadata(), ConstValuePayload::Bool(true))
        .unwrap();
    let shared = insert_graph_collection(&mut store, vec![leaf]);
    let equal_but_distinct = insert_graph_collection(&mut store, vec![leaf]);
    let first = insert_graph_collection(&mut store, vec![leaf]);
    let second = insert_graph_collection(&mut store, vec![leaf]);
    let parent = insert_graph_collection(&mut store, vec![shared, first, second]);
    let roots = [leaf, parent, shared, equal_but_distinct, leaf];
    let mut events = Vec::new();
    store
        .fold_value_graph_roots(&roots, record_graph_events(&mut events))
        .try_for_each(|root| root)
        .unwrap();
    assert_eq!(
        events,
        [
            Leaf(true),
            Leaf(true),
            Collection(Some(0)),
            Leaf(true),
            Collection(None),
            Leaf(true),
            Collection(None),
            Collection(None),
            Reference(0),
            Leaf(true),
            Collection(None),
            Leaf(true),
        ]
    );
}

#[test]
fn fold_graph_roots_keeps_scalar_occurrences_in_order() {
    let mut store = ConstValueStore::default();
    let roots = [false, true, false].map(|scalar| {
        store
            .insert_value(resolved_bool_metadata(), ConstValuePayload::Bool(scalar))
            .unwrap()
    });
    let values = store
        .fold_value_graph_roots(&roots, graph_event)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        values,
        [
            GraphEvent::Leaf(false),
            GraphEvent::Leaf(true),
            GraphEvent::Leaf(false)
        ]
    );
    assert_eq!(store.fold_value_graph_roots(&[], graph_event).count(), 0);
}

#[test]
fn fold_graph_roots_refuses_malformed_or_incomplete_definitions() {
    let mut store = ConstValueStore::default();
    let forward = insert_graph_collection(&mut store, vec![]);
    let definition = insert_graph_collection(&mut store, vec![]);
    let reference = insert_graph_collection(&mut store, vec![]);
    store.values[forward.index()].payload = None;
    store.values[forward.index()].shared_allocation = Some(definition);
    store.values[reference.index()].payload = None;
    store.values[reference.index()].shared_allocation = Some(ConstValueId(u32::MAX));
    let rejects = |store: &ConstValueStore, root| {
        let roots = [root, definition];
        let mut results =
            store.fold_value_graph_roots(&roots, |_, _: ConstValueGraphVisit<'_, ()>| {
                panic!("malformed graph must not reach the visitor")
            });
        assert!(matches!(
            results.next(),
            Some(Err::<(), InfrastructureFailure>(_))
        ));
        assert!(results.next().is_none());
    };
    rejects(&store, forward);
    rejects(&store, reference);
    store.values[reference.index()].shared_allocation = Some(definition);
    store.values[reference.index()].metadata.type_id = builtin_type_ids::STRING;
    rejects(&store, reference);
    store.values[definition.index()].payload =
        Some(ConstValuePayload::Collection(vec![definition]));
    rejects(&store, definition);
}

#[test]
fn fold_value_maps_mixed_composites_in_postorder() {
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let nominal_path = paths
        .try_intern_portable_path("Selection", &mut strings)
        .expect("choice path");
    let field_name = paths
        .try_intern_portable_path("selected", &mut strings)
        .expect("field path");
    let mut store = ConstValueStore::default();
    let mut insert = |payload| {
        store
            .insert_resolved(builtin_type_ids::CHAR, payload, None)
            .expect("mixed graph node")
    };
    let prefix = insert(ConstValuePayload::Char('p'));
    let start = insert(ConstValuePayload::Char('a'));
    let end = insert(ConstValuePayload::Char('z'));
    let range = insert(ConstValuePayload::Range { start, end });
    let coerced = insert(ConstValuePayload::Coerced(range));
    let optional = insert(ConstValuePayload::OptionSome(coerced));
    let choice = insert(ConstValuePayload::Choice {
        nominal_path,
        tag: 3,
        fields: vec![ConstValueField {
            name: field_name,
            value: optional,
        }],
    });
    let empty = insert(ConstValuePayload::Collection(Vec::new()));
    let root = insert(ConstValuePayload::Collection(vec![prefix, choice, empty]));
    let mut callback_order = Vec::new();
    let mapped = store
        .fold_value(
            root,
            &mut |_, visit| -> Result<String, InfrastructureFailure> {
                let (kind, mapped) = match visit {
                    ConstValueVisit::Char(character) => ("char", character.to_string()),
                    ConstValueVisit::Range { start, end } => ("range", format!("({start}..{end})")),
                    ConstValueVisit::Coerced(child) => ("coerced", format!("cast{child}")),
                    ConstValueVisit::OptionSome(child) => ("optional", format!("some({child})")),
                    ConstValueVisit::Choice { tag, fields } => {
                        assert_eq!(fields.len(), 1);
                        assert_eq!(*fields[0].name, field_name);
                        let child = fields.into_iter().next().expect("choice field").value;
                        ("choice", format!("choice{tag}({child})"))
                    }
                    ConstValueVisit::Collection(children) => {
                        ("collection", format!("[{}]", children.join(",")))
                    }
                    _ => panic!("unexpected mixed graph payload"),
                };
                callback_order.push(kind);
                Ok(mapped)
            },
        )
        .expect("mixed visitor");
    assert_eq!(mapped, "[p,choice3(some(cast(a..z))),[]]");
    assert_eq!(
        callback_order,
        vec![
            "char",
            "char",
            "char",
            "range",
            "coerced",
            "optional",
            "choice",
            "collection",
            "collection"
        ]
    );
}

#[test]
fn fold_value_callback_failure_precedes_later_field_lookup() {
    #[derive(Debug)]
    enum VisitFailure {
        Callback,
        Invariant,
    }

    impl From<InfrastructureFailure> for VisitFailure {
        fn from(_error: InfrastructureFailure) -> Self {
            Self::Invariant
        }
    }

    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let first = paths
        .try_intern_portable_path("first", &mut strings)
        .expect("first field");
    let later = paths
        .try_intern_portable_path("later", &mut strings)
        .expect("later field");
    for is_choice in [false, true] {
        let mut store = ConstValueStore::default();
        let leaf = store
            .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
            .expect("first child");
        let fields = vec![
            ConstValueField {
                name: first,
                value: leaf,
            },
            ConstValueField {
                name: later,
                value: leaf,
            },
        ];
        let payload = if is_choice {
            ConstValuePayload::Choice {
                nominal_path: first,
                tag: 0,
                fields,
            }
        } else {
            ConstValuePayload::Record(fields)
        };
        let root = store
            .insert_resolved(builtin_type_ids::BOOL, payload, None)
            .expect("valid field edges");
        // Corrupt a private row after construction to exercise the field lookup invariant.
        let fields = match &mut store.values[root.index()].payload {
            Some(ConstValuePayload::Record(fields) | ConstValuePayload::Choice { fields, .. }) => {
                fields
            }
            _ => panic!("record or choice root"),
        };
        fields[1].value = ConstValueId(u32::MAX);

        let mut callbacks = 0;
        let failure = store.fold_value(root, &mut |_, visit| -> Result<(), VisitFailure> {
            assert!(matches!(visit, ConstValueVisit::Bool(true)));
            callbacks += 1;
            Err(VisitFailure::Callback)
        });
        assert!(matches!(failure, Err(VisitFailure::Callback)));
        assert_eq!(callbacks, 1);

        let mut callbacks = 0;
        let failure = store.fold_value(root, &mut |_, visit| -> Result<(), VisitFailure> {
            assert!(matches!(visit, ConstValueVisit::Bool(true)));
            callbacks += 1;
            Ok(())
        });
        assert!(matches!(failure, Err(VisitFailure::Invariant)));
        assert_eq!(
            callbacks, 1,
            "the earlier field completes before the lookup error"
        );
    }
}
