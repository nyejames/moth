//! Tests the folded publication transaction and its work and memory boundaries.

use super::*;
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::binding::resolve_const_expression_content;
use crate::compiler_frontend::ast::const_values::const_execution::tests::empty_module_scope;
use crate::compiler_frontend::ast::const_values::store::{
    ConstValueMetadata, ConstValueStoreError, StoredConstTemplate,
};
use crate::compiler_frontend::ast::expressions::expression_store::{MapEntry, OwnedExpr};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, Style, Template, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_folding::TirFoldContext;
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrBuilder, TemplateIrNodeId, TemplateIrSummary, TemplateTirPhase, TemplateTirReference,
    TemplateViewContext, TirView, insert_checks,
};
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    InvalidTemplateStructureCode, InvalidTemplateStructureView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::folded_template::{InsertCheck, TemplateOccurrenceSite};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use std::sync::Arc;

#[test]
fn default_promotions_share_the_attempt_and_do_not_charge_rows_twice()
-> Result<(), ConstantFoldError> {
    use super::super::budget::{MAX_RETAINED_VALUES, charge_new_value_text};
    use super::super::rewrite::instantiate_default_in_attempt;

    let mut store = ConstValueStore::default();
    let leaf =
        store.insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)?;
    let ty = TypeEnvironment::new().intern_collection(builtin_type_ids::BOOL, None);
    let root = store.insert_resolved(ty, ConstValuePayload::Collection(vec![leaf, leaf]), None)?;
    let strings = StringTable::new();
    let meter = store.execution_meter();
    let mut budget = ExecutionBudget::new(meter.clone());
    instantiate_default_in_attempt(&mut store, &strings, &mut budget, root, None, None)?;
    let first_steps = budget.attempt.steps.get();
    let first_rows = store.value_count();
    let first_bytes = budget.retained_memory_bytes();
    meter.borrow_mut().limits.max_attempt_steps = first_steps;
    assert!(matches!(
        instantiate_default_in_attempt(&mut store, &strings, &mut budget, root, None, None),
        Err(ConstantFoldError::Budget(exhaustion)) if exhaustion.unit == ConstBudgetUnit::Steps
    ));
    assert_eq!(store.value_count(), first_rows);
    assert_eq!(budget.retained_memory_bytes(), first_bytes);
    meter.borrow_mut().limits.max_attempt_steps = usize::MAX;
    assert_eq!(budget.retained_values, 3, "one row and two child edges");
    let committed = meter.borrow().retained_values;
    budget.retained_values = MAX_RETAINED_VALUES - 2;
    assert!(
        matches!(instantiate_default_in_attempt(&mut store, &strings, &mut budget, root, None, None),
        Err(ConstantFoldError::Budget(exhaustion)) if exhaustion.unit == ConstBudgetUnit::RetainedValues)
    );
    assert_eq!(store.value_count(), first_rows);
    assert_eq!(meter.borrow().retained_values, committed);
    assert_eq!(budget.retained_memory_bytes(), first_bytes);
    budget.retained_values = MAX_RETAINED_VALUES - 3;
    instantiate_default_in_attempt(&mut store, &strings, &mut budget, root, None, None)?;
    assert_eq!(budget.retained_values, MAX_RETAINED_VALUES);
    let retained = budget.retained_memory_bytes();
    meter.borrow_mut().limits.max_attempt_memory_bytes = retained;
    let total_retained = meter.borrow().retained_memory_bytes;
    meter.borrow_mut().limits.max_total_memory_bytes = total_retained;
    let end = store.value_count();
    charge_new_value_text(&store, &strings, end, &mut budget)?;
    assert_eq!(budget.retained_memory_bytes(), retained);
    Ok(())
}

fn metadata() -> ConstValueMetadata {
    ConstValueMetadata::resolved(builtin_type_ids::BOOL, None, ValueMode::ImmutableOwned)
}

fn assert_expansion(
    candidate: &ConstValueCandidate<'_>,
    roots: &[ConstValueId],
    steps: usize,
    count: usize,
) {
    for allowance in [steps, steps - 1] {
        let meter = ConstValueStore::default().execution_meter();
        meter.borrow_mut().limits.max_attempt_steps = allowance;
        let mut budget = ExecutionBudget::new(meter.clone());
        let result = expanded_occurrences(candidate, roots, &mut budget);
        if allowance == steps {
            assert_eq!(result.expect("exact step allowance"), count);
        } else {
            assert!(matches!(
                result,
                Err(ConstantFoldError::Budget(exhaustion))
                    if exhaustion.unit == ConstBudgetUnit::Steps
            ));
        }
        assert_eq!(budget.attempt.steps.get(), steps);
        assert_eq!(budget.retained_memory_bytes(), 0);
        assert_eq!(meter.borrow().retained_memory_bytes, 0);
    }
}

#[test]
fn expanded_occurrences_counts_an_ordinary_tree() -> Result<(), ConstantFoldError> {
    ConstValueStore::default().stage_values(|candidate| {
        let start = candidate.insert_value(metadata(), ConstValuePayload::Bool(true))?;
        let end = candidate.insert_value(metadata(), ConstValuePayload::Bool(false))?;
        let range = candidate.insert_value(metadata(), ConstValuePayload::Range { start, end })?;
        let side = candidate.insert_value(metadata(), ConstValuePayload::Bool(true))?;
        let root =
            candidate.insert_value(metadata(), ConstValuePayload::Collection(vec![range, side]))?;
        // One root reference, four child references and five distinct definitions.
        assert_expansion(candidate, &[root], 10, 5);
        Ok::<_, ConstantFoldError>(Some(root))
    })?;
    Ok(())
}

#[test]
fn expanded_occurrences_counts_map_keys_and_values() -> Result<(), ConstantFoldError> {
    ConstValueStore::default().stage_values(|candidate| {
        let key = candidate.insert_value(metadata(), ConstValuePayload::Bool(true))?;
        let value = candidate.insert_value(metadata(), ConstValuePayload::Bool(false))?;
        let root = candidate.insert_value(
            metadata(),
            ConstValuePayload::Map(vec![MapEntry { key, value }]),
        )?;
        // One root reference, both entry edges and three distinct definitions.
        assert_expansion(candidate, &[root], 6, 3);
        Ok::<_, ConstantFoldError>(Some(root))
    })?;
    Ok(())
}

