//! Frozen, formal-relative authority for a call's allocation transfer.
//!
//! A witness bounds a compatible group of operations and reaching routes.
//! It is not a replay result and does not require those operations to occur.

mod operations;

use super::super::{
    PublicCallParameterAccess, PublicCallParameterSummary, TerminalTypeMatch, allocation_error,
    strictly_sorted, with_parameter_access,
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
use std::borrow::Cow;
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

impl AllocationDeclaration {
    pub(crate) fn has_shared_guard_paths(&self) -> bool {
        self.conditions().any(Lane::has_shared_authored_paths)
    }

    fn conditions(&self) -> impl Iterator<Item = &Lane> {
        self.outcome_reach
            .iter()
            .chain(self.executed_retention.values())
            .chain(
                self.permissions
                    .iter()
                    .filter_map(|item| item.prefix.as_ref()),
            )
            .chain(
                self.boundary
                    .iter()
                    .flatten()
                    .flat_map(|component| &component.alternatives)
                    .map(|witness| &witness.condition),
            )
    }

    pub(crate) fn covers_executed(
        &self,
        old: &Self,
        congruence: &ProjectionCongruence,
        explicit: bool,
    ) -> bool {
        if explicit || old.permissions.is_empty() {
            return self.covers_executed_with(old, congruence, explicit, self.permissions.iter());
        }
        // Keep each explicit conjunct of a shared prefix. Failure even in
        // this relaxed reach is a definite loss of executed authority.
        let relaxed: Vec<_> = self
            .permissions
            .iter()
            .map(
                |permission| match permission.prefix.as_ref().map(Lane::explicit_reach_upper) {
                    Some(Cow::Owned(prefix)) => Cow::Owned(PermissionRequirement {
                        target: permission.target.clone(),
                        guard: permission.guard.clone(),
                        prefix: Some(prefix),
                    }),
                    _ => Cow::Borrowed(permission),
                },
            )
            .collect();
        self.covers_executed_with(old, congruence, explicit, relaxed.iter().map(Cow::as_ref))
    }

    fn covers_executed_with<'a>(
        &self,
        old: &'a Self,
        congruence: &ProjectionCongruence,
        explicit: bool,
        permissions: impl Iterator<Item = &'a PermissionRequirement> + Clone,
    ) -> bool {
        old.permissions.iter().all(|requirement| {
            permission_covers(
                requirement,
                permissions.clone().filter(|witness| {
                    operations::permission_target_covers(&witness.target, &requirement.target)
                }),
                &self.ports,
                congruence,
                true,
            )
        }) && old.executed_retention.iter().all(|(formal, condition)| {
            self.executed_retention.get(formal).is_some_and(|upper| {
                if explicit {
                    reach_covers(upper, condition, &self.ports, congruence)
                } else {
                    reach_covers(
                        &upper.explicit_reach_upper(),
                        condition,
                        &self.ports,
                        congruence,
                    )
                }
            })
        })
    }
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
    /// Match one shape-checked donor tuple, keeping a whole witness per
    /// boundary component. The caller must project each witness's original
    /// condition; the presentation facts are only used to rule it out.
    /// Visits are provisional until every obligation is matched (`true`).
    pub(crate) fn visit_matched_witnesses<'seal>(
        &'seal self,
        error: bool,
        rows: &[(SupportId, &Post)],
        facts: &GuardFacts,
        mut visit: impl FnMut(&'seal BoundaryComponent, &'seal BoundaryWitness),
    ) -> bool {
        let preserve = Post::default();
        let mut remaining = rows.iter().filter(|(_, post)| *post != &preserve).count();
        if remaining == 0 {
            return true;
        }

        // Products are ordered by support, but independently selected factors
        // need not arrive in that order. Borrow the tuple when already sorted.
        let ordered;
        let rows = if rows.is_sorted_by_key(|&(support, _)| support) {
            rows
        } else {
            ordered = {
                let mut ordered = rows.to_vec();
                ordered.sort_unstable_by_key(|&(support, _)| support);
                ordered
            };
            &ordered
        };
        let matching = operations::WitnessMatch::new(&self.ports, facts);
        for component in &self.boundary[usize::from(error)] {
            let obligations = component
                .supports
                .iter()
                .filter_map(|support| {
                    rows.binary_search_by_key(support, |&(owner, _)| owner)
                        .ok()
                        .map(|index| rows[index].1)
                })
                .filter(|&post| post != &preserve);
            let count = obligations.clone().count();
            if count == 0 {
                continue;
            }

            let mut covered = false;
            for witness in &component.alternatives {
                if condition_may_hold(&witness.condition, facts)
                    && obligations
                        .clone()
                        .all(|post| matching.covers_post(&witness.post, post))
                {
                    covered = true;
                    visit(component, witness);
                }
            }
            if !covered {
                return false;
            }
            remaining -= count;
            if remaining == 0 {
                return true;
            }
        }
        false
    }

    /// Check graph-authored authority before publishing it. An otherwise
    /// shape-valid shared guard representation is unsupported, not a seal.
    pub(crate) fn admit_authored(
        &self,
        parameters: &[PublicCallParameterSummary],
        success_slots: Option<usize>,
        error_slot: bool,
        terminal_type_matches: &TerminalTypeMatch<'_>,
    ) -> Result<bool, InfrastructureFailure> {
        with_parameter_access(parameters, |access| {
            let admission = Admission::new(
                self,
                access,
                success_slots,
                error_slot,
                Some(terminal_type_matches),
            )?;
            if self.has_shared_guard_paths() {
                admission.validate_mixed_proof()?;
                return Ok(false);
            }
            increment_frontend_counter(FrontendCounter::BorrowAllocationSeals);
            admission.validate_proof()?;
            Ok(true)
        })
    }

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
        let admission = Admission::new(
            self,
            parameters,
            success_slots,
            error_slot,
            terminal_type_matches,
        )?;
        admission.validate_proof()?;
        admission.admit(facts)
    }
}

