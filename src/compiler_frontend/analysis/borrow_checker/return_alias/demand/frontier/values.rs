//! Publish writer origins using the boundary's portable anchor vocabulary.

mod fresh;

pub(super) use fresh::FreshAnchors;

use super::super::{ValuePredecessor, is_heap};
use super::{
    BoundaryWrites, Certificate, DemandBuilder, Destination, DispatchFrontier, Origin,
    ResultDemand, Wanted,
};
use super::{EntryObservations, and_reach, insert_condition};
use crate::compiler_frontend::analysis::borrow_checker::return_alias::export::extend_export_port;
use crate::compiler_frontend::analysis::borrow_checker::return_alias::index::IndexedSite;
use crate::compiler_frontend::analysis::borrow_checker::return_alias::support::visit_entry_identities;
use crate::compiler_frontend::analysis::borrow_checker::transfer::InlineVec;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::ids::{BlockId, HirValueId};
use crate::compiler_frontend::public_call_summary::{
    CallField, CallParameterPath, CallResultPath, typed,
};
use typed::{
    CellPort, CellPost, Coverage, EntryPort, ExportPort, FamilyPort, FamilyPost, ObjectRef,
    Occurrence, OpaqueClause, OpaqueDestination, OpaqueSource, OpaqueSources, OutputPort,
    PathAccess, Permission, PortId, Post, StorageKind, ValueRef, ValueSource,
    guard::{Guard, IdentityKind, Predicate, ProjectionCongruence},
    lane::{Lane, Product},
};

pub(super) struct NativeContext<'a> {
    pub(super) writes: &'a BoundaryWrites,
    pub(super) dispatches: &'a mut DispatchFrontier,
    pub(super) guard: &'a Guard,
}

impl DemandBuilder<'_, '_> {
    pub(super) fn qualify_result_access(
        &self,
        observed: &EntryObservations,
        condition: &Lane,
        post: Post,
        output: &mut std::collections::BTreeMap<Post, Lane>,
    ) -> Option<()> {
        let qualifying = |value: &ValueRef| {
            let ValueSource::Allocation(ObjectRef::Entry(port)) = value.source else {
                return None;
            };
            if value.access.restriction.is_some() {
                return None;
            }
            let EntryPort::Value { parameter, .. } = self.ports[port.0 as usize] else {
                return None;
            };
            let local = self.snapshot.function.params[parameter];
            (!self.transfer.mutable[self.transfer.local_indices[&local]]).then_some(port)
        };
        let sources: InlineVec<PortId> = post
            .results
            .iter()
            .filter_map(|(_, value)| qualifying(value))
            .collect();
        let relevant: InlineVec<_> = observed
            .identities
            .iter()
            .copied()
            .filter(|predicate| {
                matches!(predicate, Predicate::Equal(IdentityKind::Allocation, left, right)
                if sources.contains(left) || sources.contains(right))
            })
            .collect();
        if relevant.is_empty() {
            insert_condition(output, post, condition);
            return Some(());
        }
        let congruence = ProjectionCongruence::new(&self.ports);
        visit_entry_identities(
            &congruence,
            &relevant,
            &mut Vec::new(),
            &mut |literals, facts| {
                let guard = Guard::new(literals.iter().copied()).ok_or(())?;
                let reached = and_reach(condition, Lane::guarded(guard, Product::default()));
                if reached.has_compatible_reach(&self.ports, &congruence) {
                    let mut qualified = post.clone();
                    for (_, value) in &mut qualified.results {
                        if qualifying(value).is_some_and(|port| {
                            facts.allocation_members().any(|(member, _)| member == port)
                        }) {
                            value.access.restriction = Some(Permission::ReadOnly);
                        }
                    }
                    insert_condition(output, qualified, &reached);
                }
                Ok::<_, ()>(())
            },
        )
        .ok()
    }

