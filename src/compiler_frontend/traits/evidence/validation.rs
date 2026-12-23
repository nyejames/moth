//! Trait conformance validation orchestration.
//!
//! WHAT: Orchestrates validation of all `Type must TRAIT` conformance headers across files,
//!       detecting duplicate declarations, incompatible trait pairs, and checking method
//!       compatibility.
//! WHY: Fuses syntactic headers, resolved traits, visible trait-incompatibility metadata,
//!      method catalogs and dependency-binding rules into a consistent, valid `TraitEvidenceEnvironment`.

use super::diagnostics::{invalid_conformance, previous_declaration_label};
use super::environment::{TraitEvidenceDefinition, TraitEvidenceEnvironment};
use super::requirement_matching::{RequirementValidationContext, validate_requirements};
use super::target_resolution::{
    ConformanceTarget, ResolveConformanceTargetContext, resolve_conformance_target,
};
use crate::compiler_frontend::ast::ReceiverMethodCatalog;
use crate::compiler_frontend::compiler_messages::InvalidTraitConformanceReason;
use crate::compiler_frontend::compiler_messages::diagnostics::{
    draft::DiagnosticDraft, families::generics_traits_api,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::execution_constraints::ConstraintObligations;
use crate::compiler_frontend::headers::binding_environment::HeaderBindingEnvironment;
use crate::compiler_frontend::headers::parse_file_headers::{Header, HeaderKind};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::traits::ids::{TraitEvidenceId, TraitId};
use rustc_hash::FxHashMap;

/// Result for trait-evidence conformance validation.
///
/// Diagnosed failures remain drafts at this boundary; infrastructure failures
/// use their typed outer lane.
type TraitEvidenceValidationResult<T = ()> = Result<T, DiagnosticDraft>;

/// Inputs needed to validate evidence after trait definitions and receiver methods exist.
pub(crate) struct ValidateTraitEvidenceInput<'a> {
    pub(crate) sorted_headers: &'a [Header],
    pub(crate) trait_environment: &'a TraitEnvironment,
    pub(crate) receiver_methods: &'a ReceiverMethodCatalog,
    pub(crate) type_environment: &'a TypeEnvironment,
    pub(crate) binding_environment: &'a HeaderBindingEnvironment,
    pub(crate) nominal_type_ids_by_path: &'a FxHashMap<PathId, TypeId>,
    pub(crate) nominal_source_by_path: &'a FxHashMap<PathId, PathId>,
    pub(crate) source_paths_by_source_id:
        &'a FxHashMap<crate::compiler_frontend::source::SourceId, PathId>,
    pub(crate) string_table: &'a mut StringTable,
}

struct PendingConformanceEvidence {
    target: ConformanceTarget,
    target_name: StringId,
    trait_id: TraitId,
    trait_name: StringId,
    source_file: PathId,
    declaration_span: Option<SourceSpan>,
    trait_span: SourceSpan,
}

struct IncompatibleEvidence {
    trait_name: StringId,
    declaration_span: Option<SourceSpan>,
}

/// The guarantees that conformances add to each selected method, by method path.
///
/// A method has a row only when a requirement states a guarantee. A guarantee its own head also
/// states keeps the head's site when the two merge.
pub(crate) type ConformanceConstraints = FxHashMap<PathId, ConstraintObligations>;

