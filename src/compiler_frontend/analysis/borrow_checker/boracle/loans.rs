//! Origin-aware loan liveness and access-conflict solving for Boracle.
//!
//! WHAT: derives source loans from normalized alias and access events, then records CFG-aware
//! liveness and typed overlap conflicts.
//! WHY: legality depends on the capability and represented value lineage, not on binding names or
//! lexical visibility alone.

use super::super::problem::{
    AccessKind, BlockId, BorrowProblem, Event, EventId, EventKind, Loan, LoanId, PlaceId,
    PlaceOverlap, PointId, RebindValue, Use, UseId, UseKind, ValueOriginId,
};
use super::{OriginOverlapDecision, OriginSolution};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// One solver-owned loan, including loans inferred from normalized source events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoanFact {
    pub(crate) id: LoanId,
    pub(crate) kind: AccessKind,
    pub(crate) issued_at: PointId,
    pub(crate) issue_event: Option<EventId>,
    pub(crate) place: PlaceId,
    pub(crate) origins: Box<[ValueOriginId]>,
    pub(crate) holders: Box<[PlaceId]>,
    pub(crate) uses: Box<[UseId]>,
    pub(crate) kills: Box<[PointId]>,
    pub(crate) until_event: Option<EventId>,
    reserve_then_activate: bool,
    pub(crate) live_points: Box<[PointId]>,
}

/// The overlap evidence for one rejected access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConflictWitness {
    pub(crate) access_event: EventId,
    pub(crate) access_use: Option<UseId>,
    pub(crate) access_kind: AccessKind,
    pub(crate) access_place: PlaceId,
    pub(crate) access_origins: Box<[ValueOriginId]>,
    pub(crate) conflicting_loan: LoanId,
    pub(crate) loan_issue_point: PointId,
    pub(crate) loan_origins: Box<[ValueOriginId]>,
    pub(crate) keeping_use: Option<UseId>,
    pub(crate) overlap: PlaceOverlap,
    pub(crate) origin_overlap: OriginOverlapDecision,
}

/// One access decision retained even when it is legal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AccessDecision {
    pub(crate) event: EventId,
    pub(crate) use_id: Option<UseId>,
    pub(crate) place: PlaceId,
    pub(crate) origins: Box<[ValueOriginId]>,
    pub(crate) kind: AccessKind,
    pub(crate) allowed: bool,
}

/// Complete loan and conflict result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoanSolution {
    loans: Box<[LoanFact]>,
    decisions: Box<[AccessDecision]>,
    conflicts: Box<[ConflictWitness]>,
}

impl LoanSolution {
    pub(crate) fn loans(&self) -> &[LoanFact] {
        &self.loans
    }

    #[cfg(test)]
    pub(crate) fn decisions(&self) -> &[AccessDecision] {
        &self.decisions
    }

    pub(crate) fn conflicts(&self) -> &[ConflictWitness] {
        &self.conflicts
    }

    pub(crate) fn debug_dump(&self) -> String {
        format!("{self:#?}")
    }
}

/// Boracle loan solver with selectable exclusive-capability liveness.
pub(crate) struct LoanSolver;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExclusiveLoanLiveness {
    Conservative,
    UseDriven,
}

impl LoanSolver {
    pub(crate) fn solve_with_liveness(
        problem: &BorrowProblem,
        origins: &OriginSolution,
        exclusive_liveness: ExclusiveLoanLiveness,
    ) -> Result<LoanSolution, InfrastructureFailure> {
        problem.validate()?;
        let graph = EventGraph::new(problem, exclusive_liveness)?;

        let mut loans = problem
            .loans()
            .iter()
            .map(|loan| graph.explicit_loan(problem, origins, loan))
            .collect::<Result<Vec<_>, _>>()?;

        let next_loan_id = loans.len();
        let mut derived_alias_loans = derive_alias_loans(problem, origins, &graph, next_loan_id)?;
        loans.append(&mut derived_alias_loans);

        let next_loan_id = loans.len();
        let mut derived_provenance_loans =
            derive_provenance_loans(problem, origins, &graph, next_loan_id)?;
        loans.append(&mut derived_provenance_loans);

        let mut call_argument_loans = derive_call_argument_loans(problem, origins, &graph, &loans)?;
        loans.append(&mut call_argument_loans);

        let capture_subjects = capture_subject_dependencies(problem, &graph, &loans);
        let mut decisions = Vec::new();
        let mut conflicts = Vec::new();
        for event in problem.events() {
            let accesses = event_accesses(problem, origins, event)?;
            for access in accesses {
                let access_origins = if access.phase == AccessPhase::Activate {
                    let used = access.use_id.expect("activation names its argument use");
                    origins_for_access(problem, origins, graph.event_by_use[&used], access.place)
                } else {
                    graph.access_origins(problem, origins, event, &access)
                };
                let mut access_conflicts = Vec::new();
                for (loan_index, loan) in loans.iter().enumerate() {
                    let selection = loan.uses.iter().any(|use_id| {
                        problem.uses()[use_id.index()].kind == UseKind::SelectionObservation
                    });
                    let replaces_capture_subject =
                        capture_subjects[loan_index].iter().any(|subject| {
                            let access_place = &problem.places()[access.place.index()];
                            let subject_place = &problem.places()[subject.index()];
                            (access_place.root == subject_place.root
                                && subject_place
                                    .projections
                                    .starts_with(&access_place.projections))
                                || (!access.definition
                                    && access_place.projections.is_empty()
                                    && origins_for_access(problem, origins, event.id, *subject)
                                        .iter()
                                        .any(|origin| access_origins.contains(origin)))
                        });
                    if !access.phase.conflicts_with(
                        &access,
                        loan,
                        selection || replaces_capture_subject,
                    ) {
                        continue;
                    }
                    if access.phase != AccessPhase::Activate
                        && access
                            .use_id
                            .is_some_and(|use_id| loan.uses.contains(&use_id))
                    {
                        continue;
                    }
                    if !graph.loan_live_at_event(problem, loan, event.id) {
                        continue;
                    }
                    let Some((overlap, origin_overlap)) = access_conflict_overlap(
                        problem,
                        origins,
                        &access,
                        &access_origins,
                        loan,
                        selection,
                        replaces_capture_subject,
                    )?
                    else {
                        continue;
                    };
                    let witness = ConflictWitness {
                        access_event: event.id,
                        access_use: access.use_id,
                        access_kind: access.kind,
                        access_place: access.place,
                        access_origins: access_origins.clone(),
                        conflicting_loan: loan.id,
                        loan_issue_point: loan.issued_at,
                        loan_origins: loan.origins.clone(),
                        keeping_use: graph.keeping_use(problem, loan, event.id),
                        overlap,
                        origin_overlap,
                    };
                    access_conflicts.push(witness.clone());
                    conflicts.push(witness);
                }

                decisions.push(AccessDecision {
                    event: event.id,
                    use_id: access.use_id,
                    place: access.place,
                    origins: access_origins,
                    kind: access.kind,
                    allowed: access_conflicts.is_empty(),
                });
            }
        }

        decisions.sort_by_key(|decision| {
            (
                decision.event.raw(),
                decision.use_id.map(UseId::raw),
                decision.place.raw(),
            )
        });
        conflicts.sort_by_key(|conflict| {
            (
                conflict.access_event.raw(),
                conflict.access_use.map(UseId::raw),
                conflict.conflicting_loan.raw(),
            )
        });
        loans.sort_by_key(|loan| loan.id.raw());

        Ok(LoanSolution {
            loans: loans.into_boxed_slice(),
            decisions: decisions.into_boxed_slice(),
            conflicts: conflicts.into_boxed_slice(),
        })
    }
}