#[test]
fn expanded_occurrences_counts_shared_edges_and_roots() -> Result<(), ConstantFoldError> {
    ConstValueStore::default().stage_values(|candidate| {
        let leaf = candidate.insert_value(metadata(), ConstValuePayload::Bool(true))?;
        let child =
            candidate.insert_value(metadata(), ConstValuePayload::Collection(vec![leaf]))?;
        let first = candidate.insert_shared_occurrence(metadata(), child)?;
        let second = candidate.insert_shared_occurrence(metadata(), child)?;
        let left = candidate.insert_value(
            metadata(),
            ConstValuePayload::Collection(vec![child, first]),
        )?;
        let right = candidate.insert_value(
            metadata(),
            ConstValuePayload::Collection(vec![first, second]),
        )?;
        let root =
            candidate.insert_value(metadata(), ConstValuePayload::Collection(vec![left, right]))?;
        let roots = vec![root, first, root];
        // Three roots, seven child references and five definitions. The two diamond
        // roots each expand to eleven occurrences; the middle root expands to two.
        assert_expansion(candidate, &roots, 15, 24);
        Ok::<_, ConstantFoldError>(Some(roots))
    })?;
    Ok(())
}

#[test]
fn const_freeze_charges_definition_occurrence_and_owned_edge_once() -> Result<(), ConstantFoldError>
{
    use super::super::budget::MAX_RETAINED_VALUES;
    use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
    use crate::compiler_frontend::synthetic_interface_provenance::{
        SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity,
    };

    let donor = FrozenIdentityHandle::for_domain(StablePackageIdentity::project_local("producer"));
    let spans = [4, 8].map(|offset| super::super::tests::inline_span(offset, 1));
    for slots in [3, 2] {
        let mut store = ConstValueStore::default();
        let leaf =
            store.insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)?;
        let mut insert_shape = |span| {
            store.insert_resolved(
                builtin_type_ids::BOOL,
                ConstValuePayload::OptionSome(leaf),
                Some(span),
            )
        };
        let shape = insert_shape(spans[0])?;
        let alternate = insert_shape(spans[1])?;
        store.detach_imported_spans::<ConstantFoldError>(1, &donor, &mut ())?;
        let mut budget = ExecutionBudget::new(store.execution_meter());
        let mut storage = LiveStorage::default();
        let live = storage.allocate(
            shape,
            [LiveValue::leaf(leaf, Permission::Writable)].into_iter(),
            &mut budget,
        )?;
        let mut occurrence = live;
        occurrence.shape = alternate;
        let before_bytes = budget.retained_memory_bytes();
        budget.retained_values = MAX_RETAINED_VALUES - slots;
        let result = budget.with_scratch(|execution, scratch| {
            let mut publication = PublicationBudget { execution, scratch };
            store.stage_values_with_budget(&mut publication, |candidate, publication| {
                let mut memo = FreezeMemo::default();
                let roots = (|| {
                    let definition =
                        freeze_staged(candidate, &storage, publication, live, 0, &mut memo)?;
                    let occurrence =
                        freeze_staged(candidate, &storage, publication, occurrence, 0, &mut memo)?;
                    Ok::<_, ConstantFoldError>(Some(vec![definition.root, occurrence.root]))
                })();
                let memo_bytes = memo.scratch_bytes;
                drop(memo);
                publication.execution.release_memory_bytes(memo_bytes);
                roots
            })
        });
        if slots == 3 {
            let roots = result.expect("exact slot allowance").expect("two roots");
            assert_eq!(store.shared_allocation(roots[1]), Some(roots[0]));
            assert_eq!(budget.retained_values, MAX_RETAINED_VALUES);
            assert_eq!(
                budget.retained_memory_bytes() - before_bytes,
                5 * std::mem::size_of::<ConstValue>()
            );
            let default = store.instantiate_default(roots[1], None, None)?;
            let fresh_definition = store.shared_allocation(default).expect("shared default");
            assert_ne!(fresh_definition, roots[0]);
            let provenance =
                SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
                    SyntheticInterfaceClass::ProjectContext,
                    "source-config",
                    "offset",
                ));
            let mut copies = [fresh_definition, default];
            let mut fresh_attempt = ExecutionBudget::new(store.execution_meter());
            stage_result_provenance(
                &mut store,
                &StringTable::new(),
                &mut fresh_attempt,
                &mut copies,
                &provenance,
            )?;
            for [definition, occurrence] in
                [[roots[0], roots[1]], [fresh_definition, default], copies]
            {
                for (id, span) in [(definition, spans[0]), (occurrence, spans[1])] {
                    let site = store
                        .occurrence_site(store.value(id).unwrap())
                        .expect("donor site");
                    assert_eq!((site.owner.as_deref(), site.span), (donor.domain(), span));
                }
            }
        } else {
            assert!(matches!(
                result,
                Err(ConstantFoldError::Budget(exhaustion))
                    if exhaustion.unit == ConstBudgetUnit::RetainedValues
            ));
            assert_eq!(store.value_count(), 3);
        }
    }
    Ok(())
}

