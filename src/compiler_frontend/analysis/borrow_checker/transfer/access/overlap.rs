//! Canonical overlap geometry for places, allocations and reservations.

use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    AllocId, CellId, FieldKey, WrapperAge,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::{
    AddressSet, PlaceResolution, ResolvedPlace,
};
use crate::compiler_frontend::analysis::borrow_checker::state::{BorrowState, Coverage, SmallSet};
use crate::compiler_frontend::analysis::borrow_checker::types::AccessKind;
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum Overlap {
    No,
    Yes,
    Unknown,
}

pub(in super::super) fn cell_relation(
    state: &BorrowState,
    a: &[CellId],
    a_coverage: Coverage,
    b: &[CellId],
    b_coverage: Coverage,
) -> Overlap {
    if a.iter().any(|&x| {
        b.iter().any(|&y| {
            x == y
                || matches!((x, y), (CellId::Projected(x, k), CellId::Projected(y, l))
            if k == l && state.alloc_paths_may_share(&[x], &[], &[y], &[]))
        })
    }) {
        Overlap::Yes
    } else if a.is_empty() && a_coverage == Coverage::Complete
        || b.is_empty() && b_coverage == Coverage::Complete
    {
        Overlap::No
    } else if a_coverage == Coverage::Partial || b_coverage == Coverage::Partial {
        Overlap::Unknown
    } else {
        Overlap::No
    }
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn writable(
    footprint: &AccessFootprint,
) -> bool {
    footprint.usage.kind() == AccessKind::Mutable
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn deep(
    footprint: &AccessFootprint,
) -> bool {
    matches!(
        footprint.usage,
        PlaceUse::Read | PlaceUse::Mutate { deep: true } | PlaceUse::Transfer
    )
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn touches_entries(
    key: FieldKey,
) -> bool {
    matches!(key, FieldKey::Elem | FieldKey::MapKey)
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn projected_edit_overlaps(
    state: &BorrowState,
    edit: &AccessFootprint,
    observer: GraphFootprint<'_>,
) -> Overlap {
    if !writable(edit) || !edit.usage.touches_cell() {
        return Overlap::No;
    }
    let entries = matches!(
        observer.usage,
        PlaceUse::ReadEntries | PlaceUse::WriteEntries
    );
    let descendants = observer.deep();
    if !entries && !descendants {
        return Overlap::No;
    }
    let writable_only = observer.edits() && edit.usage != PlaceUse::Transfer;
    let mut projected = false;
    for &cell in edit.address.cells() {
        let CellId::Projected(holder, key) = cell else {
            continue;
        };
        if entries && !touches_entries(key) {
            continue;
        }
        projected = true;
        if state.alloc_may_reach_typed(observer.ids, holder, descendants, writable_only)
            || observer.usage == PlaceUse::Transfer
                && state.shares_whole((observer.ids, descendants), (&[holder], false))
        {
            return Overlap::Yes;
        }
    }
    if projected && observer.coverage == Coverage::Partial
        || edit.address.may_coverage() == Coverage::Partial
            && (!observer.ids.is_empty() || observer.coverage == Coverage::Partial)
    {
        return Overlap::Unknown;
    }
    Overlap::No
}

#[derive(Clone, Copy)]
pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) struct GraphFootprint<'a> {
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) ids: &'a [AllocId],
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) views: &'a [AllocId],
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) coverage: Coverage,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) usage: PlaceUse,
}

impl<'a> GraphFootprint<'a> {
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn of(
        access: &'a AccessFootprint,
    ) -> Option<Self> {
        let content = access.content.as_ref()?;
        Some(Self {
            ids: &content.ids,
            views: &content.views,
            coverage: content.coverage,
            usage: access.usage,
        })
    }

