//! Atomic validation for normalized BorrowProblem input.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;

use super::LoanId;
use super::RebindValue;
use super::{
    BlockId, BorrowProblem, CallArgument, CallId, CallResultProvenance, Event, EventId, EventKind,
    OriginKind, TerminatorEventKind,
};
use super::{PlaceId, PointId, ValueOriginId};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;

fn internal_failure(message: impl Into<Box<str>>) -> InfrastructureFailure {
    InfrastructureFailure::internal(CompilerStage::BorrowChecking, message)
}

fn validate_dense_ids<T>(
    rows: &[T],
    kind: &str,
    id: impl Fn(&T) -> u32,
) -> Result<(), InfrastructureFailure> {
    for (index, row) in rows.iter().enumerate() {
        let expected = u32::try_from(index)
            .map_err(|_| internal_failure(format!("{kind} table is larger than u32::MAX rows")))?;
        let actual = id(row);
        if actual != expected {
            return Err(internal_failure(format!(
                "{kind} IDs must be dense: row {index} has ID {actual}, expected {expected}"
            )));
        }
    }
    Ok(())
}

fn require_index(
    id: impl FnOnce() -> usize,
    len: usize,
    kind: &str,
    raw: u32,
) -> Result<usize, InfrastructureFailure> {
    let index = id();
    if index >= len {
        return Err(internal_failure(format!(
            "{kind} ID {raw} is outside the {len}-row problem table"
        )));
    }
    Ok(index)
}

fn validate_sorted_unique<T: Ord + Debug>(
    values: &[T],
    owner: &str,
) -> Result<(), InfrastructureFailure> {
    for pair in values.windows(2) {
        if pair[0] >= pair[1] {
            return Err(internal_failure(format!(
                "{owner} references must be strictly sorted and unique: {:?} then {:?}",
                pair[0], pair[1]
            )));
        }
    }
    Ok(())
}

fn validate_origin_set(
    origins: &[ValueOriginId],
    origin_count: usize,
    owner: &str,
) -> Result<(), InfrastructureFailure> {
    validate_sorted_unique(origins, owner)?;
    for origin in origins {
        require_index(
            || origin.index(),
            origin_count,
            "value-origin",
            origin.raw(),
        )?;
    }
    if origins.is_empty() {
        return Err(internal_failure(format!(
            "{owner} must name at least one value origin"
        )));
    }
    Ok(())
}

fn validate_point(
    point: PointId,
    point_count: usize,
    owner: &str,
) -> Result<(), InfrastructureFailure> {
    require_index(|| point.index(), point_count, "program-point", point.raw())
        .map(|_| ())
        .map_err(|error| internal_failure(format!("{owner}: {}", error.message)))
}

