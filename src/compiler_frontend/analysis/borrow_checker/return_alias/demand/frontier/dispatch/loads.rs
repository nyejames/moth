//! Walk a post's loaded path through its edits before resuming predecessor demand.

use super::super::{IndexedPlace, InlineVec, Origin, ResultDemand, Wanted};
use super::effects::{clause_output, edited_locations};
use super::{Certificate, DemandBuilder, DispatchRoute, apply_transport};
use crate::compiler_frontend::instrumentation::AuthoredCounter;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::public_call_summary::{CallField, typed};
use typed::{
    BindingPost, CellPort, CellPost, EntryPort, FamilyPort, FamilyPost, ObjectRef, OutputPort,
    Permission, PortId, Post, RetainedRoute, ValueRef, ValueSource,
    guard::{GuardFacts, IdentityKind, Predicate, Role},
};

macro_rules! count_load_limit {
    ($reason:ident) => {
        #[cfg(feature = "benchmark_counters")]
        add_frontend_counter(FrontendCounter::$reason, 1)
    };
}

macro_rules! require_load_coordinate {
    ($route:ident, $coordinate:expr, $reason:ident) => {{
        let coordinate = $coordinate;
        #[cfg(feature = "benchmark_counters")]
        if coordinate.is_none() && $route.coordinates.missing.is_none() {
            count_load_limit!($reason);
        }
        coordinate?
    }};
}

enum Write<'a> {
    Cell(&'a CellPost),
    Family(&'a FamilyPost),
}

impl Write<'_> {
    fn replaces(&self) -> bool {
        match self {
            Self::Cell(write) => write.replaces_predecessor(),
            Self::Family(write) => write.replaces_predecessor(),
        }
    }

    fn values(&self) -> impl Iterator<Item = Option<&ValueRef>> {
        let (cells, members) = match *self {
            Self::Cell(CellPost::Replace(values) | CellPost::WeakJoin(values)) => {
                (values.as_slice(), &[][..])
            }
            Self::Family(FamilyPost::ReplaceAll(values) | FamilyPost::Extend(values)) => {
                (&[][..], values.as_slice())
            }
        };
        cells
            .iter()
            .map(Option::as_ref)
            .chain(members.iter().map(|(value, _)| Some(value)))
    }
}

pub(super) struct SelectedLoad<'place> {
    // Each coordinate is already in caller storage, after applying the
    // presentation's holder equality. Keep the suffix below that storage.
    storage: InlineVec<(OutputPort, &'place [CallField])>,
    pub(super) choices: InlineVec<Wanted>,
    pub(super) preserves_entry: bool,
}

impl SelectedLoad<'_> {
    pub(super) fn dispatch_result(choices: InlineVec<Wanted>) -> Self {
        Self {
            storage: InlineVec::Empty,
            choices,
            preserves_entry: false,
        }
    }

    pub(super) fn same_fixed_storage(&self, other: &Self) -> bool {
        !self.storage.is_empty()
            && self.storage == other.storage
            && self.storage.iter().all(|(location, tail)| {
                matches!(location, OutputPort::Cell(_))
                    && !tail.iter().any(|field| field.is_collapsed())
            })
    }
}

impl DemandBuilder<'_, '_> {
    pub(super) fn load_tail<'place>(
        &self,
        place: &'place IndexedPlace,
        output: &OutputPort,
    ) -> Option<&'place [CallField]> {
        let parameter = *self.parameter_indices.get(&place.local)?;
        let (holder, field) = match output {
            OutputPort::Cell(CellPort::Terminal(port))
                if self.ports[port.0 as usize] == EntryPort::Terminal(parameter) =>
            {
                return Some(&place.path);
            }
            OutputPort::Binding(ObjectRef::Entry(port))
                if self.ports[port.0 as usize] == EntryPort::Wrapper(parameter) =>
            {
                return Some(&place.path);
            }
            OutputPort::Cell(CellPort::Edge(ObjectRef::Entry(holder), field))
            | OutputPort::Family(FamilyPort {
                receiver: ObjectRef::Entry(holder),
                selector: field,
            }) => (*holder, *field),
            _ => return None,
        };
        let EntryPort::Value {
            parameter: holder,
            path,
        } = &self.ports[holder.0 as usize]
        else {
            return None;
        };
        if *holder != parameter {
            return None;
        }
        place
            .path
            .strip_prefix(path.as_ref())?
            .strip_prefix(&[field])
    }
}