/// Carry subject validity along actual loan derivations. A derived holder can outlive
/// the capture that created it, including across joins and loop backedges.
fn capture_subject_dependencies(
    problem: &BorrowProblem,
    graph: &EventGraph,
    loans: &[LoanFact],
) -> Vec<BTreeSet<PlaceId>> {
    let mut subjects: Vec<BTreeSet<PlaceId>> = loans
        .iter()
        .map(|loan| {
            loan.holders
                .iter()
                .filter_map(|holder| {
                    let binding = problem.places()[holder.index()].root;
                    problem.bindings()[binding.index()].pattern_capture_subject
                })
                .collect()
        })
        .collect();
    loop {
        let mut changed = false;
        for (child_index, child) in loans.iter().enumerate() {
            let Some(child_event) = child.issue_event else {
                continue;
            };
            for (parent_index, parent) in loans.iter().enumerate() {
                let Some(parent_event) = parent.issue_event else {
                    continue;
                };
                if child_index == parent_index
                    || child_event == parent_event
                    || subjects[parent_index].is_empty()
                    || !parent
                        .holders
                        .iter()
                        .any(|holder| places_cover(problem, *holder, child.place))
                    || !graph.reaches_without_kill(
                        problem,
                        parent_event,
                        child_event,
                        &parent.kills,
                    )
                {
                    continue;
                }
                let inherited = subjects[parent_index].clone();
                let before = subjects[child_index].len();
                subjects[child_index].extend(inherited);
                changed |= subjects[child_index].len() != before;
            }
        }
        if !changed {
            return subjects;
        }
    }
}

#[derive(Debug, Clone)]
struct AccessFact {
    use_id: Option<UseId>,
    place: PlaceId,
    kind: AccessKind,
    definition: bool,
    phase: AccessPhase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AccessPhase {
    Ordinary,
    Reserve,
    Activate,
    LoanIssue,
}

impl AccessPhase {
    fn conflicts_with(self, access: &AccessFact, loan: &LoanFact, selection: bool) -> bool {
        if self == Self::Activate {
            return loan.kind == AccessKind::Shared;
        }
        if ((access.definition && !selection) || self == Self::LoanIssue)
            && !loan.reserve_then_activate
        {
            return false;
        }
        if self == Self::Reserve || loan.reserve_then_activate {
            return access.kind == AccessKind::Exclusive && loan.kind == AccessKind::Exclusive;
        }
        access.kind == AccessKind::Exclusive || loan.kind == AccessKind::Exclusive
    }
}

fn event_accesses(
    problem: &BorrowProblem,
    origins: &OriginSolution,
    event: &Event,
) -> Result<Vec<AccessFact>, InfrastructureFailure> {
    match &event.kind {
        EventKind::Access { use_id } => {
            let use_row = problem.uses().get(use_id.index()).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::BorrowChecking,
                    format!("Boracle loan solver cannot locate access use {:?}", use_id),
                )
            })?;
            Ok(vec![AccessFact {
                use_id: Some(*use_id),
                place: use_row.place,
                kind: use_row.kind.access_kind(),
                definition: use_row
                    .kind
                    .binding_destination()
                    .is_some_and(|destination| destination.defines())
                    || use_row.definition && !origins.is_write_through_use(*use_id),
                phase: AccessPhase::Ordinary,
            }])
        }
        EventKind::CallArgument { argument, .. } => Ok(vec![AccessFact {
            use_id: Some(argument.use_id),
            place: argument.place,
            kind: argument.access,
            definition: false,
            phase: if argument.reserve_then_activate {
                AccessPhase::Reserve
            } else {
                AccessPhase::Ordinary
            },
        }]),
        EventKind::CallEffect(effect) => Ok(effect
            .arguments
            .iter()
            .filter(|argument| argument.reserve_then_activate)
            .map(|argument| AccessFact {
                use_id: Some(argument.use_id),
                place: argument.place,
                kind: AccessKind::Exclusive,
                definition: false,
                phase: AccessPhase::Activate,
            })
            .collect()),
        EventKind::LoanIssue { loan } => {
            let loan = &problem.loans()[loan.index()];
            Ok(if loan.kind == AccessKind::Exclusive {
                vec![AccessFact {
                    use_id: None,
                    place: loan.place,
                    kind: loan.kind,
                    definition: false,
                    phase: AccessPhase::LoanIssue,
                }]
            } else {
                Vec::new()
            })
        }
        EventKind::ExclusiveAlias { source, .. }
        | EventKind::ExclusiveAliasFromPlace { source, .. }
            if origins.is_initial_alias_event(event.id) =>
        {
            // Issuing a mutable alias is itself an exclusive access to the represented
            // source. The later alias loan describes the capability; this event checks that
            // issuance does not overlap an already-live loan.
            Ok(vec![AccessFact {
                use_id: None,
                place: *source,
                kind: AccessKind::Exclusive,
                definition: false,
                phase: AccessPhase::Ordinary,
            }])
        }
        _ => Ok(Vec::new()),
    }
}

