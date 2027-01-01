//! Value-fact collection tests for one statement or terminator.
//!
//! WHAT: checks that evidence from one use combines and that the next use starts empty.
//! WHY: evidence left from an earlier use would change the outcome of a later one.

use super::facts::ValueFactBuffer;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    layout::{FunctionLayout, FunctionLayoutInputs},
    roots::RootSet,
};
use crate::compiler_frontend::analysis::borrow_checker::types::{
    OptionalTransferStatus, ValueAccessClassification, ValueBorrowFact,
};
use crate::compiler_frontend::hir::ids::{HirValueId, LocalId};
use rustc_hash::FxHashMap;

#[test]
fn a_use_combines_its_own_evidence_and_leaves_none_for_the_next() {
    let layout = two_local_layout();
    let [first, second] = [HirValueId(7), HirValueId(3)];
    let root = |index| {
        let mut roots = RootSet::empty(2);
        roots.insert(index);
        roots
    };
    let fact = |classification, roots, optional_transfer| ValueBorrowFact {
        classification,
        roots,
        optional_transfer,
    };
    let mut facts = ValueFactBuffer::new(2);

    facts.record(first, ValueAccessClassification::SharedRead, &root(1));
    facts.record_optional_transfer(first, OptionalTransferStatus::Transfer, &root(0));
    facts.record(second, ValueAccessClassification::SharedRead, &root(0));
    let combined = facts.finish_use(&layout);
    assert_eq!(
        combined.get(first),
        Some(&fact(
            ValueAccessClassification::SharedRead,
            vec![LocalId(0), LocalId(1)],
            OptionalTransferStatus::Transfer,
        ))
    );
    assert_eq!(
        combined.get(second),
        Some(&fact(
            ValueAccessClassification::SharedRead,
            vec![LocalId(0)],
            OptionalTransferStatus::NotAttempted,
        ))
    );

    facts.record(first, ValueAccessClassification::SharedRead, &root(0));
    let next = facts.finish_use(&layout);
    assert_eq!(
        next.get(first),
        Some(&fact(
            ValueAccessClassification::SharedRead,
            vec![LocalId(0)],
            OptionalTransferStatus::NotAttempted,
        ))
    );
    assert_eq!(next.get(second), None);
}

fn two_local_layout() -> FunctionLayout {
    FunctionLayout::new(FunctionLayoutInputs {
        local_ids: vec![LocalId(0), LocalId(1)],
        local_index_by_id: [(LocalId(0), 0), (LocalId(1), 1)].into_iter().collect(),
        local_mutable: vec![true; 2],
        local_has_in_place_mutation_surface: vec![true; 2],
        local_first_write_order: vec![-1; 2],
        local_last_use_order: vec![-1; 2],
        statement_order_by_id: FxHashMap::default(),
        terminator_order_by_block: FxHashMap::default(),
        block_local_max_use_order: FxHashMap::default(),
        block_successors: FxHashMap::default(),
        visible_locals_by_block: FxHashMap::default(),
        may_use_from_block: FxHashMap::default(),
        must_use_from_block: FxHashMap::default(),
        may_assign_from_block: FxHashMap::default(),
    })
}
