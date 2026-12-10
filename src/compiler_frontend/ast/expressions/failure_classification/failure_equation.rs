//! Detached conditions for one typed body's escaping failure.
//!
//! The authored classifier supplies the producer and protection facts. This module combines them
//! with control-flow reachability while the typed body is available.

use super::{CollectedDeferredCustomCatchCheck, ImplicitFailureContributor, ImplicitFailureSource};
use crate::compiler_frontend::ast::ast_nodes::AstNode;
use crate::compiler_frontend::ast::const_values::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::{ExprId, ExpressionStore};
use crate::compiler_frontend::ast::statements::control_flow_exits::{
    ControlFlowExitScratch, ControlFlowPaths, StaticIfArm, StaticIfSelections, StaticIfSite,
    analyze_control_flow_exits_in_scratch, statement_exits,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::collections::HashMap;
#[cfg(test)]
use std::convert::Infallible;
use std::hash::Hash;

pub(crate) struct AuthoredFailureEquation {
    pub(super) predicates: Vec<PredicateNode>,
    pub(super) escape: EquationPredicate,
    /// A typed ordinary return contract with no error slot leaves room for private inference.
    pub(crate) has_ordinary_no_error_return: bool,
    pub(crate) inactive_catches: Vec<InactiveDeferredCatch>,
    pub(crate) inactive_assertions: Vec<InactiveAssertionMessage>,
}

/// An authored check and the static arms needed to make that occurrence selected.
pub(crate) struct InactiveDeferredCatch {
    pub(crate) ancestry: Box<[StaticIfArm]>,
    pub(crate) check: CollectedDeferredCustomCatchCheck,
    pub(super) candidate_predicates: Vec<EquationPredicate>,
}

pub(crate) struct InactiveAssertionMessage {
    pub(crate) ancestry: Box<[StaticIfArm]>,
    pub(crate) contributors: Vec<ImplicitFailureContributor>,
    pub(super) candidate_predicates: Vec<EquationPredicate>,
}

impl AuthoredFailureEquation {
    /// Only leaves reachable from a failure summary or a retained validation root need binding.
    pub(crate) fn demanded_paths(&self) -> FxHashSet<PathId> {
        let mut paths = FxHashSet::default();
        let mut seen = FxHashSet::default();
        let mut pending = vec![self.escape];
        pending.extend(
            self.inactive_catches
                .iter()
                .flat_map(|check| check.candidate_predicates.iter().copied()),
        );
        pending.extend(
            self.inactive_assertions
                .iter()
                .flat_map(|check| check.candidate_predicates.iter().copied()),
        );
        while let Some(predicate) = pending.pop() {
            let EquationPredicate::Node(index) = predicate else {
                continue;
            };
            if !seen.insert(index) {
                continue;
            }
            match self.predicates[index] {
                PredicateNode::Call { target, .. } => {
                    paths.insert(target);
                }
                PredicateNode::StaticArm { .. } => {}
                PredicateNode::Either(left, right) | PredicateNode::Through(left, right) => {
                    pending.extend([left, right]);
                }
            }
        }
        paths
    }

    /// Exhaustive local oracle for focused AST tests after fixing one choice world.
    #[cfg(test)]
    pub(crate) fn evaluate_for_test(
        &self,
        ancestry: &[StaticIfArm],
        mut call_failure: impl FnMut(PathId) -> bool,
    ) -> (bool, Vec<Vec<bool>>, Vec<Vec<bool>>) {
        let mut evaluation =
            self.evaluator(ancestry, |path, _| Ok::<_, Infallible>(call_failure(path)));
        let escapes = evaluation.escape().unwrap();
        let catches = self
            .inactive_catches
            .iter()
            .enumerate()
            .map(|(catch_index, catch)| {
                (0..catch.candidate_predicates.len())
                    .map(|candidate_index| {
                        evaluation
                            .catch_candidate(catch_index, candidate_index)
                            .unwrap()
                            .unwrap()
                    })
                    .collect()
            })
            .collect();
        let assertions = self
            .inactive_assertions
            .iter()
            .enumerate()
            .map(|(message_index, message)| {
                (0..message.candidate_predicates.len())
                    .map(|candidate_index| {
                        evaluation
                            .assertion_candidate(message_index, candidate_index)
                            .unwrap()
                            .unwrap()
                    })
                    .collect()
            })
            .collect();
        (escapes, catches, assertions)
    }

    /// Observe one consistent assignment in this owner's world. The lookup sees the first
    /// visited occurrence for each demanded path, including its original span when authored.
    pub(crate) fn evaluator<'equation, Lookup>(
        &'equation self,
        ancestry: &'equation [StaticIfArm],
        lookup: Lookup,
    ) -> AuthoredFailureEvaluation<'equation, Lookup> {
        AuthoredFailureEvaluation {
            equation: self,
            evaluation: FailurePredicateEvaluation::new(&self.predicates, ancestry),
            lookup,
        }
    }
}