fn access_conflict_overlap(
    problem: &BorrowProblem,
    origins: &OriginSolution,
    access: &AccessFact,
    access_origins: &[ValueOriginId],
    loan: &LoanFact,
    selection: bool,
    replaces_capture_subject: bool,
) -> Result<Option<(PlaceOverlap, OriginOverlapDecision)>, InfrastructureFailure> {
    let Some(access_place) = problem.places().get(access.place.index()) else {
        return Ok(None);
    };
    let Some(loan_place) = problem.places().get(loan.place.index()) else {
        return Ok(None);
    };
    let structural_overlap = access_place.overlap(loan_place);
    let projected_origins = (selection && !access_place.projections.is_empty()).then(|| {
        origins
            .relations()
            .include_projected_children(access_origins, &access_place.projections)
    });
    let access_origins = projected_origins.as_deref().unwrap_or(access_origins);
    if replaces_capture_subject {
        return Ok(Some((
            PlaceOverlap::Overlap,
            origins
                .relations()
                .query_overlap(access_origins, &loan.origins)?,
        )));
    }
    if structural_overlap == PlaceOverlap::Disjoint
        && access_place.root == loan_place.root
        && ((loan_place.projections.len() == 1
            && matches!(
                loan_place.projections.last(),
                Some(
                    super::super::problem::ProjectionElem::Discriminant
                        | super::super::problem::ProjectionElem::Selection
                )
            ))
            || (access_place.projections.len() == 1
                && matches!(
                    access_place.projections.last(),
                    Some(
                        super::super::problem::ProjectionElem::Discriminant
                            | super::super::problem::ProjectionElem::Selection
                    )
                )))
    {
        return Ok(None);
    }
    // A definition writes the binding's own slot, not the referent carried by
    // the value it installs. An unrelated temporary cannot invalidate a hold.
    if access.definition && structural_overlap == PlaceOverlap::Disjoint {
        return Ok(None);
    }
    // A selection marker protects the identity of its parent slot, not all values
    // reachable through it. Independently fresh generations remain distinct even
    // when an aggregate-child relation records that one contains the other.
    let selection_marker = selection
        && matches!(
            loan_place.projections.last(),
            Some(
                super::super::problem::ProjectionElem::Selection
                    | super::super::problem::ProjectionElem::Discriminant
            )
        );
    let nested_parent_known = loan_place.projections.len() <= 1
        || loan.issue_event.is_some_and(|event| {
            let parent_path = &loan_place.projections[..loan_place.projections.len() - 1];
            problem.places().iter().any(|place| {
                place.root == loan_place.root
                    && place.projections.as_ref() == parent_path
                    && origins.has_exact_origins_after_event(event, place.id)
            })
        });
    if selection_marker
        && nested_parent_known
        && origins
            .relations()
            .selection_parent_is_distinct_from_child(&loan.origins, access_origins)
    {
        return Ok(None);
    }
    let origin_overlap = origins
        .relations()
        .query_overlap(access_origins, &loan.origins)?;

    let whole_prefix = structural_overlap == PlaceOverlap::Overlap
        && ((selection && access_place.projections.len() < loan_place.projections.len())
            || ((loan.reserve_then_activate
                || matches!(access.phase, AccessPhase::Reserve | AccessPhase::Activate))
                && access_place.projections.is_empty() != loan_place.projections.is_empty()));
    if matches!(origin_overlap, OriginOverlapDecision::Disjoint(_)) && !whole_prefix {
        // A proven-disjoint origin is a different value generation. This exclusion applies to
        // projected places as well: structural place overlap alone cannot reconnect an old
        // projected value after its binding has been replaced.
        return Ok(None);
    }

    Ok(Some((structural_overlap, origin_overlap)))
}

fn origins_for_access(
    problem: &BorrowProblem,
    origins: &OriginSolution,
    event: EventId,
    place: PlaceId,
) -> Box<[ValueOriginId]> {
    origins.origins_for_place_after_event(problem, event, place)
}

fn call_argument_origins(
    problem: &BorrowProblem,
    origins: &OriginSolution,
    graph: &EventGraph,
    argument: &super::super::problem::CallArgument,
) -> Box<[ValueOriginId]> {
    let event = graph
        .event_by_use
        .get(&argument.use_id)
        .expect("validated call arguments have an owning event");
    origins_for_access(problem, origins, *event, argument.place)
}

fn jump_source_origins(
    problem: &BorrowProblem,
    origins: &OriginSolution,
    terminator: &Event,
    source: PlaceId,
) -> Box<[ValueOriginId]> {
    for block in &problem.control_flow().blocks {
        let Some(terminator_index) = block
            .events
            .iter()
            .position(|event| *event == terminator.id)
        else {
            continue;
        };
        for event_id in block.events[..terminator_index].iter().rev() {
            let Some(event) = problem.events().get(event_id.index()) else {
                continue;
            };
            let EventKind::Access { use_id } = &event.kind else {
                continue;
            };
            let Some(use_row) = problem.uses().get(use_id.index()) else {
                continue;
            };
            if use_row.kind == UseKind::Read && use_row.place == source {
                return origins_for_access(problem, origins, event.id, source);
            }
        }
    }
    Box::new([])
}

