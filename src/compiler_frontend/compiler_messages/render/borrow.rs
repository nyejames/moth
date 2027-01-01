//! Borrow diagnostic prose.
//!
//! WHAT: renders borrow-access facts into user-facing conflict and ownership messages.
//! WHY: borrow payloads are structured facts; this module is the render-boundary owner
//! for turning those facts into stable text.

use super::*;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::{
    CapturedValueEscapesView, InvalidMutableAccessView, MultipleMutableBorrowsView, ReadOnlyAccess,
    SharedMutableConflictView, UseOfUninitializedLocalView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;

pub(crate) fn diagnostic_place_name(
    place: &DiagnosticPlace,
    context: DiagnosticRenderContext<'_>,
) -> String {
    match place {
        DiagnosticPlace::Local(name) => {
            format!("`{}`", context.string_table.resolve(*name))
        }
        DiagnosticPlace::Path(path) => format!("`{}`", context.render_declaration_path(*path)),
        DiagnosticPlace::Unknown => "this value".to_string(),
    }
}

pub(crate) fn borrow_access_name(access: BorrowAccessKind) -> &'static str {
    match access {
        BorrowAccessKind::Shared => "shared",
        BorrowAccessKind::Mutable => "mutable",
        BorrowAccessKind::Move => "move",
        BorrowAccessKind::GuardSelection => "guard selection",
    }
}

pub(crate) fn multiple_mutable_borrows_message(
    place: &DiagnosticPlace,
    conflicting_place: Option<&DiagnosticPlace>,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let place_name = diagnostic_place_name(place, context);

    match conflicting_place {
        Some(conflicting) => {
            let conflicting_name = diagnostic_place_name(conflicting, context);
            format!(
                "Cannot create another mutable access to {place_name} while {conflicting_name} is active. Reuse {conflicting_name}, or move the new access after its last use."
            )
        }
        None => format!(
            "Cannot create another mutable access to {place_name} while it is already mutably active. Reuse the existing access, or move the new access after its last use."
        ),
    }
}

pub(crate) fn render_multiple_mutable_borrows(
    _diagnostic: &DiagnosticView<'_>,
    facts: &MultipleMutableBorrowsView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let place = facts.place.diagnostic_place();
    let conflicting_place = facts
        .conflicting_place
        .map(|place| place.diagnostic_place());
    RenderedPayload {
        message: multiple_mutable_borrows_message(&place, conflicting_place.as_ref(), context),
        guidance: Vec::new(),
    }
}

pub(crate) fn shared_mutable_conflict_message(
    place: &DiagnosticPlace,
    existing_access: BorrowAccessKind,
    requested_access: BorrowAccessKind,
    conflicting_place: Option<&DiagnosticPlace>,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let place_name = diagnostic_place_name(place, context);
    let conflicting_name = conflicting_place
        .map(|place| diagnostic_place_name(place, context))
        .unwrap_or_else(|| place_name.clone());

    match (existing_access, requested_access) {
        (BorrowAccessKind::GuardSelection, BorrowAccessKind::Mutable) => format!(
            "Cannot mutably access {place_name} while a guard is testing {conflicting_name}. Move the mutation into the selected arm or use independent storage."
        ),
        (BorrowAccessKind::Mutable, BorrowAccessKind::Shared) => format!(
            "Cannot read {place_name} while mutable alias {conflicting_name} is still needed later. Read through {conflicting_name}, or move the later use of {conflicting_name} before this access."
        ),
        (BorrowAccessKind::Shared, BorrowAccessKind::Mutable) => format!(
            "Cannot mutably access {place_name} while shared alias {conflicting_name} is still needed later. Move the mutation after the last use of {conflicting_name}, or create an explicit copy when independent data is required."
        ),
        (BorrowAccessKind::Move, _) | (_, BorrowAccessKind::Move) => format!(
            "Cannot access {place_name} because it conflicts with a possible ownership transfer of {conflicting_name}."
        ),
        _ => format!(
            "Cannot access {place_name}: existing {} access conflicts with requested {} access.",
            borrow_access_name(existing_access),
            borrow_access_name(requested_access)
        ),
    }
}

pub(crate) fn render_shared_mutable_conflict(
    _diagnostic: &DiagnosticView<'_>,
    facts: &SharedMutableConflictView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let place = facts.place.diagnostic_place();
    let conflicting_place = facts
        .conflicting_place
        .map(|place| place.diagnostic_place());
    RenderedPayload {
        message: shared_mutable_conflict_message(
            &place,
            facts.existing_access,
            facts.requested_access,
            conflicting_place.as_ref(),
            context,
        ),
        guidance: Vec::new(),
    }
}

