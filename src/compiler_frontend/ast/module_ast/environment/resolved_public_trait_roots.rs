//! Transient AST-owned resolved public trait-root facts.
//!
//! WHAT: builds one deterministic vector of directly-defined active-root public trait
//! declarations with their owning `this_type` and ordered requirements, from the same
//! resolved `TraitEnvironment` consumed by public-surface validation.
//! Also owns [`AstPublicInterfaceProjectionInput`], the one closed aggregate that bundles the
//! type-root table, the direct trait-root vector and the validated receiver catalog for the
//! sole `PublicInterfaceDraftBuilder` consumer.
//! WHY: the public-interface draft trait-requirement projection needs resolved trait facts
//! available immediately before HIR lowering without reconstructing trait semantics from HIR
//! or source. This is transient donor-local AST data consumed before HIR; it never enters
//! `ModuleSemanticResult`, `Module`, or a cross-module interface.

use crate::compiler_frontend::ast::module_ast::environment::resolved_public_type_roots::ResolvedPublicTypeRootTable;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::headers::parse_file_headers::{Header, HeaderKind};
use crate::compiler_frontend::source::SourceId;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;

use crate::compiler_frontend::traits::definitions::{
    ResolvedTraitDefinition, ResolvedTraitRequirement, TraitVisibility,
};
use crate::compiler_frontend::traits::environment::TraitEnvironment;

use rustc_hash::{FxHashMap, FxHashSet};

/// One locally defined public trait, with its declaration path and ordered requirements.
/// The draft uses the trait's synthetic `this_type` to map requirement receiver access.
/// Donor-local `TypeId`s and `StringId`s never enter a cross-module artefact.
#[derive(Clone, Debug)]
pub(crate) struct ResolvedPublicTraitRoot {
    pub(crate) canonical_path: PathId,
    pub(crate) this_type: TypeId,
    pub(crate) requirements: Vec<ResolvedTraitRequirement>,
}

impl ResolvedPublicTraitRoot {
    pub(super) fn from_definition(definition: &ResolvedTraitDefinition) -> Self {
        Self {
            canonical_path: definition.canonical_path,
            this_type: definition.this_type,
            requirements: definition.requirements.clone(),
        }
    }
}

/// The one closed aggregate AST-owned public-interface projection input.
///
/// WHAT: bundles the transient type-root [`ResolvedPublicTypeRootTable`] (declaration roots,
/// receiver methods and trait-source facts for generic bounds),
/// the directly-defined active-root public trait roots and callable provenance for
/// the `PublicInterfaceDraftBuilder` immediately before HIR
/// lowering. It is not an open-ended future-facts bag and never enters `ModuleSemanticResult`,
/// `Module` or a cross-module artefact.
/// WHY: keeping the public-surface projection input in one named aggregate prevents later
/// phases from widening executable `Ast` with transient public facts. It is carried on
/// [`AstBuildResult`] and consumed by the public-interface draft builder before HIR; it never
/// reaches the `Ast` passed to HIR and may not gain unrelated future facts.
///
/// [`AstBuildResult`]: crate::compiler_frontend::ast::AstBuildResult
#[derive(Clone, Default)]
pub(crate) struct AstPublicInterfaceProjectionInput {
    pub(crate) root_table: ResolvedPublicTypeRootTable,
    pub(crate) trait_roots: Vec<ResolvedPublicTraitRoot>,

    /// Transitive synthetic-interface provenance for callable bodies (const and generic templates)
    /// that do not reach HIR link-fact reachability.
    pub(crate) callable_body_provenance: FxHashMap<PathId, SyntheticInterfaceProvenance>,
}

/// Build the transient resolved public trait roots from completed AST environment facts.
///
/// Collects active-root trait exports and local traits selected by re-exports in sorted-header
/// order. Imported and core traits have no authored root here. Each admitted header must have
/// a resolved definition so the draft can preserve the requirement order without re-resolving
/// source.
pub(crate) fn build_resolved_public_trait_roots(
    sorted_headers: &[Header],
    reexport_target_paths: &FxHashSet<PathId>,
    active_root_file_id: SourceId,
    trait_environment: &TraitEnvironment,
) -> Result<Vec<ResolvedPublicTraitRoot>, InfrastructureFailure> {
    let mut trait_roots = Vec::new();

    for header in sorted_headers {
        let is_reexported_trait = matches!(header.kind, HeaderKind::Trait { .. })
            && reexport_target_paths.contains(&header.declaration_path);
        let is_direct_active_trait = is_active_root_public_trait_declaration(header)
            && header.tokens.source() == active_root_file_id;
        if !(is_direct_active_trait || is_reexported_trait) {
            continue;
        }

        let path = &header.declaration_path;
        trait_roots.push(build_trait_root(path, trait_environment)?);
    }

    Ok(trait_roots)
}

/// Whether a header is a directly-defined active-root public authored trait declaration.
///
/// WHAT: only trait declarations in the active module root's public export surface, admitted
/// by the shared [`HeaderKind::is_authored_public_export_declaration`] gate, become trait
/// roots. Imported module roots, private traits, builtin declarations and source-package-only
/// facts are excluded.
fn is_active_root_public_trait_declaration(header: &Header) -> bool {
    header.file_role.is_active_module_root()
        && header.export_mode.is_public()
        && header.kind.is_authored_public_export_declaration()
        && matches!(header.kind, HeaderKind::Trait { .. })
}

/// Build one transient public trait root from the resolved trait definition for a
/// directly-defined active-root public trait header.
///
/// WHAT: looks up the trait by its canonical declaration path in the `TraitEnvironment`,
/// then copies its owning `this_type` and ordered requirements into transient facts.
fn build_trait_root(
    canonical_path: &PathId,
    trait_environment: &TraitEnvironment,
) -> Result<ResolvedPublicTraitRoot, InfrastructureFailure> {
    let Some(trait_id) = trait_environment.id_for_path(canonical_path) else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "resolved public trait-root construction: a public active-root trait '{:?}' has no \
             registered TraitEnvironment definition",
                canonical_path.to_owned()
            ),
        ));
    };

    let Some(definition) = trait_environment.get(trait_id) else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "resolved public trait-root construction: TraitId({}) for trait '{:?}' has no resolved \
             definition",
                trait_id.0,
                canonical_path.to_owned(),
            ),
        ));
    };

    // Compiler-owned core traits are never authored as source declarations and must not
    // enter the public trait-root vector. A header that resolves to a core trait is
    // malformed transient AST data.
    if matches!(definition.visibility, TraitVisibility::Core) {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "resolved public trait-root construction: a public active-root trait '{:?}' resolved \
             to a compiler-owned core trait; core traits are not authored source declarations",
                canonical_path.to_owned(),
            ),
        ));
    }

    Ok(ResolvedPublicTraitRoot::from_definition(definition))
}