    pub(super) fn share_ids(self) -> &'a [AllocId] {
        if self.views.is_empty() {
            self.ids
        } else {
            self.views
        }
    }

    pub(super) fn deep(self) -> bool {
        matches!(
            self.usage,
            PlaceUse::Read | PlaceUse::Mutate { deep: true } | PlaceUse::Transfer
        )
    }

    /// An edit can't change what lies past a read-only edge, so it doesn't follow one.
    fn edits(self) -> bool {
        self.usage.kind() == AccessKind::Mutable && self.usage != PlaceUse::Transfer
    }

    /// An operation on entries can also return one, so its contents matter to a transfer.
    pub(super) fn observes_contents(self, transfer: bool) -> bool {
        self.deep()
            || transfer && matches!(self.usage, PlaceUse::ReadEntries | PlaceUse::WriteEntries)
    }

    fn reaches(
        self,
        state: &BorrowState,
        targets: &[AllocId],
        deep: bool,
        writable_only: bool,
    ) -> bool {
        deep && self.ids.iter().any(|&id| {
            targets.iter().any(|&target| {
                id != target && state.alloc_may_reach_typed(&[id], target, true, writable_only)
            })
        })
    }
}

pub(super) fn graph_relation(
    state: &BorrowState,
    a: &AccessFootprint,
    b: &AccessFootprint,
) -> Overlap {
    match (GraphFootprint::of(a), GraphFootprint::of(b)) {
        (Some(a), Some(b)) => graph_overlap(state, a, b),
        _ => Overlap::No,
    }
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn graph_overlap(
    state: &BorrowState,
    a: GraphFootprint<'_>,
    b: GraphFootprint<'_>,
) -> Overlap {
    // A transfer conflicts with every observer that can read the value or anything it holds. It
    // also needs proof that the two share nothing, so parts of one value conflict.
    let transfer = a.usage == PlaceUse::Transfer || b.usage == PlaceUse::Transfer;
    let (a_edits, b_edits) = (!transfer && a.edits(), !transfer && b.edits());
    let (a_deep, b_deep) = (a.observes_contents(transfer), b.observes_contents(transfer));
    if state.alloc_paths_may_share(a.ids, a.views, b.ids, b.views)
        || a.reaches(state, b.ids, a_deep, a_edits)
        || b.reaches(state, a.ids, b_deep, b_edits)
        || transfer && state.shares_whole((a.ids, a_deep), (b.ids, b_deep))
    {
        return Overlap::Yes;
    }
    // Either side can name a shared child explicitly while the other reaches it lazily.
    if a_deep
        && b_deep
        && state.has_alloc_edges()
        && (state.alloc_shared_descendant(a.ids, a_edits, b.ids, b_edits)
            || state.alloc_shared_descendant(b.ids, b_edits, a.ids, a_edits))
    {
        return Overlap::Yes;
    }
    if a.coverage == Coverage::Partial && (!b.ids.is_empty() || b.coverage == Coverage::Partial)
        || b.coverage == Coverage::Partial && !a.ids.is_empty()
    {
        return Overlap::Unknown;
    }
    Overlap::No
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn overlap(
    state: &BorrowState,
    a: &AccessFootprint,
    b: &AccessFootprint,
) -> Overlap {
    overlap_with_detachment(state, a, b, false)
}

pub(super) fn reservation_overlap(
    state: &BorrowState,
    current: &AccessFootprint,
    prior: &AccessFootprint,
    same_call: bool,
) -> bool {
    overlap(state, current, prior) != Overlap::No
        || same_call
            && writable(current)
            && writable(prior)
            && current.address.cells().iter().any(|&left| {
                prior.address.cells().iter().any(|&right| {
                    matches!((left, right),
                        (CellId::Projected(left, a), CellId::Projected(right, b))
                            if a == b && state.lazy_sibling_holders_may_share(left, right))
                })
            })
}

pub(super) fn overlap_with_detachment(
    state: &BorrowState,
    a: &AccessFootprint,
    b: &AccessFootprint,
    detached: bool,
) -> Overlap {
    increment_frontend_counter(FrontendCounter::BorrowOverlapCalls);
    if !writable(a) && !writable(b) {
        return Overlap::No;
    }
    if let (Some(a), Some(b)) = (a.implicit_slot(), b.implicit_slot()) {
        return if a == b { Overlap::Yes } else { Overlap::No };
    }
    let mut result = Overlap::No;
    let mut consider = |relation| {
        if relation == Overlap::Unknown {
            result = Overlap::Unknown;
        }
        relation == Overlap::Yes
    };
    // A projected cell cannot designate a local slot, even if its allocation is unknown.
    let disjoint_cell_domains = a.address.projected_only() && b.address.slot_only()
        || b.address.projected_only() && a.address.slot_only();
    if !disjoint_cell_domains
        && ((writable(a) && a.usage.touches_cell()) || (writable(b) && b.usage.touches_cell()))
        && consider(cell_relation(
            state,
            a.address.cells(),
            a.address.may_coverage(),
            b.address.cells(),
            b.address.may_coverage(),
        ))
    {
        return Overlap::Yes;
    }
    for (writer, reader) in [(a, b), (b, a)] {
        if writable(writer)
            && writer.usage.touches_cell()
            && consider(cell_relation(
                state,
                writer.address.cells(),
                writer.address.may_coverage(),
                reader.traversal.as_slice(),
                reader.traversal_coverage,
            ))
        {
            return Overlap::Yes;
        }
        if let Some(graph) = GraphFootprint::of(reader)
            && consider(projected_edit_overlaps(state, writer, graph))
        {
            return Overlap::Yes;
        }
    }
    if !detached && consider(graph_relation(state, a, b)) {
        return Overlap::Yes;
    }
    result
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn footprint(
    resolved: &PlaceResolution,
    usage: PlaceUse,
) -> AccessFootprint {
    AccessFootprint {
        address: resolved.address.clone(),
        traversal: resolved.traversal.clone(),
        traversal_coverage: resolved.traversal_coverage,
        content: resolved.content.clone(),
        usage,
    }
}

pub(super) fn into_footprint(resolved: PlaceResolution, usage: PlaceUse) -> AccessFootprint {
    AccessFootprint {
        address: resolved.address,
        traversal: resolved.traversal,
        traversal_coverage: resolved.traversal_coverage,
        content: resolved.content,
        usage,
    }
}

/// The terminal operation. A projection's prefixes are always observed, not replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum PlaceUse {
    Read,
    /// Read a value with no observable retained descendants, such as a map key.
    ReadValue,
    /// The enclosing variant is read, not the value carried in its payload.
    ReadDiscriminant,
    Acquire,
    Replace,
    Mutate {
        deep: bool,
    },
    ReadEntries,
    WriteEntries,
    /// Take over the value and everything it holds. Only an optional transfer probe uses this.
    Transfer,
}

impl PlaceUse {
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn kind(
        self,
    ) -> AccessKind {
        match self {
            Self::Read | Self::ReadValue | Self::ReadDiscriminant | Self::ReadEntries => {
                AccessKind::Shared
            }
            _ => AccessKind::Mutable,
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn touches_cell(
        self,
    ) -> bool {
        !matches!(self, Self::ReadEntries | Self::WriteEntries)
    }
}

/// Cell identities and graph alternatives stay separate, including when one is empty.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct AccessFootprint {
    pub address: AddressSet,
    pub traversal: SmallSet<CellId>,
    pub traversal_coverage: Coverage,
    pub content: Option<ResolvedPlace>,
    pub usage: PlaceUse,
}

impl AccessFootprint {
    pub(in crate::compiler_frontend::analysis::borrow_checker) fn cells(
        address: AddressSet,
        usage: PlaceUse,
    ) -> Self {
        Self {
            address,
            traversal: SmallSet::Empty,
            traversal_coverage: Coverage::Complete,
            content: None,
            usage,
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn implicit_slot(
        &self,
    ) -> Option<usize> {
        if self.usage.touches_cell()
            && self.content.is_none()
            && self.traversal.as_slice().is_empty()
            && let Some(CellId::Slot(slot)) = self.address.definite()
            && slot.age == WrapperAge::Current
        {
            return Some(slot.local);
        }
        None
    }
}
