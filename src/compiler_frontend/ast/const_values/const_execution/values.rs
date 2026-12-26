//! Typed value settlement, copying and publication for required const evaluation.
//!
//! The existing folder owns scalar and constructor semantics. Live aggregate members remain
//! in `storage`; copying and publication traverse them instead of reading stale shape payloads.
//! This module also owns the immutable projection and replacement helpers used at AST boundaries.

use super::{
    ConstStringValue, ProjectedConstant, ResolvedPlaceProjection,
    budget::{
        ExecutionBudget, MAX_PROJECTION_DEPTH, ScratchVec, charge_new_value_text,
        occurrence_payload_allocation, register_precharged_value, value_payload_allocation,
    },
    state::{ConstInterpreter, FrameBindings},
    storage::{
        AccessSite, AllocationId, LivePlace, LiveStorage, LiveValue, Permission, StorageError,
    },
};
use crate::compiler_frontend::ast::ast_nodes::AstNode;
use crate::compiler_frontend::ast::const_eval::{
    ConstBudgetCategory, ConstBudgetExhaustion, ConstBudgetUnit, ConstantFoldError,
    ConstantFoldRefusalReason, ConstantValueFold, FoldRequirement, FoldServices,
    fold_completed_content, fold_value_with_constants,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstValue, ConstValueCandidate, ConstValueField, ConstValueId, ConstValueMetadata,
    ConstValuePayload, ConstValueStore, StagedDestination, StagedRoots, StagedValueBudget,
};
use crate::compiler_frontend::ast::expressions::expression_kind::Operator;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, CoercionOperation, ExprId, ExpressionOperationView, ExpressionRow,
    ExpressionView, OccurrenceFacts, SuccessShape,
};
use crate::compiler_frontend::ast::statements::collections::check_map_key_payloads;
use crate::compiler_frontend::ast::statements::value_production::expression_build::{
    commit_constant_result_block, validate_result_slots,
};
use crate::compiler_frontend::ast::statements::value_production::types::ValueBlock;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompileTimeEvaluationErrorReason;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, types_borrows_targets,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{DiagnosticPlace, InvalidMutableAccessReason};
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashMap;

/// Allocation identities within one graph; a folded local can also retain an earlier local's graph.
#[derive(Default)]
struct Materialisation<'a> {
    allocations: FxHashMap<ConstValueId, Materialised>,
    scratch_bytes: usize,
    retained_locals: Option<(&'a FrameBindings, usize)>,
}

#[derive(Clone, Copy)]
pub(super) struct Materialised {
    value: LiveValue,
    /// Number of compound nodes along the longest path, including this node.
    compound_height: usize,
}

pub(super) fn constant_index(constants: &ConstValueStore, value: ConstValueId) -> Option<usize> {
    match constants.payload(value)? {
        ConstValuePayload::FixedScalar(scalar) => scalar
            .as_u64()
            .or_else(|| scalar.as_i64().and_then(|value| u64::try_from(value).ok()))
            .and_then(|value| usize::try_from(value).ok()),
        ConstValuePayload::Number(_) => None,
        ConstValuePayload::Coerced(inner) => constant_index(constants, *inner),
        _ => None,
    }
}

/// Reports a signed index constant that cannot address a collection.
pub(super) fn fixed_scalar_is_negative(constants: &ConstValueStore, value: ConstValueId) -> bool {
    match constants.payload(value) {
        Some(ConstValuePayload::FixedScalar(scalar)) => {
            scalar.as_i64().is_some_and(|integer| integer.is_negative())
        }
        Some(ConstValuePayload::Coerced(inner)) => fixed_scalar_is_negative(constants, *inner),
        _ => false,
    }
}

/// Reads a value through resolved field/index projections.
pub(super) fn project_constant_value(
    constants: &ConstValueStore,
    value: ConstValueId,
    projections: &[ResolvedPlaceProjection],
    path_fork: &PathInternerFork,
) -> Option<ConstValueId> {
    let mut current = value;
    for projection in projections {
        current = match projection {
            ResolvedPlaceProjection::Field(field) => {
                constants.field_value(current, *field, path_fork)?
            }
            ResolvedPlaceProjection::Index(index) => match constants.payload(current)? {
                ConstValuePayload::Collection(items) => *items.get(*index)?,
                ConstValuePayload::Coerced(inner) => project_constant_value(
                    constants,
                    *inner,
                    std::slice::from_ref(projection),
                    path_fork,
                )?,
                _ => return None,
            },
        };
    }
    Some(current)
}

fn value_invariant() -> ConstantFoldError {
    InfrastructureFailure::internal(
        CompilerStage::ConstantEvaluation,
        "const execution encountered an invalid live value",
    )
    .into()
}

fn check_depth(depth: usize, span: Option<SourceSpan>) -> Result<(), ConstantFoldError> {
    if depth > MAX_PROJECTION_DEPTH {
        return Err(hard_limit_error(
            span,
            ConstBudgetCategory::Work,
            ConstBudgetUnit::ProjectionLevels,
            MAX_PROJECTION_DEPTH,
        ));
    }
    Ok(())
}

fn child_count(payload: &ConstValuePayload) -> usize {
    match payload {
        ConstValuePayload::Collection(items) => items.len(),
        ConstValuePayload::Map(entries) => entries.len() * 2,
        ConstValuePayload::Record(fields) | ConstValuePayload::Choice { fields, .. } => {
            fields.len()
        }
        ConstValuePayload::Coerced(_) | ConstValuePayload::OptionSome(_) => 1,
        _ => 0,
    }
}

fn child_at(payload: &ConstValuePayload, index: usize) -> Option<ConstValueId> {
    match payload {
        ConstValuePayload::Collection(items) => items.get(index).copied(),
        // Entries flatten to key, value, key, value, matching store ingestion.
        ConstValuePayload::Map(entries) => entries.get(index / 2).map(|entry| {
            if index.is_multiple_of(2) {
                entry.key
            } else {
                entry.value
            }
        }),
        ConstValuePayload::Record(fields) | ConstValuePayload::Choice { fields, .. } => {
            fields.get(index).map(|field| field.value)
        }
        ConstValuePayload::Coerced(inner) | ConstValuePayload::OptionSome(inner) if index == 0 => {
            Some(*inner)
        }
        _ => None,
    }
}

