//! Header-stage data contracts.
//!
//! WHAT: shared structs/enums produced by header parsing and consumed by dependency sorting,
//! AST construction, and module symbol collection.
//! WHY: keeping these types separate from parser control flow makes the header-stage API obvious
//! and avoids making `parse_file_headers.rs` the dumping ground for every header concern.

use crate::compiler_frontend::arena::{HeaderStats, TokenStats};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::DependencyClauseKind;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::datatypes::generic_parameters::GenericParameterList;
use crate::compiler_frontend::datatypes::parsed::{ParsedCollectionCapacity, ParsedTypeRef};
use crate::compiler_frontend::declaration_syntax::build_config_contract::SourceBuildConfigContract;
use crate::compiler_frontend::declaration_syntax::custom_type::CustomTypeSyntax;
use crate::compiler_frontend::declaration_syntax::declaration_shell::DeclarationSyntax;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    FunctionReturnContractSyntax, FunctionSignatureSyntax, PendingSignatureDefault,
    SignatureDefaultTokens, SignatureMemberKind, SignatureMemberSyntax,
};
use crate::compiler_frontend::execution_constraints::RequiredConstraints;
use crate::compiler_frontend::headers::binding_environment::HeaderBindingEnvironment;
use crate::compiler_frontend::headers::dependency_clause_syntax::{
    DependencyAlias, RetainedDependencyPath,
};
use crate::compiler_frontend::headers::dependency_target::DependencyTargetKind;
use crate::compiler_frontend::headers::module_symbols::ModuleSymbols;
use crate::compiler_frontend::headers::qualified_references::QualifiedReferenceOccurrence;
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::module_metadata::DocumentationTarget;
use crate::compiler_frontend::paths::file_references::PreparedFileReferenceTable;
use crate::compiler_frontend::paths::path_syntax::{PathSyntaxId, PathSyntaxTable};
use crate::compiler_frontend::semantic_identity::{
    ExactPackageBuild, ModuleRootFiles, ModuleRootRole,
};
use crate::compiler_frontend::source::{ExtendedSpanBuilder, SourceId, SourceSpan};
use crate::compiler_frontend::style_directives::{
    PrefixAnnotation, PrefixAnnotationKind, PreparedEntryRun, PublicExportRouteOperand,
    SourceDirectiveKind, SourceDirectiveOperand, StyleDirectiveRegistry,
};
use crate::compiler_frontend::symbols::identity::DependencySelectionId;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathIdRemap, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringIdRemap, StringTable};
use crate::compiler_frontend::tokenizer::lexer::TokenizeFailure;
use crate::compiler_frontend::tokenizer::tokens::{SourceTokens, TokenRange, TokenSequenceId};
use crate::compiler_frontend::traits::syntax::{
    TraitDeclarationSyntax, TraitRequirementSyntaxKind,
};
use crate::compiler_frontend::utilities::token_scan::InitializerReference;
use rustc_hash::FxHashMap;
use std::collections::HashSet;
use std::fmt::Display;
use std::sync::Arc;

/// One canonical source-token owner.
///
/// WHAT: bundles the sole canonical `SourceTokens` allocation for a `SourceId`.
/// WHY: logical and filesystem source identities belong to `SourceDatabase`; retaining them beside
/// the token owner duplicated the authoritative source record.
#[derive(Clone, Debug)]
pub(crate) struct SourceTokenOwner {
    tokens: Arc<SourceTokens>,
}

impl SourceTokenOwner {
    pub(crate) fn new(tokens: Arc<SourceTokens>) -> Self {
        #[cfg(feature = "data_layout_memory_probe")]
        crate::compiler_frontend::instrumentation::record_source_tokens(&tokens);
        Self { tokens }
    }

    pub(crate) fn tokens(&self) -> &Arc<SourceTokens> {
        &self.tokens
    }

    pub(crate) fn tokens_ref(&self) -> &SourceTokens {
        &self.tokens
    }

    /// Source identity carried by the canonical token store.
    pub(crate) fn source_id(&self) -> SourceId {
        self.tokens.source()
    }

    pub(crate) fn len(&self) -> usize {
        self.tokens.len()
    }

    pub(crate) fn token_stats(&self) -> TokenStats {
        self.tokens.token_stats()
    }

    pub(crate) fn full_range(&self) -> Result<TokenRange, InfrastructureFailure> {
        self.tokens.full_range().map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("canonical source token range could not be constructed: {error:?}"),
            )
        })
    }

    pub(crate) fn cursor(
        &self,
        range: TokenRange,
    ) -> Result<crate::compiler_frontend::tokenizer::tokens::TokenCursor<'_>, InfrastructureFailure>
    {
        self.tokens.cursor(range).map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("canonical source token cursor could not be constructed: {error:?}"),
            )
        })
    }

    pub(crate) fn try_register_token_sequence(
        &mut self,
        ranges: &[TokenRange],
    ) -> Result<TokenSequenceId, crate::compiler_frontend::tokenizer::tokens::TokenSequenceError>
    {
        let result = Arc::get_mut(&mut self.tokens)
            .ok_or(
                crate::compiler_frontend::tokenizer::tokens::TokenSequenceError::NoCanonicalOwner,
            )?
            .try_register_token_sequence(ranges);
        #[cfg(feature = "data_layout_memory_probe")]
        if result.is_ok() {
            crate::compiler_frontend::instrumentation::record_source_tokens(&self.tokens);
        }
        result
    }

    pub(crate) fn register_token_sequence(
        &mut self,
        ranges: &[TokenRange],
    ) -> Result<TokenSequenceId, InfrastructureFailure> {
        self.try_register_token_sequence(ranges).map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("source token sequence registration failed: {error:?}"),
            )
        })
    }

    pub(crate) fn freeze_token_sequences(&mut self) -> Result<(), InfrastructureFailure> {
        let canonical = Arc::get_mut(&mut self.tokens).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "source token owner was shared before the entry sequence was final",
            )
        })?;
        canonical.freeze_token_sequences();
        Ok(())
    }

    pub(crate) fn into_tokens(self) -> Arc<SourceTokens> {
        self.tokens
    }
}

/// One canonical token owner per tokenized `SourceId`.
pub(crate) type SourceTokenOwners = FxHashMap<SourceId, SourceTokenOwner>;

/// Provider-independent retained header syntax produced before provider interfaces exist.
///
/// WHAT: aggregates per-file declaration shells, dependency shells, order-independent local/module
/// symbol facts, root-activity/fragment metadata, and token/header statistics from all prepared
/// files in one module.
/// WHY: syntax preparation is the only phase that reads token streams and discovers module-wide
/// top-level declaration syntax. It must complete before provider interfaces are available so the
/// build system can schedule binding later without retokenizing or reparsing source.
///
/// `module_symbols` carries all order-independent top-level symbol metadata collected during
/// header parsing. `declarations` inside it is empty until dependency sorting completes.
pub struct PreparedHeaderSyntax {
    pub headers: Vec<Header>,
    /// One canonical source owner per tokenized `SourceId`.
    ///
    /// Each owner bundles the sole canonical `SourceTokens` allocation published by the lexer.
    /// Logical source paths remain in module symbol metadata and filesystem identities remain in
    /// `SourceDatabase`; neither is reconstructed from retained token ranges.
    pub(crate) source_token_owners: SourceTokenOwners,
    /// Provider-independent source `$config` contracts, normalized from marked top-level constant
    /// shells before any provider binding or AST expression resolution.
    ///
    /// These shells intentionally do not belong to `ModuleSymbols`, public exports, dependency
    /// clauses/edges, or local ordering hints. Their authored constant shells remain in `headers`
    /// so the later config barrier can consume one retained source identity.
    pub source_build_config_contracts: Vec<SourceBuildConfigContract>,
    pub top_level_const_fragments: Vec<TopLevelConstFragment>,
    /// Documentation of every file and top-level declaration, in file and source order.
    pub(crate) documents: Vec<RetainedDocument>,
    /// Number of top-level runtime templates in the active module root.
    ///
    /// WHY: only the active module root produces runtime slots; header parsing is the single authoritative
    /// counter so builders do not need to re-scan HIR for `PushRuntimeFragment` statements.
    pub entry_runtime_fragment_count: usize,
    /// Number of top-level const fragments in the active module root.
    pub const_fragment_count: usize,
    /// Aggregate cheap token classification for this module.
    ///
    /// WHAT: the sum of per-file `TokenStats` gathered during tokenization.
    /// WHY: provides a policy-only seed for arena capacity heuristics without re-tokenizing.
    pub token_stats: TokenStats,
    /// Aggregate cheap header classification for this module.
    ///
    /// WHAT: counts of declaration headers, their generic parameters, signature members,
    ///       choice variants, and dependency edges.
    /// WHY: provides a policy-only seed for arena capacity heuristics.
    pub header_stats: HeaderStats,
    /// Header-owned module symbol package with order-independent symbol facts.
    ///
    /// WHY: top-level symbol discovery is owned by the header preparation phase; binding
    /// mutates this with public-surface entries, then dependency sorting and AST construction
    /// consume it without a separate manifest-building step.
    pub module_symbols: ModuleSymbols,
}

/// Bound module headers produced by consuming `PreparedHeaderSyntax` through interface binding.
///
/// WHAT: owns the completed public-surface/header binding environment and dependency facts required by
/// dependency sorting and AST. Produced only by `bind_module_headers`, which resolves retained
/// dependency shells against immutable provider interfaces, canonicalizes dependency edges, and
/// completes constant initializer dependencies.
/// WHY: binding does not retokenize source or reparse declaration syntax — it consumes the
/// retained `PreparedHeaderSyntax` and adds the provider-dependent facts that cannot be known
/// before the provider graph has compiled.
pub struct BoundModuleHeaders {
    pub headers: Vec<Header>,
    /// The same one-owner canonical sources carried through provider binding for AST body adapters.
    pub(crate) source_token_owners: SourceTokenOwners,
    /// Provider-independent source `$config` contracts retained through binding for the
    /// module-local static-value projection in AST construction.
    pub source_build_config_contracts: Vec<SourceBuildConfigContract>,
    pub top_level_const_fragments: Vec<TopLevelConstFragment>,
    /// Documentation of every file and top-level declaration, in file and source order.
    pub(crate) documents: Vec<RetainedDocument>,
    pub entry_runtime_fragment_count: usize,
    pub const_fragment_count: usize,
    pub token_stats: TokenStats,
    pub header_stats: HeaderStats,
    pub module_symbols: ModuleSymbols,
    /// Header-built per-file binding visibility environment.
    ///
    /// WHY: dependency binding and visibility construction is owned by the header binding phase;
    /// AST consumes this directly without rebuilding bindings or rediscovering visibility.
    pub binding_environment: HeaderBindingEnvironment,
}

/// Placement metadata for one compile-time top-level template in the active module root.
///
/// WHAT: records where a const fragment should be inserted relative to runtime fragments
/// in the final merged output.
/// WHY: only const fragments carry insertion metadata; runtime fragments are returned by
/// `start()` in source order and need no separate metadata.
#[derive(Clone, Debug)]
pub struct TopLevelConstFragment {
    /// Number of runtime fragments seen before this const fragment in source order.
    /// Used by the builder to insert the const string at the correct position.
    pub runtime_insertion_index: usize,
    pub header_path: PathId,
    /// Exact authored source span of this const fragment.
    pub span: SourceSpan,
    /// The key of the fragment head's own `in` item.
    pub root_insert: Option<DirectRootInsert>,
}

/// Documentation of one file or top-level declaration, waiting for its fold.
///
/// WHAT: the authored template and what it describes.
/// WHY: documentation describes its target and is never a prerequisite of it. Keeping it apart
///      from the headers lets every document fold after them, so it can't order a declaration.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RetainedDocument {
    pub(crate) template: TokenRange,
    pub(crate) target: DocumentationTarget,
}

impl RetainedDocument {
    fn rebind_source_identity(
        &mut self,
        final_file_id: SourceId,
        provisional_source_file: PathId,
        logical_path: PathId,
        path_fork: &mut PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        self.template = self.template.rebind_source(final_file_id);
        let (DocumentationTarget::Declaration(path) | DocumentationTarget::File(path)) =
            &mut self.target;
        *path = rebind_required_path(*path, provisional_source_file, logical_path, path_fork)?;
        Ok(())
    }
}

/// The authored key of a top-level `[in name ...]`.
#[derive(Clone, Copy, Debug)]
pub struct DirectRootInsert {
    pub name: StringId,
    pub span: SourceSpan,
}

/// Optional settings that affect module header parsing.
///
/// WHAT: carries Stage 0's role-keyed root source inventory, the one explicit standalone
///       selection used by synthetic, check-only and template preparation, and the roles of
///       module roots reached by a flattened synthetic unit.
/// WHY: a file's role is decided by membership in a Stage 0 root inventory, never by re-deriving a
///      special-file name or by comparing canonical paths. Standalone callers have no structural
///      module inventory, so they name their selected source and, when their call follows module
///      dependencies into other directories, the reached roots Stage 0 already classified.
#[derive(Clone, Copy, Default)]
pub struct HeaderParseOptions<'reached> {
    /// The structural module's present root sources, keyed by their authored root role.
    pub root_file_ids: ModuleRootFiles<SourceId>,
    /// The single source selected for a standalone/synthetic/check-only unit, with its role.
    ///
    /// `None` for Stage 0 directory modules, whose roots are already in `root_file_ids`.
    pub selected_file: Option<(SourceId, FileRole)>,
    /// Module roots reached in a flattened synthetic source set, with the header role each one
    /// takes except the explicit standalone selection.
    ///
    /// Empty for Stage 0 directory modules, which never flatten another module's roots into their
    /// own source set.
    pub reached_root_roles: &'reached [(SourceId, FileRole)],
}