pub(crate) struct AuthoredFailureEvaluation<'equation, Lookup> {
    equation: &'equation AuthoredFailureEquation,
    evaluation: FailurePredicateEvaluation<'equation, PathId>,
    lookup: Lookup,
}

/// One stable assignment of call failure facts. A changed assignment starts a new evaluation.
pub(crate) struct FailurePredicateEvaluation<'graph, Target> {
    predicates: &'graph [PredicateNode<Target>],
    ancestry: &'graph [StaticIfArm],
    evaluated: FxHashMap<usize, bool>,
    calls: FxHashMap<&'graph Target, bool>,
    steps: Vec<EvaluationStep>,
}

enum EvaluationStep {
    Visit(EquationPredicate),
    AfterFirst {
        node: usize,
        short_circuit_on: bool,
        second: EquationPredicate,
    },
    Store(usize),
}

impl<Lookup, Failure> AuthoredFailureEvaluation<'_, Lookup>
where
    Lookup: FnMut(PathId, Option<SourceSpan>) -> Result<bool, Failure>,
{
    pub(crate) fn escape(&mut self) -> Result<bool, Failure> {
        self.evaluate(self.equation.escape)
    }

    pub(crate) fn catch_candidate(
        &mut self,
        catch: usize,
        candidate: usize,
    ) -> Result<Option<bool>, Failure> {
        let predicate = self
            .equation
            .inactive_catches
            .get(catch)
            .and_then(|check| check.candidate_predicates.get(candidate))
            .copied();
        predicate
            .map(|predicate| self.evaluate(predicate))
            .transpose()
    }

    pub(crate) fn assertion_candidate(
        &mut self,
        message: usize,
        candidate: usize,
    ) -> Result<Option<bool>, Failure> {
        let predicate = self
            .equation
            .inactive_assertions
            .get(message)
            .and_then(|check| check.candidate_predicates.get(candidate))
            .copied();
        predicate
            .map(|predicate| self.evaluate(predicate))
            .transpose()
    }

    fn evaluate(&mut self, predicate: EquationPredicate) -> Result<bool, Failure> {
        self.evaluation
            .evaluate(predicate, |target, span| (self.lookup)(*target, span))
    }
}

impl<'graph, Target: Eq + Hash> FailurePredicateEvaluation<'graph, Target> {
    pub(crate) fn new(
        predicates: &'graph [PredicateNode<Target>],
        ancestry: &'graph [StaticIfArm],
    ) -> Self {
        Self {
            predicates,
            ancestry,
            evaluated: FxHashMap::default(),
            calls: FxHashMap::default(),
            steps: Vec::new(),
        }
    }