fn replace_children(
    payload: &mut ConstValuePayload,
    children: &[ConstValueId],
) -> Result<(), ConstantFoldError> {
    match payload {
        ConstValuePayload::Collection(items) => {
            if items.len() != children.len() {
                return Err(value_invariant());
            }
            items.copy_from_slice(children);
        }
        ConstValuePayload::Map(entries) => {
            let (pairs, []) = children.as_chunks::<2>() else {
                return Err(value_invariant());
            };
            if entries.len() != pairs.len() {
                return Err(value_invariant());
            }
            for (entry, &[key, value]) in entries.iter_mut().zip(pairs) {
                entry.key = key;
                entry.value = value;
            }
        }
        ConstValuePayload::Record(fields) | ConstValuePayload::Choice { fields, .. } => {
            if fields.len() != children.len() {
                return Err(value_invariant());
            }
            for (field, &child) in fields.iter_mut().zip(children) {
                field.value = child;
            }
        }
        ConstValuePayload::Coerced(inner) | ConstValuePayload::OptionSome(inner) => {
            if children.len() != 1 {
                return Err(value_invariant());
            }
            *inner = children[0];
        }
        _ if !children.is_empty() => return Err(value_invariant()),
        _ => {}
    }
    Ok(())
}

struct PublicationBudget<'a> {
    execution: &'a mut ExecutionBudget,
    scratch: &'a mut usize,
}

impl StagedValueBudget<ConstantFoldError> for PublicationBudget<'_> {
    fn step(&mut self) -> Result<(), ConstantFoldError> {
        self.execution.step()
    }

    fn charge_scratch(&mut self, bytes: usize) -> Result<(), ConstantFoldError> {
        self.execution.charge_scratch(self.scratch, bytes)
    }

    fn release_scratch(&mut self, bytes: usize) {
        *self.scratch -= bytes;
        self.execution.release_memory_bytes(bytes);
    }

    fn prepare_destinations(
        &mut self,
        destinations: &mut [StagedDestination<'_>],
    ) -> Result<(), ConstantFoldError> {
        self.execution.prepare_destinations(destinations)
    }
}

impl ConstInterpreter<'_> {
    pub(super) fn detach_imported_result_sites(
        &mut self,
        first: usize,
        donor: &FrozenIdentityHandle,
    ) -> Result<(), ConstantFoldError> {
        self.budget.with_scratch(|execution, scratch| {
            let mut publication = PublicationBudget { execution, scratch };
            self.constants
                .detach_imported_spans(first, donor, &mut publication)
        })
    }
}

impl StagedRoots for ScratchVec<ConstValueId> {
    fn roots(&self) -> &[ConstValueId] {
        self
    }

    fn roots_mut(&mut self) -> &mut [ConstValueId] {
        self
    }
}

impl StagedRoots for &mut [ConstValueId] {
    fn roots(&self) -> &[ConstValueId] {
        self
    }

    fn roots_mut(&mut self) -> &mut [ConstValueId] {
        self
    }
}

/// Install occurrence-only copies as one transaction, reusing the decoder's root backing.
pub(super) fn stage_result_provenance(
    constants: &mut ConstValueStore,
    string_table: &StringTable,
    budget: &mut ExecutionBudget,
    roots: &mut [ConstValueId],
    provenance: &SyntheticInterfaceProvenance,
) -> Result<(), ConstantFoldError> {
    let start = constants.value_count();
    let before_bytes = budget.retained_memory_bytes();
    let before_slots = budget.retained_values;
    let result = budget.with_scratch(|execution, scratch| {
        let mut publication = PublicationBudget { execution, scratch };
        constants.stage_values_with_budget(&mut publication, |candidate, publication| {
            let mut changed = false;
            for root in roots.iter_mut() {
                let stored = candidate.value(*root).ok_or_else(value_invariant)?;
                let previous = &stored.metadata.synthetic_interface_provenance;
                if provenance.is_subset_of(previous) {
                    continue;
                }
                let union_bytes = previous.union_allocation_bytes(provenance);
                let (payload_bytes, payload_slots) = stored
                    .payload_for_occurrence_copy()
                    .map_or((0, 0), occurrence_payload_allocation);
                candidate.reserve_staged_row(publication)?;
                let budget = &mut *publication.execution;
                budget
                    .retain_memory_bytes(payload_bytes.saturating_add(union_bytes), budget.span)?;
                budget.retain_values(payload_slots.saturating_add(1), budget.span)?;
                *root = candidate.with_completed_root_provenance(*root, provenance)?;
                changed = true;
            }
            Ok(changed.then_some(roots))
        })
    });
    if let Err(error) = result {
        // Scratch is already released; the root buffer is still owned by the caller.
        budget.release_memory_bytes(budget.retained_memory_bytes() - before_bytes);
        budget.release_values(budget.retained_values - before_slots);
        return Err(error);
    }
    // The decoder already charged the preceding suffix before thawing.
    for index in start..constants.value_count() {
        register_precharged_value(constants, string_table, index, budget)?;
    }
    Ok(())
}

/// Copy and freeze check every live node, including scalar leaves. A memo hit
/// must check the longest remaining path from this occurrence of the root.
#[derive(Clone, Copy)]
struct Subtree<T> {
    root: T,
    /// Edges to the deepest descendant, or zero for a node without children.
    height: usize,
}

/// Allocation identities are local to one ordered publication transaction.
#[derive(Default)]
struct FreezeMemo {
    allocations: FxHashMap<AllocationId, (ConstValueId, Subtree<ConstValueId>)>,
    occurrences: FxHashMap<(AllocationId, ConstValueId), ConstValueId>,
    scratch_bytes: usize,
}

