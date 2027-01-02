//! Interned allocation, wrapper and cell identities.

#[cfg(test)]
#[path = "tests/identity.rs"]
mod tests;

use super::super::layout::{OrderKey, cyclic_blocks};
use super::super::{BorrowState, SmallSet};
use super::routed_families::CallRoutes;
use crate::compiler_frontend::analysis::borrow_checker::state::ReceiverDependency;
use crate::compiler_frontend::hir::ids::BlockId;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::rc::Rc;

/// An occurrence of a local binding, whether it owns a slot or links to another place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in super::super::super) struct WrapperId {
    /// A dense local for named wrappers, or a key in the call's retained vocabulary.
    pub local: usize,
    pub age: WrapperAge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in super::super::super) enum WrapperAge {
    Current,
    Prior,
    CallExact,
    CallFamily,
}

impl WrapperId {
    pub(in super::super::super) fn current(local: usize) -> Self {
        Self {
            local,
            age: WrapperAge::Current,
        }
    }

    pub(in super::super::super) fn is_singleton(self) -> bool {
        matches!(self.age, WrapperAge::Current | WrapperAge::CallExact)
    }

    pub(in super::super::super) fn is_call_owned(self) -> bool {
        matches!(self.age, WrapperAge::CallExact | WrapperAge::CallFamily)
    }