    pub(crate) fn evaluate<Failure>(
        &mut self,
        predicate: EquationPredicate,
        mut lookup: impl FnMut(&Target, Option<SourceSpan>) -> Result<bool, Failure>,
    ) -> Result<bool, Failure> {
        use EvaluationStep::{AfterFirst, Store, Visit};
        self.steps.clear();
        self.steps.push(Visit(predicate));
        let mut value = false;
        while let Some(step) = self.steps.pop() {
            match step {
                Visit(EquationPredicate::Never) => value = false,
                Visit(EquationPredicate::Always) => value = true,
                Visit(EquationPredicate::Node(index)) => {
                    if let Some(&cached) = self.evaluated.get(&index) {
                        value = cached;
                        continue;
                    }
                    match &self.predicates[index] {
                        PredicateNode::Call { target, span } => {
                            value = match self.calls.get(target) {
                                Some(&cached) => cached,
                                None => {
                                    let demanded = lookup(target, *span)?;
                                    self.calls.insert(target, demanded);
                                    demanded
                                }
                            };
                        }
                        PredicateNode::StaticArm { arm, selected_then } => {
                            let chosen = self
                                .ancestry
                                .iter()
                                .find(|entry| entry.site == arm.site)
                                .map_or(*selected_then, |entry| entry.then_branch);
                            value = chosen == arm.then_branch;
                        }
                        PredicateNode::Either(first, second)
                        | PredicateNode::Through(first, second) => {
                            self.steps.push(AfterFirst {
                                node: index,
                                short_circuit_on: matches!(
                                    self.predicates[index],
                                    PredicateNode::Either(..)
                                ),
                                second: *second,
                            });
                            self.steps.push(Visit(*first));
                            continue;
                        }
                    }
                    self.evaluated.insert(index, value);
                }
                AfterFirst {
                    node,
                    short_circuit_on,
                    second,
                } => {
                    if value == short_circuit_on {
                        self.evaluated.insert(node, value);
                    } else {
                        // The first operand is neutral. The second is now both needed and decisive.
                        self.steps.push(Store(node));
                        self.steps.push(Visit(second));
                    }
                }
                Store(index) => {
                    self.evaluated.insert(index, value);
                }
            }
        }
        Ok(value)
    }
}

/// Leaves are provisional call bits. Once supplied, every gate is positive and can only widen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EquationPredicate {
    Never,
    Always,
    Node(usize),
}

#[derive(Clone, Debug)]
pub(crate) enum PredicateNode<Target = PathId> {
    Call {
        target: Target,
        span: Option<SourceSpan>,
    },
    StaticArm {
        arm: StaticIfArm,
        selected_then: bool,
    },
    Either(EquationPredicate, EquationPredicate),
    Through(EquationPredicate, EquationPredicate),
}

/// Mark each predicate needed by the supplied roots, including their call leaves.
pub(crate) fn predicate_reachability<Target>(
    nodes: &[PredicateNode<Target>],
    roots: impl IntoIterator<Item = EquationPredicate>,
) -> Vec<bool> {
    let mut retained = vec![false; nodes.len()];
    let mark = |condition, retained: &mut [bool]| {
        if let EquationPredicate::Node(index) = condition {
            retained[index] = true;
        }
    };
    for root in roots {
        mark(root, &mut retained);
    }
    // A node can only reference nodes already appended by the builder.
    for (index, node) in nodes.iter().enumerate().rev() {
        if retained[index]
            && let PredicateNode::Either(left, right) | PredicateNode::Through(left, right) = node
        {
            mark(*left, &mut retained);
            mark(*right, &mut retained);
        }
    }
    retained
}

/// Drop scratch predicates that did not become executable or diagnostic roots.
pub(super) fn retain_predicates<'predicate>(
    nodes: Vec<PredicateNode>,
    roots: impl Iterator<Item = &'predicate mut EquationPredicate>,
) -> Vec<PredicateNode> {
    if nodes.is_empty() {
        return nodes;
    }
    fn remap(condition: &mut EquationPredicate, indices: &[usize]) {
        if let EquationPredicate::Node(index) = condition {
            *index = indices[*index];
        }
    }
    let roots = roots.collect::<Vec<_>>();
    let retained = predicate_reachability(&nodes, roots.iter().map(|root| **root));
    let mut indices = vec![0; nodes.len()];
    let mut compact = Vec::with_capacity(retained.iter().filter(|&&used| used).count());
    for ((index, mut node), used) in nodes.into_iter().enumerate().zip(retained) {
        if !used {
            continue;
        }
        if let PredicateNode::Either(left, right) | PredicateNode::Through(left, right) = &mut node
        {
            remap(left, &indices);
            remap(right, &indices);
        }
        indices[index] = compact.len();
        compact.push(node);
    }
    for root in roots {
        remap(root, &indices);
    }
    compact
}

#[derive(Default)]
pub(super) struct FailurePredicates {
    nodes: Vec<PredicateNode>,
    choice_predicates: HashMap<StaticIfSite, (EquationPredicate, EquationPredicate)>,
}

impl FailurePredicates {
    pub(super) fn detach(self) -> Vec<PredicateNode> {
        self.nodes
    }