fn freeze_staged(
    candidate: &mut ConstValueCandidate<'_>,
    storage: &LiveStorage,
    publication: &mut PublicationBudget<'_>,
    value: LiveValue,
    depth: usize,
    memo: &mut FreezeMemo,
) -> Result<Subtree<ConstValueId>, ConstantFoldError> {
    let budget = &mut *publication.execution;
    budget.step()?;
    check_depth(depth, budget.span)?;
    let Some(allocation) = value.allocation else {
        return Ok(Subtree {
            root: value.shape,
            height: 0,
        });
    };
    if let Some(&(shape, definition)) = memo.allocations.get(&allocation) {
        check_depth(depth + definition.height, budget.span)?;
        if shape == value.shape {
            return Ok(definition);
        }
        if let Some(&id) = memo.occurrences.get(&(allocation, value.shape)) {
            return Ok(Subtree {
                root: id,
                ..definition
            });
        }
        let definition_payload = candidate
            .payload(definition.root)
            .ok_or_else(value_invariant)?;
        let occurrence_payload = candidate.payload(value.shape).ok_or_else(value_invariant)?;
        if std::mem::discriminant(definition_payload) != std::mem::discriminant(occurrence_payload)
        {
            return Err(value_invariant());
        }
        budget.retain_values(1, budget.span)?;
        let metadata = candidate
            .metadata(value.shape)
            .ok_or_else(value_invariant)?;
        budget.retain_memory_bytes(
            metadata
                .synthetic_interface_provenance
                .cloned_allocation_bytes(),
            budget.span,
        )?;
        let metadata = metadata.clone();
        budget.reserve_table_scratch(&mut memo.occurrences, &mut memo.scratch_bytes)?;
        candidate.reserve_staged_row(publication)?;
        let id = candidate.insert_shared_occurrence(metadata, definition.root)?;
        candidate.inherit_site(id, value.shape);
        memo.occurrences.insert((allocation, value.shape), id);
        return Ok(Subtree {
            root: id,
            ..definition
        });
    }
    let payload = candidate.payload(value.shape).ok_or_else(value_invariant)?;
    let collection = matches!(payload, ConstValuePayload::Collection(_));
    let count = storage.children(allocation).len();
    if !collection && count != child_count(payload) {
        return Err(value_invariant());
    }
    let child_bytes = count.saturating_mul(std::mem::size_of::<ConstValueId>());
    if collection {
        budget.retain_values(count, budget.span)?;
        budget.retain_memory_bytes(child_bytes, budget.span)?;
    } else {
        publication.charge_scratch(child_bytes)?;
    }
    let mut children = Vec::with_capacity(count);
    let mut height = 0;
    for child in storage.children(allocation) {
        let child = freeze_staged(candidate, storage, publication, child, depth + 1, memo)?;
        height = height.max(child.height + 1);
        children.push(child.root);
    }
    let budget = &mut *publication.execution;
    let payload = candidate
        .payload(storage.current_shape(value))
        .ok_or_else(value_invariant)?;
    let bytes = match payload {
        ConstValuePayload::Record(fields) | ConstValuePayload::Choice { fields, .. } => fields
            .len()
            .saturating_mul(std::mem::size_of::<ConstValueField>()),
        ConstValuePayload::Map(entries) => std::mem::size_of_val(entries.as_slice()),
        _ => 0,
    };
    budget.retain_values(1, budget.span)?;
    if !collection {
        budget.retain_values(count, budget.span)?;
    }
    budget.retain_memory_bytes(bytes, budget.span)?;
    let payload = if collection {
        ConstValuePayload::Collection(children)
    } else {
        let mut payload = payload.clone();
        replace_children(&mut payload, &children)?;
        drop(children);
        publication.release_scratch(child_bytes);
        payload
    };
    let budget = &mut *publication.execution;
    let metadata = candidate
        .metadata(value.shape)
        .ok_or_else(value_invariant)?;
    budget.retain_memory_bytes(
        metadata
            .synthetic_interface_provenance
            .cloned_allocation_bytes(),
        budget.span,
    )?;
    let metadata = metadata.clone();
    budget.reserve_table_scratch(&mut memo.allocations, &mut memo.scratch_bytes)?;
    candidate.reserve_staged_row(publication)?;
    let definition = candidate.insert_value(metadata, payload)?;
    candidate.inherit_site(definition, value.shape);
    let frozen = Subtree {
        root: definition,
        height,
    };
    memo.allocations.insert(allocation, (value.shape, frozen));
    Ok(frozen)
}

fn expanded_child_count(payload: &ConstValuePayload) -> usize {
    if matches!(payload, ConstValuePayload::Range { .. }) {
        2
    } else {
        child_count(payload)
    }
}

fn expanded_child_at(payload: &ConstValuePayload, index: usize) -> Option<ConstValueId> {
    match (payload, index) {
        (ConstValuePayload::Range { start, .. }, 0) => Some(*start),
        (ConstValuePayload::Range { end, .. }, 1) => Some(*end),
        _ => child_at(payload, index),
    }
}

struct OccurrenceCountFrame<'a> {
    definition: ConstValueId,
    payload: &'a ConstValuePayload,
    next_child: usize,
    count: usize,
}

/// Count tree visits for downstream occurrence walkers. Memoize definition work, but include
/// the subtree's full count once for every incoming edge and once for every root occurrence.
fn expanded_occurrences(
    candidate: &ConstValueCandidate<'_>,
    roots: &[ConstValueId],
    budget: &mut ExecutionBudget,
) -> Result<usize, ConstantFoldError> {
    budget.with_scratch(|budget, held| {
        let mut counts = FxHashMap::<ConstValueId, usize>::default();
        let mut pending = Vec::<OccurrenceCountFrame<'_>>::new();
        let mut total = 0usize;
        for &root in roots {
            budget.step()?;
            let mut occurrence = Some(root);
            loop {
                let completed = if let Some(id) = occurrence.take() {
                    let definition = candidate
                        .allocation_definition(id)
                        .ok_or_else(value_invariant)?;
                    if let Some(&count) = counts.get(&definition) {
                        Some(count)
                    } else {
                        budget.step()?;
                        let payload = candidate.payload(definition).ok_or_else(value_invariant)?;
                        budget.reserve_scratch(&mut pending, 1, held)?;
                        pending.push(OccurrenceCountFrame {
                            definition,
                            payload,
                            next_child: 0,
                            count: 1,
                        });
                        None
                    }
                } else {
                    let frame = pending.pop().expect("active definition");
                    budget.reserve_table_scratch(&mut counts, held)?;
                    counts.insert(frame.definition, frame.count);
                    Some(frame.count)
                };
                if let Some(count) = completed {
                    let Some(parent) = pending.last_mut() else {
                        total = total.saturating_add(count);
                        break;
                    };
                    parent.count = parent.count.saturating_add(count);
                }
                let frame = pending.last_mut().expect("active definition");
                if frame.next_child < expanded_child_count(frame.payload) {
                    budget.step()?;
                    occurrence = Some(
                        expanded_child_at(frame.payload, frame.next_child)
                            .ok_or_else(value_invariant)?,
                    );
                    frame.next_child += 1;
                }
            }
        }
        Ok(total)
    })
}