#[test]
fn const_freeze_publishes_map_entries_inside_the_shared_graph() -> Result<(), ConstantFoldError> {
    use super::super::budget::MAX_RETAINED_VALUES;

    // Three definitions plus one row edge, two map edges and two root edges.
    for slots in [8, 7] {
        let mut store = ConstValueStore::default();
        let insert = |store: &mut ConstValueStore, payload| {
            store.insert_resolved(builtin_type_ids::BOOL, payload, None)
        };
        let key = insert(&mut store, ConstValuePayload::Bool(true))?;
        let row_shape = insert(&mut store, ConstValuePayload::Collection(vec![key]))?;
        let map_shape = insert(
            &mut store,
            ConstValuePayload::Map(vec![MapEntry {
                key,
                value: row_shape,
            }]),
        )?;
        let root_shape = insert(
            &mut store,
            ConstValuePayload::Collection(vec![map_shape, row_shape]),
        )?;
        let published = store.value_count();
        let mut budget = ExecutionBudget::new(store.execution_meter());
        let mut storage = LiveStorage::default();
        let leaf = LiveValue::leaf(key, Permission::Writable);
        let row = storage.allocate(row_shape, [leaf].into_iter(), &mut budget)?;
        let map = storage.allocate(map_shape, [leaf, row].into_iter(), &mut budget)?;
        let root = storage.allocate(root_shape, [map, row].into_iter(), &mut budget)?;
        budget.retained_values = MAX_RETAINED_VALUES - slots;
        let before_bytes = budget.retained_memory_bytes();
        let result = budget.with_scratch(|execution, scratch| {
            let mut publication = PublicationBudget { execution, scratch };
            store.stage_values_with_budget(&mut publication, |candidate, publication| {
                let mut memo = FreezeMemo::default();
                let root = freeze_staged(candidate, &storage, publication, root, 0, &mut memo);
                let memo_bytes = memo.scratch_bytes;
                drop(memo);
                publication.execution.release_memory_bytes(memo_bytes);
                root.map(|root| Some(root.root))
            })
        });
        if slots == 8 {
            let root = result.expect("exact slot allowance").expect("one root");
            let Some(ConstValuePayload::Collection(items)) = store.payload(root) else {
                panic!("the frozen root should stay a collection");
            };
            let Some(ConstValuePayload::Map(entries)) = store.payload(items[0]) else {
                panic!("the frozen map should keep its entries");
            };
            assert_eq!(entries[0].key, key);
            // The entry value and the sibling element name one frozen row.
            assert_eq!(entries[0].value, items[1]);
            assert_ne!(items[1], row_shape);
            assert_eq!(budget.retained_values, MAX_RETAINED_VALUES);
            // Growing four rows to eight keeps three new rows and one spare. Three collection
            // edges and the one map entry are owned backing.
            assert_eq!(
                budget.retained_memory_bytes() - before_bytes,
                4 * std::mem::size_of::<ConstValue>()
                    + 3 * std::mem::size_of::<ConstValueId>()
                    + std::mem::size_of::<MapEntry<ConstValueId>>()
            );
        } else {
            assert!(matches!(
                result,
                Err(ConstantFoldError::Budget(exhaustion))
                    if exhaustion.unit == ConstBudgetUnit::RetainedValues
            ));
            assert_eq!(store.value_count(), published);
        }
    }
    Ok(())
}

fn store_with_prefix(count: usize) -> (ConstValueStore, Vec<ConstValueId>) {
    let mut store = ConstValueStore::default();
    let roots = store
        .stage_values(|candidate| {
            (0..count)
                .map(|_| candidate.insert_value(metadata(), ConstValuePayload::Bool(true)))
                .collect::<Result<Vec<_>, _>>()
                .map(Some)
        })
        .expect("prefix insertion")
        .expect("prefix roots");
    (store, roots)
}

#[test]
fn stage_values_budget_checks_peak_with_and_without_destination_growth() {
    let row = std::mem::size_of::<ConstValue>();
    let id = std::mem::size_of::<ConstValueId>();
    // Both prefixes start with capacity four. Charge four staged row slots, one
    // logical result row and one remap entry. An unchanged destination adds no
    // unused slots; growth adds three new spare and four overlapping old slots.
    for (prefix, extra) in [(1, 0), (4, 7)] {
        let peak = (4 + 1 + extra) * row + id;
        for allowance in [peak, peak - 1] {
            let (mut store, roots) = store_with_prefix(prefix);
            let meter = store.execution_meter();
            meter.borrow_mut().limits.max_attempt_memory_bytes = allowance;
            let mut budget = ExecutionBudget::new(meter.clone());
            let result = budget.with_scratch(|execution, scratch| {
                let mut budget = PublicationBudget { execution, scratch };
                store.stage_values_with_budget(&mut budget, |candidate, budget| {
                    candidate.reserve_staged_row(budget)?;
                    let staged =
                        candidate.insert_value(metadata(), ConstValuePayload::Bool(false))?;
                    Ok(Some(staged))
                })
            });
            if allowance == peak {
                let committed = result.expect("exact limit").expect("promoted row");
                assert!(matches!(
                    store.payload(committed),
                    Some(ConstValuePayload::Bool(false))
                ));
                assert_eq!(store.value_count(), prefix + 1);
            } else {
                assert!(matches!(
                    result,
                    Err(ConstantFoldError::Budget(exhaustion))
                        if exhaustion.category == ConstBudgetCategory::Memory
                ));
                assert_eq!(store.value_count(), prefix);
            }
            for root in roots {
                assert!(matches!(
                    store.payload(root),
                    Some(ConstValuePayload::Bool(true))
                ));
            }
            let spare = if prefix == 4 { 3 } else { 0 };
            let retained = if allowance == peak {
                (spare + 1) * row
            } else {
                0
            };
            assert_eq!(budget.retained_memory_bytes(), retained);
            assert_eq!(meter.borrow().retained_memory_bytes, retained);
        }
    }
}

#[test]
fn stage_values_budget_failure_in_later_slot_drops_staged_capacity() {
    let row = std::mem::size_of::<ConstValue>();
    let (mut store, existing) = store_with_prefix(1);
    let meter = store.execution_meter();
    // Four staged rows fit; growing to eight while the original four remain live does not.
    meter.borrow_mut().limits.max_attempt_memory_bytes = 12 * row - 1;
    let mut budget = ExecutionBudget::new(meter.clone());
    let result = budget.with_scratch(|execution, scratch| {
        let mut budget = PublicationBudget { execution, scratch };
        store.stage_values_with_budget(&mut budget, |candidate, budget| {
            for _ in 0..5 {
                candidate.reserve_staged_row(budget)?;
                candidate.insert_value(metadata(), ConstValuePayload::Bool(false))?;
            }
            Ok(Some(existing[0]))
        })
    });
    assert!(matches!(
        result,
        Err(ConstantFoldError::Budget(exhaustion))
            if exhaustion.category == ConstBudgetCategory::Memory
    ));
    assert_eq!(store.value_count(), 1);
    assert!(matches!(
        store.payload(existing[0]),
        Some(ConstValuePayload::Bool(true))
    ));
    assert_eq!(budget.retained_memory_bytes(), 0);
    assert_eq!(meter.borrow().retained_memory_bytes, 0);
}