#[allow(
    clippy::large_enum_variant,
    reason = "keeping declaration shells inline avoids an allocation for every constant header"
)]
#[derive(Clone, Debug)]
pub enum HeaderKind {
    Function {
        generic_parameters: GenericParameterList,
        signature: FunctionSignatureSyntax,
    },
    Constant {
        declaration: DeclarationSyntax,
    },
    Custom {
        generic_parameters: GenericParameterList,
        members: CustomTypeSyntax,
    },
    TypeAlias {
        target: ParsedTypeRef,
    },

    ConstTemplate {
        control_references: Vec<InitializerReference>,
    },

    /// The active-root start function for non-header top-level statements.
    ///
    /// WHAT: captures top-level executable statements that are not declarations.
    /// WHY: only the active module root produces a start function. Ordinary source files with
    /// non-trivial top-level executable code are rejected as a rule error; an API-only or reached
    /// foreign root discards its root body before this output is assembled.
    /// Start functions are build-system-only; they are not dependency-bindable or callable from modules.
    StartFunction {
        runs: Vec<PreparedEntryRun>,
    },

    /// Trait declaration: `TRAIT = { requirements }`
    ///
    /// WHAT: parse-only shell for a trait declaration discovered at the header stage.
    /// WHY: trait declarations are top-level declarations that participate in normal
    ///      module symbol collection; semantic resolution happens during AST environment
    ///      construction.
    Trait {
        declaration: TraitDeclarationSyntax,
    },
}

impl HeaderKind {
    pub(crate) fn visit_member_lists<E>(
        &self,
        mut visit: impl FnMut(&[SignatureMemberSyntax]) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Function { signature, .. } => visit(&signature.parameters)?,
            Self::Custom { members, .. } => {
                visit(&members.fields)?;
                for variant in &members.variants {
                    visit(&variant.fields)?;
                }
            }
            Self::Trait { declaration } => {
                for signature in declaration
                    .requirements
                    .iter()
                    .filter_map(|member| member.method())
                {
                    visit(&signature.parameters)?;
                }
            }
            Self::Constant { .. }
            | Self::TypeAlias { .. }
            | Self::ConstTemplate { .. }
            | Self::StartFunction { .. } => {}
        }
        Ok(())
    }

    pub(super) fn visit_member_lists_mut<E>(
        &mut self,
        mut visit: impl FnMut(&mut [SignatureMemberSyntax]) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Function { signature, .. } => visit(&mut signature.parameters)?,
            Self::Custom { members, .. } => {
                visit(&mut members.fields)?;
                for variant in &mut members.variants {
                    visit(&mut variant.fields)?;
                }
            }
            Self::Trait { declaration } => {
                for requirement in &mut declaration.requirements {
                    if let TraitRequirementSyntaxKind::Method(signature) = &mut requirement.kind {
                        visit(&mut signature.parameters)?;
                    }
                }
            }
            Self::Constant { .. }
            | Self::TypeAlias { .. }
            | Self::ConstTemplate { .. }
            | Self::StartFunction { .. } => {}
        }
        Ok(())
    }
}

/// Explicit export mode for a parsed header or file dependency.
///
/// WHAT: distinguishes private source-file items from public module-root API surface and retains
///       the optional facade-relative public route the author supplied.
/// WHY: module-root files use `$export` to mark public declarations and direct-selection
///      re-exports. All other files keep every declaration as `Private`. Combining the route with
///      the public state removes the impossible "private with a route" representation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderExportMode {
    /// Private to the source file or depending file.
    Private,
    /// Public module API entry exposed through a module-root file.
    ///
    /// The route is a namespace suffix under the declaring facade and is never a dependency or
    /// source-file path.
    Public {
        route: Option<PublicExportRouteOperand>,
    },
}

impl HeaderExportMode {
    pub fn is_public(&self) -> bool {
        matches!(self, HeaderExportMode::Public { .. })
    }

    /// The authored public route, or `None` for a private item or a root-level public export.
    pub fn route(&self) -> Option<PublicExportRouteOperand> {
        match self {
            HeaderExportMode::Private => None,
            HeaderExportMode::Public { route } => *route,
        }
    }

    /// Remap the route's facade-relative path identity after a path-fork merge.
    pub fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        if let HeaderExportMode::Public { route: Some(route) } = self {
            route.path = remap.get(route.path);
        }
    }

    /// Rebind the route's authored span into the finalised source identity.
    pub fn rebind_source_identity(&mut self, file_id: SourceId) {
        if let HeaderExportMode::Public { route: Some(route) } = self {
            route.span = SourceSpan::new(file_id, route.span.local());
        }
    }
}

/// Provenance for one conservative declaration-ordering hint.
///
/// WHAT: distinguishes a same-file path from a provider dependency spelling, a qualified type
/// namespace spelling, and another file's generated content constant.
/// WHY: final source rebinding must reject missing prefixes for same-file paths while preserving
/// the other spellings exactly for their distinct binding-time canonicalization paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LocalDeclarationOrderingHintOrigin {
    SourceOwned,
    ProviderSpelling,
    /// A namespace-qualified type spelling resolved directly through bound namespace visibility.
    QualifiedTypeSpelling,
    /// A resolved expression-qualified reference target.
    ///
    /// WHAT: binding already resolved the authored `PATH SYMBOL` occurrence to a canonical
    ///       module-local declaration path or an imported provider interface path.
    /// WHY: the hint is a proven target, not a spelling, so canonicalization must preserve it and
    ///      Stage 3 must classify imported targets through the existing provider edge path.
    QualifiedReference,
    /// A content source's synthetic `content` constant.
    ///
    /// WHAT: the path targets `<content source>/content` of another prepared file, recorded from a
    ///       content-class file-value path in a declaration shell.
    /// WHY: the target is not prefixed by the referencing file, so source-identity rebinding must
    ///       leave it unchanged and canonicalization must not classify it through dependency
    ///       clauses, which never spell content paths.
    ContentSource,
}

/// A required declaration or default and the authored occurrence that demands it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RequiredDependency {
    pub path: PathId,
    pub site: Option<SourceSpan>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum OrderingFact {
    TypeValue,
    ConstBody,
    ParameterDefault(PathId),
    FieldDefault(PathId),
}

/// A conservative declaration-shell ordering fact retained before provider binding.
///
/// WHAT: one referenced path captured from a declaration shell's type surface, constant
/// initializer, or shell value expression, recorded in the spelling seen during syntax
/// preparation. It is not an already-proven graph edge.
/// WHY: Stage 2 retains these hints without knowing which providers are source graph participants
/// versus virtual or provider bindings. Stage 3 alone resolves retained local hints into
/// sortable graph edges after binding has canonicalized or dropped provider-spelled hints.
/// MUST NOT: carry alias, export, or provider classification; that metadata stays on
/// `RetainedDependencyClause` and `RetainedDependencyPath`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LocalDeclarationOrderingHint {
    /// The conservative referenced path: a provider spelling, a same-file spelling, or a content
    /// source's `content` constant path.
    path: PathId,
    origin: LocalDeclarationOrderingHintOrigin,
    /// The authored occurrence's path-row handle for content-source hints.
    occurrence: Option<PathSyntaxId>,
    /// The exact authored span of the occurrence, when available.
    occurrence_span: Option<SourceSpan>,
    fact: OrderingFact,
}

impl LocalDeclarationOrderingHint {
    /// Record a same-file path that must move with final source identity.
    pub fn source_owned(path: PathId) -> Self {
        Self {
            path,
            origin: LocalDeclarationOrderingHintOrigin::SourceOwned,
            occurrence: None,
            occurrence_span: None,
            fact: OrderingFact::TypeValue,
        }
    }

    /// Record a provider spelling that deliberately has no dependency on this source prefix.
    pub fn provider_spelling(path: PathId) -> Self {
        Self {
            path,
            origin: LocalDeclarationOrderingHintOrigin::ProviderSpelling,
            occurrence: None,
            occurrence_span: None,
            fact: OrderingFact::TypeValue,
        }
    }

    /// Record a namespace-qualified type spelling for direct visibility resolution.
    pub fn qualified_type_spelling(path: PathId) -> Self {
        Self {
            path,
            origin: LocalDeclarationOrderingHintOrigin::QualifiedTypeSpelling,
            occurrence: None,
            occurrence_span: None,
            fact: OrderingFact::TypeValue,
        }
    }

    /// Record an ordering fact against a content source's synthetic `content` constant.
    pub fn content_source(path: PathId, occurrence: PathSyntaxId) -> Self {
        Self {
            path,
            origin: LocalDeclarationOrderingHintOrigin::ContentSource,
            occurrence: Some(occurrence),
            occurrence_span: None,
            fact: OrderingFact::TypeValue,
        }
    }

    /// Record one resolved expression-qualified reference target.
    ///
    /// WHAT: `path` is either a module-local declaration path or the imported provider path the
    ///       target map recorded; both are already canonical.
    /// WHY: Stage 3 must sort this occurrence without canonicalizing it through an authored
    ///      dependency spelling that the occurrence never installed.
    pub fn qualified_reference(path: PathId) -> Self {
        Self {
            path,
            origin: LocalDeclarationOrderingHintOrigin::QualifiedReference,
            occurrence: None,
            occurrence_span: None,
            fact: OrderingFact::TypeValue,
        }
    }

    /// Attach the exact authored span of a reference occurrence.
    pub fn with_occurrence_span(mut self, span: SourceSpan) -> Self {
        self.occurrence_span = Some(span);
        self
    }

    pub(crate) fn with_fact(mut self, fact: OrderingFact) -> Self {
        self.fact = fact;
        self
    }

    pub(crate) fn fact(&self) -> OrderingFact {
        self.fact
    }

    pub(crate) fn with_path(mut self, path: PathId) -> Self {
        self.path = path;
        self.origin = LocalDeclarationOrderingHintOrigin::SourceOwned;
        self
    }

    /// The authored occurrence handle for content-source hints; absent for other origins.
    pub fn occurrence(&self) -> Option<PathSyntaxId> {
        self.occurrence
    }

    /// The exact authored span of a reference occurrence.
    pub fn occurrence_span(&self) -> Option<SourceSpan> {
        self.occurrence_span
    }

    /// The conservative referenced path this hint records.
    pub fn path(&self) -> PathId {
        self.path
    }

    pub fn origin(&self) -> LocalDeclarationOrderingHintOrigin {
        self.origin
    }

    pub fn remap_string_ids(&mut self, _remap: &StringIdRemap) {}

    /// Remap the complete path identity after its path fork merges.
    pub fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.path = remap.get(self.path);
        self.fact = match self.fact {
            OrderingFact::ParameterDefault(slot) => OrderingFact::ParameterDefault(remap.get(slot)),
            OrderingFact::FieldDefault(slot) => OrderingFact::FieldDefault(remap.get(slot)),
            fact => fact,
        };
    }

    fn validate_required_source_prefix(
        &self,
        provisional_source_file: PathId,
        path_fork: &PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        if self.origin == LocalDeclarationOrderingHintOrigin::SourceOwned
            && !path_fork.starts_with(self.path, provisional_source_file)
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "source-owned retained path is missing its provisional source prefix",
            ));
        }
        Ok(())
    }

    fn rebind_source_identity(
        self,
        final_file_id: SourceId,
        provisional_source_file: PathId,
        logical_path: PathId,
        path_fork: &mut PathInternerFork,
    ) -> Result<Self, InfrastructureFailure> {
        let path = match self.origin {
            LocalDeclarationOrderingHintOrigin::SourceOwned => {
                rebind_required_path(self.path, provisional_source_file, logical_path, path_fork)?
            }
            LocalDeclarationOrderingHintOrigin::ProviderSpelling
            | LocalDeclarationOrderingHintOrigin::QualifiedTypeSpelling
            | LocalDeclarationOrderingHintOrigin::QualifiedReference
            | LocalDeclarationOrderingHintOrigin::ContentSource => self.path,
        };
        Ok(Self {
            path,
            origin: self.origin,
            fact: match self.fact {
                OrderingFact::ParameterDefault(slot) => OrderingFact::ParameterDefault(
                    rebind_required_path(slot, provisional_source_file, logical_path, path_fork)?,
                ),
                OrderingFact::FieldDefault(slot) => OrderingFact::FieldDefault(
                    rebind_required_path(slot, provisional_source_file, logical_path, path_fork)?,
                ),
                fact => fact,
            },
            occurrence: self.occurrence,
            occurrence_span: self
                .occurrence_span
                .map(|span| SourceSpan::new(final_file_id, span.local())),
        })
    }
}

fn rebind_required_path(
    path: PathId,
    old_prefix: PathId,
    new_prefix: PathId,
    path_fork: &mut PathInternerFork,
) -> Result<PathId, InfrastructureFailure> {
    if !path_fork.starts_with(path, old_prefix) {
        return Err(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "source-owned retained path is missing its provisional source prefix",
        ));
    }
    let mut scratch = Vec::new();
    path_fork.resolve_components(path, &mut scratch);
    let old_depth = path_fork.depth(old_prefix) as usize;
    let mut rebound = new_prefix;
    for component in scratch.iter().skip(old_depth) {
        rebound = path_fork
            .try_intern_child(rebound, *component)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "path table exhausted while rebinding source-owned path",
                )
            })?;
    }
    Ok(rebound)
}

/// Explicit payload produced by a source-kind adapter for a synthetic `content #String` header.
///
/// Plain Markdown carries its rendered HTML directly. Moth templates keep only the directive
/// identity here; their body syntax remains the checked `Header::tokens` range over the canonical
/// source token owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyntheticContentPayload {
    RenderedHtml(StringId),
    MothTemplate { markdown_directive: StringId },
}