fn derive_alias_loans(
    problem: &BorrowProblem,
    origins: &OriginSolution,
    graph: &EventGraph,
    first_id: usize,
) -> Result<Vec<LoanFact>, InfrastructureFailure> {
    let mut result = Vec::new();
    for event in problem.events() {
        let Some((kind, source, destination)) = alias_event(event) else {
            continue;
        };
        if !origins.is_initial_alias_event(event.id) {
            continue;
        }
        let source_origins = origins_for_access(problem, origins, event.id, source);
        let kills = holder_kills(problem, origins, graph, event.id, destination);
        let uses = holder_uses(problem, origins, graph, event.id, destination, &kills)?;
        let holder_is_compiler_temporary = problem
            .places()
            .get(destination.index())
            .and_then(|place| problem.bindings().get(place.root.index()))
            .is_some_and(|binding| binding.compiler_temporary);
        if holder_is_compiler_temporary
            && !uses.is_empty()
            && uses
                .iter()
                .all(|use_id| graph.call_argument_uses.contains(use_id))
        {
            // The call-argument loan owns this exact temporary interval. An alias loan whose
            // holder is observed only as a call argument would otherwise create a second,
            // loop-carried static loan for the same compiler temporary.
            continue;
        }
        let id = next_loan_id(first_id + result.len())?;
        result.push(LoanFact {
            id,
            kind,
            issued_at: event.point,
            issue_event: Some(event.id),
            place: source,
            origins: source_origins,
            holders: vec![destination].into_boxed_slice(),
            uses: uses.into_boxed_slice(),
            kills,
            until_event: None,
            reserve_then_activate: false,
            live_points: Box::new([]),
        });
    }
    for loan in &mut result {
        loan.live_points = graph.live_points(problem, loan).into_boxed_slice();
    }
    Ok(result)
}