/// Validate explicit conformance declarations and store indexed evidence facts.
///
/// WHAT: validates same-file nominal conformance evidence before matching trait requirements
/// against receiver methods in the declaring file. The caller is responsible for registering
/// compiler-owned builtin evidence first so that user attempts to override builtin evidence
/// and user evidence that conflicts with builtin evidence for an incompatible trait are both
/// rejected here.
/// WHY: later dispatch phases need stable evidence indexes and must not rediscover conformance
/// headers or infer structural conformance from arbitrary matching methods.
///
/// Returns the guarantees the selected methods owe. Bodies have no HIR yet, so the caller adds
/// them to each method's own constraints and the ordinary boundary verifier proves them later.
pub(crate) fn validate_trait_evidence(
    input: ValidateTraitEvidenceInput<'_>,
    evidence_environment: &mut TraitEvidenceEnvironment,
) -> TraitEvidenceValidationResult<ConformanceConstraints> {
    let mut conformance_constraints = ConformanceConstraints::default();
    let mut pending_evidence = Vec::new();
    let mut pending_canonical_spans: FxHashMap<(TypeId, TraitId), Option<SourceSpan>> =
        FxHashMap::default();

    for header in input.sorted_headers {
        let HeaderKind::TraitConformance { conformance } = &header.kind else {
            continue;
        };

        let conformance_source_file = *input
            .source_paths_by_source_id
            .get(&header.tokens.source())
            .expect("header body range has no prepared source-path identity");
        let visibility = input
            .binding_environment
            .visibility_for(&conformance_source_file)
            .map_err(|_| {
                invalid_conformance(
                    conformance.target.name,
                    conformance.traits.first().map(|trait_ref| trait_ref.name),
                    InvalidTraitConformanceReason::NonCanonicalTarget,
                    Some(conformance.target.span),
                    Vec::new(),
                )
            })?;
        let target_context = ResolveConformanceTargetContext {
            conformance_source_file: &conformance_source_file,
            visibility,
            nominal_type_ids_by_path: input.nominal_type_ids_by_path,
            nominal_source_by_path: input.nominal_source_by_path,
            type_environment: input.type_environment,
            string_table: input.string_table,
        };
        let target = resolve_conformance_target(&conformance.target, target_context).map_err(
            |mut diagnostic| {
                diagnostic.set_primary_span(Some(conformance.target.span));
                diagnostic
            },
        )?;

        for trait_ref in &conformance.traits {
            let trait_id = input.trait_environment.resolve_visible_trait(
                trait_ref.name,
                Some(trait_ref.span),
                visibility,
                input.string_table,
            )?;

            if let Some(existing_id) = evidence_environment.builtin_for(target.type_id, trait_id) {
                let previous_span = evidence_environment
                    .get(existing_id)
                    .and_then(|definition| definition.declaration_span);

                let diagnostic = invalid_conformance(
                    conformance.target.name,
                    Some(trait_ref.name),
                    InvalidTraitConformanceReason::BuiltinEvidenceOverride,
                    Some(trait_ref.span),
                    previous_declaration_label(previous_span),
                );
                return Err(diagnostic);
            }

            let key = (target.type_id, trait_id);
            if let Some(previous_span) = pending_canonical_spans.get(&key).copied() {
                let diagnostic = invalid_conformance(
                    conformance.target.name,
                    Some(trait_ref.name),
                    InvalidTraitConformanceReason::DuplicateCanonicalEvidence,
                    Some(trait_ref.span),
                    previous_declaration_label(previous_span),
                );
                return Err(diagnostic);
            }

            if let Some(incompatible) = find_incompatible_evidence(
                target.type_id,
                trait_id,
                evidence_environment,
                &pending_evidence,
                input.trait_environment,
            ) {
                let diagnostic = invalid_conformance(
                    conformance.target.name,
                    Some(trait_ref.name),
                    InvalidTraitConformanceReason::IncompatibleTraitEvidence {
                        incompatible_trait_name: incompatible.trait_name,
                    },
                    Some(trait_ref.span),
                    previous_declaration_label(incompatible.declaration_span),
                );
                return Err(diagnostic);
            }
            pending_canonical_spans.insert(key, Some(conformance.target.span));

            pending_evidence.push(PendingConformanceEvidence {
                target: target.clone(),
                target_name: conformance.target.name,
                trait_id,
                trait_name: trait_ref.name,
                source_file: conformance_source_file,
                declaration_span: Some(conformance.target.span),
                trait_span: trait_ref.span,
            });
        }
    }

    for pending in pending_evidence {
        let Some(trait_definition) = input.trait_environment.get(pending.trait_id) else {
            return Err(generics_traits_api::unknown_trait(
                pending.trait_name,
                Some(pending.trait_span),
            ));
        };

        let mut requirement_context = RequirementValidationContext {
            receiver_methods: input.receiver_methods,
            type_environment: input.type_environment,
            target_name: pending.target_name,
            trait_name: pending.trait_name,
            conformance_span: pending.declaration_span,
            trait_span: pending.trait_span,
            conformance_constraints: &mut conformance_constraints,
        };
        let requirement_methods = validate_requirements(
            trait_definition,
            &pending.target,
            &pending.source_file,
            &mut requirement_context,
        )?;

        let evidence = TraitEvidenceDefinition {
            id: TraitEvidenceId(0),
            kind: pending.target.evidence_kind,
            target_type_id: pending.target.type_id,
            trait_id: pending.trait_id,
            source_file: pending.source_file,
            declaration_span: pending.declaration_span,
            requirements: requirement_methods,
        };

        evidence_environment.insert_validated(evidence);
    }

    Ok(conformance_constraints)
}

fn find_incompatible_evidence(
    target_type_id: TypeId,
    trait_id: TraitId,
    evidence_environment: &TraitEvidenceEnvironment,
    pending_evidence: &[PendingConformanceEvidence],
    trait_environment: &TraitEnvironment,
) -> Option<IncompatibleEvidence> {
    for pending in pending_evidence {
        if pending.target.type_id != target_type_id {
            continue;
        }
        if !trait_environment.traits_are_incompatible(pending.trait_id, trait_id) {
            continue;
        }

        return Some(IncompatibleEvidence {
            trait_name: pending.trait_name,
            declaration_span: pending.declaration_span,
        });
    }

    for definition in evidence_environment.builtins() {
        if definition.target_type_id != target_type_id {
            continue;
        }
        if !trait_environment.traits_are_incompatible(definition.trait_id, trait_id) {
            continue;
        }

        let trait_name = trait_environment
            .get(definition.trait_id)
            .map(|definition| definition.name)?;

        return Some(IncompatibleEvidence {
            trait_name,
            declaration_span: definition.declaration_span,
        });
    }

    None
}