impl SyntheticContentPayload {
    /// Remap adapter-owned interned strings into the merged module string table.
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        match self {
            Self::RenderedHtml(rendered_html) => *rendered_html = remap.get(*rendered_html),
            Self::MothTemplate { markdown_directive } => {
                *markdown_directive = remap.get(*markdown_directive);
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Header {
    pub kind: HeaderKind,
    /// The role of the source file that produced this header.
    ///
    /// WHAT: distinguishes active roots, reached foreign roots and ordinary source files.
    /// WHY: visibility and export decisions depend on file role and declaration kind,
    /// not file role alone.
    pub file_role: FileRole,
    /// Whether this header is part of the module public surface.
    ///
    /// WHAT: `Public` only for `$export`-marked items in a module root; `Private` everywhere
    /// else. A public item retains its optional facade-relative export route.
    /// WHY: dependency preparation builds module APIs from explicit public-surface metadata, not from
    /// file role alone.
    pub export_mode: HeaderExportMode,
    /// Conservative local declaration-ordering hints retained before provider binding.
    ///
    /// WHAT: referenced paths from this declaration shell's type surface, constant initializer,
    /// and shell value expressions, recorded in the provider, same-file, or content-constant
    /// spelling seen during syntax preparation. These are ordering hints, not already-proven
    /// graph edges.
    /// WHY: binding canonicalizes or drops dependency-spelled hints using bound visibility, then
    /// Stage 3 resolves retained local hints into sortable graph edges.
    pub local_ordering_hints: HashSet<LocalDeclarationOrderingHint>,
    /// Exact authored declaration-name span; synthetic headers use `None`.
    pub name_span: Option<SourceSpan>,
    /// Ordered source-directive annotations attached to this declaration.
    ///
    /// WHAT: source directives whose semantics apply after the target header is known. `$export`
    ///       is absent because `export_mode` owns its one route fact, and documentation because
    ///       [`RetainedDocument`] owns it.
    /// WHY: the header parser validates attachment once, so no later stage re-scans directive
    ///      tokens.
    pub source_directives: Vec<PrefixAnnotation>,
    /// Explicit source-kind adapter facts for generated `content #String` declarations.
    ///
    /// `None` means this header came from tokenized declaration syntax. A payload-only
    /// `RenderedHtml` header is the sole valid header without a canonical token owner.
    pub synthetic_content_payload: Option<SyntheticContentPayload>,

    // Contiguous retained body syntax is a source-qualified range. The source token owner lives
    // once in `PreparedHeaderSyntax::source_token_owners`.
    /// Source-owned retained declaration syntax.
    ///
    /// The range resolves through the canonical source-token owner. No header-owned token vector
    /// is retained.
    pub tokens: TokenRange,
    /// Complete declaration path carried by the canonical source owner.
    pub declaration_path: PathId,
    /// Source-owned segmented syntax for the implicit `start` body.
    ///
    /// The sequence ID resolves through the canonical source token owner. No header-owned token
    /// vector is retained.
    pub(crate) token_sequence: Option<TokenSequenceId>,
    /// Bare fixed-capacity constant references discovered in type annotations on this header.
    ///
    /// WHAT: value-namespace references from fixed-collection capacity annotations.
    /// WHY: dependency sorting must order referenced constants before the declaration that
    ///      uses them, even when the declaration itself is not a constant.
    pub capacity_references: Vec<InitializerReference>,
}
impl Display for Header {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Header kind: {:#?}", self.kind)
    }
}

impl TopLevelConstFragment {
    pub fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.header_path = remap.get(self.header_path);
    }

    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        if let Some(insert) = &mut self.root_insert {
            insert.name = remap.get(insert.name);
        }
    }

    fn validate_required_source_prefix(
        &self,
        provisional_source_file: PathId,
        path_fork: &PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        if !path_fork.starts_with(self.header_path, provisional_source_file) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "source-owned retained path is missing its provisional source prefix",
            ));
        }
        Ok(())
    }

    pub fn rebind_source_identity(
        &mut self,
        final_file_id: SourceId,
        provisional_source_file: PathId,
        logical_path: PathId,
        path_fork: &mut PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        self.header_path = rebind_required_path(
            self.header_path,
            provisional_source_file,
            logical_path,
            path_fork,
        )?;
        self.span = SourceSpan::new(final_file_id, self.span.local());
        if let Some(insert) = &mut self.root_insert {
            insert.span = SourceSpan::new(final_file_id, insert.span.local());
        }
        Ok(())
    }
}

impl RetainedDependencyClause {
    /// Remap every interned string owned by this dependency clause into the merged global string table.
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        self.dependency.remap_string_ids(remap);
        self.binding.remap_string_ids(remap);
    }

    /// Remap the dependency's complete path and any retained public export route after their
    /// path forks merge.
    pub fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.dependency.remap_path_ids(remap);
        self.export_mode.remap_path_ids(remap);
    }

    /// Commit the source identity after `FileFrontendPrepareOutput` has preflighted every
    /// required source-owned retained path.
    pub fn commit_source_rebinding(&mut self, file_id: SourceId) {
        self.dependency.commit_source_rebinding(file_id);
        self.binding.rebind_source_identity(file_id);
        self.export_mode.rebind_source_identity(file_id);
    }
}

impl HeaderKind {
    /// Whether this header kind is an authored declaration that may participate in a
    /// module-root public export surface.
    ///
    /// WHAT: returns `true` exactly for authored declaration kinds that are exportable after
    /// syntax-only filtering: functions, structs, choices, transparent type aliases, ordinary
    /// compile-time constants and trait declarations. `$config`-marked constants are contract
    /// shells rather than exported declarations and therefore return `false`.
    /// WHY: the header, AST public-surface and semantic-origin stages all need the same
    /// declaration-kind and contract-shell gate to decide which headers may become public export
    /// entries. Owning both gates here keeps the stage-local predicates from drifting.
    pub fn is_authored_public_export_declaration(&self) -> bool {
        match self {
            HeaderKind::Function { .. }
            | HeaderKind::Custom { .. }
            | HeaderKind::TypeAlias { .. }
            | HeaderKind::Trait { .. } => true,
            HeaderKind::Constant { declaration } => declaration.config_contract.is_none(),
            HeaderKind::StartFunction { .. } | HeaderKind::ConstTemplate { .. } => false,
        }
    }

    /// Remap every interned string owned by this header kind into the merged global string table.
    ///
    /// WHAT: dispatches to nested remap methods for function signatures, declaration shells,
    ///       struct fields, choice variants, and type-alias targets.
    /// WHY: per-file frontend preparation uses local string tables; merging them into the module
    ///      table requires shifting every `StringId` and `PathId`.
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        match self {
            HeaderKind::Function {
                generic_parameters,
                signature,
                ..
            } => {
                generic_parameters.remap_string_ids(remap);
                signature.remap_string_ids(remap);
            }

            HeaderKind::Constant { declaration, .. } => {
                declaration.remap_string_ids(remap);
            }

            HeaderKind::Custom {
                generic_parameters,
                members,
            } => {
                generic_parameters.remap_string_ids(remap);
                members.remap_string_ids(remap);
            }

            HeaderKind::TypeAlias { target } => {
                target.remap_string_ids(remap);
            }

            HeaderKind::ConstTemplate {
                control_references, ..
            } => {
                for reference in control_references {
                    reference.remap_string_ids(remap);
                }
            }

            HeaderKind::StartFunction { runs } => {
                for run in runs {
                    for annotation in &mut run.annotations {
                        annotation.remap_string_ids(remap);
                    }
                }
            }

            HeaderKind::Trait { declaration } => {
                declaration.remap_string_ids(remap);
            }
        }
    }

    /// Remap nested declaration member path identities after the path fork merges.
    pub fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        match self {
            HeaderKind::Function { signature, .. } => signature.remap_path_ids(remap),
            HeaderKind::Custom { members, .. } => members.remap_path_ids(remap),
            HeaderKind::Trait { declaration } => declaration.remap_path_ids(remap),
            HeaderKind::Constant { .. }
            | HeaderKind::TypeAlias { .. }
            | HeaderKind::ConstTemplate { .. }
            | HeaderKind::StartFunction { .. } => {}
        }
    }

    fn validate_required_source_prefixes(
        &self,
        provisional_source_file: PathId,
        path_fork: &PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        match self {
            HeaderKind::Function { signature, .. } => {
                signature.validate_required_source_prefixes(provisional_source_file, path_fork)
            }
            HeaderKind::Custom { members, .. } => {
                members.validate_required_source_prefixes(provisional_source_file, path_fork)
            }
            HeaderKind::Trait { declaration } => {
                declaration.validate_required_source_prefixes(provisional_source_file, path_fork)
            }
            HeaderKind::Constant { .. }
            | HeaderKind::TypeAlias { .. }
            | HeaderKind::ConstTemplate { .. }
            | HeaderKind::StartFunction { .. } => Ok(()),
        }
    }

    pub fn rebind_source_identity(
        &mut self,
        file_id: SourceId,
        logical_path: PathId,
        provisional_source_file: PathId,
        path_fork: &mut PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        match self {
            HeaderKind::Function {
                generic_parameters,
                signature,
                ..
            } => {
                generic_parameters.rebind_source_identity(file_id);
                rebind_function_signature_source_identity(
                    signature,
                    file_id,
                    provisional_source_file,
                    logical_path,
                    path_fork,
                )?;
            }

            HeaderKind::Constant { declaration, .. } => {
                rebind_declaration_source_identity(declaration, file_id);
            }

            HeaderKind::Custom {
                generic_parameters,
                members,
            } => {
                generic_parameters.rebind_source_identity(file_id);
                rebind_custom_type_source_identity(
                    members,
                    file_id,
                    provisional_source_file,
                    logical_path,
                    path_fork,
                )?;
            }

            HeaderKind::TypeAlias { target } => {
                rebind_parsed_type_ref_source_identity(target, file_id);
            }

            HeaderKind::ConstTemplate { control_references } => {
                for reference in control_references {
                    rebind_source_span(&mut reference.span, file_id);
                }
            }

            HeaderKind::StartFunction { runs } => {
                for run in runs {
                    run.range = run.range.rebind_source(file_id);
                    for annotation in &mut run.annotations {
                        annotation.rebind_source_identity(file_id);
                    }
                }
            }

            HeaderKind::Trait { declaration } => {
                rebind_trait_declaration_source_identity(
                    declaration,
                    file_id,
                    provisional_source_file,
                    logical_path,
                    path_fork,
                )?;
            }
        }
        Ok(())
    }
}

fn rebind_source_span(span: &mut Option<SourceSpan>, file_id: SourceId) {
    if let Some(span) = span {
        *span = SourceSpan::new(file_id, span.local());
    }
}

fn rebind_parsed_type_ref_source_identity(type_ref: &mut ParsedTypeRef, file_id: SourceId) {
    match type_ref {
        ParsedTypeRef::Inferred => {}

        ParsedTypeRef::Named { span, .. }
        | ParsedTypeRef::Qualified { span, .. }
        | ParsedTypeRef::BuiltinBool { span }
        | ParsedTypeRef::BuiltinChar { span }
        | ParsedTypeRef::BuiltinFixedScalar { span, .. }
        | ParsedTypeRef::BuiltinNumber { span, .. }
        | ParsedTypeRef::This { span } => rebind_source_span(span, file_id),

        ParsedTypeRef::Applied {
            base,
            arguments,
            span,
        } => {
            rebind_source_span(span, file_id);
            rebind_parsed_type_ref_source_identity(base, file_id);
            for argument in arguments {
                rebind_parsed_type_ref_source_identity(argument, file_id);
            }
        }

        ParsedTypeRef::Collection {
            element,
            span,
            fixed_capacity,
        } => {
            rebind_source_span(span, file_id);
            rebind_parsed_type_ref_source_identity(element, file_id);
            if let Some(capacity) = fixed_capacity {
                match capacity {
                    ParsedCollectionCapacity::Literal { span, .. }
                    | ParsedCollectionCapacity::BareConstant { span, .. } => {
                        rebind_source_span(span, file_id);
                    }
                }
            }
        }

        ParsedTypeRef::Map {
            key, value, span, ..
        } => {
            rebind_source_span(span, file_id);
            rebind_parsed_type_ref_source_identity(key, file_id);
            rebind_parsed_type_ref_source_identity(value, file_id);
        }

        ParsedTypeRef::Optional { inner, span, .. } => {
            rebind_source_span(span, file_id);
            rebind_parsed_type_ref_source_identity(inner, file_id);
        }
    }
}

fn rebind_signature_member_source_identity(
    member: &mut SignatureMemberSyntax,
    file_id: SourceId,
    provisional_source_file: PathId,
    logical_path: PathId,
    path_fork: &mut PathInternerFork,
) -> Result<(), InfrastructureFailure> {
    member.id = rebind_required_path(member.id, provisional_source_file, logical_path, path_fork)?;
    rebind_source_span(&mut member.span, file_id);
    if let Some(SignatureDefaultTokens::Range(range)) = &mut member.default {
        *range = range.rebind_source(file_id);
    }
    match &mut member.kind {
        SignatureMemberKind::DeclaredType(annotation) => {
            rebind_parsed_type_ref_source_identity(annotation, file_id)
        }
        SignatureMemberKind::Inline(members) => {
            rebind_custom_type_source_identity(
                members,
                file_id,
                provisional_source_file,
                logical_path,
                path_fork,
            )?;
        }
        SignatureMemberKind::Callback(callback) => {
            callback.opening = SourceSpan::new(file_id, callback.opening.local());
            callback.closing = SourceSpan::new(file_id, callback.closing.local());
            callback.constraints.rebind_source_identity(file_id);
            if let Some(retention) = &mut callback.retention {
                retention.keyword_span = SourceSpan::new(file_id, retention.keyword_span.local());
                retention.destination_span =
                    SourceSpan::new(file_id, retention.destination_span.local());
            }
            for parameter in &mut callback.parameters {
                rebind_signature_member_source_identity(
                    parameter,
                    file_id,
                    provisional_source_file,
                    logical_path,
                    path_fork,
                )?;
            }
            rebind_return_contract_source_identity(&mut callback.return_contract, file_id);
        }
    }
    Ok(())
}