fn derive_provenance_loans(
    problem: &BorrowProblem,
    origins: &OriginSolution,
    graph: &EventGraph,
    first_id: usize,
) -> Result<Vec<LoanFact>, InfrastructureFailure> {
    let mut result = Vec::new();
    for event in problem.events() {
        match &event.kind {
            EventKind::Terminator {
                kind: super::super::problem::TerminatorEventKind::Jump { arguments, .. },
            } => {
                for argument in arguments.iter() {
                    let destination = argument.destination.place();
                    let source_origins =
                        jump_source_origins(problem, origins, event, argument.source);
                    push_provenance_loan(
                        problem,
                        origins,
                        graph,
                        &mut result,
                        first_id,
                        ProvenanceLoanSpec {
                            event,
                            kind: AccessKind::Shared,
                            source: argument.source,
                            holder: destination,
                            loan_origins: source_origins,
                            fallback_origin: None,
                        },
                    )?;
                }
            }
            EventKind::AliasFromPlace {
                source,
                destination,
            }
            | EventKind::ExclusiveAliasFromPlace {
                source,
                destination,
            }
            | EventKind::Alias {
                source,
                destination,
                ..
            }
            | EventKind::ExclusiveAlias {
                source,
                destination,
                ..
            } if origins.is_slot_rebind_event(event.id) => {
                // A mutable destination can remain slot-backed after an alias-valued rebind.
                // Preserve the represented value relationship without turning the raw HIR
                // event into a new write-through exclusive capability.
                // A slot-backed alias-valued rebind creates its new provenance relationship
                // from the value being assigned. The destination may also retain an
                // alias-backed alternative after a CFG join, so using its union here would
                // incorrectly attach stale origins to the new loan.
                let destination_place = destination.place();
                let source_origins = provenance_source_origins(problem, origins, event, *source);
                push_provenance_loan(
                    problem,
                    origins,
                    graph,
                    &mut result,
                    first_id,
                    ProvenanceLoanSpec {
                        event,
                        kind: AccessKind::Shared,
                        source: *source,
                        holder: destination_place,
                        loan_origins: source_origins,
                        fallback_origin: None,
                    },
                )?;
            }
            EventKind::Projection {
                destination,
                origin,
                source,
                ..
            } => {
                let destination_place = destination.place();
                let output_origins = origins
                    .origins_after_event(event.id, destination_place)
                    .map(|origins| origins.to_vec())
                    .unwrap_or_else(|| {
                        origins_for_access(problem, origins, event.id, *source).to_vec()
                    });
                push_provenance_loan(
                    problem,
                    origins,
                    graph,
                    &mut result,
                    first_id,
                    ProvenanceLoanSpec {
                        event,
                        kind: AccessKind::Shared,
                        source: *source,
                        holder: destination_place,
                        loan_origins: if output_origins.is_empty() {
                            origins_for_access(problem, origins, event.id, *source)
                        } else {
                            output_origins.into_boxed_slice()
                        },
                        fallback_origin: Some(*origin),
                    },
                )?;
            }
            EventKind::Rebind {
                destination,
                value: RebindValue::AliasFromPlace(source),
            } => {
                // Produced values keep shared provenance independently of the destination's
                // binding role, including a write through an existing alias.
                let destination_place = destination.place();
                let source_origins = provenance_source_origins(problem, origins, event, *source);
                push_provenance_loan(
                    problem,
                    origins,
                    graph,
                    &mut result,
                    first_id,
                    ProvenanceLoanSpec {
                        event,
                        kind: AccessKind::Shared,
                        source: *source,
                        holder: destination_place,
                        loan_origins: source_origins,
                        fallback_origin: None,
                    },
                )?;
            }
            EventKind::Aggregate {
                destination,
                fields,
                ..
            } => {
                let destination_place = destination.place();
                for field in fields {
                    let holder = projection_place(problem, destination_place, field.projection)
                        .unwrap_or(destination_place);
                    let field_origins =
                        origins_for_access(problem, origins, event.id, field.source);
                    push_provenance_loan(
                        problem,
                        origins,
                        graph,
                        &mut result,
                        first_id,
                        ProvenanceLoanSpec {
                            event,
                            kind: AccessKind::Shared,
                            source: field.source,
                            holder,
                            loan_origins: field_origins,
                            fallback_origin: None,
                        },
                    )?;
                }
            }
            EventKind::CallEffect(effect) => {
                for result_row in &effect.results {
                    let Some(origin_row) = problem.origins().get(result_row.origin.index()) else {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::BorrowChecking,
                            format!(
                                "Boracle loan solver cannot locate call-result origin {:?}",
                                result_row.origin
                            ),
                        ));
                    };
                    let super::super::problem::OriginKind::CallResult { provenance, .. } =
                        &origin_row.kind
                    else {
                        continue;
                    };
                    match provenance {
                        super::super::problem::CallResultProvenance::Fresh => {}
                        super::super::problem::CallResultProvenance::AliasParams(indices) => {
                            for index in indices {
                                let Some(argument) = effect.arguments.get(*index) else {
                                    continue;
                                };
                                push_provenance_loan(
                                    problem,
                                    origins,
                                    graph,
                                    &mut result,
                                    first_id,
                                    ProvenanceLoanSpec {
                                        event,
                                        kind: AccessKind::Shared,
                                        source: argument.place,
                                        holder: result_row.destination.place(),
                                        loan_origins: call_argument_origins(
                                            problem, origins, graph, argument,
                                        ),
                                        fallback_origin: None,
                                    },
                                )?;
                            }
                        }
                        super::super::problem::CallResultProvenance::Alias(_)
                        | super::super::problem::CallResultProvenance::Unknown(_) => {
                            let result_origins = origins_for_access(
                                problem,
                                origins,
                                event.id,
                                result_row.destination.place(),
                            );
                            let arguments = effect
                                .arguments
                                .iter()
                                .map(Some)
                                .chain(effect.arguments.is_empty().then_some(None));
                            for argument in arguments {
                                let source_origins = argument
                                    .map(|argument| {
                                        call_argument_origins(problem, origins, graph, argument)
                                    })
                                    .unwrap_or_else(|| result_origins.clone());
                                let loan_origins = if matches!(
                                    provenance,
                                    super::super::problem::CallResultProvenance::Unknown(_)
                                ) || source_origins.is_empty()
                                {
                                    result_origins.clone()
                                } else {
                                    source_origins
                                };
                                push_provenance_loan(
                                    problem,
                                    origins,
                                    graph,
                                    &mut result,
                                    first_id,
                                    ProvenanceLoanSpec {
                                        event,
                                        kind: AccessKind::Shared,
                                        source: argument
                                            .map_or(result_row.destination.place(), |argument| {
                                                argument.place
                                            }),
                                        holder: result_row.destination.place(),
                                        loan_origins,
                                        fallback_origin: None,
                                    },
                                )?;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    for loan in &mut result {
        loan.live_points = graph.live_points(problem, loan).into_boxed_slice();
    }
    Ok(result)
}

fn provenance_source_origins(
    problem: &BorrowProblem,
    origins: &OriginSolution,
    event: &Event,
    source: PlaceId,
) -> Box<[ValueOriginId]> {
    let explicit_origins = match &event.kind {
        EventKind::Alias { origins, .. } | EventKind::ExclusiveAlias { origins, .. } => {
            Some(origins.as_ref())
        }
        _ => None,
    };
    if let Some(explicit_origins) = explicit_origins
        && !explicit_origins.is_empty()
    {
        return explicit_origins.to_vec().into_boxed_slice();
    }
    origins_for_access(problem, origins, event.id, source)
}

struct ProvenanceLoanSpec<'a> {
    event: &'a Event,
    kind: AccessKind,
    source: PlaceId,
    holder: PlaceId,
    loan_origins: Box<[ValueOriginId]>,
    fallback_origin: Option<ValueOriginId>,
}

fn push_provenance_loan(
    problem: &BorrowProblem,
    origins: &OriginSolution,
    graph: &EventGraph,
    result: &mut Vec<LoanFact>,
    first_id: usize,
    spec: ProvenanceLoanSpec<'_>,
) -> Result<(), InfrastructureFailure> {
    let ProvenanceLoanSpec {
        event,
        kind,
        source,
        holder,
        mut loan_origins,
        fallback_origin,
    } = spec;
    if loan_origins.is_empty()
        && let Some(origin) = fallback_origin
    {
        loan_origins = vec![origin].into_boxed_slice();
    }
    if result.iter().any(|loan| {
        loan.issue_event == Some(event.id)
            && loan.kind == kind
            && loan.holders.as_ref() == [holder]
            && loan.origins.as_ref() == loan_origins.as_ref()
    }) {
        return Ok(());
    }
    let kills = holder_kills(problem, origins, graph, event.id, holder);
    let uses = holder_uses(problem, origins, graph, event.id, holder, &kills)?;
    let id = next_loan_id(first_id + result.len())?;
    result.push(LoanFact {
        id,
        kind,
        issued_at: event.point,
        issue_event: Some(event.id),
        place: source,
        origins: loan_origins,
        holders: vec![holder].into_boxed_slice(),
        uses: uses.into_boxed_slice(),
        kills,
        until_event: None,
        reserve_then_activate: false,
        live_points: Box::new([]),
    });
    let loan = result.last_mut().ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::BorrowChecking,
            "Boracle provenance loan was not inserted",
        )
    })?;
    loan.live_points = graph.live_points(problem, loan).into_boxed_slice();
    Ok(())
}

fn projection_place(
    problem: &BorrowProblem,
    base: PlaceId,
    projection: super::super::problem::ProjectionElem,
) -> Option<PlaceId> {
    let base = problem.places().get(base.index())?;
    problem.places().iter().find_map(|place| {
        (place.root == base.root
            && place.projections.len() == base.projections.len() + 1
            && place.projections.starts_with(&base.projections)
            && place.projections.last().copied() == Some(projection))
        .then_some(place.id)
    })
}

fn alias_event(event: &Event) -> Option<(AccessKind, PlaceId, PlaceId)> {
    match event.kind {
        EventKind::Alias {
            source,
            destination,
            ..
        }
        | EventKind::AliasFromPlace {
            source,
            destination,
        } => Some((AccessKind::Shared, source, destination.place())),
        EventKind::ExclusiveAlias {
            source,
            destination,
            ..
        }
        | EventKind::ExclusiveAliasFromPlace {
            source,
            destination,
        } => Some((AccessKind::Exclusive, source, destination.place())),
        _ => None,
    }
}

fn derive_call_argument_loans(
    problem: &BorrowProblem,
    origins: &OriginSolution,
    graph: &EventGraph,
    genuine_loans: &[LoanFact],
) -> Result<Vec<LoanFact>, InfrastructureFailure> {
    let mut result = Vec::new();
    for event in problem.events() {
        if let EventKind::CallArgument { argument, call, .. } = &event.kind {
            let until_event = graph.call_end_event(*call).or(Some(event.id));
            let primary_origins = origins_for_access(problem, origins, event.id, argument.place);
            let id = next_loan_id(genuine_loans.len() + result.len())?;
            result.push(call_argument_loan(
                event,
                argument,
                argument.place,
                until_event,
                primary_origins.clone(),
                id,
            ));
            if argument.access != AccessKind::Shared
                || !until_event.is_some_and(|end| {
                    matches!(&problem.events()[end.index()].kind,
                    EventKind::CallEffect(effect)
                        if effect.arguments.iter().any(|other| other.reserve_then_activate))
                })
            {
                continue;
            }
            let carried_start = result.len();
            for loan in genuine_loans {
                if loan.kind != AccessKind::Shared
                    || loan.origins == primary_origins
                    || !loan.holders.iter().any(|&holder| {
                        places_cover(problem, holder, argument.place)
                            || places_cover(problem, argument.place, holder)
                    })
                    || !loan.issue_event.is_some_and(|issue| {
                        graph.reaches_without_kill(problem, issue, event.id, &loan.kills)
                    })
                    || result[carried_start..]
                        .iter()
                        .any(|carried| carried.origins == loan.origins)
                {
                    continue;
                }
                let id = next_loan_id(genuine_loans.len() + result.len())?;
                result.push(call_argument_loan(
                    event,
                    argument,
                    loan.place,
                    until_event,
                    loan.origins.clone(),
                    id,
                ));
            }
        }
    }
    for loan in &mut result {
        loan.live_points = graph.live_points(problem, loan).into_boxed_slice();
    }
    Ok(result)
}

fn call_argument_loan(
    event: &Event,
    argument: &super::super::problem::CallArgument,
    place: PlaceId,
    until_event: Option<EventId>,
    origins: Box<[ValueOriginId]>,
    id: LoanId,
) -> LoanFact {
    LoanFact {
        id,
        kind: argument.access,
        issued_at: event.point,
        issue_event: Some(event.id),
        place,
        origins,
        holders: vec![argument.place].into_boxed_slice(),
        uses: vec![argument.use_id].into_boxed_slice(),
        kills: Box::new([]),
        until_event,
        reserve_then_activate: argument.reserve_then_activate,
        live_points: Box::new([]),
    }
}

fn next_loan_id(index: usize) -> Result<LoanId, InfrastructureFailure> {
    u32::try_from(index).map(LoanId::new).map_err(|_| {
        InfrastructureFailure::internal(
            CompilerStage::BorrowChecking,
            "Boracle loan table is larger than u32::MAX",
        )
    })
}

fn holder_uses(
    problem: &BorrowProblem,
    origins: &OriginSolution,
    graph: &EventGraph,
    issue_event: EventId,
    holder: PlaceId,
    kills: &[PointId],
) -> Result<Vec<UseId>, InfrastructureFailure> {
    let mut uses = Vec::new();
    for use_row in problem.uses() {
        let Some(event_id) = graph.event_by_use.get(&use_row.id).copied() else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::BorrowChecking,
                format!(
                    "Boracle loan solver cannot locate owner of holder use {:?}",
                    use_row.id
                ),
            ));
        };
        if event_id == issue_event || !places_cover(problem, holder, use_row.place) {
            continue;
        }
        if use_replaces_generation(use_row) && !origins.is_write_through_use(use_row.id) {
            continue;
        }
        if graph.reaches_without_kill(problem, issue_event, event_id, kills) {
            uses.push(use_row.id);
        }
    }
    uses.sort_by_key(|use_id| use_id.raw());
    uses.dedup();
    Ok(uses)
}

