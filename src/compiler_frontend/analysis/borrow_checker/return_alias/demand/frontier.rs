//! Close jointly observed writer demands without retaining predecessor paths.

mod binding;
mod cell;
mod dispatch;
mod family;
mod values;

use self::binding::{AuthoredReadRoute, BoundaryWrites, Demands, Edit};
use self::cell::{CellDemand, CellOutput, finish_cell_demand};
use self::dispatch::{BindingDemand, Certificate, DispatchEffects, DispatchFrontier, and_reach};
use self::family::{
    FamilyDemand, FamilyEdit, FamilyOutput, apply_family_writer, finish_family_demand,
};
use self::values::{FreshAnchors, NativeContext};
use super::{
    BindingAcquisition, BindingEvidence, DemandBuilder, IndexedPlace, ResultDemand,
    ValuePredecessor,
};
use crate::compiler_frontend::analysis::borrow_checker::return_alias::index::{
    DefinitionSite, IndexedSite, Input, ReachingDefinition,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::InlineVec;
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::collection::CallStorage;
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::layer::visit_retained_locals;
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::statement::{
    AssignmentRoute, DirectValueRoots, direct_value_root_source,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirValueId, LocalId};
use crate::compiler_frontend::instrumentation::AuthoredCounter;
use crate::compiler_frontend::public_call_summary::CallField;
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, Coverage, EntryPort, FamilyPort, ObjectRef, OutputPort, PathAccess, Permission,
    PortId, Post, ScalarSource, SupportId, ValueRef, ValueSource,
    declaration::{AllocationDeclaration, BoundaryComponent, BoundaryWitness, EntryObservations},
    guard::{Guard, Predicate, ProjectionCongruence, Role},
    lane::{Lane, Product},
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, hash_map::Entry};
use std::sync::Arc;

#[derive(PartialEq, Eq)]
enum Destination {
    Result(usize),
    Cell(CellPort),
    Family(FamilyPort),
    Binding(LocalId),
    PrivateSlot(LocalId),
    Dispatch(OutputPort),
}

