//! Close jointly observed writer demands without retaining predecessor paths.

mod binding;
mod dispatch;
mod family;

use self::binding::{BoundaryWrites, Demands, Edit};
use self::dispatch::DispatchEvidence;
use self::family::FamilyEdit;
use super::{
    BindingAcquisition, BindingEvidence, DemandBuilder, EntryObservations, IndexedPlace,
    ResultDemand, ValuePredecessor,
};
use crate::compiler_frontend::analysis::borrow_checker::return_alias::index::{
    AuthoredEvidence, DefinitionSite, IndexedSite, Input, ReachingDefinition,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::InlineVec;
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::layer::visit_retained_locals;
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::statement::{
    AssignmentRoute, DirectValueRoots, direct_value_root_source,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::ids::{BlockId, HirValueId, LocalId};
use crate::compiler_frontend::public_call_summary::CallField;
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, CellPost, EntryPort, FamilyPort, FamilyPost, ObjectRef, PathAccess, Permission,
    PortId, Post, ScalarSource, SupportId, ValueRef, ValueSource,
    declaration::{
        AllocationDeclaration, BoundaryComponent, BoundaryWitness,
        EntryObservations as DeclaredObservations,
    },
    guard::{Guard, Predicate, Role},
    lane::{Lane, Product},
};
use rustc_hash::FxHashSet;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

enum Destination {
    Result(usize),
    Cell(CellPort),
    Family(FamilyPort),
    Binding(LocalId),
    PrivateSlot(LocalId),
}

type BoundaryPosts = BTreeMap<SupportId, BTreeMap<Post, Lane>>;
type RetentionSources = InlineVec<(LocalId, IndexedSite, Guard)>;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Wanted {
    Value(ResultDemand),
    EntryCell(IndexedPlace),
    EntryBinding(LocalId),
    EntryFamily(IndexedSite, FamilyEdit),
    Source(Origin),
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Origin {
    Entry(usize, Box<[CallField]>),
    // Preserve the authored operation, even when two operations have the
    // same payload spelling: correlation belongs to the writer, not its type.
    Value(IndexedSite, HirValueId, Box<[CallField]>),
    Dispatch(DefinitionSite, usize, Option<usize>, IndexedPlace),
    Intrinsic(DefinitionSite),
    Independent,
    Acquired,
    Clear(TypeId),
    ResetFamily,
    Unresolved,
    Preserve,
}

#[derive(Clone, Copy)]
enum Writer {
    Define(DefinitionSite, Input),
    Store(IndexedSite, Edit, usize),
    Acquire(IndexedSite),
    Family(IndexedSite, FamilyEdit),
}

impl DemandBuilder<'_, '_> {
    pub(super) fn exact_entry_authority(
        &mut self,
        support_count: usize,
        owners: &[SupportId],
        results: &BTreeMap<(bool, usize), SupportId>,
        observations: &BTreeMap<SupportId, EntryObservations>,
    ) -> Option<Arc<AllocationDeclaration>> {
        if self.ports.is_empty()
            || !self.authorable_dispatches()
            || observations
                .values()
                .any(|observed| !observed.identities.is_empty())
        {
            return None;
        }
        let writes = self.authored_boundary_writes(owners)?;
        let families = self.authored_family_writes(owners)?;
        let retention = self.authored_retention(&writes, &families)?;
        let returning = Lane::Returning(Product::default());
        let mut outcomes = [Lane::Bottom, Lane::Bottom];
        let mut boundary = [BoundaryPosts::new(), BoundaryPosts::new()];
        for &(at, error, values) in &self.snapshot.returns {
            let outcome = usize::from(error);
            if !self.dispatches_before_return(at)? {
                continue;
            }
            let mut groups = Demands::new();
            for (slot, &value) in values.iter().enumerate() {
                groups
                    .entry(*results.get(&(error, slot))?)
                    .or_default()
                    .push((
                        Destination::Result(slot),
                        Wanted::Value(ResultDemand::Value(value, Box::default())),
                    ));
            }
            writes.extend_demands(&mut groups);
            families.extend_demands(&mut groups);
            let expected = groups.len();
            let mut exit = BTreeMap::<_, BTreeMap<Post, Lane>>::new();
            for (support, demands) in groups {
                let destinations: InlineVec<_> =
                    demands.iter().map(|(destination, _)| destination).collect();
                let demands: InlineVec<_> =
                    demands.iter().map(|(_, wanted)| wanted.clone()).collect();
                writes.visit_roles(support, |guard| {
                    let mut sources = Vec::new();
                    self.visit_joint_writers(&writes, &guard, at, demands.clone(), |uses| {
                        sources.push(uses)
                    })?;
                    if sources.is_empty() {
                        return Some(());
                    }
                    let condition = Lane::guarded(guard, Product::default());
                    for uses in sources {
                        let mut post = Post::default();
                        for (destination, origin) in destinations.iter().copied().zip(uses) {
                            let Wanted::Source(origin) = origin else {
                                return None;
                            };
                            match (destination, origin) {
                                (Destination::Binding(local), Origin::Acquired) => {
                                    self.publish_authored_binding(&writes, *local, &mut post);
                                }
                                (Destination::PrivateSlot(local), value) => {
                                    // Only an acquired entry binding can expose a private slot.
                                    if writes.private_is_exposed(*local, &post) {
                                        let value = self.authored_exact_value(value, false)?;
                                        self.publish_private_slot(
                                            &writes, *local, value, &mut post,
                                        )?;
                                    }
                                }
                                (_, Origin::Preserve) => {}
                                (Destination::Cell(cell), Origin::Clear(ty)) => {
                                    // Dropping the scalar slot's dependencies exports a
                                    // neutral scalar; an empty heap slot exports absence.
                                    let value = if super::is_heap(self.checker, ty).ok()? {
                                        None
                                    } else {
                                        Some(self.authored_exact_value(Origin::Independent, false)?)
                                    };
                                    post.cells
                                        .push((cell.clone(), CellPost::Replace(vec![value])));
                                }
                                (Destination::Cell(cell), value) => {
                                    post.cells.push((
                                        cell.clone(),
                                        CellPost::Replace(vec![Some(
                                            self.authored_exact_value(value, false)?,
                                        )]),
                                    ));
                                }
                                (Destination::Family(family), Origin::ResetFamily) => {
                                    post.families
                                        .push((family.clone(), FamilyPost::ReplaceAll(Vec::new())));
                                }
                                (Destination::Family(family), value) => {
                                    let value = self.authored_exact_value(value, false)?;
                                    self.publish_appended_member(
                                        family, value, support, owners, &mut post,
                                    )?;
                                }
                                (Destination::Result(slot), value) => {
                                    post.results
                                        .push((*slot, self.authored_exact_value(value, true)?));
                                }
                                _ => return None,
                            }
                        }
                        post.bindings.sort_unstable();
                        post.cells.sort_unstable();
                        post.families.sort_unstable();
                        post.families.dedup();
                        post.retained.sort_unstable();
                        insert_condition(exit.entry(support).or_default(), post, &condition);
                    }
                    Some(())
                })?;
            }
            if exit.len() == expected {
                outcomes[outcome] = returning.clone();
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
            observations: observations
                .iter()
                .map(|(&support, observed)| {
                    (
                        support,
                        DeclaredObservations {
                            wrappers: observed.wrappers.clone(),
                            identities: observed.identities.clone(),
                        },
                    )
                })
                .collect(),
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
            permissions: writes
                .permissions
                .union(&families.permissions)
                .cloned()
                .collect(),
            executed_retention: retention,
            ..AllocationDeclaration::default()
        }))
    }

    fn authored_retention(
        &mut self,
        writes: &BoundaryWrites,
        families: &family::FamilyWrites,
    ) -> Option<BTreeMap<usize, Lane>> {
        let mut roots = BTreeMap::new();
        let returning = Lane::Returning(Product::default());
        let mut pending = RetentionSources::Empty;
        let mut seen = BTreeSet::new();
        for (at, value) in writes
            .retained_values
            .iter()
            .copied()
            .chain(families.retained_values())
        {
            // As in replay, a retention event includes the names it loads,
            // independently of the effective roots carried by those names.
            visit_retained_locals(&self.checker.module.expressions, value, &mut |local| {
                if let Some(&formal) = self.parameter_indices.get(&local) {
                    roots.insert(formal, returning.clone());
                }
                pending.push((local, at, Guard::default()));
            });
            while let Some((local, at, guard)) = pending.pop() {
                if !seen.insert((local, at, guard.clone())) {
                    continue;
                }
                let condition = Lane::guarded(guard.clone(), Product::default());
                if self.snapshot.alias_locals.contains_key(&local) {
                    let mut slot = false;
                    let mut alias = false;
                    let definitions = self.snapshot.definitions.get(&local)?;
                    for binding in self.reaching_bindings(local, at, definitions) {
                        match binding {
                            BindingEvidence::Entry => {
                                let &formal = self.parameter_indices.get(&local)?;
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
                                    )?;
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
                        return None; // Mixed local routes need edge-conditioned provenance.
                    }
                    if !slot {
                        continue;
                    }
                }
                self.visit_joint_writers(
                    writes,
                    &Guard::default(),
                    at,
                    InlineVec::One(Wanted::Value(ResultDemand::Place(IndexedPlace {
                        local,
                        path: Box::default(),
                    }))),
                    |uses| {
                        if let [Wanted::Source(Origin::Entry(formal, _))] = &*uses {
                            insert_condition(&mut roots, *formal, &condition);
                        }
                    },
                )?;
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
        let definitions = self.snapshot.definitions.get(&local)?;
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
                            let &formal = self.parameter_indices.get(&place.root)?;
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
                        _ => return None,
                    }
                }
                ReachingDefinition::Entry if entry_slot => {}
                _ => return None,
            }
        }
        Some(())
    }

    fn dispatches_before_return(&self, at: IndexedSite) -> Option<bool> {
        use crate::compiler_frontend::external_packages::CallTarget;
        for call in &self.snapshot.calls {
            if call.site.0 != at.0 {
                continue;
            }
            if family::append_member(call.target).is_some() {
                continue;
            }
            let CallTarget::Local(provider) = call.target else {
                return None;
            };
            let declaration = match self.callees.get(provider).map(|index| &index.authored) {
                Some(AuthoredEvidence::Supported(declaration)) => declaration,
                Some(AuthoredEvidence::Unsupported) => return None,
                Some(AuthoredEvidence::Pending) | None => return Some(false),
            };
            if !dispatch::is_transport_only(declaration, 0) {
                return None;
            }
            match &declaration.outcome_reach[0] {
                Lane::Bottom => return Some(false),
                Lane::Returning(product) if product.components().is_empty() => {}
                _ => return None,
            }
        }
        Some(true)
    }

    fn authorable_dispatches(&self) -> bool {
        use super::super::index::CallContinuation;
        use crate::compiler_frontend::external_packages::CallTarget;
        // Until the outgoing residual is available, a pure dispatch may
        // affect only the return of its own block. Visit it even when no
        // result demands it; provisional bottom cannot prove an exit.
        if self
            .snapshot
            .calls
            .iter()
            .any(|call| matches!(call.target, CallTarget::Local(_)))
            && (!self.snapshot.writes.is_empty()
                || !self.snapshot.maps.is_empty()
                || self
                    .snapshot
                    .calls
                    .iter()
                    .any(|call| family::append_member(call.target).is_some()))
        {
            return false;
        }
        self.snapshot
            .calls
            .iter()
            .enumerate()
            .all(|(position, call)| {
                if family::append_member(call.target).is_some() {
                    return call.continuation == CallContinuation::Statement;
                }
                matches!(call.target, CallTarget::Local(_))
                    && call.continuation == CallContinuation::Statement
                    && self
                        .snapshot
                        .returns
                        .iter()
                        .any(|(at, _, _)| at.0 == call.site.0)
                    && (0..call.args.len())
                        .all(|arg| !self.call_contracts[position].is_mutable(arg))
            })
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

impl Writer {
    fn position(self) -> usize {
        match self {
            Self::Define(site, _) => site.operation.1,
            Self::Store(site, ..) | Self::Acquire(site) | Self::Family(site, _) => site.1,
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
        guard: &Guard,
        before: IndexedSite,
        uses: InlineVec<Wanted>,
        mut visit: impl FnMut(InlineVec<Wanted>),
    ) -> Option<()> {
        let mut writers = Vec::with_capacity(uses.len());
        let mut pending = InlineVec::One((before, uses));
        let mut expanded = FxHashSet::default();
        let mut emitted = FxHashSet::default();
        while let Some((mut before, mut uses)) = pending.pop() {
            loop {
                if uses
                    .iter()
                    .any(|wanted| matches!(wanted, Wanted::Source(Origin::Dispatch(..))))
                {
                    match self.substitute_dispatch(uses) {
                        DispatchEvidence::Unsupported => return None,
                        DispatchEvidence::Pending => break,
                        DispatchEvidence::Resolved(choices) => {
                            for choice in choices {
                                pending.push((before, choice));
                            }
                            break;
                        }
                    }
                }
                for wanted in &mut *uses {
                    self.reduce_authored_value(before, wanted);
                    if let Wanted::Value(ResultDemand::Place(place)) = wanted {
                        self.route_authored_read(writes, guard, before, place)?;
                    }
                }
                count_index_work!(self.counts.joint_attempts += 1);
                if !expanded.insert((before, uses.clone())) {
                    break;
                }
                writers.clear();
                for (column, wanted) in uses.iter().enumerate() {
                    if matches!(wanted, Wanted::Source(_)) {
                        continue;
                    }
                    count_index_work!(self.counts.writer_lookups += 1);
                    if let Some(writer) = self.joint_writer(writes, guard, before, wanted) {
                        writers.push((column, writer));
                    }
                }
                if let Some(last) = writers.iter().map(|(_, writer)| writer.position()).max() {
                    for &(column, writer) in &writers {
                        if writer.position() == last {
                            let wanted = uses.get_mut(column)?;
                            *wanted = self.apply_authored_writer(wanted, writer)?;
                        }
                    }
                    before.1 = last;
                    continue;
                }
                let block = BlockId(before.0);
                if uses
                    .iter()
                    .all(|wanted| matches!(wanted, Wanted::Source(_)))
                {
                    if emitted.insert(uses.clone()) {
                        count_index_work!(self.counts.joint_evidence += 1);
                        visit(uses);
                    }
                    break;
                }
                if block == self.snapshot.function.entry {
                    let mut initial = uses.clone();
                    let mut reached_entry = true;
                    for wanted in &mut *initial {
                        match wanted {
                            Wanted::Value(ResultDemand::Place(place)) => {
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
                            | Wanted::EntryFamily(..) => {
                                *wanted = Wanted::Source(Origin::Preserve);
                            }
                            Wanted::Source(_) => {}
                            Wanted::Value(ResultDemand::Value(..)) => return None,
                        }
                    }
                    if reached_entry && emitted.insert(initial.clone()) {
                        count_index_work!(self.counts.joint_evidence += 1);
                        visit(initial);
                    }
                }
                'predecessors: for &(source, edge) in
                    self.transfer.predecessors.get(&block).into_iter().flatten()
                {
                    count_index_work!(self.counts.writer_edges += 1);
                    let mut next = uses.clone();
                    for wanted in &mut *next {
                        if let Wanted::Value(ResultDemand::Place(place)) = wanted {
                            count_index_work!(self.counts.writer_lookups += 1);
                            match self.snapshot.edge_writer(place.local, source, edge) {
                                Some(ReachingDefinition::Input(site, input)) => {
                                    *wanted = self.apply_authored_writer(
                                        wanted,
                                        Writer::Define(site, input),
                                    )?;
                                }
                                Some(ReachingDefinition::Cleared(_)) => continue 'predecessors,
                                Some(ReachingDefinition::Entry) => return None,
                                None => {}
                            }
                        }
                    }
                    pending.push((
                        (source.0, self.transfer.blocks[&source].statements.len()),
                        next,
                    ));
                }
                break;
            }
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
        guard: &Guard,
        before: IndexedSite,
        wanted: &Wanted,
    ) -> Option<Writer> {
        let (place, entry_cell) = match wanted {
            Wanted::Value(ResultDemand::Place(place)) => (place, false),
            Wanted::EntryCell(place) => (place, true),
            Wanted::EntryBinding(local) => {
                return writes
                    .acquisition(*local, guard, before)
                    .map(Writer::Acquire);
            }
            Wanted::EntryFamily(at, edit) => {
                return (at.0 == before.0 && at.1 < before.1).then_some(Writer::Family(*at, *edit));
            }
            Wanted::Source(_) | Wanted::Value(ResultDemand::Value(..)) => return None,
        };
        let local = (!entry_cell)
            .then(|| self.snapshot.writer_before(place.local, before))
            .flatten()
            .map(|(site, input)| Writer::Define(site, input));
        let store = writes
            .edits(place, guard, before, entry_cell)
            .map(|(site, input, prefix)| Writer::Store(site, input, prefix));
        local
            .into_iter()
            .chain(store)
            .max_by_key(|writer| writer.position())
    }

    fn apply_authored_writer(&self, wanted: &Wanted, writer: Writer) -> Option<Wanted> {
        let (input, path) = match (wanted, writer) {
            (Wanted::EntryFamily(..), Writer::Family(_, FamilyEdit::Append(value))) => {
                return Some(Wanted::Value(ResultDemand::Value(value, Box::default())));
            }
            (Wanted::EntryFamily(..), Writer::Family(_, FamilyEdit::Reset)) => {
                return Some(Wanted::Source(Origin::ResetFamily));
            }
            (Wanted::Value(ResultDemand::Place(place)), Writer::Define(site, input)) => match input
            {
                Input::CallResult(call, slot) => {
                    return Some(Wanted::Source(Origin::Dispatch(
                        site,
                        call,
                        slot,
                        place.clone(),
                    )));
                }
                Input::IntrinsicResult => return Some(Wanted::Source(Origin::Intrinsic(site))),
                _ => (input, place.path.as_ref()),
            },
            (
                Wanted::Value(ResultDemand::Place(place)),
                Writer::Store(_, Edit::Set(input), prefix),
            ) => (input, place.path.get(prefix..)?),
            (Wanted::EntryCell(_), Writer::Store(_, Edit::Set(input), _)) => (input, &[][..]),
            (Wanted::EntryCell(place), Writer::Store(_, Edit::Clear, _)) => {
                return Some(Wanted::Source(Origin::Clear(
                    self.checker.local_types[&place.local],
                )));
            }
            (Wanted::EntryBinding(_), Writer::Acquire(_)) => {
                return Some(Wanted::Source(Origin::Acquired));
            }
            _ => return None,
        };
        input.predecessor(path).map(Wanted::Value)
    }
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