// A known path to bottom disproves the condition. An open decision remains
// for the caller to project; do not enumerate assignments to unknown tests.
fn condition_may_hold(condition: &Lane, facts: &GuardFacts) -> bool {
    match condition {
        Lane::Bottom => false,
        Lane::Returning(_) => true,
        Lane::Decision(decision) => match facts.meaning(decision.predicate) {
            Some(false) => condition_may_hold(&decision.no, facts),
            Some(true) => condition_may_hold(&decision.yes, facts),
            None => true,
        },
        Lane::Conjunction(_) | Lane::ReachPrefix(_) => {
            let mut possible = true;
            condition.visit_factors(|factor| {
                possible = possible && condition_may_hold(factor, facts);
            });
            possible
        }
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
    /// Validate authority that does not depend on a guard presentation.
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
        if seal
            .permissions
            .iter()
            .any(|requirement| !admission.shape.permission(requirement))
        {
            return Err(allocation_error("invalid declared executed permission set"));
        }
        for &formal in seal.executed_retention.keys() {
            if formal >= parameters.len() {
                return Err(allocation_error(
                    "invalid declared executed retention formal",
                ));
            }
        }
        for error in [false, true] {
            admission.validate_boundary_shape(error, slots(error))?;
        }
        Ok(admission)
    }

    fn outcome_slots(&self, error: bool) -> Option<usize> {
        if error {
            self.shape.error_slot.then_some(1)
        } else {
            self.shape.success_slots
        }
    }

    fn validate_proof(&self) -> Result<(), InfrastructureFailure> {
        // Check before expanding reach conditions or comparing permission
        // prefixes with their derived structural ordering.
        for condition in self.seal.conditions() {
            condition.check_explicit_proof()?;
        }
        if !strictly_sorted(&self.seal.permissions) {
            return Err(allocation_error("invalid declared executed permission set"));
        }
        for requirement in &self.seal.permissions {
            if let Some(prefix) = &requirement.prefix {
                self.validate_condition(prefix)?;
            }
            self.check_permission_guards(requirement)?;
        }
        for condition in self.seal.executed_retention.values() {
            self.validate_condition(condition)?;
            self.check_guards(&condition.flat_factors())?;
        }
        for error in [false, true] {
            self.validate_boundary_proof(error)?;
        }
        Ok(())
    }

    fn validate_mixed_proof(&self) -> Result<(), InfrastructureFailure> {
        let mut shared = BTreeSet::new();
        let mut path = Vec::new();
        for condition in self.seal.conditions() {
            if !condition.validate_authored_proof_shape(
                |predicate| self.shape.guard_predicate(predicate),
                |factor| self.validate_condition_factor(factor, &mut path),
            )? {
                shared.insert(std::ptr::from_ref(condition));
            }
        }
        for pair in self.seal.permissions.windows(2) {
            let (left, right) = (&pair[0], &pair[1]);
            let order = (&left.target, &left.guard, left.prefix.is_some())
                .cmp(&(&right.target, &right.guard, right.prefix.is_some()))
                .then_with(|| match (&left.prefix, &right.prefix) {
                    (Some(left), Some(right)) => left.compare_proof_prefixes(right),
                    _ => std::cmp::Ordering::Equal,
                });
            if !order.is_lt() {
                return Err(allocation_error("invalid declared executed permission set"));
            }
        }
        let explicit = |condition: &Lane| !shared.contains(&std::ptr::from_ref(condition));
        for requirement in &self.seal.permissions {
            if requirement.prefix.as_ref().is_none_or(explicit) {
                self.check_permission_guards(requirement)?;
            }
        }
        for condition in self.seal.executed_retention.values() {
            if explicit(condition) {
                self.check_guards(&condition.flat_factors())?;
            }
        }
        for error in [false, true] {
            let index = usize::from(error);
            let slots = self.outcome_slots(error);
            let reach = &self.seal.outcome_reach[index];
            let explicit_reach = explicit(reach);
            let upper = if explicit_reach {
                self.check_outcome_reach(error, reach)?;
                Cow::Borrowed(reach)
            } else {
                reach.explicit_reach_upper()
            };
            let mut explicit_witness_returns = false;
            for component in &self.seal.boundary[index] {
                for witness in &component.alternatives {
                    if explicit(&witness.condition) {
                        explicit_witness_returns |=
                            self.check_witness_proof(witness, slots, &upper)?;
                    }
                }
            }
            // Even if containment needs the shared circuit, a feasible
            // witness requires an outcome with all its ABI slots owned.
            if !explicit_reach && explicit_witness_returns {
                self.check_result_ownership(error, slots)?;
            }
        }
        Ok(())
    }

    fn validate_condition(&self, condition: &Lane) -> Result<(), InfrastructureFailure> {
        let mut result = Ok(());
        let mut path = Vec::new();
        condition.visit_factors(|factor| {
            if result.is_ok() {
                result = self.validate_condition_factor(factor, &mut path);
            }
        });
        result
    }

    fn validate_condition_factor(
        &self,
        factor: &Lane,
        path: &mut Vec<Literal>,
    ) -> Result<(), InfrastructureFailure> {
        increment_frontend_counter(FrontendCounter::BorrowAllocationFactorVisits);
        self.shape
            .validate_flat_lane(factor, &self.congruence, None, path, &mut |product, _| {
                validate_reach_product(product)
            })
    }

    fn validate_boundary_shape(
        &mut self,
        error: bool,
        slots: Option<usize>,
    ) -> Result<(), InfrastructureFailure> {
        let index = usize::from(error);
        let reach = &self.seal.outcome_reach[index];
        let boundary = &self.seal.boundary[index];
        if slots.is_none() && !boundary.is_empty() {
            return Err(allocation_error("undeclared allocation outcome in seal"));
        }
        let mut origins = BTreeMap::new();
        let facts = GuardFacts::default();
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
                self.shape
                    .validate_witness(&witness.post, slots.unwrap_or(0), &facts)?;
                self.check_scope(&witness.post, error, owns)?;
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
        if matches!(reach, Lane::Returning(_)) {
            self.check_result_ownership(error, slots)?;
        }
        Ok(())
    }

    fn check_result_ownership(
        &self,
        error: bool,
        slots: Option<usize>,
    ) -> Result<(), InfrastructureFailure> {
        let slots =
            slots.ok_or_else(|| allocation_error("undeclared allocation outcome in seal"))?;
        let owners = &self.owners[usize::from(error)];
        let mut count = 0;
        let mut missing_owner = false;
        for (&(outcome, _), support) in &self.seal.result_supports {
            if outcome == error {
                count += 1;
                missing_owner |= !owners.contains_key(support);
            }
        }
        if count != slots {
            return Err(allocation_error("missing declared result ownership"));
        }
        if missing_owner {
            return Err(allocation_error(
                "declared result has no boundary component",
            ));
        }
        Ok(())
    }

    fn validate_boundary_proof(&self, error: bool) -> Result<(), InfrastructureFailure> {
        let index = usize::from(error);
        let reach = &self.seal.outcome_reach[index];
        let slots = self.outcome_slots(error);
        self.validate_condition(reach)?;
        self.check_outcome_reach(error, reach)?;
        for component in &self.seal.boundary[index] {
            for witness in &component.alternatives {
                self.validate_condition(&witness.condition)?;
                self.check_witness_proof(witness, slots, reach)?;
            }
        }
        Ok(())
    }

    fn check_outcome_reach(&self, error: bool, reach: &Lane) -> Result<(), InfrastructureFailure> {
        if self.check_guards(&reach.flat_factors())? && !matches!(reach, Lane::Returning(_)) {
            self.check_result_ownership(error, self.outcome_slots(error))?;
        }
        Ok(())
    }

    fn check_witness_proof(
        &self,
        witness: &BoundaryWitness,
        slots: Option<usize>,
        upper_reach: &Lane,
    ) -> Result<bool, InfrastructureFailure> {
        let factors = witness.condition.flat_factors();
        if !self.check_guards(&factors)? {
            return Ok(false);
        }
        if !reach_covers(
            upper_reach,
            &witness.condition,
            self.shape.ports,
            &self.congruence,
        ) {
            return Err(allocation_error("declared witness exceeds outcome reach"));
        }
        self.check_witness_shape(witness, slots.unwrap_or(0), &factors)?;
        Ok(true)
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
                    #[cfg(feature = "benchmark_counters")]
                    self.count_congruent_permission_limit(requirement);
                    return Err(allocation_error("undeclared executed permission or prefix"));
                }
                executed_permission = true;
            }
        }
        let success = self.outcome(&facts.success, false)?;
        let error = self.outcome(&facts.error, true)?;
        Ok(success || error || executed_permission || !facts.may_retain.is_empty())
    }

    #[cfg(feature = "benchmark_counters")]
    #[cold]
    fn count_congruent_permission_limit(&self, requirement: &PermissionRequirement) {
        use super::PermissionTarget;
        use super::guard::{Guard, IdentityKind};

        let PermissionTarget::Cell(target) = requirement.target else {
            return;
        };
        if !matches!(self.shape.ports[target.0 as usize], EntryPort::Edge(..)) {
            return;
        }
        // An alternate cell's permission only covers presentations in which
        // it denotes the same location. Prove that alongside both prefixes.
        let congruent: Vec<_> = self
            .seal
            .permissions
            .iter()
            .filter_map(|witness| {
                let PermissionTarget::Cell(port) = witness.target else {
                    return None;
                };
                if port == target
                    || !matches!(self.shape.ports[port.0 as usize], EntryPort::Edge(..))
                {
                    return None;
                }
                let equal = Predicate::Equal(IdentityKind::Cell, target, port);
                let guard = Guard::new(
                    witness
                        .guard
                        .literals()
                        .iter()
                        .copied()
                        .chain([(equal, true)]),
                )?;
                Some(PermissionRequirement {
                    target: PermissionTarget::Cell(port),
                    guard,
                    prefix: witness.prefix.clone(),
                })
            })
            .collect();
        let exact = self.seal.permissions.iter().filter(|witness| {
            operations::permission_target_covers(&witness.target, &requirement.target)
        });
        if !congruent.is_empty()
            && permission_covers(
                requirement,
                exact.chain(&congruent),
                self.shape.ports,
                &self.congruence,
                true,
            )
        {
            increment_frontend_counter(FrontendCounter::BorrowAuthoredPermissionCongruentCell);
        }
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
                let matching = operations::WitnessMatch::new(self.shape.ports, facts);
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

fn validate_reach_product(product: &Product) -> Result<(), InfrastructureFailure> {
    if product.components().is_empty() {
        Ok(())
    } else {
        Err(allocation_error("declared reach condition contains posts"))
    }
}

#[test]
fn authored_shared_reach_does_not_hide_invalid_coordinates() {
    use super::super::PublicCallMutationEffect;
    use super::lane::Decision;

    let parameters: [_; 3] = std::array::from_fn(|_| PublicCallParameterSummary {
        access: PublicCallParameterAccess::Mutable,
        mutation: PublicCallMutationEffect::NoWrite,
    });
    let choose = |port, no, yes| {
        Lane::Decision(Arc::new(Decision {
            predicate: Predicate::Writable(PortId(port)),
            no,
            yes,
        }))
    };
    let suffix = choose(2, Lane::Bottom, Lane::Returning(Product::default()));
    let mut declaration = AllocationDeclaration {
        ports: Box::new([
            EntryPort::Terminal(0),
            EntryPort::Terminal(1),
            EntryPort::Terminal(2),
        ]),
        port_supports: Arc::new([SupportId(0); 3]),
        support_count: 1,
        observations: BTreeMap::from([(
            SupportId(0),
            EntryObservations {
                wrappers: Vec::new(),
                identities: (0..3)
                    .map(|port| Predicate::Writable(PortId(port)))
                    .collect(),
            },
        )]),
        outcome_reach: [
            choose(
                0,
                choose(1, suffix.clone(), Lane::Bottom),
                choose(1, Lane::Bottom, suffix),
            ),
            Lane::Bottom,
        ],
        ..Default::default()
    };
    let terminal_matches = |_, _: &_| true;
    assert!(
        !declaration
            .admit_authored(&parameters, Some(0), false, &terminal_matches)
            .unwrap()
    );
    let rejection = declaration
        .validate_candidate(
            None,
            &[PublicCallParameterAccess::Mutable; 3],
            Some(0),
            false,
            Some(&terminal_matches),
        )
        .unwrap_err();
    assert!(
        rejection
            .message
            .ends_with("sealed proof requires explicit local guard paths")
    );

    // The same shared suffix under a later predicate is malformed even
    // though its other incoming edge is well ordered.
    let reach = declaration.outcome_reach[0].clone();
    declaration.outcome_reach[0] = choose(2, Lane::Bottom, reach.clone());
    let malformed = declaration
        .admit_authored(&parameters, Some(0), false, &terminal_matches)
        .unwrap_err();
    assert!(malformed.message.ends_with("invalid typed guard decision"));
    declaration.outcome_reach[0] = reach;

    let repeated = PermissionRequirement {
        target: super::PermissionTarget::Cell(PortId(0)),
        guard: Default::default(),
        prefix: Some(declaration.outcome_reach[0].clone()),
    };
    declaration.permissions = vec![repeated.clone(), repeated];
    let unordered = declaration
        .admit_authored(&parameters, Some(0), false, &terminal_matches)
        .unwrap_err();
    assert!(
        unordered
            .message
            .ends_with("invalid declared executed permission set")
    );
    declaration.permissions.clear();

    let guarded = |truth| {
        let returning = Lane::Returning(Product::default());
        if truth {
            choose(0, Lane::Bottom, returning)
        } else {
            choose(0, returning, Lane::Bottom)
        }
    };
    declaration.outcome_reach[1] = guarded(true);
    let undeclared_error = declaration
        .admit_authored(&parameters, Some(0), false, &terminal_matches)
        .unwrap_err();
    assert!(
        undeclared_error
            .message
            .ends_with("undeclared allocation outcome in seal")
    );
    declaration.outcome_reach[1] = Lane::Bottom;

    let shared = std::mem::replace(&mut declaration.outcome_reach[0], guarded(true));
    declaration.executed_retention.insert(0, shared);
    assert!(
        !declaration
            .admit_authored(&parameters, Some(0), false, &terminal_matches)
            .unwrap()
    );
    let missing_owner = declaration
        .admit_authored(&parameters, Some(1), false, &terminal_matches)
        .unwrap_err();
    assert!(
        missing_owner
            .message
            .ends_with("missing declared result ownership")
    );

    let identities = &mut declaration
        .observations
        .get_mut(&SupportId(0))
        .unwrap()
        .identities;
    let omitted = identities.pop().unwrap();
    declaration.executed_retention.insert(
        1,
        choose(2, Lane::Bottom, Lane::Returning(Product::default())),
    );
    let undeclared_condition = declaration
        .admit_authored(&parameters, Some(0), false, &terminal_matches)
        .unwrap_err();
    assert!(
        undeclared_condition
            .message
            .ends_with("undeclared typed guard comparison")
    );
    declaration.executed_retention.remove(&1);
    declaration
        .observations
        .get_mut(&SupportId(0))
        .unwrap()
        .identities
        .push(omitted);

    declaration.boundary[0].push(BoundaryComponent {
        supports: Box::new([SupportId(0)]),
        alternatives: vec![BoundaryWitness {
            condition: guarded(false),
            post: Post::default(),
        }],
    });
    let uncovered_witness = declaration
        .admit_authored(&parameters, Some(0), false, &terminal_matches)
        .unwrap_err();
    assert!(
        uncovered_witness
            .message
            .ends_with("declared witness exceeds outcome reach")
    );

    declaration.port_supports = Arc::new([SupportId(0); 2]);
    let failure = declaration
        .admit_authored(&parameters, Some(0), false, &terminal_matches)
        .unwrap_err();
    assert!(
        failure
            .message
            .ends_with("invalid declared allocation coordinates")
    );
}