pub(super) fn validate(problem: &BorrowProblem) -> Result<(), InfrastructureFailure> {
    let flow = problem.control_flow();
    let bindings = problem.bindings();
    let points = problem.points();
    let places = problem.places();
    let origins = problem.origins();
    let loans = problem.loans();
    let uses = problem.uses();
    let calls = problem.calls();
    let events = problem.events();
    let blocks = &flow.blocks;

    if blocks.is_empty() {
        return Err(internal_failure(
            "a borrow problem must contain at least one CFG block",
        ));
    }
    if points.is_empty() {
        return Err(internal_failure(
            "a borrow problem must contain at least one program point",
        ));
    }

    validate_dense_ids(bindings, "binding", |binding| binding.id.raw())?;
    validate_dense_ids(blocks, "CFG block", |block| block.id.raw())?;
    validate_dense_ids(points, "program-point", |point| point.id.raw())?;
    validate_dense_ids(places, "place", |place| place.id.raw())?;
    validate_dense_ids(origins, "value-origin", |origin| origin.id.raw())?;
    validate_dense_ids(loans, "loan", |loan| loan.id.raw())?;
    validate_dense_ids(uses, "use", |use_row| use_row.id.raw())?;
    validate_dense_ids(calls, "call", |call| call.id.raw())?;
    validate_dense_ids(events, "event", |event| event.id.raw())?;
    for binding in bindings {
        if let Some(subject) = binding.pattern_capture_subject {
            require_index(
                || subject.index(),
                places.len(),
                "capture subject place",
                subject.raw(),
            )?;
        }
    }

    let entry = require_index(
        || flow.entry.index(),
        blocks.len(),
        "CFG entry block",
        flow.entry.raw(),
    )?;
    if flow.exits.is_empty() {
        return Err(internal_failure(
            "a borrow problem must declare at least one CFG exit block",
        ));
    }

    let mut incoming = vec![0usize; blocks.len()];
    let mut outgoing = vec![0usize; blocks.len()];
    let mut outgoing_targets = vec![Vec::<BlockId>::new(); blocks.len()];
    for edge in flow.edges.iter() {
        let from = require_index(
            || edge.from.index(),
            blocks.len(),
            "CFG source block",
            edge.from.raw(),
        )?;
        let to = require_index(
            || edge.to.index(),
            blocks.len(),
            "CFG target block",
            edge.to.raw(),
        )?;
        outgoing[from] += 1;
        outgoing_targets[from].push(edge.to);
        incoming[to] += 1;
    }
    if incoming[entry] != 0 {
        return Err(internal_failure(
            "the CFG entry block must not have an incoming edge",
        ));
    }

    let mut exit_seen = BTreeSet::new();
    for exit in flow.exits.iter() {
        let exit_index =
            require_index(|| exit.index(), blocks.len(), "CFG exit block", exit.raw())?;
        if !exit_seen.insert(*exit) {
            return Err(internal_failure(format!(
                "CFG exit block {:?} is listed more than once",
                exit
            )));
        }
        if outgoing[exit_index] != 0 {
            return Err(internal_failure(format!(
                "CFG exit block {:?} must not have an outgoing edge",
                exit
            )));
        }
    }
    for block in blocks {
        if outgoing[block.id.index()] == 0 && !exit_seen.contains(&block.id) {
            return Err(internal_failure(format!(
                "terminal CFG block {:?} must be listed as an exit",
                block.id
            )));
        }
    }

    for point in points {
        let block_index = require_index(
            || point.block.index(),
            blocks.len(),
            "program-point block",
            point.block.raw(),
        )?;
        let block = &blocks[block_index];
        if block.id != point.block {
            return Err(internal_failure(format!(
                "program point {:?} names block {:?}, but that block row has ID {:?}",
                point.id, point.block, block.id
            )));
        }
    }

    let mut block_ranges = vec![(0_u32, 0_u32); blocks.len()];
    let mut event_seen = vec![false; events.len()];
    for block in blocks {
        let entry_point = &points[require_index(
            || block.entry.index(),
            points.len(),
            "CFG block entry point",
            block.entry.raw(),
        )?];
        let exit_point = &points[require_index(
            || block.exit.index(),
            points.len(),
            "CFG block exit point",
            block.exit.raw(),
        )?];
        if entry_point.block != block.id || exit_point.block != block.id {
            return Err(internal_failure(format!(
                "CFG block {:?} entry and exit points must belong to that block",
                block.id
            )));
        }
        if entry_point.ordinal > exit_point.ordinal {
            return Err(internal_failure(format!(
                "CFG block {:?} entry point must precede its exit point",
                block.id
            )));
        }
        block_ranges[block.id.index()] = (entry_point.ordinal, exit_point.ordinal);

        let mut previous_ordinal = None;
        for event_id in block.events.iter() {
            let event_index = require_index(
                || event_id.index(),
                events.len(),
                "block event",
                event_id.raw(),
            )?;
            if event_seen[event_index] {
                return Err(internal_failure(format!(
                    "event {:?} appears in more than one CFG block",
                    event_id
                )));
            }
            event_seen[event_index] = true;

            let event = &events[event_index];
            let point = &points[require_index(
                || event.point.index(),
                points.len(),
                "event point",
                event.point.raw(),
            )?];
            if point.block != block.id {
                return Err(internal_failure(format!(
                    "event {:?} is listed in block {:?} but belongs to block {:?}",
                    event.id, block.id, point.block
                )));
            }
            if previous_ordinal.is_some_and(|previous| point.ordinal < previous) {
                return Err(internal_failure(format!(
                    "events in CFG block {:?} are not ordered by program point",
                    block.id
                )));
            }
            previous_ordinal = Some(point.ordinal);
        }
    }
    for point in points {
        let (entry_ordinal, exit_ordinal) = block_ranges[point.block.index()];
        if point.ordinal < entry_ordinal || point.ordinal > exit_ordinal {
            return Err(internal_failure(format!(
                "program point {:?} lies outside the entry/exit range of CFG block {:?}",
                point.id, point.block
            )));
        }
    }
    if event_seen.iter().any(|seen| !seen) {
        return Err(internal_failure(
            "every normalized event must belong to exactly one CFG block",
        ));
    }

    for block in blocks {
        let event_id = block.events.last().ok_or_else(|| {
            internal_failure(format!(
                "CFG block {:?} must end in a terminator event",
                block.id
            ))
        })?;
        let event = &events[event_id.index()];
        let mut expected = outgoing_targets[block.id.index()]
            .iter()
            .map(|target| target.raw())
            .collect::<BTreeSet<_>>();
        let actual = match &event.kind {
            EventKind::Terminator { kind } => match kind {
                TerminatorEventKind::Jump { target, .. }
                | TerminatorEventKind::Break { target }
                | TerminatorEventKind::Continue { target } => BTreeSet::from([target.raw()]),
                TerminatorEventKind::Branch { targets } => {
                    targets.iter().map(|target| target.raw()).collect()
                }
                TerminatorEventKind::Return
                | TerminatorEventKind::ReturnError
                | TerminatorEventKind::RuntimeFailure
                | TerminatorEventKind::AssertFailure
                | TerminatorEventKind::NeverCall => BTreeSet::new(),
            },
            _ => {
                return Err(internal_failure(format!(
                    "CFG block {:?} must end in a terminator event",
                    block.id
                )));
            }
        };
        if outgoing[block.id.index()] == 0
            && !matches!(
                &event.kind,
                EventKind::Terminator {
                    kind: TerminatorEventKind::Return
                        | TerminatorEventKind::ReturnError
                        | TerminatorEventKind::RuntimeFailure
                        | TerminatorEventKind::AssertFailure
                        | TerminatorEventKind::NeverCall
                }
            )
        {
            return Err(internal_failure(format!(
                "exit CFG block {:?} must end in a terminal terminator",
                block.id
            )));
        }
        expected.retain(|target| actual.contains(target));
        if expected != actual || expected.len() != outgoing_targets[block.id.index()].len() {
            return Err(internal_failure(format!(
                "terminator targets for CFG block {:?} do not match its outgoing edges",
                block.id
            )));
        }
    }

    for use_row in uses {
        validate_point(use_row.point, points.len(), "use")?;
        let place_index = require_index(
            || use_row.place.index(),
            places.len(),
            "use place",
            use_row.place.raw(),
        )?;
        if use_row.definition && !use_row.kind.is_write() {
            return Err(internal_failure(format!(
                "use {:?} is marked as a definition but is not a write",
                use_row.id
            )));
        }
        if use_row.definition && !places[place_index].projections.is_empty() {
            return Err(internal_failure(format!(
                "use {:?} marks projected place {:?} as a binding definition",
                use_row.id, use_row.place
            )));
        }
    }

    for place in places {
        require_index(
            || place.root.index(),
            bindings.len(),
            "place root binding",
            place.root.raw(),
        )?;
    }

    let mut call_result_owners = BTreeMap::<ValueOriginId, Vec<(EventId, CallId, PlaceId)>>::new();
    for event in events {
        if let EventKind::CallEffect(effect) = &event.kind {
            for result in &effect.results {
                call_result_owners.entry(result.origin).or_default().push((
                    event.id,
                    effect.call,
                    result.destination.place(),
                ));
            }
        }
    }

    for origin in origins {
        match &origin.kind {
            OriginKind::Unknown => {}
            OriginKind::Parameter { .. } => {}
            OriginKind::Fresh => {}
            OriginKind::Alias(source_origins)
            | OriginKind::ExclusiveAlias(source_origins)
            | OriginKind::Copy(source_origins)
            | OriginKind::Join(source_origins) => {
                validate_origin_set(source_origins, origins.len(), "origin derivation")?;
            }
            OriginKind::Projection { source, .. } => {
                validate_origin_set(std::slice::from_ref(source), origins.len(), "projection")?;
            }
            OriginKind::CallResult { call, provenance } => {
                require_index(|| call.index(), calls.len(), "origin call", call.raw())?;
                let owners = call_result_owners.get(&origin.id).ok_or_else(|| {
                    internal_failure(format!(
                        "call-result origin {:?} is not attached to a CallEffect result",
                        origin.id
                    ))
                })?;
                if owners.is_empty()
                    || owners
                        .iter()
                        .any(|owner| owner.1 != *call || owner.0 != owners[0].0)
                {
                    return Err(internal_failure(format!(
                        "call-result origin {:?} has inconsistent call ownership",
                        origin.id
                    )));
                }
                match provenance {
                    CallResultProvenance::Alias(source_origins) => {
                        validate_origin_set(
                            source_origins,
                            origins.len(),
                            "call-result provenance",
                        )?;
                    }
                    CallResultProvenance::AliasParams(parameter_indices) => {
                        // WHAT: an AliasParams summary with an empty index list claims the
                        // result derives from call arguments while naming none of them.
                        // WHY: that is malformed normalized input, not data a solver may
                        // interpret: no producer emits it, and accepting it would let the
                        // call result pose as an independent fresh generation downstream.
                        if parameter_indices.is_empty() {
                            let (event_id, _, result_place) = owners[0];
                            return Err(internal_failure(format!(
                                "call-result origin {:?} for call {:?} at CallEffect event {:?} \
                                 with result place {:?} has an empty AliasParams index list; \
                                 an alias-parameters summary must reference at least one call \
                                 argument",
                                origin.id, call, event_id, result_place
                            )));
                        }
                        validate_sorted_unique(parameter_indices, "call-result parameter")?;
                        let argument_count = events.iter().find_map(|event| match &event.kind {
                            EventKind::CallEffect(effect) if effect.call == *call => {
                                Some(effect.arguments.len())
                            }
                            _ => None,
                        });
                        let Some(argument_count) = argument_count else {
                            return Err(internal_failure(format!(
                                "call-result origin {:?} has no matching CallEffect",
                                origin.id
                            )));
                        };
                        if parameter_indices
                            .iter()
                            .any(|parameter_index| *parameter_index >= argument_count)
                        {
                            return Err(internal_failure(format!(
                                "call-result origin {:?} references an argument outside call {:?}",
                                origin.id, call
                            )));
                        }
                    }
                    CallResultProvenance::Fresh | CallResultProvenance::Unknown(_) => {}
                }
            }
        }
    }

    for loan in loans {
        validate_point(loan.issued_at, points.len(), "loan issue")?;
        require_index(
            || loan.place.index(),
            places.len(),
            "loan place",
            loan.place.raw(),
        )?;
        // An empty set requests origin recovery from the loan place at its issue event.
        if !loan.origins.is_empty() {
            validate_origin_set(&loan.origins, origins.len(), "loan origins")?;
        }
        if loan.holders.is_empty() {
            return Err(internal_failure(format!(
                "loan {:?} must have at least one holder",
                loan.id
            )));
        }
        for holder in loan.holders.iter() {
            require_index(|| holder.index(), places.len(), "loan holder", holder.raw())?;
        }
        validate_sorted_unique(&loan.uses, "loan uses")?;
        for use_id in loan.uses.iter() {
            require_index(|| use_id.index(), uses.len(), "loan use", use_id.raw())?;
        }
        validate_sorted_unique(&loan.kills, "loan kills")?;
        for kill in loan.kills.iter() {
            validate_point(*kill, points.len(), "loan kill")?;
        }
    }

    let mut use_owners = vec![0usize; uses.len()];
    let mut loan_issues = vec![0usize; loans.len()];
    let mut loan_kills = BTreeSet::new();
    let granular_call_uses = events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::CallArgument { argument, .. } => Some(argument.use_id),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let mut granular_arguments = BTreeMap::<CallId, Vec<(u32, CallArgument, EventId)>>::new();
    let mut call_effect_arguments = BTreeMap::<CallId, Box<[CallArgument]>>::new();
    let mut event_locations = BTreeMap::new();
    for block in blocks {
        for (index, event_id) in block.events.iter().enumerate() {
            event_locations.insert(*event_id, (block.id, index));
        }
    }
    for event in events {
        match &event.kind {
            EventKind::CallArgument {
                call,
                index,
                argument,
            } => granular_arguments.entry(*call).or_default().push((
                *index,
                argument.clone(),
                event.id,
            )),
            EventKind::CallEffect(effect)
                if call_effect_arguments
                    .insert(effect.call, effect.arguments.clone())
                    .is_some() =>
            {
                return Err(internal_failure(format!(
                    "call {:?} has more than one CallEffect event",
                    effect.call
                )));
            }
            _ => {}
        }
    }
    for (call, effect_arguments) in &call_effect_arguments {
        if effect_arguments.is_empty() {
            if granular_arguments.contains_key(call) {
                return Err(internal_failure(format!(
                    "call {:?} has granular argument events but no CallEffect arguments",
                    call
                )));
            }
            continue;
        }
        let Some(arguments) = granular_arguments.get_mut(call) else {
            return Err(internal_failure(format!(
                "call {:?} has CallEffect arguments but no granular argument events",
                call
            )));
        };
        if arguments.len() != effect_arguments.len() {
            return Err(internal_failure(format!(
                "granular argument events for call {:?} do not exactly match its CallEffect",
                call
            )));
        }
        let Some((effect_block, effect_index)) = problem.events().iter().find_map(|event| {
            matches!(&event.kind, EventKind::CallEffect(effect) if effect.call == *call)
                .then_some(event_locations[&event.id])
        }) else {
            return Err(internal_failure(format!(
                "call {:?} has no located CallEffect event",
                call
            )));
        };
        // Sort validation rows, not events: authored evaluation order can differ from ABI order.
        arguments.sort_unstable_by_key(|(index, _, _)| *index);
        for (slot, (index, argument, event_id)) in arguments.iter().enumerate() {
            if *index as usize != slot || effect_arguments.get(slot) != Some(argument) {
                return Err(internal_failure(format!(
                    "granular argument events for call {:?} do not exactly match its CallEffect",
                    call
                )));
            }
            let (argument_block, argument_index) = event_locations[event_id];
            if argument_block != effect_block || argument_index >= effect_index {
                return Err(internal_failure(format!(
                    "granular argument event for call {:?} must precede its CallEffect",
                    call
                )));
            }
        }
    }
    for call in granular_arguments.keys() {
        if !call_effect_arguments.contains_key(call) {
            return Err(internal_failure(format!(
                "call {:?} has granular argument events but no CallEffect event",
                call
            )));
        }
    }
    for event in events {
        validate_point(event.point, points.len(), "event")?;
        match &event.kind {
            EventKind::Fresh {
                destination,
                origin,
            } => {
                validate_binding_destination(*destination, places, "fresh destination")?;
                validate_origin(*origin, origins.len(), "fresh origin")?;
            }
            EventKind::Alias {
                source,
                destination,
                origins: event_origins,
            }
            | EventKind::ExclusiveAlias {
                source,
                destination,
                origins: event_origins,
            } => {
                validate_place(*source, places.len(), "alias source")?;
                validate_binding_destination(*destination, places, "alias destination")?;
                validate_origin_set(event_origins, origins.len(), "alias event")?;
            }
            EventKind::AliasFromPlace {
                source,
                destination,
            }
            | EventKind::ExclusiveAliasFromPlace {
                source,
                destination,
            } => {
                validate_place(*source, places.len(), "place alias source")?;
                validate_binding_destination(*destination, places, "place alias destination")?;
            }
            EventKind::Copy {
                source,
                destination,
                origin,
            } => {
                validate_place(*source, places.len(), "copy source")?;
                validate_binding_destination(*destination, places, "copy destination")?;
                validate_origin(*origin, origins.len(), "copy result")?;
            }
            EventKind::Projection {
                source,
                destination,
                origin,
            } => {
                validate_place(*source, places.len(), "projection source")?;
                validate_binding_destination(*destination, places, "projection destination")?;
                validate_origin(*origin, origins.len(), "projection result")?;
            }
            EventKind::Rebind { destination, value } => {
                validate_binding_destination(*destination, places, "rebind destination")?;
                match value {
                    RebindValue::Fresh(origin) => {
                        validate_origin(*origin, origins.len(), "fresh rebind")?;
                    }
                    RebindValue::Alias(event_origins) => {
                        validate_origin_set(event_origins, origins.len(), "alias rebind")?;
                    }
                    RebindValue::AliasFromPlace(source) => {
                        validate_place(*source, places.len(), "place rebind source")?;
                    }
                }
            }
            EventKind::Aggregate {
                destination,
                origin,
                fields,
            } => {
                validate_binding_destination(*destination, places, "aggregate destination")?;
                validate_origin(*origin, origins.len(), "aggregate origin")?;
                for field in fields.iter() {
                    validate_place(field.source, places.len(), "aggregate child")?;
                }
            }
            EventKind::CallArgument {
                call,
                index,
                argument,
            } => {
                require_index(
                    || call.index(),
                    calls.len(),
                    "call argument call",
                    call.raw(),
                )?;
                require_index(
                    || argument.use_id.index(),
                    uses.len(),
                    "call argument use",
                    argument.use_id.raw(),
                )?;
                validate_place(argument.place, places.len(), "call argument place")?;
                let use_row = uses.get(argument.use_id.index()).ok_or_else(|| {
                    internal_failure(format!(
                        "call argument use {:?} is outside the use table",
                        argument.use_id
                    ))
                })?;
                if argument.access != use_row.kind.access_kind() {
                    return Err(internal_failure(format!(
                        "call argument use {:?} has an access kind inconsistent with its event",
                        argument.use_id
                    )));
                }
                if argument.reserve_then_activate && argument.access != super::AccessKind::Exclusive
                {
                    return Err(internal_failure(
                        "only an exclusive call argument can reserve before activation",
                    ));
                }
                if use_row.point != event.point || use_row.place != argument.place {
                    return Err(internal_failure(format!(
                        "call argument use {:?} must match its event point and place",
                        argument.use_id
                    )));
                }
                use_owners[argument.use_id.index()] += 1;
                let _ = index;
            }
            EventKind::CallEffect(effect) => {
                require_index(
                    || effect.call.index(),
                    calls.len(),
                    "call effect",
                    effect.call.raw(),
                )?;
                for argument in effect.arguments.iter() {
                    validate_place(argument.place, places.len(), "call argument")?;
                    let use_index = require_index(
                        || argument.use_id.index(),
                        uses.len(),
                        "call argument use",
                        argument.use_id.raw(),
                    )?;
                    let use_row = &uses[use_index];
                    if !granular_call_uses.contains(&argument.use_id)
                        && (use_row.point != event.point || use_row.place != argument.place)
                    {
                        return Err(internal_failure(format!(
                            "call argument use {:?} must match its event point and place",
                            argument.use_id
                        )));
                    }
                    if !granular_call_uses.contains(&argument.use_id) {
                        use_owners[use_index] += 1;
                    }
                }
                let mut destinations = BTreeSet::new();
                for result in &effect.results {
                    if !destinations.insert(result.destination.place()) {
                        return Err(internal_failure("call has duplicate result destinations"));
                    }
                    validate_binding_destination(result.destination, places, "call result")?;
                    validate_origin(result.origin, origins.len(), "call result origin")?;
                    let origin = &origins[result.origin.index()];
                    let OriginKind::CallResult {
                        call: origin_call,
                        provenance,
                    } = &origin.kind
                    else {
                        return Err(internal_failure(format!(
                            "call result origin {:?} must be a CallResult origin",
                            result.origin
                        )));
                    };
                    if *origin_call != effect.call {
                        return Err(internal_failure(format!(
                            "call result origin {:?} belongs to call {:?}, not {:?}",
                            result.origin, origin_call, effect.call
                        )));
                    }
                    if let CallResultProvenance::AliasParams(parameter_indices) = provenance {
                        for parameter_index in parameter_indices {
                            if effect.arguments.get(*parameter_index).is_none() {
                                return Err(internal_failure(format!(
                                    "call result origin {:?} references argument index {} outside call {:?}",
                                    result.origin, parameter_index, effect.call
                                )));
                            }
                        }
                    }
                }
            }
            EventKind::ScopeExit {
                bindings: event_bindings,
            } => {
                validate_sorted_unique(event_bindings, "scope-exit bindings")?;
                for binding in event_bindings {
                    require_index(
                        || binding.index(),
                        bindings.len(),
                        "scope-exit binding",
                        binding.raw(),
                    )?;
                }
            }
            EventKind::Terminator { kind } => match kind {
                TerminatorEventKind::Jump { target, arguments } => {
                    require_index(
                        || target.index(),
                        blocks.len(),
                        "terminator target block",
                        target.raw(),
                    )?;
                    let mut destinations = BTreeSet::new();
                    for argument in arguments.iter() {
                        validate_place(argument.source, places.len(), "jump source")?;
                        let destination = argument.destination.place();
                        validate_binding_destination(
                            argument.destination,
                            places,
                            "jump destination",
                        )?;
                        if !argument.destination.defines() {
                            return Err(internal_failure(format!(
                                "jump destination {:?} must define a fresh binding",
                                destination
                            )));
                        }
                        if !destinations.insert(destination) {
                            return Err(internal_failure(format!(
                                "jump destination {:?} is defined more than once",
                                destination
                            )));
                        }
                        if !places[destination.index()].projections.is_empty()
                            || !places[argument.source.index()].projections.is_empty()
                        {
                            return Err(internal_failure(
                                "jump arguments must capture and define root local bindings",
                            ));
                        }
                    }
                }
                TerminatorEventKind::Break { target }
                | TerminatorEventKind::Continue { target } => {
                    require_index(
                        || target.index(),
                        blocks.len(),
                        "terminator target block",
                        target.raw(),
                    )?;
                }
                TerminatorEventKind::Branch { targets } => {
                    validate_sorted_unique(targets, "terminator target blocks")?;
                    for target in targets {
                        require_index(
                            || target.index(),
                            blocks.len(),
                            "terminator target block",
                            target.raw(),
                        )?;
                    }
                }
                TerminatorEventKind::Return
                | TerminatorEventKind::ReturnError
                | TerminatorEventKind::RuntimeFailure
                | TerminatorEventKind::AssertFailure
                | TerminatorEventKind::NeverCall => {}
            },
            EventKind::Access { use_id } => {
                let use_index =
                    require_index(|| use_id.index(), uses.len(), "access use", use_id.raw())?;
                if uses[use_index].point != event.point {
                    return Err(internal_failure(format!(
                        "access use {:?} must match its event point",
                        use_id
                    )));
                }
                use_owners[use_index] += 1;
            }
            EventKind::LoanIssue { loan } => {
                let loan_index =
                    require_index(|| loan.index(), loans.len(), "loan issue event", loan.raw())?;
                let row = &loans[loan_index];
                if row.issued_at != event.point {
                    return Err(internal_failure(format!(
                        "loan {:?} issue event point does not match its loan row",
                        loan
                    )));
                }
                loan_issues[loan_index] += 1;
            }
            EventKind::LoanKill { loan, .. } => {
                let loan_index =
                    require_index(|| loan.index(), loans.len(), "loan kill event", loan.raw())?;
                if !loans[loan_index].kills.contains(&event.point) {
                    return Err(internal_failure(format!(
                        "loan {:?} kill event is absent from its declared kill points",
                        loan
                    )));
                }
                loan_kills.insert((*loan, event.point));
            }
        }
    }

    for (index, owners) in use_owners.iter().enumerate() {
        if *owners != 1 {
            return Err(internal_failure(format!(
                "use {:?} must be owned by exactly one normalized event, found {owners}",
                super::UseId::new(index as u32)
            )));
        }
    }
    validate_binding_write_accesses(blocks, events, uses)?;
    for (index, issues) in loan_issues.iter().enumerate() {
        if *issues != 1 {
            return Err(internal_failure(format!(
                "loan {:?} must have exactly one issue event, found {issues}",
                LoanId::new(index as u32)
            )));
        }
    }
    for loan in loans {
        for kill in loan.kills.iter() {
            if !loan_kills.contains(&(loan.id, *kill)) {
                return Err(internal_failure(format!(
                    "loan {:?} declares kill point {:?} without a kill event",
                    loan.id, kill
                )));
            }
        }
    }

    Ok(())
}

