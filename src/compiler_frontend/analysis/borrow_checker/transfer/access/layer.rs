//! Allocation-layer transfer hooks.
//!
//! Translates HIR places and values into allocation addresses and captures, then passes
//! them to the borrow checker's access checks and storage publisher.

#[cfg(test)]
mod tests;

use super::conflicts::check_access;
use super::overlap::{AccessFootprint, PlaceUse, footprint};
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::bindings::BindingSpec;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    AllocId, CellId, FieldKey, WrapperId,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::{
    AddressSet, CellRestriction, PlaceResolution, ResolvedPlace,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::publication::{
    Replacement, StoreReceipt,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::retirement::AllocationRetirement;
use crate::compiler_frontend::analysis::borrow_checker::state::roots::RootSet;
use crate::compiler_frontend::analysis::borrow_checker::state::store::TypedStore;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, Coverage, DependencySet, ReceiverDependency, StoredValue, ValueAlt,
    ValueKind as PayloadKind,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::{
    AccessCheckContext, BORROW_ACCESS, STORE_ACCESS, read_only_access_error, report_place_cells,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::{
    BorrowTransferContext, OperationView,
};
use crate::compiler_frontend::analysis::borrow_checker::types::LocalMode;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::ReadOnlyAccess;
use crate::compiler_frontend::hir::expression_store::{
    HirExpressionStore, HirProjection, HirValueRange,
};
use crate::compiler_frontend::hir::expressions::{
    HirExpressionKind, HirVariantCarrier, OPTION_SOME_FIELD_INDEX, OPTION_SOME_VARIANT_INDEX,
    ValueKind,
};
use crate::compiler_frontend::hir::hir_datatypes::classify_hir_type;
use crate::compiler_frontend::hir::hir_side_table::HirLocalOriginKind;
use crate::compiler_frontend::hir::ids::FunctionId;
use crate::compiler_frontend::hir::ids::{BlockId, HirValueId};
use crate::compiler_frontend::hir::patterns::HirPattern;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::terminators::HirTerminator;
use std::borrow::Cow;

pub(super) fn projection_key(projection: &HirProjection) -> FieldKey {
    match projection {
        HirProjection::Field(field) => FieldKey::Field(field.0),
        HirProjection::Payload { variant, field, .. } => payload_key(*variant, *field),
        HirProjection::OptionInner => {
            payload_key(OPTION_SOME_VARIANT_INDEX, OPTION_SOME_FIELD_INDEX)
        }
        HirProjection::Index(_) => FieldKey::Elem,
    }
}

/// Allocations `place` reaches, or `None` when its root is outside the layout.
pub(super) fn resolve_place_allocs(
    view: OperationView<'_>,
    state: &BorrowState,
    expressions: &HirExpressionStore,
    place: &HirPlace,
) -> Option<ResolvedPlace> {
    let mut resolution = resolve_place(view, state, expressions, place)?;
    state.load_place_content(&mut resolution, view.local_mutable, false);
    let mut content = resolution.content?;
    state.mark_alloc_provenance_readonly(view.local_mutable, &mut content);
    Some(content)
}

pub(super) fn resolve_place(
    view: OperationView<'_>,
    state: &BorrowState,
    expressions: &HirExpressionStore,
    place: &HirPlace,
) -> Option<PlaceResolution> {
    Some(
        state.resolve_place_path(
            view.index_of(place.root)?,
            view.local_mutable,
            expressions
                .projections(place.projections)
                .iter()
                .map(projection_key),
        ),
    )
}

pub(super) fn stored_allocations(
    local_mutable: &[bool],
    state: &BorrowState,
    resolved: ResolvedPlace,
    source_writable: bool,
) -> CapturedValue {
    let readonly = !source_writable || resolved.readonly;
    let mut value =
        capture_resolved_allocations(local_mutable, state, Cow::Owned(resolved), source_writable);
    value.restrict_permission(readonly);
    value
}

pub(super) fn capture_resolved_allocations(
    local_mutable: &[bool],
    state: &BorrowState,
    resolved: Cow<'_, ResolvedPlace>,
    source_writable: bool,
) -> CapturedValue {
    let values = resolved
        .ids
        .iter()
        .map(|&id| StoredValue {
            id,
            writable: source_writable
                && !resolved.readonly
                && state
                    .alloc_origin_local(id)
                    .is_none_or(|origin| local_mutable[origin]),
        })
        .collect();
    let (views, alternatives) = match resolved {
        Cow::Owned(place) => (place.views, place.alternatives),
        Cow::Borrowed(place) => (place.views.clone(), place.alternatives.clone()),
    };
    CapturedValue {
        values,
        views,
        alternatives,
    }
}

pub(super) fn isolated_projected_binding(state: &BorrowState, resolved: &PlaceResolution) -> bool {
    let (holders, _) = resolved.final_projection().expect("projected source");
    let source = resolved.route.local;
    state.binding_mode(source) == LocalMode::SLOT
        && state.binding(source).value_roots().is_empty()
        && !state.has_layer_binding(source)
        && resolved.address.definite().is_some()
        && matches!(holders.ids.as_slice(), [holder] if
            state.alloc_origin_local(*holder) == Some(source))
}

pub(super) fn capture_projected_binding(
    state: &BorrowState,
    local_mutable: &[bool],
    mut resolved: PlaceResolution,
    writable: bool,
    capture_payload: bool,
    isolated: bool,
) -> (BindingSpec, Option<CapturedValue>) {
    let source = resolved.route.local;
    let readonly_source = resolved.cell_restriction().map(CellRestriction::source);
    let mut route_roots = state.binding(source).attribution_roots();
    route_roots.union_with(&state.effective_roots(source));
    let owner = resolved.projection_owner();
    let payload = capture_payload.then(|| {
        stored_allocations(
            local_mutable,
            state,
            resolved
                .content
                .take()
                .expect("projected capture requests content"),
            readonly_source.is_none(),
        )
    });
    (
        BindingSpec::Projected {
            addresses: resolved.address,
            origin: WrapperId::current(source),
            owner,
            writable: writable && readonly_source.is_none(),
            isolated,
            route_roots,
        },
        payload,
    )
}

pub(super) fn check_shared_place_access(
    check: &mut AccessCheckContext<'_, '_>,
    place: &HirPlace,
    roots: &mut RootSet,
    heap: bool,
    usage: PlaceUse,
) -> Result<(), BorrowCheckError> {
    let mut resolution = resolve_place(
        OperationView::from_layout(check.layout),
        check.state,
        check.context.expressions,
        place,
    );
    if let Some(resolution) = &resolution {
        report_place_cells(check.state, &resolution.address, roots);
    }
    if let Some(resolution) = resolution.as_mut().filter(|_| heap) {
        check
            .state
            .load_place_content(resolution, &check.layout.local_mutable, false);
    }
    let access = resolution.as_ref().map_or_else(
        || AccessFootprint::cells(AddressSet::from_cells([], Coverage::Partial), usage),
        |place| footprint(place, usage),
    );
    check_access(check, roots, access, resolution.as_ref(), BORROW_ACCESS)
}

pub(super) fn is_heap_value(
    context: &BorrowTransferContext<'_>,
    expression_id: HirValueId,
) -> Result<bool, BorrowCheckError> {
    let expression = context.expressions.expression(expression_id);
    Ok(classify_hir_type(expression.ty, context.type_environment)?.has_in_place_mutation_surface())
}

/// Visit authored children in storage order, stopping on the first result.
fn visit_construction_children<T>(
    context: &BorrowTransferContext<'_>,
    kind: &HirExpressionKind,
    mut visit: impl FnMut(FieldKey, HirValueId) -> Option<T>,
) -> Option<T> {
    let expressions = context.expressions;
    match kind {
        HirExpressionKind::StructConstruct { fields, .. } => expressions
            .struct_fields(*fields)
            .iter()
            .find_map(|(field, value)| visit(FieldKey::Field(field.0), *value)),
        HirExpressionKind::Collection(values) => expressions
            .values(*values)
            .iter()
            .find_map(|&value| visit(FieldKey::Elem, value)),
        HirExpressionKind::VariantConstruct {
            carrier,
            variant_index,
            fields,
        } => {
            let common = match carrier {
                HirVariantCarrier::Choice { choice_id } => {
                    &context.choices[choice_id.0 as usize].common_fields[..]
                }
                HirVariantCarrier::Option => &[],
            };
            expressions
                .variant_fields(*fields)
                .iter()
                .enumerate()
                .find_map(|(index, field)| {
                    let key = if let Some(common_field) = common.get(index) {
                        FieldKey::Field(common_field.id.0)
                    } else {
                        payload_key(*variant_index, index - common.len())
                    };
                    visit(key, field.value)
                })
        }
        HirExpressionKind::MapLiteral(entries) => {
            expressions.map_entries(*entries).iter().find_map(|entry| {
                visit(FieldKey::MapKey, entry.key).or_else(|| visit(FieldKey::Elem, entry.value))
            })
        }
        _ => None,
    }
}

fn payload_key(variant: usize, field: usize) -> FieldKey {
    FieldKey::Payload {
        variant: variant as u32,
        field: field as u32,
    }
}

fn is_collection_like(kind: &HirExpressionKind) -> bool {
    matches!(
        kind,
        HirExpressionKind::Collection(_) | HirExpressionKind::MapLiteral(_)
    )
}

pub(super) fn is_option_none(kind: &HirExpressionKind) -> bool {
    matches!(kind, HirExpressionKind::VariantConstruct {
        carrier: HirVariantCarrier::Option, variant_index, ..
    } if *variant_index != OPTION_SOME_VARIANT_INDEX)
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn option_edge_is_possible(
    view: OperationView<'_>,
    state: &BorrowState,
    expressions: &HirExpressionStore,
    term: &HirTerminator,
    edge_index: usize,
) -> bool {
    let HirTerminator::Match { scrutinee, arms } = term else {
        return true;
    };
    if !matches!(
        arms[edge_index].pattern,
        HirPattern::OptionPresent
            | HirPattern::OptionValue { .. }
            | HirPattern::OptionRelational { .. }
    ) {
        return true;
    }
    let expression = expressions.expression(*scrutinee);
    if is_option_none(&expression.kind) {
        return false;
    }
    let HirExpressionKind::Load(place) = &expression.kind else {
        return true;
    };
    let Some(content) = resolve_place_allocs(view, state, expressions, place) else {
        return true;
    };
    let key = payload_key(OPTION_SOME_VARIANT_INDEX, OPTION_SOME_FIELD_INDEX);
    // An omitted projection is lazy, not absent. Cut the edge only when
    // every possible occurrence explicitly lacks the payload.
    content.holder_coverage() != Coverage::Complete
        || content.ids.is_empty()
        || content.ids.iter().any(|&holder| {
            let observed = state.value_cell(CellId::Projected(holder, key));
            observed.is_empty()
                || observed
                    .iter()
                    .any(|value| value.kind != PayloadKind::Absent)
        })
}

/// Whether `expression_id` may contribute stored relationships to its containing graph.
fn needs_allocation_facts(
    context: &BorrowTransferContext<'_>,
    state: &BorrowState,
    expression_id: HirValueId,
) -> Result<bool, BorrowCheckError> {
    let expression = context.expressions.expression(expression_id);
    match &expression.kind {
        HirExpressionKind::Load(_) => Ok(expression.value_kind != ValueKind::Const
            && (state.has_value_alternatives() || is_heap_value(context, expression_id)?)),
        HirExpressionKind::OptionPayloadGet { source, .. } => Ok((state.has_value_alternatives()
            || is_heap_value(context, expression_id)?)
            && needs_allocation_facts(context, state, *source)?),
        HirExpressionKind::Cast {
            source,
            policy: BuiltinCastPolicyId::FoldedCollectionCapacityErasure,
        } => needs_allocation_facts(context, state, *source),
        // Its environment loans exist nowhere else.
        HirExpressionKind::Closure { .. } => Ok(true),
        kind if is_option_none(kind) => Ok(true),
        kind if kind.is_aggregate_construction() => {
            visit_construction_children(context, kind, |_, child| {
                match needs_allocation_facts(context, state, child) {
                    Ok(false) => None,
                    result => Some(result),
                }
            })
            .unwrap_or(Ok(false))
        }
        HirExpressionKind::Copy(_) => Ok(state.has_alloc_edges()),
        _ => Ok(false),
    }
}

/// Shared inputs for building allocation ids of values.
pub(super) struct LayerValueContext<'a, 'module> {
    pub context: &'a BorrowTransferContext<'module>,
    pub view: OperationView<'a>,
    pub block_id: BlockId,
    pub materialise_contents: bool,
    /// Permission extraction must materialise definite kills of a lazy entry payload.
    pub materialise_replacement: bool,
}

/// Allocations `expression_id` contributes when stored into a holder field.
///
/// WHAT: a heap place load contributes what its place reaches, keeping the source binding's
///       permission. A construction becomes a site allocation holding its own children. A fresh
///       value contributes a site only when `explicit_fresh` asks for one.
pub(super) fn stored_values(
    values: &LayerValueContext<'_, '_>,
    state: &mut BorrowState,
    expression_id: HirValueId,
    explicit_fresh: bool,
) -> Result<CapturedValue, BorrowCheckError> {
    let context = values.context;
    if let HirExpressionKind::Closure { body, captures, .. } =
        context.expressions.expression(expression_id).kind
    {
        return closure_value(values, state, body, captures);
    }
    let heap = is_heap_value(context, expression_id)?;
    if !heap && !state.has_value_alternatives() {
        return Ok(CapturedValue::default());
    }
    let expression = context.expressions.expression(expression_id);
    match &expression.kind {
        HirExpressionKind::Load(place) if expression.value_kind != ValueKind::Const => {
            Ok(stored_place(values, state, place, !heap))
        }
        HirExpressionKind::Cast {
            source,
            policy: BuiltinCastPolicyId::FoldedCollectionCapacityErasure,
        } => stored_values(values, state, *source, explicit_fresh),
        HirExpressionKind::OptionPayloadGet { source } => {
            let sources = stored_values(values, state, *source, false)?;
            let key = payload_key(OPTION_SOME_VARIANT_INDEX, OPTION_SOME_FIELD_INDEX);
            let mut resolved = ResolvedPlace::from_capture(&sources);
            if !heap {
                return Ok(state.capture_scalar_projection(&resolved, key));
            }
            if resolved.ids.is_empty() {
                return Ok(CapturedValue::default());
            }
            state.step_resolved(&mut resolved, key, values.view.local_mutable);
            Ok(stored_allocations(
                values.view.local_mutable,
                state,
                resolved,
                true,
            ))
        }
        HirExpressionKind::Copy(place)
            if heap && (state.has_alloc_edges() || values.materialise_contents) =>
        {
            let Some(source) = resolve_place_allocs(values.view, state, context.expressions, place)
            else {
                return Ok(CapturedValue::default());
            };
            Ok(capture_copy(
                values,
                state,
                expression_id,
                Some(&source),
                explicit_fresh,
            ))
        }
        kind if kind.is_aggregate_construction() => {
            if !explicit_fresh && !needs_allocation_facts(context, state, expression_id)? {
                return Ok(CapturedValue::default());
            }
            let site = state.site_id(
                expression_id.0,
                values.block_id,
                values.view.block_successors,
            );
            let _ = capture_construction(values, state, expression_id, !explicit_fresh)?
                .apply(state, site);
            Ok(CapturedValue::fresh(site))
        }
        _ if heap && explicit_fresh => Ok(CapturedValue::fresh(state.site_id(
            expression_id.0,
            values.block_id,
            values.view.block_successors,
        ))),
        _ => Ok(CapturedValue::default()),
    }
}

/// The function value of a closure, carrying a loan on everything it captured.
///
/// WHY: a function type has no fields, so an opaque invocation can't walk into the environment.
///      Loans on the value itself reach every result through the ordinary dependency replay.
fn closure_value(
    values: &LayerValueContext<'_, '_>,
    state: &mut BorrowState,
    body: FunctionId,
    captures: HirValueRange,
) -> Result<CapturedValue, BorrowCheckError> {
    let summary = values.context.public_call_summaries.get(&body);
    let facts = summary.and_then(|summary| summary.return_alias.facts());
    let mut deps = DependencySet::new();
    for (index, &capture) in values
        .context
        .expressions
        .values(captures)
        .iter()
        .enumerate()
    {
        let captured = stored_values(values, state, capture, true)?;
        if !captured.values.is_empty() {
            let expressions = values.context.expressions;
            let coverage = match &expressions.expression(capture).kind {
                HirExpressionKind::Load(place) => {
                    resolve_place_allocs(values.view, state, expressions, place)
                }
                _ => None,
            }
            .map_or(Coverage::Partial, |place| place.coverage);
            let returned = facts.is_none_or(|facts| facts.may_return_from(index));
            if returned {
                state.note_lent_captures();
            }
            deps.push(ReceiverDependency::Graph {
                entries: captured.values.iter().map(|value| value.id).collect(),
                coverage,
                returned,
            });
        }
        // Loans stored anywhere inside the capture outlive it through an opaque result.
        state.extend_possible_dependencies(&captured, &mut deps);
    }
    deps.sort_unstable();
    deps.dedup();
    let mut closure = CapturedValue::default();
    closure.alternatives.push(ValueAlt {
        kind: PayloadKind::Scalar,
        deps,
    });
    Ok(closure)
}

pub(super) fn capture_copy(
    values: &LayerValueContext<'_, '_>,
    state: &mut BorrowState,
    expression: HirValueId,
    source: Option<&ResolvedPlace>,
    explicit_fresh: bool,
) -> CapturedValue {
    let site = state.site_id(expression.0, values.block_id, values.view.block_successors);
    let copied = source.map_or_else(Vec::new, |source| state.copy_alloc_graph(source, site));
    if copied.is_empty() && explicit_fresh {
        return CapturedValue::fresh(site);
    }
    CapturedValue::new(
        copied
            .into_iter()
            .map(|id| StoredValue { id, writable: true })
            .collect(),
        Vec::new(),
    )
}

pub(super) fn stored_place(
    values: &LayerValueContext<'_, '_>,
    state: &BorrowState,
    place: &HirPlace,
    scalar: bool,
) -> CapturedValue {
    let resolved = if place.projections.is_empty()
        && values.context.diagnostics.local_origin_kind(place.root)
            == Some(HirLocalOriginKind::CompilerAggregateOperandPin)
    {
        values
            .view
            .index_of(place.root)
            .map(|local| state.resolve_stored_operand(local, values.view.local_mutable))
    } else {
        resolve_place(values.view, state, values.context.expressions, place)
    };
    let Some(mut resolved) = resolved else {
        return CapturedValue::default();
    };
    state.load_place_content(&mut resolved, values.view.local_mutable, scalar);
    let wrapper_writable = resolved.wrapper_readonly_source().is_none();
    let captured = stored_allocations(
        values.view.local_mutable,
        state,
        resolved.content.expect("stored place requests content"),
        wrapper_writable,
    );
    if scalar {
        captured.into_scalar()
    } else {
        captured
    }
}

/// Edges to install after the destination binding has received its new allocation. Nested
/// constructions stay lazy under the new holder; leaves name what the RHS read before the write.
#[derive(Default)]
struct Construction(Vec<ConstructionEdge>);

enum ConstructionEdge {
    Nested(FieldKey, Construction),
    Stored(FieldKey, CapturedValue),
    Absent(FieldKey),
}

impl Construction {
    fn names_allocation(&self, names: &impl Fn(AllocId) -> bool) -> bool {
        self.0.iter().any(|edge| match edge {
            ConstructionEdge::Nested(_, nested) => nested.names_allocation(names),
            ConstructionEdge::Stored(_, value) => value.names_allocation(names),
            ConstructionEdge::Absent(_) => false,
        })
    }

    fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement) {
        for edge in &mut self.0 {
            match edge {
                ConstructionEdge::Nested(_, nested) => nested.remap(state, retirement),
                ConstructionEdge::Stored(_, value) => value.remap(state, retirement),
                ConstructionEdge::Absent(_) => {}
            }
        }
    }

    fn apply(&self, state: &mut BorrowState, holder: AllocId) -> StoreReceipt {
        let mut receipt = StoreReceipt::default();
        for edge in &self.0 {
            match edge {
                ConstructionEdge::Nested(key, nested) => {
                    let child = state.alloc_child(holder, *key);
                    receipt.append(nested.apply(state, child));
                }
                ConstructionEdge::Stored(key, captured) => {
                    receipt.append(state.record_constructed_value(holder, *key, captured, true));
                }
                ConstructionEdge::Absent(key @ (FieldKey::Elem | FieldKey::MapKey)) => {
                    receipt.append(state.publish_family_members(
                        &[holder],
                        Coverage::Complete,
                        *key,
                        Replacement::Must,
                        &[],
                    ));
                }
                ConstructionEdge::Absent(key) => {
                    receipt.append(state.record_constructed_absence(holder, *key));
                }
            }
        }
        receipt
    }
}

fn capture_construction(
    values: &LayerValueContext<'_, '_>,
    state: &mut BorrowState,
    expression_id: HirValueId,
    needs_facts_proved: bool,
) -> Result<Construction, BorrowCheckError> {
    let context = values.context;
    let mut captured = Construction::default();
    let kind = &context.expressions.expression(expression_id).kind;
    if is_option_none(kind) {
        return Ok(Construction(vec![ConstructionEdge::Absent(payload_key(
            OPTION_SOME_VARIANT_INDEX,
            0,
        ))]));
    }
    if !values.materialise_contents
        && !needs_facts_proved
        && !needs_allocation_facts(context, state, expression_id)?
    {
        return Ok(captured);
    }
    // Once a collection lists references, list fresh elements too so removal can count them.
    let list_elements = is_collection_like(kind);
    let track_scalars = list_elements && state.has_value_alternatives();
    if values.materialise_contents {
        match kind {
            HirExpressionKind::Collection(values)
                if context.expressions.values(*values).is_empty() =>
            {
                captured.0.push(ConstructionEdge::Absent(FieldKey::Elem));
            }
            HirExpressionKind::MapLiteral(entries)
                if context.expressions.map_entries(*entries).is_empty() =>
            {
                captured.0.push(ConstructionEdge::Absent(FieldKey::Elem));
                captured.0.push(ConstructionEdge::Absent(FieldKey::MapKey));
            }
            _ => {}
        }
    }
    let mut capture_child = |key, child| -> Result<(), BorrowCheckError> {
        if values.materialise_contents {
            let mut value = stored_values(values, state, child, true)?;
            if value.alternatives.is_empty() && !is_heap_value(context, child)? {
                value
                    .alternatives
                    .push(ValueAlt::plain(PayloadKind::Scalar));
            }
            if !value.is_empty() {
                captured.0.push(ConstructionEdge::Stored(key, value));
            }
            return Ok(());
        }
        let child_kind = &context.expressions.expression(child).kind;
        if child_kind.is_aggregate_construction() && !list_elements {
            let nested = capture_construction(values, state, child, false)?;
            if !nested.0.is_empty() {
                captured.0.push(ConstructionEdge::Nested(key, nested));
            }
        } else {
            let captured_value = stored_values(values, state, child, list_elements)?;
            if !captured_value.is_empty() || track_scalars && !is_heap_value(context, child)? {
                captured
                    .0
                    .push(ConstructionEdge::Stored(key, captured_value));
            }
        }
        Ok(())
    };
    if let Some(error) =
        visit_construction_children(context, kind, |key, child| capture_child(key, child).err())
    {
        return Err(error);
    }
    if track_scalars && !values.materialise_contents {
        let is_dependent = |key| {
            captured.0.iter().any(|edge| {
                matches!(edge, ConstructionEdge::Stored(field, value)
                if *field == key && !value.alternatives.is_empty())
            })
        };
        let track_keys = is_dependent(FieldKey::MapKey);
        let track_elements = is_dependent(FieldKey::Elem);
        captured.0.retain_mut(|edge| match edge {
            ConstructionEdge::Stored(key, value) if value.is_empty() => {
                let track = match key {
                    FieldKey::Elem => track_elements,
                    FieldKey::MapKey => track_keys,
                    _ => false,
                };
                if track {
                    value
                        .alternatives
                        .push(ValueAlt::plain(PayloadKind::Scalar));
                }
                track
            }
            _ => true,
        });
    }
    Ok(captured)
}

/// Sparse value facts captured before a whole-slot replacement. Locations are planned separately.
#[derive(Default)]
pub(super) struct SlotCapture {
    value: CapturedValue,
    explicit_payload: bool,
    construction: Construction,
    detachments: CapturedDetachments,
}

impl SlotCapture {
    pub(super) fn has_facts(&self) -> bool {
        self.explicit_payload
            || !self.value.is_empty()
            || !self.value.views.is_empty()
            || !self.construction.0.is_empty()
            || !self.detachments.0.is_empty()
    }

    pub(super) fn names_allocation(&self, names: &impl Fn(AllocId) -> bool) -> bool {
        self.value.names_allocation(names)
            || self.construction.names_allocation(names)
            || self.detachments.names_allocation(names)
    }

    pub(super) fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement) {
        self.value.remap(state, retirement);
        self.construction.remap(state, retirement);
        self.detachments.remap(state, retirement);
    }
}

pub(super) fn publish_slot_capture(
    state: &mut BorrowState,
    local: usize,
    observer: Option<usize>,
    capture: SlotCapture,
    roots: RootSet,
) -> StoreReceipt {
    let addresses = AddressSet::from_cells(
        [CellId::Slot(WrapperId::current(local))],
        Coverage::Complete,
    )
    .with_singleton_proof();
    let mut store = TypedStore::replace_cells(addresses, capture.value).with_slot_roots(roots);
    if capture.explicit_payload {
        store = store.with_explicit_slot_payload();
    }
    if let Some(observer) = observer {
        store = store.with_actor_observation(observer);
    }
    let mut receipt = state.publish_store(&store);
    if !capture.construction.0.is_empty() {
        let (holders, _) = state.local_alloc_ids(local);
        for holder in holders {
            receipt.append(capture.construction.apply(state, holder));
        }
    }
    capture.detachments.apply(state, local);
    receipt
}

/// Detachments associated with the loaded local.
#[derive(Default)]
pub(super) struct CapturedDetachments(Vec<AllocId>);

impl CapturedDetachments {
    pub(super) fn names_allocation(&self, names: &impl Fn(AllocId) -> bool) -> bool {
        self.0.iter().copied().any(names)
    }

    pub(super) fn from_load(
        values: &LayerValueContext<'_, '_>,
        state: &BorrowState,
        value: HirValueId,
    ) -> Self {
        let expression = values.context.expressions.expression(value);
        let HirExpressionKind::Load(place) = &expression.kind else {
            return Self::default();
        };
        if state.layer_is_empty() || expression.value_kind == ValueKind::Const {
            return Self::default();
        }
        let Some(source) = values.view.index_of(place.root) else {
            return Self::default();
        };
        Self(state.detached_holders(source).collect())
    }

    pub(super) fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement) {
        for holder in &mut self.0 {
            retirement.remap_id(state, holder);
        }
    }

    pub(super) fn apply(self, state: &mut BorrowState, local: usize) {
        if !self.0.is_empty() {
            state.bind_detached_holders(local, self.0);
        }
    }
}

pub(super) fn capture_slot_value(
    values: &LayerValueContext<'_, '_>,
    state: &mut BorrowState,
    value: HirValueId,
    replacing: bool,
) -> Result<SlotCapture, BorrowCheckError> {
    let expression = values.context.expressions.expression(value);
    let mut capture = SlotCapture::default();
    match &expression.kind {
        kind if kind.is_aggregate_construction()
            && replacing
            && values.materialise_contents
            && is_heap_value(values.context, value)? =>
        {
            // A reused slot root cannot distinguish the old graph from its
            // replacement when the callee exports a write through that slot.
            capture.value = stored_values(values, state, value, true)?;
            capture.explicit_payload = true;
        }
        kind if kind.is_aggregate_construction() => {
            capture.construction = capture_construction(values, state, value, false)?;
        }
        HirExpressionKind::Load(place) if expression.value_kind != ValueKind::Const => {
            let heap = is_heap_value(values.context, value)?;
            if heap || state.has_value_alternatives() {
                capture.value = stored_place(values, state, place, !heap);
                capture.explicit_payload = heap;
            }
            capture.detachments = CapturedDetachments::from_load(values, state, value);
        }
        HirExpressionKind::Cast {
            source,
            policy: BuiltinCastPolicyId::FoldedCollectionCapacityErasure,
        } => return capture_slot_value(values, state, *source, replacing),
        HirExpressionKind::Closure { .. } => {
            capture.value = stored_values(values, state, value, false)?;
        }
        HirExpressionKind::OptionPayloadGet { .. }
            if !state.layer_is_empty()
                || values.materialise_contents && is_heap_value(values.context, value)? =>
        {
            capture.value = stored_values(values, state, value, false)?;
        }
        HirExpressionKind::Copy(_) if !state.layer_is_empty() || values.materialise_contents => {
            capture.value = stored_values(values, state, value, values.materialise_contents)?;
        }
        _ => {}
    }
    Ok(capture)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Restriction {
    pub(super) kind: ReadOnlyAccess,
    pub(super) source: Option<usize>,
}

pub(super) fn cell_restriction(resolved: &PlaceResolution) -> Option<Restriction> {
    let (kind, source) = match resolved.cell_restriction()? {
        CellRestriction::Inherited(source) => (ReadOnlyAccess::Inherited, source),
        CellRestriction::Retained(source) => (ReadOnlyAccess::RetainedReference, source),
    };
    Some(Restriction {
        kind,
        source: Some(source),
    })
}

pub(super) fn referent_restriction(
    state: &BorrowState,
    mutable: &[bool],
    graph: &ResolvedPlace,
) -> Option<Restriction> {
    if graph.readonly_retained {
        return Some(Restriction {
            kind: ReadOnlyAccess::RetainedReference,
            source: graph.readonly_source,
        });
    }
    let source = graph
        .readonly_source
        .or_else(|| state.first_immutable_alloc_origin(&graph.ids, mutable));
    (graph.readonly || source.is_some()).then_some(Restriction {
        kind: ReadOnlyAccess::Inherited,
        source,
    })
}

pub(super) fn check_cell_permission(
    check: &AccessCheckContext<'_, '_>,
    resolved: &PlaceResolution,
) -> Result<(), BorrowCheckError> {
    if let Some(restriction) = cell_restriction(resolved) {
        return Err(read_only_access_error(
            check,
            resolved.route.local,
            restriction.kind,
            restriction.source,
        ));
    }
    Ok(())
}

/// A replacement writes the cell, not the allocation it used to hold.
pub(super) fn check_place_replacement(
    check: &mut AccessCheckContext<'_, '_>,
    resolved: &PlaceResolution,
    roots: &RootSet,
) -> Result<(), BorrowCheckError> {
    check_cell_permission(check, resolved)?;
    check_access(
        check,
        roots,
        footprint(resolved, PlaceUse::Replace),
        Some(resolved),
        STORE_ACCESS,
    )
}

/// Store `value` into every holder's `key` through a collection operation.
///
/// WHY: a fresh value needs no edge while the holder's group is still lazy, but once a group
///      lists its elements every inserted value must appear so a removal can count them.
pub(super) fn needs_layer_store_capture(
    context: &BorrowTransferContext<'_>,
    state: &BorrowState,
    holders: &[AllocId],
    key: FieldKey,
    value: HirValueId,
) -> Result<bool, BorrowCheckError> {
    Ok(holders
        .iter()
        .any(|holder| state.alloc_group_is_explicit(*holder, key))
        || needs_allocation_facts(context, state, value)?)
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn capture_boundary_value(
    context: &BorrowTransferContext<'_>,
    view: crate::compiler_frontend::analysis::borrow_checker::transfer::OperationView<'_>,
    block: crate::compiler_frontend::hir::ids::BlockId,
    state: &mut BorrowState,
    value: crate::compiler_frontend::hir::ids::HirValueId,
) -> Result<CapturedValue, BorrowCheckError> {
    stored_values(
        &LayerValueContext {
            context,
            view,
            block_id: block,
            materialise_contents: true,
            materialise_replacement: false,
        },
        state,
        value,
        true,
    )
}
