//! Per-occurrence resolved targets for expression-qualified references.
//!
//! WHAT: stores the declaration one authored `PATH SYMBOL` occurrence selects, keyed by the
//!       occurrence's `(SourceId, PathSyntaxId)`.
//! WHY: Stage 3 ordering and AST expression lowering consume the target binding proved, not the
//!      authored spelling. A qualified occurrence installs no file-local name, so this lookup
//!      lives beside file visibility instead of inside it and supplies no name-based surface.
//! MUST NOT: publish a namespace, mint a local alias, or re-resolve a selected name by text.

use crate::compiler_frontend::external_packages::ExternalSymbolId;
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::semantic_identity::OriginDeclarationId;
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathId;
use rustc_hash::FxHashMap;

/// One resolved qualified-reference target.
///
/// WHAT: distinguishes a module-local declaration path from an imported provider declaration and
///       an external package symbol.
/// WHY: AST lowers a module-local target through the ordinary declaration table, an imported
///      provider target through its stable origin plus the consumer-local path already used by
///      direct-selection binding, and an external target through the active registry. Frozen
///      bodies use the same shape with a canonical external symbol identity instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ResolvedQualifiedTarget<ExternalSymbol = ExternalSymbolId> {
    /// A declaration authored in this module; the AST declaration table owns this exact path.
    Source { declaration_path: PathId },
    /// A declaration supplied by a completed provider interface.
    Imported {
        origin: OriginDeclarationId,
        /// The consumer-local path direct-selection binding uses for this imported declaration.
        local_path: PathId,
    },
    /// A symbol supplied by a registered external package provider.
    External { symbol_id: ExternalSymbol },
}

impl<ExternalSymbol> ResolvedQualifiedTarget<ExternalSymbol> {
    /// The declaration path this module's tables use for the target. An external symbol has none.
    pub(crate) fn declaration_path(&self) -> Option<PathId> {
        match self {
            Self::Source { declaration_path } => Some(*declaration_path),
            Self::Imported { local_path, .. } => Some(*local_path),
            Self::External { .. } => None,
        }
    }

    /// Remap every consumer-local path identity after a path-fork merge.
    ///
    /// A source target names its declaration and an imported target names the consumer-local
    /// path direct-selection binding uses; both live in the merged path domain. External targets
    /// live in a separate identity domain.
    pub(crate) fn remap_path_ids(
        &mut self,
        remap: &crate::compiler_frontend::symbols::path_interner::PathIdRemap,
    ) {
        match self {
            Self::Source { declaration_path } => {
                *declaration_path = remap.get(*declaration_path);
            }
            Self::Imported { local_path, .. } => {
                *local_path = remap.get(*local_path);
            }
            Self::External { .. } => {}
        }
    }
}

/// One occurrence's resolved target and the authored span it must report diagnostics at.
#[derive(Clone, Debug)]
pub(crate) struct ResolvedQualifiedReference<ExternalSymbol = ExternalSymbolId> {
    pub(crate) target: ResolvedQualifiedTarget<ExternalSymbol>,
    pub(crate) selected_span: SourceSpan,
}

impl<ExternalSymbol> ResolvedQualifiedReference<ExternalSymbol> {
    /// Translate external identities across a registry boundary without rebinding source targets.
    pub(crate) fn try_map_external_symbol<TargetSymbol, Error>(
        &self,
        map: impl FnOnce(&ExternalSymbol) -> Result<TargetSymbol, Error>,
    ) -> Result<ResolvedQualifiedReference<TargetSymbol>, Error> {
        let target = match &self.target {
            ResolvedQualifiedTarget::Source { declaration_path } => {
                ResolvedQualifiedTarget::Source {
                    declaration_path: *declaration_path,
                }
            }
            ResolvedQualifiedTarget::Imported { origin, local_path } => {
                ResolvedQualifiedTarget::Imported {
                    origin: origin.clone(),
                    local_path: *local_path,
                }
            }
            ResolvedQualifiedTarget::External { symbol_id } => ResolvedQualifiedTarget::External {
                symbol_id: map(symbol_id)?,
            },
        };
        Ok(ResolvedQualifiedReference {
            target,
            selected_span: self.selected_span,
        })
    }
}

/// Per-module qualified-reference lookup keyed by owning source and authored path row.
///
/// WHY: path rows are source-local, so the owning `SourceId` disambiguates handles from different
/// prepared files without remapping; both identities survive the preparation rebinding boundary.
pub(crate) type QualifiedReferenceTargets =
    FxHashMap<(SourceId, PathSyntaxId), ResolvedQualifiedReference>;