#[test]
fn promotion_reuses_accounted_spare_across_attempts() -> Result<(), ConstantFoldError> {
    use super::super::budget::MAX_RETAINED_VALUES;
    use crate::compiler_frontend::synthetic_interface_provenance::{
        SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity,
    };

    let mut store = ConstValueStore::default();
    let meter = store.execution_meter();
    let row = std::mem::size_of::<ConstValue>();
    let remap = std::mem::size_of::<ConstValueId>();
    // No additional capacity is needed for the second result. Its aggregate
    // peak must match the first, not duplicate some previously charged spare.
    let peak = 8 * row + remap;
    meter.borrow_mut().limits.max_total_memory_bytes = peak;
    let promote = |store: &mut ConstValueStore, attempt: &mut ExecutionBudget| {
        attempt.with_scratch(|execution, scratch| {
            let mut budget = PublicationBudget { execution, scratch };
            store.stage_values_with_budget(&mut budget, |candidate, budget| {
                candidate.reserve_staged_row(budget)?;
                Ok(Some(
                    candidate.insert_value(metadata(), ConstValuePayload::Bool(true))?,
                ))
            })
        })
    };
    let mut first = ExecutionBudget::new(meter.clone());
    promote(&mut store, &mut first)?;
    assert_eq!(first.retained_memory_bytes(), 4 * row);
    assert_eq!(meter.borrow().retained_memory_bytes, 4 * row);
    let mut second = ExecutionBudget::new(meter.clone());
    meter.borrow_mut().limits.max_total_memory_bytes = peak - 1;
    assert!(matches!(
        promote(&mut store, &mut second),
        Err(ConstantFoldError::Budget(_))
    ));
    assert_eq!(store.value_count(), 1);
    assert_eq!(first.retained_memory_bytes(), 4 * row);
    assert_eq!(second.retained_memory_bytes(), 0);
    assert_eq!(meter.borrow().retained_memory_bytes, 4 * row);
    meter.borrow_mut().limits.max_total_memory_bytes = peak;
    promote(&mut store, &mut second)?;
    assert_eq!(store.value_count(), 2);
    assert_eq!(first.retained_memory_bytes(), 3 * row);
    assert_eq!(second.retained_memory_bytes(), row);
    assert_eq!(meter.borrow().retained_memory_bytes, 4 * row);
    store.insert_value(metadata(), ConstValuePayload::Bool(false))?;
    assert_eq!(meter.borrow().retained_memory_bytes, 3 * row);
    drop(store);
    assert_eq!(second.retained_memory_bytes(), row);
    assert_eq!(meter.borrow().retained_memory_bytes, 2 * row);

    let strings = StringTable::new();
    let provenance = SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "source-config",
        "offset",
    ));
    let extra = provenance.owned_allocation_bytes();
    for same_attempt in [true, false] {
        let mut store = ConstValueStore::default();
        let meter = store.execution_meter();
        let mut owner = ExecutionBudget::new(meter.clone());
        promote(&mut store, &mut owner)?;
        owner.retain_values(1, None)?;
        register_precharged_value(&store, &strings, 0, &mut owner)?;
        // The raw append is a gap in the owning attempt, but a pre-existing row
        // in a new attempt. In both cases it leaves two funded spare slots.
        let source = store.insert_value(metadata(), ConstValuePayload::Bool(false))?;
        let owner_counters = owner.attempt.clone();
        let mut fresh = ExecutionBudget::new(meter.clone());
        let budget = if same_attempt { &mut owner } else { &mut fresh };
        let attempt_fit = if same_attempt { 4 * row } else { row } + extra;
        let total_fit = (3 + usize::from(same_attempt)) * row + extra;
        let set_limits = |attempt, total| {
            let mut meter = meter.borrow_mut();
            meter.limits.max_attempt_memory_bytes = attempt;
            meter.limits.max_total_memory_bytes = total;
        };
        let append = |store: &mut ConstValueStore, budget: &mut ExecutionBudget| {
            attach_live_provenance(store, &strings, budget, source, &provenance)
        };
        let ledger = |store: &ConstValueStore, budget: &ExecutionBudget| {
            let meter = meter.borrow();
            (
                store.value_count(),
                budget.charged_values,
                budget.retained_memory_bytes(),
                budget.retained_values,
                owner_counters.memory_bytes.get(),
                meter.retained_memory_bytes,
                meter.retained_values,
            )
        };

        let before = ledger(&store, budget);
        for (attempt, total, short) in [
            (attempt_fit - 1, total_fit, attempt_fit - 1),
            (attempt_fit, total_fit - 1, total_fit - 1),
        ] {
            set_limits(attempt, total);
            assert!(matches!(
                append(&mut store, budget),
                Err(ConstantFoldError::Budget(exhaustion))
                    if exhaustion.unit == ConstBudgetUnit::Mib && exhaustion.limit == short as u64
            ));
            assert_eq!(ledger(&store, budget), before);
        }

        set_limits(attempt_fit, total_fit);
        let fill = MAX_RETAINED_VALUES - budget.retained_values;
        budget.retain_values(fill, None)?;
        let before_refusal = ledger(&store, budget);
        assert!(matches!(
            append(&mut store, budget),
            Err(ConstantFoldError::Budget(exhaustion))
                if exhaustion.unit == ConstBudgetUnit::RetainedValues
        ));
        assert_eq!(ledger(&store, budget), before_refusal);
        budget.release_values(fill);

        let attached = append(&mut store, budget)?;
        assert_eq!(attached.index(), 2);
        assert_eq!(
            store
                .metadata(attached)
                .unwrap()
                .synthetic_interface_provenance,
            provenance
        );
        let added_slots = 1 + usize::from(same_attempt);
        let owner_fit = if same_attempt { attempt_fit } else { 2 * row };
        let covered_start = if same_attempt { 0 } else { 2 };
        let charged = ledger(&store, budget);
        assert_eq!(
            charged,
            (
                3,
                Some((covered_start, 3)),
                attempt_fit,
                before.3 + added_slots,
                owner_fit,
                total_fit,
                before.6 + added_slots
            )
        );
        charge_new_value_text(&store, &strings, covered_start, budget)?;
        assert_eq!(ledger(&store, budget), charged);
        set_limits(usize::MAX, usize::MAX);
        assert_eq!(append(&mut store, budget)?.index(), 3);
        assert!(store.next_row_growth().is_some(), "the destination is full");
        let full = ledger(&store, budget);
        // Four old rows overlap eight new rows. Four of the new rows replace
        // already charged live rows, so the active peak increment is eight rows.
        let growth_peak = 8 * row + extra;
        let attempt_peak = full.2 + growth_peak;
        let total_peak = full.5 + growth_peak;
        for (attempt, total, limit) in [
            (attempt_peak - 1, total_peak, attempt_peak - 1),
            (attempt_peak, total_peak - 1, total_peak - 1),
        ] {
            set_limits(attempt, total);
            assert!(matches!(
                append(&mut store, budget),
                Err(ConstantFoldError::Budget(exhaustion))
                    if exhaustion.unit == ConstBudgetUnit::Mib && exhaustion.limit == limit as u64
            ));
            assert!(store.next_row_growth().is_some());
            assert_eq!(ledger(&store, budget), full);
        }
        set_limits(attempt_peak, total_peak);
        assert_eq!(append(&mut store, budget)?.index(), 4);
        let grown = ledger(&store, budget);
        assert_eq!(grown.1, Some((covered_start, 5)));
        assert_eq!(grown.2, full.2 + 4 * row + extra);
        assert_eq!(grown.3, full.3 + 1);
        assert_eq!(grown.4, if same_attempt { grown.2 } else { full.4 });
        assert_eq!(grown.5, full.5 + 4 * row + extra);
        assert_eq!(grown.6, full.6 + 1);
        drop(store);
        assert_eq!(budget.retained_memory_bytes(), grown.2 - 3 * row);
        assert_eq!(meter.borrow().retained_memory_bytes, grown.5 - 3 * row);
    }
    Ok(())
}

