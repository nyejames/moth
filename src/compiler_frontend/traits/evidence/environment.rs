//! Requester-local applied matches and compiler-owned cast facts.
//! Paths and member IDs stay within this environment; generated requests detach
//! selected origins before the declaring AST is released.

use crate::compiler_frontend::builtins::CollectionBuiltinOp;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastTarget;
use crate::compiler_frontend::builtins::maps::MapBuiltinOp;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::traits::ids::{TraitEvidenceId, TraitId, TraitRequirementId};
use rustc_hash::FxHashMap;

/// Exact conversion signature whose body must discharge escaping failure.
#[derive(Clone, Copy, Debug)]
pub(crate) struct InfallibleCastEvidenceContract {
    pub(crate) receiver_type: TypeId,
    pub(crate) target: BuiltinCastTarget,
    pub(crate) signature_span: Option<SourceSpan>,
}

/// The ownership class of an evidence record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TraitEvidenceKind {
    Selected,
    Builtin,
}

/// The enclosing pair fixes the applied receiver, and the requirement fixes the member name.
/// A common field therefore needs no donor-local offset. Source paths index the requester's
/// retained callable bindings; intrinsic conversions are pair proofs, never callable members.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectedMember {
    Source(PathId),
    CommonField,
    Collection(CollectionBuiltinOp),
    Map(MapBuiltinOp),
}

impl SelectedMember {
    pub(crate) fn source_path(self) -> Option<PathId> {
        match self {
            Self::Source(path) => Some(path),
            Self::CommonField | Self::Collection(_) | Self::Map(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TraitRequirementEvidence {
    pub(crate) requirement_id: TraitRequirementId,
    pub(crate) member: SelectedMember,
}

/// A resolved pair, not an authored claim. Its uses own their diagnostic sites.
#[derive(Clone, Debug)]
pub(crate) struct TraitEvidenceDefinition {
    pub(crate) id: TraitEvidenceId,
    pub(crate) kind: TraitEvidenceKind,
    pub(crate) target_type_id: TypeId,
    pub(crate) trait_id: TraitId,

    pub(crate) requirements: Vec<TraitRequirementEvidence>,
}

/// Indexed evidence facts for one module.
#[derive(Clone, Debug, Default)]
pub(crate) struct TraitEvidenceEnvironment {
    evidence: Vec<TraitEvidenceDefinition>,
    by_pair: FxHashMap<(TypeId, TraitId), TraitEvidenceId>,
}

impl TraitEvidenceEnvironment {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn get(&self, id: TraitEvidenceId) -> Option<&TraitEvidenceDefinition> {
        self.evidence.get(id.0 as usize)
    }

    pub(crate) fn lookup(&self, target: TypeId, bound: TraitId) -> Option<TraitEvidenceId> {
        self.by_pair.get(&(target, bound)).copied()
    }

    /// Only structural selections need member projection. Builtin casts replay
    /// directly from their compiler-owned pair table.
    pub(crate) fn selections(&self) -> impl Iterator<Item = &TraitEvidenceDefinition> {
        self.evidence
            .iter()
            .filter(|row| row.kind == TraitEvidenceKind::Selected)
    }

    pub(crate) fn insert(&mut self, mut row: TraitEvidenceDefinition) {
        row.id = TraitEvidenceId(self.evidence.len() as u32);
        self.by_pair
            .insert((row.target_type_id, row.trait_id), row.id);
        self.evidence.push(row);
    }
}