fn rebind_function_signature_source_identity(
    signature: &mut FunctionSignatureSyntax,
    file_id: SourceId,
    provisional_source_file: PathId,
    logical_path: PathId,
    path_fork: &mut PathInternerFork,
) -> Result<(), InfrastructureFailure> {
    signature.constraints.rebind_source_identity(file_id);
    for parameter in &mut signature.parameters {
        rebind_signature_member_source_identity(
            parameter,
            file_id,
            provisional_source_file,
            logical_path,
            path_fork,
        )?;
    }
    rebind_return_contract_source_identity(&mut signature.return_contract, file_id);
    Ok(())
}

fn rebind_return_contract_source_identity(
    contract: &mut FunctionReturnContractSyntax,
    file_id: SourceId,
) {
    match contract {
        FunctionReturnContractSyntax::Returns(return_slots) => {
            for return_slot in return_slots {
                rebind_source_span(&mut return_slot.value.span, file_id);
                rebind_parsed_type_ref_source_identity(
                    &mut return_slot.value.type_annotation,
                    file_id,
                );
            }
        }
        FunctionReturnContractSyntax::Never => {}
    }
}
fn rebind_trait_declaration_source_identity(
    declaration: &mut TraitDeclarationSyntax,
    file_id: SourceId,
    provisional_source_file: PathId,
    logical_path: PathId,
    path_fork: &mut PathInternerFork,
) -> Result<(), InfrastructureFailure> {
    declaration.name_span = SourceSpan::new(file_id, declaration.name_span.local());
    declaration.span = SourceSpan::new(file_id, declaration.span.local());
    declaration.constraints.rebind_source_identity(file_id);
    for requirement in &mut declaration.requirements {
        requirement.span = SourceSpan::new(file_id, requirement.span.local());
        match &mut requirement.kind {
            TraitRequirementSyntaxKind::Field(annotation) => {
                rebind_parsed_type_ref_source_identity(annotation, file_id);
            }
            TraitRequirementSyntaxKind::Method(signature) => {
                rebind_function_signature_source_identity(
                    signature,
                    file_id,
                    provisional_source_file,
                    logical_path,
                    path_fork,
                )?;
            }
        }
    }
    Ok(())
}

fn rebind_custom_type_source_identity(
    members: &mut CustomTypeSyntax,
    file_id: SourceId,
    provisional_source_file: PathId,
    logical_path: PathId,
    path_fork: &mut PathInternerFork,
) -> Result<(), InfrastructureFailure> {
    if let Some(field) = &mut members.untyped_field_reference {
        rebind_source_span(&mut field.name_span, file_id);
        rebind_source_span(&mut field.reference_span, file_id);
    }
    for field in &mut members.fields {
        rebind_signature_member_source_identity(
            field,
            file_id,
            provisional_source_file,
            logical_path,
            path_fork,
        )?;
    }
    for variant in &mut members.variants {
        rebind_source_span(&mut variant.span, file_id);
        for field in &mut variant.fields {
            rebind_signature_member_source_identity(
                field,
                file_id,
                provisional_source_file,
                logical_path,
                path_fork,
            )?;
        }
    }
    Ok(())
}

fn rebind_declaration_source_identity(declaration: &mut DeclarationSyntax, file_id: SourceId) {
    rebind_source_span(&mut declaration.span, file_id);
    declaration.initializer_range = declaration
        .initializer_range
        .map(|range| range.rebind_source(file_id));
    rebind_parsed_type_ref_source_identity(&mut declaration.type_annotation, file_id);
    if let Some(contract) = &mut declaration.config_contract {
        contract.marker_span = SourceSpan::new(file_id, contract.marker_span.local());
    }
    // Initializer references are scanned from this declaration's source-owned initializer tokens;
    // preserve each local range while moving it into the finalized source identity.
    for reference in &mut declaration.initializer_references {
        rebind_source_span(&mut reference.span, file_id);
    }
}

impl Header {
    /// Whether this declaration's own body uses fast numeric semantics.
    pub(crate) fn selects_fast_math(&self) -> bool {
        self.source_directives
            .iter()
            .any(|annotation| annotation.is_directive(SourceDirectiveKind::FastMath))
    }

    /// The constraints this declaration's callable head requires of its body.
    pub(crate) fn required_constraints(&self) -> RequiredConstraints {
        match &self.kind {
            HeaderKind::Function { signature, .. } => signature.constraints,
            _ => RequiredConstraints::default(),
        }
    }

    /// Remap every interned string owned by this header into the merged global string table.
    ///
    /// Source-owned token ranges and sequence IDs contain no remappable payload.
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        self.kind.remap_string_ids(remap);
        for annotation in &mut self.source_directives {
            annotation.remap_string_ids(remap);
        }
        if let Some(payload) = &mut self.synthetic_content_payload {
            payload.remap_string_ids(remap);
        }
        let hints = std::mem::take(&mut self.local_ordering_hints);
        self.local_ordering_hints = hints
            .into_iter()
            .map(|mut hint| {
                hint.remap_string_ids(remap);
                hint
            })
            .collect();
        for reference in &mut self.capacity_references {
            reference.remap_string_ids(remap);
        }
    }

    pub fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.kind.remap_path_ids(remap);
        self.export_mode.remap_path_ids(remap);
        let hints = std::mem::take(&mut self.local_ordering_hints);
        self.local_ordering_hints = hints
            .into_iter()
            .map(|mut hint| {
                hint.remap_path_ids(remap);
                hint
            })
            .collect();
        self.declaration_path = remap.get(self.declaration_path);
    }

    fn validate_required_source_prefixes(
        &self,
        provisional_source_file: PathId,
        path_fork: &PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        // `export_mode` routes are facade-relative namespace suffixes rather than source-owned
        // paths, so they are deliberately exempt from this provisional-prefix check.
        if !path_fork.starts_with(self.declaration_path, provisional_source_file) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "source-owned retained path is missing its provisional source prefix",
            ));
        }
        for hint in &self.local_ordering_hints {
            hint.validate_required_source_prefix(provisional_source_file, path_fork)?;
        }
        self.kind
            .validate_required_source_prefixes(provisional_source_file, path_fork)
    }

    pub fn rebind_source_identity(
        &mut self,
        file_id: SourceId,
        provisional_source_file: PathId,
        logical_path: PathId,
        path_fork: &mut PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        self.validate_required_source_prefixes(provisional_source_file, path_fork)?;
        self.kind.rebind_source_identity(
            file_id,
            logical_path,
            provisional_source_file,
            path_fork,
        )?;
        for reference in &mut self.capacity_references {
            rebind_source_span(&mut reference.span, file_id);
        }

        let mut rebound_hints = HashSet::with_capacity(self.local_ordering_hints.len());
        for hint in self.local_ordering_hints.drain() {
            rebound_hints.insert(hint.rebind_source_identity(
                file_id,
                provisional_source_file,
                logical_path,
                path_fork,
            )?);
        }
        self.local_ordering_hints = rebound_hints;

        if let Some(name_span) = self.name_span {
            self.name_span = Some(SourceSpan::new(file_id, name_span.local()));
        }
        for annotation in &mut self.source_directives {
            annotation.rebind_source_identity(file_id);
        }
        self.export_mode.rebind_source_identity(file_id);
        self.declaration_path = rebind_required_path(
            self.declaration_path,
            provisional_source_file,
            logical_path,
            path_fork,
        )?;
        self.tokens = self.tokens.rebind_source(file_id);
        Ok(())
    }
}

/// One contiguous range in a file's dependency-selection store.
///
/// WHAT: keeps each authored clause's selected names as a view into one file-owned flat table.
/// WHY: a selected name is a clause fact, not a provider row. Contiguous ranges preserve authored
/// order without allocating a separate selection vector for every clause.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DependencySelectionRange {
    pub start: u32,
    pub end: u32,
}

impl DependencySelectionRange {
    pub fn new(start: usize, end: usize) -> Self {
        Self {
            start: start as u32,
            end: end as u32,
        }
    }

    pub fn len(self) -> usize {
        self.end.saturating_sub(self.start) as usize
    }

    pub fn is_empty(self) -> bool {
        self.start == self.end
    }

    pub fn get(
        self,
        selections: &[DependencySelection],
    ) -> Result<&[DependencySelection], InfrastructureFailure> {
        let start = usize::try_from(self.start).map_err(|_| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "dependency selection range start does not fit usize",
            )
        })?;
        let end = usize::try_from(self.end).map_err(|_| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "dependency selection range end does not fit usize",
            )
        })?;
        if start > end || end > selections.len() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!(
                    "dependency selection range {start}..{end} is outside a table of length {}",
                    selections.len()
                ),
            ));
        }
        Ok(&selections[start..end])
    }
}

/// Mutually exclusive binding modes retained for one dependency clause.
///
/// WHAT: represents either one namespace alias or one direct-selection range.
/// WHY: the parser and header consumers must not be able to represent a clause that combines a
///      namespace alias with direct selections or carries an alias without its source span.
#[derive(Clone, Debug)]
pub enum DependencyBindingSyntax {
    Namespace { alias: Option<DependencyAlias> },
    DirectSelections { range: DependencySelectionRange },
}

impl DependencyBindingSyntax {
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        if let Self::Namespace { alias: Some(alias) } = self {
            alias.remap_string_ids(remap);
        }
    }

    pub fn rebind_source_identity(&mut self, file_id: SourceId) {
        if let Self::Namespace { alias: Some(alias) } = self {
            alias.span = SourceSpan::new(file_id, alias.span.local());
        }
    }

    pub fn selection_range(&self) -> Option<DependencySelectionRange> {
        match self {
            Self::Namespace { .. } => None,
            Self::DirectSelections { range } => Some(*range),
        }
    }

    /// Return the typed clause kind represented by this binding syntax.
    pub fn clause_kind(&self) -> DependencyClauseKind {
        match self {
            Self::Namespace { alias: None } => DependencyClauseKind::Namespace,
            Self::Namespace { alias: Some(_) } => DependencyClauseKind::NamespaceAlias,
            Self::DirectSelections { .. } => DependencyClauseKind::DirectSelection,
        }
    }
}

/// One direct name selected from a dependency clause's provider surface.
///
/// WHAT: retains the source name, optional local alias and both source locations without copying
///       the provider root or creating a provider identity per selected name.
/// WHY: one authored clause owns one dependency shell. Selection identity is only needed when a
///      later public-interface projection refers back to one selected binding.
#[derive(Clone, Debug)]
pub struct DependencySelection {
    pub source_name: StringId,
    pub source_span: SourceSpan,
    pub local_alias: Option<DependencyAlias>,
}

impl DependencySelection {
    pub fn local_name(&self) -> StringId {
        self.local_alias
            .as_ref()
            .map_or(self.source_name, |alias| alias.name)
    }

    pub fn local_alias(&self) -> Option<&DependencyAlias> {
        self.local_alias.as_ref()
    }

    pub fn rebind_source_identity(&mut self, file_id: SourceId) {
        self.source_span = SourceSpan::new(file_id, self.source_span.local());
        if let Some(alias) = &mut self.local_alias {
            alias.span = SourceSpan::new(file_id, alias.span.local());
        }
    }
}

/// One authored facade method selection, still unresolved against the facade's bindings.
#[derive(Clone, Debug)]
pub(crate) struct ReceiverMethodSelection {
    pub(crate) receiver: StringId,
    pub(crate) receiver_span: SourceSpan,
    pub(crate) method: StringId,
    pub(crate) method_span: SourceSpan,
}

#[derive(Clone, Debug)]
pub struct RetainedDependencyClause {
    /// The consolidated path authority: one shell, one structural path and one path location.
    ///
    /// WHAT: Stage 0 and later binding both consume this retained path. Diagnostics continue
    ///       to use the path location and original source text for authored spelling.
    /// WHY: authored and normalized spellings were identical, so a second path field would
    ///      only recreate a redundant invariant.
    pub dependency: RetainedDependencyPath,
    /// The mutually exclusive namespace/direct-selection binding owned by this clause.
    pub binding: DependencyBindingSyntax,
    /// Whether this dependency clause is part of the module public surface.
    ///
    /// WHAT: `Public` for direct selections marked with `$export`, retaining the optional
    ///       facade-relative route that applies to every selected name; `Private` for ordinary
    ///       dependency clauses.
    pub export_mode: HeaderExportMode,
}

impl RetainedDependencyClause {
    /// Derive the effective local name for a bare namespace clause.
    ///
    /// WHAT: preserves an explicit namespace alias, otherwise strips the registered JavaScript
    /// provider suffix from the provider basename before interning the binding name.
    /// WHY: parser collision checks, ordering-hint lookup and namespace registration must all
    /// compare the same file-local name. Direct-selection clauses do not define a namespace name.
    pub(crate) fn effective_namespace_local_name(
        &self,
        string_table: &mut StringTable,
        path_fork: &PathInternerFork,
    ) -> Option<StringId> {
        let DependencyBindingSyntax::Namespace { alias } = &self.binding else {
            return None;
        };

        if let Some(alias) = alias {
            return Some(alias.name);
        }

        let provider_name = path_fork.component(self.dependency.path)?;
        let provider_name = string_table.resolve(provider_name).to_owned();
        let stem = provider_name.strip_suffix(".js").unwrap_or(&provider_name);
        (!stem.is_empty()).then(|| string_table.intern(stem))
    }

