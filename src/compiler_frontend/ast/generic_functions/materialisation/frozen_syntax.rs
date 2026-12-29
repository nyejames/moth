//! Frozen generic body ownership and donor file-reference capture.
//!
//! Persistent generic syntax keeps the canonical declaring-source owner and checked body view.
//! Stage 0 file-reference facts cross the source-preparation lifetime independently. Generic
//! parsers consume checked ranges and sequences from the retained canonical owner.

use super::super::{GenericFunctionBody, MaterialisedDonorContext};
use crate::compiler_frontend::ast::generic_functions::construction_facts::GenericConstructionFacts;
use crate::compiler_frontend::ast::module_ast::scope_context::{
    Stage0FileReference, Stage0ResolutionFacts,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::{CompilerStage, PreparedFailure};
use crate::compiler_frontend::external_packages::{
    CanonicalBindingSymbolIdentity, ExternalPackageRegistry,
};
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::compiler_frontend::headers::binding_environment::{
    QualifiedReferenceTargets, ResolvedQualifiedReference,
};
use crate::compiler_frontend::paths::file_references::{
    ResolvedFileReference, ResolvedFileReferenceOutcome, ResolvedFileReferenceTable,
};
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceId};
use crate::compiler_frontend::symbols::path_interner::{
    PathId, PathIdRemap, PathInternerFork, PathTable,
};
use crate::compiler_frontend::symbols::string_interning::{FrozenStringTable, StringTable};
use crate::compiler_frontend::tokenizer::tokens::{SourceTokens, TokenRange, TokenSequenceId};
use std::sync::Arc;

/// Shared donor string identity for one declaring source/module domain.
///
/// WHAT: owns one frozen snapshot of the declaring domain's string table behind a shared
///       owner. Every source-body capture in the domain clones this `Arc` instead of cloning
///       and freezing the live table per body.
/// WHY: retained token payloads interpret `StringId`s through the exact table that issued
///      them. Freezing once per domain preserves that domain while keeping retained storage
///      proportional to the domain, not to template count. The shared owner is drop-safe:
///      retained bodies keep the allocation alive after the live preparation tables drop.
///      A body that retained its own donor identity pair keeps that pair and never uses this
///      owner.
#[derive(Clone, Debug)]
pub(crate) struct SharedDonorIdentity {
    strings: Arc<FrozenStringTable>,
}

impl SharedDonorIdentity {
    pub(crate) fn freeze(table: &StringTable) -> Self {
        Self {
            strings: Arc::new(table.freeze_snapshot()),
        }
    }

    /// Borrow the shared frozen strings issued by the declaring domain.
    pub(crate) fn strings(&self) -> &Arc<FrozenStringTable> {
        &self.strings
    }
}
/// Durable generic body syntax.
///
/// The owner/range pair is the only retained syntax payload: every lane shares the canonical
/// `SourceTokens` allocation published with its prepared source. Source bodies share one
/// declaring-domain frozen string owner created once per `freeze()` or request capture; donor
/// bodies retain the exact identity tables that issued their payloads. File-reference rows remain
/// stable semantic facts for generated value resolution.
pub(super) struct StableBodySyntax {
    pub(super) declaration_path: PathId,
    pub(super) donor_file_id: SourceId,
    pub(super) frozen_identity_handle: FrozenIdentityHandle,
    pub(super) source_owner: StableBodyOwner,
    pub(super) token_range: TokenRange,
    pub(super) token_sequence: Option<TokenSequenceId>,
    pub(super) source_path_table: Option<Arc<PathTable>>,
    /// Shared declaring-domain donor strings for source bodies; the exact retained donor
    /// strings for a donor body. `(Some, None)` is rejected at the materialisation boundary.
    pub(super) source_string_table: Option<Arc<FrozenStringTable>>,
    pub(super) construction_facts: Option<Arc<GenericConstructionFacts>>,
    /// File references captured with their folded content, shared by every materialisation.
    pub(super) resolution_facts: Arc<Stage0ResolutionFacts>,
    /// Qualified-reference targets keyed by authored path row in source order. External
    /// selections carry canonical identities rather than IDs issued by the donor registry.
    pub(super) qualified_references: Box<[(PathSyntaxId, StableQualifiedReference)]>,
}

