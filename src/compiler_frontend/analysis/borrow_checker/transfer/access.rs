//! Statement/terminator transfer rules.
//!
//! This file contains the forward transfer logic for borrow checking.
//! It classifies shared vs mutable access, checks exclusivity constraints,
//! and emits statement/terminator/value facts.

pub(in crate::compiler_frontend::analysis::borrow_checker) mod call;
pub(in crate::compiler_frontend::analysis::borrow_checker) mod call_capture;
pub(in crate::compiler_frontend::analysis::borrow_checker) mod call_match;
pub(in crate::compiler_frontend::analysis::borrow_checker) mod call_opaque;
pub(in crate::compiler_frontend::analysis::borrow_checker) mod call_sparse;
pub(in crate::compiler_frontend::analysis::borrow_checker) mod collection;
pub(in crate::compiler_frontend::analysis::borrow_checker) mod operand_index;
pub(in crate::compiler_frontend::analysis::borrow_checker) mod operands;
pub(in crate::compiler_frontend::analysis::borrow_checker) mod overlap;

use self::conflicts::{check_access, is_exclusive_for_transfer};
use self::layer::{
    CapturedDetachments, LayerValueContext, capture_projected_binding, capture_slot_value,
    check_cell_permission, check_place_replacement, check_shared_place_access, resolve_place,
    stored_values,
};
use self::move_decision::{MoveDecision, classify_move_decision};
use self::operand_index::{HeldCallOperand, OperandAccessIndex, StatementAccessTracker};
use self::overlap::{AccessFootprint, Overlap, PlaceUse, footprint, into_footprint, overlap};
use super::super::BorrowCheckError;
use super::super::diagnostics::BorrowDiagnostics;
use super::super::state::allocation_layer::bindings::BindingSpec;
use super::super::state::allocation_layer::identity::{CellId, FieldKey, WrapperAge, WrapperId};
use super::super::state::allocation_layer::places::{AddressSet, PlaceResolution};
use super::super::state::allocation_layer::publication::Replacement;
use super::super::state::allocation_layer::retirement::AllocationRetirement;
use super::super::state::layout::{FunctionLayout, OrderKey};
use super::super::state::roots::RootSet;
use super::super::state::store::TypedStore;
use super::super::state::{BorrowState, CapturedValue, Coverage, LocalState, ValueKind};
use super::super::types::{LocalMode, OptionalTransferStatus, ValueAccessClassification};
use super::facts::ValueFactBuffer;
use crate::compiler_frontend::analysis::borrow_checker::transfer::{
    BlockTransferStats, BorrowTransferContext, InlineVec, OperationView, PermissionSink,
    ValidationSink,
};
use crate::compiler_frontend::canonical_type_identity::project_type_id_to_canonical_identity;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::{
    ReadOnlyAccess, read_only_mutable_access,
};
use crate::compiler_frontend::compiler_messages::{DiagnosticPlace, InvalidMutableAccessReason};
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::expression_store::HirExpressionStore;
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::hir_side_table::{CallOperandDispatch, HirLocalOriginKind};
use crate::compiler_frontend::hir::ids::{BlockId, HirValueId};
use crate::compiler_frontend::hir::operators::HirBinOp;
use crate::compiler_frontend::hir::patterns::{HirMatchArm, HirPattern};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{CallOperandKey, CallOperandSiteId};
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use crate::compiler_frontend::public_call_summary::typed::SupportId;
use crate::compiler_frontend::public_call_summary::typed::lane::OrderedFreshRecipe;
use crate::compiler_frontend::source::SourceSpan;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

pub(in super::super) mod conflicts;

pub(in crate::compiler_frontend::analysis::borrow_checker) mod layer;

mod move_decision;

pub(in crate::compiler_frontend::analysis::borrow_checker) mod statement;

pub(super) mod terminator;

fn require_initialized_update_target(
    layout: &FunctionLayout,
    state: &BorrowState,
    local_index: usize,
    diagnostics: &BorrowDiagnostics<'_>,
    span: Option<SourceSpan>,
) -> Result<(), BorrowCheckError> {
    // WHY: an update rejects a possible-uninitialized target, unlike a read, which only rejects
    // `is_definitely_uninit`. Replacing a binding that some path never created has no valid
    // interpretation. This guard also keeps an `UNINIT | SLOT` join away from the slot predicates
    // on both update paths.
    if state.binding_mode(local_index).contains(LocalMode::UNINIT) {
        return Err(diagnostics.use_of_uninitialized_local(
            diagnostics.local_place(layout.local_ids[local_index]),
            span,
        ));
    }

    require_mutable_local(layout, local_index, diagnostics, span)
}

fn require_mutable_local(
    layout: &FunctionLayout,
    local_index: usize,
    diagnostics: &BorrowDiagnostics<'_>,
    span: Option<SourceSpan>,
) -> Result<(), BorrowCheckError> {
    if !layout.local_mutable[local_index] {
        return Err(diagnostics.invalid_mutable_access(
            diagnostics.local_place(layout.local_ids[local_index]),
            InvalidMutableAccessReason::ImmutablePlace,
            None,
            None,
            span,
        ));
    }

    Ok(())
}

fn immutable_cell_error(check: &AccessCheckContext<'_, '_>, origin: usize) -> BorrowCheckError {
    check.context.diagnostics.invalid_mutable_access(
        check
            .context
            .diagnostics
            .local_place(check.layout.local_ids[origin]),
        InvalidMutableAccessReason::ImmutablePlace,
        None,
        None,
        check.span.or(check.location),
    )
}

fn read_only_access_error(
    check: &AccessCheckContext<'_, '_>,
    actor: usize,
    restriction: ReadOnlyAccess,
    source: Option<usize>,
) -> BorrowCheckError {
    if restriction == ReadOnlyAccess::Inherited
        && source == Some(actor)
        && !check.layout.local_mutable[actor]
    {
        return immutable_cell_error(check, actor);
    }

    let diagnostics = &check.context.diagnostics;
    let place = diagnostics.local_place(check.layout.local_ids[actor]);
    // Distinct locals in sibling scopes can have the same diagnostic name.
    let source = source
        .map(|source| diagnostics.local_place(check.layout.local_ids[source]))
        .filter(|source| !matches!(source, DiagnosticPlace::Unknown) && *source != place);
    read_only_mutable_access(place, restriction, source, check.span.or(check.location)).into()
}

fn check_local_update_access(
    check: &mut AccessCheckContext<'_, '_>,
    resolved: &PlaceResolution,
) -> Result<RootSet, BorrowCheckError> {
    let mut roots = RootSet::empty(check.layout.local_count());
    report_place_cells(check.state, &resolved.address, &mut roots);
    check_place_replacement(check, resolved, &roots)?;
    Ok(roots)
}

// WHAT: These helper contexts split statement transfer into two concerns:
// shared-read collection and access-conflict validation.
// WHY: transfer threads the same diagnostics/layout/state bundle through many helpers, so keeping
// those bundles explicit avoids wide argument lists without cloning the same context structs.
// WHAT: Shared-read traversal context used while scanning one statement/terminator.
// WHY: Keeps helper signatures compact while threading diagnostics and fact sinks.
struct SharedReadEnv<'a, 'module> {
    context: &'a BorrowTransferContext<'module>,
    layout: &'a FunctionLayout,
    state: &'a BorrowState,
    block_id: BlockId,
    tracker: &'a mut StatementAccessTracker,
    location: Option<SourceSpan>,
    current_order: i32,
    stats: &'a mut BlockTransferStats,
    value_fact_buffer: &'a mut ValueFactBuffer,
}

