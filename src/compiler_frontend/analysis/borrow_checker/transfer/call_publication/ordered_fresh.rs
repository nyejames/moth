//! Per-alternative publication of closed ordered constructors.

use super::{
    AddressSet, BorrowState, CapturedValue, CellId, Coverage, FieldKey, InlineVec,
    NamedCellFootprint, OrderKey, PublicationCarriers, Replacement, SmallSet, TypedStore, ValueAlt,
    ValueKind,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::retirement::AllocationRetirement;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::public_call_summary::{
    CallParameterPath,
    typed::{self, lane::OrderedDescriptor},
};
use rustc_hash::FxHashMap;
use std::sync::Arc;

/// The step position represents an occurrence within this tuple only. No
/// position is interned or used as a receiving allocation coordinate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct OrderedFresh {
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) steps:
        Vec<OrderedFreshStep>,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) descriptor:
        Arc<OrderedDescriptor>,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) stream: usize,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) storage:
        OrderedFreshStorage,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) replace: Replacement,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) struct OrderedFreshStorage {
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) order: OrderKey,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) error: bool,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) recent: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) struct OrderedFreshStep {
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) port: typed::PortId,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) address: AddressSet,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fields:
        Option<InlineVec<FieldKey>>,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) named:
        Option<NamedCellFootprint>,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) observation:
        Option<(CellId, FieldKey)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ResidualDestination {
    Port(typed::PortId),
    Load(CellId, FieldKey),
}

impl OrderedFreshStep {
    fn residual_destination(&self, must: bool) -> ResidualDestination {
        // Only an admitted, unweakened stream certifies that the prefixes
        // stay stable. An entirely missing writable route proves nothing.
        match self.observation {
            Some((cell, selector)) if must && !self.address.cells().is_empty() => {
                ResidualDestination::Load(cell, selector)
            }
            _ => ResidualDestination::Port(self.port),
        }
    }
}

#[cfg(test)]
type OrderedFreshTrace = Vec<(typed::PortId, Option<super::AllocId>)>;

#[cfg(test)]
thread_local! {
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) static ORDERED_FRESH_TRACE: std::cell::RefCell<Option<OrderedFreshTrace>> =
        const { std::cell::RefCell::new(None) };
}

impl OrderedFresh {
    fn destination(&self, port: typed::PortId) -> typed::ExportPort {
        let ports = &self.descriptor.ports;
        let typed::EntryPort::Edge(holder, field) = ports[port.0 as usize] else {
            unreachable!("captured ordered destination is a named edge");
        };
        let typed::EntryPort::Value { parameter, path } = &ports[holder.0 as usize] else {
            unreachable!("captured ordered holder has a named parameter path");
        };
        typed::ExportPort::Cell(CallParameterPath {
            index: *parameter,
            path: path.iter().copied().chain([field]).collect(),
        })
    }