pub(super) type StableQualifiedReference =
    ResolvedQualifiedReference<CanonicalBindingSymbolIdentity>;

impl Clone for StableBodySyntax {
    fn clone(&self) -> Self {
        let source_owner = self.source_owner.clone();
        #[cfg(feature = "data_layout_memory_probe")]
        crate::compiler_frontend::instrumentation::record_generic_source_tokens(
            &source_owner.source_tokens,
        );
        Self {
            declaration_path: self.declaration_path,
            donor_file_id: self.donor_file_id,
            frozen_identity_handle: self.frozen_identity_handle.clone(),
            source_owner,
            token_range: self.token_range,
            token_sequence: self.token_sequence,
            source_path_table: self.source_path_table.clone(),
            source_string_table: self.source_string_table.clone(),
            construction_facts: self.construction_facts.clone(),
            resolution_facts: Arc::clone(&self.resolution_facts),
            qualified_references: self.qualified_references.clone(),
        }
    }
}

impl Drop for StableBodySyntax {
    fn drop(&mut self) {
        #[cfg(feature = "data_layout_memory_probe")]
        crate::compiler_frontend::instrumentation::release_generic_source_tokens(
            &self.source_owner.source_tokens,
        );
    }
}

/// Replace the donor-local parts of one settled file reference with portable facts.
fn capture_file_reference(
    reference: Stage0FileReference<'_>,
    content_value_at_path: &impl Fn(&PathId) -> Result<PublicFoldedValue, PreparedFailure>,
) -> Result<ResolvedFileReference<PublicFoldedValue>, PreparedFailure> {
    let (reference, source_files) = match reference {
        Stage0FileReference::Ordinary {
            reference,
            source_files,
        } => (reference, source_files),
        Stage0FileReference::Frozen(reference) => return Ok(reference.clone()),
    };
    let mut outcome = reference.outcome.clone().try_map_content(|source| {
        let source = source_files.get(source).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "content file reference target was absent from the source identity table",
            )
        })?;
        content_value_at_path(&source.logical_path)
    })?;
    match &mut outcome {
        ResolvedFileReferenceOutcome::Files(members) => {
            // The stable origin is enough in a requester, whose registry has other source IDs.
            for member in members {
                member.resource = None;
            }
        }
        ResolvedFileReferenceOutcome::Diagnostic(_) => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "persistent generic body retained a diagnosed file reference; generic body validation must report it before capture",
            )
            .into());
        }
        ResolvedFileReferenceOutcome::NoPhysicalTarget => {}
    }
    Ok(ResolvedFileReference {
        source_file: reference.source_file,
        path_syntax: reference.path_syntax,
        class: reference.class,
        outcome,
    })
}

/// Canonical owner retained by durable generic body syntax.
///
/// Every retained body shares its declaring module's immutable `SourceTokens` allocation.
#[derive(Clone, Debug)]
pub(super) struct StableBodyOwner {
    pub(super) source_tokens: Arc<SourceTokens>,
}
impl StableBodySyntax {
    #[cfg(test)]
    pub(super) fn canonical_donor_file_id(&self) -> SourceId {
        self.donor_file_id
    }
}

/// Materialised body payload passed to generated AST construction.
pub(super) struct MaterialisedBody {
    pub(super) source_owner: StableBodyOwner,
    pub(super) token_range: TokenRange,
    pub(super) token_sequence: Option<TokenSequenceId>,
    pub(super) declaration_path: PathId,
    pub(super) resolution_facts: Arc<Stage0ResolutionFacts>,
    pub(super) frozen_identity_handle: FrozenIdentityHandle,
    pub(super) source_path_table: Option<Arc<PathTable>>,
    pub(super) source_string_table: Option<Arc<FrozenStringTable>>,
    pub(super) construction_facts: Option<Arc<GenericConstructionFacts>>,
}

impl MaterialisedBody {
    #[cfg(test)]
    pub(super) fn donor_file_id(&self) -> SourceId {
        self.source_owner.source_tokens.source()
    }