// WHAT: Shared and mutable conflict checks both inspect the same transfer bundle.
// WHY: Keeping one access-check context avoids duplicating the same layout/state/tracker fields.
struct AccessCheckContext<'a, 'module> {
    context: &'a BorrowTransferContext<'module>,
    layout: &'a FunctionLayout,
    state: &'a BorrowState,
    block_id: BlockId,
    tracker: &'a mut StatementAccessTracker,
    location: Option<SourceSpan>,
    span: Option<SourceSpan>,
    stats: &'a mut BlockTransferStats,
    actor_index_hint: Option<usize>,
    current_order: i32,
}

const BORROW_ACCESS: MutableAccessPolicy = MutableAccessPolicy {
    allow_prior_shared: false,
    strict_move_exclusivity: false,
    edits_text: true,
};

const STORE_ACCESS: MutableAccessPolicy = MutableAccessPolicy {
    allow_prior_shared: true,
    strict_move_exclusivity: false,
    edits_text: true,
};

/// Exclusivity that an optional transfer needs beyond a legal borrow.
const TRANSFER_ACCESS: MutableAccessPolicy = MutableAccessPolicy {
    allow_prior_shared: false,
    strict_move_exclusivity: true,
    edits_text: true,
};

#[derive(Clone, Copy)]
struct MutableAccessPolicy {
    allow_prior_shared: bool,
    strict_move_exclusivity: bool,
    /// A deep write may change text in place, including text that a map keeps as a key.
    edits_text: bool,
}

/// Shared assignment-transfer environment for one statement.
///
/// WHAT: packages the borrow-transfer diagnostics/layout/state bundle used by assignment writes.
/// WHY: assignment transfer needs many correlated parameters, and bundling them keeps helpers clear.
struct AssignTransferContext<'a, 'module> {
    context: &'a BorrowTransferContext<'module>,
    layout: &'a FunctionLayout,
    state: &'a mut BorrowState,
    block_id: BlockId,
    current_order: i32,
    tracker: &'a mut StatementAccessTracker,
    value_fact_buffer: &'a mut ValueFactBuffer,
    location: Option<SourceSpan>,
    span: Option<SourceSpan>,
    stats: &'a mut BlockTransferStats,
}

fn record_shared_reads_in_pattern(
    env: &mut SharedReadEnv<'_, '_>,
    arm: &HirMatchArm,
) -> Result<(), BorrowCheckError> {
    if let HirPattern::Literal(expression)
    | HirPattern::OptionValue { value: expression }
    | HirPattern::OptionRelational {
        value: expression, ..
    } = &arm.pattern
    {
        let location = env.location;
        record_shared_reads_in_expression(
            env,
            *expression,
            location,
            &mut RootSet::empty(env.layout.local_count()),
        )?;
    }

    Ok(())
}

/// An acyclic entry prefix cannot contain an earlier legal reference to an unwritten local.
fn first_definition_index(
    view: OperationView<'_>,
    state: &BorrowState,
    block: BlockId,
    order: OrderKey,
    resolve_index: impl FnOnce() -> Option<usize>,
) -> Option<usize> {
    if view.acyclic_entry_block == Some(block)
        && order >= 0
        && let Some(index) = resolve_index()
        && view.local_first_write_order[index] == order
        && state.is_virgin_definition(index)
    {
        // Only parameters enter this block initialized. The prefix has never written this
        // local, and a read cannot produce coarse observers of an uninitialized local.
        Some(index)
    } else {
        None
    }
}

/// The address of the write and the source of a possible new link both name the pre-state.
struct AssignmentPlan {
    local: usize,
    mode: LocalMode,
    is_definition: bool,
    projected: bool,
    destination: Option<PlaceResolution>,
    acquisition: Option<AssignmentAcquisition>,
    preserve_slot: bool,
    rhs_roots: Option<RootSet>,
    derivation: Option<RootSet>,
}

struct AssignmentAcquisition {
    source: usize,
    projected: bool,
    isolated_projection: bool,
    exclusive: bool,
    capture_payload: bool,
    resolved: PlaceResolution,
}

fn plan_assignment(
    values: &LayerValueContext<'_, '_>,
    state: &BorrowState,
    target: &HirPlace,
    value: HirValueId,
    is_definition: bool,
    local: usize,
    qualified_pin: bool,
) -> Result<AssignmentPlan, BorrowCheckError> {
    let transfer = values.context;
    let view = values.view;
    let projected = !target.projections.is_empty();
    let mode = state.binding_mode(local);
    let destination = (projected || !is_definition).then(|| {
        resolve_place(view, state, transfer.expressions, target)
            .expect("assignment target's root is in the layout")
    });
    let mut plan = AssignmentPlan {
        local,
        mode,
        is_definition,
        projected,
        destination,
        acquisition: None,
        preserve_slot: false,
        rhs_roots: None,
        derivation: None,
    };
    if projected {
        return Ok(plan);
    }
    plan.rhs_roots = direct_value_roots_from_expression(values, state, value)?;
    plan.derivation = Some(alias_derivation_roots_from_expression(
        view,
        state,
        transfer.expressions,
        value,
    ));
    // Only a slot acquires a link; an existing alias receives the loaded value.
    if is_definition || mode.contains(LocalMode::SLOT) {
        let place = match statement::assignment_source(
            transfer.expressions,
            target,
            value,
            is_definition,
        ) {
            statement::AssignmentSource::Value => return Ok(plan),
            statement::AssignmentSource::SelfPlace => {
                plan.preserve_slot = true;
                return Ok(plan);
            }
            statement::AssignmentSource::Place(place) => place,
        };
        let Some(source) = view.index_of(place.root) else {
            return Ok(plan);
        };
        let projected =
            statement::AssignmentRoute::for_source(place) == statement::AssignmentRoute::Pin;
        let mut resolved = resolve_place(view, state, transfer.expressions, &place)
            .expect("assignment source's root is in the layout");
        // Keep this obligation on the selected address, not on the entire binding.
        // Aliases and published fields then inherit it through the normal storage graph.
        if projected
            && is_definition
            && transfer
                .guard_selections
                .pattern_capture_subject(view.local_ids[local])
                .is_some()
        {
            use super::super::state::ReceiverDependency;
            // The final projection names the capture itself. Its prefixes are the subject
            // and its holders, which remain stable even when the source alias goes away.
            let prefixes = resolved.address.selection_prefix().to_vec();
            for cell in prefixes
                .into_iter()
                .chain(resolved.traversal.as_slice().iter().copied())
            {
                resolved
                    .address
                    .add_retained_dependencies(&[ReceiverDependency::Selection(cell)]);
            }
            if resolved.traversal_coverage == Coverage::Partial
                || resolved.address.selection_prefix_coverage() == Coverage::Partial
            {
                resolved
                    .address
                    .add_retained_dependencies(&[ReceiverDependency::SelectionUnknown]);
            }
        }
        if qualified_pin && projected {
            call_capture::preserve_qualified_projection(&mut resolved, || true);
        }
        if !projected && !is_definition {
            let own_cell = CellId::Slot(WrapperId::current(local));
            plan.preserve_slot = resolved.address.cells().contains(&own_cell)
                || resolved.address.coverage == Coverage::Partial;
            if resolved.address.definite() == Some(own_cell) {
                return Ok(plan);
            }
        }
        // Scratch can carry a shared link but its synthetic mutability grants no authority.
        let exclusive = view.local_mutable[local]
            && !is_compiler_owned_scratch_local(transfer, view.local_ids[local]);
        let heap = if projected {
            layer::is_heap_value(transfer, value)?
        } else {
            view.local_has_in_place_mutation_surface[source]
        };
        let capture_payload = !is_definition
            && mode.contains(LocalMode::ALIAS)
            && (heap || state.has_value_alternatives());
        // Loading the terminal value consumes its holder; keep the route proof in the plan.
        let isolated_projection = projected && layer::isolated_projected_binding(state, &resolved);
        if capture_payload || exclusive && heap {
            state.load_place_content(&mut resolved, view.local_mutable, !heap);
        }
        plan.acquisition = Some(AssignmentAcquisition {
            source,
            projected,
            isolated_projection,
            exclusive,
            capture_payload,
            resolved,
        });
    }
    Ok(plan)
}