    pub(super) fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement) {
        #[cfg(feature = "benchmark_counters")]
        add_frontend_counter(
            FrontendCounter::BorrowOrderedReceiverRekeys,
            self.steps.len(),
        );
        for step in &mut self.steps {
            step.address.remap_allocations(state, retirement);
            if let Some((cell, selector)) = step.observation {
                let cell = cell.remap(
                    |wrapper| retirement.remap_wrapper(wrapper),
                    |mut id| {
                        retirement.remap_id(state, &mut id);
                        id
                    },
                );
                step.observation = state.cell_is_exact(cell).then_some((cell, selector));
            }
        }
    }

    pub(super) fn apply(&self, state: &mut BorrowState, possible: bool) -> PublicationCarriers {
        let must = !possible && self.replace == Replacement::Must;
        let exact_cell = |state: &BorrowState, step: &OrderedFreshStep| {
            if must {
                state.ordered_exact_cell(&step.address)
            } else {
                None
            }
        };
        // Quotient after refinement and any receiving-slot retirement. The
        // first canonical route names the physical cell, not the last writer.
        let mut destinations = FxHashMap::<CellId, (typed::PortId, usize)>::default();
        let mut residual = FxHashMap::default();
        for (position, step) in self.steps.iter().enumerate() {
            if let Some(cell) = exact_cell(state, step) {
                let (port, last) = destinations.entry(cell).or_insert((step.port, position));
                *port = (*port).min(step.port);
                *last = position;
            } else {
                let key = step.residual_destination(must);
                let (last, earlier) = residual.entry(key).or_insert((position, SmallSet::Empty));
                if matches!(key, ResidualDestination::Load(..)) && position != *last {
                    for &cell in self.steps[*last].address.cells() {
                        if !step.address.cells().contains(&cell) {
                            earlier.insert(cell);
                        }
                    }
                }
                *last = position;
            }
        }

        let scalar = CapturedValue {
            alternatives: vec![ValueAlt::plain(ValueKind::Scalar)],
            ..Default::default()
        };
        let no_address = || AddressSet::from_cells([], Coverage::Complete);
        let store = |value| {
            if must {
                TypedStore::replace_cells(no_address(), value)
            } else {
                TypedStore::write_cells(no_address(), value)
            }
        };
        let mut scalar_store = None;
        let shadowed_store = store(CapturedValue::default());
        let mut net = PublicationCarriers::default();
        let mut step_receipt = PublicationCarriers::default();
        #[cfg(feature = "benchmark_counters")]
        let (mut survivors, mut dead) = (0, 0);
        let recipes = self.descriptor.streams[self.stream]
            .operations()
            .map(|(_, recipe)| recipe);
        for (position, (step, recipe)) in self.steps.iter().zip(recipes).enumerate() {
            debug_assert_eq!(recipe.is_some(), step.fields.is_some());
            let mut earlier_candidates: &[CellId] = &[];
            let fresh = recipe
                .zip(step.fields.as_ref())
                .and_then(|(recipe, fields)| {
                    let canonical = if let Some(cell) = exact_cell(state, step) {
                        let (canonical, last) = destinations[&cell];
                        if last == position {
                            Some(canonical)
                        } else if !state.ordered_has_overlapping_cells(&step.address) {
                            return None;
                        } else {
                            None
                        }
                    } else {
                        let (last, earlier) = &residual[&step.residual_destination(must)];
                        if *last != position || step.address.cells().is_empty() {
                            return None;
                        }
                        earlier_candidates = earlier.as_slice();
                        None
                    };
                    let destination = if let Some(canonical) = canonical {
                        typed::ObjectRef::Exact(self.destination(canonical))
                    } else {
                        // Keep one nonsingular object for all candidate routes of
                        // this occurrence, without interning by equal payloads.
                        typed::ObjectRef::RoutedFamily(
                            self.destination(step.port),
                            recipe.allocation.clone(),
                        )
                    };
                    let id = state.call_storage_id(
                        self.storage.order,
                        self.storage.error,
                        state.call_export_coordinate(&destination),
                        canonical.is_none(),
                        canonical.is_some() && self.storage.recent,
                    );
                    for &key in fields.iter() {
                        // A closed constructor's fields have no entry carriers.
                        state.record_constructed_value(id, key, &scalar, canonical.is_some());
                    }
                    Some(id)
                });
            if let Some(id) = fresh {
                #[cfg(feature = "benchmark_counters")]
                {
                    survivors += 1;
                }
                let value = CapturedValue::fresh(id);
                if earlier_candidates
                    .iter()
                    .any(|cell| !step.address.cells().contains(cell))
                {
                    // The winner is shared even when the two captures know
                    // different subsets of this one load's possible address.
                    let addresses = AddressSet::from_cells(
                        step.address
                            .cells()
                            .iter()
                            .chain(earlier_candidates)
                            .copied(),
                        Coverage::Partial,
                    );
                    state.publish_projected_store_at(&store(value), &addresses, &mut step_receipt);
                } else {
                    state.publish_projected_store_at(
                        &store(value),
                        &step.address,
                        &mut step_receipt,
                    );
                }
            } else if step.fields.is_none() {
                let store = scalar_store.get_or_insert_with(|| store(scalar.clone()));
                state.publish_projected_store_at(store, &step.address, &mut step_receipt);
            } else {
                #[cfg(feature = "benchmark_counters")]
                {
                    dead += 1;
                }
                // The store still runs in authored order. Closed independent
                // fields on an unobservable dead object need no graph rows.
                state.publish_shadowed_projected_store_at(
                    &shadowed_store,
                    &step.address,
                    &mut step_receipt,
                );
            }
            #[cfg(test)]
            ORDERED_FRESH_TRACE.with(|trace| {
                if let Some(trace) = &mut *trace.borrow_mut() {
                    trace.push((step.port, fresh));
                }
            });
            // Neither kind of admitted RHS imports any entry carrier. Weak
            // writes preserve preimages, and a cell's first strong kill
            // consumes precisely its entry carriers. Ageing precedes capture.
            debug_assert!(
                step_receipt.introduced.is_empty()
                    && step_receipt.introduced_routes.is_empty()
                    && step_receipt.definite_old_routes.is_empty()
            );
            net.definite_old.append(&mut step_receipt.definite_old);
        }
        net.definite_old.sort_unstable_by_key(|row| row.0);
        #[cfg(feature = "benchmark_counters")]
        {
            add_frontend_counter(
                FrontendCounter::BorrowOrderedReceiverSteps,
                self.steps.len(),
            );
            // Executed constructors include pure occurrences whose graph
            // is shadowed; only survivors materialise allocation nodes.
            add_frontend_counter(
                FrontendCounter::BorrowOrderedReceiverConstructors,
                survivors + dead,
            );
            add_frontend_counter(
                FrontendCounter::BorrowOrderedReceiverSurvivingObjects,
                survivors,
            );
            add_frontend_counter(FrontendCounter::BorrowOrderedReceiverDeadObjects, dead);
            add_frontend_counter(
                FrontendCounter::BorrowOrderedReceiverReceipts,
                net.definite_old.len(),
            );
        }
        net
    }
}
