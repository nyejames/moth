//! Public-semantic projection and publication for a compiled module.
//!
//! WHAT: owns the [`PublicInterfaceDraftBuilder`] and the [`PublicInterfaceDraft`] it produces.
//! The draft is the sole pre-HIR public-semantic handoff that crosses the semantic compilation
//! boundary. It is declaration-centric: one [`PublicDeclarationRecord`] per stable
//! [`OriginDeclarationId`], carrying a closed [`PublicDeclarationSemantics`] enum that
//! distinguishes free functions, Custom Types, transparent aliases, constants and traits.
//! Receiver methods are attached to their owning Custom Type record, not stored as a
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
//! - the per-binding declaration-record projection that consumes each resolved root directly.
//!
//! These intermediates are consumed before the draft boundary: the draft stores only `Public*`
//! semantic leaf types, stable export bindings and exact exported-name diagnostic spans.
//! The transient projection indexes and the seed are destructured and dropped before the draft.
//!
//! WHY: the compiler design overview requires one declaration-centric producer boundary,
//! so later phases do not have to rejoin parallel aggregates. Stable receiver origins have one
//! construction owner in `receiver_projection`; the per-binding projection carries those origins
//! into the draft records. Trait requirements and receiver surfaces are published independently.
//! A match between them belongs to the requesting AST, not to the provider interface.
//!
//! ## Module structure
//!
//! - [`model`] owns the declaration-centric record model, the pre-HIR draft aggregate and the
//!   completed public semantics.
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
    build_public_source_trait_origin_index, validate_public_constant_origins,
};
pub(in crate::compiler_frontend) use interface_closure::reachable_receiver_summary_origins;
#[cfg(test)]
pub(crate) use model::LocalPublicInterface;
#[cfg(test)]
pub(crate) use model::PublicExportDiagnosticProvenance;
pub(crate) use model::{
    ConcreteCallSummaryRecord, PublicCallableReturnContract, PublicChoiceVariantSurface,
    PublicConstantSemantics, PublicCustomSemantics, PublicDeclarationRecord,
    PublicDeclarationSemantics, PublicFieldTypeSlot, PublicFunctionCategory,
    PublicFunctionSemantics, PublicGenericParameterSurface, PublicInterfaceDraft,
    PublicParameterTypeSlot, PublicReceiverMethodCategory, PublicReceiverMethodSemantics,
    PublicSemanticInterface, PublicSymbolicGuaranteeDependency, PublicSymbolicGuaranteeSite,
    PublicSymbolicGuaranteeWitness, PublicTraitReceiverAccess, PublicTraitRequirementKind,
    PublicTraitRequirementParameter, PublicTraitRequirementSurface, PublicTraitReturnContract,
    TraitSurfaceTypeIdentity,
};
pub(crate) use receiver_projection::CallableSeed;

// Re-export items needed by focused child test modules. They remain confined to this module
// family; the `#[cfg(test)]` gate avoids unused-import warnings in production builds.
#[cfg(test)]
pub(crate) use model::{
    PublicAliasSemantics, PublicBindingExport, PublicGenericTemplateDescriptor,
    PublicReturnTypeSlot, PublicTraitSemantics,
};
#[cfg(test)]
pub(crate) use receiver_projection::CallableSeedKind;
#[cfg(test)]
use receiver_projection::receiver_method_semantics_from_seed;
#[cfg(test)]
use trait_projection::DirectTraitProjection;
#[cfg(test)]
pub(crate) use trait_projection::DirectTraitProjectionInput;

#[cfg(test)]
mod tests;