    pub(super) fn into_generic_body(self) -> Result<GenericFunctionBody, InfrastructureFailure> {
        GenericFunctionBody::materialised(
            self.source_owner.source_tokens,
            self.token_range,
            self.token_sequence,
            self.declaration_path,
            MaterialisedDonorContext {
                resolution_facts: self.resolution_facts,
                frozen_identity_handle: self.frozen_identity_handle,
                source_path_table: self.source_path_table,
                source_string_table: self.source_string_table,
                construction_facts: self.construction_facts,
            },
        )
    }
}

impl std::fmt::Debug for MaterialisedBody {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MaterialisedBody")
            .field("donor_file_id", &self.source_owner.source_tokens.source())
            .field("token_range", &self.token_range)
            .field("token_sequence", &self.token_sequence)
            .finish_non_exhaustive()
    }
}

/// Metadata captured beside one generic body's syntax.
///
/// WHAT: qualified-reference targets, Stage 0 facts and the donor identity handle needed to
///       interpret the retained token owner.
/// WHY: they travel together through every capture call and keep the syntax-owning arguments
///      separate from the metadata that is not derived from the token range itself.
pub(super) struct StableBodyCaptureFacts<'a> {
    pub(super) qualified_references: Vec<(PathSyntaxId, StableQualifiedReference)>,
    pub(super) stage0_resolution_facts: Option<&'a Stage0ResolutionFacts>,
    pub(super) frozen_identity_handle: FrozenIdentityHandle,
}

