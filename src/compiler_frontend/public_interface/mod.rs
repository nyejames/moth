//! Public-semantic projection and publication for a compiled module.
//!
//! WHAT: owns the [`PublicInterfaceDraftBuilder`] and the [`PublicInterfaceDraft`] it produces.
//! The draft is the sole pre-HIR public-semantic handoff that crosses the semantic compilation
//! boundary. It is declaration-centric: one [`PublicDeclarationRecord`] per stable
//! [`OriginDeclarationId`], carrying a closed [`PublicDeclarationSemantics`] enum that
//! distinguishes free functions, structs, choices, transparent aliases, constants and traits.
//! Receiver methods are attached to their owning struct or choice record, not stored as a
//! top-level parallel vector. Direct and re-exported [`ExportBinding`] values remain distinct
//! from declaration records so a public alias can change the consumer-facing name without
//! changing the donor-owned semantic origin. Exported-name diagnostic spans are carried in
//! their own side table and remain exact across module boundaries.
//!
//! The builder internalizes the projection components as private builder steps:
//! - the pre-AST direct-export seed ([`DirectExportSeed`]) carrying the module origin, export
//!   bindings and the transient nominal-type origin lookup,
//! - the callable seed table built from the seed and the resolved root table,
//! - the canonical type projection (free functions, nominals, aliases, constants and
//!   receiver-method signatures),
//! - the direct trait projection ([`DirectTraitProjection`]) producing final
//!   [`PublicTraitSemantics`] per trait binding,
//! - the per-binding declaration-record projection that consumes each resolved root directly,
//! - the direct reusable-evidence projection ([`project_reusable_evidence`]).
//!
//! These intermediates are consumed before the draft boundary: the draft stores only `Public*`
//! semantic leaf types, stable export bindings and exact exported-name diagnostic spans.
//! The transient projection indexes and the seed are destructured and dropped before the draft.
//!
//! WHY: the compiler design overview requires one declaration-centric producer boundary,
//! so later phases do not have to rejoin parallel aggregates. Reusable evidence is the final step: it consumes the already-finalized
//! receiver-method surface attached to each struct or choice declaration record, so the
//! evidence projection never iterates [`crate::compiler_frontend::ast::ReceiverMethodCatalog`] and never reconstructs a
//! receiver-method origin. Stable receiver origins have one construction owner in
//! `receiver_projection`; the per-binding projection carries those exact values into the draft
//! records consumed here.
//!
//! ## Module structure
//!
//! - [`model`] owns every `Public*` semantic value type, the declaration-centric record model,
//!   the reusable-evidence record model, the pre-HIR draft aggregate and the completed phase.
//! - [`export_projection`] owns the pre-AST direct-export seed and the public source-nominal
//!   and source-trait origin indexes built from header shells.
//! - [`type_projection`] owns the transient nominal and generic-parameter origin resolvers,
//!   the root-to-binding join index, the shared trait-source-fact projection and the per-root
//!   canonical type projection helpers that produce final `Public*` semantic parts.
//! - [`receiver_projection`] owns the callable seed table and the receiver-method signature
//!   projection.
//! - [`direct_projection`] owns the builder, named input/result, the folded-value context and
//!   the per-binding declaration-record projection.
//! - [`trait_projection`] owns the direct trait-requirement projection producing final
//!   [`PublicTraitSemantics`] per binding.
//! - [`evidence_projection`] owns the reusable evidence projection.
//! - [`local_finalization`] joins borrow results into the completed local interface.
//! - [`dependency_bindings`] owns provider registration and resolved dependency inputs.
//! - [`interface_view`] indexes provider facts for binding.
//! - [`interface_closure`] closes the local interface over referenced provider facts.
//! - [`interface_validation`] validates the interface for publication.
//!
//! Boundary: the draft is private to compiler/build orchestration and never reaches backends.
//! Local finalization consumes it, then closure produces the published `PublicSemanticInterface`.

mod dependency_bindings;
mod direct_projection;
mod evidence_projection;
mod export_projection;
mod interface_closure;
mod interface_validation;
mod interface_view;
mod local_finalization;
mod model;
mod receiver_projection;
mod trait_projection;
mod type_projection;

// Re-export the production API surface so callers import from
// `crate::compiler_frontend::public_interface::{...}`.
pub(crate) use dependency_bindings::{
    ProviderDependencyKind, ProviderInterfaceId, ResolvedDependencyClause,
    SourceProviderDependency, SourceProviderDependencySet,
};
// Pre-AST projection construction stays frontend-internal: the completed `PublicSemanticInterface`
// is the documented handoff, building one is not.
pub(in crate::compiler_frontend) use direct_projection::{
    PublicInterfaceDraftBuildFailure, PublicInterfaceDraftBuilder, PublicInterfaceDraftBuilderInput,
};
#[cfg(test)]
pub(crate) use export_projection::DirectExportSeed;
pub(in crate::compiler_frontend) use export_projection::{
    build_direct_export_seed, build_public_source_nominal_origin_index,
    build_public_source_trait_origin_index,
};
#[cfg(test)]
pub(crate) use model::LocalPublicInterface;
#[cfg(test)]
pub(crate) use model::PublicExportDiagnosticProvenance;
pub(crate) use model::{
    ConcreteCallSummaryRecord, PublicCallableReturnContract, PublicChoiceSemantics,
    PublicConstantSemantics, PublicDeclarationRecord, PublicDeclarationSemantics,
    PublicEvidenceRecord, PublicFunctionCategory, PublicFunctionSemantics,
    PublicGenericParameterSurface, PublicInterfaceDraft, PublicParameterContract,
    PublicParameterTypeSlot, PublicReceiverMethodCategory, PublicReceiverMethodSemantics,
    PublicSemanticInterface, PublicStructSemantics, PublicTraitParameterContract,
    PublicTraitReceiverAccess, PublicTraitRequirementSurface, PublicTraitReturnContract,
    TraitSurfaceTypeIdentity,
};
pub(crate) use receiver_projection::CallableSeed;

// Re-export items needed by focused child test modules. They remain confined to this module
// family; the `#[cfg(test)]` gate avoids unused-import warnings in production builds.
#[cfg(test)]
use evidence_projection::{EvidenceProjectionContext, project_reusable_evidence};
#[cfg(test)]
pub(crate) use model::{
    PublicAliasSemantics, PublicBindingExport, PublicEvidenceOwnership,
    PublicEvidenceRequirementMapping, PublicGenericTemplateDescriptor, PublicReturnTypeSlot,
    PublicTraitSemantics,
};
#[cfg(test)]
pub(crate) use receiver_projection::CallableSeedKind;
#[cfg(test)]
pub(crate) use receiver_projection::build_callable_seed_table;
#[cfg(test)]
use receiver_projection::receiver_method_semantics_from_seed;
#[cfg(test)]
use trait_projection::DirectTraitProjection;
#[cfg(test)]
pub(crate) use trait_projection::DirectTraitProjectionInput;
#[cfg(test)]
use type_projection::TransientNominalOriginResolver;

#[cfg(test)]
mod tests;