    fn append(&mut self, node: PredicateNode) -> EquationPredicate {
        let index = self.nodes.len();
        self.nodes.push(node);
        EquationPredicate::Node(index)
    }

    fn static_if(
        &mut self,
        selections: &StaticIfSelections,
        site: StaticIfSite,
    ) -> Option<(EquationPredicate, EquationPredicate)> {
        if let Some(arms) = self.choice_predicates.get(&site) {
            return Some(*arms);
        }
        let selected_then = *selections.get(&site)?;
        let arm = |then_branch| PredicateNode::StaticArm {
            arm: StaticIfArm { site, then_branch },
            selected_then,
        };
        let arms = (self.append(arm(true)), self.append(arm(false)));
        self.choice_predicates.insert(site, arms);
        Some(arms)
    }

    fn either(&mut self, left: EquationPredicate, right: EquationPredicate) -> EquationPredicate {
        use EquationPredicate::{Always, Never};
        match (left, right) {
            (Always, _) | (_, Always) => Always,
            (Never, other) | (other, Never) => other,
            _ if left == right => left,
            _ => self.append(PredicateNode::Either(left, right)),
        }
    }

    fn through(
        &mut self,
        before: EquationPredicate,
        after: EquationPredicate,
    ) -> EquationPredicate {
        use EquationPredicate::{Always, Never};
        match (before, after) {
            (Never, _) | (_, Never) => Never,
            (Always, other) | (other, Always) => other,
            _ if before == after => before,
            _ => self.append(PredicateNode::Through(before, after)),
        }
    }
}

pub(super) struct EquationProjection<'a> {
    pub(super) escape: EquationPredicate,
    pub(super) reached: EquationPredicate,
    pub(super) inactive_catches: Vec<InactiveDeferredCatch>,
    pub(super) inactive_assertions: Vec<InactiveAssertionMessage>,
    pub(super) candidate_predicates: Vec<EquationPredicate>,
    ancestry: Vec<StaticIfArm>,
    exit_scratch: ControlFlowExitScratch<EquationExitPaths<'a>>,
    predicates: &'a RefCell<FailurePredicates>,
    handler_routes: &'a RefCell<HashMap<ExprId, EquationPredicate>>,
    selections: &'a StaticIfSelections,
}

impl<'a> EquationProjection<'a> {
    pub(super) fn new(
        predicates: &'a RefCell<FailurePredicates>,
        handler_routes: &'a RefCell<HashMap<ExprId, EquationPredicate>>,
        selections: &'a StaticIfSelections,
    ) -> Self {
        Self {
            escape: EquationPredicate::Never,
            reached: EquationPredicate::Always,
            inactive_catches: Vec::new(),
            inactive_assertions: Vec::new(),
            candidate_predicates: Vec::new(),
            ancestry: Vec::new(),
            exit_scratch: ControlFlowExitScratch::with_paths(EquationExitPaths {
                predicates,
                handler_routes,
                selections,
                missing_route: None,
            }),
            predicates,
            handler_routes,
            selections,
        }
    }

    /// A protection query starts at its own expression root, independent of the enclosing gate.
    pub(super) fn for_protected_expression(&self) -> Self {
        Self::new(self.predicates, self.handler_routes, self.selections)
    }

    pub(super) fn record_contributor(&mut self, contributor: &ImplicitFailureContributor) {
        let predicate = match contributor.source {
            ImplicitFailureSource::PrivateCall(path) => {
                self.predicates.borrow_mut().append(PredicateNode::Call {
                    target: path,
                    span: contributor.span,
                })
            }
            ImplicitFailureSource::NumericOperation
            | ImplicitFailureSource::CompoundWriteBack { .. }
                if contributor.codes.is_empty() =>
            {
                EquationPredicate::Never
            }
            _ => EquationPredicate::Always,
        };
        self.record(predicate);
    }

    pub(super) fn record_candidate(&mut self, path: PathId, span: Option<SourceSpan>) {
        let condition = self.condition_call(path, span);
        self.candidate_predicates.push(condition);
    }

    fn condition_call(&mut self, path: PathId, span: Option<SourceSpan>) -> EquationPredicate {
        let mut predicates = self.predicates.borrow_mut();
        let call = predicates.append(PredicateNode::Call { target: path, span });
        predicates.through(self.reached, call)
    }