fn validate_binding_write_accesses(
    blocks: &[super::CfgBlock],
    events: &[super::Event],
    uses: &[super::Use],
) -> Result<(), InfrastructureFailure> {
    for block in blocks {
        let jump_write_start = match block
            .events
            .last()
            .and_then(|event_id| events.get(event_id.index()))
        {
            Some(Event {
                kind:
                    EventKind::Terminator {
                        kind: TerminatorEventKind::Jump { arguments, .. },
                    },
                ..
            }) if !arguments.is_empty() => {
                let terminator_index = block.events.len() - 1;
                let write_start =
                    terminator_index
                        .checked_sub(arguments.len())
                        .ok_or_else(|| {
                            internal_failure(format!(
                                "jump in CFG block {:?} is missing binding-write accesses",
                                block.id
                            ))
                        })?;
                for (offset, argument) in arguments.iter().enumerate() {
                    let event_id = block.events[write_start + offset];
                    let event = &events[event_id.index()];
                    let EventKind::Access { use_id } = &event.kind else {
                        return Err(internal_failure(format!(
                            "jump in CFG block {:?} must read all sources before writing destinations",
                            block.id
                        )));
                    };
                    let use_row = &uses[use_id.index()];
                    if use_row.kind.binding_destination() != Some(argument.destination)
                        || use_row.place != argument.destination.place()
                    {
                        return Err(internal_failure(format!(
                            "jump in CFG block {:?} must have one binding-write access per edge definition",
                            block.id
                        )));
                    }
                }
                let source_start = write_start.checked_sub(arguments.len()).ok_or_else(|| {
                    internal_failure(format!(
                        "jump in CFG block {:?} is missing source-read accesses",
                        block.id
                    ))
                })?;
                for (offset, argument) in arguments.iter().enumerate() {
                    let event_id = block.events[source_start + offset];
                    let event = &events[event_id.index()];
                    let EventKind::Access { use_id } = &event.kind else {
                        return Err(internal_failure(format!(
                            "jump in CFG block {:?} must read all sources before writing destinations",
                            block.id
                        )));
                    };
                    let use_row = &uses[use_id.index()];
                    if use_row.kind != super::UseKind::Read || use_row.place != argument.source {
                        return Err(internal_failure(format!(
                            "jump source {:?} must be read before any edge destination is defined",
                            argument.source
                        )));
                    }
                }
                Some(write_start)
            }
            _ => None,
        };

        for (index, event_id) in block.events.iter().enumerate() {
            let event = &events[event_id.index()];
            let EventKind::Access { use_id } = &event.kind else {
                continue;
            };
            let use_row = &uses[use_id.index()];
            let Some(destination) = use_row.kind.binding_destination() else {
                continue;
            };
            if destination.place() != use_row.place {
                return Err(internal_failure(format!(
                    "binding-write use {:?} destination does not match its access place",
                    use_id
                )));
            }

            let next_matches = block
                .events
                .get(index + 1)
                .and_then(|next_id| events.get(next_id.index()))
                .and_then(event_binding_destination)
                == Some(destination);
            let previous_call_matches = block.events[..index]
                .iter()
                .rev()
                .map(|previous_id| &events[previous_id.index()])
                .take_while(|previous| {
                    matches!(
                        previous.kind,
                        EventKind::Access { .. } | EventKind::CallEffect(_)
                    )
                })
                .find_map(|previous| match &previous.kind {
                    EventKind::CallEffect(effect) => Some(
                        effect
                            .results
                            .iter()
                            .any(|result| result.destination == destination),
                    ),
                    _ => None,
                })
                .unwrap_or(false);
            let jump_matches = jump_write_start.is_some_and(|start| index >= start);
            if usize::from(next_matches)
                + usize::from(previous_call_matches)
                + usize::from(jump_matches)
                != 1
            {
                return Err(internal_failure(format!(
                    "binding-write use {:?} is not paired with exactly one normalized writer",
                    use_id
                )));
            }
        }
    }
    Ok(())
}

