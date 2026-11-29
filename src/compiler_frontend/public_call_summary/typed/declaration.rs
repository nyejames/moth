//! Frozen, formal-relative authority for a call's allocation transfer.
//!
//! A witness bounds a compatible group of operations and reaching routes.
//! It is not a replay result and does not require those operations to occur.

mod operations;

use super::super::{
    PublicCallParameterAccess, TerminalTypeMatch, allocation_error, strictly_sorted,
};
use super::guard::{GuardFacts, Literal, Predicate, ProjectionCongruence};
use super::lane::{
    ClauseCoverage, DecisionCursor, Lane, Product, align_sealed_factors, permission_covers,
    post_incidence, reach_covers,
};
use super::validation::Shape;
use super::{
    CellPort, EntryPort, ExportPort, ObjectRef, OpaqueDestination, OutputPort,
    PermissionRequirement, PortId, Post, ReachBound, SupportId, TypedCallAllocationFacts,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AllocationDeclaration {
    pub ports: Box<[EntryPort]>,
    pub port_supports: Arc<[SupportId]>,
    pub support_count: usize,
    pub observations: BTreeMap<SupportId, EntryObservations>,
    pub validation: Box<[EntryObservations]>,
    pub result_supports: BTreeMap<(bool, usize), SupportId>,
    pub outcome_reach: [Lane; 2],
    pub boundary: [Vec<BoundaryComponent>; 2],
    /// Execution authority does not depend on a later exit.
    pub permissions: Vec<PermissionRequirement>,
    pub executed_retention: BTreeMap<usize, Lane>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct BoundaryComponent {
    /// Supports sharing an authored choice or an exact origin are joint.
    pub supports: Box<[SupportId]>,
    pub alternatives: Vec<BoundaryWitness>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct BoundaryWitness {
    /// Reach-only factors, expressed in the declaration's entry coordinates.
    pub condition: Lane,
    /// One compatible set of permitted operations, sources and exact uses.
    pub post: Post,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct EntryObservations {
    pub wrappers: Vec<(PortId, usize)>,
    pub identities: Vec<Predicate>,
}

/// Export can spell a lone terminal cut as a typed cell bound.
pub(crate) fn opaque_destination(
    location: OutputPort,
    lone_terminal_bound: Option<ReachBound>,
) -> OpaqueDestination {
    if let OutputPort::Cell(CellPort::Terminal(port)) = &location
        && let Some(bound) = lone_terminal_bound
        && bound.terminal_cell().is_some_and(|(root, _)| root == *port)
    {
        OpaqueDestination::WritableReach(bound)
    } else {
        OpaqueDestination::Location(location)
    }
}

impl AllocationDeclaration {
    /// Check both candidate shape and authority, even on a pending receipt.
    /// Return whether the admitted candidate has any executable transfer.
    pub(in crate::compiler_frontend::public_call_summary) fn validate_candidate(
        &self,
        facts: Option<&TypedCallAllocationFacts>,
        parameters: &[PublicCallParameterAccess],
        success_slots: Option<usize>,
        error_slot: bool,
        terminal_type_matches: Option<&TerminalTypeMatch<'_>>,
    ) -> Result<bool, InfrastructureFailure> {
        if let Some(facts) = facts {
            increment_frontend_counter(FrontendCounter::BorrowAllocationAdmissions);
            facts.validate_sealed(&facts.shape(parameters, success_slots, error_slot))?;
        }
        increment_frontend_counter(FrontendCounter::BorrowAllocationSeals);
        Admission::new(
            self,
            parameters,
            success_slots,
            error_slot,
            terminal_type_matches,
        )?
        .admit(facts)
    }
}

struct Admission<'a> {
    seal: &'a AllocationDeclaration,
    shape: Shape<'a>,
    terminal_type_matches: Option<&'a TerminalTypeMatch<'a>>,
    congruence: ProjectionCongruence,
    edges: BTreeMap<(PortId, super::super::CallField), SupportId>,
    wrappers: BTreeSet<PortId>,
    predicates: BTreeSet<Predicate>,
    owners: [BTreeMap<SupportId, usize>; 2],
}

impl<'a> Admission<'a> {
    fn new(
        seal: &'a AllocationDeclaration,
        parameters: &'a [PublicCallParameterAccess],
        success_slots: Option<usize>,
        error_slot: bool,
        terminal_type_matches: Option<&'a TerminalTypeMatch<'a>>,
    ) -> Result<Self, InfrastructureFailure> {
        let shape = Shape {
            parameters,
            ports: &seal.ports,
            support_count: seal.support_count,
            success_slots,
            error_slot,
        };
        // Shape cannot infer an endpoint type from the witness or delivered cut.
        shape.validate_ports()?;
        let valid_support = |support: &SupportId| (support.0 as usize) < seal.support_count;
        let slots = |error| {
            if error {
                error_slot.then_some(1)
            } else {
                success_slots
            }
        };
        if seal.ports.len() != seal.port_supports.len()
            || !seal.port_supports.iter().all(valid_support)
            || seal
                .result_supports
                .iter()
                .any(|(&(error, slot), support)| {
                    !valid_support(support) || slots(error).is_none_or(|count| slot >= count)
                })
        {
            return Err(allocation_error("invalid declared allocation coordinates"));
        }
        let mut admission = Self {
            seal,
            terminal_type_matches,
            congruence: ProjectionCongruence::new(shape.ports),
            edges: seal
                .ports
                .iter()
                .zip(seal.port_supports.iter())
                .filter_map(|(port, &owner)| match port {
                    EntryPort::Edge(holder, field) => Some(((*holder, *field), owner)),
                    _ => None,
                })
                .collect(),
            shape,
            wrappers: BTreeSet::new(),
            predicates: BTreeSet::new(),
            owners: Default::default(),
        };
        let observation_groups = seal
            .observations
            .iter()
            .map(|(&support, observations)| (Some(support), observations))
            .chain(
                seal.validation
                    .iter()
                    .map(|observations| (None, observations)),
            );
        for (support, observations) in observation_groups {
            if support
                .as_ref()
                .is_some_and(|support| !valid_support(support))
            {
                return Err(allocation_error("invalid declared observation support"));
            }
            let in_scope = |port: PortId| {
                support
                    .is_none_or(|support| seal.port_supports.get(port.0 as usize) == Some(&support))
            };
            for &(port, formal) in &observations.wrappers {
                if !in_scope(port)
                    || seal.ports.get(port.0 as usize) != Some(&EntryPort::Wrapper(formal))
                {
                    return Err(allocation_error("invalid declared wrapper observation"));
                }
                admission.wrappers.insert(port);
            }
            for &predicate in &observations.identities {
                let mut valid = admission.shape.guard_predicate(predicate)
                    && !matches!(predicate, Predicate::Role(..));
                predicate.visit_ports(&mut |port| valid &= in_scope(port));
                if !valid {
                    return Err(allocation_error("invalid declared identity observation"));
                }
                admission.predicates.insert(predicate);
            }
        }
        for prefix in seal
            .permissions
            .iter()
            .filter_map(|item| item.prefix.as_ref())
        {
            prefix.check_explicit_proof()?;
        }
        if !strictly_sorted(&seal.permissions)
            || seal
                .permissions
                .iter()
                .any(|requirement| !admission.shape.permission(requirement))
        {
            return Err(allocation_error("invalid declared executed permission set"));
        }
        for requirement in &seal.permissions {
            if let Some(prefix) = &requirement.prefix {
                admission.validate_condition(prefix)?;
            }
            admission.check_permission_guards(requirement)?;
        }
        for (&formal, condition) in &seal.executed_retention {
            if formal >= parameters.len() {
                return Err(allocation_error(
                    "invalid declared executed retention formal",
                ));
            }
            admission.validate_condition(condition)?;
            admission.check_guards(&condition.flat_factors())?;
        }
        for error in [false, true] {
            admission.validate_boundary(error, slots(error))?;
        }
        Ok(admission)
    }

    fn validate_condition(&self, condition: &Lane) -> Result<(), InfrastructureFailure> {
        condition.check_explicit_proof()?;
        let mut result = Ok(());
        let mut path = Vec::new();
        condition.visit_factors(|factor| {
            if result.is_ok() {
                increment_frontend_counter(FrontendCounter::BorrowAllocationFactorVisits);
                result = self.shape.validate_flat_lane(
                    factor,
                    &self.congruence,
                    None,
                    &mut path,
                    &mut |product, _| {
                        if product.components().is_empty() {
                            Ok(())
                        } else {
                            Err(allocation_error("declared reach condition contains posts"))
                        }
                    },
                );
            }
        });
        result
    }

    fn validate_boundary(
        &mut self,
        error: bool,
        slots: Option<usize>,
    ) -> Result<(), InfrastructureFailure> {
        let index = usize::from(error);
        let reach = &self.seal.outcome_reach[index];
        self.validate_condition(reach)?;
        let reachable = self.check_guards(&reach.flat_factors())?;
        let boundary = &self.seal.boundary[index];
        if slots.is_none() && (reachable || !boundary.is_empty()) {
            return Err(allocation_error("undeclared allocation outcome in seal"));
        }
        let results = || {
            self.seal
                .result_supports
                .iter()
                .filter(|((outcome, _), _)| *outcome == error)
        };
        if reachable && results().count() != slots.unwrap_or(0) {
            return Err(allocation_error("missing declared result ownership"));
        }
        let mut origins = BTreeMap::new();
        for (index_in_boundary, component) in boundary.iter().enumerate() {
            if component.supports.is_empty()
                || !strictly_sorted(component.supports.iter())
                || component.alternatives.is_empty()
            {
                return Err(allocation_error("invalid declared boundary component"));
            }
            for &support in &component.supports {
                if support.0 as usize >= self.seal.support_count
                    || self.owners[index]
                        .insert(support, index_in_boundary)
                        .is_some()
                {
                    return Err(allocation_error(
                        "invalid or overlapping declared boundary support",
                    ));
                }
            }
            let owns = |support| component.supports.binary_search(&support).is_ok();
            for witness in &component.alternatives {
                let facts = GuardFacts::default();
                self.shape
                    .validate_witness(&witness.post, slots.unwrap_or(0), &facts)?;
                self.check_scope(&witness.post, error, owns)?;
                self.validate_condition(&witness.condition)?;
                let factors = witness.condition.flat_factors();
                if self.check_guards(&factors)? {
                    if !reach_covers(
                        reach,
                        &witness.condition,
                        self.shape.ports,
                        &self.congruence,
                    ) {
                        return Err(allocation_error("declared witness exceeds outcome reach"));
                    }
                    self.check_witness_shape(witness, slots.unwrap_or(0), &factors)?;
                }
                for (object, _) in &witness.post.retained {
                    let (anchor, exact) = match object {
                        ObjectRef::Exact(anchor) => (anchor, true),
                        ObjectRef::RoutedFamily(anchor, _) => (anchor, false),
                        _ => continue,
                    };
                    if let ExportPort::Result(path) = anchor
                        && !self
                            .seal
                            .result_supports
                            .get(&(error, path.slot))
                            .copied()
                            .is_some_and(owns)
                    {
                        return Err(allocation_error(
                            "declared retained origin crosses result ownership",
                        ));
                    }
                    if exact
                        && origins
                            .insert(anchor, index_in_boundary)
                            .is_some_and(|prior| prior != index_in_boundary)
                    {
                        return Err(allocation_error(
                            "declared exact origin crosses boundary components",
                        ));
                    }
                }
            }
        }
        if reachable && results().any(|(_, support)| !self.owners[index].contains_key(support)) {
            return Err(allocation_error(
                "declared result has no boundary component",
            ));
        }
        Ok(())
    }

    fn check_witness_shape(
        &self,
        witness: &BoundaryWitness,
        slots: usize,
        factors: &[&Lane],
    ) -> Result<(), InfrastructureFailure> {
        let post = &witness.post;
        if factors.iter().all(|factor| factor.product().is_some())
            || post.cells.is_empty()
                && post.bindings.is_empty()
                && post.families.is_empty()
                && post.coverage.clauses().is_empty()
        {
            return Ok(()); // Its already-checked shape has no guarded location.
        }
        // Shape obligations are unary route permissions or pairwise storage
        // collisions. Any proof changing one comes from a single guard
        // incidence group (including projection ancestry and slot roles).
        // Use the post only to find incident groups, not to join those groups.
        let groups = self.groups(factors);
        let incident = post_incidence(factors, (self.shape.ports, &self.congruence), post);
        for group in groups {
            if incident.binary_search(&group[0]).is_ok() {
                let len = group.len();
                DecisionCursor::new(group.into_iter().map(|index| factors[index])).walk_sealed(
                    &self.congruence,
                    len,
                    &mut |_, _, facts| self.shape.validate_witness(post, slots, facts),
                )?;
            }
        }
        Ok(())
    }

    fn check_scope(
        &self,
        post: &Post,
        error: bool,
        owns: impl Fn(SupportId) -> bool,
    ) -> Result<(), InfrastructureFailure> {
        let mut valid = true;
        post.visit_entry_uses(true, |port, field| {
            let owner = match field {
                Some(field) => self.edges.get(&(port, field)),
                None => self.seal.port_supports.get(port.0 as usize),
            };
            valid &= owner.copied().is_some_and(&owns);
        });
        if valid
            && post.result_slots().all(|slot| {
                self.seal
                    .result_supports
                    .get(&(error, slot))
                    .copied()
                    .is_some_and(&owns)
            })
        {
            for clause in post.coverage.clauses() {
                if let OpaqueDestination::WritableReach(bound) = &clause.destination
                    && let Some((root, ty)) = bound.terminal_cell()
                    && let EntryPort::Terminal(parameter) = self.shape.ports[root.0 as usize]
                {
                    let matches = self.terminal_type_matches.ok_or_else(|| {
                        // Increment 4 must establish ABI evidence before
                        // activating seals on generated graph delivery.
                        allocation_error("sealed terminal cut requires ABI endpoint evidence")
                    })?;
                    if !matches(parameter, ty) {
                        return Err(allocation_error("incompatible typed terminal cut endpoint"));
                    }
                }
            }
            Ok(())
        } else {
            Err(allocation_error(
                "typed post crosses declared support or outcome",
            ))
        }
    }

    fn groups(&self, factors: &[&Lane]) -> Vec<Vec<usize>> {
        align_sealed_factors(factors, (self.shape.ports, &self.congruence))
    }

    fn declares(&self, test: Predicate) -> bool {
        match test {
            Predicate::Role(port, _) => self.wrappers.contains(&port),
            _ => self.predicates.contains(&test),
        }
    }

    fn check_guards(&self, factors: &[&Lane]) -> Result<bool, InfrastructureFailure> {
        let groups = self.groups(factors);
        let mut needs_proof = false;
        for factor in factors {
            increment_frontend_counter(FrontendCounter::BorrowAllocationFactorVisits);
            let _: Result<(), std::convert::Infallible> = factor.visit_nodes(
                &mut needs_proof,
                |needs_proof, test| {
                    *needs_proof |= !self.declares(test);
                    Ok(())
                },
                |_, _, _| Ok(()),
            );
        }
        for group in groups {
            let mut reachable = false;
            DecisionCursor::new(group.iter().map(|&index| factors[index])).walk_sealed(
                &self.congruence,
                group.len(),
                &mut |path, _, _| {
                    reachable = true;
                    if needs_proof
                        && path.iter().any(|&(test, truth)| {
                            !self.declares(test) && self.can_distinguish(path, test, truth)
                        })
                    {
                        Err(allocation_error("undeclared typed guard comparison"))
                    } else {
                        Ok(())
                    }
                },
            )?;
            if !reachable {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn can_distinguish(&self, path: &[Literal], test: Predicate, truth: bool) -> bool {
        // Keep the declared observations equal in the two presentations.
        // The opposite presentation cannot assume undeclared candidate tests.
        let mut actual = path.to_vec();
        let mut opposite: Vec<_> = path
            .iter()
            .copied()
            .filter(|&(test, _)| self.declares(test) && !matches!(test, Predicate::Equal(..)))
            .collect();
        opposite.push((test, !truth));
        loop {
            let Some(actual_facts) = self.congruence.close(&actual) else {
                return false;
            };
            let Some(opposite_facts) = self.congruence.close(&opposite) else {
                return false;
            };
            let lengths = (actual.len(), opposite.len());
            for &declared in &self.predicates {
                if !matches!(declared, Predicate::Equal(..)) {
                    continue;
                }
                match (
                    actual_facts.meaning(declared),
                    opposite_facts.meaning(declared),
                ) {
                    (Some(true), right) if right != Some(true) => opposite.push((declared, true)),
                    (left, Some(true)) if left != Some(true) => actual.push((declared, true)),
                    _ => {}
                }
            }
            if lengths == (actual.len(), opposite.len()) {
                // The least closed identity partitions agree: every
                // remaining declared equality can be false on both sides.
                return true;
            }
        }
    }

    fn check_permission_guards(
        &self,
        requirement: &PermissionRequirement,
    ) -> Result<bool, InfrastructureFailure> {
        let guard = Lane::guarded(requirement.guard.clone(), Product::default());
        let mut factors = guard.flat_factors();
        if let Some(prefix) = &requirement.prefix {
            prefix.visit_factors(|factor| factors.push(factor));
        }
        self.check_guards(&factors)
    }

    fn admit(
        &self,
        facts: Option<&TypedCallAllocationFacts>,
    ) -> Result<bool, InfrastructureFailure> {
        let Some(facts) = facts else { return Ok(false) };
        if facts.ports.as_slice() != self.shape.ports
            || facts.support_count != self.seal.support_count
        {
            return Err(allocation_error(
                "typed allocation declaration coordinates differ",
            ));
        }
        for &formal in &facts.may_retain {
            let Some(condition) = self.seal.executed_retention.get(&formal) else {
                return Err(allocation_error("undeclared executed retention"));
            };
            if !self.check_guards(&condition.flat_factors())? {
                return Err(allocation_error("undeclared executed retention"));
            }
        }
        let mut executed_permission = false;
        for requirement in &facts.permissions {
            if self.check_permission_guards(requirement)? {
                if !permission_covers(
                    requirement,
                    self.seal.permissions.iter().filter(|witness| {
                        operations::permission_target_covers(&witness.target, &requirement.target)
                    }),
                    self.shape.ports,
                    &self.congruence,
                    true,
                ) {
                    return Err(allocation_error("undeclared executed permission or prefix"));
                }
                executed_permission = true;
            }
        }
        let success = self.outcome(&facts.success, false)?;
        let error = self.outcome(&facts.error, true)?;
        Ok(success || error || executed_permission || !facts.may_retain.is_empty())
    }

    fn outcome(&self, lane: &Lane, error: bool) -> Result<bool, InfrastructureFailure> {
        if matches!(lane, Lane::Bottom) {
            return Ok(false);
        }
        let index = usize::from(error);
        let boundary = &self.seal.boundary[index];
        let mut factors = lane.flat_factors();
        let mut selected = vec![Vec::new(); boundary.len()];
        for (factor_index, factor) in factors.iter().enumerate() {
            increment_frontend_counter(FrontendCounter::BorrowAllocationFactorVisits);
            factor.visit_products(|_, product| {
                for component in product.components() {
                    let support = component.support;
                    let Some(&group) = self.owners[index].get(&support) else {
                        return Err(allocation_error("undeclared typed boundary support"));
                    };
                    if selected[group].last() != Some(&factor_index) {
                        selected[group].push(factor_index);
                    }
                    for post in &component.alternatives {
                        self.check_scope(post, error, |owner| owner == support)?;
                    }
                }
                Ok(())
            })?;
        }
        if !self.check_guards(&factors)? {
            return Ok(false);
        }
        if !reach_covers(
            &self.seal.outcome_reach[index],
            lane,
            self.shape.ports,
            &self.congruence,
        ) {
            return Err(allocation_error("typed outcome exceeds declared reach"));
        }
        let row_len = factors.len();
        let mut matches = Vec::new();
        let mut clause_by_factor = vec![0; row_len];
        for (component, seeds) in boundary.iter().zip(selected) {
            if seeds.is_empty() {
                continue;
            }
            let start = factors.len();
            for (clause, witness) in component.alternatives.iter().enumerate() {
                witness.condition.visit_factors(|factor| {
                    factors.push(factor);
                    clause_by_factor.push(clause);
                });
            }
            matches.push((component, seeds, start..factors.len()));
        }
        if matches.is_empty() {
            return Ok(true);
        }
        let groups = self.groups(&factors);
        let mut group_for_factor = vec![0; factors.len()];
        for (group, indices) in groups.iter().enumerate() {
            for &index in indices {
                group_for_factor[index] = group;
            }
        }
        for (component, seeds, condition_span) in matches {
            let relevant: BTreeSet<_> = seeds
                .into_iter()
                .chain(condition_span.clone())
                .map(|index| group_for_factor[index])
                .collect();
            // A clause is an entire authored witness. Intersect its surviving
            // identity across the groups rather than multiplying independent
            // guard presentations or selecting a different witness per post.
            let mut coverage = ClauseCoverage::new(component.alternatives.len() + 1);
            for group in relevant {
                let group = &groups[group];
                let row_end = group.partition_point(|&index| index < row_len);
                let (row, conditions) = group.split_at(row_end);
                let conditions = &conditions[conditions
                    .partition_point(|&index| index < condition_span.start)
                    ..conditions.partition_point(|&index| index < condition_span.end)];
                let masks = self.component_group_failures(
                    component,
                    row,
                    conditions,
                    &factors,
                    &clause_by_factor,
                )?;
                debug_assert!(
                    !masks.is_empty(),
                    "candidate reach was checked before matching"
                );
                coverage.add_group(masks);
            }
            if !coverage.covers_certificate() {
                return Err(allocation_error(
                    "typed post lacks a compatible declared boundary witness",
                ));
            }
        }
        Ok(true)
    }

    fn component_group_failures(
        &self,
        component: &BoundaryComponent,
        row: &[usize],
        conditions: &[usize],
        factors: &[&Lane],
        clause_by_factor: &[usize],
    ) -> Result<Vec<Vec<usize>>, InfrastructureFailure> {
        let cursor = DecisionCursor::new(row.iter().chain(conditions).map(|&index| factors[index]));
        let mut masks = Vec::new();
        let mut posts = Vec::new();
        let mut live = Vec::new();
        let preserve = component.alternatives.len();
        cursor.walk_sealed(&self.congruence, row.len(), &mut |_, leaves, facts| {
            let mut failed: Vec<_> = conditions
                .iter()
                .zip(&leaves[row.len()..])
                .filter(|(_, lane)| matches!(lane, Lane::Bottom))
                .map(|(&index, _)| clause_by_factor[index])
                .collect();
            failed.dedup();
            posts.clear();
            posts.extend(
                leaves[..row.len()]
                    .iter()
                    .filter_map(|lane| lane.product())
                    .flat_map(Product::components)
                    .filter(|post| component.supports.binary_search(&post.support).is_ok()),
            );
            if posts.is_empty() {
                // A condition-only group need not walk every witness.
                masks.push(failed);
            } else {
                let mut failed = failed.into_iter().peekable();
                live.clear();
                live.extend((0..=preserve).filter(|&clause| failed.next_if_eq(&clause).is_none()));
                let matching = operations::WitnessMatch::new(&self.shape, facts);
                matching.visit_obligations(
                    &posts,
                    &component.alternatives,
                    &mut live,
                    |remaining| {
                        let mut live = remaining.iter().copied().peekable();
                        let failed = (0..=preserve)
                            .filter(|clause| live.next_if_eq(clause).is_none())
                            .collect();
                        masks.push(failed);
                    },
                );
            }
            Ok(())
        })?;
        Ok(masks)
    }
}