    /// Resolve this clause's flat selection range against its file-owned selection table.
    pub fn selections<'a>(
        &self,
        selection_table: &'a [DependencySelection],
    ) -> Result<&'a [DependencySelection], InfrastructureFailure> {
        let Some(range) = self.binding.selection_range() else {
            return Ok(&[]);
        };
        if range.is_empty() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "direct-selection binding has an empty selection range",
            ));
        }
        range.get(selection_table)
    }

    /// Stable identity of one selected name within this authored clause.
    pub fn selection_id(
        &self,
        selection_table: &[DependencySelection],
        selected_index: usize,
    ) -> Result<DependencySelectionId, InfrastructureFailure> {
        let selection_count = self
            .binding
            .selection_range()
            .map_or(0, |range| range.len());
        let selections = self.selections(selection_table)?;
        if selected_index >= selection_count || selected_index >= selections.len() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!(
                    "dependency selection index {selected_index} is outside clause range of length {}",
                    selection_count
                ),
            ));
        }
        Ok(DependencySelectionId::new(
            self.dependency.dependency_shell_id,
            selected_index as u32,
        ))
    }

    pub(crate) fn namespace_binding_span(&self) -> Option<&SourceSpan> {
        match &self.binding {
            DependencyBindingSyntax::Namespace { alias: Some(alias) } => Some(&alias.span),
            DependencyBindingSyntax::Namespace { alias: None } => Some(&self.dependency.span),
            DependencyBindingSyntax::DirectSelections { .. } => None,
        }
    }
}

/// Classification of a source file's role within the current module compilation.
///
/// WHAT: distinguishes the start-bearing root, the API-only facade roots, reached foreign roots
///       and ordinary source.
/// WHY: root identity and compilation context are independent. The entry root owns start and
///       runtime, the API-only roots own export surfaces, and an ordinary helper owns neither.
///       The role is derived from Stage 0's root inventory, never from the file name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileRole {
    /// An authored entry root. It owns the implicit start, root runtime and direct output.
    ActiveEntryRoot,
    /// An ordinary source explicitly selected to run as a standalone entry.
    ///
    /// It takes the entry parsing and ordinary binding roles without becoming an authored
    /// root for receiver attachment or method access.
    SyntheticEntryRoot,
    /// An API-only facade root in the module currently being compiled. The carried role is any
    /// non-entry module root role.
    ///
    /// Only `Normal` and `Support` project an active public surface; a standalone
    /// `SyntheticProjectContext` unit carries its role for provenance and projects none.
    ActiveApiOnlyModuleRoot(ModuleRootRole),
    /// A facade root of another structural module reached inside a flattened synthetic unit.
    ///
    /// The synthetic single-file path prepares every module root its dependency clauses reach in
    /// one flat source set. Such a root keeps its export surface so its declarations parse like the
    /// facade they are, but it is not the compiled module's own surface: it publishes no
    /// interface and owns no start or root runtime, so authored root runtime, fragments and
    /// direct builder slots are rejected rather than silently discarded. The carried role is
    /// `Normal` or `Support` and comes from Stage 0's bounded root inventory, never from the
    /// filename.
    ReachedApiFacadeRoot(ModuleRootRole),
    /// The self-contained `@config.moth` bootstrap unit.
    ///
    /// It is deliberately not a module root: the fixed build-only file creates no structural
    /// module, publishes no export surface and never enters the module graph. Its top-level
    /// statements are captured as one start-shaped body only so the config dialect validator can
    /// classify each authored statement with its own `MOTH-CONFIG` diagnostics.
    ConfigBootstrap,
    /// An ordinary source file.
    Normal,
}

impl FileRole {
    /// Whether this file is an authored module root, including a foreign root reached by a
    /// flattened synthetic unit.
    pub(crate) fn is_module_root(self) -> bool {
        matches!(
            self,
            Self::ActiveEntryRoot
                | Self::ActiveApiOnlyModuleRoot(_)
                | Self::ReachedApiFacadeRoot(_)
        )
    }

    /// Whether this file takes the active root role in the current compilation.
    pub(crate) fn is_active_module_root(self) -> bool {
        self.is_executable_entry() || matches!(self, Self::ActiveApiOnlyModuleRoot(_))
    }

    /// Whether this root may author an export surface.
    ///
    /// WHAT: only the normal (`@mod.moth`) and support (`@package.moth`) API facades own one,
    ///       including a facade reached by a flattened synthetic unit.
    /// WHY: `@entry.moth` owns start/runtime and publishes no importable surface; a synthetic
    ///      project-context root projects no surface at all.
    pub(crate) fn is_export_capable(self) -> bool {
        matches!(
            self,
            Self::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal | ModuleRootRole::Support)
                | Self::ReachedApiFacadeRoot(ModuleRootRole::Normal | ModuleRootRole::Support)
        )
    }

    pub(crate) fn is_executable_entry(self) -> bool {
        matches!(self, Self::ActiveEntryRoot | Self::SyntheticEntryRoot)
    }

    /// Whether this file synthesizes the compiler-owned entry start.
    ///
    /// `ConfigBootstrap` is included because the config service captures the authored top-level
    /// statements through the same start-shaped body lane before applying its own dialect
    /// validator. It publishes no executable entry.
    pub(crate) fn synthesizes_entry_start(self) -> bool {
        self.is_executable_entry() || self == Self::ConfigBootstrap
    }

    /// The active public surface this file role declares, when it declares one.
    pub(crate) fn active_surface(self) -> Option<ModuleRootRole> {
        match self {
            Self::ActiveApiOnlyModuleRoot(role) => match role {
                ModuleRootRole::Normal | ModuleRootRole::Support => Some(role),
                ModuleRootRole::Entry
                | ModuleRootRole::Shared
                | ModuleRootRole::SyntheticProjectContext => None,
            },
            // A reached foreign facade belongs to another structural module, so this compilation
            // never projects it as its own public surface.
            Self::ReachedApiFacadeRoot(_)
            | Self::ActiveEntryRoot
            | Self::SyntheticEntryRoot
            | Self::ConfigBootstrap
            | Self::Normal => None,
        }
    }

    /// The provider surface this file role consumes module-root namespaces as.
    ///
    /// WHAT: normal-position roles consume the normal surface; a support facade consumes the
    ///       support surface.
    /// WHY: an entry root publishes no surface of its own but is a normal-position consumer, so
    ///      it must select the provider surfaces a normal root would. A role with no authored
    ///      consumer position returns `None` rather than silently falling back to another
    ///      surface.
    pub(crate) fn consumer_surface(self) -> Option<ModuleRootRole> {
        match self {
            Self::ActiveEntryRoot | Self::SyntheticEntryRoot | Self::Normal => {
                Some(ModuleRootRole::Normal)
            }
            Self::ActiveApiOnlyModuleRoot(role) | Self::ReachedApiFacadeRoot(role) => match role {
                ModuleRootRole::Normal | ModuleRootRole::Support => Some(role),
                ModuleRootRole::Entry
                | ModuleRootRole::Shared
                | ModuleRootRole::SyntheticProjectContext => None,
            },
            Self::ConfigBootstrap => None,
        }
    }

    /// The preparation role of an active module root, including a selected authored root.
    pub(crate) fn for_active_module_root(role: ModuleRootRole) -> Option<Self> {
        match role {
            ModuleRootRole::Entry => Some(Self::ActiveEntryRoot),
            ModuleRootRole::Normal
            | ModuleRootRole::Support
            | ModuleRootRole::SyntheticProjectContext => Some(Self::ActiveApiOnlyModuleRoot(role)),
            ModuleRootRole::Shared => None,
        }
    }
}

/// One exact package request authored in config, separate from file-local dependency clauses.
pub(crate) struct ExternalPackageDeclaration {
    pub(crate) package_name: String,
    pub(crate) build: ExactPackageBuild,
    pub(crate) alias: Option<ExternalPackageRootAlias>,
    pub(crate) path_span: SourceSpan,
    pub(crate) qualifier_span: SourceSpan,
}

pub(crate) struct ExternalPackageRootAlias {
    pub(crate) name: String,
    pub(crate) span: SourceSpan,
}

impl ExternalPackageDeclaration {
    pub(super) fn effective_root(&self) -> (&str, SourceSpan) {
        match &self.alias {
            Some(alias) => (&alias.name, alias.span),
            None => (&self.package_name, self.path_span),
        }
    }
}

/// Per-file output produced by header parsing before module-wide aggregation.
///
/// WHAT: carries all data produced from a single source file during header parsing so that
/// `prepare_header_syntax` can aggregate per-file outputs deterministically instead of relying on
/// shared mutable buffers during the file loop.
/// WHY: explicit per-file boundaries are required before tokenization/header parsing can run
/// in parallel; each file must be self-contained so later phases can merge/remap outputs.
pub struct FileFrontendPrepareOutput {
    /// Complete logical identity of the prepared source file in the active path table.
    ///
    /// WHAT: the `PathId` interned for this file through the owning `PathInternerFork`, retained
    /// for module symbols and authored path facts.
    pub source_file: PathId,
    /// Stable source identity used by the prepared-file invariant gate to validate every retained
    /// header range/sequence and dependency shell before module aggregation.
    pub file_id: SourceId,
    /// The sole file-owned table while source preparation remains mutable, then the immutable
    /// table resolved by every retained header and bounded parser adapter from this file.
    pub(crate) path_syntax: PreparedFilePathSyntax,
    ///
    /// WHY: benchmark instrumentation needs module-level token volume without retokenizing or
    /// walking source text after the Stage 2 preparation boundary.
    pub token_count: usize,
    /// Cheap token classification for this file.
    ///
    /// WHAT: counts gathered during the existing tokenization pass.
    /// WHY: per-file stats merge into the module-wide aggregate without a second traversal.
    pub token_stats: TokenStats,
    /// The role of this source file within the module.
    ///
    /// WHAT: distinguishes active roots, reached foreign roots and ordinary source files.
    /// WHY: module-wide symbol collection needs file roles for every prepared file,
    /// including dependency-only files that may produce no headers.
    pub file_role: FileRole,
    /// Prepared dependency clauses for this source file.
    ///
    /// WHAT: file-level dependency clauses are stored once per file instead of duplicated onto
    /// every header from that file.
    /// WHY: dependency-only root files may produce no declaration headers but still contribute
    /// clauses to the module symbol package.
    pub file_dependency_clauses: Vec<RetainedDependencyClause>,
    /// Config-only package requests, retained in authored order for the build boundary.
    pub(crate) external_package_declarations: Vec<ExternalPackageDeclaration>,
    /// Graph-active file-value paths authored by this file, excluding dependency-clause rows.
    pub structural_file_references: PreparedFileReferenceTable,
    /// Expression-qualified `PATH SYMBOL` occurrences authored by this file.
    ///
    /// WHAT: one fact per authored occurrence in canonical source order, with its unique
    ///       provider-handoff shell.
    /// WHY: the same fact feeds Stage 0 provider discovery, later semantic binding and AST
    ///      lowering. A qualified occurrence installs no file-local name, so it is deliberately
    ///      not a dependency clause and never enters file visibility.
    pub qualified_references: Vec<QualifiedReferenceOccurrence>,
    /// One flat selection store for all dependency clauses authored by this file.
    pub dependency_selections: Vec<DependencySelection>,
    /// Facade method selections in authored order, separate from declaration exports and imports.
    pub(crate) receiver_method_selections: Vec<ReceiverMethodSelection>,
    pub headers: Vec<Header>,
    pub top_level_const_fragments: Vec<TopLevelConstFragment>,
    /// Documentation of this file and its top-level declarations, in source order.
    pub(crate) documents: Vec<RetainedDocument>,
    /// The canonical `SourceTokens` owner retained for this file after header parsing.
    /// It is shared at module scope as the sole source owner for bounded body cursors.
    pub(crate) source_token_stream: Option<Arc<SourceTokens>>,
    /// WHY: const-template synthetic names must remain unique across the module while per-file
    /// parsing reports its contribution separately from module aggregation.
    // Const templates are permitted only in the single active module root.
    pub const_template_count: usize,
    /// Number of runtime fragments contributed by this file.
    pub runtime_fragment_count: usize,
    /// Names and authored spans of bindings introduced by this file's entry body.
    ///
    /// WHY: header parsing owns runtime-root symbol discovery. Later constant-context lookup
    /// reports one of these names as a non-constant reference instead of an unknown name, and
    /// labels its declaration through the retained span.
    pub start_body_binding_spans: FxHashMap<StringId, SourceSpan>,
    pub(super) reusable_generic_syntax: super::reusable_generics::PreparedReusableGenerics,
}

/// Lifecycle owner for one prepared source file's path syntax.
///
/// WHAT: keeps exactly one mutable owner through string remapping and final identity rebinding,
///       then records the immutable table resolved by retained header metadata and parser adapters.
/// WHY: ordinary parser substreams must never copy rows or trigger `Arc`
///      copy-on-write while the source table is still being finalised.
#[derive(Debug)]
pub(crate) enum PreparedFilePathSyntax {
    Preparing(Arc<PathSyntaxTable>),
    Frozen(Arc<PathSyntaxTable>),
}

impl PreparedFilePathSyntax {
    pub(crate) fn empty() -> Self {
        Self::Preparing(Arc::new(PathSyntaxTable::new()))
    }

    pub(crate) fn table(&self) -> &PathSyntaxTable {
        match self {
            Self::Preparing(table) | Self::Frozen(table) => table,
        }
    }

    fn table_mut(&mut self) -> Result<&mut PathSyntaxTable, InfrastructureFailure> {
        let Self::Preparing(table) = self else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "prepared-file path table was mutated after its immutable freeze boundary",
            ));
        };

        Arc::get_mut(table).ok_or_else(|| {
            InfrastructureFailure::internal(CompilerStage::HeaderParsing,
                "prepared-file path table was mutated while retained header metadata already shared it",
            )
        })
    }
    /// The caller performs no fallible operations after this transition. Retained headers resolve
    /// through cloned immutable handles immediately afterward, so an attachment failure cannot
    /// leave a partially frozen output or make a mutable table observable through copy-on-write.
    fn freeze_preflighted(&mut self) -> Arc<PathSyntaxTable> {
        let Self::Preparing(table) = self else {
            crate::compiler_bug!(
                CompilerStage::HeaderParsing,
                "prepared-file path table was preflighted as preparing before freeze"
            )
        };

        Arc::get_mut(table)
            .expect("prepared-file path table gained a shared view before freeze")
            .freeze();
        let table = Arc::clone(table);
        *self = Self::Frozen(Arc::clone(&table));
        table
    }
}