type BoundaryPosts = BTreeMap<SupportId, BTreeMap<Post, Lane>>;
type RetentionSources = InlineVec<(LocalId, IndexedSite, Guard)>;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Wanted {
    Value(ResultDemand),
    Operand(IndexedSite, HirValueId, Box<[CallField]>),
    PlaceOperand(IndexedSite, IndexedPlace),
    RouteCheck {
        operand: usize,
        expected: usize,
    },
    BindingCheck {
        operand: usize,
        expected: Box<Origin>,
    },
    Lookup {
        value: usize,
        receiver: usize,
    },
    Bypassed(IndexedPlace),
    Acquisition {
        local: LocalId,
        taken: bool,
        resolved: bool,
    },
    EntryCell(IndexedPlace),
    CellSuffix(Box<CellDemand>),
    EntryBinding(LocalId),
    BindingSuffix(Box<BindingDemand>),
    EntryFamily(Box<FamilyDemand>),
    DispatchEffect(usize),
    Source(Origin),
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Origin {
    Entry(usize, Box<[CallField]>),
    // Preserve the authored operation, even when two operations have the
    // same payload spelling: correlation belongs to the writer, not its type.
    Value(IndexedSite, HirValueId, Box<[CallField]>),
    Dispatch(usize, Option<usize>, IndexedPlace, bool),
    Certified(usize),
    Intrinsic(DefinitionSite),
    Independent,
    Acquired,
    BindingSuffix(Box<BindingDemand>),
    Infeasible,
    Clear(TypeId),
    CellSuffix(Box<CellOutput>),
    Family(Box<FamilyOutput>),
    Unresolved,
    Preserve,
}

#[derive(Clone, Copy)]
enum Writer {
    Define(DefinitionSite, Input),
    Store(IndexedSite, Edit, usize),
    PendingProjection(IndexedSite),
    Acquire(IndexedSite),
    Live(IndexedSite),
    Family(IndexedSite, FamilyEdit),
    FamilyLoad(IndexedSite, FamilyEdit, usize),
}

impl DemandBuilder<'_, '_> {
    pub(super) fn exact_entry_authority(
        &mut self,
        support_count: usize,
        owners: &[SupportId],
        results: &BTreeMap<(bool, usize), SupportId>,
        observations: &BTreeMap<SupportId, EntryObservations>,
        validation: &[EntryObservations],
        pending_authored: Option<&FxHashSet<FunctionId>>,
    ) -> Option<Arc<AllocationDeclaration>> {
        let mut dispatches = self
            .authored_dispatches(pending_authored)
            .or_else(|| AuthoredCounter::Dispatches.unsupported())?;
        for observed in observations.values() {
            dispatches
                .load_observations
                .extend(observed.identities.iter().copied());
            dispatches.load_observations.extend(
                observed
                    .wrappers
                    .iter()
                    .map(|&(port, _)| Predicate::Role(port, Role::Slot)),
            );
        }
        let mut writes = self
            .authored_boundary_writes(owners)
            .or_else(|| AuthoredCounter::BoundaryWrites.unsupported())?;
        let families = self
            .authored_family_writes(owners)
            .or_else(|| AuthoredCounter::FamilyWrites.unsupported())?;
        dispatches.effects.add_native_families(&families);
        self.route_projected_writes(&mut writes, &mut dispatches, owners)
            .or_else(|| AuthoredCounter::WriteLocation.unsupported())?;
        self.route_live_acquisitions(&mut writes, &mut dispatches, owners)
            .or_else(|| AuthoredCounter::LiveAcquisitions.unsupported())?;
        self.route_pin_permissions(&mut writes, &mut dispatches)
            .or_else(|| AuthoredCounter::PinPermissions.unsupported())?;
        let mut retained_operands = Vec::new();
        let mut permissions = BTreeSet::new();
        for (at, requirement) in writes.permissions.iter().chain(&families.permissions) {
            let prefix = self
                .authored_reach(&writes, &mut dispatches, *at)
                .or_else(|| AuthoredCounter::PermissionReach.unsupported())?;
            let prefix = match &requirement.prefix {
                Some(route) => and_reach(route, prefix),
                None => prefix,
            };
            if prefix.can_return() {
                let mut requirement = requirement.clone();
                requirement.prefix = (prefix.structural_reach() != Some(true)).then_some(prefix);
                permissions.insert(requirement);
            }
        }
        self.collect_dispatch_effects(
            &writes,
            &mut dispatches,
            owners,
            &mut permissions,
            &mut retained_operands,
        )
        .or_else(|| AuthoredCounter::DispatchEffects.unsupported())?;
        let retention = self
            .authored_retention(&writes, &families, &mut dispatches, retained_operands)
            .or_else(|| AuthoredCounter::Retention.unsupported())?;
        let mut outcomes = [Lane::Bottom, Lane::Bottom];
        let mut boundary = [BoundaryPosts::new(), BoundaryPosts::new()];
        for &(at, error, values) in &self.snapshot.returns {
            let outcome = usize::from(error);
            let reach = self
                .authored_reach(&writes, &mut dispatches, at)
                .or_else(|| AuthoredCounter::ReturnReach.unsupported())?;
            if !reach.can_return() {
                continue;
            }
            let mut groups = Demands::new();
            for (slot, &value) in values.iter().enumerate() {
                groups
                    .entry(
                        *results
                            .get(&(error, slot))
                            .or_else(|| AuthoredCounter::ReturnSupport.unsupported())?,
                    )
                    .or_default()
                    .push((
                        Destination::Result(slot),
                        Wanted::Value(ResultDemand::Value(value, Box::default())),
                    ));
            }
            writes.extend_demands(&mut groups);
            dispatches.effects.extend_demands(&mut groups);
            let expected = groups.len();
            let mut exit = BTreeMap::<_, BTreeMap<Post, Lane>>::new();
            for (support, demands) in groups {
                let destinations: InlineVec<_> =
                    demands.iter().map(|(destination, _)| destination).collect();
                let demands: InlineVec<_> =
                    demands.iter().map(|(_, wanted)| wanted.clone()).collect();
                writes
                    .visit_roles(support, |guard| {
                        let mut sources = Vec::new();
                        self.visit_joint_writers(
                            &writes,
                            &mut dispatches,
                            &guard,
                            at,
                            demands.clone(),
                            |condition, uses| sources.push((condition, uses)),
                        )
                        .or_else(|| AuthoredCounter::ExitWriters.unsupported())?;
                        if sources.is_empty() {
                            return Some(());
                        }
                        for (condition, uses) in sources {
                            let mut post = Post::default();
                            let mut anchors = FreshAnchors::default();
                            for (destination, origin) in destinations.iter().copied().zip(uses) {
                                let Wanted::Source(origin) = origin else {
                                    return AuthoredCounter::ExitMissingSource.unsupported();
                                };
                                if let Origin::Certified(key) = origin {
                                    self.publish_certificate(
                                        &mut anchors,
                                        &mut post,
                                        destination,
                                        dispatches.certificate(key),
                                    )
                                    .or_else(|| AuthoredCounter::ExitCertificate.unsupported())?;
                                    continue;
                                }
                                if matches!(
                                    destination,
                                    Destination::Result(_) | Destination::Cell(_)
                                ) && self
                                    .publish_native_value(
                                        &mut NativeContext {
                                            writes: &writes,
                                            dispatches: &mut dispatches,
                                            guard: &guard,
                                        },
                                        destination,
                                        &origin,
                                        &mut anchors,
                                        &mut post,
                                    )
                                    .or_else(|| AuthoredCounter::ExitNativeValue.unsupported())?
                                {
                                    continue;
                                }
                                match (destination, origin) {
                                    (Destination::Binding(local), Origin::Acquired) => {
                                        self.publish_authored_binding(&writes, *local, &mut post);
                                    }
                                    (destination, Origin::BindingSuffix(binding)) => {
                                        self.publish_binding_suffix(
                                            &dispatches,
                                            &writes,
                                            &mut anchors,
                                            &mut post,
                                            destination,
                                            &binding,
                                        )
                                        .or_else(|| {
                                            AuthoredCounter::ExitBindingSuffix.unsupported()
                                        })?;
                                    }
                                    (Destination::PrivateSlot(local), value) => {
                                        // Only an acquired entry binding can expose a private slot.
                                        if writes.private_is_exposed(*local, &post) {
                                            let value = self
                                                .authored_exact_value(value, false)
                                                .or_else(|| {
                                                    AuthoredCounter::ExitPrivateValue.unsupported()
                                                })?;
                                            self.publish_private_slot(
                                                &writes, *local, value, &mut post,
                                            )
                                            .or_else(
                                                || AuthoredCounter::ExitPrivateSlot.unsupported(),
                                            )?;
                                        }
                                    }
                                    (_, Origin::Preserve) => {}
                                    (Destination::Cell(cell), Origin::CellSuffix(output)) => {
                                        self.publish_cell_suffix(
                                            &mut NativeContext {
                                                writes: &writes,
                                                dispatches: &mut dispatches,
                                                guard: &guard,
                                            },
                                            cell,
                                            *output,
                                            &mut anchors,
                                            &mut post,
                                        )
                                        .or_else(|| {
                                            AuthoredCounter::ExitCellSuffix.unsupported()
                                        })?;
                                    }
                                    (Destination::Cell(cell), value) => {
                                        self.publish_exact_cell(cell, value, &mut post).or_else(
                                            || AuthoredCounter::ExitExactCell.unsupported(),
                                        )?;
                                    }
                                    (Destination::Family(family), Origin::Family(output)) => {
                                        self.publish_family(
                                            &dispatches,
                                            family,
                                            *output,
                                            support,
                                            owners,
                                            &mut post,
                                        )
                                        .or_else(|| AuthoredCounter::ExitFamily.unsupported())?;
                                    }
                                    (Destination::Result(slot), value) => {
                                        let value =
                                            self.authored_exact_value(value, true).or_else(
                                                || AuthoredCounter::ExitResult.unsupported(),
                                            )?;
                                        post.results.push((*slot, value));
                                    }
                                    _ => return AuthoredCounter::ExitDestination.unsupported(),
                                }
                            }
                            post.bindings.sort_unstable();
                            post.cells.sort_unstable();
                            post.families.sort_unstable();
                            post.families.dedup();
                            post.retained.sort_unstable();
                            post.retained.dedup();
                            if let Coverage::Unresolved(clauses) = &mut post.coverage {
                                clauses.sort_unstable();
                                clauses.dedup();
                            }
                            let posts = exit.entry(support).or_default();
                            if let Some(observed) = observations.get(&support) {
                                self.qualify_result_access(observed, &condition, post, posts)
                                    .or_else(|| AuthoredCounter::ExitAccess.unsupported())?;
                            } else {
                                insert_condition(posts, post, &condition);
                            }
                        }
                        Some(())
                    })
                    .or_else(|| AuthoredCounter::RoleVisit.unsupported())?;
            }
            if exit.len() == expected {
                outcomes[outcome] = outcomes[outcome].union(&reach);
                for (support, posts) in exit {
                    for (post, condition) in posts {
                        insert_condition(
                            boundary[outcome].entry(support).or_default(),
                            post,
                            &condition,
                        );
                    }
                }
            }
        }
        Some(Arc::new(AllocationDeclaration {
            ports: self.ports.clone().into_boxed_slice(),
            port_supports: Arc::from(owners),
            support_count,
            observations: observations.clone(),
            validation: validation.into(),
            result_supports: results.clone(),
            outcome_reach: outcomes,
            boundary: boundary.map(|groups| {
                groups
                    .into_iter()
                    .map(|(support, posts)| BoundaryComponent {
                        supports: Box::new([support]),
                        alternatives: posts
                            .into_iter()
                            .map(|(post, condition)| BoundaryWitness { condition, post })
                            .collect(),
                    })
                    .collect()
            }),
            permissions: permissions.into_iter().collect(),
            executed_retention: retention,
        }))
    }

    fn authored_retention(
        &mut self,
        writes: &BoundaryWrites,
        families: &family::FamilyWrites,
        dispatches: &mut DispatchFrontier,
        retained_operands: Vec<(IndexedSite, HirValueId, Lane)>,
    ) -> Option<BTreeMap<usize, Lane>> {
        let mut roots = BTreeMap::new();
        let mut pending = RetentionSources::Empty;
        let mut seen = BTreeSet::new();
        let local_events = writes
            .retained_values
            .iter()
            .copied()
            .chain(families.retained_values())
            .map(|(at, value)| (at, value, None));
        let dispatch_events = retained_operands
            .into_iter()
            .map(|(at, value, condition)| (at, value, Some(condition)));
        for (at, value, condition) in local_events.chain(dispatch_events) {
            seen.clear();
            let prefix = match condition {
                Some(condition) => condition,
                None => self
                    .authored_reach(writes, dispatches, at)
                    .or_else(|| AuthoredCounter::RetentionReach.unsupported())?,
            };
            if !prefix.can_return() {
                continue;
            }
            // As in replay, a retention event includes the names it loads,
            // independently of the effective roots carried by those names.
            visit_retained_locals(&self.checker.module.expressions, value, &mut |local| {
                if let Some(&formal) = self.parameter_indices.get(&local) {
                    insert_condition(&mut roots, formal, &prefix);
                }
                pending.push((local, at, Guard::default()));
            });
            while let Some((local, at, guard)) = pending.pop() {
                if !seen.insert((local, at, guard.clone())) {
                    continue;
                }
                let condition =
                    and_reach(&prefix, Lane::guarded(guard.clone(), Product::default()));
                if self.snapshot.alias_locals.contains_key(&local) {
                    let mut slot = false;
                    let mut alias = false;
                    let definitions = self
                        .snapshot
                        .definitions
                        .get(&local)
                        .or_else(|| AuthoredCounter::RetentionDefinitions.unsupported())?;
                    for binding in self.reaching_bindings(local, at, definitions) {
                        match binding {
                            BindingEvidence::Entry => {
                                let &formal = self.parameter_indices.get(&local).or_else(|| {
                                    AuthoredCounter::RetentionEntryFormal.unsupported()
                                })?;
                                insert_condition(&mut roots, formal, &condition);
                            }
                            BindingEvidence::OwnSlot(_) => slot = true,
                            BindingEvidence::Alias {
                                acquisition,
                                entry_slot,
                            } => {
                                alias = true;
                                if AssignmentRoute::for_source(acquisition.source)
                                    == AssignmentRoute::Pin
                                {
                                    self.authored_pinned_roots(
                                        (local, at, &guard),
                                        acquisition,
                                        entry_slot,
                                        &mut pending,
                                    )
                                    .or_else(|| AuthoredCounter::RetentionPin.unsupported())?;
                                } else {
                                    pending.push((
                                        acquisition.source.root,
                                        acquisition.writer.operation,
                                        guard.clone(),
                                    ));
                                }
                            }
                        }
                    }
                    if alias && slot {
                        // Mixed local routes need edge-conditioned provenance.
                        return AuthoredCounter::RetentionMixed.unsupported();
                    }
                    if !slot {
                        continue;
                    }
                }
                self.visit_joint_writers(
                    writes,
                    dispatches,
                    &Guard::default(),
                    at,
                    InlineVec::One(Wanted::Value(ResultDemand::Place(IndexedPlace {
                        local,
                        path: Box::default(),
                    }))),
                    |reached, uses| {
                        if let [Wanted::Source(Origin::Entry(formal, _))] = &*uses {
                            insert_condition(&mut roots, *formal, &and_reach(&condition, reached));
                        }
                    },
                )
                .or_else(|| AuthoredCounter::RetentionWriters.unsupported())?;
            }
        }
        Some(roots)
    }

    fn authored_pinned_roots(
        &mut self,
        point: (LocalId, IndexedSite, &Guard),
        acquisition: BindingAcquisition,
        entry_slot: bool,
        sources: &mut RetentionSources,
    ) -> Option<()> {
        let (local, at, guard) = point;
        let definitions = self
            .snapshot
            .definitions
            .get(&local)
            .or_else(|| AuthoredCounter::PinnedRootsDefinitions.unsupported())?;
        let captured = (acquisition.source.root, acquisition.writer.operation);
        for definition in self.reaching(local, at, definitions) {
            match definition {
                ReachingDefinition::Input(site, _) if site == acquisition.writer => {
                    sources.push((captured.0, captured.1, guard.clone()));
                }
                ReachingDefinition::Input(site, Input::Value(value))
                    if !site.defines_binding
                        && site.successor.is_none()
                        && self.unchanged_entry_pin(acquisition.source) =>
                {
                    // A complete pin's write observes the effective RHS
                    // roots, falling back to attribution for an empty set.
                    match direct_value_root_source(&self.checker.module.expressions, value) {
                        DirectValueRoots::Unspecified | DirectValueRoots::Empty => {
                            sources.push((captured.0, captured.1, guard.clone()));
                        }
                        DirectValueRoots::Load(place)
                            if !self.snapshot.definitions.contains_key(&place.root) =>
                        {
                            let &formal = self
                                .parameter_indices
                                .get(&place.root)
                                .or_else(|| AuthoredCounter::PinnedRootsFormal.unsupported())?;
                            // Derived wrapper coordinates do not observe roles.
                            let observed = self
                                .authored_port(EntryPort::Wrapper(formal))
                                .filter(|_| !self.derivation_only_wrappers.contains(&formal));
                            if let Some(owner) = observed {
                                // Entry aliases supply no effective RHS roots.
                                for (slot, (root, at)) in
                                    [(true, (place.root, site.operation)), (false, captured)]
                                {
                                    let literal = (Predicate::Role(owner, Role::Slot), slot);
                                    if let Some(guard) = Guard::new(
                                        guard.literals().iter().copied().chain([literal]),
                                    ) {
                                        sources.push((root, at, guard));
                                    }
                                }
                            } else {
                                sources.push((place.root, site.operation, guard.clone()));
                            }
                        }
                        _ => return AuthoredCounter::PinnedRootsValue.unsupported(),
                    }
                }
                ReachingDefinition::Entry if entry_slot => {}
                _ => return AuthoredCounter::PinnedRootsWriter.unsupported(),
            }
        }
        Some(())
    }

    fn authored_reach(
        &mut self,
        writes: &BoundaryWrites,
        dispatches: &mut DispatchFrontier,
        before: IndexedSite,
    ) -> Option<Lane> {
        if !dispatches.conditioned_reach {
            return Some(Lane::Returning(Product::default()));
        }
        let mut reach = Lane::Bottom;
        self.visit_joint_writers(
            writes,
            dispatches,
            &Guard::default(),
            before,
            InlineVec::Empty,
            |condition, _| reach = reach.union(&condition),
        )?;
        Some(reach)
    }

    fn authored_exact_value(&self, origin: Origin, raw_result: bool) -> Option<ValueRef> {
        let mut restriction = None;
        let source = match origin {
            Origin::Entry(parameter, path) => {
                let mut ty = self.checker.local_types[&self.snapshot.function.params[parameter]];
                for &field in &*path {
                    ty = field.type_child(ty, self.checker.type_environment)?;
                }
                let port = PortId(self.ports.iter().position(|entry| {
                    *entry
                        == EntryPort::Value {
                            parameter,
                            path: path.clone(),
                        }
                })? as u32);
                if super::is_heap(self.checker, ty).ok()? {
                    let access = self.checker.public_call_summaries[&self.snapshot.function.id]
                        .parameters[parameter]
                        .access;
                    if !raw_result && access == super::PublicCallParameterAccess::Shared {
                        restriction = Some(Permission::ReadOnly);
                    }
                    ValueSource::Allocation(ObjectRef::Entry(port))
                } else {
                    ValueSource::Scalar(ScalarSource::EntryValue(port))
                }
            }
            Origin::Independent => ValueSource::Scalar(ScalarSource::Independent),
            ref literal if literal.is_independent_scalar(self) => {
                ValueSource::Scalar(ScalarSource::Independent)
            }
            _ => return None,
        };
        Some(ValueRef {
            source,
            access: PathAccess {
                restriction,
                derived_from: None,
            },
            dependencies: Vec::new(),
        })
    }
}

fn insert_condition<K: Ord>(known: &mut BTreeMap<K, Lane>, key: K, condition: &Lane) {
    known
        .entry(key)
        .and_modify(|known| {
            if *known != *condition {
                *known = known.union(condition);
            }
        })
        .or_insert_with(|| condition.clone());
}

type JointColumns = (InlineVec<Wanted>, InlineVec<bool>);
type JointReaches = FxHashMap<JointColumns, Lane>;

struct PendingWriters<'a> {
    ranks: &'a FxHashMap<BlockId, usize>,
    sites: BTreeMap<(Reverse<usize>, IndexedSite), JointReaches>,
    #[cfg(any(test, feature = "benchmark_counters"))]
    coalesced: usize,
}

