//! Access-generation and commit invariants unreachable through ordinary source.

use super::*;
use crate::compiler_frontend::ast::const_values::store::{ConstValuePayload, ConstValueStore};
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;

fn element() -> LiveValue {
    let shape = ConstValueStore::default()
        .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
        .expect("boolean shape");
    LiveValue::leaf(shape, Permission::Writable)
}

#[test]
fn immutable_scalars_need_no_binding_cells() {
    let mut budget = ExecutionBudget::new(ConstValueStore::default().execution_meter());
    let mut storage = LiveStorage::default();
    let scalar = element();
    let site = AccessSite::default();
    for _ in 0..20_000 {
        let binding = storage
            .bind_slot(scalar, Permission::ReadOnly, site, &mut budget)
            .expect("immutable scalar binding");
        assert!(storage.read(binding.place(), site, &mut budget).is_ok());
        assert!(matches!(
            storage.replace(binding.place(), scalar, site, &mut budget),
            Ok(false)
        ));
    }
    assert!(storage.cells.is_empty());
    assert!(storage.shared.is_empty());
}

#[test]
fn immutable_scalar_keeps_its_external_cell_witness() {
    let mut budget = ExecutionBudget::new(ConstValueStore::default().execution_meter());
    let mut storage = LiveStorage::default();
    let scalar = element();
    let site = AccessSite::default();
    let mutable = storage
        .bind_slot(scalar, Permission::Writable, site, &mut budget)
        .expect("mutable scalar binding");
    let observed = match storage.read(mutable.place(), site, &mut budget) {
        Ok(value) => value,
        Err(_) => panic!("read mutable scalar"),
    };
    let immutable = storage
        .bind_slot(observed, Permission::ReadOnly, site, &mut budget)
        .expect("immutable scalar binding");
    assert_eq!(storage.cells.len(), 1);
    assert!(storage.read(immutable.place(), site, &mut budget).is_ok());
    assert!(matches!(
        storage.replace(mutable.place(), scalar, site, &mut budget),
        Ok(true)
    ));
    assert!(matches!(
        storage.read(immutable.place(), site, &mut budget),
        Err(StorageError::InvalidAccess(_))
    ));
}

#[test]
fn immutable_scalar_keeps_its_external_projection_witness() {
    let mut budget = ExecutionBudget::new(ConstValueStore::default().execution_meter());
    let mut storage = LiveStorage::default();
    let scalar = element();
    let site = AccessSite::default();
    let owner = storage
        .allocate(scalar.shape, [scalar].into_iter(), &mut budget)
        .expect("aggregate");
    let edge = storage
        .project(owner, 0)
        .expect("projection")
        .expect("edge");
    let observed = match storage.read(edge, site, &mut budget) {
        Ok(value) => value,
        Err(_) => panic!("read projected scalar"),
    };
    let immutable = storage
        .bind_slot(observed, Permission::ReadOnly, site, &mut budget)
        .expect("immutable scalar binding");
    assert!(storage.cells.is_empty());
    assert!(storage.read(immutable.place(), site, &mut budget).is_ok());
    assert!(matches!(
        storage.replace(edge, scalar, site, &mut budget),
        Ok(true)
    ));
    assert!(matches!(
        storage.read(immutable.place(), site, &mut budget),
        Err(StorageError::InvalidAccess(_))
    ));
}