fn check_assignment(
    context: &mut AssignTransferContext<'_, '_>,
    target: &HirPlace,
    value: HirValueId,
    plan: &AssignmentPlan,
) -> Result<(), BorrowCheckError> {
    let transfer = context.context;
    let layout = context.layout;
    let state = &*context.state;
    let local = plan.local;
    let mut check = AccessCheckContext {
        context: transfer,
        layout,
        state,
        block_id: context.block_id,
        tracker: context.tracker,
        location: context.location,
        span: context.span,
        stats: &mut *context.stats,
        actor_index_hint: Some(local),
        current_order: context.current_order,
    };

    if let Some(resolved) = &plan.destination {
        let roots = if plan.projected {
            let mut roots = roots_for_place(
                layout,
                check.state,
                target,
                check.location,
                check.span,
                &transfer.diagnostics,
            )?;
            report_place_cells(check.state, &resolved.address, &mut roots);
            check_place_replacement(&mut check, resolved, &roots)?;
            roots
        } else {
            check_local_update_access(&mut check, resolved)?
        };
        check.tracker.record_write(&roots);
    }
    if plan.projected {
        return Ok(());
    }
    // The cell store and the new link are two accesses of one operation.
    check.tracker.clear_reservations();
    if plan.is_definition
        && plan.mode.is_definitely_uninit()
        && layout.local_mutable[local]
        && let Some(roots) = plan.rhs_roots.as_ref().filter(|roots| !roots.is_empty())
        && roots.iter_ones().all(|root| layout.local_mutable[root])
        && let statement::DirectValueRoots::Load(place) =
            statement::direct_value_root_source(transfer.expressions, value)
    {
        check.actor_index_hint = layout.index_of(place.root);
        let status = place_transfer_status(&check, value, &place, roots)?;
        context
            .value_fact_buffer
            .record_optional_transfer(value, status, roots);
    }
    if let Some(acquisition) = &plan.acquisition {
        let resolved = &acquisition.resolved;
        check.span = transfer.expressions.expression(value).span;
        check.actor_index_hint = Some(acquisition.source);
        if acquisition.exclusive {
            check_cell_permission(&check, resolved)?;
            let roots = plan
                .rhs_roots
                .as_ref()
                .expect("a place acquisition has roots");
            let mut reported;
            let roots = if acquisition.projected {
                roots
            } else {
                reported = roots.clone();
                report_place_cells(check.state, &resolved.address, &mut reported);
                &reported
            };
            check_access(
                &mut check,
                roots,
                footprint(resolved, PlaceUse::Acquire),
                Some(resolved),
                STORE_ACCESS,
            )?;
        } else if acquisition.projected && check.state.has_dependency_carriers() {
            check.stats.observations.tail.observe(
                check.state,
                &footprint(resolved, PlaceUse::Acquire),
                false,
                Some(acquisition.source),
                check.span,
            );
        }
    }
    Ok(())
}