impl PendingWriters<'_> {
    fn push(
        &mut self,
        at: IndexedSite,
        condition: Lane,
        uses: InlineVec<Wanted>,
        tags: InlineVec<bool>,
    ) {
        let rank = Reverse(self.ranks[&BlockId(at.0)]);
        let _coalesced = join_joint_reach(
            self.sites.entry((rank, at)).or_default(),
            (uses, tags),
            condition,
        );
        count_index_work!(self.coalesced += usize::from(_coalesced));
    }

    fn pop(&mut self) -> Option<(IndexedSite, JointReaches)> {
        // Reverse CFG order, then reverse statement order. For a forward
        // edge, every later arrival has merged before this site executes.
        self.sites
            .pop_last()
            .map(|((_, site), reaches)| (site, reaches))
    }
}

fn join_joint_reach<K: Eq + std::hash::Hash>(
    reaches: &mut FxHashMap<K, Lane>,
    key: K,
    condition: Lane,
) -> bool {
    match reaches.entry(key) {
        Entry::Vacant(entry) => {
            entry.insert(condition);
            false
        }
        Entry::Occupied(mut entry) => {
            if *entry.get() != condition {
                *entry.get_mut() = entry.get().union(&condition);
            }
            true
        }
    }
}

type JointWriterArrival = (IndexedSite, Lane, InlineVec<Wanted>, InlineVec<bool>);