#[test]
fn selection_witness_allows_siblings_but_rejects_replaced_subject_and_capture() {
    let mut budget = ExecutionBudget::new(ConstValueStore::default().execution_meter());
    let mut storage = LiveStorage::default();
    let site = AccessSite::default();
    let scalar = element();
    let subject = storage
        .allocate(scalar.shape, [scalar, scalar].into_iter(), &mut budget)
        .expect("subject allocation");
    let binding = storage
        .bind_slot(subject, Permission::Writable, site, &mut budget)
        .expect("subject binding");
    let subject = storage
        .read(binding.place(), site, &mut budget)
        .ok()
        .expect("subject");
    let (subject, selection) = storage
        .select(subject, Some(binding.place()), site, &mut budget)
        .ok()
        .expect("selection");
    let capture = storage
        .project(subject, 0)
        .expect("projection")
        .expect("capture");
    let capture = storage
        .read(capture, site, &mut budget)
        .ok()
        .expect("capture value");
    let capture = storage
        .share(capture, site, &mut budget)
        .expect("capture view");
    let sibling = storage
        .project(subject, 1)
        .expect("projection")
        .expect("sibling");
    assert!(matches!(
        storage.replace(sibling, scalar, site, &mut budget),
        Ok(true)
    ));
    assert!(storage.validate_selection(selection, &mut budget).is_ok());
    assert!(storage.validate_value(capture, &mut budget).is_ok());
    // A later arm can acquire its own capture without revalidating the whole subject.
    let later = storage
        .project(subject, 0)
        .expect("projection")
        .expect("later capture");
    assert!(storage.read(later, site, &mut budget).is_ok());
    assert!(matches!(
        storage.replace(later, scalar, site, &mut budget),
        Ok(true)
    ));
    assert!(matches!(
        storage.validate_value(capture, &mut budget),
        Err(StorageError::InvalidAccess(_))
    ));
    assert!(storage.validate_selection(selection, &mut budget).is_ok());
    assert!(matches!(
        storage.replace(binding.place(), subject, site, &mut budget),
        Ok(true)
    ));
    assert!(matches!(
        storage.validate_selection(selection, &mut budget),
        Err(StorageError::InvalidAccess(_))
    ));
}

#[test]
fn selected_captures_and_derived_aliases_expire_on_subject_replacement() {
    let mut budget = ExecutionBudget::new(ConstValueStore::default().execution_meter());
    let mut storage = LiveStorage::default();
    let site = AccessSite::default();
    let scalar = element();
    let child = storage
        .allocate(scalar.shape, [scalar].into_iter(), &mut budget)
        .expect("child");
    let subject = storage
        .allocate(scalar.shape, [child, scalar].into_iter(), &mut budget)
        .expect("subject");
    let envelope = storage
        .allocate(scalar.shape, [subject].into_iter(), &mut budget)
        .expect("envelope");
    let root = storage
        .bind_slot(envelope, Permission::Writable, site, &mut budget)
        .expect("root");
    let value = storage
        .read(root.place(), site, &mut budget)
        .ok()
        .expect("root value");
    let subject_place = storage
        .project(value, 0)
        .expect("projection")
        .expect("subject place");
    let subject_place = storage
        .anchor_selected_place(subject_place, root.place(), &mut budget)
        .expect("selected subject origin");
    let value = storage
        .read(subject_place, site, &mut budget)
        .ok()
        .expect("subject value");
    let (selected, _) = storage
        .select(value, Some(subject_place), site, &mut budget)
        .ok()
        .expect("selection");
    let capture = storage
        .project(selected, 0)
        .expect("projection")
        .expect("capture");
    let alias = storage
        .acquire_alias(capture, site, &mut budget)
        .expect("alias");
    let child = storage
        .read(alias.place(), site, &mut budget)
        .ok()
        .expect("captured child");
    let derived = storage
        .project(child, 0)
        .expect("projection")
        .expect("derived place");
    let derived_alias = storage
        .acquire_alias(derived, site, &mut budget)
        .expect("derived alias");
    let shared = storage
        .read(derived, site, &mut budget)
        .ok()
        .expect("derived value");
    let shared = storage
        .share(shared, site, &mut budget)
        .expect("shared capture");
    let sibling = storage
        .project(selected, 1)
        .expect("projection")
        .expect("sibling");
    assert!(matches!(
        storage.replace(sibling, scalar, site, &mut budget),
        Ok(true)
    ));
    assert!(
        storage
            .read(derived_alias.place(), site, &mut budget)
            .is_ok()
    );
    assert!(storage.validate_value(shared, &mut budget).is_ok());
    assert!(matches!(
        storage.replace(root.place(), envelope, site, &mut budget),
        Ok(true)
    ));
    assert!(matches!(
        storage.read(alias.place(), site, &mut budget),
        Err(StorageError::InvalidAccess(_))
    ));
    assert!(matches!(
        storage.replace(derived_alias.place(), scalar, site, &mut budget),
        Err(StorageError::InvalidAccess(_))
    ));
    assert!(matches!(
        storage.validate_value(shared, &mut budget),
        Err(StorageError::InvalidAccess(_))
    ));
}