impl ConstInterpreter<'_> {
    pub(super) fn bind_slot(
        &mut self,
        bindings: &mut FrameBindings,
        path: PathId,
        value: LiveValue,
        permission: Permission,
    ) -> Result<(), ConstantFoldError> {
        self.validate_live_value(value, self.budget.span)?;
        self.install_binding(bindings, path, value, permission)
    }

    /// Install a value whose access was checked before the receiver started.
    pub(super) fn install_binding(
        &mut self,
        bindings: &mut FrameBindings,
        path: PathId,
        value: LiveValue,
        permission: Permission,
    ) -> Result<(), ConstantFoldError> {
        let entry = bindings.prepare(path, self.budget)?;
        let site = self.access_site(self.budget.span);
        let binding = self
            .state
            .storage
            .bind_slot(value, permission, site, self.budget)?;
        entry.install(binding);
        Ok(())
    }

    pub(super) fn read_place(
        &mut self,
        place: LivePlace,
        span: Option<SourceSpan>,
    ) -> Result<LiveValue, ConstantFoldError> {
        self.budget.span = span;
        let site = self.access_site(span);
        self.state
            .storage
            .read(place, site, self.budget)
            .map_err(|error| self.storage_error(error, span))
    }

    pub(super) fn validate_live_value(
        &mut self,
        value: LiveValue,
        span: Option<SourceSpan>,
    ) -> Result<(), ConstantFoldError> {
        self.budget.span = span;
        self.state
            .storage
            .validate_value(value, self.budget)
            .map_err(|error| self.storage_error(error, span))
    }

    pub(super) fn acquire_shared_value(
        &mut self,
        value: LiveValue,
        span: Option<SourceSpan>,
    ) -> Result<LiveValue, ConstantFoldError> {
        self.validate_live_value(value, span)?;
        let site = self.access_site(span);
        self.state.storage.share(value, site, self.budget)
    }

    pub(super) fn replace_live_place(
        &mut self,
        place: LivePlace,
        value: LiveValue,
        span: Option<SourceSpan>,
    ) -> Result<bool, ConstantFoldError> {
        self.budget.span = span;
        let site = self.access_site(span);
        self.state
            .storage
            .replace(place, value, site, self.budget)
            .map_err(|error| self.storage_error(error, span))
    }

    pub(super) fn access_site(&self, span: Option<SourceSpan>) -> AccessSite {
        AccessSite {
            span,
            body: self.state.current_body,
        }
    }

    pub(super) fn storage_error(
        &self,
        error: StorageError,
        use_span: Option<SourceSpan>,
    ) -> ConstantFoldError {
        let access = match error {
            StorageError::InvalidAccess(access) => access,
            StorageError::Execution(error) => return error,
        };
        let mut draft = types_borrows_targets::invalid_const_access(access.reason, use_span);
        // Fix each source domain independently. Donor unwind must not change
        // a caller-local acquisition into a span owned by the callee.
        draft.replace_primary_frozen_identity_handle(
            self.body_donor_identity(self.state.current_body),
        );
        for (site, label) in [
            (access.acquired, LabelDraftMessage::ConstReferenceAcquired),
            (
                access.invalidated,
                LabelDraftMessage::ConstInvalidatingWrite,
            ),
        ] {
            if let Some(site) = site {
                let index = draft.label_count();
                draft = draft.with_label(site.span, Some(label));
                if let Some(owner) = self.body_donor_identity(site.body) {
                    draft = draft.with_label_frozen_identity_handle(index, owner);
                }
            }
        }
        ConstantFoldError::Diagnostic(draft)
    }

    pub(super) fn mutable_access_error(
        &self,
        root: PathId,
        span: Option<SourceSpan>,
    ) -> ConstantFoldError {
        ConstantFoldError::Diagnostic(types_borrows_targets::invalid_mutable_access(
            DiagnosticPlace::Path(root),
            InvalidMutableAccessReason::ImmutablePlace,
            None,
            None,
            span,
        ))
    }

    pub(super) fn materialize_value(
        &mut self,
        shape: ConstValueId,
        permission: Permission,
    ) -> Result<LiveValue, ConstantFoldError> {
        let mut graph = Materialisation::default();
        let result = self.materialize_at(shape, permission, 0, &mut graph);
        let bytes = graph.scratch_bytes;
        drop(graph);
        self.budget.release_memory_bytes(bytes);
        result.map(|materialised| materialised.value)
    }

    pub(super) fn materialize_folded_local(
        &mut self,
        shape: ConstValueId,
        permission: Permission,
        first_local_definition: usize,
        bindings: &mut FrameBindings,
    ) -> Result<LiveValue, ConstantFoldError> {
        let mut graph = Materialisation {
            retained_locals: Some((bindings, first_local_definition)),
            ..Materialisation::default()
        };
        let result = self.materialize_at(shape, permission, 0, &mut graph);
        let Materialisation {
            allocations,
            scratch_bytes,
            ..
        } = graph;
        let result = result.and_then(|value| {
            for (definition, allocation) in allocations {
                bindings.retain_folded_allocation(definition, allocation, self.budget)?;
            }
            Ok(value.value)
        });
        self.budget.release_memory_bytes(scratch_bytes);
        result
    }

    /// Materialize a result graph that may share allocations between slots.
    pub(super) fn materialize_result_slots(
        &mut self,
        shapes: impl ExactSizeIterator<Item = ConstValueId>,
    ) -> Result<ScratchVec<LiveValue>, ConstantFoldError> {
        let mut slots = ScratchVec::with_capacity(shapes.len(), self.budget)?;
        let mut graph = Materialisation::default();
        let result = (|| {
            for shape in shapes {
                let value = self
                    .materialize_at(shape, Permission::Writable, 0, &mut graph)?
                    .value;
                slots.push(value, self.budget)?;
            }
            Ok::<_, ConstantFoldError>(())
        })();
        let bytes = graph.scratch_bytes;
        drop(graph);
        self.budget.release_memory_bytes(bytes);
        result?;
        Ok(slots)
    }

    fn materialize_at(
        &mut self,
        shape: ConstValueId,
        permission: Permission,
        depth: usize,
        graph: &mut Materialisation<'_>,
    ) -> Result<Materialised, ConstantFoldError> {
        let payload = self.constants.payload(shape).ok_or_else(value_invariant)?;
        let count = child_count(payload);
        if !payload.has_live_allocation() {
            return Ok(Materialised {
                value: LiveValue::leaf(shape, permission),
                compound_height: 0,
            });
        }
        self.budget.step()?;
        check_depth(depth, self.budget.span)?;
        let definition = self.constants.shared_allocation(shape);
        if let Some(definition) = definition
            && let Some(cached) = graph.allocations.get(&definition).copied().or_else(|| {
                let (bindings, first_local_definition) = graph.retained_locals?;
                // Re-entry refreshes fresh allocations, not edges retained from earlier bindings.
                if definition.index() < first_local_definition {
                    bindings.folded_allocation(definition)
                } else {
                    None
                }
            })
        {
            // Sharing removes duplicate allocation work, not the semantic depth limit at
            // each occurrence. A shallow first encounter can have a deeper consumer.
            check_depth(depth + cached.compound_height - 1, self.budget.span)?;
            let mut materialised = cached;
            materialised.value.shape = shape;
            materialised.value.permission = permission;
            return Ok(materialised);
        }
        let mut child_scratch = 0;
        let result = (|| {
            self.budget
                .charge_scratch(&mut child_scratch, count * std::mem::size_of::<LiveValue>())?;
            let mut children = Vec::with_capacity(count);
            let mut height = 0;
            for index in 0..count {
                let child = child_at(
                    self.constants.payload(shape).ok_or_else(value_invariant)?,
                    index,
                )
                .ok_or_else(value_invariant)?;
                let child = self.materialize_at(child, permission, depth + 1, graph)?;
                height = height.max(child.compound_height);
                children.push(child.value);
            }
            if definition.is_some() {
                self.budget
                    .reserve_table_scratch(&mut graph.allocations, &mut graph.scratch_bytes)?;
            }
            let mut value =
                self.state
                    .storage
                    .allocate(shape, children.into_iter(), self.budget)?;
            value.permission = permission;
            Ok::<_, ConstantFoldError>(Materialised {
                value,
                compound_height: height + 1,
            })
        })();
        self.budget.release_memory_bytes(child_scratch);
        let result = result?;
        if let Some(definition) = definition {
            graph.allocations.insert(definition, result);
        }
        Ok(result)
    }

    pub(super) fn copy_live_value(
        &mut self,
        value: LiveValue,
    ) -> Result<LiveValue, ConstantFoldError> {
        let mut copies = FxHashMap::default();
        let mut memo_bytes = 0;
        let result = self.copy_at(value, 0, &mut copies, &mut memo_bytes);
        drop(copies);
        self.budget.release_memory_bytes(memo_bytes);
        result.map(|copy| copy.root)
    }

    fn copy_at(
        &mut self,
        value: LiveValue,
        depth: usize,
        copies: &mut FxHashMap<AllocationId, Subtree<LiveValue>>,
        memo_bytes: &mut usize,
    ) -> Result<Subtree<LiveValue>, ConstantFoldError> {
        self.budget.step()?;
        check_depth(depth, self.budget.span)?;
        self.validate_live_value(value, self.budget.span)?;
        let Some(allocation) = value.allocation else {
            return Ok(Subtree {
                root: LiveValue::leaf(value.shape, Permission::Writable),
                height: 0,
            });
        };
        if let Some(mut copy) = copies.get(&allocation).copied() {
            check_depth(depth + copy.height, self.budget.span)?;
            copy.root.shape = value.shape;
            return Ok(copy);
        }
        let count = self.state.storage.children(allocation).len();
        let mut children = ScratchVec::with_capacity(count, self.budget)?;
        let mut height = 0;
        for index in 0..count {
            let child = self
                .state
                .storage
                .children(allocation)
                .nth(index)
                .ok_or_else(value_invariant)?;
            let child = self.copy_at(child, depth + 1, copies, memo_bytes)?;
            height = height.max(child.height + 1);
            children.push_reserved(child.root);
        }
        self.budget.reserve_table_scratch(copies, memo_bytes)?;
        let copy =
            self.state
                .storage
                .allocate(value.shape, children.iter().copied(), self.budget)?;
        self.state
            .storage
            .copy_text_contents(allocation, copy.allocation.expect("a copied allocation"));
        let copy = Subtree { root: copy, height };
        copies.insert(allocation, copy);
        Ok(copy)
    }

    /// Preflight the receiving AST before any result rows can be published to the store.
    pub(super) fn freeze_result_for_ast(
        &mut self,
        values: &[LiveValue],
        expected_types: Option<&[TypeId]>,
        ast_bytes: usize,
        extra_values: usize,
    ) -> Result<ScratchVec<ConstValueId>, ConstantFoldError> {
        let span = self.budget.span;
        self.budget.retain_memory_bytes(ast_bytes, span)?;
        if extra_values != 0
            && let Err(error) = self.budget.retain_values(extra_values, span)
        {
            self.budget.release_memory_bytes(ast_bytes);
            return Err(error);
        }
        let result = self.freeze_live_values(values, expected_types);
        if result.is_err() {
            self.budget.release_memory_bytes(ast_bytes);
            self.budget.release_values(extra_values);
        }
        result
    }

    /// Validate all slots, then stage and publish their complete graph as one transaction.
    pub(super) fn freeze_live_values(
        &mut self,
        values: &[LiveValue],
        expected_types: Option<&[TypeId]>,
    ) -> Result<ScratchVec<ConstValueId>, ConstantFoldError> {
        let mut held = 0;
        let validation = (|| {
            let mut pending = Vec::new();
            self.budget
                .reserve_scratch(&mut pending, values.len(), &mut held)?;
            pending.extend_from_slice(values);
            let mut seen = FxHashMap::default();
            while let Some(value) = pending.pop() {
                self.validate_live_value(value, self.budget.span)?;
                if let Some(allocation) = value.allocation
                    && !seen.contains_key(&allocation)
                {
                    self.budget.reserve_table_scratch(&mut seen, &mut held)?;
                    seen.insert(allocation, ());
                    let children = self.state.storage.children(allocation);
                    self.budget
                        .reserve_scratch(&mut pending, children.len(), &mut held)?;
                    pending.extend(children);
                }
            }
            Ok::<_, ConstantFoldError>(())
        })();
        self.budget.release_memory_bytes(held);
        validation?;

        // Bring any earlier rows into the accounting range before staging. Extending this
        // contiguous range over the precharged staged rows is then infallible.
        let start = self.constants.value_count();
        charge_new_value_text(self.constants, self.string_table, start, self.budget)?;
        let storage = &self.state.storage;
        let before_bytes = self.budget.retained_memory_bytes();
        let before_values = self.budget.retained_values;
        let roots = self.budget.with_scratch(|execution, scratch| {
            let mut budget = PublicationBudget { execution, scratch };
            self.constants
                .stage_values_with_budget(&mut budget, |candidate, budget| {
                    let mut roots = ScratchVec::with_capacity(values.len(), budget.execution)?;
                    let mut memo = FreezeMemo::default();
                    let frozen = (|| {
                        for &value in values {
                            let frozen =
                                freeze_staged(candidate, storage, budget, value, 0, &mut memo)?;
                            roots.push(frozen.root, budget.execution)?;
                        }
                        Ok::<_, ConstantFoldError>(())
                    })();
                    let memo_bytes = memo.scratch_bytes;
                    drop(memo);
                    budget.execution.release_memory_bytes(memo_bytes);
                    frozen?;
                    if let Some(expected) = expected_types {
                        validate_result_slots(expected, roots.iter().copied(), |id| {
                            candidate.metadata(id).map(|metadata| metadata.type_id)
                        })?;
                    }
                    let occurrences = expanded_occurrences(candidate, &roots, budget.execution)?;
                    budget
                        .execution
                        .retain_values(occurrences, budget.execution.span)?;
                    Ok::<_, ConstantFoldError>(Some(roots))
                })
        });
        let roots = match roots {
            Ok(roots) => roots.ok_or_else(value_invariant)?,
            Err(error) => {
                // Payload/expansion precharges are only retained if promotion succeeds.
                self.budget
                    .release_memory_bytes(self.budget.retained_memory_bytes() - before_bytes);
                self.budget
                    .release_values(self.budget.retained_values - before_values);
                return Err(error);
            }
        };
        for index in start..self.constants.value_count() {
            register_precharged_value(self.constants, self.string_table, index, self.budget)?;
        }
        Ok(roots)
    }

    pub(super) fn fold_live_expression(
        &mut self,
        expression: ExprId,
        children: &[LiveValue],
        dec_depth: u32,
        bindings: &mut FrameBindings,
    ) -> Result<Option<LiveValue>, ConstantFoldError> {
        let mut inline = [None; 2];
        if children.len() <= inline.len() {
            return self.fold_live_operands(
                expression,
                children,
                &mut inline[..children.len()],
                dec_depth,
                bindings,
            );
        }
        let mut bytes = 0;
        let result = (|| {
            self.budget.charge_scratch(
                &mut bytes,
                std::mem::size_of::<Option<ConstValueId>>() * children.len(),
            )?;
            let mut operands = vec![None; children.len()];
            self.fold_live_operands(expression, children, &mut operands, dec_depth, bindings)
        })();
        self.budget.release_memory_bytes(bytes);
        result
    }

    fn fold_live_operands(
        &mut self,
        expression: ExprId,
        children: &[LiveValue],
        operands: &mut [Option<ConstValueId>],
        dec_depth: u32,
        bindings: &mut FrameBindings,
    ) -> Result<Option<LiveValue>, ConstantFoldError> {
        self.budget.step()?;
        let view = self.builder.view(expression)?;
        let span = view.span();
        let aggregate_comparison = matches!(
            view.operation(),
            ExpressionOperationView::Compare { facts, .. }
                if matches!(
                    facts.operator,
                    Operator::Equality | Operator::NotEqual
                )
        ) && children.iter().any(|child| {
            let mut shape = child.shape;
            loop {
                match self.constants.payload(shape) {
                    Some(ConstValuePayload::Coerced(inner)) => shape = *inner,
                    Some(
                        ConstValuePayload::Record(_)
                        | ConstValuePayload::Choice { .. }
                        | ConstValuePayload::OptionSome(_)
                        | ConstValuePayload::OptionNone,
                    ) => break true,
                    _ => break false,
                }
            }
        });
        if aggregate_comparison {
            // Aggregate shape rows are immutable prototypes. Freeze current live edges so
            // equality observes writes and still validates each generation witness.
            let snapshots = self.freeze_live_values(children, None)?;
            for (operand, &snapshot) in operands.iter_mut().zip(snapshots.iter()) {
                *operand = Some(snapshot);
            }
        } else {
            for (operand, &child) in operands.iter_mut().zip(children) {
                self.validate_live_value(child, span)?;
                *operand = Some(self.state.storage.current_shape(child));
            }
        }
        // These completed constructors allocate one staged row and a known-size payload.
        // Charge before the folder builds them, then exclude the promoted row from the scan.
        let view = self.builder.view(expression)?;
        let is_text =
            matches!(view.success_shape(), SuccessShape::One(ty) if ty == builtin_type_ids::STRING);
        let constructor_slots = match view.operation() {
            ExpressionOperationView::Collection(_) => {
                Some((children.len(), std::mem::size_of::<ConstValueId>()))
            }
            ExpressionOperationView::Map(entries) => {
                if entries.len() > 1 {
                    check_map_key_payloads(
                        entries
                            .iter()
                            .zip(operands.iter().step_by(2))
                            .map(|(entry, key)| {
                                (
                                    key.and_then(|id| self.constants.payload(id)),
                                    entry.key().span(),
                                )
                            }),
                        self.string_table,
                    )?;
                }
                Some((children.len(), std::mem::size_of::<ConstValueId>()))
            }
            ExpressionOperationView::Struct { .. } | ExpressionOperationView::Choice { .. } => {
                Some((children.len(), std::mem::size_of::<ConstValueField>()))
            }
            ExpressionOperationView::Range { .. } => Some((2, std::mem::size_of::<ConstValueId>())),
            ExpressionOperationView::Coerce {
                operation: CoercionOperation::ToType(_),
                ..
            } => Some((1, std::mem::size_of::<ConstValueId>())),
            _ => None,
        };
        let constructor_slots = if !is_text && matches!(view.success_shape(), SuccessShape::One(_))
        {
            constructor_slots
        } else {
            None
        };
        if let Some((count, slot_bytes)) = constructor_slots {
            self.precharge_live_constructor(count, slot_bytes, span)?;
        }
        let value_count = self.constants.value_count();
        let comparison_work = self.budget.template_work(span);
        let result = fold_completed_content(
            expression,
            self.builder,
            self.constants,
            FoldServices::new(
                self.string_table,
                Some(self.scope),
                Some(self.scope.external_package_registry.as_ref()),
            )
            .recover_cast_failure(self.state.active_handler.body.is_some())
            .comparison_work(&comparison_work),
            self.types,
            operands,
            dec_depth,
        )?;
        if constructor_slots.is_some()
            && matches!(&result, ConstantValueFold::Value(value) if value.index() == value_count)
        {
            register_precharged_value(self.constants, self.string_table, value_count, self.budget)?;
        }
        charge_new_value_text(self.constants, self.string_table, value_count, self.budget)?;
        let shape = match result {
            ConstantValueFold::Value(value) => value,
            ConstantValueFold::NotConstant => return Ok(None),
            ConstantValueFold::Refused(ConstantFoldRefusalReason::CastConversion {
                error,
                span,
                ..
            }) => {
                self.execute_builtin_handler(error.code, Some(error.message), span, bindings)?;
                return Ok(None);
            }
            ConstantValueFold::Refused(reason) => {
                return Err(ConstantFoldError::Diagnostic(reason.into_draft()));
            }
        };
        // Constructors retain their ordered live children. The folded row owns
        // type and provenance, not a snapshot of the current allocation graph.
        let value = match self.builder.view(expression)?.operation() {
            _ if is_text => self.materialize_value(shape, Permission::Writable)?,
            ExpressionOperationView::Struct { .. }
            | ExpressionOperationView::Choice { .. }
            | ExpressionOperationView::Collection(_)
            | ExpressionOperationView::Map(_)
            | ExpressionOperationView::Coerce { .. } => {
                self.state
                    .storage
                    .allocate(shape, children.iter().copied(), self.budget)?
            }
            _ => self.materialize_value(shape, Permission::Writable)?,
        };
        Ok(Some(value))
    }

    pub(super) fn precharge_live_constructor(
        &mut self,
        count: usize,
        slot_bytes: usize,
        span: Option<SourceSpan>,
    ) -> Result<(), ConstantFoldError> {
        self.budget.retain_values(count.saturating_add(1), span)?;
        self.budget.retain_memory_bytes(
            std::mem::size_of::<ConstValue>().saturating_add(count.saturating_mul(slot_bytes)),
            span,
        )
    }
}