    pub(super) fn publish_certificate(
        &self,
        anchors: &mut FreshAnchors,
        post: &mut Post,
        destination: &Destination,
        certificate: &Certificate,
    ) -> Option<()> {
        if let Certificate::Covered(edit, clause) = certificate {
            self.publish_certificate(anchors, post, destination, edit)?;
            return self.publish_certificate(
                anchors,
                post,
                destination,
                &Certificate::Opaque(clause.clone()),
            );
        }
        let destination = match destination {
            Destination::Binding(local) => {
                let formal = *self.parameter_indices.get(local)?;
                OutputPort::Binding(ObjectRef::Entry(
                    self.authored_port(EntryPort::Wrapper(formal))?,
                ))
            }
            _ => output(destination)?,
        };
        match certificate {
            Certificate::Value(value) => publish_value(post, destination, value.clone()),
            Certificate::CutEntry(value) => {
                let mut value = value.clone();
                if matches!(destination, OutputPort::Result(_)) {
                    // A raw result has no local binding restriction. A
                    // surviving occurrence can still prove one under its
                    // identity presentation (qualify_result_access).
                    value.access.restriction = None;
                }
                publish_value(post, destination, value)
            }
            Certificate::Fresh(proof) => {
                let anchor = self.export_anchor(&destination)?;
                let value = anchors.publish(proof, anchor, post)?;
                publish_value(post, destination, value)
            }
            Certificate::Covered(..) => unreachable!("covered edits are expanded first"),
            Certificate::Cell(edit) => {
                let OutputPort::Cell(cell) = destination else {
                    return None;
                };
                post.cells.push((cell, edit.clone()));
                Some(())
            }
            Certificate::Binding(edit) => {
                let OutputPort::Binding(binding) = destination else {
                    return None;
                };
                post.bindings.push((binding, edit.clone()));
                Some(())
            }
            Certificate::Family(..) => None,
            Certificate::Opaque(clause) => {
                let mut clause = clause.clone();
                clause.destination = OpaqueDestination::Location(destination);
                publish_opaque(post, clause);
                Some(())
            }
        }
    }

    pub(super) fn publish_native_value(
        &mut self,
        context: &mut NativeContext<'_>,
        destination: &Destination,
        origin: &Origin,
        anchors: &mut FreshAnchors,
        post: &mut Post,
    ) -> Option<bool> {
        let Origin::Value(site, value, path) = origin else {
            return Some(false);
        };
        let expression = self.checker.module.expressions.expression(*value);
        if !path.is_empty()
            || !is_heap(self.checker, expression.ty).ok()?
            || !expression.kind.is_aggregate_construction()
        {
            return Some(false);
        }
        let destination = output(destination)?;
        let anchor = self.export_anchor(&destination)?;
        let tree = self.native_tree(context, *site, *value)?;
        if self.checker.project_type(tree.ty).is_none() {
            let mut sources = OpaqueSources::default();
            tree.visit_sources(&mut sources.values);
            sources.values.sort_unstable();
            sources.values.dedup();
            publish_opaque(
                post,
                OpaqueClause {
                    destination: OpaqueDestination::Location(destination),
                    access: PathAccess::default(),
                    sources,
                },
            );
        } else {
            let recurring = self.transfer.recurring.contains(&BlockId(site.0));
            let key = (*site, *value);
            let value = if let Some(value) = anchors.native.get(&key) {
                value.clone()
            } else {
                let value = tree.publish(self, anchor, recurring, post)?;
                anchors.native.insert(key, value.clone());
                value
            };
            publish_value(post, destination, value)?;
        }
        Some(true)
    }

    fn export_anchor(&self, destination: &OutputPort) -> Option<ExportPort> {
        match destination {
            OutputPort::Result(slot) => Some(ExportPort::Result(CallResultPath {
                slot: *slot,
                path: Vec::new(),
            })),
            OutputPort::Cell(CellPort::Terminal(port)) => {
                let EntryPort::Terminal(index) = self.ports[port.0 as usize] else {
                    return None;
                };
                Some(ExportPort::Cell(CallParameterPath {
                    index,
                    path: Vec::new(),
                }))
            }
            OutputPort::Cell(CellPort::Edge(ObjectRef::Entry(holder), field)) => {
                let EntryPort::Value { parameter, path } = &self.ports[holder.0 as usize] else {
                    return None;
                };
                let mut path = path.to_vec();
                path.push(*field);
                Some(ExportPort::Cell(CallParameterPath {
                    index: *parameter,
                    path,
                }))
            }
            _ => None,
        }
    }

    fn native_tree(
        &mut self,
        context: &mut NativeContext<'_>,
        site: IndexedSite,
        value: HirValueId,
    ) -> Option<NativeTree> {
        let expression = self.checker.module.expressions.expression(value);
        let ty = expression.ty;
        if !expression.kind.is_aggregate_construction() {
            return None;
        }
        let mut children = InlineVec::Empty;
        self.visit_constructed_children(value, None, |_, field, value| {
            children.push((field, value))
        });
        let mut values = Vec::with_capacity(children.len());
        let mut trees = Vec::with_capacity(children.len());
        for (field, child) in children {
            let mut origins = InlineVec::Empty;
            self.visit_joint_writers(
                context.writes,
                context.dispatches,
                context.guard,
                site,
                InlineVec::One(Wanted::Value(ResultDemand::Value(child, Box::default()))),
                |_, mut uses| {
                    if let Some(Wanted::Source(origin)) = uses.pop()
                        && !origins.contains(&origin)
                    {
                        origins.push(origin);
                    }
                },
            )?;
            let [origin] = &*origins else {
                return None;
            };
            let child = if let Some(value) = self.authored_exact_value(origin.clone(), false) {
                values.push(value);
                NativeChild::Value
            } else if let Origin::Value(at, child, path) = origin
                && path.is_empty()
                && matches!(
                    self.value_predecessor(*child, path),
                    ValuePredecessor::Construction
                )
            {
                NativeChild::Tree(self.native_tree(context, *at, *child)?)
            } else {
                return None;
            };
            trees.push((field, child));
        }
        Some(NativeTree {
            ty,
            children: trees,
            values,
        })
    }
}