fn holder_kills(
    problem: &BorrowProblem,
    origins: &OriginSolution,
    graph: &EventGraph,
    issue_event: EventId,
    holder: PlaceId,
) -> Box<[PointId]> {
    let mut kills = Vec::new();
    for event in problem.events() {
        if event.id == issue_event
            || !graph.reaches_without_kill(problem, issue_event, event.id, &[])
        {
            continue;
        }
        let kills_holder = match &event.kind {
            EventKind::ScopeExit { bindings } => problem
                .places()
                .get(holder.index())
                .is_some_and(|place| bindings.contains(&place.root)),
            EventKind::Access { use_id } => {
                problem.uses().get(use_id.index()).is_some_and(|use_row| {
                    use_row.kind.is_write()
                        && use_replaces_generation(use_row)
                        && graph.call_result_confirmation_owner(problem, event, use_row)
                            != Some(issue_event)
                        && !origins.is_write_through_use(*use_id)
                        && places_overlap(problem, holder, use_row.place) != PlaceOverlap::Disjoint
                })
            }
            EventKind::CallEffect(effect) => effect.results.iter().any(|result| {
                let destination = result.destination.place();
                !origins.is_write_through_destination(event.id, destination)
                    && places_overlap(problem, holder, destination) != PlaceOverlap::Disjoint
            }),
            _ if origins.is_write_through_event(event.id) => false,
            _ => event_destination(event).is_some_and(|destination| {
                places_overlap(problem, holder, destination) != PlaceOverlap::Disjoint
            }),
        };
        if kills_holder {
            kills.push(event.point);
        }
    }
    kills.sort_by_key(|point| point.raw());
    kills.dedup();
    kills.into_boxed_slice()
}

