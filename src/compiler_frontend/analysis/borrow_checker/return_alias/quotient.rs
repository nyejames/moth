//! Prove when a linear generated relay can omit physical allocation splits.
//!
//! The proof is against the installed provider row and the current HIR schedule.
//! It changes neither the indexed demand nor the symbolic presentation stream.

use super::index::{CallContinuation, CallRoute, SparseFunction};
use crate::compiler_frontend::analysis::borrow_checker::BorrowChecker;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::hir_side_table::CallOperandDispatch;
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, CellPost, Coverage, EntryPort, ObjectRef, Permission, PermissionTarget, PortId,
    SupportId, ValueRef, ValueSource,
    guard::{IdentityKind, Predicate},
    lane::Lane,
};
use crate::compiler_frontend::public_call_summary::{
    CallField, PublicCallMutationEffect, PublicCallParameterAccess,
};

impl SparseFunction {
    pub(super) fn generated_relay_candidate(&self) -> Option<&CallRoute> {
        let [call] = self.call_routes.as_ref() else {
            return None;
        };
        (matches!(call.target, CallTarget::Generated(_))
            && call.continuation == CallContinuation::Statement)
            .then_some(call)
    }
}

/// Only a single unstaged, result-free dispatch can reach the boundary
/// exporter without another operation observing the post-call state.
fn require_relay_dispatch(
    checker: &BorrowChecker<'_>,
    function: &HirFunction,
    index: &SparseFunction,
    support: SupportId,
    call: &CallRoute,
) -> Option<()> {
    let shape = function.return_contract.ordinary()?;
    let provider = checker
        .module
        .call_result_contracts
        .get(&call.target)?
        .ordinary()?;
    if !shape.success().is_empty()
        || shape.error().is_some()
        || !provider.success().is_empty()
        || provider.error().is_some()
    {
        return None;
    }
    let block = checker
        .block_by_id_or_error(function.entry, function.id)
        .ok()?;
    let [dispatch] = block.statements.as_slice() else {
        return None;
    };
    let HirStatementKind::Call { results, .. } = &dispatch.kind else {
        return None;
    };
    if !results.is_empty()
        || !matches!(block.terminator, HirTerminator::Return(values)
            if checker.module.expressions.values(values).is_empty())
        || index.linear.as_ref()?.calls.get(&support)?.as_ref() != [0]
        || index.transfer.blocks[&block.id].statements[0] != call.order
        || index
            .operations_by_support
            .get(&(support, block.id))?
            .as_ref()
            != [0]
        || checker
            .module
            .side_table
            .call_operands()
            .at_dispatch(CallOperandDispatch::Statement(dispatch.id))
            .is_some()
    {
        return None;
    }
    Some(())
}