impl DispatchRoute<'_, '_, '_, '_> {
    fn same_load_holder(
        &mut self,
        actual: typed::PortId,
        holder: typed::PortId,
        compare: impl FnOnce(&mut Self, Predicate) -> Option<bool>,
    ) -> Option<bool> {
        if actual == holder {
            return Some(true);
        }
        if self.builder.abi_excludes_equal_entries(
            &self.builder.ports[actual.0 as usize],
            &self.builder.ports[holder.0 as usize],
        ) {
            return Some(false);
        }
        compare(
            self,
            Predicate::Equal(
                IdentityKind::Allocation,
                actual.min(holder),
                actual.max(holder),
            ),
        )
    }

    fn selected_load_tail<'place>(
        &mut self,
        place: &'place IndexedPlace,
        output: &OutputPort,
        facts: &GuardFacts,
    ) -> Option<Option<&'place [CallField]>> {
        let (holder, selector) = match output {
            OutputPort::Cell(CellPort::Slot(ObjectRef::Entry(port))) => {
                let EntryPort::Wrapper(formal) = self.builder.ports[port.0 as usize] else {
                    return AuthoredCounter::DispatchLoadAddress.unsupported();
                };
                if self.builder.parameter_indices.get(&place.local) != Some(&formal) {
                    return Some(None);
                }
                return Some(
                    self.compare_load_address(facts, Predicate::Role(*port, Role::Slot))?
                        .then_some(place.path.as_ref()),
                );
            }
            OutputPort::Cell(CellPort::Edge(ObjectRef::Entry(holder), selector))
            | OutputPort::Family(FamilyPort {
                receiver: ObjectRef::Entry(holder),
                selector,
            }) => (*holder, *selector),
            _ => return Some(self.builder.load_tail(place, output)),
        };
        let holder_ty = self.port_type(holder)?;
        let dispatch = self.builder.snapshot.calls[self.position].site;
        let mut ty = self.builder.checker.local_types[&place.local];
        for (depth, &field) in place.path.iter().enumerate() {
            if field == selector && ty == holder_ty {
                let path = &place.path[..depth];
                let demand = ResultDemand::Place(IndexedPlace {
                    local: place.local,
                    path: path.into(),
                });
                let Some(value) = self.entry_actual(dispatch, demand) else {
                    return self.rejected(AuthoredCounter::DispatchLoadAddress);
                };
                let Some(actual) = super::entry_value_port(value.as_ref()) else {
                    return AuthoredCounter::DispatchLoadAddress.unsupported();
                };
                if self.same_load_holder(actual, holder, |route, predicate| {
                    route.compare_load_address(facts, predicate)
                })? {
                    return Some(Some(&place.path[depth + 1..]));
                }
            }
            ty = field.type_child(ty, self.builder.checker.type_environment)?;
        }
        Some(None)
    }

    pub(super) fn load<'place>(
        &mut self,
        post: &Post,
        place: &'place IndexedPlace,
        facts: &GuardFacts,
    ) -> Option<Option<SelectedLoad<'place>>> {
        let mut cuts = InlineVec::Empty;
        for clause in post.coverage.clauses() {
            if let Some(output) = self.output(&clause_output(&clause.destination)?)?
                && let Some(tail) = self.selected_load_tail(place, &output, facts)?
            {
                // A may-rebind can expose a dormant slot that has no value
                // in the caller's entry terminal coordinate.
                if matches!(output, OutputPort::Binding(_)) {
                    count_load_limit!(BorrowAuthoredLoadDormantOpaqueSlot);
                    return None;
                }
                cuts.push((output, tail, clause));
            }
        }
        for (wrapper, binding) in &post.bindings {
            if let Some(output) = self.output(&OutputPort::Binding(wrapper.clone()))?
                && let Some(tail) = self.selected_load_tail(place, &output, facts)?
            {
                let choices = self.load_binding(post, wrapper, binding, tail, facts)?;
                return Some(Some(SelectedLoad {
                    storage: InlineVec::One((output, tail)),
                    choices,
                    preserves_entry: false,
                }));
            }
        }

        let mut paths = InlineVec::Empty;
        for (cell, write) in &post.cells {
            if let Some(output) = self.output(&OutputPort::Cell(cell.clone()))?
                && let Some(tail) = self.selected_load_tail(place, &output, facts)?
            {
                paths.push((output, tail, Write::Cell(write)));
            }
        }
        for (family, write) in &post.families {
            if let Some(output) = self.output(&OutputPort::Family(family.clone()))?
                && let Some(tail) = self.selected_load_tail(place, &output, facts)?
            {
                paths.push((output, tail, Write::Family(write)));
            }
        }
        if paths.is_empty() && cuts.is_empty() {
            return Some(None);
        }
        // A new holder hides writes through its old child address. Start at
        // the deepest old address, then walk alternatives of each ancestor.
        paths.sort_by_key(|(_, tail, _)| tail.len());
        let mut storage = InlineVec::Empty;
        let mut choices = InlineVec::Empty;
        let mut replacing_tail = None;
        for (output, tail, write) in paths {
            if write.replaces() {
                choices = InlineVec::Empty;
                storage = InlineVec::Empty;
                replacing_tail = Some(tail.len());
            }
            storage.push((output, tail));
            for value in write.values() {
                let choice = match value {
                    Some(value) => self.load_value(post, value, tail, facts)?,
                    None => Wanted::Source(Origin::Infeasible),
                };
                if !choices.contains(&choice) {
                    choices.push(choice);
                }
            }
        }
        for (output, tail, clause) in cuts {
            if replacing_tail.is_none_or(|replacement| tail.len() >= replacement) {
                storage.push((output, tail));
                let ty = place.path.iter().try_fold(
                    self.builder.checker.local_types[&place.local],
                    |ty, field| field.type_child(ty, self.builder.checker.type_environment),
                )?;
                for choice in self.opaque_load(clause, ty, false)? {
                    if !choices.contains(&choice) {
                        choices.push(choice);
                    }
                }
            }
        }
        let preserves_entry = replacing_tail.is_none();
        if choices.is_empty() && !preserves_entry {
            choices.push(Wanted::Source(Origin::Infeasible));
        }
        Some(Some(SelectedLoad {
            storage,
            choices,
            preserves_entry,
        }))
    }

    fn load_binding(
        &mut self,
        post: &Post,
        wrapper: &ObjectRef,
        binding: &BindingPost,
        tail: &[CallField],
        facts: &GuardFacts,
    ) -> Option<InlineVec<Wanted>> {
        let (mut place, route) = match binding {
            BindingPost::OwnSlot => {
                let Some((_, CellPost::Replace(values))) = post
                    .cells
                    .iter()
                    .find(|(cell, _)| matches!(cell, CellPort::Slot(target) if target == wrapper))
                else {
                    count_load_limit!(BorrowAuthoredLoadDormantOwnSlot);
                    return None;
                };
                return values
                    .iter()
                    .map(|value| match value {
                        Some(value) => self.load_value(post, value, tail, facts),
                        None => Some(Wanted::Source(Origin::Infeasible)),
                    })
                    .collect();
            }
            BindingPost::Link(object, route) => {
                let target = require_load_coordinate!(
                    self,
                    self.object(object),
                    BorrowAuthoredLoadUnmappedBindingLink
                );
                let source = match target {
                    ObjectRef::Entry(source) => self.builder.binding_alias_place(source),
                    _ => None,
                };
                (
                    require_load_coordinate!(self, source, BorrowAuthoredLoadUnmappedBindingLink),
                    route,
                )
            }
            BindingPost::Projected(cell, route) => {
                let cell = require_load_coordinate!(
                    self,
                    self.cell(cell),
                    BorrowAuthoredLoadUnmappedBindingProjection
                );
                let source = require_load_coordinate!(
                    self,
                    self.builder.binding_alias_cell(&cell),
                    BorrowAuthoredLoadUnmappedBindingProjection
                );
                (source, route)
            }
        };
        place.path = super::join_selectors(&place.path, tail);
        let projected = matches!(binding, BindingPost::Projected(..));
        for output in edited_locations(post) {
            let output = output?;
            if matches!(&output, OutputPort::Binding(target) if target != wrapper) && !projected {
                // A live link can reach another wrapper before its terminal.
                count_load_limit!(BorrowAuthoredLoadMutatedBinding);
                return None;
            }
            if projected && matches!(output, OutputPort::Binding(_)) {
                // A projection keeps its captured cell when a wrapper is rebound.
                continue;
            }
            let Some(output) = self.output(&output)? else {
                continue;
            };
            let affected = self
                .selected_load_tail(&place, &output, facts)?
                .is_some_and(|suffix| !projected || suffix.len() <= tail.len());
            if affected {
                // The predecessor read cannot prove a location whose
                // contents are changed by the same post.
                count_load_limit!(BorrowAuthoredLoadMutatedBinding);
                return None;
            }
        }
        let at = self.builder.snapshot.calls[self.position].site;
        let mut value = self
            .entry_actual(at, ResultDemand::Place(place))?
            .into_owned();
        let RetainedRoute {
            mut access,
            mut dependencies,
        } = route.clone();
        self.access(&mut access)?;
        self.loans(&mut dependencies)?;
        if access.restriction == Some(Permission::Writable)
            || matches!(value.source, ValueSource::Scalar(_))
        {
            access.restriction = None;
        }
        apply_transport(&mut value, &access, &dependencies);
        Some(InlineVec::One(
            self.frontier.intern(Certificate::Value(value)),
        ))
    }

    /// If a post edits storage below an entry allocation, its captured
    /// operand cannot prove the value loaded after publication.
    pub(super) fn edits_captured_descendant(
        &mut self,
        post: &Post,
        port: PortId,
        tail: &[CallField],
        mut compare: impl FnMut(&mut Self, Predicate) -> Option<bool>,
    ) -> Option<bool> {
        for output in edited_locations(post) {
            let output = output?;
            if !matches!(
                output,
                OutputPort::Cell(CellPort::Terminal(_) | CellPort::Edge(..))
                    | OutputPort::Family(_)
            ) {
                continue;
            }
            let Some(output) = self.output(&output)? else {
                continue;
            };
            let (edited, selector) = match output {
                OutputPort::Cell(CellPort::Edge(ObjectRef::Entry(edited), selector))
                | OutputPort::Family(FamilyPort {
                    receiver: ObjectRef::Entry(edited),
                    selector,
                }) => (edited, selector),
                _ => continue,
            };
            if !tail.contains(&selector) {
                continue;
            }
            let captured = self.value_operand(port)?;
            let holder = require_load_coordinate!(
                self,
                super::entry_value_port(captured.as_ref()),
                BorrowAuthoredLoadUnmappedReplacement
            );
            let edited_ty = self.port_type(edited)?;
            let mut ty = self.port_type(holder)?;
            for (depth, &field) in tail.iter().enumerate() {
                if field == selector && ty == edited_ty {
                    let actual = if depth == 0 {
                        holder
                    } else {
                        let operand = self.projected_operand(port, &tail[..depth])?;
                        let Some(actual) = super::entry_value_port(operand.as_ref()) else {
                            return AuthoredCounter::DispatchLoadAddress.unsupported();
                        };
                        actual
                    };
                    if self.same_load_holder(actual, edited, &mut compare)? {
                        return Some(true);
                    }
                }
                ty = field.type_child(ty, self.builder.checker.type_environment)?;
            }
        }
        Some(false)
    }

    fn load_value(
        &mut self,
        post: &Post,
        value: &ValueRef,
        tail: &[CallField],
        facts: &GuardFacts,
    ) -> Option<Wanted> {
        let value = match (&value.source, tail) {
            (ValueSource::Allocation(object), _) if !matches!(object, ObjectRef::Entry(_)) => {
                let Some(proof) = self.fresh(post, value, tail) else {
                    #[cfg(feature = "benchmark_counters")]
                    if self.coordinates.missing.is_none() {
                        count_load_limit!(BorrowAuthoredLoadUnprovedRetained);
                    }
                    return None;
                };
                return Some(self.frontier.intern(Certificate::Fresh(proof)));
            }
            (_, []) => self.value(value.clone())?,
            (ValueSource::Allocation(ObjectRef::Entry(port)), _) => {
                if self.edits_captured_descendant(post, *port, tail, |route, predicate| {
                    route.compare_load_address(facts, predicate)
                })? {
                    count_load_limit!(BorrowAuthoredLoadMutatedReplacement);
                    return None;
                }
                let mut projected = self.projected_operand(*port, tail)?.into_owned();
                let mut access = value.access.clone();
                self.access(&mut access)?;
                if matches!(projected.source, ValueSource::Scalar(_)) {
                    access.restriction = None;
                }
                let mut dependencies = value.dependencies.clone();
                self.loans(&mut dependencies)?;
                apply_transport(&mut projected, &access, &dependencies);
                projected
            }
            _ => {
                count_load_limit!(BorrowAuthoredLoadInvalidScalarProjection);
                return None;
            }
        };
        // The store's capture names the source and its loans. A raw result
        // does not inherit the source binding's restriction; publication
        // qualifies the result again under the observable identity guard.
        Some(self.frontier.intern(Certificate::CutEntry(value)))
    }
}