fn event_destination(event: &Event) -> Option<PlaceId> {
    match &event.kind {
        EventKind::Fresh { destination, .. }
        | EventKind::Copy { destination, .. }
        | EventKind::Projection { destination, .. }
        | EventKind::Rebind { destination, .. }
        | EventKind::Aggregate { destination, .. }
        | EventKind::Alias { destination, .. }
        | EventKind::AliasFromPlace { destination, .. }
        | EventKind::ExclusiveAlias { destination, .. }
        | EventKind::ExclusiveAliasFromPlace { destination, .. } => Some(destination.place()),
        _ => None,
    }
}

fn use_replaces_generation(use_row: &Use) -> bool {
    use_row.definition
        || use_row
            .kind
            .binding_destination()
            .is_some_and(super::super::problem::BindingDestination::defines)
}

fn places_cover(problem: &BorrowProblem, holder: PlaceId, observed: PlaceId) -> bool {
    let Some(holder) = problem.places().get(holder.index()) else {
        return false;
    };
    let Some(observed) = problem.places().get(observed.index()) else {
        return false;
    };
    holder.root == observed.root
        && holder.projections.len() <= observed.projections.len()
        && observed.projections.starts_with(&holder.projections)
}

fn places_overlap(problem: &BorrowProblem, left: PlaceId, right: PlaceId) -> PlaceOverlap {
    let Some(left) = problem.places().get(left.index()) else {
        return PlaceOverlap::Conservative;
    };
    let Some(right) = problem.places().get(right.index()) else {
        return PlaceOverlap::Conservative;
    };
    left.overlap(right)
}

struct EventGraph {
    events_by_block: BTreeMap<BlockId, Vec<EventId>>,
    successors: BTreeMap<BlockId, Vec<BlockId>>,
    event_location: BTreeMap<EventId, (BlockId, usize)>,
    event_by_use: BTreeMap<UseId, EventId>,
    call_effect_events: BTreeMap<super::super::problem::CallId, EventId>,
    call_argument_uses: BTreeSet<UseId>,
    exclusive_liveness: ExclusiveLoanLiveness,
}