/// A source preparation owner retained independently of its result.
///
/// The same builder survives successful syntax, source diagnosis and infrastructure failure.
/// File/chunk consumers return it to the source owner before propagating any result.
pub(crate) struct SourcePreparationDelta {
    pub(crate) file_id: SourceId,
    pub(crate) span_builder: ExtendedSpanBuilder,
    pub(crate) result: Result<FileFrontendPrepareOutput, FileFrontendPrepareFailure>,
}

/// A diagnosed file preparation result.
///
/// Its source's live span builder belongs to the enclosing preparation owner.
#[derive(Debug)]
pub struct FileFrontendPrepareError {
    pub diagnostic: DiagnosticDraft,
}
impl FileFrontendPrepareError {
    /// Remap every complete-path identity owned by this failed per-file output.
    ///
    /// Failed preparation keeps the same local path domain as successful output: the primary
    /// diagnostic may carry token, dependency, or place paths. The path fork must therefore
    /// be merged after strings and before the failure leaves the module-local preparation boundary.
    pub(crate) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        if remap.is_identity() {
            return;
        }

        self.diagnostic.remap_path_ids(remap);
    }
}

/// Per-file preparation outcome that preserves the diagnostic and infrastructure lanes.
///
/// WHAT: carries ordinary authored-source rejection separately from an internal failure while
///       the caller still owns the file-local string-table delta.
/// WHY: remapping, source rebinding and path-table lifecycle failures mean retained compiler
///      state is malformed. Rendering them as source diagnostics would let Stage 0 continue with
///      an untrustworthy prepared-file boundary.
#[derive(Debug)]
pub enum FileFrontendPrepareFailure {
    Diagnosed(FileFrontendPrepareError),
    Infrastructure(InfrastructureFailure),
}

impl FileFrontendPrepareFailure {
    /// Convert one header-parser failure into the per-file preparation lane.
    ///
    /// Header parsing and Moth template preparation share the same two failure lanes.
    pub(crate) fn from_header_parse(failure: HeaderParseFailure) -> Self {
        match failure {
            HeaderParseFailure::Diagnostic(diagnostic) => {
                Self::Diagnosed(FileFrontendPrepareError { diagnostic })
            }
            HeaderParseFailure::Infrastructure(error) => Self::Infrastructure(error),
        }
    }

    pub(crate) fn from_tokenization(failure: TokenizeFailure) -> Self {
        match failure {
            TokenizeFailure::Diagnosed(diagnostic) => {
                Self::Diagnosed(FileFrontendPrepareError { diagnostic })
            }
            TokenizeFailure::Infrastructure(error) => Self::Infrastructure(error),
        }
    }
}

/// Header-parser local error lane.
///
/// WHAT: allows item parsers to return source diagnostics or compiler-state failures without
///       prematurely converting either one into the other.
/// WHY: malformed retained state must reach the frontend boundary unchanged.
#[derive(Debug)]
pub(crate) enum HeaderParseFailure {
    Diagnostic(DiagnosticDraft),
    Infrastructure(InfrastructureFailure),
}

impl From<DiagnosticDraft> for HeaderParseFailure {
    fn from(diagnostic: DiagnosticDraft) -> Self {
        Self::Diagnostic(diagnostic)
    }
}

impl From<InfrastructureFailure> for HeaderParseFailure {
    fn from(error: InfrastructureFailure) -> Self {
        Self::Infrastructure(error)
    }
}

impl From<FileFrontendPrepareError> for FileFrontendPrepareFailure {
    fn from(error: FileFrontendPrepareError) -> Self {
        Self::Diagnosed(error)
    }
}

impl From<InfrastructureFailure> for FileFrontendPrepareFailure {
    fn from(error: InfrastructureFailure) -> Self {
        Self::Infrastructure(error)
    }
}

#[cfg(test)]
impl FileFrontendPrepareOutput {
    /// Build the smallest retained output for owner-local caches whose contract is identity and
    /// take-once ordering rather than syntax payload.
    ///
    /// WHY: cache unit tests must not tokenize a source or fake a whole prepared interface just to
    ///      prove that one facade preparation is handed to one walk, so this test-only row keeps
    ///      the payload empty and every invariant observable through the fields that are set.
    pub(crate) fn empty_for_test() -> Self {
        Self {
            source_file: PathId::ROOT,
            file_id: SourceId::from_index(0),
            path_syntax: PreparedFilePathSyntax::empty(),
            token_count: 0,
            token_stats: Default::default(),
            file_role: FileRole::Normal,
            reusable_generic_syntax: Default::default(),
            file_dependency_clauses: Vec::new(),
            external_package_declarations: Vec::new(),
            structural_file_references: Default::default(),
            qualified_references: Vec::new(),
            dependency_selections: Vec::new(),
            receiver_method_selections: Vec::new(),
            headers: Vec::new(),
            top_level_const_fragments: Vec::new(),
            documents: Vec::new(),
            source_token_stream: None,
            const_template_count: 0,
            runtime_fragment_count: 0,
            start_body_binding_spans: Default::default(),
        }
    }
}