#[test]
fn selection_capture_checks_shared_child_and_never_refreshes_stale_inputs() {
    let mut budget = ExecutionBudget::new(ConstValueStore::default().execution_meter());
    let mut storage = LiveStorage::default();
    let site = AccessSite::default();
    let scalar = element();
    let child = storage
        .allocate(scalar.shape, [scalar].into_iter(), &mut budget)
        .expect("child");
    let subject = storage
        .allocate(scalar.shape, [child, child].into_iter(), &mut budget)
        .expect("subject with shared child");
    let shared = storage
        .share(subject, site, &mut budget)
        .expect("subject view");
    let (selected, witness) = storage
        .select(shared, None, site, &mut budget)
        .ok()
        .expect("selection");
    let first = storage
        .project(selected, 0)
        .expect("projection")
        .expect("first");
    let capture = storage
        .read(first, site, &mut budget)
        .ok()
        .expect("capture");
    let capture = storage
        .share(capture, site, &mut budget)
        .expect("capture view");
    let second = storage
        .project(subject, 1)
        .expect("projection")
        .expect("second");
    let shared_child = storage
        .read(second, site, &mut budget)
        .ok()
        .expect("shared child");
    let member = storage
        .project(shared_child, 0)
        .expect("projection")
        .expect("member");
    assert!(matches!(
        storage.replace(member, scalar, site, &mut budget),
        Ok(true)
    ));
    assert!(storage.validate_selection(witness, &mut budget).is_ok());
    assert!(matches!(
        storage.validate_value(capture, &mut budget),
        Err(StorageError::InvalidAccess(_))
    ));
    assert!(matches!(
        storage.select(shared, None, site, &mut budget),
        Err(StorageError::InvalidAccess(_))
    ));
}

#[test]
fn refused_graph_mutation_preserves_contents_and_access() {
    let constants = ConstValueStore::default();
    let meter = constants.execution_meter();
    let mut budget = ExecutionBudget::new(meter.clone());
    let mut storage = LiveStorage::default();
    let element = element();
    let child = storage
        .allocate(element.shape, [element].into_iter(), &mut budget)
        .expect("child allocation");
    let child_id = child.allocation.expect("child identity");
    let parent = storage
        .allocate(element.shape, [child].into_iter(), &mut budget)
        .expect("parent allocation");
    let read = storage
        .share(parent, AccessSite::default(), &mut budget)
        .expect("immutable view of parent");

    let limit = meter.borrow().limits.max_attempt_steps;
    meter.borrow_mut().limits.max_attempt_steps = budget.attempt.steps.get();
    let result = storage.push(child_id, element, AccessSite::default(), &mut budget);
    assert!(matches!(result, Err(ConstantFoldError::Budget(_))));
    meter.borrow_mut().limits.max_attempt_steps = limit;
    assert_eq!(storage.children(child_id).len(), 1);
    assert!(storage.validate_value(read, &mut budget).is_ok());

    assert!(matches!(
        storage.push(child_id, element, AccessSite::default(), &mut budget),
        Ok(true)
    ));
    assert!(matches!(
        storage.validate_value(read, &mut budget),
        Err(StorageError::InvalidAccess(_))
    ));
}

#[test]
fn exhausted_generation_cannot_wrap_or_commit() {
    let mut budget = ExecutionBudget::new(ConstValueStore::default().execution_meter());
    let mut storage = LiveStorage {
        epoch: u32::MAX,
        ..LiveStorage::default()
    };
    let element = element();
    let collection = storage
        .allocate(element.shape, [element].into_iter(), &mut budget)
        .expect("collection allocation");
    let allocation = collection.allocation.expect("collection identity");
    let read = storage
        .share(collection, AccessSite::default(), &mut budget)
        .expect("immutable view at the last generation");

    let result = storage.remove(allocation, 0, AccessSite::default(), &mut budget);
    assert!(matches!(result, Err(ConstantFoldError::Infrastructure(_))));
    assert_eq!(storage.epoch, u32::MAX);
    assert_eq!(storage.children(allocation).len(), 1);
    assert!(storage.validate_value(read, &mut budget).is_ok());
}