#[test]
fn staged_annotation_charges_template_pieces_but_not_interned_text() {
    use crate::compiler_frontend::ast::const_values::store::{
        ConstStringValue, StoredConstTemplate,
    };
    use crate::compiler_frontend::folded_template::{
        ConstTemplatePattern, TemplateOutput, TemplatePatternKind, TemplatePiece,
    };
    use crate::compiler_frontend::synthetic_interface_provenance::{
        SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity,
    };

    let text = "abc123".repeat(1024);
    let mut strings = StringTable::new();
    let interned = strings.intern(&text);
    let provenance = SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "source-config",
        "title",
    ));
    let mut store = ConstValueStore::default();
    let mut plain = [store
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Text(interned)),
            None,
        )
        .expect("interned string")];
    let mut template = [store
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::Template {
                template: StoredConstTemplate::Portable {
                    pattern: Box::new(ConstTemplatePattern {
                        kind: TemplatePatternKind::Wrapper,
                        output: TemplateOutput::Text,
                        receivers: Vec::new(),
                        declarations: Vec::new(),
                        checks: Default::default(),
                        // Each piece repeats the interned text. Only the piece list is copied.
                        pieces: vec![TemplatePiece::Text(ConstStringValue::Text(interned)); 1024],
                        formatted_insert: false,
                        folded_provenance: Default::default(),
                    }),
                    authored_insert: None,
                    sites: None,
                },
                folded: None,
            },
            None,
        )
        .expect("owned template")];
    let meter = store.execution_meter();
    meter.borrow_mut().limits.max_attempt_memory_bytes = 2048;
    let mut budget = ExecutionBudget::new(meter.clone());
    stage_result_provenance(&mut store, &strings, &mut budget, &mut plain, &provenance)
        .expect("only the interned string ID is copied");
    assert!(matches!(
        store.payload(plain[0]),
        Some(ConstValuePayload::String(ConstStringValue::Text(id))) if *id == interned
    ));
    assert_eq!(
        store
            .metadata(plain[0])
            .expect("new occurrence")
            .synthetic_interface_provenance,
        provenance
    );
    let before = (
        store.value_count(),
        budget.retained_memory_bytes(),
        budget.retained_values,
    );
    assert!(matches!(
        stage_result_provenance(&mut store, &strings, &mut budget, &mut template, &provenance),
        Err(ConstantFoldError::Budget(exhaustion)) if exhaustion.category == ConstBudgetCategory::Memory
    ));
    assert_eq!(
        (
            store.value_count(),
            budget.retained_memory_bytes(),
            budget.retained_values
        ),
        before
    );
    assert_eq!(meter.borrow().retained_memory_bytes, before.1);
}

type CheckSite = TemplateOccurrenceSite<Option<FrozenIdentityHandle>>;

fn check_backing_bytes(checks: usize) -> usize {
    checks * (size_of::<InsertCheck<TypeId>>() + size_of::<CheckSite>())
        + 2 * size_of::<[usize; 2]>()
}

fn template_expression(
    builder: &mut AstExpressionBuilder,
    tir: &mut TemplateIrBuilder<'_>,
    node: TemplateIrNodeId,
    kind: TemplateType,
) -> OwnedExpr {
    let root = tir.finish_template(
        node,
        Style::default(),
        kind,
        TemplateIrSummary::default(),
        None,
    );
    builder
        .template(
            Template {
                tir_reference: TemplateTirReference {
                    root,
                    phase: TemplateTirPhase::Composed,
                    context: TemplateViewContext::default(),
                },
                span: None,
                body_only_directive_span: None,
            },
            ValueMode::ImmutableOwned,
        )
        .expect("template expression")
}