struct NativeTree {
    ty: TypeId,
    children: Vec<(CallField, NativeChild)>,
    values: Vec<ValueRef>,
}

enum NativeChild {
    Value,
    Tree(NativeTree),
}

impl NativeTree {
    fn visit_sources(&self, sources: &mut Vec<OpaqueSource>) {
        for value in &self.values {
            if let ValueSource::Allocation(ObjectRef::Entry(port)) = value.source {
                sources.push(OpaqueSource::Value(port));
            }
        }
        for (_, child) in &self.children {
            if let NativeChild::Tree(tree) = child {
                tree.visit_sources(sources);
            }
        }
    }

    fn publish(
        self,
        builder: &DemandBuilder<'_, '_>,
        anchor: ExportPort,
        recurring: bool,
        post: &mut Post,
    ) -> Option<ValueRef> {
        let identity = builder.checker.project_type(self.ty)?;
        let path = match &anchor {
            ExportPort::Result(path) => &path.path,
            ExportPort::Cell(path) | ExportPort::RetainedSlot(path) => &path.path,
            _ => return None,
        };
        let (object, witness) = if path.iter().any(|selector| selector.is_collapsed()) {
            (ObjectRef::RoutedFamily(anchor.clone(), identity), None)
        } else if recurring {
            (ObjectRef::Family(StorageKind::Allocation, identity), None)
        } else {
            (ObjectRef::Exact(anchor.clone()), Some(identity))
        };
        post.retained.push((object.clone(), witness));
        let mut values = self.values.into_iter();
        for (field, child) in self.children {
            let value = match child {
                NativeChild::Value => values.next()?,
                NativeChild::Tree(tree) => tree.publish(
                    builder,
                    extend_export_port(anchor.clone(), field),
                    recurring,
                    post,
                )?,
            };
            if field.is_collapsed() {
                let family = FamilyPort {
                    receiver: object.clone(),
                    selector: field,
                };
                let occurrence = if matches!(value.source, ValueSource::Allocation(_)) {
                    Occurrence::AtMostOnce
                } else {
                    Occurrence::MaybeMany
                };
                let member = (value, occurrence);
                if let Some((_, FamilyPost::ReplaceAll(members) | FamilyPost::Extend(members))) =
                    post.families
                        .iter_mut()
                        .find(|(target, _)| *target == family)
                {
                    if let Some((_, multiplicity)) =
                        members.iter_mut().find(|(value, _)| *value == member.0)
                    {
                        *multiplicity = Occurrence::MaybeMany;
                    } else {
                        members.push(member);
                        members.sort_unstable();
                    }
                } else {
                    let edit = if object.is_family() {
                        FamilyPost::Extend(vec![member])
                    } else {
                        FamilyPost::ReplaceAll(vec![member])
                    };
                    post.families.push((family, edit));
                }
            } else {
                post.cells.push((
                    CellPort::Edge(object.clone(), field),
                    CellPost::retained_contents(&object, vec![Some(value)]),
                ));
            }
        }
        Some(ValueRef {
            source: ValueSource::Allocation(object),
            access: PathAccess::default(),
            dependencies: Vec::new(),
        })
    }
}

fn output(destination: &Destination) -> Option<OutputPort> {
    match destination {
        Destination::Result(slot) => Some(OutputPort::Result(*slot)),
        Destination::Cell(cell) => Some(OutputPort::Cell(cell.clone())),
        Destination::Dispatch(output) => Some(output.clone()),
        _ => None,
    }
}

fn publish_value(post: &mut Post, destination: OutputPort, value: ValueRef) -> Option<()> {
    match destination {
        OutputPort::Result(slot) => post.results.push((slot, value)),
        OutputPort::Cell(cell) => post
            .cells
            .push((cell, CellPost::Replace(vec![Some(value)]))),
        _ => return None,
    }
    Some(())
}

pub(super) fn publish_opaque(post: &mut Post, clause: OpaqueClause) {
    match &mut post.coverage {
        Coverage::Complete => post.coverage = Coverage::Unresolved(vec![clause]),
        Coverage::Unresolved(clauses) => clauses.push(clause),
    }
}