impl StableBodySyntax {
    pub(super) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.declaration_path = remap.get(self.declaration_path);
        for (_, reference) in &mut self.qualified_references {
            reference.target.remap_path_ids(remap);
        }
    }

    pub(super) fn capture(
        body: &GenericFunctionBody,
        source_file: PathId,
        path_fork: &PathInternerFork,
        donor_identity: Option<&SharedDonorIdentity>,
        facts: StableBodyCaptureFacts<'_>,
        content_value_at_path: &impl Fn(&PathId) -> Result<PublicFoldedValue, PreparedFailure>,
    ) -> Result<Self, PreparedFailure> {
        let StableBodyCaptureFacts {
            qualified_references,
            stage0_resolution_facts,
            frozen_identity_handle,
        } = facts;
        if !path_fork.starts_with(body.declaration_path(), source_file) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "frozen generic body declaration path is outside its owning source file",
            )
            .into());
        }
        let donor_file_id = body.donor_source_id();
        let (canonical_owner, token_range, token_sequence) = body.canonical_view();
        let source_owner = StableBodyOwner {
            source_tokens: Arc::clone(canonical_owner),
        };
        // Source and same-domain bodies share the declaring preparation's cached donor owner.
        // The cache freezes once per declaring preparation; every body in the domain clones the
        // same `Arc` instead of cloning and freezing the live table per body. Only a body that
        // retained its own donor tables keeps that exact pair. A retained string table without a
        // path table is canonical metadata; the reverse is rejected by the body constructor.
        let declaring_domain_strings = || {
            donor_identity
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "frozen generic source body has no declaring-domain donor identity",
                    )
                })
                .map(|identity| Arc::clone(identity.strings()))
        };
        let (source_path_table, source_string_table) = match body {
            GenericFunctionBody::Source { .. } => (None, Some(declaring_domain_strings()?)),
            GenericFunctionBody::Materialised {
                source_path_table,
                source_string_table,
                ..
            } => (
                source_path_table.clone(),
                match source_string_table {
                    Some(donor_strings) => Some(Arc::clone(donor_strings)),
                    None => Some(declaring_domain_strings()?),
                },
            ),
        };
        let path_syntax = source_owner.source_tokens.path_syntax_table()?;
        path_syntax.validate_structure()?;
        let mut cursor = crate::compiler_frontend::ast::generic_functions::templates::body_cursor(
            &source_owner.source_tokens,
            token_range,
            token_sequence,
            "generic body capture",
        )?;
        let mut seen_paths = rustc_hash::FxHashSet::default();
        let mut resolved_file_references = ResolvedFileReferenceTable::default();
        while let Some(token) = cursor.advance() {
            let is_eof = token.is_eof();
            if let Some(source_path_id) = token.path_syntax_id() {
                path_syntax.try_path_for_token(source_path_id, token.source_span())?;
                if seen_paths.insert(source_path_id) {
                    // Qualified occurrences do not carry a file-reference row. Their resolved
                    // target is retained separately and consumed by expression lowering.
                    if qualified_references
                        .iter()
                        .any(|(path_syntax, _)| *path_syntax == source_path_id)
                    {
                        continue;
                    }
                    let facts = stage0_resolution_facts.ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::GenericMaterialisation,
                            "persistent generic body has path syntax but no Stage 0 resolution facts",
                        )
                    })?;
                    let resolved = facts
                        .lookup(donor_file_id, source_path_id)
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(CompilerStage::GenericMaterialisation, format!(
                                "persistent generic body path handle {:?} had no matching Stage 0 resolved-reference row",
                                source_path_id
                            ))
                        })?;
                    resolved_file_references
                        .push(capture_file_reference(resolved, content_value_at_path)?)?;
                }
            }
            if is_eof {
                break;
            }
        }

        #[cfg(feature = "data_layout_memory_probe")]
        {
            crate::compiler_frontend::instrumentation::record_generic_source_tokens(
                &source_owner.source_tokens,
            );
            crate::compiler_frontend::instrumentation::record_donor_identity_tables(
                source_path_table.as_deref(),
                source_string_table.as_deref(),
            );
        }
        Ok(Self {
            declaration_path: body.declaration_path(),
            donor_file_id,
            frozen_identity_handle,
            source_owner,
            token_range: body.token_range(),
            token_sequence: body.token_sequence(),
            source_path_table,
            source_string_table,
            construction_facts: body.construction_facts().cloned(),
            resolution_facts: Arc::new(Stage0ResolutionFacts::FrozenGeneric(
                resolved_file_references,
            )),
            qualified_references: qualified_references.into_boxed_slice(),
        })
    }

    /// Rebind only when parsing this body, not while installing dormant nested templates.
    pub(super) fn qualified_targets(
        &self,
        external_package_registry: &ExternalPackageRegistry,
    ) -> Result<Arc<QualifiedReferenceTargets>, InfrastructureFailure> {
        let qualified_reference_targets = self
            .qualified_references
            .iter()
            .map(|(path_syntax, resolved)| {
                let resolved = resolved.try_map_external_symbol(|identity| {
                    external_package_registry
                        .resolve_canonical_symbol(identity)
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::GenericMaterialisation,
                                "Materialisation qualified external binding is absent from the active registry",
                            )
                        })
                })?;
                Ok(((self.donor_file_id, *path_syntax), resolved))
            })
            .collect::<Result<QualifiedReferenceTargets, InfrastructureFailure>>()?;
        Ok(Arc::new(qualified_reference_targets))
    }

    pub(super) fn materialise(
        &self,
        source_file: PathId,
        path_fork: &mut PathInternerFork,
    ) -> Result<MaterialisedBody, InfrastructureFailure> {
        // Validate the retained canonical owner before handing its range and sequence to a parser
        // consumer.
        crate::compiler_frontend::ast::generic_functions::templates::validate_source_owner(
            &self.source_owner.source_tokens,
            self.token_range,
            self.token_sequence,
            "frozen generic body materialisation",
        )?;
        if !path_fork.starts_with(self.declaration_path, source_file) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "frozen generic body declaration path is outside its materialised source file",
            ));
        }

        // The parser borrows the canonical donor range and installs the retained strings as
        // TokenPayloadOrigin, translating only payloads it consumes into requester tables. Those
        // strings are always the domain that issued the token payloads: a source body retains its
        // declaring module's snapshot, which can differ from the boundary-wide table installed on
        // the published context once earlier packages have merged into the shared boundary table.
        let source_path_table = self.source_path_table.clone();
        let source_string_table = self.source_string_table.clone();
        let source_owner = self.source_owner.clone();
        Ok(MaterialisedBody {
            source_owner,
            token_range: self.token_range,
            token_sequence: self.token_sequence,
            declaration_path: self.declaration_path,
            resolution_facts: Arc::clone(&self.resolution_facts),
            frozen_identity_handle: self.frozen_identity_handle.clone(),
            source_path_table,
            source_string_table,
            construction_facts: self.construction_facts.clone(),
        })
    }
}