/// Seal a selected Text value in the live execution's own charged range.
pub(super) fn publish_live_ordered_string(
    constants: &mut ConstValueStore,
    strings: &StringTable,
    budget: &mut ExecutionBudget,
    metadata: ConstValueMetadata,
    value: ConstStringValue,
) -> Result<ConstValueId, ConstantFoldError> {
    let index = constants.value_count();
    charge_new_value_text(constants, strings, index, budget)?;
    let payload = ConstValuePayload::String(value);
    let (bytes, links) = value_payload_allocation(&payload, strings);
    let slots = links.saturating_add(1);
    budget.retain_values(slots, metadata.span)?;
    let result = budget.with_scratch(|execution, scratch| {
        let mut publication = PublicationBudget { execution, scratch };
        publication.charge_scratch(bytes)?;
        let value = constants.insert_budgeted_value(metadata, payload, &mut publication)?;
        *publication.scratch -= bytes;
        Ok(value)
    });
    if result.is_err() {
        budget.release_values(slots);
    }
    let value = result?;
    register_precharged_value(constants, strings, index, budget)?;
    Ok(value)
}

/// Preflight an occurrence-specific row before the shared store clones its payload.
pub(super) fn attach_live_provenance(
    constants: &mut ConstValueStore,
    string_table: &StringTable,
    budget: &mut ExecutionBudget,
    value: ConstValueId,
    provenance: &SyntheticInterfaceProvenance,
) -> Result<ConstValueId, ConstantFoldError> {
    if provenance.is_empty() {
        return Ok(value);
    }
    let stored = constants.value(value).ok_or_else(value_invariant)?;
    let previous = &stored.metadata.synthetic_interface_provenance;
    if provenance.is_subset_of(previous) {
        return Ok(value);
    }
    let (payload_bytes, payload_slots) = stored
        .payload_for_occurrence_copy()
        .map_or((0, 0), occurrence_payload_allocation);
    let bytes = std::mem::size_of::<ConstValue>()
        .saturating_add(payload_bytes)
        .saturating_add(previous.union_allocation_bytes(provenance));
    let slots = payload_slots.saturating_add(1);
    budget.append_checked_occurrence(constants, string_table, (bytes, slots), value, provenance)
}