struct JointWriterWork<'a, 'ranks> {
    columns: usize,
    writers: &'a mut Vec<(usize, Writer)>,
    pending: &'a mut PendingWriters<'ranks>,
    expanded: &'a mut FxHashMap<(IndexedSite, JointColumns), Lane>,
    emitted: &'a mut FxHashMap<InlineVec<Wanted>, Lane>,
}

impl Writer {
    fn position(self) -> usize {
        match self {
            Self::Define(site, _) => site.operation.1,
            Self::Store(site, ..)
            | Self::PendingProjection(site)
            | Self::Acquire(site)
            | Self::Live(site)
            | Self::Family(site, _)
            | Self::FamilyLoad(site, ..) => site.1,
        }
    }
}

impl DemandBuilder<'_, '_> {
    /// A caller supplies one genuinely coupled group. Independent outputs
    /// must not share a key merely because they are live on the same arc.
    /// Within a group, every use resolves against the same predecessor;
    /// neither a join nor a loop can recombine the individual columns.
    fn visit_joint_writers(
        &mut self,
        writes: &BoundaryWrites,
        dispatches: &mut DispatchFrontier,
        guard: &Guard,
        before: IndexedSite,
        uses: InlineVec<Wanted>,
        mut visit: impl FnMut(Lane, InlineVec<Wanted>),
    ) -> Option<()> {
        let columns = uses.len();
        let mut writers = Vec::with_capacity(uses.len());
        let condition = Lane::guarded(guard.clone(), Product::default());
        let read_only: InlineVec<_> = uses.iter().map(|_| false).collect();
        let ranks = std::rc::Rc::clone(&self.transfer.ranks);
        let mut pending = PendingWriters {
            ranks: &ranks,
            sites: BTreeMap::new(),
            #[cfg(any(test, feature = "benchmark_counters"))]
            coalesced: 0,
        };
        pending.push(before, condition, uses, read_only);
        let mut expanded = FxHashMap::<_, Lane>::default();
        let mut emitted = FxHashMap::<_, Lane>::default();
        while let Some((before, arrivals)) = pending.pop() {
            for ((uses, read_only), condition) in arrivals {
                self.advance_joint_writers(
                    writes,
                    dispatches,
                    guard,
                    (before, condition, uses, read_only),
                    &mut JointWriterWork {
                        columns,
                        writers: &mut writers,
                        pending: &mut pending,
                        expanded: &mut expanded,
                        emitted: &mut emitted,
                    },
                )?;
            }
        }
        // Count attempted arrivals even when one visit covers several of them.
        count_index_work!(self.counts.joint_attempts += pending.coalesced);
        for (uses, condition) in emitted {
            if columns != 0 {
                count_index_work!(self.counts.joint_evidence += 1);
            }
            visit(condition, uses);
        }
        Some(())
    }