impl EventGraph {
    fn new(
        problem: &BorrowProblem,
        exclusive_liveness: ExclusiveLoanLiveness,
    ) -> Result<Self, InfrastructureFailure> {
        let mut events_by_block = BTreeMap::new();
        let mut event_location = BTreeMap::new();
        for block in &problem.control_flow().blocks {
            events_by_block.insert(block.id, block.events.to_vec());
            for (index, event) in block.events.iter().enumerate() {
                event_location.insert(*event, (block.id, index));
            }
        }

        let mut event_by_use = BTreeMap::new();
        let mut call_effect_events = BTreeMap::new();
        let mut call_argument_uses = BTreeSet::new();
        for event in problem.events() {
            match &event.kind {
                EventKind::Access { use_id } => {
                    event_by_use.insert(*use_id, event.id);
                }
                EventKind::CallArgument { call, argument, .. } => {
                    event_by_use.insert(argument.use_id, event.id);
                    call_argument_uses.insert(argument.use_id);
                    let _ = call;
                }
                EventKind::CallEffect(effect) => {
                    call_effect_events.insert(effect.call, event.id);
                }
                _ => {}
            }
        }

        let mut successors = BTreeMap::new();
        for block in &problem.control_flow().blocks {
            successors.insert(block.id, Vec::new());
        }
        for edge in &problem.control_flow().edges {
            successors.entry(edge.from).or_default().push(edge.to);
        }
        for targets in successors.values_mut() {
            targets.sort_by_key(|block| block.raw());
            targets.dedup();
        }

        if event_location.len() != problem.events().len() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::BorrowChecking,
                "Boracle loan solver found an event without CFG ownership",
            ));
        }
        Ok(Self {
            events_by_block,
            successors,
            event_location,
            event_by_use,
            call_effect_events,
            call_argument_uses,
            exclusive_liveness,
        })
    }

    fn call_result_confirmation_owner(
        &self,
        problem: &BorrowProblem,
        event: &Event,
        use_row: &Use,
    ) -> Option<EventId> {
        let destination = use_row.kind.binding_destination()?;
        let &(block, event_index) = self.event_location.get(&event.id)?;
        let events = self.events_by_block.get(&block)?;
        // CallEffect installs the value and its provenance before the trailing write checks.
        // Only the first matching confirmation belongs to that installation, not a later write.
        for previous_id in events[..event_index].iter().rev() {
            let previous = &problem.events()[previous_id.index()];
            match &previous.kind {
                EventKind::Access { use_id } => {
                    let previous_use = &problem.uses()[use_id.index()];
                    if previous_use.kind.is_write()
                        && places_overlap(problem, destination.place(), previous_use.place)
                            != PlaceOverlap::Disjoint
                    {
                        return None;
                    }
                }
                EventKind::CallEffect(effect) => {
                    return effect
                        .results
                        .iter()
                        .any(|result| result.destination == destination)
                        .then_some(previous.id);
                }
                _ => return None,
            }
        }
        None
    }

    fn explicit_loan(
        &self,
        problem: &BorrowProblem,
        origins: &OriginSolution,
        loan: &Loan,
    ) -> Result<LoanFact, InfrastructureFailure> {
        let issue_event = problem.events().iter().find_map(|event| {
            matches!(event.kind, EventKind::LoanIssue { loan: id } if id == loan.id)
                .then_some(event.id)
        });
        let Some(issue_event) = issue_event else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::BorrowChecking,
                format!(
                    "Boracle loan solver cannot locate issue event for loan {:?}",
                    loan.id
                ),
            ));
        };
        let loan_origins = if loan.origins.is_empty() {
            origins_for_access(problem, origins, issue_event, loan.place)
        } else {
            loan.origins.clone()
        };
        let mut fact = LoanFact {
            id: loan.id,
            kind: loan.kind,
            issued_at: loan.issued_at,
            issue_event: Some(issue_event),
            place: loan.place,
            origins: loan_origins,
            holders: loan.holders.clone(),
            uses: loan.uses.clone(),
            kills: loan.kills.clone(),
            until_event: None,
            reserve_then_activate: false,
            live_points: Box::new([]),
        };
        fact.live_points = self.live_points(problem, &fact).into_boxed_slice();
        Ok(fact)
    }

    fn call_end_event(&self, call: super::super::problem::CallId) -> Option<EventId> {
        self.call_effect_events.get(&call).copied()
    }

    fn access_origins(
        &self,
        problem: &BorrowProblem,
        origins: &OriginSolution,
        event: &Event,
        access: &AccessFact,
    ) -> Box<[ValueOriginId]> {
        origins_for_access(problem, origins, event.id, access.place)
    }

    // Its counterpart is boracle/oracle/conflicts.rs:31 exercise_capabilities.
    // Independence contract: boracle/oracle/mod.rs:5-6 and docs/developer-docs/memory-management/boracle/boracle-operational-oracle.mtf:22; differential evidence: boracle/tests/differential.rs:21-32.
    fn loan_live_at_event(
        &self,
        problem: &BorrowProblem,
        loan: &LoanFact,
        target_event: EventId,
    ) -> bool {
        let Some(issue_event) = loan.issue_event else {
            return false;
        };
        if issue_event == target_event {
            return loan.until_event.is_some();
        }
        if !self.reaches_without_kill(problem, issue_event, target_event, &loan.kills) {
            return false;
        }
        if problem
            .events()
            .get(target_event.index())
            .is_some_and(|event| loan.kills.contains(&event.point))
        {
            // The access that replaces a holder is still protected by the old loan. The kill
            // takes effect only after that event has been checked for a conflict.
            return true;
        }
        if let Some(until_event) = loan.until_event {
            return target_event == until_event
                || self.reaches_before_barrier(
                    problem,
                    issue_event,
                    target_event,
                    until_event,
                    &loan.kills,
                );
        }
        if loan.kind == AccessKind::Exclusive
            && loan.uses.is_empty()
            && self.exclusive_liveness == ExclusiveLoanLiveness::Conservative
        {
            // The reference rule keeps a dead exclusive capability conservative. The named
            // dead-exclusive experiment opts into use-driven liveness instead.
            return true;
        }
        self.keeping_use(problem, loan, target_event).is_some()
    }

    fn live_points(&self, problem: &BorrowProblem, loan: &LoanFact) -> Vec<PointId> {
        let mut points = problem
            .points()
            .iter()
            .filter(|point| {
                self.events_by_block
                    .get(&point.block)
                    .into_iter()
                    .flatten()
                    .any(|event_id| {
                        problem.events().get(event_id.index()).is_some_and(|event| {
                            event.point == point.id
                                && self.loan_live_at_event(problem, loan, *event_id)
                        })
                    })
            })
            .map(|point| point.id)
            .collect::<Vec<_>>();
        points.sort_by_key(|point| point.raw());
        points.dedup();
        points
    }

    fn keeping_use(
        &self,
        problem: &BorrowProblem,
        loan: &LoanFact,
        target_event: EventId,
    ) -> Option<UseId> {
        if loan.until_event == Some(target_event) {
            // The argument's authored use keeps its loan through the effect.
            return loan.uses.first().copied();
        }
        loan.uses
            .iter()
            .copied()
            .filter(|use_id| {
                self.event_by_use.get(use_id).is_some_and(|&use_event| {
                    use_event != target_event
                        && self.reaches_without_kill(problem, target_event, use_event, &loan.kills)
                })
            })
            .min_by_key(|use_id| use_id.raw())
    }

    fn reaches_before_barrier(
        &self,
        problem: &BorrowProblem,
        from_event: EventId,
        target_event: EventId,
        barrier_event: EventId,
        kills: &[PointId],
    ) -> bool {
        let Some(&(from_block, from_index)) = self.event_location.get(&from_event) else {
            return false;
        };
        let mut queue = VecDeque::from([(from_block, from_index + 1)]);
        let mut visited = BTreeSet::new();
        while let Some((block, index)) = queue.pop_front() {
            if !visited.insert((block, index)) {
                continue;
            }
            let Some(events) = self.events_by_block.get(&block) else {
                continue;
            };
            if index >= events.len() {
                queue.extend(
                    self.successors
                        .get(&block)
                        .into_iter()
                        .flatten()
                        .map(|successor| (*successor, 0)),
                );
                continue;
            }
            let event_id = events[index];
            if event_id == barrier_event {
                continue;
            }
            if event_id == target_event {
                return true;
            }
            let Some(event) = problem.events().get(event_id.index()) else {
                continue;
            };
            if kills.contains(&event.point) {
                continue;
            }
            queue.push_back((block, index + 1));
        }
        false
    }

    fn reaches_without_kill(
        &self,
        problem: &BorrowProblem,
        from_event: EventId,
        target_event: EventId,
        kills: &[PointId],
    ) -> bool {
        let Some(&(from_block, from_index)) = self.event_location.get(&from_event) else {
            return false;
        };
        let mut queue = VecDeque::from([(from_block, from_index + 1)]);
        let mut visited = BTreeSet::new();
        while let Some((block, index)) = queue.pop_front() {
            if !visited.insert((block, index)) {
                continue;
            }
            let Some(events) = self.events_by_block.get(&block) else {
                continue;
            };
            if index >= events.len() {
                queue.extend(
                    self.successors
                        .get(&block)
                        .into_iter()
                        .flatten()
                        .map(|successor| (*successor, 0)),
                );
                continue;
            }
            let event_id = events[index];
            if event_id == target_event {
                return true;
            }
            let Some(event) = problem.events().get(event_id.index()) else {
                continue;
            };
            if kills.contains(&event.point) {
                continue;
            }
            queue.push_back((block, index + 1));
        }
        false
    }
}