impl ConstInterpreter<'_> {
    /// Projects a field from a constant record/choice base exposed by an earlier call fold.
    ///
    /// WHY: a required call can complete beneath a field access after expression parsing has
    /// already resolved that projection. The shared folder only projects explicit constants, so
    /// the executor completes this one remaining constant operation without a second expression
    /// vocabulary.
    pub(super) fn constant_field_projection(
        &self,
        expression: ExprId,
    ) -> Result<Option<ProjectedConstant>, ConstantFoldError> {
        let view = self.builder.view(expression)?;
        let ExpressionOperationView::FieldAccess { base, field, .. } = view.operation() else {
            return Ok(None);
        };
        let ExpressionOperationView::Constant(base_value) = base.operation() else {
            return Ok(None);
        };
        let Some(value) = self
            .constants
            .field_value(base_value, field, self.path_fork)
        else {
            return Ok(None);
        };
        let SuccessShape::One(result_type) = view.success() else {
            return Ok(None);
        };
        Ok(Some(ProjectedConstant {
            value,
            type_id: result_type,
            span: view.span(),
            value_mode: view.value_mode(),
        }))
    }

    /// Fold one completed typed expression, charging the attempt for the fold attempt.
    pub(super) fn fold_to_constant(
        &mut self,
        expression: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<Option<ConstValueId>, ConstantFoldError> {
        self.budget.step()?;
        let value_count = self.constants.value_count();
        let comparison_work = self.budget.template_work(self.budget.span);
        let value = match fold_value_with_constants(
            expression,
            self.builder,
            self.constants,
            FoldServices::new(
                self.string_table,
                Some(self.scope),
                Some(self.scope.external_package_registry.as_ref()),
            )
            .recover_cast_failure(self.state.active_handler.body.is_some())
            .comparison_work(&comparison_work),
            self.types,
            FoldRequirement::Required,
            |_| None,
        )? {
            ConstantValueFold::Value(value) => value,
            ConstantValueFold::NotConstant => return Ok(None),
            ConstantValueFold::Refused(ConstantFoldRefusalReason::CastConversion {
                error,
                span,
                ..
            }) => {
                self.execute_builtin_handler(error.code, Some(error.message), span, bindings)?;
                return Ok(None);
            }
            ConstantValueFold::Refused(reason) => {
                return Err(ConstantFoldError::Diagnostic(reason.into_draft()));
            }
        };
        charge_new_value_text(self.constants, self.string_table, value_count, self.budget)?;
        Ok(Some(value))
    }
}