#[test]
fn removing_one_of_two_edges_does_not_detach_the_other_edge() {
    let mut budget = ExecutionBudget::new(ConstValueStore::default().execution_meter());
    let mut storage = LiveStorage::default();
    let element = element();
    let child = storage
        .allocate(element.shape, [element].into_iter(), &mut budget)
        .expect("child allocation");
    let child_id = child.allocation.expect("child identity");
    let parent = storage
        .allocate(element.shape, [child, child].into_iter(), &mut budget)
        .expect("shared edges");
    let parent_id = parent.allocation.expect("parent identity");
    storage
        .remove(parent_id, 0, AccessSite::default(), &mut budget)
        .expect("remove one edge");
    let read = storage
        .share(parent, AccessSite::default(), &mut budget)
        .expect("immutable view after the removal");

    storage
        .push(child_id, element, AccessSite::default(), &mut budget)
        .expect("grow the child retained by the remaining edge");
    assert!(matches!(
        storage.validate_value(read, &mut budget),
        Err(StorageError::InvalidAccess(_))
    ));
}

#[test]
fn repeated_retained_projection_is_checked_once_per_observation() {
    const COUNT: usize = 64;
    let meter = ConstValueStore::default().execution_meter();
    let mut budget = ExecutionBudget::new(meter.clone());
    let mut storage = LiveStorage::default();
    let site = AccessSite::default();
    let scalar = element();
    let other = storage
        .bind_slot(scalar, Permission::Writable, site, &mut budget)
        .expect("unrelated scalar");
    let mut retained = storage
        .share(scalar, site, &mut budget)
        .expect("read-only element");
    for _ in 0..COUNT {
        let owner = storage
            .allocate(scalar.shape, [retained].into_iter(), &mut budget)
            .expect("one retained edge");
        let place = storage
            .project(owner, 0)
            .expect("projection")
            .expect("edge");
        retained = match storage.read(place, site, &mut budget) {
            Ok(value) => value,
            Err(_) => panic!("no write has occurred"),
        };
    }
    let owner = storage
        .allocate(
            scalar.shape,
            std::iter::repeat_n(retained, COUNT),
            &mut budget,
        )
        .expect("many edges sharing their origin");
    let observed = storage
        .share(owner, site, &mut budget)
        .expect("shared owner");
    assert!(matches!(
        storage.replace(other.place(), scalar, site, &mut budget),
        Ok(true)
    ));

    // Plenty for the source edges and their one shared ancestry, not for
    // re-walking every origin for every incoming edge.
    budget.attempt.steps.set(0);
    meter.borrow_mut().limits.max_attempt_steps = 4 * COUNT;
    assert!(storage.validate_value(observed, &mut budget).is_ok());
}

impl LiveStorage {
    /// Inspect the actual vectors and the insert-only site's SwissTable layout independently of
    /// the execution counters. All of these buffers live until the attempt ends.
    pub(in super::super) fn backing_bytes(&self) -> usize {
        fn bytes<T>(items: &Vec<T>) -> usize {
            items.capacity() * size_of::<T>()
        }
        let capacity = self.site_ids.capacity();
        let table = if capacity == 0 {
            0
        } else {
            let buckets = (capacity + 1).next_power_of_two();
            (buckets * size_of::<(AccessSite, SiteId)>()).next_multiple_of(16) + buckets + 16
        };
        bytes(&self.cells)
            + bytes(&self.allocations)
            + bytes(&self.projections)
            + bytes(&self.shared)
            + bytes(&self.sites)
            + table
            + self
                .allocations
                .iter()
                .map(|row| bytes(&row.edges) + bytes(&row.parents))
                .sum::<usize>()
    }
}

#[test]
fn live_arena_charges_all_backing_and_returns_it_at_attempt_exit() {
    let meter = ConstValueStore::default().execution_meter();
    let scalar = element();
    {
        let mut budget = ExecutionBudget::new(meter.clone());
        // A published value in this attempt still belongs to the module after arena teardown.
        budget
            .retain_memory_bytes(31, None)
            .expect("published bytes");
        budget.retain_values(1, None).expect("published slot");
        let mut storage = LiveStorage::default();
        for offset in 0..11 {
            let site = AccessSite {
                span: Some(super::super::tests::inline_span(offset, 1)),
                body: None,
            };
            let child = storage
                .allocate(scalar.shape, [scalar].into_iter(), &mut budget)
                .expect("child");
            let parent = storage
                .allocate(scalar.shape, [child, child].into_iter(), &mut budget)
                .expect("parent");
            storage
                .bind_slot(parent, Permission::ReadOnly, site, &mut budget)
                .expect("shared cell");
            let place = storage
                .project(parent, 0)
                .expect("projection")
                .expect("edge");
            assert!(storage.read(place, site, &mut budget).is_ok());
            assert_eq!(budget.retained_memory_bytes(), 31 + storage.backing_bytes());
            assert_eq!(
                meter.borrow().retained_memory_bytes,
                31 + storage.backing_bytes()
            );
        }
    }
    assert_eq!(meter.borrow().retained_memory_bytes, 31);
    assert_eq!(meter.borrow().retained_values, 1);
}