/// Return the length of the old identity prefix that must still be seeded.
/// No new tests can be added and no old test can move across that boundary.
pub(super) fn relay_identity_prefix(
    checker: &BorrowChecker<'_>,
    function: &HirFunction,
    index: &SparseFunction,
    support: SupportId,
    call: &CallRoute,
    identities: &[Predicate],
) -> Option<usize> {
    let signature = checker.call_signatures().summary(&call.target)?;
    let facts = signature.return_alias.facts()?;
    if facts.error != Lane::Bottom || facts.permissions.is_empty() {
        return None;
    }
    require_relay_dispatch(checker, function, index, support, call)?;
    let parameters = &checker.public_call_summaries[&function.id].parameters;
    let access = |parameter: usize| parameters[parameter].access;
    let mutable = PublicCallParameterAccess::Mutable;
    let shared = PublicCallParameterAccess::Shared;
    if call.args.len() != signature.parameters.len() {
        return None;
    }
    let expressions = &checker.module.expressions;
    let mut mutable_count = 0;
    for (slot, (&arg, formal)) in call.args.iter().zip(&signature.parameters).enumerate() {
        let arg_access = match &expressions.expression(arg).kind {
            HirExpressionKind::Load(place) if place.projections.is_empty() => {
                let parameter = *index.transfer.parameters.get(&place.root)?;
                if call.args[..slot].iter().any(|&earlier| {
                    matches!(&expressions.expression(earlier).kind,
                        HirExpressionKind::Load(prior) if prior.root == place.root)
                }) {
                    return None;
                }
                access(parameter)
            }
            HirExpressionKind::FixedScalar(_)
            | HirExpressionKind::Bool(_)
            | HirExpressionKind::Char(_) => shared,
            _ => return None,
        };
        if arg_access != formal.access || formal.mutation != PublicCallMutationEffect::NoWrite {
            return None;
        }
        mutable_count += usize::from(arg_access == mutable);
    }
    let actual = |slot: usize| {
        let &arg = call.args.get(slot)?;
        if let HirExpressionKind::Load(place) = &expressions.expression(arg).kind {
            index.transfer.parameters.get(&place.root).copied()
        } else {
            None
        }
    };
    if !facts
        .may_retain
        .iter()
        .all(|&slot| actual(slot).is_some_and(|p| access(p) == shared))
    {
        return None;
    }

    let receiver = |port: PortId| match facts.ports.get(port.0 as usize)? {
        EntryPort::Value { parameter, path } if path.is_empty() => actual(*parameter),
        _ => None,
    };
    let edge = |holder, selector| {
        let parameter = receiver(holder)?;
        (access(parameter) == mutable && matches!(selector, CallField::Field(_)))
            .then_some((parameter, selector))
    };
    let mut fields = [None; 2];
    for (slot, port) in facts.ports.iter().enumerate() {
        match *port {
            EntryPort::Value { .. } => {
                receiver(PortId(slot as u32))?;
            }
            EntryPort::Edge(holder, selector) => {
                let field = edge(holder, selector)?;
                if fields
                    .iter()
                    .flatten()
                    .any(|&(parameter, _)| parameter == field.0)
                {
                    return None;
                }
                *fields.iter_mut().find(|entry| entry.is_none())? = Some(field);
            }
            _ => return None,
        }
    }
    if mutable_count != fields.iter().flatten().count() {
        return None;
    }

    // Only mutable holder identity can affect a target, its authority, or an
    // admitted observation. ProjectionCongruence propagates holder equality to
    // the incoming field, never the converse. All discarded tests concern only
    // separately named, unobserved shared inputs and old field payloads.
    let holder = |port: PortId| {
        matches!(&index.ports[port.0 as usize],
        EntryPort::Value { parameter, path } if path.is_empty() && access(*parameter) == mutable)
    };
    let mut prefix = 0;
    for (position, &identity) in identities.iter().enumerate() {
        let Predicate::Equal(IdentityKind::Allocation, left, right) = identity else {
            return None;
        };
        if holder(left) && holder(right) && position == 0 {
            prefix = 1;
            continue;
        }
        for port in [left, right] {
            let EntryPort::Value { parameter, path } = &index.ports[port.0 as usize] else {
                return None;
            };
            if !(access(*parameter) == shared && path.is_empty()
                || matches!(path.as_ref(), [selector] if fields.contains(&Some((*parameter, *selector)))))
            {
                return None;
            }
        }
    }
    // Consult only the retained equality, not a physically assigned source
    // identity. This covers both guard observation and ReplayEntry.facts.
    let holder_test = |predicate| {
        let Predicate::Equal(IdentityKind::Allocation, left, right) = predicate else {
            return false;
        };
        let root = |port| {
            index
                .ports
                .binary_search(&EntryPort::Value {
                    parameter: receiver(port)?,
                    path: Box::new([]),
                })
                .ok()
                .map(|port| PortId(port as u32))
        };
        root(left).zip(root(right)).is_some_and(|(left, right)| {
            prefix == 1
                && identities[0]
                    == Predicate::Equal(IdentityKind::Allocation, left.min(right), left.max(right))
        })
    };
    for requirement in &facts.permissions {
        let PermissionTarget::Cell(port) = requirement.target else {
            return None;
        };
        if requirement.prefix.is_some()
            || !matches!(facts.ports.get(port.0 as usize), Some(EntryPort::Edge(..)))
            || !requirement
                .guard
                .literals()
                .iter()
                .all(|&(test, _)| holder_test(test))
        {
            return None;
        }
    }

    // Transport one read-only occurrence per exact cell edit. Its formal view
    // survives even when its allocation equals the preimage or another source.
    // Multiple descriptors, dependencies and non-cell effects can observe that
    // equality, as can colliding destinations in a single complete post.
    let flat = |lane: &Lane, holders_apart| match lane {
        Lane::Bottom => true,
        Lane::Returning(product) => match product.components() {
            [] => true,
            [component] => component.alternatives.iter().all(|post| {
                post.coverage == Coverage::Complete
                    && post.bindings.is_empty()
                    && post.families.is_empty()
                    && post.results.is_empty()
                    && post.retained.is_empty()
                    && (holders_apart || post.cells.len() <= 1)
                    && post.cells.iter().all(|(target, edit)| {
                        let CellPort::Edge(ObjectRef::Entry(holder), selector) = target else {
                            return false;
                        };
                        let Some(field) = edge(*holder, *selector) else {
                            return false;
                        };
                        let CellPost::Replace(values) = edit else {
                            return false;
                        };
                        let [
                            Some(ValueRef {
                                source: ValueSource::Allocation(ObjectRef::Entry(source)),
                                access: path,
                                dependencies,
                            }),
                        ] = values.as_slice()
                        else {
                            return false;
                        };
                        fields.contains(&Some(field))
                            && path.restriction == Some(Permission::ReadOnly)
                            && path.derived_from.is_none()
                            && dependencies.is_empty()
                            && receiver(*source)
                                .is_some_and(|parameter| access(parameter) == shared)
                    })
            }),
            _ => false,
        },
        _ => false,
    };
    let outcomes_proved = match &facts.success {
        Lane::Decision(decision) => {
            let (predicate, no, yes) = decision.parts();
            holder_test(predicate) && flat(no, true) && flat(yes, false)
        }
        lane => flat(lane, prefix == 0 && fields[1].is_none()),
    };
    outcomes_proved.then_some(prefix)
}