fn read_only_mutable_access_message(
    place_name: &str,
    restriction: Option<ReadOnlyAccess>,
    source_name: Option<String>,
) -> String {
    match (restriction, source_name) {
        (None, _) => format!("Cannot mutably access immutable local {place_name}."),
        (Some(ReadOnlyAccess::Inherited), Some(source)) => format!(
            "Cannot mutably access {place_name} through read-only access inherited from {source}."
        ),
        (Some(ReadOnlyAccess::Inherited), None) => {
            format!("Cannot mutably access {place_name} because this access path is read-only.")
        }
        (Some(ReadOnlyAccess::RetainedReference), Some(source)) => format!(
            "Cannot mutate the value stored in {place_name} through a read-only reference from {source}."
        ),
        (Some(ReadOnlyAccess::RetainedReference), None) => format!(
            "Cannot mutate the value stored in {place_name} because its retained reference is read-only."
        ),
    }
}

pub(crate) fn render_invalid_mutable_access(
    _diagnostic: &DiagnosticView<'_>,
    facts: &InvalidMutableAccessView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let place_name = diagnostic_place_name(&facts.place.diagnostic_place(), context);
    let related_name = || {
        facts
            .related_place
            .map(|place| diagnostic_place_name(&place.diagnostic_place(), context))
    };
    let message = match facts.reason {
        InvalidMutableAccessReason::ImmutablePlace => {
            read_only_mutable_access_message(&place_name, facts.read_only_access, related_name())
        }
        InvalidMutableAccessReason::OverlappingAccess => format!(
            "Cannot mutably access {place_name} due to overlapping access in the same evaluation sequence."
        ),
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess => {
            let conflicting_name = related_name();
            let conflicting_name = conflicting_name.as_deref().unwrap_or("another live alias");
            format!(
                "Cannot mutably access {place_name} because {conflicting_name} may alias the same value."
            )
        }
        InvalidMutableAccessReason::RetainedMapKey => format!(
            "Cannot mutably access {place_name} because the value is still used as a map key."
        ),
        InvalidMutableAccessReason::RetainedByClosure => format!(
            "This closure may store {place_name} where it can be reached after the closure returns. A closure can't store a surrounding value in an input, or an input in a surrounding value. It can store one input in another only when both are `~` inputs."
        ),
        InvalidMutableAccessReason::EditedIndirectlyByClosure => {
            format!("This closure edits part of {place_name} through another value that shares it.")
        }
    };
    let guidance = match facts.reason {
        InvalidMutableAccessReason::RetainedByClosure => {
            vec!["Store a separate value with `copy`.".to_owned()]
        }
        InvalidMutableAccessReason::EditedIndirectlyByClosure => vec![format!(
            "Edit {place_name} itself, or edit a `copy` of that part."
        )],
        _ => Vec::new(),
    };
    RenderedPayload { message, guidance }
}

/// Renders the particular access invalidated during const execution.
pub(crate) fn render_invalid_const_access(
    _diagnostic: &DiagnosticView<'_>,
    facts: &InvalidConstAccessView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let message = match facts.reason {
        InvalidConstAccessReason::InvalidatedReference => {
            "This readonly reference was invalidated by an overlapping write."
        }
        InvalidConstAccessReason::ExpiredProjection => {
            "This mutable projection is no longer valid."
        }
    };
    RenderedPayload {
        message: message.to_owned(),
        guidance: Vec::new(),
    }
}

pub(crate) fn use_of_uninitialized_local_message(
    place: &DiagnosticPlace,
    context: DiagnosticRenderContext<'_>,
) -> String {
    format!(
        "Use of {} before initialization or after scope end.",
        diagnostic_place_name(place, context)
    )
}

pub(crate) fn render_captured_value_escapes(
    _diagnostic: &DiagnosticView<'_>,
    facts: &CapturedValueEscapesView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let place = diagnostic_place_name(&facts.place.diagnostic_place(), context);
    RenderedPayload {
        message: format!(
            "This function returns or stores a callback result that may still be part of {place}, which ends with the function."
        ),
        guidance: vec![
            "Return a `copy` from the closure, or bind the result and use a `copy` of the binding."
                .to_owned(),
        ],
    }
}

pub(crate) fn render_use_of_uninitialized_local(
    _diagnostic: &DiagnosticView<'_>,
    facts: &UseOfUninitializedLocalView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: use_of_uninitialized_local_message(&facts.place.diagnostic_place(), context),
        guidance: Vec::new(),
    }
}