fn assert_binding_failure(
    result: Result<ConstValueId, ConstValueStoreError>,
    reason: InvalidTemplateStructureCode,
) {
    let Err(ConstValueStoreError::Diagnostic(diagnostic)) = result else {
        panic!("expected {reason:?}, got {result:?}");
    };
    let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let facts = compact
        .first()
        .expect("one diagnostic")
        .family_view::<InvalidTemplateStructureView>()
        .expect("template structure diagnostic");
    assert_eq!(facts.reason, reason);
}

#[test]
fn insert_check_backing_is_refunded_when_pattern_folding_fails() {
    use crate::compiler_frontend::ast::ast_nodes::{LoopBindings, RangeEndKind, RangeLoopSpec};
    use crate::compiler_frontend::ast::templates::template_control_flow::TemplateLoopHeader;
    use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;

    let scope = empty_module_scope().with_template_const_loop_iteration_limit(1);
    let mut constants = ConstValueStore::default();
    let mut expressions = AstExpressionBuilder::new().expect("expression store");
    let mut strings = StringTable::new();
    let bounds = [0, 2].map(|value| {
        expressions
            .fixed_scalar(
                &mut constants,
                FixedScalarValue::signed(FixedScalar::I32, value).expect("short I32 range"),
                None,
                ValueMode::ImmutableOwned,
            )
            .expect("range bound")
            .id()
    });
    let expression = {
        let mut store = scope.template_ir_store.borrow_mut();
        let mut tir = TemplateIrBuilder::new(&mut store);
        let text = tir.push_text_node(strings.intern("x"), 1, TemplateSegmentOrigin::Body, None);
        let node = tir.push_loop_node(
            TemplateLoopHeader::Range {
                bindings: Box::new(LoopBindings {
                    item: None,
                    index: None,
                }),
                range: Box::new(RangeLoopSpec {
                    start: bounds[0],
                    end: bounds[1],
                    end_kind: RangeEndKind::Exclusive,
                    step: None,
                    domain: NumericScalar::Fixed(FixedScalar::I32),
                    fast_math: false,
                }),
            },
            text,
            None,
            None,
        );
        template_expression(
            &mut expressions,
            &mut tir,
            node,
            TemplateType::SlotInsert(SlotKey::named(strings.intern("value"))),
        )
    };
    let meter = constants.execution_meter();
    meter.borrow_mut().limits.max_total_memory_bytes = 512;
    let before = meter.borrow().retained_memory_bytes;
    let original_rows = constants.value_count();
    let types = TypeEnvironment::new();
    let mut bind = |scope: &ScopeContext| {
        resolve_const_expression_content(
            expression.id(),
            &mut expressions,
            &mut constants,
            &types,
            scope,
            &mut strings,
        )
    };

    assert_binding_failure(
        bind(&scope),
        InvalidTemplateStructureCode::TemplateConstLoopExpansionLimitExceeded,
    );
    assert_eq!(meter.borrow().retained_memory_bytes, before);

    let scope = scope.with_template_const_loop_iteration_limit(2);
    let value = bind(&scope).expect("the same two-iteration insert now fits");
    assert_eq!(constants.value_count(), original_rows + 1);
    assert_eq!(
        meter.borrow().retained_memory_bytes - before,
        check_backing_bytes(2)
    );
    let Some(ConstValuePayload::Template { template, .. }) = constants.payload(value) else {
        panic!("the insert must publish as a template");
    };
    assert_eq!(
        &*template.pattern().checks,
        &[InsertCheck::Control, InsertCheck::Raw]
    );
}

#[test]
fn insert_check_backing_follows_each_published_child_when_binding_fails() {
    use crate::compiler_frontend::ast::expressions::expression_store::ConstructorField;
    use crate::compiler_frontend::datatypes::definitions::{CustomTypeDefinition, FieldDefinition};
    use crate::compiler_frontend::datatypes::ids::NominalTypeId;

    let scope = empty_module_scope();
    let mut constants = ConstValueStore::default();
    let mut expressions = AstExpressionBuilder::new().expect("expression store");
    let mut strings = StringTable::new();
    let [first, runtime, unconsumed] = {
        let mut store = scope.template_ir_store.borrow_mut();
        let mut tir = TemplateIrBuilder::new(&mut store);
        let key = SlotKey::named(strings.intern("value"));
        let first = tir.push_text_node(strings.intern("a"), 1, TemplateSegmentOrigin::Body, None);
        let unconsumed =
            tir.push_text_node(strings.intern("b"), 1, TemplateSegmentOrigin::Body, None);
        let call = expressions
            .function_call_with_typed_arguments(
                PathId::try_from_index(1).expect("runtime function path"),
                Vec::new(),
                vec![builtin_type_ids::STRING],
                None,
            )
            .expect("runtime call");
        let runtime =
            tir.push_dynamic_expression_node(call.id(), TemplateSegmentOrigin::Body, None);
        [
            template_expression(
                &mut expressions,
                &mut tir,
                first,
                TemplateType::SlotInsert(key),
            ),
            template_expression(&mut expressions, &mut tir, runtime, TemplateType::String),
            template_expression(
                &mut expressions,
                &mut tir,
                unconsumed,
                TemplateType::SlotInsert(key),
            ),
        ]
    };

    let mut types = TypeEnvironment::new();
    let fields: Vec<_> = [first, first, runtime, unconsumed]
        .into_iter()
        .enumerate()
        .map(|(index, value)| ConstructorField {
            name: PathId::try_from_index(index + 3).expect("field path"),
            slot: index as u32,
            authored_ordinal: None,
            value,
        })
        .collect();
    let (_, record) = types.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: PathId::try_from_index(2).expect("record path"),
        fields: fields
            .iter()
            .map(|field| FieldDefinition {
                name: field.name,
                type_id: builtin_type_ids::STRING,
                span: None,
            })
            .collect(),
        generic_parameters: None,
        variants: Box::new([]),
    });
    let record = expressions
        .struct_instance(fields, record, None, ValueMode::ImmutableOwned)
        .expect("record initializer");
    let meter = constants.execution_meter();
    meter.borrow_mut().limits.max_total_memory_bytes = 512;

    let result = resolve_const_expression_content(
        record.id(),
        &mut expressions,
        &mut constants,
        &types,
        &scope,
        &mut strings,
    );
    assert_binding_failure(
        result,
        InvalidTemplateStructureCode::NonFoldableConstTemplate,
    );
    // Both earlier rows remain in direct intake and share one check backing.
    // The template after the refused field was projected but never published.
    assert_eq!(constants.value_count(), 2);
    assert_eq!(meter.borrow().retained_memory_bytes, check_backing_bytes(1));
}

