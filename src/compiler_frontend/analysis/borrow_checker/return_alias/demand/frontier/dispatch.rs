//! Rebase transport witnesses before adding them to the caller frontier.

use super::super::{join_selectors, outcome_slot};
use super::{DemandBuilder, InlineVec, Origin, ResultDemand, Wanted};
use crate::compiler_frontend::analysis::borrow_checker::return_alias::index::AuthoredEvidence;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::ids::HirValueId;
use crate::compiler_frontend::public_call_summary::CallField;
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, ObjectRef, ScalarSource, ValueRef, ValueSource, declaration::AllocationDeclaration,
    lane::Lane,
};
use rustc_hash::FxHashSet;

pub(super) enum DispatchEvidence {
    Unsupported,
    Pending,
    Resolved(Vec<InlineVec<Wanted>>),
}

pub(super) fn is_transport_only(declaration: &AllocationDeclaration, arm: usize) -> bool {
    declaration.permissions.is_empty()
        && declaration.executed_retention.is_empty()
        && declaration.boundary[arm]
            .iter()
            .flat_map(|component| &component.alternatives)
            .all(|witness| {
                let post = &witness.post;
                post.bindings.is_empty()
                    && post.cells.is_empty()
                    && post.families.is_empty()
                    && post.retained.is_empty()
                    && post.coverage.clauses().is_empty()
            })
}

type Replacements = InlineVec<(usize, Wanted)>;

impl DemandBuilder<'_, '_> {
    pub(super) fn substitute_dispatch(&mut self, uses: InlineVec<Wanted>) -> DispatchEvidence {
        let Some((site, position, error)) = uses.iter().find_map(|wanted| match wanted {
            Wanted::Source(Origin::Dispatch(site, position, slot, _)) => {
                Some((*site, *position, slot.is_none()))
            }
            _ => None,
        }) else {
            return DispatchEvidence::Resolved(vec![uses]);
        };
        let call = &self.snapshot.calls[position];
        let CallTarget::Local(provider) = call.target else {
            return DispatchEvidence::Unsupported;
        };
        count_index_work!(self.counts.writer_lookups += 1);
        let declaration = match self.callees.get(provider).map(|index| &index.authored) {
            Some(AuthoredEvidence::Supported(declaration)) => declaration,
            Some(AuthoredEvidence::Unsupported) => return DispatchEvidence::Unsupported,
            Some(AuthoredEvidence::Pending) | None => return DispatchEvidence::Pending,
        };
        let arm = usize::from(error);
        match &declaration.outcome_reach[arm] {
            Lane::Bottom => return DispatchEvidence::Pending,
            Lane::Returning(product) if product.components().is_empty() => {}
            _ => return DispatchEvidence::Unsupported,
        }
        if !is_transport_only(declaration, arm) {
            return DispatchEvidence::Unsupported;
        }

        let mut columns = InlineVec::Empty;
        for (index, wanted) in uses.iter().enumerate() {
            let Wanted::Source(Origin::Dispatch(writer, dispatch, slot, place)) = wanted else {
                continue;
            };
            if *dispatch != position
                || writer.operation != site.operation
                || writer.successor != site.successor
                || slot.is_none() != error
            {
                return DispatchEvidence::Unsupported;
            }
            let outcome = outcome_slot(*slot);
            let Some(&support) = declaration.result_supports.get(&outcome) else {
                return DispatchEvidence::Unsupported;
            };
            columns.push((support, index, outcome.1, place.path.as_ref()));
        }

        let mut groups = InlineVec::Empty;
        let mut remaining = columns.len();
        let mut pending = false;
        for component in &declaration.boundary[arm] {
            let selected: InlineVec<_> = columns
                .iter()
                .filter_map(|&(support, index, slot, tail)| {
                    component
                        .supports
                        .contains(&support)
                        .then_some((index, slot, tail))
                })
                .collect();
            remaining -= selected.len();
            let mut choices = InlineVec::Empty;
            let mut distinct = FxHashSet::default();
            for witness in &component.alternatives {
                count_index_work!(self.counts.joint_attempts += 1);
                match &witness.condition {
                    Lane::Bottom => continue,
                    Lane::Returning(product) if product.components().is_empty() => {}
                    _ => return DispatchEvidence::Unsupported,
                }
                if selected.is_empty() {
                    continue;
                }
                // Read all selected columns from this same witness. Neither
                // its ordinal nor its provider coordinates survive rebasing.
                let mut replacements = Replacements::Empty;
                for &(index, slot, tail) in &*selected {
                    let Ok(result) = witness
                        .post
                        .results
                        .binary_search_by_key(&slot, |&(slot, _)| slot)
                    else {
                        return DispatchEvidence::Unsupported;
                    };
                    let Some(wanted) = self.rebase_transport(
                        declaration,
                        call.args,
                        &witness.post.results[result].1,
                        tail,
                    ) else {
                        return DispatchEvidence::Unsupported;
                    };
                    replacements.push((index, wanted));
                }
                if component.alternatives.len() == 1 {
                    choices.push(replacements);
                } else {
                    distinct.insert(replacements);
                }
            }
            if !selected.is_empty() {
                if choices.is_empty() {
                    choices = distinct.into_iter().collect();
                }
                pending |= choices.is_empty();
                groups.push(choices);
            }
        }
        if remaining != 0 {
            return DispatchEvidence::Unsupported;
        }
        if pending {
            return DispatchEvidence::Pending;
        }

        // Only separate, explicitly factored provider components compose
        // independently. Unobserved components never add a dimension.
        let mut tuples = vec![uses];
        for group in groups {
            let width = tuples.len();
            count_index_work!(self.counts.joint_attempts += width * group.len());
            let mut choices = group.into_iter().peekable();
            while let Some(choice) = choices.next() {
                if choices.peek().is_some() {
                    for index in 0..width {
                        let mut tuple = tuples[index].clone();
                        install(&mut tuple, choice.clone());
                        tuples.push(tuple);
                    }
                } else {
                    for tuple in &mut tuples[..width - 1] {
                        install(tuple, choice.clone());
                    }
                    install(&mut tuples[width - 1], choice);
                }
            }
        }
        DispatchEvidence::Resolved(tuples)
    }

    fn rebase_transport(
        &mut self,
        declaration: &AllocationDeclaration,
        args: &[HirValueId],
        value: &ValueRef,
        tail: &[CallField],
    ) -> Option<Wanted> {
        if value.access.restriction.is_some()
            || value.access.derived_from.is_some()
            || !value.dependencies.is_empty()
        {
            return None;
        }
        let port = match &value.source {
            ValueSource::Allocation(ObjectRef::Entry(port)) => port,
            ValueSource::Scalar(ScalarSource::EntryValue(port)) if tail.is_empty() => port,
            ValueSource::Scalar(ScalarSource::Independent) if tail.is_empty() => {
                return Some(Wanted::Source(Origin::Independent));
            }
            _ => return None,
        };
        let EntryPort::Value { parameter, path } = declaration.ports.get(port.0 as usize)? else {
            return None;
        };
        let &actual = args.get(*parameter)?;
        let ty = self.checker.module.expressions.expression(actual).ty;
        let selectors = join_selectors(path, tail);
        (self.finite_prefix(ty, &selectors) == selectors.len())
            .then_some(Wanted::Value(ResultDemand::Value(actual, selectors)))
    }
}

fn install(tuple: &mut [Wanted], replacements: Replacements) {
    for (index, wanted) in replacements {
        tuple[index] = wanted;
    }
}