#[test]
fn live_arena_edge_growth_checks_overlap_before_mutating() {
    let meter = ConstValueStore::default().execution_meter();
    let mut budget = ExecutionBudget::new(meter.clone());
    let mut storage = LiveStorage::default();
    let scalar = element();
    let value = storage
        .allocate(scalar.shape, [scalar; 4].into_iter(), &mut budget)
        .expect("full allocation");
    let owner = value.allocation.expect("owner");
    let shared = storage
        .share(value, AccessSite::default(), &mut budget)
        .expect("witness");
    let before = budget.retained_memory_bytes();
    let slots = budget.retained_values;
    let peak = before + 8 * size_of::<Edge>();
    meter.borrow_mut().limits.max_total_memory_bytes = peak - 1;
    assert!(matches!(
        storage.push(owner, scalar, AccessSite::default(), &mut budget),
        Err(ConstantFoldError::Budget(_))
    ));
    assert_eq!(storage.epoch, 0);
    assert_eq!(storage.children(owner).len(), 4);
    assert!(storage.validate_value(shared, &mut budget).is_ok());
    assert_eq!(budget.retained_memory_bytes(), before);
    assert_eq!(budget.retained_values, slots);

    meter.borrow_mut().limits.max_total_memory_bytes = peak;
    assert!(
        storage
            .push(owner, scalar, AccessSite::default(), &mut budget)
            .expect("exact peak fits")
    );
    assert_eq!(
        budget.retained_memory_bytes(),
        before + 4 * size_of::<Edge>()
    );
    assert!(matches!(
        storage.validate_value(shared, &mut budget),
        Err(StorageError::InvalidAccess(_))
    ));
}

#[test]
fn live_arena_unpublished_parent_releases_only_discarded_backing() {
    let meter = ConstValueStore::default().execution_meter();
    let mut budget = ExecutionBudget::new(meter.clone());
    let mut storage = LiveStorage::default();
    let scalar = element();
    let child = storage
        .allocate(scalar.shape, std::iter::empty(), &mut budget)
        .expect("child");
    let child_id = child.allocation.expect("child identity");
    let slots = budget.retained_values;
    let steps = meter.borrow().limits.max_attempt_steps;
    meter.borrow_mut().limits.max_attempt_steps = budget.attempt.steps.get() + 1;
    assert!(matches!(
        storage.allocate(scalar.shape, [child; 2].into_iter(), &mut budget),
        Err(ConstantFoldError::Budget(_))
    ));
    assert_eq!(storage.allocations.len(), 1);
    assert!(storage.allocation(child_id).parents.is_empty());
    assert_eq!(budget.retained_values, slots);
    assert_eq!(budget.retained_memory_bytes(), storage.backing_bytes());
    assert_eq!(
        meter.borrow().retained_memory_bytes,
        storage.backing_bytes()
    );
    meter.borrow_mut().limits.max_attempt_steps = steps;
    let parent = storage
        .allocate(scalar.shape, [child; 2].into_iter(), &mut budget)
        .expect("retry");
    assert_eq!(
        storage.allocation(child_id).parents,
        vec![parent.allocation.expect("parent identity"); 2]
    );
}