    pub(in super::super::super) fn retired(self, retires: impl FnOnce(usize) -> bool) -> Self {
        if self.age == WrapperAge::Current && retires(self.local) {
            Self {
                age: WrapperAge::Prior,
                ..self
            }
        } else {
            self
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in super::super::super) enum CellId {
    Slot(WrapperId),
    Projected(AllocId, FieldKey),
}

impl CellId {
    pub(in super::super::super) fn remap(
        self,
        wrapper: impl FnOnce(WrapperId) -> WrapperId,
        allocation: impl FnOnce(AllocId) -> AllocId,
    ) -> Self {
        match self {
            Self::Slot(slot) => Self::Slot(wrapper(slot)),
            Self::Projected(holder, key) => Self::Projected(allocation(holder), key),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in super::super::super) struct AllocId(pub(super) u32);

impl AllocId {
    pub(in super::super::super) const MIN: Self = Self(0);
    pub(in super::super::super) const MAX: Self = Self(u32::MAX);

    /// Marker held by a (holder, field) group that is known to hold nothing.
    pub(in super::super) const EMPTY: AllocId = AllocId(u32::MAX);
}

/// One step from a holder to a value it stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in super::super::super) enum FieldKey {
    Field(u32),
    /// Ordinal for a reachable concrete type without a caller-local HIR layout.
    UnmaterializedField(u32),
    Payload {
        variant: u32,
        field: u32,
    },
    /// All collection elements or all map values.
    Elem,
    MapKey,
}

impl FieldKey {
    pub(super) fn is_family(self) -> bool {
        matches!(self, Self::Elem | Self::MapKey)
    }

    pub(super) fn is_named_cell(self) -> bool {
        matches!(self, Self::Field(_) | Self::Payload { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum AllocBase {
    /// The allocation a binding currently owns or observes through its roots.
    Root(u32),
    /// A value built by one construction expression.
    Site(u32),
    /// A proven fresh allocation in a specific call result construction.
    Call(OrderKey, bool, u32),
    CallRecent(OrderKey, bool, u32),
    CallPrior(OrderKey, bool, u32),
    /// An invocation-owned wrapper key, in a separate namespace from allocations.
    CallWrapper(OrderKey, bool, u32),
    CallWrapperRecent(OrderKey, bool, u32),
    CallWrapperPrior(OrderKey, bool, u32),
    /// Any unproven allocation of the given semantic type returned by one call.
    OpaqueCall(OrderKey, bool, u32, u32),
    /// Unscoped allocation family and backing identity for its scoped routes.
    TypedCallFamily(OrderKey, bool, u32),
    /// The backing family and this route's own root. Edges use the route, not the backing.
    RoutedCall(AllocId, AllocId),
    /// A correlated value occurrence. It is not an allocation in the reachability graph.
    CallView(OrderKey, bool, u32),
    /// A view of an exact result in one jointly selected returning alternative.
    CallRowView(OrderKey, bool, u32, u32),
    CallPriorRowView(OrderKey, bool, u32, u32),
    /// A symbolic scalar input used only while extracting a function's effects.
    EntryScalar(u32),
    /// A shared allocation in one guarded predecessor presentation.
    EntryAllocation(u32),
    /// One way to reach a predecessor allocation shared by equal entry paths.
    EntryView(u32),
    /// A binding's previous allocation, renamed when the binding was rebound at an order key.
    Old(u32, OrderKey),
    /// A binding's allocation after the binding left lexical scope.
    Departed(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum AllocKey {
    Base(AllocBase),
    Child(AllocId, FieldKey),
    /// A node of one copy evaluation. Only acyclic sites retain source identities.
    Copied(AllocId, AllocId),
    CopiedOccurrence(AllocId, AllocId),
    CopyPair(AllocId, AllocId, AllocId),
}

#[derive(Debug, Clone)]
pub(super) struct AllocInfo {
    key: AllocKey,
    base: AllocBase,
    /// The value this id is a part of, or the id itself.
    whole: AllocId,
    /// Whether this id names at most one allocation at a time, so a write to one of its fields
    /// may replace that field's contents.
    singular: bool,
}

/// Per-function interner shared by every state of one analysis.
#[cfg_attr(test, derive(Clone))]
#[derive(Debug, Default)]
pub(super) struct AllocTable {
    pub(super) infos: Vec<AllocInfo>,
    pub(super) index: FxHashMap<AllocKey, AllocId>,
    // Fixed at entry and shared across flow states. Most functions need only a few markers.
    entry_roots: SmallSet<usize>,
    pub(super) has_entry_views: bool,
    /// Whether some closure here may hand one of its captures back.
    lends_captures: bool,
    cyclic_blocks: Option<RecurringBlocks>,
    call_exports: BTreeMap<crate::compiler_frontend::public_call_summary::typed::ObjectRef, u32>,
    call_view_rows: BTreeMap<crate::compiler_frontend::public_call_summary::typed::Post, u32>,
    pub(super) call_routes: BTreeMap<AllocId, CallRoutes>,
    pub(super) recent_call_bases: FxHashMap<OrderKey, Vec<AllocBase>>,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
enum RecurringBlocks {
    Local(FxHashSet<BlockId>),
    Shared(Rc<FxHashSet<BlockId>>),
}

impl AllocTable {
    pub(super) fn intern(&mut self, key: AllocKey, base: AllocBase, singular: bool) -> AllocId {
        if let Some(id) = self.index.get(&key) {
            return *id;
        }
        let id = AllocId(self.infos.len() as u32);
        let whole = match key {
            AllocKey::Child(parent, _) | AllocKey::CopyPair(_, parent, _) => self.whole(parent),
            // A copy is named from its site, and its parts from the copy.
            AllocKey::Copied(graph, _)
                if !matches!(self.infos[graph.0 as usize].key, AllocKey::Base(_)) =>
            {
                self.whole(graph)
            }
            AllocKey::Base(_) | AllocKey::Copied(..) | AllocKey::CopiedOccurrence(..) => id,
        };
        self.infos.push(AllocInfo {
            key,
            base,
            whole,
            singular,
        });
        self.index.insert(key, id);
        id
    }

    pub(super) fn base_id(&mut self, base: AllocBase, singular: bool) -> AllocId {
        self.intern(AllocKey::Base(base), base, singular)
    }

    pub(super) fn recent_call_id(
        &mut self,
        order: OrderKey,
        base: AllocBase,
        singular: bool,
    ) -> AllocId {
        if let Some(&id) = self.index.get(&AllocKey::Base(base)) {
            return id;
        }
        self.recent_call_bases.entry(order).or_default().push(base);
        self.base_id(base, singular)
    }

    fn call_storage_id(
        &mut self,
        order: OrderKey,
        error: bool,
        node: u32,
        summarized: bool,
        recent: bool,
    ) -> AllocId {
        if recent {
            debug_assert!(!summarized);
            self.recent_call_id(order, AllocBase::CallRecent(order, error, node), true)
        } else {
            self.base_id(AllocBase::Call(order, error, node), !summarized)
        }
    }

    pub(super) fn root(&mut self, local: usize) -> AllocId {
        self.base_id(AllocBase::Root(local as u32), true)
    }

    pub(super) fn is_exact_family_holder(&self, holder: AllocId) -> bool {
        // Singularity says this path names at most one allocation at a time, not that
        // another symbolic path can't refill the same family. Require a direct local base.
        let info = &self.infos[holder.0 as usize];
        info.singular
            && match info.key {
                AllocKey::Base(AllocBase::Site(_)) => true,
                AllocKey::Base(AllocBase::Root(local)) => {
                    !self.entry_roots.contains(local as usize)
                }
                _ => false,
            }
    }

    /// The lazy child of `parent` under `key`.
    pub(super) fn child(&mut self, parent: AllocId, key: FieldKey) -> AllocId {
        let info = &self.infos[parent.0 as usize];
        let base = info.base;
        // Every element of one collection shares a key, so an element id is a summary.
        let singular = info.singular && !key.is_family();
        self.intern(AllocKey::Child(parent, key), base, singular)
    }

    fn block_may_repeat(
        &mut self,
        block: BlockId,
        successors: &FxHashMap<BlockId, Vec<BlockId>>,
    ) -> bool {
        match self
            .cyclic_blocks
            .get_or_insert_with(|| RecurringBlocks::Local(cyclic_blocks(successors)))
        {
            RecurringBlocks::Local(blocks) => blocks.contains(&block),
            RecurringBlocks::Shared(blocks) => blocks.contains(&block),
        }
    }

    pub(super) fn copied_node(
        &mut self,
        graph: AllocId,
        source: AllocId,
        singular: bool,
    ) -> AllocId {
        self.intern(AllocKey::Copied(graph, source), self.base(graph), singular)
    }

    pub(super) fn parent(&self, id: AllocId) -> Option<(AllocId, FieldKey)> {
        match self.infos[id.0 as usize].key {
            AllocKey::Child(parent, key) => Some((parent, key)),
            AllocKey::Base(_)
            | AllocKey::Copied(..)
            | AllocKey::CopiedOccurrence(..)
            | AllocKey::CopyPair(..) => None,
        }
    }

    pub(super) fn base(&self, id: AllocId) -> AllocBase {
        self.infos[id.0 as usize].base
    }

    /// Whether `id` came from a call that proved nothing about what else holds it.
    pub(super) fn is_unproven_result(&self, id: AllocId) -> bool {
        matches!(
            self.base(id),
            AllocBase::OpaqueCall(..) | AllocBase::TypedCallFamily(..) | AllocBase::RoutedCall(..)
        )
    }

    pub(super) fn whole(&self, id: AllocId) -> AllocId {
        self.infos[id.0 as usize].whole
    }

    pub(super) fn singular(&self, id: AllocId) -> bool {
        self.infos[id.0 as usize].singular
    }

    /// `id` with its base replaced by `to`, keeping the field path.
    pub(super) fn rebase(&mut self, id: AllocId, to: AllocBase, to_singular: bool) -> AllocId {
        if let Some((parent, key)) = self.parent(id) {
            let parent = self.rebase(parent, to, to_singular);
            self.child(parent, key)
        } else {
            self.base_id(to, to_singular)
        }
    }
}

impl BorrowState {
    pub(in super::super::super) fn use_indexed_recurring_blocks(
        &self,
        blocks: Rc<FxHashSet<BlockId>>,
    ) {
        self.layer.table.borrow_mut().cyclic_blocks = Some(RecurringBlocks::Shared(blocks));
    }

    /// Whether `block` lies on a CFG cycle, from the layout's successor lists.
    ///
    /// WHY: one construction in an acyclic block builds at most one allocation per call, so its
    ///      site id may take strong updates. A site in a loop names one allocation per iteration.
    pub(in super::super::super) fn site_id(
        &self,
        site: u32,
        block: BlockId,
        successors: &FxHashMap<BlockId, Vec<BlockId>>,
    ) -> AllocId {
        self.stable_site_id(AllocBase::Site(site), block, successors)
    }

    pub(in super::super::super) fn call_export_coordinate(
        &self,
        object: &crate::compiler_frontend::public_call_summary::typed::ObjectRef,
    ) -> u32 {
        let mut table = self.layer.table.borrow_mut();
        if let Some(&coordinate) = table.call_exports.get(object) {
            return coordinate;
        }
        let next =
            u32::try_from(table.call_exports.len()).expect("call export coordinate capacity");
        table.call_exports.insert(object.clone(), next);
        next
    }

    pub(in super::super::super) fn call_site_id(
        &self,
        order: OrderKey,
        error: bool,
        node: u32,
        summarized: bool,
        block: BlockId,
        successors: &FxHashMap<BlockId, Vec<BlockId>>,
    ) -> AllocId {
        let mut table = self.layer.table.borrow_mut();
        let recent = !summarized && table.block_may_repeat(block, successors);
        table.call_storage_id(order, error, node, summarized, recent)
    }

    pub(in super::super::super) fn call_storage_id(
        &self,
        order: OrderKey,
        error: bool,
        node: u32,
        summarized: bool,
        recent: bool,
    ) -> AllocId {
        self.layer
            .table
            .borrow_mut()
            .call_storage_id(order, error, node, summarized, recent)
    }

    pub(in super::super::super) fn call_wrapper_id(
        &self,
        order: OrderKey,
        error: bool,
        node: u32,
        summarized: bool,
        block: BlockId,
        successors: &FxHashMap<BlockId, Vec<BlockId>>,
    ) -> WrapperId {
        let mut table = self.layer.table.borrow_mut();
        let id = if summarized {
            table.base_id(AllocBase::CallWrapper(order, error, node), false)
        } else if table.block_may_repeat(block, successors) {
            table.recent_call_id(
                order,
                AllocBase::CallWrapperRecent(order, error, node),
                true,
            )
        } else {
            table.base_id(AllocBase::CallWrapper(order, error, node), true)
        };
        WrapperId {
            local: id.0 as usize,
            age: if summarized {
                WrapperAge::CallFamily
            } else {
                WrapperAge::CallExact
            },
        }
    }

    pub(in super::super::super) fn entry_allocation_id(&self, source: u32) -> AllocId {
        self.layer
            .table
            .borrow_mut()
            .base_id(AllocBase::EntryAllocation(source), true)
    }

    pub(in super::super::super) fn entry_view_id(&self, source: u32) -> AllocId {
        let mut table = self.layer.table.borrow_mut();
        table.has_entry_views = true;
        table.base_id(AllocBase::EntryView(source), false)
    }

    pub(in super::super) fn mark_entry_root(&mut self, local: usize) {
        self.layer.table.borrow_mut().entry_roots.insert(local);
    }

    /// Whether an allocation belongs to this call rather than to its caller.
    pub(super) fn is_call_owned(&self, id: AllocId) -> bool {
        if id == AllocId::EMPTY {
            return false;
        }
        let table = self.layer.table.borrow();
        match table.base(id) {
            AllocBase::Root(local) | AllocBase::Old(local, _) | AllocBase::Departed(local) => {
                !table.entry_roots.contains(local as usize)
            }
            AllocBase::EntryScalar(_) | AllocBase::EntryAllocation(_) | AllocBase::EntryView(_) => {
                false
            }
            _ => true,
        }
    }

    pub(in super::super::super) fn note_lent_captures(&self) {
        self.layer.table.borrow_mut().lends_captures = true;
    }

    pub(in super::super::super) fn may_lend_captures(&self) -> bool {
        self.layer.table.borrow().lends_captures
    }

    /// The first allocation of this call that a closure may have handed back through `loans`.
    pub(in super::super::super) fn returned_capture(
        &self,
        loans: &[ReceiverDependency],
    ) -> Option<AllocId> {
        loans.iter().find_map(|loan| match loan {
            ReceiverDependency::Graph {
                entries,
                returned: true,
                ..
            } => entries
                .as_slice()
                .iter()
                .copied()
                .find(|&id| self.is_call_owned(id)),
            _ => None,
        })
    }

    /// Whether a cell outlives this call because its caller can still reach it.
    pub(super) fn is_caller_cell(&self, cell: CellId) -> bool {
        match cell {
            CellId::Projected(holder, _) => holder != AllocId::EMPTY && !self.is_call_owned(holder),
            CellId::Slot(slot) => {
                !slot.is_call_owned() && self.layer.table.borrow().entry_roots.contains(slot.local)
            }
        }
    }

    pub(super) fn entry_scalar_id(&self, source: u32) -> AllocId {
        self.layer
            .table
            .borrow_mut()
            .base_id(AllocBase::EntryScalar(source), false)
    }

    pub(in super::super::super) fn entry_scalar_source(&self, id: AllocId) -> Option<u32> {
        if id == AllocId::EMPTY {
            return None;
        }
        match self.layer.table.borrow().base(id) {
            AllocBase::EntryScalar(source) => Some(source),
            _ => None,
        }
    }

    /// Symbolic call-entry identities can outlive the local that originally named them.
    pub(in super::super::super) fn retained_entry_source(&self, id: AllocId) -> Option<u32> {
        if id == AllocId::EMPTY {
            return None;
        }
        match self.layer.table.borrow().base(id) {
            AllocBase::EntryScalar(port)
            | AllocBase::EntryAllocation(port)
            | AllocBase::EntryView(port) => Some(port),
            _ => None,
        }
    }

    pub(in super::super::super) fn call_view_id(
        &self,
        order: OrderKey,
        error: bool,
        node: u32,
    ) -> AllocId {
        self.layer
            .table
            .borrow_mut()
            .base_id(AllocBase::CallView(order, error, node), false)
    }

    pub(in super::super::super) fn call_view_row(
        &self,
        post: &crate::compiler_frontend::public_call_summary::typed::Post,
    ) -> u32 {
        let mut table = self.layer.table.borrow_mut();
        if let Some(&row) = table.call_view_rows.get(post) {
            return row;
        }
        let row = u32::try_from(table.call_view_rows.len()).expect("call alternative capacity");
        table.call_view_rows.insert(post.clone(), row);
        row
    }

    pub(in super::super::super) fn call_row_view_id(
        &self,
        order: OrderKey,
        error: bool,
        support: u32,
        row: u32,
    ) -> AllocId {
        self.layer.table.borrow_mut().recent_call_id(
            order,
            AllocBase::CallRowView(order, error, support, row),
            false,
        )
    }

    pub(in super::super::super) fn block_may_repeat(
        &self,
        block: BlockId,
        successors: &FxHashMap<BlockId, Vec<BlockId>>,
    ) -> bool {
        self.layer
            .table
            .borrow_mut()
            .block_may_repeat(block, successors)
    }

    fn stable_site_id(
        &self,
        base: AllocBase,
        block: BlockId,
        successors: &FxHashMap<BlockId, Vec<BlockId>>,
    ) -> AllocId {
        let mut table = self.layer.table.borrow_mut();
        let singular = !table.block_may_repeat(block, successors);
        table.base_id(base, singular)
    }

    pub(in super::super::super) fn alloc_singular(&self, id: AllocId) -> bool {
        self.layer.table.borrow().singular(id)
    }

    pub(in super::super::super) fn alloc_exact_at_boundary(
        &self,
        mut id: AllocId,
        acyclic: bool,
    ) -> bool {
        let table = self.layer.table.borrow();
        if table.singular(id) {
            return true;
        }
        if !acyclic || !matches!(table.base(id), AllocBase::Departed(_) | AllocBase::Old(..)) {
            return false;
        }
        // A lexical retirement can only have one occurrence in an acyclic
        // invocation. It does not make collapsed children into singletons.
        while let Some((parent, key)) = table.parent(id) {
            if key.is_family() {
                return false;
            }
            id = parent;
        }
        true
    }

    /// The local that supplied this allocation, even after its binding was retired.
    pub(in super::super::super) fn alloc_origin_local(&self, id: AllocId) -> Option<usize> {
        base_local(self.layer.table.borrow().base(id))
    }

    pub(in super::super::super) fn is_current_allocation_of(
        &self,
        id: AllocId,
        local: usize,
    ) -> bool {
        id != AllocId::EMPTY && self.layer.table.borrow().base(id) == AllocBase::Root(local as u32)
    }

    pub(in super::super::super) fn alloc_child(&self, parent: AllocId, key: FieldKey) -> AllocId {
        self.layer.table.borrow_mut().child(parent, key)
    }

    /// Treat an argument reached through a private entry holder as whole. The caller that
    /// passes a real part already keeps it. Call this before naming anything inside the argument.
    pub(in super::super) fn mark_whole_argument(&self, holder: AllocId, key: FieldKey) {
        let mut table = self.layer.table.borrow_mut();
        let argument = table.child(holder, key);
        table.infos[argument.0 as usize].whole = argument;
    }
}

pub(super) fn prior_call_base(base: AllocBase, order: OrderKey) -> Option<AllocBase> {
    match base {
        AllocBase::CallRecent(site, error, node) if site == order => {
            Some(AllocBase::CallPrior(site, error, node))
        }
        AllocBase::CallWrapperRecent(site, error, node) if site == order => {
            Some(AllocBase::CallWrapperPrior(site, error, node))
        }
        AllocBase::CallRowView(site, error, support, row) if site == order => {
            Some(AllocBase::CallPriorRowView(site, error, support, row))
        }
        _ => None,
    }
}

pub(super) fn is_call_view_base(base: AllocBase) -> bool {
    matches!(
        base,
        AllocBase::CallView(..) | AllocBase::CallRowView(..) | AllocBase::CallPriorRowView(..)
    )
}

pub(super) fn base_local(base: AllocBase) -> Option<usize> {
    match base {
        AllocBase::Root(local) | AllocBase::Old(local, _) | AllocBase::Departed(local) => {
            Some(local as usize)
        }
        AllocBase::Site(_)
        | AllocBase::Call(..)
        | AllocBase::CallRecent(..)
        | AllocBase::CallPrior(..)
        | AllocBase::CallWrapper(..)
        | AllocBase::CallWrapperRecent(..)
        | AllocBase::CallWrapperPrior(..)
        | AllocBase::OpaqueCall(..)
        | AllocBase::TypedCallFamily(..)
        | AllocBase::RoutedCall(..)
        | AllocBase::CallView(..)
        | AllocBase::CallRowView(..)
        | AllocBase::CallPriorRowView(..)
        | AllocBase::EntryScalar(_)
        | AllocBase::EntryAllocation(_)
        | AllocBase::EntryView(_) => None,
    }
}