    fn advance_joint_writers(
        &mut self,
        writes: &BoundaryWrites,
        dispatches: &mut DispatchFrontier,
        guard: &Guard,
        (mut before, mut condition, mut uses, mut read_only): JointWriterArrival,
        work: &mut JointWriterWork<'_, '_>,
    ) -> Option<()> {
        let JointWriterWork {
            columns,
            writers,
            pending,
            expanded,
            emitted,
        } = work;
        let columns = *columns;
        'routes: loop {
            if uses
                .iter()
                .any(|wanted| matches!(wanted, Wanted::Source(Origin::Infeasible)))
            {
                break;
            }
            for column in 0..uses.len() {
                match &mut uses[column] {
                    Wanted::Operand(at, value, path) if *at == before => {
                        uses[column] =
                            Wanted::Value(ResultDemand::Value(*value, std::mem::take(path)));
                    }
                    Wanted::PlaceOperand(at, place) if *at == before => {
                        uses[column] = Wanted::Value(ResultDemand::Place(place.clone()));
                    }
                    _ => {}
                }
                self.reduce_authored_value(before, &mut uses[column]);
                let Wanted::Value(ResultDemand::Place(place)) = &uses[column] else {
                    continue;
                };
                read_only[column] |=
                    !self.transfer.mutable[self.transfer.local_indices[&place.local]];
                match self
                    .route_authored_read(writes, guard, before, place)
                    .or_else(|| AuthoredCounter::WriterReadRoute.unsupported())?
                {
                    AuthoredReadRoute::Unchanged => {}
                    AuthoredReadRoute::Retargeted(source) => {
                        read_only[column] |=
                            !self.transfer.mutable[self.transfer.local_indices[&source.local]];
                        uses[column] = Wanted::Value(ResultDemand::Place(source));
                    }
                    AuthoredReadRoute::Mixed(source) => {
                        let local = place.local;
                        let proven = uses[columns..].iter().find_map(|choice| match choice {
                            Wanted::Acquisition {
                                local: prior,
                                taken,
                                ..
                            } if *prior == local => Some(*taken),
                            _ => None,
                        });
                        if proven != Some(true) {
                            let bypass = Wanted::Bypassed(place.clone());
                            if proven == Some(false) {
                                uses[column] = bypass;
                                continue;
                            }
                            let mut alternate = uses.clone();
                            alternate[column] = bypass;
                            alternate.push(Wanted::Acquisition {
                                local,
                                taken: false,
                                resolved: false,
                            });
                            read_only.push(false);
                            pending.push(before, condition.clone(), alternate, read_only.clone());
                            // Keep the acquisition paired with later payload reads.
                            uses.push(Wanted::Acquisition {
                                local,
                                taken: true,
                                resolved: false,
                            });
                        }
                        uses[column] = Wanted::Value(ResultDemand::Place(source));
                        continue 'routes;
                    }
                }
            }
            if !self.check_dispatch_operands(dispatches, &mut uses) {
                break;
            }
            writes
                .resolve_binding_pins(self, dispatches, &mut uses)
                .or_else(|| AuthoredCounter::WriterResolvePins.unsupported())?;
            while uses.len() > columns
                && matches!(uses.last(), Some(Wanted::Source(Origin::Preserve)))
            {
                uses.pop();
                read_only.pop();
            }
            count_index_work!(self.counts.joint_attempts += 1);
            match expanded.entry((before, (uses.clone(), read_only.clone()))) {
                Entry::Vacant(entry) => {
                    entry.insert(condition.clone());
                }
                Entry::Occupied(mut entry) => {
                    if *entry.get() == condition {
                        break;
                    }
                    // A backedge reopens only the newly covered reach of this tuple.
                    let congruence = ProjectionCongruence::new(&self.ports);
                    let mut fresh = condition
                        .subtract_reach(entry.get(), &self.ports, &congruence)
                        .into_iter();
                    let Some(delta) = fresh.next() else { break };
                    *entry.get_mut() = entry.get().union(&condition);
                    condition = fresh.fold(delta, |merged, next| merged.union(&next));
                }
            }
            writers.clear();
            for (column, wanted) in uses.iter().enumerate() {
                if wanted.resolved() {
                    continue;
                }
                count_index_work!(self.counts.writer_lookups += 1);
                if let Some(writer) =
                    self.joint_writer(writes, &dispatches.effects, guard, before, wanted)
                {
                    writers.push((column, writer));
                }
            }
            let operand = uses
                .iter()
                .filter_map(|wanted| match wanted {
                    Wanted::Operand(at, ..) | Wanted::PlaceOperand(at, ..)
                        if at.0 == before.0 && at.1 < before.1 =>
                    {
                        Some(at.1)
                    }
                    _ => None,
                })
                .max();
            let dispatch = dispatches.statement_before(before);
            let last = writers
                .iter()
                .map(|(_, writer)| writer.position())
                .chain(operand)
                .chain(dispatch.map(|(site, _)| site))
                .max();
            if let Some(last) = last {
                let mut predecessors = InlineVec::Empty;
                for &(column, writer) in writers.iter() {
                    if writer.position() != last || matches!(writer, Writer::Live(_)) {
                        continue;
                    }
                    if matches!(writer, Writer::PendingProjection(_)) {
                        return AuthoredCounter::WritePendingProjection.unsupported();
                    } else if let Writer::Family(_, edit) = writer {
                        if apply_family_writer(&mut uses, column, edit)
                            .or_else(|| AuthoredCounter::WriterFamilyEdit.unsupported())?
                        {
                            read_only.push(false);
                        }
                    } else if let Writer::FamilyLoad(site, edit, prefix) = writer {
                        if let FamilyEdit::Append(_) = edit {
                            predecessors.push((column, uses[column].clone()));
                        }
                        uses[column] = self.apply_authored_writer(
                            &uses[column],
                            Writer::FamilyLoad(site, edit, prefix),
                            read_only[column],
                        )?;
                    } else if let Writer::Store(_, edit, _) = writer
                        && matches!(&uses[column], Wanted::CellSuffix(_))
                    {
                        self.apply_cell_writer(&mut uses, column, edit)
                            .or_else(|| AuthoredCounter::WriterCellSuffix.unsupported())?;
                        read_only.push(false);
                    } else if matches!(writer, Writer::Acquire(_))
                        && writes
                            .defer_binding_pin(&mut uses, column, &[])
                            .or_else(|| AuthoredCounter::WriterDeferPin.unsupported())?
                    {
                        read_only.push(false);
                    } else {
                        let wanted = uses
                            .get_mut(column)
                            .or_else(|| AuthoredCounter::WriterColumn.unsupported())?;
                        *wanted = self.apply_authored_writer(wanted, writer, read_only[column])?;
                        self.track_family_lookup(&mut uses, column, writer);
                        while read_only.len() < uses.len() {
                            read_only.push(false);
                        }
                    }
                }
                before.1 = last;
                if let Some((site, call)) = dispatch
                    && site == last
                {
                    for (reach, choice) in self
                        .substitute_dispatch(dispatches, writes, call, 0, uses)
                        .or_else(|| AuthoredCounter::DispatchStatement.unsupported())?
                    {
                        let reach = and_reach(&condition, reach);
                        if reach.can_return() {
                            let mut tags = read_only.clone();
                            while tags.len() < choice.len() {
                                tags.push(false);
                            }
                            pending.push(before, reach, choice, tags);
                        }
                    }
                } else if let Some(live) = writers.iter().find_map(|(_, writer)| match *writer {
                    Writer::Live(site) if site == before => Some(writes.live(site)),
                    _ => None,
                }) {
                    let congruence = ProjectionCongruence::new(&self.ports);
                    for case in live.cases() {
                        let reached = and_reach(&condition, case.reach.clone());
                        if !reached.has_compatible_reach(&self.ports, &congruence) {
                            continue;
                        }
                        for choice in live
                            .substitute(writes, self, case, last, writers, uses.clone())
                            .or_else(|| AuthoredCounter::WriterLive.unsupported())?
                        {
                            let mut tags = read_only.clone();
                            while tags.len() < choice.len() {
                                tags.push(false);
                            }
                            pending.push(before, reached.clone(), choice, tags);
                        }
                    }
                } else if !predecessors.is_empty() {
                    let mut rows = vec![uses];
                    for (column, old) in predecessors {
                        for index in 0..rows.len() {
                            let mut row = rows[index].clone();
                            row[column] = old.clone();
                            rows.push(row);
                        }
                    }
                    for row in rows {
                        pending.push(before, condition.clone(), row, read_only.clone());
                    }
                } else {
                    pending.push(before, condition, uses, read_only);
                }
                break;
            }
            let block = BlockId(before.0);
            if !dispatches.conditioned_reach && uses.iter().all(Wanted::resolved) {
                self.finish_family_lookups(dispatches, &mut uses, columns)
                    .or_else(|| AuthoredCounter::WriterExitLookup.unsupported())?;
                finish_effect_demands(&mut uses, columns)
                    .or_else(|| AuthoredCounter::WriterExitDemands.unsupported())?;
                join_joint_reach(emitted, uses, condition);
                break;
            }
            if block == self.snapshot.function.entry {
                let mut initial = uses.clone();
                let mut reached_entry = true;
                for wanted in &mut *initial {
                    match wanted {
                        Wanted::Value(ResultDemand::Place(place)) | Wanted::Bypassed(place) => {
                            let Some(&formal) = self.parameter_indices.get(&place.local) else {
                                reached_entry = false;
                                break;
                            };
                            *wanted = Wanted::Source(Origin::Entry(
                                formal,
                                std::mem::take(&mut place.path),
                            ));
                        }
                        Wanted::EntryCell(_)
                        | Wanted::EntryBinding(_)
                        | Wanted::DispatchEffect(_) => {
                            *wanted = Wanted::Source(Origin::Preserve);
                        }
                        Wanted::EntryFamily(_)
                        | Wanted::BindingSuffix(_)
                        | Wanted::CellSuffix(_)
                        | Wanted::Source(_) => {}
                        Wanted::Acquisition {
                            taken, resolved, ..
                        } => {
                            if *taken && !*resolved {
                                reached_entry = false;
                                break;
                            }
                        }
                        Wanted::Value(ResultDemand::Value(..))
                        | Wanted::Operand(..)
                        | Wanted::PlaceOperand(..) => {
                            return AuthoredCounter::WriterEntryPendingOperand.unsupported();
                        }
                        Wanted::RouteCheck { .. }
                        | Wanted::BindingCheck { .. }
                        | Wanted::Lookup { .. } => {}
                    }
                }
                if reached_entry && self.check_dispatch_operands(dispatches, &mut initial) {
                    writes
                        .resolve_binding_pins(self, dispatches, &mut initial)
                        .or_else(|| AuthoredCounter::WriterEntryResolvePins.unsupported())?;
                    if check_live_bindings(&initial) {
                        self.finish_family_lookups(dispatches, &mut initial, columns)
                            .or_else(|| AuthoredCounter::WriterEntryLookup.unsupported())?;
                        finish_effect_demands(&mut initial, columns)
                            .or_else(|| AuthoredCounter::WriterEntryDemands.unsupported())?;
                        join_joint_reach(emitted, initial, condition.clone());
                    }
                }
            }
            'predecessors: for &(source, edge) in
                self.transfer.predecessors.get(&block).into_iter().flatten()
            {
                count_index_work!(self.counts.writer_edges += 1);
                let mut next = uses.clone();
                for column in 0..next.len() {
                    if let Wanted::Value(ResultDemand::Place(place)) | Wanted::Bypassed(place) =
                        &next[column]
                    {
                        count_index_work!(self.counts.writer_lookups += 1);
                        match self.snapshot.edge_writer(place.local, source, edge) {
                            Some(ReachingDefinition::Input(site, input)) => {
                                let writer = Writer::Define(site, input);
                                next[column] = self.apply_authored_writer(
                                    &next[column],
                                    writer,
                                    read_only[column],
                                )?;
                                self.track_family_lookup(&mut next, column, writer);
                            }
                            Some(ReachingDefinition::Cleared(_)) => continue 'predecessors,
                            Some(ReachingDefinition::Entry) => {
                                return AuthoredCounter::WriterEdgeEntry.unsupported();
                            }
                            None => {}
                        }
                    }
                }
                let at = (source.0, self.transfer.blocks[&source].statements.len());
                if let Some(call) = dispatches.invoke(source) {
                    for (reach, choice) in self
                        .substitute_dispatch(dispatches, writes, call, edge, next)
                        .or_else(|| AuthoredCounter::DispatchInvoke.unsupported())?
                    {
                        let reach = and_reach(&condition, reach);
                        if reach.can_return() {
                            let mut tags = read_only.clone();
                            while tags.len() < choice.len() {
                                tags.push(false);
                            }
                            pending.push(at, reach, choice, tags);
                        }
                    }
                } else {
                    let mut tags = read_only.clone();
                    while tags.len() < next.len() {
                        tags.push(false);
                    }
                    pending.push(at, condition.clone(), next, tags);
                }
            }
            break;
        }
        Some(())
    }

    fn reduce_authored_value(&mut self, before: IndexedSite, wanted: &mut Wanted) {
        while let Wanted::Value(ResultDemand::Value(value, path)) = wanted {
            let ty = self.checker.module.expressions.expression(*value).ty;
            if self.finite_prefix(ty, path) != path.len() {
                *wanted = Wanted::Source(Origin::Unresolved);
                return;
            }
            match self.value_predecessor(*value, path) {
                ValuePredecessor::Load(place) => {
                    *wanted = Wanted::Value(ResultDemand::Place(place))
                }
                ValuePredecessor::Selected(value, path) => {
                    *wanted = Wanted::Value(ResultDemand::Value(value, path));
                }
                _ => {
                    *wanted = Wanted::Source(Origin::Value(before, *value, std::mem::take(path)));
                }
            }
        }
        if let Wanted::Value(ResultDemand::Place(place)) = wanted
            && self.finite_prefix(self.checker.local_types[&place.local], &place.path)
                != place.path.len()
        {
            *wanted = Wanted::Source(Origin::Unresolved);
        }
    }

    fn joint_writer(
        &self,
        writes: &BoundaryWrites,
        effects: &DispatchEffects,
        guard: &Guard,
        before: IndexedSite,
        wanted: &Wanted,
    ) -> Option<Writer> {
        let (place, entry_cell) = match wanted {
            Wanted::Value(ResultDemand::Place(place)) | Wanted::Bypassed(place) => (place, false),
            Wanted::EntryCell(place) => (place, true),
            Wanted::CellSuffix(demand) => (demand.native_place()?, true),
            Wanted::EntryBinding(local) => {
                return writes.binding_writer(*local, guard, before);
            }
            Wanted::BindingSuffix(binding) => {
                return writes.binding_writer(binding.acquisition()?, guard, before);
            }
            Wanted::Acquisition {
                local,
                resolved: false,
                ..
            } => {
                return writes
                    .acquisition(*local, guard, before)
                    .map(Writer::Acquire);
            }
            Wanted::Acquisition { resolved: true, .. } => return None,
            Wanted::EntryFamily(demand) if demand.active() => {
                return effects
                    .family_before(demand.location, before)
                    .map(|(site, edit)| Writer::Family(site, edit));
            }
            Wanted::Source(_)
            | Wanted::Value(ResultDemand::Value(..))
            | Wanted::Operand(..)
            | Wanted::PlaceOperand(..)
            | Wanted::RouteCheck { .. }
            | Wanted::BindingCheck { .. }
            | Wanted::Lookup { .. }
            | Wanted::EntryFamily(_)
            | Wanted::DispatchEffect(_) => return None,
        };
        let local = (!entry_cell)
            .then(|| self.snapshot.writer_before(place.local, before))
            .flatten()
            .map(|(site, input)| Writer::Define(site, input));
        let store = writes.edits(place, guard, before, entry_cell);
        local
            .into_iter()
            .chain(store)
            .chain(
                (!entry_cell)
                    .then(|| effects.family_load_before(self, place, before))
                    .flatten()
                    .map(|(site, edit, prefix)| Writer::FamilyLoad(site, edit, prefix)),
            )
            .chain(
                writes
                    .live_before(place, before, entry_cell)
                    .map(Writer::Live),
            )
            .max_by_key(|writer| writer.position())
    }

    fn apply_authored_writer(
        &self,
        wanted: &Wanted,
        writer: Writer,
        read_only: bool,
    ) -> Option<Wanted> {
        let (input, path) = match (wanted, writer) {
            (
                Wanted::Value(ResultDemand::Place(place)) | Wanted::Bypassed(place),
                Writer::Define(site, input),
            ) => match input {
                Input::CallResult(call, slot) => {
                    let indexed = &self.snapshot.calls[call];
                    if matches!(CallStorage::for_target(indexed.target), CallStorage::Get) {
                        let Some(0) = slot else {
                            return AuthoredCounter::WriterBuiltinResult.unsupported();
                        };
                        let receiver = *indexed
                            .args
                            .first()
                            .or_else(|| AuthoredCounter::WriterBuiltinReceiver.unsupported())?;
                        return Input::Member(receiver)
                            .predecessor(&place.path)
                            .map(Wanted::Value)
                            .or_else(|| AuthoredCounter::WriterBuiltinPredecessor.unsupported());
                    }
                    return Some(Wanted::Source(Origin::Dispatch(
                        call,
                        slot,
                        place.clone(),
                        read_only,
                    )));
                }
                Input::IntrinsicResult => return Some(Wanted::Source(Origin::Intrinsic(site))),
                _ => (input, place.path.as_ref()),
            },
            (
                Wanted::Value(ResultDemand::Place(place)) | Wanted::Bypassed(place),
                Writer::Store(_, Edit::Set(input), prefix),
            ) => (
                input,
                place
                    .path
                    .get(prefix..)
                    .or_else(|| AuthoredCounter::WriterStorePrefix.unsupported())?,
            ),
            (
                Wanted::Value(ResultDemand::Place(place)) | Wanted::Bypassed(place),
                Writer::FamilyLoad(_, FamilyEdit::Append(value), prefix),
            ) => (
                Input::Value(value),
                place
                    .path
                    .get(prefix..)
                    .or_else(|| AuthoredCounter::WriterFamilyPrefix.unsupported())?,
            ),
            (_, Writer::FamilyLoad(_, FamilyEdit::Reset, _)) => {
                return Some(Wanted::Source(Origin::Infeasible));
            }
            (Wanted::EntryCell(place), Writer::Store(_, edit, _)) => {
                return self
                    .native_cell_replacement(place, edit)
                    .or_else(|| AuthoredCounter::WriterNativeCell.unsupported());
            }
            (Wanted::EntryBinding(_), Writer::Acquire(_)) => {
                return Some(Wanted::Source(Origin::Acquired));
            }
            (Wanted::BindingSuffix(binding), Writer::Acquire(_)) => {
                let mut binding = binding.clone();
                binding
                    .acquired()
                    .or_else(|| AuthoredCounter::WriterBindingAcquisition.unsupported())?;
                return Some(Wanted::BindingSuffix(binding));
            }
            (Wanted::Acquisition { local, taken, .. }, Writer::Acquire(_)) => {
                return Some(if *taken {
                    Wanted::Acquisition {
                        local: *local,
                        taken: true,
                        resolved: true,
                    }
                } else {
                    Wanted::Source(Origin::Infeasible)
                });
            }
            _ => return AuthoredCounter::WriterDemand.unsupported(),
        };
        input
            .predecessor(path)
            .map(Wanted::Value)
            .or_else(|| AuthoredCounter::WriterPredecessor.unsupported())
    }
}