impl FileFrontendPrepareOutput {
    /// Remap every interned string owned by this per-file output into the merged global string table.
    ///
    /// WHAT: remaps dependency target extensions, headers and const fragments.
    /// WHY: per-file frontend preparation uses local string tables; merging them into the module
    ///      table requires shifting every `StringId` in retained syntax. Complete-path
    ///      identities (`source_file`, dependency paths, token file identities, path rows)
    ///      remap separately through `remap_path_ids` after the string delta merges.
    ///      stages resolve names through the global table.
    // Called when merging per-file frontend outputs into the module-wide compilation.
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) -> Result<(), InfrastructureFailure> {
        // Per-file merges frequently append strings without changing numeric IDs; avoid walking
        // the full token/header/template payload when those IDs already target the merged table.
        if remap.is_identity() {
            return Ok(());
        }

        if let Some(source) = self.source_token_stream.as_mut() {
            Arc::get_mut(source)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::HeaderParsing,
                        "prepared source token stream was shared before string remapping",
                    )
                })?
                .remap_string_ids(remap);
        }

        for clause in &mut self.file_dependency_clauses {
            clause.remap_string_ids(remap);
        }

        for occurrence in &mut self.qualified_references {
            occurrence.remap_string_ids(remap);
        }

        for selection in &mut self.dependency_selections {
            selection.source_name = remap.get(selection.source_name);
            if let Some(alias) = &mut selection.local_alias {
                alias.remap_string_ids(remap);
            }
        }

        for selection in &mut self.receiver_method_selections {
            selection.receiver = remap.get(selection.receiver);
            selection.method = remap.get(selection.method);
        }

        for header in &mut self.headers {
            header.remap_string_ids(remap);
        }

        for candidate in &mut self.reusable_generic_syntax.candidates {
            candidate.remap_string_ids(remap);
        }
        if let Some((name, ..)) = &mut self.reusable_generic_syntax.duplicate_header {
            *name = remap.get(*name);
        }

        for fragment in &mut self.top_level_const_fragments {
            fragment.remap_string_ids(remap);
        }

        if !self.start_body_binding_spans.is_empty() {
            let mut remapped_names = FxHashMap::default();
            remapped_names.reserve(self.start_body_binding_spans.len());
            for (name, span) in self.start_body_binding_spans.drain() {
                remapped_names.insert(remap.get(name), span);
            }
            self.start_body_binding_spans = remapped_names;
        }

        Ok(())
    }

    /// Remap every complete-path identity owned by this per-file output.
    ///
    /// WHAT: rewrites the file identity, retained dependency paths, header range/sequence source
    ///       identities and the file-owned path table through a worker-local merge remap.
    /// WHY: strings merge before paths; worker `StringId` components rewrite first, then
    ///      path nodes re-intern into the module fork. Callers must invoke `remap_string_ids`
    ///      first (when non-identity) and then this method with the corresponding path remap,
    ///      mirroring the chunk merge order.
    pub fn remap_path_ids(&mut self, remap: &PathIdRemap) -> Result<(), InfrastructureFailure> {
        if remap.is_identity() {
            return Ok(());
        }
        // The canonical owner carries no path identity; only the explicit file owner and
        // the mutable file-owned table remap here.
        self.source_file = remap.get(self.source_file);
        for clause in &mut self.file_dependency_clauses {
            clause.remap_path_ids(remap);
        }
        for occurrence in &mut self.qualified_references {
            occurrence.remap_path_ids(remap);
        }
        for header in &mut self.headers {
            header.remap_path_ids(remap);
        }
        for candidate in &mut self.reusable_generic_syntax.candidates {
            candidate.remap_path_ids(remap);
        }
        for fragment in &mut self.top_level_const_fragments {
            fragment.remap_path_ids(remap);
        }
        for document in &mut self.documents {
            document.target.remap_path_ids(remap);
        }
        self.path_syntax.table_mut()?.remap_path_ids(remap);
        Ok(())
    }

    /// Every authored dependency path in this file, paired with its clause kind.
    ///
    /// WHAT: yields dependency clauses first, then expression-qualified occurrences. Both
    ///       collections are stored in source order, so this is also the order Stage 0
    ///       discovered their provider shells.
    /// WHY: provider discovery and directory resolution consume the same sequence; one iterator
    ///      keeps that order defined in the file that owns both retained collections.
    pub(crate) fn authored_dependencies(
        &self,
    ) -> impl Iterator<Item = (&RetainedDependencyPath, DependencyClauseKind)> {
        self.file_dependency_clauses
            .iter()
            .map(|clause| (&clause.dependency, clause.binding.clause_kind()))
            .chain(self.qualified_references.iter().map(|occurrence| {
                (
                    &occurrence.dependency,
                    DependencyClauseKind::DirectSelection,
                )
            }))
    }

    /// Mutable form of [`Self::authored_dependencies`] for resolution that rewrites retained
    /// paths.
    pub(crate) fn authored_dependencies_mut(
        &mut self,
    ) -> impl Iterator<Item = (&mut RetainedDependencyPath, DependencyClauseKind)> {
        self.file_dependency_clauses
            .iter_mut()
            .map(|clause| (&mut clause.dependency, clause.binding.clause_kind()))
            .chain(self.qualified_references.iter_mut().map(|occurrence| {
                (
                    &mut occurrence.dependency,
                    DependencyClauseKind::DirectSelection,
                )
            }))
    }

    /// Rebind every retained source identity to its consuming file.
    ///
    /// WHAT: updates the canonical file identity, retained declaration syntax, fragment metadata
    ///       and warning locations in one consuming-file operation.
    /// WHY: synthetic Stage 0 discovery prepares files before the complete closure is known, so
    ///      traversal-local `SourceId`s and absolute source scopes must be reconciled before the
    ///      output can enter module-wide aggregation. Retaining only dependency clauses would
    ///      lose the selection table and the syntax needed by later stages.
    pub fn rebind_source_identity(
        &mut self,
        final_file_id: SourceId,
        final_logical_path: PathId,
        path_fork: &mut PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        let provisional_source_file = self.source_file;
        let provisional_file_id = self.file_id;
        // Validate all required source-owned paths and the mutable lifecycle before any retained
        // output is changed. A failed rebinding must never leave a partially finalised file.
        self.path_syntax.table_mut()?;
        self.validate_source_rebinding(provisional_source_file, &*path_fork)?;
        self.source_file = final_logical_path;
        self.file_id = final_file_id;
        if let Some(source) = self.source_token_stream.as_mut() {
            Arc::get_mut(source)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::HeaderParsing,
                        "prepared source token stream was shared before source rebinding",
                    )
                })?
                .rebind_source_identity(final_file_id);
        }

        for clause in &mut self.file_dependency_clauses {
            clause.commit_source_rebinding(final_file_id);
        }
        for occurrence in &mut self.qualified_references {
            occurrence.commit_source_rebinding(final_file_id);
        }
        self.structural_file_references
            .rebind_source_identity(final_file_id, final_logical_path);
        for selection in &mut self.dependency_selections {
            selection.rebind_source_identity(final_file_id);
        }
        for selection in &mut self.receiver_method_selections {
            selection.receiver_span =
                SourceSpan::new(final_file_id, selection.receiver_span.local());
            selection.method_span = SourceSpan::new(final_file_id, selection.method_span.local());
        }
        for header in &mut self.headers {
            header.rebind_source_identity(
                final_file_id,
                provisional_source_file,
                final_logical_path,
                path_fork,
            )?;
        }
        for fragment in &mut self.top_level_const_fragments {
            fragment.rebind_source_identity(
                final_file_id,
                provisional_source_file,
                final_logical_path,
                path_fork,
            )?;
        }
        for document in &mut self.documents {
            document.rebind_source_identity(
                final_file_id,
                provisional_source_file,
                final_logical_path,
                path_fork,
            )?;
        }
        for candidate in &mut self.reusable_generic_syntax.candidates {
            candidate.rebind_source_identity(final_file_id);
        }
        if let Some((_, span)) = &mut self.reusable_generic_syntax.other_runtime {
            *span = SourceSpan::new(final_file_id, span.local());
        }
        if let Some((_, first, second)) = &mut self.reusable_generic_syntax.duplicate_header {
            *first = SourceSpan::new(final_file_id, first.local());
            *second = SourceSpan::new(final_file_id, second.local());
        }
        if let Some(ranges) = &mut self.reusable_generic_syntax.entry_ranges {
            for range in ranges {
                *range = range.rebind_source(final_file_id);
            }
        }

        // Runtime-root binding spans were authored in this file and follow its source identity.
        for span in self.start_body_binding_spans.values_mut() {
            if span.source() == provisional_file_id {
                *span = SourceSpan::new(final_file_id, span.local());
            }
        }

        // The table remains private to this output until every retained header has had
        // its top-level source identity rebound. Update its path-location scopes exactly once.
        self.path_syntax
            .table_mut()?
            .rebind_source_identity(final_file_id);
        Ok(())
    }

    /// Freeze the one file-owned table for retained header metadata and bounded parser adapters.
    ///
    /// The caller must complete all remapping and source-identity rebinding first. Once this
    /// succeeds, downstream parsing can interpret every `PathSyntaxId` against the same immutable
    /// table without copied rows or mutable shared state.
    pub(crate) fn freeze_path_syntax(
        &mut self,
        string_table: &StringTable,
        path_fork: &mut PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        self.validate_file_invariants(string_table, &*path_fork)?;
        if matches!(self.path_syntax, PreparedFilePathSyntax::Frozen(_)) {
            return Ok(());
        }

        // The invariant pass above proves the file owner is uniquely held. From this point
        // onward the transition has no fallible steps: freeze the sole owner, then attach
        // that immutable allocation to the canonical owner. Numeric stores always freeze here
        // after the construction-time remaps. Only a deferred entry sequence still needs to
        // register ranges after provider binding classifies its bare-name assignments.
        let path_syntax = self.path_syntax.freeze_preflighted();
        if let Some(source) = self.source_token_stream.as_mut() {
            let canonical = Arc::get_mut(source)
                .expect("prepared source token stream gained a shared view before freeze");
            canonical.attach_shared_path_syntax(Arc::clone(&path_syntax));
            #[cfg(feature = "data_layout_memory_probe")]
            crate::compiler_frontend::instrumentation::record_source_tokens(canonical);
            canonical.freeze_numeric_literals();
            if self.reusable_generic_syntax.entry_ranges.is_none() {
                canonical.freeze_token_sequences();
            }
        }
        Ok(())
    }

    /// Confirm an output crossed its whole-file validation and freeze boundary earlier.
    ///
    /// Already-global synthetic outputs are validated when their final source identity is
    /// rebound. Aggregation uses this constant-time state check so it cannot traverse retained
    /// tokens, headers, clauses or path rows a second time.
    pub(crate) fn require_frozen_path_syntax(&self) -> Result<(), InfrastructureFailure> {
        if matches!(self.path_syntax, PreparedFilePathSyntax::Frozen(_)) {
            return Ok(());
        }

        Err(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "already-global prepared-file output reached aggregation before its path table froze",
        ))
    }

    fn validate_source_rebinding(
        &self,
        provisional_source_file: PathId,
        path_fork: &PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        for header in &self.headers {
            header.validate_required_source_prefixes(provisional_source_file, path_fork)?;
        }
        for fragment in &self.top_level_const_fragments {
            fragment.validate_required_source_prefix(provisional_source_file, path_fork)?;
        }
        Ok(())
    }

    /// Validate the complete retained file before its table becomes immutable and shared.
    ///
    /// WHAT: checks one file identity, one final source scope, valid table handles and every
    ///       retained token-bearing shell that can outlive header preparation.
    /// WHY: this is the last boundary with the whole prepared-file output in one owner. Later
    ///      stages intentionally receive independent header substreams and must not reconstruct
    ///      source ownership, path-row validity or final source identity from those pieces.
    fn validate_file_invariants(
        &self,
        string_table: &StringTable,
        path_fork: &PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        add_frontend_counter(FrontendCounter::PreparedFileInvariantValidationCount, 1);
        let path_syntax = self.path_syntax.table();
        path_syntax.validate_file_owned_locations(self.file_id)?;
        let source_tokens = self.source_token_stream.as_deref();

        validate_dependency_clauses(
            &self.file_dependency_clauses,
            &self.dependency_selections,
            &self.qualified_references,
            path_syntax,
            self.file_id,
            string_table,
            path_fork,
        )?;

        for selection in &self.receiver_method_selections {
            validate_source_span(
                Some(selection.receiver_span),
                self.file_id,
                "facade method selection receiver",
            )?;
            validate_source_span(
                Some(selection.method_span),
                self.file_id,
                "facade method selection method",
            )?;
        }

        for header in &self.headers {
            validate_header(
                header,
                self.file_id,
                self.source_file,
                path_fork,
                source_tokens,
            )?;
        }

        if let Some((_, first, site)) = self.reusable_generic_syntax.duplicate_header {
            validate_source_span(Some(first), self.file_id, "first header declaration")?;
            validate_source_span(Some(site), self.file_id, "deferred duplicate header")?;
        }
        for range in self.reusable_generic_syntax.entry_ranges.iter().flatten() {
            validate_source_range(
                Some(*range),
                source_tokens,
                self.file_id,
                "deferred entry body",
            )?;
        }
        for candidate in &self.reusable_generic_syntax.candidates {
            validate_source_range(
                candidate.statement,
                source_tokens,
                self.file_id,
                "reusable generic candidate",
            )?;
            validate_source_range(
                candidate.prefix_range,
                source_tokens,
                self.file_id,
                "reusable generic prefix",
            )?;
            validate_source_span(
                Some(candidate.span),
                self.file_id,
                "reusable generic declaration",
            )?;
        }

        for fragment in &self.top_level_const_fragments {
            if !path_fork.starts_with(fragment.header_path, self.source_file) {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "top-level const fragment retained a path outside its prepared source file",
                ));
            }
            validate_source_span(
                Some(fragment.span),
                self.file_id,
                "top-level const fragment",
            )?;
            validate_source_span(
                fragment.root_insert.map(|insert| insert.span),
                self.file_id,
                "top-level const fragment insert key",
            )?;
        }
        for document in &self.documents {
            validate_source_range(
                Some(document.template),
                source_tokens,
                self.file_id,
                "documentation",
            )?;
        }
        Ok(())
    }
}
fn validate_dependency_clauses(
    clauses: &[RetainedDependencyClause],
    selections: &[DependencySelection],
    qualified_references: &[QualifiedReferenceOccurrence],
    path_syntax: &PathSyntaxTable,
    file_id: SourceId,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Result<(), InfrastructureFailure> {
    let mut next_selection_start = 0usize;

    for (clause_index, clause) in clauses.iter().enumerate() {
        let expected_ordinal = u32::try_from(clause_index).map_err(|_| {
            InfrastructureFailure::internal(CompilerStage::HeaderParsing,
                "prepared file contains more dependency clauses than its dense shell identity can represent",
            )
        })?;
        validate_dependency_path(&clause.dependency, file_id, string_table, path_fork)?;
        if clause.dependency.dependency_shell_id.ordinal != expected_ordinal {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "retained dependency clause shell ordinal does not match its dense file-local clause position",
            ));
        }

        match &clause.binding {
            DependencyBindingSyntax::Namespace { alias } => {
                if clause.export_mode.is_public() {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::HeaderParsing,
                        "public dependency clause retained a namespace binding instead of direct selections",
                    ));
                }
                if let Some(alias) = alias {
                    validate_source_span(Some(alias.span), file_id, "dependency namespace alias")?;
                }
            }
            DependencyBindingSyntax::DirectSelections { range } => {
                let start = usize::try_from(range.start).map_err(|_| {
                    InfrastructureFailure::internal(
                        CompilerStage::HeaderParsing,
                        "dependency selection range start does not fit usize",
                    )
                })?;
                if start != next_selection_start {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::HeaderParsing,
                        "dependency selection ranges do not partition the file-owned table in clause order",
                    ));
                }
                let selected = range.get(selections)?;
                if selected.is_empty() {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::HeaderParsing,
                        "direct dependency selection clause retained an empty selection range",
                    ));
                }
                for selection in selected {
                    validate_dependency_selection(selection, file_id)?;
                }
                next_selection_start = usize::try_from(range.end).map_err(|_| {
                    InfrastructureFailure::internal(
                        CompilerStage::HeaderParsing,
                        "dependency selection range end does not fit usize",
                    )
                })?;
            }
        }
    }

    if next_selection_start != selections.len() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "file-owned dependency selection table contains unclaimed rows",
        ));
    }

    // Inline qualified occurrences allocate their shells after every authored clause in the same
    // dense ordinal space, so one ordinal can never bind two providers.
    let occurrence_base = u32::try_from(clauses.len()).map_err(|_| {
        InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "prepared file contains more dependency shells than its ordinal identity can represent",
        )
    })?;
    for (occurrence_index, occurrence) in qualified_references.iter().enumerate() {
        let occurrence_index = u32::try_from(occurrence_index).map_err(|_| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "prepared file contains more qualified references than its shell ordinal identity can represent",
            )
        })?;
        let expected_ordinal = occurrence_base
            .checked_add(occurrence_index)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "qualified-reference shell ordinal exceeded its file-local identity",
                )
            })?;
        if occurrence.dependency.dependency_shell_id.source != file_id {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "qualified-reference shell does not use the prepared file's source identity",
            ));
        }
        if occurrence.dependency.dependency_shell_id.ordinal != expected_ordinal {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "qualified-reference shell ordinal does not follow its dense file-local occurrence position",
            ));
        }
        validate_dependency_path(&occurrence.dependency, file_id, string_table, path_fork)?;
        validate_source_span(
            Some(occurrence.dependency.span),
            file_id,
            "qualified-reference path",
        )?;
        validate_source_span(
            Some(occurrence.selected_span),
            file_id,
            "qualified-reference selection",
        )?;
        path_syntax.try_path_for_token(
            occurrence.dependency.path_syntax,
            occurrence.dependency.span,
        )?;
    }
    Ok(())
}

fn validate_dependency_path(
    dependency: &RetainedDependencyPath,
    file_id: SourceId,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Result<(), InfrastructureFailure> {
    if dependency.path == PathId::ROOT {
        return Err(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "retained dependency clause has an empty path",
        ));
    }
    match (&dependency.target, dependency.provider_target.as_ref()) {
        (DependencyTargetKind::Source, None) => {}
        (DependencyTargetKind::Source, Some(_)) => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "source dependency retained an external provider fact",
            ));
        }
        (DependencyTargetKind::ExternalProvider { .. }, Some(provider_target)) => {
            provider_target.validate(
                dependency.path,
                &dependency.target,
                path_fork,
                string_table,
            )?;
        }
        (DependencyTargetKind::ExternalProvider { .. }, None) => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "external provider dependency is missing its checked target fact",
            ));
        }
    }
    validate_source_span(Some(dependency.span), file_id, "dependency path")?;
    if dependency.dependency_shell_id.source == file_id {
        Ok(())
    } else {
        Err(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "dependency shell identity does not match the prepared file identity",
        ))
    }
}