#[test]
fn live_arena_traversal_preflights_the_first_hash_backing() {
    let meter = ConstValueStore::default().execution_meter();
    let mut budget = ExecutionBudget::new(meter.clone());
    let mut storage = LiveStorage::default();
    let scalar = element();
    let [owner, child] = std::array::from_fn(|_| {
        storage
            .allocate(scalar.shape, std::iter::empty(), &mut budget)
            .expect("allocation")
    });
    let owner = owner.allocation.expect("owner");
    let retained = budget.retained_memory_bytes();
    let table = 4 * size_of::<AllocationId>() + 4 + 16;
    meter.borrow_mut().limits.max_attempt_memory_bytes = retained + table - 1;
    assert!(matches!(
        storage.can_store(owner, child, &mut budget),
        Err(ConstantFoldError::Budget(_))
    ));
    assert_eq!(budget.retained_memory_bytes(), retained);
    meter.borrow_mut().limits.max_attempt_memory_bytes += 1;
    assert!(
        storage
            .can_store(owner, child, &mut budget)
            .expect("exact peak fits")
    );
    assert_eq!(budget.retained_memory_bytes(), retained);
}

#[test]
fn live_arena_reverse_containment_growth_checks_overlap() {
    let meter = ConstValueStore::default().execution_meter();
    let mut budget = ExecutionBudget::new(meter.clone());
    let mut storage = LiveStorage::default();
    let scalar = element();
    let child = storage
        .allocate(scalar.shape, std::iter::empty(), &mut budget)
        .expect("child");
    let child_id = child.allocation.expect("child identity");
    let parent = storage
        .allocate(scalar.shape, [child; 16].into_iter(), &mut budget)
        .expect("repeated edges");
    let parent_id = parent.allocation.expect("parent identity");
    // Replacing a scalar reuses its existing edge slot. Only the child's reverse list grows.
    storage
        .push(parent_id, scalar, AccessSite::default(), &mut budget)
        .expect("scalar slot");
    let place = storage
        .project(parent, 16)
        .expect("projection")
        .expect("scalar slot");
    let before = budget.retained_memory_bytes();
    let limit = before + 32 * size_of::<AllocationId>();
    let epoch = storage.epoch;
    meter.borrow_mut().limits.max_attempt_memory_bytes = limit - 1;
    assert!(matches!(
        storage.replace(place, child, AccessSite::default(), &mut budget),
        Err(StorageError::Execution(ConstantFoldError::Budget(_)))
    ));
    assert_eq!(storage.allocation(child_id).parents.len(), 16);
    assert_eq!(storage.epoch, epoch);
    assert_eq!(
        storage
            .children(parent_id)
            .last()
            .expect("last edge")
            .allocation,
        None
    );
    assert_eq!(budget.retained_memory_bytes(), before);
    meter.borrow_mut().limits.max_attempt_memory_bytes = limit;
    assert!(matches!(
        storage.replace(place, child, AccessSite::default(), &mut budget),
        Ok(true)
    ));
    assert_eq!(storage.allocation(child_id).parents.len(), 17);
}

#[test]
fn live_arena_checks_known_slots_before_work_or_growth() {
    use super::super::budget::MAX_RETAINED_VALUES;

    let meter = ConstValueStore::default().execution_meter();
    let mut budget = ExecutionBudget::new(meter.clone());
    let mut storage = LiveStorage::default();
    let scalar = element();
    let child = storage
        .allocate(scalar.shape, std::iter::empty(), &mut budget)
        .expect("child");

    // The first refusal already lacks the row/edges. The second can link one child
    // before its sibling exhausts the remaining slots.
    for available in [0, 4] {
        let filler = MAX_RETAINED_VALUES - budget.retained_values - available;
        budget
            .retain_values(filler, None)
            .expect("fill logical slots");
        let before = (
            storage.backing_bytes(),
            budget.attempt.steps.get(),
            budget.retained_values,
        );
        assert!(matches!(
            storage.allocate(scalar.shape, [child; 2].into_iter(), &mut budget),
            Err(ConstantFoldError::Budget(_))
        ));
        assert_eq!(budget.retained_values, before.2);
        assert_eq!(meter.borrow().retained_values, before.2);
        let parents = &storage
            .allocation(child.allocation.expect("identity"))
            .parents;
        assert!(parents.is_empty());
        if available == 0 {
            assert_eq!(budget.attempt.steps.get(), before.1);
            assert_eq!(storage.backing_bytes(), before.0);
        } else {
            assert_eq!(parents.capacity(), 1);
        }
        assert_eq!(budget.retained_memory_bytes(), storage.backing_bytes());
        budget.release_values(filler);
    }
}