pub(super) fn unsupported_error(
    operation: &'static str,
    span: Option<SourceSpan>,
    string_table: &mut StringTable,
) -> ConstantFoldError {
    ConstantFoldError::Diagnostic(choices_control_flow::compile_time_evaluation_error(
        CompileTimeEvaluationErrorReason::ConstFunctionExecutionUnsupported,
        Some(string_table.intern(operation)),
        span,
    ))
}

pub(super) fn limit_error(
    span: Option<SourceSpan>,
    category: ConstBudgetCategory,
    unit: ConstBudgetUnit,
    limit: u64,
    setting: Option<&'static str>,
) -> ConstantFoldError {
    ConstantFoldError::Budget(ConstBudgetExhaustion {
        category,
        unit,
        limit,
        setting,
        span,
        span_owner: None,
        call_chain: Vec::new(),
    })
}

pub(super) fn hard_limit_error(
    span: Option<SourceSpan>,
    category: ConstBudgetCategory,
    unit: ConstBudgetUnit,
    limit: usize,
) -> ConstantFoldError {
    limit_error(span, category, unit, limit as u64, None)
}

pub(super) fn expression_with_value(
    builder: &mut AstExpressionBuilder,
    value: ConstValueId,
    type_id: TypeId,
    span: Option<SourceSpan>,
    value_mode: ValueMode,
) -> Result<ExprId, ConstantFoldError> {
    Ok(builder.constant(value, type_id, span, value_mode)?.id())
}