impl Wanted {
    fn resolved(&self) -> bool {
        match self {
            Self::Source(_) | Self::Acquisition { resolved: true, .. } | Self::Lookup { .. } => {
                true
            }
            Self::EntryFamily(demand) => !demand.active(),
            Self::BindingSuffix(demand) => !demand.active() && demand.pending_pin().is_none(),
            Self::CellSuffix(demand) => !demand.active(),
            _ => false,
        }
    }
}

fn check_live_bindings(uses: &[Wanted]) -> bool {
    uses.iter().all(|wanted| {
        let Wanted::BindingCheck { operand, expected } = wanted else {
            return true;
        };
        match (&uses[*operand], expected.as_ref()) {
            (Wanted::BindingSuffix(found), Origin::BindingSuffix(expected)) => found == expected,
            (Wanted::Source(found), expected) => found == expected,
            _ => false,
        }
    })
}

fn finish_effect_demands(uses: &mut InlineVec<Wanted>, columns: usize) -> Option<()> {
    for column in 0..columns {
        match &uses[column] {
            Wanted::EntryFamily(_) => finish_family_demand(uses, column)?,
            Wanted::CellSuffix(_) => finish_cell_demand(uses, column)?,
            Wanted::BindingSuffix(_) => {
                let Wanted::BindingSuffix(binding) =
                    std::mem::replace(&mut uses[column], Wanted::Source(Origin::Preserve))
                else {
                    unreachable!();
                };
                uses[column] = Wanted::Source(Origin::BindingSuffix(binding));
            }
            _ => {}
        }
    }
    while uses.len() > columns {
        uses.pop();
    }
    Some(())
}

impl Origin {
    pub(super) fn is_independent_scalar(&self, builder: &DemandBuilder<'_, '_>) -> bool {
        match self {
            Self::Value(_, value, path) if path.is_empty() => {
                let expression = builder.checker.module.expressions.expression(*value);
                match expression.kind {
                    HirExpressionKind::FixedScalar(_)
                    | HirExpressionKind::Number(_)
                    | HirExpressionKind::Bool(_)
                    | HirExpressionKind::Char(_) => true,
                    HirExpressionKind::Copy(_) => {
                        matches!(super::is_heap(builder.checker, expression.ty), Ok(false))
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }
}