fn event_binding_destination(event: &super::Event) -> Option<super::BindingDestination> {
    match &event.kind {
        EventKind::Fresh { destination, .. }
        | EventKind::Alias { destination, .. }
        | EventKind::AliasFromPlace { destination, .. }
        | EventKind::ExclusiveAlias { destination, .. }
        | EventKind::ExclusiveAliasFromPlace { destination, .. }
        | EventKind::Copy { destination, .. }
        | EventKind::Projection { destination, .. }
        | EventKind::Rebind { destination, .. }
        | EventKind::Aggregate { destination, .. } => Some(*destination),
        _ => None,
    }
}

fn validate_place(
    place: super::PlaceId,
    place_count: usize,
    owner: &str,
) -> Result<(), InfrastructureFailure> {
    require_index(|| place.index(), place_count, owner, place.raw()).map(|_| ())
}

fn validate_binding_destination(
    destination: super::BindingDestination,
    places: &[super::Place],
    owner: &str,
) -> Result<(), InfrastructureFailure> {
    validate_place(destination.place(), places.len(), owner)?;
    if destination.defines() && !places[destination.place().index()].projections.is_empty() {
        return Err(internal_failure(format!(
            "{owner} cannot define projected place {:?}",
            destination.place()
        )));
    }
    Ok(())
}

fn validate_origin(
    origin: ValueOriginId,
    origin_count: usize,
    owner: &str,
) -> Result<(), InfrastructureFailure> {
    require_index(|| origin.index(), origin_count, owner, origin.raw()).map(|_| ())
}