    pub(super) fn record(&mut self, predicate: EquationPredicate) {
        let mut predicates = self.predicates.borrow_mut();
        let reachable = predicates.through(self.reached, predicate);
        self.escape = predicates.either(self.escape, reachable);
    }

    pub(super) fn enter(&mut self, predicate: EquationPredicate) {
        self.reached = self
            .predicates
            .borrow_mut()
            .through(self.reached, predicate);
    }

    pub(super) fn set_handler_route(&self, protected: ExprId, predicate: EquationPredicate) {
        self.handler_routes
            .borrow_mut()
            .insert(protected, predicate);
    }

    pub(super) fn enter_static_arm(&mut self, arm: StaticIfArm) -> Option<EquationPredicate> {
        let (then_arm, else_arm) = self
            .predicates
            .borrow_mut()
            .static_if(self.selections, arm.site)?;
        let previous = self.reached;
        self.ancestry.push(arm);
        self.enter(if arm.then_branch { then_arm } else { else_arm });
        Some(previous)
    }

    pub(super) fn leave_static_arm(&mut self, previous: EquationPredicate) {
        self.ancestry.pop();
        self.reached = previous;
    }

    pub(super) fn discarded_ancestry(&self) -> Option<Box<[StaticIfArm]>> {
        self.ancestry
            .iter()
            .any(|arm| self.selections.get(&arm.site) != Some(&arm.then_branch))
            .then(|| self.ancestry.clone().into_boxed_slice())
    }

    pub(super) fn statement_fallthrough(
        &mut self,
        statement: &AstNode,
        expressions: &ExpressionStore,
        constants: Option<&ConstValueStore>,
    ) -> Result<EquationPredicate, InfrastructureFailure> {
        let exits = statement_exits(statement, expressions, constants, &mut self.exit_scratch);
        self.check_handler_routes()?;
        Ok(exits.can_fall_through)
    }

    pub(super) fn ordinal_update_reachability(
        &mut self,
        body: &[AstNode],
        expressions: &ExpressionStore,
        constants: Option<&ConstValueStore>,
    ) -> Result<EquationPredicate, InfrastructureFailure> {
        let exits = analyze_control_flow_exits_in_scratch(
            body,
            expressions,
            constants,
            &mut self.exit_scratch,
        );
        self.check_handler_routes()?;
        Ok(self
            .predicates
            .borrow_mut()
            .either(exits.can_fall_through, exits.continues_current_loop))
    }

    fn check_handler_routes(&mut self) -> Result<(), InfrastructureFailure> {
        if let Some(protected) = self.exit_scratch.paths_mut().missing_route.take() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("authored failure projection has no handler route for {protected:?}"),
            ));
        }
        Ok(())
    }
}

struct EquationExitPaths<'a> {
    predicates: &'a RefCell<FailurePredicates>,
    handler_routes: &'a RefCell<HashMap<ExprId, EquationPredicate>>,
    selections: &'a StaticIfSelections,
    missing_route: Option<ExprId>,
}

impl ControlFlowPaths for EquationExitPaths<'_> {
    type Condition = EquationPredicate;

    const POSSIBLE: EquationPredicate = EquationPredicate::Always;
    const IMPOSSIBLE: EquationPredicate = EquationPredicate::Never;

    fn either(&mut self, left: EquationPredicate, right: EquationPredicate) -> EquationPredicate {
        self.predicates.borrow_mut().either(left, right)
    }

    fn through(
        &mut self,
        before: EquationPredicate,
        after: EquationPredicate,
    ) -> EquationPredicate {
        self.predicates.borrow_mut().through(before, after)
    }

    fn catch_handler(&mut self, _: &ExpressionStore, protected: ExprId) -> EquationPredicate {
        // The failure walk visits every reachable handler before querying the enclosing exits.
        match self.handler_routes.borrow().get(&protected).copied() {
            Some(route) => route,
            None => {
                self.missing_route.get_or_insert(protected);
                EquationPredicate::Never
            }
        }
    }

    fn static_if(&mut self, site: StaticIfSite) -> Option<(EquationPredicate, EquationPredicate)> {
        self.predicates
            .borrow_mut()
            .static_if(self.selections, site)
    }
}

#[cfg(test)]
#[path = "../tests/failure_equation_tests.rs"]
mod tests;