fn check_ordered_construction(
    context: &BorrowTransferContext<'_>,
    state: &BorrowState,
    expression: HirValueId,
    captured: &CapturedValue,
    recipe: &OrderedFreshRecipe,
) -> Result<(), BorrowCheckError> {
    let mismatch = || {
        context
            .diagnostics
            .internal_error("Executed fresh store disagrees with its certified construction")
    };
    let expression = context.expressions.expression(expression);
    let HirExpressionKind::StructConstruct { fields, .. } = expression.kind else {
        return Err(mismatch());
    };
    let [object] = captured.values.as_slice() else {
        return Err(mismatch());
    };
    if !object.writable || !captured.views.is_empty() || !captured.alternatives.is_empty() {
        return Err(mismatch());
    }
    let fields = context.expressions.struct_fields(fields);
    if fields.len() != recipe.fields.len()
        || !project_type_id_to_canonical_identity(
            expression.ty,
            context.type_environment,
            &context.type_projection,
        )
        .is_ok_and(|identity| identity == recipe.allocation)
    {
        return Err(mismatch());
    }
    for &(field, _) in fields {
        let [child] = state.value_cell(CellId::Projected(object.id, FieldKey::Field(field.0)))
        else {
            return Err(mismatch());
        };
        if child.kind != ValueKind::Scalar || !child.deps.is_empty() {
            return Err(mismatch());
        }
    }
    #[cfg(feature = "benchmark_counters")]
    increment_frontend_counter(FrontendCounter::BorrowOrderedExtractionConstructors);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn publish_assignment(
    values: &LayerValueContext<'_, '_>,
    state: &mut BorrowState,
    observations: &mut crate::compiler_frontend::analysis::borrow_checker::transfer::observations::ValueObservations,
    order: OrderKey,
    value: HirValueId,
    plan: AssignmentPlan,
    pristine_definition: Option<usize>,
    fresh: Option<&OrderedFreshRecipe>,
) -> Result<(), BorrowCheckError> {
    let AssignmentPlan {
        local,
        mode,
        is_definition,
        projected,
        destination,
        acquisition,
        preserve_slot,
        rhs_roots,
        derivation,
    } = plan;
    if projected {
        let addresses = destination
            .expect("projected assignment has an address")
            .address;
        let has_layer = !state.layer_is_empty();
        // Permission replay must observe a definite replacement. An empty
        // layer would otherwise leave the lazy entry child visible to a later write.
        let stored = stored_values(
            values,
            state,
            value,
            has_layer || values.materialise_replacement,
        )?;
        if let Some(recipe) = fresh {
            check_ordered_construction(values.context, state, value, &stored, recipe)?;
        }
        if has_layer || values.materialise_replacement || !stored.is_empty() {
            let receipt = state.publish_store(&TypedStore::replace_cells(addresses, stored));
            observations.publish(receipt);
        }
        return Ok(());
    }

    let rhs_roots = rhs_roots.unwrap_or_else(|| RootSet::empty(values.view.local_count()));
    let derivation = derivation.expect("whole assignment plans carry derivation");
    let (binding, place_payload) = if let Some(acquisition) = acquisition {
        let AssignmentAcquisition {
            source,
            projected,
            isolated_projection,
            exclusive,
            capture_payload,
            mut resolved,
        } = acquisition;
        if projected {
            resolved.address.retain_selection_prefix(
                resolved.traversal.as_slice(),
                resolved.traversal_coverage,
            );
        }
        // A shared aggregate pin masks its own wrapper permission, not the source route's.
        let forward_permission = exclusive
            || values
                .context
                .diagnostics
                .local_origin_kind(values.view.local_ids[local])
                == Some(HirLocalOriginKind::CompilerAggregateOperandPin);
        if projected {
            let (binding, payload) = capture_projected_binding(
                state,
                values.view.local_mutable,
                resolved,
                forward_permission,
                capture_payload,
                isolated_projection,
            );
            (Some(binding), payload)
        } else {
            let wrapper_writable = resolved.wrapper_readonly_source().is_none();
            let payload = resolved.content.filter(|_| capture_payload).map(|content| {
                layer::stored_allocations(
                    values.view.local_mutable,
                    state,
                    content,
                    wrapper_writable,
                )
            });
            (
                Some(BindingSpec::Link {
                    source: WrapperId::current(source),
                    writable: forward_permission,
                }),
                payload,
            )
        }
    } else {
        (None, None)
    };

    if is_definition {
        let defines_slot = binding.is_none();
        let mut slot = if defines_slot {
            capture_slot_value(values, state, value, false)?
        } else {
            Default::default()
        };
        let mut detachments = if defines_slot {
            Default::default()
        } else {
            CapturedDetachments::from_load(values, state, value)
        };
        let mut binding = binding.unwrap_or(BindingSpec::Slot);
        if matches!(&binding, BindingSpec::Link { source, .. } if *source == WrapperId::current(local))
        {
            state.retain_captured_wrapper(local);
        }
        let first = pristine_definition == Some(local);
        let names = |id| state.is_current_allocation_of(id, local);
        let captures_old = first
            && (rhs_roots.contains(local)
                || slot.names_allocation(&names)
                || detachments.names_allocation(&names)
                || match &binding {
                    BindingSpec::Slot => false,
                    BindingSpec::Link { source, .. } => *source == WrapperId::current(local),
                    BindingSpec::Projected {
                        addresses,
                        origin,
                        owner,
                        route_roots,
                        ..
                    } => {
                        *origin == WrapperId::current(local)
                            || *owner == Some(WrapperId::current(local))
                            || route_roots.contains(local)
                            || addresses.captures_current(local, names)
                    }
                    #[cfg(test)]
                    BindingSpec::Alias { .. } => {
                        unreachable!("assignment captures a link or projection")
                    }
                });
        if first && !captures_old && state.can_publish_first_definition(local) {
            state.update_local_state(local, LocalState::slot(values.view.local_count()));
        } else {
            let before = observations.before_retirement(state, local, true);
            let next = LocalState::slot(values.view.local_count());
            let retirement = if first {
                let retirement = state.retire_binding_allocation(local, order);
                state.update_local_state(local, next);
                retirement
            } else {
                state.rebind_local(local, next, order)
            };
            observations.after_retirement(before, state, retirement);
            slot.remap(state, retirement);
            detachments.remap(state, retirement);
            remap_binding_capture(&mut binding, state, retirement);
        }
        let mut derivation = derivation;
        derivation.remove(local);
        if defines_slot {
            state.set_binding(
                local,
                binding,
                RootSet::empty(values.view.local_count()),
                derivation,
            );
            let receipt = layer::publish_slot_capture(state, local, None, slot, rhs_roots);
            observations.publish(receipt);
        } else {
            let receipt = state.set_binding(local, binding, rhs_roots, derivation);
            observations.publish(receipt);
            detachments.apply(state, local);
        }
        // Retiring an alias can leave a prior wrapper without any remaining routes.
        if mode.contains(LocalMode::ALIAS) {
            observations.prune_retired_wrappers(state);
        }
        return Ok(());
    }

    let mut addresses = destination
        .expect("an assignment has pre-state destinations")
        .address;
    if binding.is_some() || preserve_slot {
        if mode.contains(LocalMode::ALIAS) {
            addresses = state.resolve_alias_cells(local);
        } else {
            addresses = AddressSet::from_cells([], Coverage::Complete);
        }
    }

    if let Some(mut binding) = binding {
        let stores = mode.contains(LocalMode::ALIAS);
        let mut stored = place_payload.unwrap_or_default();
        let mut detachments = CapturedDetachments::from_load(values, state, value);
        let captures_old_holder = matches!(&binding, BindingSpec::Projected { addresses, .. }
            if addresses.cells().iter().any(|cell| matches!(*cell, CellId::Projected(holder, _)
                if state.alloc_origin_local(holder) == Some(local))));
        if !preserve_slot && (!state.layer_is_empty() || !stored.is_empty() || captures_old_holder)
        {
            let before = observations.before_retirement(state, local, false);
            let retirement = state.retire_slot_value(local, order);
            observations.after_retirement(before, state, retirement);
            addresses.remap_allocations(state, retirement);
            stored.remap(state, retirement);
            detachments.remap(state, retirement);
            remap_binding_capture(&mut binding, state, retirement);
        }
        if stores {
            let receipt = state.publish_store(
                &TypedStore::write_through(addresses, stored, Replacement::May, local)
                    .with_slot_roots(rhs_roots.clone()),
            );
            observations.publish(receipt);
        }
        let receipt =
            state.transition_slot_to_alias(local, binding, rhs_roots, derivation, preserve_slot);
        observations.publish(receipt);
        detachments.apply(state, local);
    } else if !preserve_slot
        && let Some(CellId::Slot(wrapper)) = addresses.definite()
        && wrapper.age == WrapperAge::Current
    {
        let mut captured = capture_slot_value(values, state, value, true)?;
        if captured.has_facts() || !state.layer_is_empty() {
            let before = observations.before_retirement(state, wrapper.local, false);
            let retirement = state.retire_slot_value(wrapper.local, order);
            observations.after_retirement(before, state, retirement);
            captured.remap(state, retirement);
        }
        state.mark_slot_derivation(wrapper.local, derivation);
        let receipt = layer::publish_slot_capture(
            state,
            wrapper.local,
            (local != wrapper.local).then_some(local),
            captured,
            rhs_roots,
        );
        observations.publish(receipt);
    } else if !preserve_slot || mode.contains(LocalMode::ALIAS) {
        let stored = stored_values(values, state, value, true)?;
        let mut store = if preserve_slot {
            TypedStore::write_through(addresses, stored, Replacement::May, local)
        } else {
            let complete = addresses.coverage == Coverage::Complete;
            let store = TypedStore::replace_cells(addresses, stored);
            if complete && mode.contains(LocalMode::ALIAS) {
                store.with_actor_observation(local)
            } else {
                store
            }
        };
        store = store.with_slot_roots(rhs_roots);
        if mode.contains(LocalMode::SLOT) && !preserve_slot {
            state.mark_slot_derivation(local, derivation);
        }
        let receipt = state.publish_store(&store);
        observations.publish(receipt);
    }
    Ok(())
}

fn remap_binding_capture(
    binding: &mut BindingSpec,
    state: &BorrowState,
    retirement: AllocationRetirement,
) {
    match binding {
        BindingSpec::Link { source, .. } => *source = retirement.remap_wrapper(*source),
        BindingSpec::Projected {
            addresses,
            origin,
            owner,
            ..
        } => {
            addresses.remap_allocations(state, retirement);
            *origin = retirement.remap_wrapper(*origin);
            *owner = owner.map(|owner| retirement.remap_wrapper(owner));
        }
        BindingSpec::Slot => {}
        #[cfg(test)]
        BindingSpec::Alias { .. } => {
            unreachable!("assignments capture immediate links or projections")
        }
    }
}

// WHAT: Reports whether a local is compiler-owned scratch/result storage rather than a
//      user-declared mutable binding.
// WHY: fresh compiler-owned scratch locals carry shared alias state through compiler-introduced
//      control flow without requesting source-exclusive access, so the uninit-assignment
//      exclusive-access check must be skipped for them. User bindings and any origin outside the
//      proven compiler-owned set keep the existing rules.
fn is_compiler_owned_scratch_local(
    context: &BorrowTransferContext<'_>,
    local: crate::compiler_frontend::hir::ids::LocalId,
) -> bool {
    matches!(
        context.diagnostics.local_origin_kind(local),
        Some(HirLocalOriginKind::CompilerTemp)
    )
}

fn place_root_local_index(layout: &FunctionLayout, place: &HirPlace) -> Option<usize> {
    layout.index_of(place.root)
}

/// The source binding index and place a place-valued load names.
///
/// WHY: the identity helpers below must agree on which expressions are places, and they all need
/// the source binding index. One check keeps their preambles from drifting apart.
fn place_load_source(
    view: OperationView<'_>,
    expressions: &HirExpressionStore,
    expression_id: HirValueId,
) -> Option<(usize, HirPlace)> {
    let place = statement::place_load(expressions, expression_id)?;
    Some((view.index_of(place.root)?, place))
}

fn direct_value_roots_from_expression(
    values: &LayerValueContext<'_, '_>,
    state: &BorrowState,
    expression_id: HirValueId,
) -> Result<Option<RootSet>, BorrowCheckError> {
    use statement::DirectValueRoots;

    match statement::direct_value_root_source(values.context.expressions, expression_id) {
        DirectValueRoots::Unspecified => Ok(None),
        DirectValueRoots::Empty => Ok(Some(RootSet::empty(values.view.local_count()))),
        DirectValueRoots::Load(place) => {
            increment_frontend_counter(FrontendCounter::BorrowPlaceAccessCount);
            let index = require_place_index(
                values.view.index_of(place.root),
                &values.context.diagnostics,
                &place,
            )?;
            Ok(Some(state.effective_roots(index)))
        }
    }
}

fn require_place_index(
    index: Option<usize>,
    diagnostics: &BorrowDiagnostics<'_>,
    place: &HirPlace,
) -> Result<usize, BorrowCheckError> {
    index.ok_or_else(|| {
        diagnostics.internal_error(format!(
            "Borrow checker could not resolve place local '{}' in the current function",
            place.root,
        ))
    })
}

/// Must-set of aliases through which a read was derived, for access exemptions.
fn alias_derivation_roots_from_expression(
    view: OperationView<'_>,
    state: &BorrowState,
    expressions: &HirExpressionStore,
    expression_id: HirValueId,
) -> RootSet {
    let expression = expressions.expression(expression_id);
    let HirExpressionKind::Load(place) = &expression.kind else {
        return RootSet::empty(view.local_count());
    };
    let Some(source_index) = view.index_of(place.root) else {
        return RootSet::empty(view.local_count());
    };
    state.derived_roots_from_source(source_index)
}

/// Report authored origins without making attribution part of overlap.
fn report_place_cells(state: &BorrowState, addresses: &AddressSet, roots: &mut RootSet) {
    for &cell in addresses.cells() {
        match cell {
            CellId::Slot(wrapper) if wrapper.age == WrapperAge::Current => {
                roots.insert(wrapper.local)
            }
            CellId::Projected(holder, _) => {
                if let Some(origin) = state.alloc_origin_local(holder) {
                    roots.insert(origin);
                }
            }
            CellId::Slot(_) => {}
        }
    }
}

fn roots_for_place(
    layout: &FunctionLayout,
    state: &BorrowState,
    place: &HirPlace,
    location: Option<SourceSpan>,
    span: Option<SourceSpan>,
    diagnostics: &BorrowDiagnostics<'_>,
) -> Result<RootSet, BorrowCheckError> {
    increment_frontend_counter(FrontendCounter::BorrowPlaceAccessCount);

    let local_index = require_place_index(layout.index_of(place.root), diagnostics, place)?;

    if state.binding_mode(local_index).is_definitely_uninit() {
        return Err(diagnostics.use_of_uninitialized_local(
            diagnostics.local_place(layout.local_ids[local_index]),
            span.or(location),
        ));
    }

    Ok(state.effective_roots(local_index))
}

/// Pending step for the shared-read walk over one expression tree.
///
/// WHAT: `Visit` enters an expression. `Finish` runs the work that follows its children, which is
/// a place access check for `Load`/`Copy` or the shared-read classification for other nodes.
/// WHY: children must be processed before a parent's own check. The shared root accumulator
/// is read after those children finish. An explicit stack keeps that order.
#[derive(Clone, Copy)]
enum SharedReadStep {
    Visit {
        expression_id: HirValueId,
        location: Option<SourceSpan>,
        tag_only: bool,
    },
    Finish {
        expression_id: HirValueId,
        value_span: Option<SourceSpan>,
        usage: PlaceUse,
    },
}

impl SharedReadStep {
    fn visit(expression_id: HirValueId, location: Option<SourceSpan>) -> Self {
        Self::Visit {
            expression_id,
            location,
            tag_only: false,
        }
    }
}

fn record_shared_reads_in_place_indices(
    env: &mut SharedReadEnv<'_, '_>,
    place: &HirPlace,
    location: Option<SourceSpan>,
    roots: &mut RootSet,
) -> Result<(), BorrowCheckError> {
    let expressions = env.context.expressions;
    let mut steps = Vec::new();
    steps.extend(
        expressions
            .place_index_values(*place)
            .rev()
            .map(|index| SharedReadStep::visit(index, location)),
    );
    run_shared_read_steps(env, &mut steps, roots)
}

fn record_assignment_value_reads(
    env: &mut SharedReadEnv<'_, '_>,
    target: &HirPlace,
    is_definition: bool,
    value: HirValueId,
    location: Option<SourceSpan>,
) -> Result<(), BorrowCheckError> {
    let layout = env.layout;
    let expressions = env.context.expressions;
    let mut roots = RootSet::empty(layout.local_count());
    if target.projections.is_empty()
        && let Some(local) = layout.index_of(target.root)
        && layout.local_mutable[local]
        && (is_definition || env.state.binding_mode(local).contains(LocalMode::SLOT))
        && !is_compiler_owned_scratch_local(env.context, target.root)
        && let Some((source, place)) =
            place_load_source(OperationView::from_layout(layout), expressions, value)
        && (is_definition || source != local || !place.projections.is_empty())
    {
        // Another writer must conflict with the exclusive acquisition, not with
        // a preliminary shared checkout of the same terminal cell.
        record_shared_reads_in_place_indices(env, &place, location, &mut roots)?;
        roots.union_with(&roots_for_place(
            layout,
            env.state,
            &place,
            location,
            expressions.expression(value).span,
            &env.context.diagnostics,
        )?);
        record_shared_read_classification(env, value, &roots);
        return Ok(());
    }
    record_shared_reads_in_expression(env, value, location, &mut roots)
}

fn record_shared_reads_in_expression(
    env: &mut SharedReadEnv<'_, '_>,
    expression_id: HirValueId,
    location: Option<SourceSpan>,
    roots: &mut RootSet,
) -> Result<(), BorrowCheckError> {
    let mut steps = vec![SharedReadStep::visit(expression_id, location)];
    run_shared_read_steps(env, &mut steps, roots)
}

fn record_discriminant_read(
    env: &mut SharedReadEnv<'_, '_>,
    scrutinee: HirValueId,
    location: Option<SourceSpan>,
    roots: &mut RootSet,
) -> Result<(), BorrowCheckError> {
    let mut steps = vec![SharedReadStep::Visit {
        expression_id: scrutinee,
        location,
        tag_only: true,
    }];
    run_shared_read_steps(env, &mut steps, roots)
}

/// WHAT: drains the shared-read stack, visiting children in source order.
/// WHY: the single `roots` accumulator is shared across the whole walk, so each post-children
/// classification sees all roots accumulated up to that point.
fn run_shared_read_steps(
    env: &mut SharedReadEnv<'_, '_>,
    steps: &mut Vec<SharedReadStep>,
    roots: &mut RootSet,
) -> Result<(), BorrowCheckError> {
    let expressions = env.context.expressions;

    while let Some(step) = steps.pop() {
        match step {
            SharedReadStep::Visit {
                expression_id,
                location,
                tag_only,
            } => {
                let expression = expressions.expression(expression_id);
                match &expression.kind {
                    HirExpressionKind::Number(_)
                    | HirExpressionKind::FixedScalar(_)
                    | HirExpressionKind::Bool(_)
                    | HirExpressionKind::Char(_)
                    | HirExpressionKind::StringLiteral(_)
                    | HirExpressionKind::StructuralString { .. } => {
                        record_shared_read_classification(env, expression_id, roots);
                    }

                    HirExpressionKind::Load(_) | HirExpressionKind::Copy(_) => {
                        let value_span = env
                            .context
                            .diagnostics
                            .value_error_span(expression_id, expression.span.or(location));
                        // Only a load can inspect the tag without reading the payload.
                        let usage =
                            if tag_only && matches!(expression.kind, HirExpressionKind::Load(_)) {
                                PlaceUse::ReadDiscriminant
                            } else {
                                PlaceUse::Read
                            };
                        steps.push(SharedReadStep::Finish {
                            expression_id,
                            value_span,
                            usage,
                        });
                        let first = expressions.push_child_values_in_source_order(
                            expression_id,
                            steps,
                            |child| SharedReadStep::visit(child, value_span),
                        );
                        steps.extend(first);
                    }

                    HirExpressionKind::BinOp {
                        left,
                        op: HirBinOp::Eq | HirBinOp::Ne,
                        right,
                    } if layer::is_option_none(&expressions.expression(*left).kind)
                        || layer::is_option_none(&expressions.expression(*right).kind) =>
                    {
                        // Comparing to `none` can't inspect a payload, whichever side is absent.
                        steps.push(SharedReadStep::Finish {
                            expression_id,
                            value_span: None,
                            usage: PlaceUse::Read,
                        });
                        for &expression_id in [right, left] {
                            steps.push(SharedReadStep::Visit {
                                expression_id,
                                location,
                                tag_only: true,
                            });
                        }
                    }

                    // WHY: the store lists the children of every other compound expression in source
                    // order; this node's classification runs in `Finish` after they are visited.
                    _ => {
                        steps.push(SharedReadStep::Finish {
                            expression_id,
                            value_span: None,
                            usage: PlaceUse::Read,
                        });
                        let first = expressions.push_child_values_in_source_order(
                            expression_id,
                            steps,
                            |child| SharedReadStep::visit(child, location),
                        );
                        steps.extend(first);
                    }
                }
            }

            SharedReadStep::Finish {
                expression_id,
                value_span,
                usage,
            } => match &expressions.expression(expression_id).kind {
                HirExpressionKind::Load(place) => {
                    let place_roots = check_shared_place_read(
                        env,
                        Some(expression_id),
                        place,
                        value_span,
                        usage,
                    )?;
                    roots.union_with(&place_roots);
                    record_shared_read_classification(env, expression_id, roots);
                }

                HirExpressionKind::Copy(place) => {
                    let place_roots = check_shared_place_read(
                        env,
                        Some(expression_id),
                        place,
                        value_span,
                        usage,
                    )?;
                    roots.union_with(&place_roots);
                    // WHY: a direct copy records only its own roots and skips classification
                    // from the accumulated roots.
                    env.value_fact_buffer.record(
                        expression_id,
                        ValueAccessClassification::SharedRead,
                        &place_roots,
                    );
                }

                _ => record_shared_read_classification(env, expression_id, roots),
            },
        }
    }

    Ok(())
}

/// WHAT: checks one direct place read against live borrows and returns the roots it touches.
/// WHY: `Load` and `Copy` share this access check, so the walk keeps one copy of it.
fn check_shared_place_read(
    env: &mut SharedReadEnv<'_, '_>,
    expression: Option<HirValueId>,
    place: &HirPlace,
    value_span: Option<SourceSpan>,
    usage: PlaceUse,
) -> Result<RootSet, BorrowCheckError> {
    let value_roots = roots_for_place(
        env.layout,
        env.state,
        place,
        value_span,
        value_span,
        &env.context.diagnostics,
    )?;
    let mut access_roots = value_roots.clone();
    let actor_index_hint = place_root_local_index(env.layout, place);
    let heap = if place.projections.is_empty() {
        actor_index_hint.is_some_and(|actor| env.layout.local_has_in_place_mutation_surface[actor])
    } else {
        layer::is_heap_value(
            env.context,
            expression.expect("projected read has a HIR value"),
        )?
    };
    let mut check = AccessCheckContext {
        context: env.context,
        layout: env.layout,
        state: env.state,
        block_id: env.block_id,
        tracker: env.tracker,
        location: value_span,
        span: value_span,
        stats: env.stats,
        actor_index_hint,
        current_order: env.current_order,
    };
    check_shared_place_access(&mut check, place, &mut access_roots, heap, usage)?;
    Ok(value_roots)
}

/// WHAT: records the shared-read classification of an expression from the accumulated roots.
/// WHY: every non-copy node reports the roots gathered so far, so a leaf after a shared read
/// also reports those roots.
fn record_shared_read_classification(
    env: &mut SharedReadEnv<'_, '_>,
    expression_id: HirValueId,
    roots: &RootSet,
) {
    let classification = if roots.is_empty() {
        ValueAccessClassification::None
    } else {
        ValueAccessClassification::SharedRead
    };
    env.value_fact_buffer
        .record(expression_id, classification, roots);
}

/// Pending expression for root collection.
///
/// WHAT: one expression still to visit, with the span fallback for its root collection.
/// WHY: the walk runs on an explicit stack, so deep expression chains do not consume native stack.
#[derive(Clone, Copy)]
struct RootCollectStep {
    expression_id: HirValueId,
    span: Option<SourceSpan>,
}

fn collect_expression_roots(
    expressions: &HirExpressionStore,
    expression_id: HirValueId,
    out: &mut RootSet,
    span: Option<SourceSpan>,
    mut roots_for_place: impl FnMut(&HirPlace, Option<SourceSpan>) -> Result<RootSet, BorrowCheckError>,
) -> Result<(), BorrowCheckError> {
    let mut pending = vec![RootCollectStep {
        expression_id,
        span,
    }];

    while let Some(step) = pending.pop() {
        let expression = expressions.expression(step.expression_id);
        if let HirExpressionKind::Load(place) = &expression.kind {
            let roots = roots_for_place(place, step.span.or(expression.span))?;
            out.union_with(&roots);
        }
        let first = expressions.push_child_values_in_source_order(
            step.expression_id,
            &mut pending,
            |child| RootCollectStep {
                expression_id: child,
                span: expressions.expression(child).span,
            },
        );
        pending.extend(first);
    }

    Ok(())
}

/// WHAT: decides whether the operation reading `place` can take over its value.
/// WHY: an assigned value and a literal child need the same proof as a call argument. No later
///      use of the source is not enough while another binding still observes the value.
///
/// The caller sets the check's actor to the place's root and compares the operation's other reads.
fn place_transfer_status(
    check: &AccessCheckContext<'_, '_>,
    expression: HirValueId,
    place: &HirPlace,
    roots: &RootSet,
) -> Result<OptionalTransferStatus, BorrowCheckError> {
    if classify_move_decision(check.layout, check.block_id, roots, check.current_order)
        == MoveDecision::Borrow
    {
        return Ok(OptionalTransferStatus::Borrow);
    }
    let source = resolve_read_value(check.context, check.layout, check.state, expression, place)?;
    let mut access = footprint(&source, PlaceUse::Read);
    Ok(
        if is_exclusive_for_transfer(check, &mut access, Some(&source))? {
            OptionalTransferStatus::Transfer
        } else {
            OptionalTransferStatus::Borrow
        },
    )
}

/// Resolve a place read together with the contents its value can reach.
fn resolve_read_value(
    context: &BorrowTransferContext<'_>,
    layout: &FunctionLayout,
    state: &BorrowState,
    expression: HirValueId,
    place: &HirPlace,
) -> Result<PlaceResolution, BorrowCheckError> {
    let view = OperationView::from_layout(layout);
    let root = require_place_index(view.index_of(place.root), &context.diagnostics, place)?;
    let mut source = resolve_place(view, state, context.expressions, place)
        .expect("a read's root is in the layout");
    let heap = if place.projections.is_empty() {
        view.local_has_in_place_mutation_surface[root]
    } else {
        layer::is_heap_value(context, expression)?
    };
    if heap {
        state.load_place_content(&mut source, view.local_mutable, false);
    }
    Ok(source)
}

/// One operation that may build map or collection literals, before it publishes any effect.
///
/// WHAT: records optional transfer advice for the direct place children of those literals.
/// WHY: once the operation publishes, its result observes its own children. Its shared reads
///      would also count against them, so this check uses the state the operation starts from.
pub(super) struct AggregateTransferContext<'a, 'module> {
    pub(super) context: &'a BorrowTransferContext<'module>,
    pub(super) layout: &'a FunctionLayout,
    pub(super) state: &'a BorrowState,
    pub(super) block_id: BlockId,
    pub(super) current_order: i32,
}

struct AggregateRead {
    expression: HirValueId,
    place: HirPlace,
    root: usize,
    /// A direct child of a map or collection literal, which the literal may take over.
    may_transfer: bool,
}

impl AggregateTransferContext<'_, '_> {
    pub(super) fn record(
        &self,
        values: impl IntoIterator<Item = HirValueId>,
        value_facts: &mut ValueFactBuffer,
    ) -> Result<(), BorrowCheckError> {
        let reads = self.collect_reads(values);
        if !reads.iter().any(|read| read.may_transfer) {
            return Ok(());
        }
        // Advice reports no access, so the probes share their own empty tracker and counts.
        let mut tracker = StatementAccessTracker::new(self.layout.local_count());
        let mut check = AccessCheckContext {
            context: self.context,
            layout: self.layout,
            state: self.state,
            block_id: self.block_id,
            tracker: &mut tracker,
            location: None,
            span: None,
            stats: &mut BlockTransferStats::default(),
            actor_index_hint: None,
            current_order: self.current_order,
        };
        // One literal can hold many children, so their overlap is indexed once. Each read has a
        // second position after all the others, which lets one query cover both directions.
        let mut siblings = None;
        for (position, read) in reads.iter().enumerate() {
            if !read.may_transfer {
                continue;
            }
            let roots = self.state.effective_roots(read.root);
            if roots.is_empty() {
                continue;
            }
            check.actor_index_hint = Some(read.root);
            let mut status = place_transfer_status(&check, read.expression, &read.place, &roots)?;
            if status == OptionalTransferStatus::Transfer && reads.len() > 1 {
                if siblings.is_none() {
                    siblings = Some(self.index_reads(&reads)?);
                }
                let (accesses, index) = siblings.as_mut().expect("sibling reads are indexed");
                let mut probe = accesses[position].clone();
                probe.usage = probe.usage.for_transfer_probe();
                if index.any_later(self.state, position, &probe, |other| {
                    let other = other % accesses.len();
                    other != position
                        && overlap(self.state, &probe, &accesses[other]) != Overlap::No
                }) {
                    status = OptionalTransferStatus::Borrow;
                }
            }
            value_facts.record_optional_transfer(read.expression, status, &roots);
        }
        Ok(())
    }

    /// Every place the operation reads, in source order. Struct and variant fields never receive
    /// transfer advice, but they can read the same value as a literal's child.
    fn collect_reads(
        &self,
        values: impl IntoIterator<Item = HirValueId>,
    ) -> InlineVec<AggregateRead> {
        let expressions = self.context.expressions;
        let mut reads = InlineVec::Empty;
        let mut pending = Vec::new();
        for value in values {
            let mut next = Some((value, false));
            while let Some((id, literal_child)) = next.take().or_else(|| pending.pop()) {
                let expression = expressions.expression(id);
                if let HirExpressionKind::Load(place) | HirExpressionKind::Copy(place) =
                    &expression.kind
                    && let Some(root) = self.layout.index_of(place.root)
                    // The operation itself reports a read of an uninitialised local.
                    && !self.state.binding_mode(root).is_definitely_uninit()
                {
                    reads.push(AggregateRead {
                        expression: id,
                        place: *place,
                        root,
                        may_transfer: literal_child
                            && matches!(
                                statement::direct_value_root_source(expressions, id),
                                statement::DirectValueRoots::Load(_)
                            )
                            && !is_implicitly_copied_scalar(expression.ty),
                    });
                }
                let is_literal = matches!(
                    expression.kind,
                    HirExpressionKind::MapLiteral(_) | HirExpressionKind::Collection(_)
                );
                next = expressions.push_child_values_in_source_order(id, &mut pending, |child| {
                    (child, is_literal)
                });
            }
        }
        reads
    }

    fn index_reads(
        &self,
        reads: &[AggregateRead],
    ) -> Result<(Vec<AccessFootprint>, OperandAccessIndex), BorrowCheckError> {
        let accesses = reads
            .iter()
            .map(|read| {
                resolve_read_value(
                    self.context,
                    self.layout,
                    self.state,
                    read.expression,
                    &read.place,
                )
                .map(|source| into_footprint(source, PlaceUse::Read))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let index = OperandAccessIndex::new(
            accesses.len() * 2,
            accesses.iter().chain(&accesses).enumerate(),
        );
        Ok((accesses, index))
    }
}

/// Literals copy these scalars. Other fixed widths keep their ordinary transfer decision.
fn is_implicitly_copied_scalar(ty: TypeId) -> bool {
    [
        builtin_type_ids::BOOL,
        builtin_type_ids::fixed_scalar(FixedScalar::I32),
        builtin_type_ids::fixed_scalar(FixedScalar::U32),
        builtin_type_ids::fixed_scalar(FixedScalar::F64),
        builtin_type_ids::CHAR,
        builtin_type_ids::NONE,
    ]
    .contains(&ty)
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) struct CallTransferContext<
    'a,
    'module,
    'state,
    'tracker,
    'stats,
    'facts,
> {
    context: &'a BorrowTransferContext<'module>,
    view: OperationView<'a>,
    state: &'state mut BorrowState,
    block_id: BlockId,
    current_order: i32,
    location: Option<SourceSpan>,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) call_components:
        Option<&'a [SupportId]>,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) projected_call: Option<
        &'a crate::compiler_frontend::analysis::borrow_checker::transfer::SparseCallProjection,
    >,
    pub(super) event_entry: Option<&'a super::ReplayEntry<'a>>,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) permissions:
        PermissionSink<'stats>,
    stats: &'stats mut BlockTransferStats,
    validation: Option<ValidationSink<'a, 'tracker, 'facts>>,
}

impl<'a, 'module, 'state, 'tracker, 'stats, 'facts>
    CallTransferContext<'a, 'module, 'state, 'tracker, 'stats, 'facts>
{
    #[allow(clippy::too_many_arguments)]
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn new(
        context: &'a BorrowTransferContext<'module>,
        view: OperationView<'a>,
        state: &'state mut BorrowState,
        block_id: BlockId,
        current_order: i32,
        location: Option<SourceSpan>,
        stats: &'stats mut BlockTransferStats,
        validation: Option<ValidationSink<'a, 'tracker, 'facts>>,
    ) -> Self {
        Self {
            context,
            view,
            state,
            block_id,
            current_order,
            location,
            call_components: None,
            projected_call: None,
            event_entry: None,
            permissions: None,
            stats,
            validation,
        }
    }

    fn dispatch_site(&self, dispatch: CallOperandDispatch) -> Option<CallOperandSiteId> {
        self.context.call_operands?.at_dispatch(dispatch)
    }

    fn consume_site(&mut self, site: Option<CallOperandSiteId>) {
        if let Some(site) = site {
            self.state.close_call_operand_site(site);
        }
    }

    fn acquired_operand(&self, key: CallOperandKey) -> Result<&HeldCallOperand, BorrowCheckError> {
        self.state.held_call_operand(key).ok_or_else(|| {
            self.context
                .diagnostics
                .internal_error("Scheduled call reached dispatch without an acquired operand")
        })
    }

    fn consume_schedule_only(
        &mut self,
        site: Option<CallOperandSiteId>,
    ) -> Result<(), BorrowCheckError> {
        // A projected support tracks this dispatch's lifetime, not its callee effects.
        // Its state need not supply addressable storage for unselected operands.
        if let Some(site) = site.and_then(|site| self.context.call_operands?.site(site)) {
            for stage in site.stages() {
                self.acquired_operand(stage.key)?;
            }
        }
        self.consume_site(site);
        Ok(())
    }

    pub(super) fn read_jump_arguments(
        &mut self,
        args: &[crate::compiler_frontend::hir::terminators::HirJumpArgument],
    ) -> Result<(), BorrowCheckError> {
        // Payload and dependency reads are captured on the edge, but access is checked
        // before that edge can release an enclosing operand.
        if args.is_empty()
            || self.validation.is_none()
            || self
                .state
                .held_call_operands()
                .all(|operand| operand.access.is_none())
        {
            return Ok(());
        }
        let location = self.location;
        let mut env = self.shared_read_env(location);
        for argument in args {
            let place = HirPlace::local(argument.source);
            check_shared_place_read(&mut env, None, &place, location, PlaceUse::Read)?;
        }
        Ok(())
    }

    pub(super) fn read_match(
        &mut self,
        scrutinee: HirValueId,
        arms: &[HirMatchArm],
    ) -> Result<(), BorrowCheckError> {
        if self.validation.is_none() {
            return Ok(());
        }
        let location = self.location;
        let mut env = self.shared_read_env(location);
        let mut roots = RootSet::empty(env.layout.local_count());
        let expression = env.context.expressions.expression(scrutinee);
        let custom_selection = env
            .context
            .type_environment
            .custom_type_for(expression.ty)
            .is_some()
            && arms.iter().all(|arm| {
                matches!(
                    arm.pattern,
                    HirPattern::ChoiceVariant { .. } | HirPattern::Wildcard
                )
            });
        let option_tag_only = arms.iter().all(|arm| {
            matches!(
                arm.pattern,
                HirPattern::OptionNone | HirPattern::OptionPresent | HirPattern::Wildcard
            )
        }) && env.context.type_environment.is_option(expression.ty);
        if custom_selection
            && arms
                .iter()
                .all(|arm| matches!(arm.pattern, HirPattern::Wildcard))
            && matches!(expression.kind, HirExpressionKind::Load(_))
        {
            // An irrefutable common-field pattern has no selection to read.
        } else if custom_selection || option_tag_only {
            record_discriminant_read(&mut env, scrutinee, location, &mut roots)?;
        } else {
            record_shared_reads_in_expression(&mut env, scrutinee, location, &mut roots)?;
        }
        for arm in arms {
            record_shared_reads_in_pattern(&mut env, arm)?;
        }
        Ok(())
    }

    fn shared_read_env(&mut self, location: Option<SourceSpan>) -> SharedReadEnv<'_, 'module> {
        let validation = self
            .validation
            .as_mut()
            .expect("shared reads always validate");
        SharedReadEnv {
            context: self.context,
            layout: validation.layout,
            state: self.state,
            block_id: self.block_id,
            tracker: validation.tracker,
            location,
            current_order: self.current_order,
            stats: self.stats,
            value_fact_buffer: validation.value_facts,
        }
    }
}