fn validate_dependency_selection(
    selection: &DependencySelection,
    file_id: SourceId,
) -> Result<(), InfrastructureFailure> {
    validate_source_span(Some(selection.source_span), file_id, "dependency selection")?;
    if let Some(alias) = &selection.local_alias {
        validate_source_span(Some(alias.span), file_id, "dependency selection alias")?;
    }
    Ok(())
}
fn validate_header(
    header: &Header,
    file_id: SourceId,
    source_file: PathId,
    path_fork: &PathInternerFork,
    source_tokens: Option<&SourceTokens>,
) -> Result<(), InfrastructureFailure> {
    if header.tokens.source() != file_id {
        return Err(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "retained header token range does not match the prepared file identity",
        ));
    }
    if !path_fork.starts_with(header.declaration_path, source_file) {
        return Err(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "retained header path does not use the prepared file's final source prefix",
        ));
    }
    match source_tokens {
        Some(source) => {
            if matches!(
                header.synthetic_content_payload,
                Some(SyntheticContentPayload::RenderedHtml(_))
            ) {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "RenderedHtml synthetic content retained a canonical token stream",
                ));
            }

            if source.source() != file_id {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "canonical source token owner does not match its prepared file identity",
                ));
            }
            source
                .range(header.tokens.start(), header.tokens.end())
                .map_err(|error| {
                    InfrastructureFailure::internal(
                        CompilerStage::HeaderParsing,
                        format!("retained header token range is invalid: {error:?}"),
                    )
                })?;
            if let Some(sequence) = header.token_sequence {
                source.token_sequence(sequence).map_err(|error| {
                    InfrastructureFailure::internal(
                        CompilerStage::HeaderParsing,
                        format!("retained header token sequence is invalid: {error:?}"),
                    )
                })?;
            }
        }
        None => {
            let payload_is_rendered_html = matches!(
                header.synthetic_content_payload,
                Some(SyntheticContentPayload::RenderedHtml(_))
            );
            if !payload_is_rendered_html
                || !header.tokens.is_empty()
                || header.token_sequence.is_some()
            {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "tokenized header has no canonical source token owner",
                ));
            }
            let HeaderKind::Constant { declaration } = &header.kind else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "payload-only synthetic content header is not a constant",
                ));
            };
            if declaration.initializer_range.is_some()
                || !declaration.initializer_references.is_empty()
            {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "payload-only synthetic content retained parser initializer syntax",
                ));
            }
        }
    }

    if let Some(SyntheticContentPayload::MothTemplate { .. }) = header.synthetic_content_payload {
        let HeaderKind::Constant { declaration } = &header.kind else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "MothTemplate synthetic payload is not attached to a constant",
            ));
        };
        if declaration.initializer_range.is_some() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "MothTemplate synthetic content retained parser initializer syntax",
            ));
        }
    }
    validate_source_span(header.name_span, file_id, "header name")?;
    for hint in &header.local_ordering_hints {
        if hint.origin() == LocalDeclarationOrderingHintOrigin::SourceOwned
            && !path_fork.starts_with(hint.path(), source_file)
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "source-owned declaration ordering hint retained a provisional source prefix",
            ));
        }
    }
    for reference in &header.capacity_references {
        validate_source_span(reference.span, file_id, "header capacity reference")?;
    }
    validate_header_kind(&header.kind, file_id, source_file, path_fork, source_tokens)
}
fn validate_header_kind(
    kind: &HeaderKind,
    file_id: SourceId,
    source_file: PathId,
    path_fork: &PathInternerFork,
    source_tokens: Option<&SourceTokens>,
) -> Result<(), InfrastructureFailure> {
    match kind {
        HeaderKind::Function {
            generic_parameters,
            signature,
            ..
        } => {
            validate_generic_parameters(generic_parameters, file_id)?;
            validate_function_signature(signature, file_id, source_file, path_fork, source_tokens)?;
        }
        HeaderKind::Constant { declaration } => {
            validate_declaration_syntax(declaration, file_id, source_tokens)?;
        }
        HeaderKind::Custom {
            generic_parameters,
            members,
        } => {
            validate_generic_parameters(generic_parameters, file_id)?;
            validate_custom_type(members, file_id, source_file, path_fork, source_tokens)?;
        }
        HeaderKind::TypeAlias { target } => {
            validate_parsed_type_ref(target, file_id)?;
        }
        HeaderKind::ConstTemplate { control_references } => {
            for reference in control_references {
                validate_source_span(reference.span, file_id, "const-template control reference")?;
            }
        }
        HeaderKind::StartFunction { runs } => {
            for run in runs {
                validate_source_range(
                    Some(run.range),
                    source_tokens,
                    file_id,
                    "entry directive run",
                )?;
                for annotation in &run.annotations {
                    validate_source_span(Some(annotation.span), file_id, "entry directive")?;
                    match annotation.kind {
                        PrefixAnnotationKind::Documentation { template } => {
                            validate_source_range(
                                Some(template),
                                source_tokens,
                                file_id,
                                "entry documentation",
                            )?;
                        }
                        PrefixAnnotationKind::Directive {
                            operand: SourceDirectiveOperand::RegionLabel { span, .. },
                            ..
                        } => validate_source_span(Some(span), file_id, "entry region label")?,
                        PrefixAnnotationKind::Directive { .. }
                        | PrefixAnnotationKind::Constraint { .. } => {}
                    }
                }
            }
        }
        HeaderKind::Trait { declaration } => {
            validate_source_span(Some(declaration.name_span), file_id, "trait name")?;
            validate_source_span(Some(declaration.span), file_id, "trait declaration")?;
            validate_constraint_spans(&declaration.constraints, file_id)?;
            for requirement in &declaration.requirements {
                validate_source_span(Some(requirement.span), file_id, "trait requirement name")?;
                match &requirement.kind {
                    TraitRequirementSyntaxKind::Field(annotation) => {
                        validate_parsed_type_ref(annotation, file_id)?;
                    }
                    TraitRequirementSyntaxKind::Method(signature) => validate_function_signature(
                        signature,
                        file_id,
                        source_file,
                        path_fork,
                        source_tokens,
                    )?,
                }
            }
        }
    }
    Ok(())
}

fn validate_generic_parameters(
    parameters: &GenericParameterList,
    file_id: SourceId,
) -> Result<(), InfrastructureFailure> {
    for parameter in &parameters.parameters {
        validate_source_span(parameter.span, file_id, "generic parameter")?;
        validate_source_span(parameter.limit_span, file_id, "generic parameter limit")?;
    }
    Ok(())
}

fn validate_function_signature(
    signature: &FunctionSignatureSyntax,
    file_id: SourceId,
    source_file: PathId,
    path_fork: &PathInternerFork,
    source_tokens: Option<&SourceTokens>,
) -> Result<(), InfrastructureFailure> {
    validate_constraint_spans(&signature.constraints, file_id)?;
    for parameter in &signature.parameters {
        validate_signature_member(parameter, file_id, source_file, path_fork, source_tokens)?;
    }
    validate_return_contract(&signature.return_contract, file_id)
}

fn validate_constraint_spans(
    constraints: &RequiredConstraints,
    file_id: SourceId,
) -> Result<(), InfrastructureFailure> {
    for span in constraints.spans() {
        validate_source_span(Some(span), file_id, "callable constraint")?;
    }
    Ok(())
}

fn validate_return_contract(
    contract: &FunctionReturnContractSyntax,
    file_id: SourceId,
) -> Result<(), InfrastructureFailure> {
    match contract {
        FunctionReturnContractSyntax::Returns(return_slots) => {
            for return_slot in return_slots {
                validate_source_span(return_slot.value.span, file_id, "function return")?;
                validate_parsed_type_ref(&return_slot.value.type_annotation, file_id)?;
            }
        }
        FunctionReturnContractSyntax::Never => {}
    }
    Ok(())
}
fn validate_signature_member(
    member: &SignatureMemberSyntax,
    file_id: SourceId,
    source_file: PathId,
    path_fork: &PathInternerFork,
    source_tokens: Option<&SourceTokens>,
) -> Result<(), InfrastructureFailure> {
    if !path_fork.starts_with(member.id, source_file) {
        return Err(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "retained declaration member path does not use the prepared file's final source prefix",
        ));
    }
    validate_source_span(member.span, file_id, "declaration member")?;
    match &member.kind {
        SignatureMemberKind::DeclaredType(annotation) => {
            validate_parsed_type_ref(annotation, file_id)?
        }
        SignatureMemberKind::Inline(members) => {
            validate_custom_type(members, file_id, source_file, path_fork, source_tokens)?;
        }
        SignatureMemberKind::Callback(callback) => {
            validate_source_span(Some(callback.opening), file_id, "callback opening brace")?;
            validate_source_span(Some(callback.closing), file_id, "callback closing brace")?;
            validate_constraint_spans(&callback.constraints, file_id)?;
            if let Some(retention) = &callback.retention {
                validate_source_span(
                    Some(retention.keyword_span),
                    file_id,
                    "callback retention keyword",
                )?;
                validate_source_span(
                    Some(retention.destination_span),
                    file_id,
                    "callback retention destination",
                )?;
            }
            for parameter in &callback.parameters {
                validate_signature_member(
                    parameter,
                    file_id,
                    source_file,
                    path_fork,
                    source_tokens,
                )?;
            }
            validate_return_contract(&callback.return_contract, file_id)?;
        }
    }
    match member.default {
        None => Ok(()),
        Some(SignatureDefaultTokens::Range(range)) => {
            validate_source_range(Some(range), source_tokens, file_id, "member default")
        }
        Some(default @ SignatureDefaultTokens::Sequence(_)) => {
            let source = source_tokens.ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "member default has no canonical source token owner",
                )
            })?;
            default.view(source)?;
            Ok(())
        }
    }
}

fn validate_custom_type(
    members: &CustomTypeSyntax,
    file_id: SourceId,
    source_file: PathId,
    path_fork: &PathInternerFork,
    source_tokens: Option<&SourceTokens>,
) -> Result<(), InfrastructureFailure> {
    if let Some(field) = &members.untyped_field_reference {
        validate_source_span(field.name_span, file_id, "untyped field")?;
        validate_source_span(field.reference_span, file_id, "untyped field reference")?;
    }
    for field in &members.fields {
        validate_signature_member(field, file_id, source_file, path_fork, source_tokens)?;
    }
    for variant in &members.variants {
        validate_source_span(variant.span, file_id, "custom variant")?;
        for field in &variant.fields {
            validate_signature_member(field, file_id, source_file, path_fork, source_tokens)?;
        }
    }
    Ok(())
}

fn validate_declaration_syntax(
    declaration: &DeclarationSyntax,
    file_id: SourceId,
    source_tokens: Option<&SourceTokens>,
) -> Result<(), InfrastructureFailure> {
    validate_source_span(declaration.span, file_id, "declaration shell")?;
    validate_parsed_type_ref(&declaration.type_annotation, file_id)?;
    if let Some(contract) = &declaration.config_contract {
        validate_source_span(Some(contract.marker_span), file_id, "config marker")?;
    }
    validate_source_range(
        declaration.initializer_range,
        source_tokens,
        file_id,
        "declaration initializer",
    )?;
    for reference in &declaration.initializer_references {
        validate_source_span(reference.span, file_id, "declaration initializer reference")?;
    }
    Ok(())
}

fn validate_parsed_type_ref(
    type_ref: &ParsedTypeRef,
    file_id: SourceId,
) -> Result<(), InfrastructureFailure> {
    match type_ref {
        ParsedTypeRef::Inferred => {}
        ParsedTypeRef::Named { span, .. }
        | ParsedTypeRef::Qualified { span, .. }
        | ParsedTypeRef::BuiltinBool { span }
        | ParsedTypeRef::BuiltinChar { span }
        | ParsedTypeRef::BuiltinFixedScalar { span, .. }
        | ParsedTypeRef::BuiltinNumber { span, .. }
        | ParsedTypeRef::This { span } => {
            validate_source_span(*span, file_id, "parsed type")?;
        }
        ParsedTypeRef::Applied {
            base,
            arguments,
            span,
        } => {
            validate_parsed_type_ref(base, file_id)?;
            for argument in arguments {
                validate_parsed_type_ref(argument, file_id)?;
            }
            validate_source_span(*span, file_id, "applied type")?;
        }
        ParsedTypeRef::Collection {
            element,
            span,
            fixed_capacity,
        } => {
            validate_parsed_type_ref(element, file_id)?;
            validate_source_span(*span, file_id, "collection type")?;
            if let Some(capacity) = fixed_capacity {
                match capacity {
                    ParsedCollectionCapacity::Literal { span, .. }
                    | ParsedCollectionCapacity::BareConstant { span, .. } => {
                        validate_source_span(*span, file_id, "collection capacity")?;
                    }
                }
            }
        }
        ParsedTypeRef::Map {
            key, value, span, ..
        } => {
            validate_parsed_type_ref(key, file_id)?;
            validate_parsed_type_ref(value, file_id)?;
            validate_source_span(*span, file_id, "map type")?;
        }
        ParsedTypeRef::Optional { inner, span, .. } => {
            validate_parsed_type_ref(inner, file_id)?;
            validate_source_span(*span, file_id, "optional type")?;
        }
    }
    Ok(())
}

fn validate_source_range(
    range: Option<TokenRange>,
    source_tokens: Option<&SourceTokens>,
    file_id: SourceId,
    role: &str,
) -> Result<(), InfrastructureFailure> {
    let Some(range) = range else {
        return Ok(());
    };
    if range.source() != file_id {
        return Err(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("{role} range does not use the prepared file's source identity"),
        ));
    }
    let source = source_tokens.ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("{role} range has no canonical source token owner"),
        )
    })?;
    source.range(range.start(), range.end()).map_err(|error| {
        InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("{role} range is invalid: {error:?}"),
        )
    })?;
    Ok(())
}

fn validate_source_span(
    span: Option<SourceSpan>,
    expected_source: SourceId,
    role: &str,
) -> Result<(), InfrastructureFailure> {
    if let Some(span) = span
        && span.source() != expected_source
    {
        return Err(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("{role} span does not use the prepared file's source identity"),
        ));
    }
    Ok(())
}

impl FileFrontendPrepareError {
    /// Remap every interned string owned by this failed per-file output into the merged global
    /// string table.
    ///
    /// Per-file frontend preparation uses local string tables. The diagnostic's strings must
    /// resolve through the global table; source identity and span ownership remain source-local.
    // Called when merging per-file frontend outputs into the module-wide compilation.
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        // Keep failed-file diagnostics on the same identity fast path as successful outputs.
        if remap.is_identity() {
            return;
        }

        self.diagnostic.remap_string_ids(remap);
    }
}

// Shared file-level state that stays live while one source file is being split into headers.
pub(super) struct HeaderParseContext<'a> {
    pub file_role: FileRole,
    pub is_config_file: bool,
    pub config_dependencies: Option<super::file_dependency_clauses::ConfigDependencyValidation>,
    /// Frontend directive definitions used for source-directive recognition.
    ///
    /// WHAT: the immutable built-in registry the tokenizer also uses; registry clones share their
    ///       spec storage.
    /// WHY: the header walk checks each recognised `$name` token's eligible context without a
    ///      second directive-name list.
    pub style_directives: StyleDirectiveRegistry,
    pub string_table: &'a mut StringTable,
    pub path_fork: &'a mut PathInternerFork,
    pub span_builder: &'a mut ExtendedSpanBuilder,
    /// The source-owned path rows used by dependency parsing and its syntax-rejection diagnostics.
    ///
    /// WHAT: remains separate from the canonical token owner until output freeze.
    /// WHY: path rows are mutable preparation state and must not be recovered from token storage.
    pub path_syntax: Arc<PathSyntaxTable>,
    /// Module-wide base offset for const-template synthetic names in this file.
    ///
    /// WHY: const-template names must be unique across the module; each file's parser
    /// starts numbering from this offset so later aggregation does not need to renumber.
    pub const_template_offset: usize,
    /// Entry-file base offset for runtime-fragment insertion indices in this file.
    ///
    /// WHY: only active module roots produce runtime fragments, but passing the offset keeps
    /// per-file preparation deterministic even if the caller changes ordering later.
    pub runtime_fragment_offset: usize,
}

// Shared per-header builder inputs that stay stable while one declaration is classified.
pub(super) struct HeaderBuildContext<'a> {
    pub(super) pending_defaults: &'a mut Vec<PendingSignatureDefault>,
    pub source_file: PathId,
    pub file_dependency_clauses: &'a [RetainedDependencyClause],
    pub dependency_selections: &'a [DependencySelection],
    pub string_table: &'a mut StringTable,
    pub path_fork: &'a mut PathInternerFork,
    pub file_role: FileRole,
}