#[test]
fn site_free_insert_alias_admits_only_new_site_backing() {
    use crate::compiler_frontend::folded_template::{
        ConstTemplatePattern, TemplateOutput, TemplatePatternKind,
    };

    let scope = empty_module_scope();
    let mut constants = ConstValueStore::default();
    let mut expressions = AstExpressionBuilder::new().expect("expression store");
    let mut strings = StringTable::new();
    let key = SlotKey::named(strings.intern("value"));
    let checks: Arc<[InsertCheck<TypeId>]> = vec![InsertCheck::Raw; 4].into();
    let original = constants
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::Template {
                template: StoredConstTemplate::Portable {
                    pattern: Box::new(ConstTemplatePattern {
                        kind: TemplatePatternKind::SlotInsert(key),
                        output: TemplateOutput::Text,
                        declarations: Vec::new(),
                        checks: Arc::clone(&checks),
                        receivers: Vec::new(),
                        pieces: Vec::new(),
                        formatted_insert: false,
                        folded_provenance: Default::default(),
                    }),
                    authored_insert: None,
                    sites: None,
                },
                folded: None,
            },
            None,
        )
        .expect("site-free imported insert");
    let (expression, reference) = {
        let mut store = scope.template_ir_store.borrow_mut();
        let mut tir = TemplateIrBuilder::new(&mut store);
        let node = tir.push_sequence_node(Vec::new(), None);
        let expression = template_expression(
            &mut expressions,
            &mut tir,
            node,
            TemplateType::SlotInsert(key),
        );
        let ExpressionOperationView::Template(template) = expressions
            .view_owned(expression)
            .expect("initializer")
            .operation()
        else {
            panic!("expected insert");
        };
        let reference = template.tir_reference;
        store.remember_insert_contract(reference.root, original);
        (expression, reference)
    };
    let meter = constants.execution_meter();
    let scratch = checks.len() * size_of::<CheckSite>();
    let retained = scratch + size_of::<[usize; 2]>();
    let peak = scratch + retained;
    meter.borrow_mut().limits.max_total_memory_bytes = peak - 1;
    {
        let store = scope.template_ir_store.borrow();
        let view = TirView::new(&store, reference.root, reference.phase, reference.context)
            .expect("insert view");
        let context = TirFoldContext::new(&mut strings, &mut expressions, &mut constants, None, 8);
        assert!(matches!(
            insert_checks::project(&view, &context),
            Err(TemplateError::Budget(exhaustion)) if exhaustion.category == ConstBudgetCategory::Memory
        ));
    }
    assert_eq!(meter.borrow().retained_memory_bytes, 0);

    meter.borrow_mut().limits.max_total_memory_bytes = peak;
    let types = TypeEnvironment::new();
    let mut bind = || {
        resolve_const_expression_content(
            expression.id(),
            &mut expressions,
            &mut constants,
            &types,
            &scope,
            &mut strings,
        )
        .expect("alias with no allowance for another check range")
    };
    let first = bind();
    meter.borrow_mut().limits.max_total_memory_bytes = retained;
    let second = bind();
    assert_eq!(meter.borrow().retained_memory_bytes, retained);

    let [first, second] = [first, second].map(|value| {
        let Some(ConstValuePayload::Template { template, .. }) = constants.payload(value) else {
            panic!("alias should publish as an insert");
        };
        assert!(Arc::ptr_eq(&checks, &template.pattern().checks));
        &template.sites().expect("parallel check sites").checks
    });
    assert!(Arc::ptr_eq(first, second));
    assert_eq!(first.len(), checks.len());
    assert!(
        first
            .iter()
            .all(|site| site.span.is_none() && site.owner.is_none())
    );
}

