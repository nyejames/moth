//! Accumulate non-replacing cell effects back to the last replacement or entry.

use super::dispatch::{Certificate, DispatchFrontier};
use super::values::{FreshAnchors, NativeContext, publish_opaque};
use super::{DemandBuilder, Destination, Edit, IndexedPlace, InlineVec, Origin, Wanted};
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, CellPost, OpaqueDestination, OutputPort, Post,
};

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum CellTarget {
    Native(IndexedPlace),
    Dispatch(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum CellBase {
    Entry,
    Dispatch(usize),
    Native(usize),
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(in super::super) struct CellDemand {
    pub(super) target: CellTarget,
    base: CellBase,
    suffix: Vec<usize>,
    native_suffix: Vec<usize>,
}

impl CellDemand {
    pub(super) fn active(&self) -> bool {
        self.base == CellBase::Entry
    }

    pub(super) fn native_place(&self) -> Option<&IndexedPlace> {
        match &self.target {
            CellTarget::Native(place) if self.active() => Some(place),
            _ => None,
        }
    }

    pub(super) fn weak_native(
        uses: &mut InlineVec<Wanted>,
        column: usize,
        place: IndexedPlace,
        value: Wanted,
    ) -> Option<()> {
        let member = uses.len();
        match &mut uses[column] {
            Wanted::EntryCell(_) => {
                uses[column] = Wanted::CellSuffix(Box::new(Self {
                    target: CellTarget::Native(place),
                    base: CellBase::Entry,
                    suffix: Vec::new(),
                    native_suffix: vec![member],
                }));
            }
            Wanted::CellSuffix(demand) => {
                demand.native_suffix.push(member);
            }
            _ => return None,
        }
        uses.push(value);
        Some(())
    }

    pub(super) fn record(
        wanted: &Wanted,
        key: usize,
        mut certificate: &Certificate,
    ) -> Option<Wanted> {
        if let Certificate::Covered(edit, _) = certificate {
            certificate = edit;
        }
        let replaces = match certificate {
            Certificate::Cell(edit) => edit.replaces_predecessor(),
            Certificate::Fresh(_) => true,
            Certificate::Opaque(_) => false,
            _ => return None,
        };
        let mut demand = match wanted {
            Wanted::CellSuffix(demand) => demand.clone(),
            Wanted::EntryCell(_) | Wanted::DispatchEffect(_) if replaces => {
                return Some(Wanted::Source(Origin::Certified(key)));
            }
            Wanted::EntryCell(place) => Box::new(Self {
                target: CellTarget::Native(place.clone()),
                base: CellBase::Entry,
                suffix: Vec::new(),
                native_suffix: Vec::new(),
            }),
            Wanted::DispatchEffect(location) => Box::new(Self {
                target: CellTarget::Dispatch(*location),
                base: CellBase::Entry,
                suffix: Vec::new(),
                native_suffix: Vec::new(),
            }),
            _ => return None,
        };
        if replaces {
            demand.base = CellBase::Dispatch(key);
        } else if let Err(at) = demand.suffix.binary_search(&key) {
            // Weak alternatives form a set until a kill, even across a backedge.
            demand.suffix.insert(at, key);
        }
        Some(Wanted::CellSuffix(demand))
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(in super::super) struct CellOutput {
    base: Option<Origin>,
    suffix: Vec<usize>,
    native_suffix: Vec<Origin>,
}

pub(super) fn finish_cell_demand(uses: &mut InlineVec<Wanted>, column: usize) -> Option<()> {
    let preserve = Wanted::Source(Origin::Preserve);
    let Wanted::CellSuffix(demand) = std::mem::replace(&mut uses[column], preserve.clone()) else {
        return None;
    };
    let base = match demand.base {
        CellBase::Entry => None,
        CellBase::Dispatch(key) => Some(Origin::Certified(key)),
        CellBase::Native(member) => {
            let Wanted::Source(origin) = std::mem::replace(&mut uses[member], preserve) else {
                return None;
            };
            Some(origin)
        }
    };
    let native_suffix = demand
        .native_suffix
        .into_iter()
        .map(|member| {
            let Wanted::Source(origin) =
                std::mem::replace(&mut uses[member], Wanted::Source(Origin::Preserve))
            else {
                return None;
            };
            Some(origin)
        })
        .collect::<Option<_>>()?;
    uses[column] = Wanted::Source(Origin::CellSuffix(Box::new(CellOutput {
        base,
        suffix: demand.suffix,
        native_suffix,
    })));
    Some(())
}

impl DemandBuilder<'_, '_> {
    pub(super) fn native_cell_replacement(
        &self,
        place: &IndexedPlace,
        edit: Edit,
    ) -> Option<Wanted> {
        match edit {
            Edit::Set(input) => input.predecessor(&[]).map(Wanted::Value),
            Edit::Clear => Some(Wanted::Source(Origin::Clear(
                self.checker.local_types[&place.local],
            ))),
        }
    }

    pub(super) fn apply_cell_writer(
        &self,
        uses: &mut InlineVec<Wanted>,
        column: usize,
        edit: Edit,
    ) -> Option<()> {
        let member = uses.len();
        let Wanted::CellSuffix(demand) = &mut uses[column] else {
            return None;
        };
        let CellTarget::Native(place) = &demand.target else {
            return None;
        };
        let value = self.native_cell_replacement(place, edit)?;
        demand.base = CellBase::Native(member);
        uses.push(value);
        Some(())
    }

    pub(super) fn publish_exact_cell(
        &self,
        cell: &CellPort,
        origin: Origin,
        post: &mut Post,
    ) -> Option<()> {
        let value = match origin {
            Origin::Clear(ty) => {
                // An empty heap slot is absent; a cleared scalar is neutral.
                if super::super::is_heap(self.checker, ty).ok()? {
                    None
                } else {
                    Some(self.authored_exact_value(Origin::Independent, false)?)
                }
            }
            value => Some(self.authored_exact_value(value, false)?),
        };
        post.cells
            .push((cell.clone(), CellPost::Replace(vec![value])));
        Some(())
    }

    pub(super) fn publish_cell_suffix(
        &mut self,
        context: &mut NativeContext<'_>,
        cell: &CellPort,
        output: CellOutput,
        anchors: &mut FreshAnchors,
        post: &mut Post,
    ) -> Option<()> {
        let start = post.cells.len();
        if let Some(base) = output.base {
            let destination = Destination::Cell(cell.clone());
            if let Origin::Certified(key) = base {
                self.publish_certificate(
                    anchors,
                    post,
                    &destination,
                    context.dispatches.certificate(key),
                )?;
            } else if !self.publish_native_value(context, &destination, &base, anchors, post)? {
                self.publish_exact_cell(cell, base, post)?;
            }
        }
        // A fresh replacement can also publish its retained object's own cells.
        let mut target = post.cells[start..]
            .iter()
            .position(|(target, _)| target == cell)
            .map(|index| start + index);
        for key in output.suffix {
            append_suffix(context.dispatches, key, cell, post, &mut target)?;
        }
        for origin in output.native_suffix {
            let index = *target.get_or_insert_with(|| {
                let index = post.cells.len();
                post.cells
                    .push((cell.clone(), CellPost::WeakJoin(Vec::new())));
                index
            });
            let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = &mut post.cells[index].1;
            let value = match origin {
                Origin::Certified(key) => match context.dispatches.certificate(key) {
                    Certificate::Value(value) | Certificate::CutEntry(value) => value.clone(),
                    _ => return None,
                },
                origin => self.authored_exact_value(origin, false)?,
            };
            values.push(Some(value));
        }
        if let Some(index) = target {
            let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = &mut post.cells[index].1;
            values.sort_unstable();
            values.dedup();
        }
        Some(())
    }
}

fn append_suffix(
    dispatches: &DispatchFrontier,
    key: usize,
    cell: &CellPort,
    post: &mut Post,
    target: &mut Option<usize>,
) -> Option<()> {
    let mut certificate = dispatches.certificate(key);
    loop {
        match certificate {
            Certificate::Covered(edit, clause) => {
                let mut clause = clause.clone();
                clause.destination = OpaqueDestination::Location(OutputPort::Cell(cell.clone()));
                publish_opaque(post, clause);
                certificate = edit;
            }
            Certificate::Opaque(clause) => {
                let mut clause = clause.clone();
                clause.destination = OpaqueDestination::Location(OutputPort::Cell(cell.clone()));
                publish_opaque(post, clause);
                return Some(());
            }
            Certificate::Cell(CellPost::WeakJoin(values)) => {
                if let Some(index) = *target {
                    let (CellPost::Replace(existing) | CellPost::WeakJoin(existing)) =
                        &mut post.cells[index].1;
                    existing.extend_from_slice(values);
                } else {
                    *target = Some(post.cells.len());
                    post.cells
                        .push((cell.clone(), CellPost::WeakJoin(values.clone())));
                }
                return Some(());
            }
            _ => return None,
        }
    }
}