/// Check the callee, call site and returned values against the same ordered result contract
/// before any receiver or AST publication can observe the slots.
pub(super) fn validate_call_results(
    constants: &ConstValueStore,
    call_types: &[TypeId],
    return_types: &[TypeId],
    slots: &[LiveValue],
) -> Result<(), ConstantFoldError> {
    if call_types != return_types {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "const function result slots disagreed with its call signature",
        )
        .into());
    }
    validate_result_slots(call_types, slots.iter().map(|value| value.shape), |id| {
        constants.metadata(id).map(|metadata| metadata.type_id)
    })?;
    Ok(())
}

/// One scalar row, or that row plus the provenance-bearing replacement and side facts.
pub(super) fn scalar_result_ast_bytes(provenance_bytes: Option<usize>) -> usize {
    let row = std::mem::size_of::<ExpressionRow>();
    row + provenance_bytes.map_or(0, |bytes| {
        row + std::mem::size_of::<OccurrenceFacts>() + bytes
    })
}

/// Retained rows and owned slot arrays of one folded AST replacement.
pub(super) fn call_result_ast_bytes(
    call: ExpressionView<'_>,
    slots: usize,
    provenance: &SyntheticInterfaceProvenance,
) -> usize {
    if slots == 1 {
        return scalar_result_ast_bytes(
            (!provenance.is_empty()).then(|| provenance.owned_allocation_bytes()),
        );
    }
    let row = std::mem::size_of::<ExpressionRow>();
    let occurrence = std::mem::size_of::<OccurrenceFacts>();
    let mut bytes = (slots + 1) * row
        + std::mem::size_of::<ValueBlock>()
        + slots * (std::mem::size_of::<TypeId>() + std::mem::size_of::<ExprId>());
    if slots != 0 {
        bytes += std::mem::size_of::<AstNode>();
    }
    if let Some(facts) = call.occurrence_facts() {
        bytes += occurrence + facts.provenance.cloned_allocation_bytes();
        if facts.provenance != *provenance {
            bytes += row + occurrence + provenance.owned_allocation_bytes();
        }
    } else if !provenance.is_empty() {
        bytes += row + occurrence + provenance.owned_allocation_bytes();
    }
    bytes
}

/// Publish checked call results at an actual expression replacement boundary.
pub(super) fn commit_call_result(
    builder: &mut AstExpressionBuilder,
    call: ExprId,
    slots: &[ConstValueId],
    scope: PathId,
    provenance: SyntheticInterfaceProvenance,
) -> Result<ExprId, ConstantFoldError> {
    let replacement = if let [value] = slots {
        let view = builder.view(call)?;
        let (span, value_mode) = (view.span(), view.value_mode());
        let type_id = view.success_shape().single().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "const function call folded before its single success slot was available",
            )
        })?;
        expression_with_value(builder, *value, type_id, span, value_mode)?
    } else {
        // `scope` is the executing body's, not necessarily the call site's. It is inert because
        // the block holds only `Constant` rows.
        commit_constant_result_block(builder, call, slots, scope, None)?.id()
    };
    let replacement =
        builder.with_synthetic_interface_provenance(builder.own(replacement), provenance)?;
    Ok(replacement.id())
}

#[cfg(test)]
#[path = "tests/publication.rs"]
mod publication_tests;