#[test]
fn template_occurrence_copies_boxed_sites_but_shares_immutable_insert_ranges() {
    use crate::compiler_frontend::ast::const_values::store::StoredConstTemplate;
    use crate::compiler_frontend::ast::templates::template::SlotKey;
    use crate::compiler_frontend::datatypes::ids::TypeId;
    use crate::compiler_frontend::folded_template::{
        ConstTemplatePattern, InsertCheck, LocalLeaves, LocalTemplateSites, SlotDeclaration,
        SlotReceiver, TemplateOccurrenceSite, TemplateOutput, TemplatePatternKind,
        TemplateReceiverSite,
    };
    use crate::compiler_frontend::source::FrozenIdentityHandle;

    let pattern = Box::new(ConstTemplatePattern {
        kind: TemplatePatternKind::SlotInsert(SlotKey::Default),
        output: TemplateOutput::Text,
        receivers: vec![SlotReceiver {
            key: SlotKey::Default,
            output: TemplateOutput::Text,
            consumes_value: false,
            replay_condition: None,
            value: None,
        }],
        declarations: vec![
            SlotDeclaration::Guard {
                receiver: 0,
                fixed: None,
            },
            SlotDeclaration::EndGuard,
        ],
        checks: [InsertCheck::Raw].into(),
        pieces: Vec::new(),
        formatted_insert: false,
        folded_provenance: Default::default(),
    });
    let receivers = vec![TemplateReceiverSite {
        default: None,
        span: None,
        owner: None,
    }]
    .into_boxed_slice();
    let sites = Box::new(LocalTemplateSites {
        declaration: None,
        declarations: vec![
            TemplateOccurrenceSite {
                span: None,
                owner: None,
            },
            TemplateOccurrenceSite {
                span: None,
                owner: None,
            },
        ]
        .into_boxed_slice(),
        checks: [TemplateOccurrenceSite {
            span: None,
            owner: None,
        }]
        .into(),
        receivers,
        owner: None,
    });
    let sites_bytes = std::mem::size_of::<LocalTemplateSites>()
        + std::mem::size_of::<TemplateReceiverSite<Option<FrozenIdentityHandle>>>()
        + 2 * std::mem::size_of::<TemplateOccurrenceSite<Option<FrozenIdentityHandle>>>();
    let with_sites = ConstValuePayload::Template {
        template: StoredConstTemplate::Portable {
            pattern: pattern.clone(),
            authored_insert: None,
            sites: Some(sites),
        },
        folded: None,
    };
    let without_sites = ConstValuePayload::Template {
        template: StoredConstTemplate::Portable {
            pattern: pattern.clone(),
            authored_insert: None,
            sites: None,
        },
        folded: None,
    };
    let pattern_bytes = std::mem::size_of::<ConstTemplatePattern<LocalLeaves>>()
        + std::mem::size_of::<SlotReceiver<LocalLeaves>>()
        + 2 * std::mem::size_of::<SlotDeclaration<TypeId>>();
    let copy = with_sites.clone();
    let ranges = |payload: &ConstValuePayload| {
        let ConstValuePayload::Template { template, .. } = payload else {
            unreachable!()
        };
        (
            template.pattern().checks.as_ptr(),
            template.sites().unwrap().checks.as_ptr(),
        )
    };
    assert_eq!(ranges(&copy), ranges(&with_sites));
    assert_eq!(
        occurrence_payload_allocation(&with_sites),
        (pattern_bytes + sites_bytes, 0)
    );
    assert_eq!(
        occurrence_payload_allocation(&without_sites),
        (pattern_bytes, 0)
    );
}

#[test]
fn hash_table_growth_charges_both_backings_then_releases_the_old_one() {
    let meter = ConstValueStore::default().execution_meter();
    let mut budget = ExecutionBudget::new(meter.clone());
    // Four/eight buckets of (u64, u64), each with one control byte and a trailing group.
    let small = 4 * 17 + 16;
    let large = 8 * 17 + 16;
    budget
        .with_scratch(|budget, held| {
            let mut table = FxHashMap::<u64, u64>::default();
            for value in 0..3 {
                budget.reserve_table_scratch(&mut table, held)?;
                table.insert(value, value);
                assert_eq!(budget.retained_memory_bytes(), small);
            }
            meter.borrow_mut().limits.max_attempt_memory_bytes = small + large - 1;
            assert!(matches!(
                budget.reserve_table_scratch(&mut table, held),
                Err(ConstantFoldError::Budget(_))
            ));
            assert_eq!(table.capacity(), 3);
            assert_eq!(budget.retained_memory_bytes(), small);
            meter.borrow_mut().limits.max_attempt_memory_bytes += 1;
            budget.reserve_table_scratch(&mut table, held)?;
            assert_eq!(table.capacity(), 7);
            assert_eq!(budget.retained_memory_bytes(), large);
            assert_eq!(meter.borrow().retained_memory_bytes, large);
            Ok(())
        })
        .expect("exact table growth peak");
    assert_eq!(budget.retained_memory_bytes(), 0);
    assert_eq!(meter.borrow().retained_memory_bytes, 0);
}

#[test]
fn read_only_callee_bindings_release_their_backing_between_calls() {
    let mut store = ConstValueStore::default();
    let shape = store
        .insert_value(metadata(), ConstValuePayload::Bool(true))
        .expect("scalar parameter");
    let meter = store.execution_meter();
    let mut budget = ExecutionBudget::new(meter.clone());
    let mut storage = LiveStorage::default();
    let parameter = storage
        .bind_slot(
            LiveValue::leaf(shape, Permission::ReadOnly),
            Permission::ReadOnly,
            AccessSite::default(),
            &mut budget,
        )
        .expect("inline read-only parameter");
    let overlay = PathId::try_from_index(1).expect("template binding");
    let nested_overlay = PathId::try_from_index(2).expect("nested template binding");
    let before = budget.retained_memory_bytes();
    for _ in 0..16 {
        let mut bindings = FrameBindings::default();
        bindings
            .prepare(PathId::ROOT, &mut budget)
            .expect("callee frame")
            .install(parameter);
        let retained = budget.retained_memory_bytes();
        meter.borrow_mut().limits.max_attempt_memory_bytes = retained;
        let previous = bindings
            .prepare(overlay, &mut budget)
            .expect("spare bucket")
            .install(parameter);
        assert!(bindings.get(&overlay).is_some());
        let nested_previous = bindings
            .prepare(nested_overlay, &mut budget)
            .expect("last spare bucket")
            .install(parameter);
        let shadowed = bindings
            .prepare(PathId::ROOT, &mut budget)
            .expect("shadow an existing name in the full table")
            .install(parameter);
        bindings.restore(PathId::ROOT, shadowed);
        bindings.restore(nested_overlay, nested_previous);
        assert_eq!(budget.retained_memory_bytes(), retained);
        bindings.restore(overlay, previous);
        assert!(bindings.get(&overlay).is_none());
        meter.borrow_mut().limits.max_attempt_memory_bytes =
            retained + std::mem::size_of::<PathId>();
        let paths = bindings
            .sorted_paths(&mut budget)
            .expect("only the active path fits after the overlay exits");
        assert_eq!(&*paths, &[PathId::ROOT]);
        drop(paths);
        drop(bindings);
        assert_eq!(budget.retained_memory_bytes(), before);
        assert_eq!(meter.borrow().retained_memory_bytes, before);
    }
}
