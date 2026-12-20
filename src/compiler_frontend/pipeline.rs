//! The frontend stage facade.
//!
//! WHAT: one value borrowing immutable build services while owning the string table, options and
//!       the thin per-stage calls that read them.
//! WHY: the stage owners each need a different slice of the same immutable context. Holding it
//!       once keeps a service's flow readable as named stage calls instead of a growing argument
//!       list threaded through each one.
//!
//! This is not a production entry point. The services in `module_compilation` and
//! `single_source_compilation` decide which stages run and in what order.
//!
//! Visibility follows that split. Tokenization and per-file preparation are crate-visible because
//! Stage 0 legitimately prepares source before any module is ready. Every semantic stage —
//! ordering, AST, HIR and borrow validation — is visible only inside `compiler_frontend`, so build
//! or project code cannot assemble a semantic sequence of its own.

use crate::builder_surface::SourceFileKind;
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
#[cfg(test)]
use crate::compiler_frontend::analysis::borrow_checker::{
    BorrowCheckReport, check_borrows_cold as run_borrow_checker,
};
use crate::compiler_frontend::arena::FrontendArenaCapacityEstimate;
use crate::compiler_frontend::ast::ast_nodes::AstFunctionIdentity;
use crate::compiler_frontend::ast::{
    Ast, AstBuildContext, AstBuildInput, AstBuildResult, FileValueResolutionServices,
    Stage0ResolutionFacts,
};
use crate::compiler_frontend::builder_root_slots::BuilderRootSlotSchema;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, PreparedFailure};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::SourceTokenOwner;
use crate::compiler_frontend::headers::moth_template_prepare::prepare_moth_template_file;
use crate::compiler_frontend::headers::parse_file_headers::{
    BoundModuleHeaders, FileFrontendPrepareError, FileFrontendPrepareFailure, HeaderParseOptions,
    SourcePreparationDelta, parse_file_headers_with_table,
};
use crate::compiler_frontend::headers::plain_markdown_prepare::{
    PlainMarkdownPrepareInput, prepare_plain_markdown_file,
};
use crate::compiler_frontend::hir::functions::HirFunctionOriginLookup;
use crate::compiler_frontend::hir::hir_builder::lower_module_with_owner;
#[cfg(test)]
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::module_compilation::{
    AstRecoveryPolicy, FrontendOptions, ProviderMaterialisationRegistry,
};
use crate::compiler_frontend::module_dependencies::{
    ContentSourceTargets, SortedHeaders, resolve_module_dependencies,
};
use crate::compiler_frontend::module_metadata::HirLoweringResult;
use crate::compiler_frontend::paths::file_references::ResolvedFileReferenceTable;
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::path_resolution::ProjectPathResolver;
use crate::compiler_frontend::paths::path_syntax::PathSyntaxTable;
use crate::compiler_frontend::semantic_identity::{OriginTraitId, StableModuleOriginIdentity};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, FrozenIdentityHandle, SourceDatabase, SourceDatabaseError, SourceId,
    SpanResolutionSources,
};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::lexer::tokenize;
use crate::compiler_frontend::tokenizer::tokens::TokenizerEntryMode;
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

// WHAT: route the per-path preparation observer to test-owned storage only in test builds.
// WHY: `synthetic_preparation_*` and repeated-template tests assert that each path is prepared
// exactly once and retained snapshots are never prepared again; the shipping fallback is inline.
#[cfg(test)]
#[path = "pipeline_test_support.rs"]
pub(crate) mod test_support;

#[cfg(not(test))]
mod test_support {
    use super::{SourceDatabase, SourceId};

    #[inline(always)]
    pub(super) fn record_prepare(_source_files: &SourceDatabase, _source_id: SourceId) {}
}
pub(crate) struct CompilerFrontend<'a> {
    /// The shared registry handle remains owned by the enclosing compilation boundary.
    pub(crate) external_package_registry: &'a Arc<ExternalPackageRegistry>,
    pub(crate) style_directives: &'a StyleDirectiveRegistry,
    pub(crate) string_table: StringTable,
    /// Module-local path delta forked from the boundary builder. Semantic stages intern no
    /// `PathId`s in this slice; the fork travels to the merge tail so string deltas merge
    /// before path nodes.
    pub(crate) path_fork: PathInternerFork,
    pub(crate) project_path_resolver: Option<&'a ProjectPathResolver>,
    pub(crate) options: FrontendOptions,
    /// Immutable source identities registered once by the enclosing compilation boundary and
    /// shared, never copied, by every module compiled inside it.
    pub(crate) source_files: &'a Arc<SourceDatabase>,
}

impl<'a> CompilerFrontend<'a> {
    pub(crate) fn new(
        options: FrontendOptions,
        string_table: StringTable,
        path_fork: PathInternerFork,
        style_directives: &'a StyleDirectiveRegistry,
        external_package_registry: &'a Arc<ExternalPackageRegistry>,
        project_path_resolver: Option<&'a ProjectPathResolver>,
        source_files: &'a Arc<SourceDatabase>,
    ) -> Self {
        // Callers must supply a fork minted from this source database: standalone fixtures fork
        // from an empty table only when `source_files` is empty. A mismatched base would let
        // tokenizers resolve registered logical paths through the wrong identity table, so this
        // constructor fails loudly instead of repairing the fork.
        assert!(
            path_fork.len() >= source_files.paths().len(),
            "CompilerFrontend requires a path fork carrying the authoritative source-table \
             prefix: expected at least {} paths, got {}",
            source_files.paths().len(),
            path_fork.len(),
        );
        Self {
            external_package_registry,
            style_directives,
            string_table,
            path_fork,
            project_path_resolver,
            options,
            source_files,
        }
    }
}

/// Shared immutable inputs used while one source file is prepared against a local string table.
///
/// WHAT: collects the frontend-owned registries and header-parse options needed by tokenization
/// and header parsing.
/// WHY: parallel file preparation passes this context by shared reference to Rayon workers without
/// giving them mutable access to the module-global string table.
pub(crate) struct FrontendFilePrepareContext<'a> {
    pub(crate) source_files: &'a SourceDatabase,
    pub(crate) style_directives: &'a StyleDirectiveRegistry,
    pub(crate) options: &'a HeaderParseOptions<'a>,
}

/// Borrowed per-file source payload for frontend preparation.
///
/// WHAT: one variant per source kind. Moth carries the canonical `SourceTokenOwner` and its
/// separate preparing path table from the single Stage 0 lexical pass; Moth template and
/// PlainMarkdown borrow the exact source snapshot retained by the compilation boundary.
/// WHY: the variant makes the source-kind/token relationship unrepresentable as an invalid state.
///
/// The build system borrows source text from the immutable source database for the duration of
/// preparation. Direct single-source APIs can borrow their caller-owned request text as well.
pub(crate) enum FrontendFilePrepareSource<'a> {
    Moth {
        owner: SourceTokenOwner,
        path_syntax: Arc<PathSyntaxTable>,
    },
    MothTemplate {
        source_code: &'a str,
    },
    PlainMarkdown {
        source_code: &'a str,
    },
}

/// Per-file source payload and numbering offsets for local frontend preparation.
///
/// WHAT: keeps the state-safe source variant and synthetic-fragment offsets together for one
/// worker item.
/// WHY: grouping these inputs keeps the preparation API explicit without a broad argument list.
pub(crate) struct FrontendFilePrepareInput<'a> {
    pub(crate) source: FrontendFilePrepareSource<'a>,
    pub(crate) source_id: SourceId,
    pub(crate) span_builder: ExtendedSpanBuilder,
    pub(crate) const_template_offset: usize,
    pub(crate) runtime_fragment_offset: usize,
}

/// Everything `headers_to_ast` needs to build one module's AST.
///
/// WHAT: the sorted header set, the preparation-anchor path, arena estimate and the Stage 0
///       file-value facts AST interprets for value-position paths.
/// WHY: the stage outgrew a readable positional list once Stage 0 resolution joined it, and a
///      named group keeps every call site self-describing instead of eight bare positions.
pub(crate) struct AstBuildRequest<'a> {
    pub(crate) sorted: SortedHeaders,
    /// The module's preparation-anchor path. It locates the AST entry directory and carries no
    /// entry/start authority.
    pub(crate) module_anchor_path: &'a Path,
    /// Whether preparation synthesized the compiler-owned entry `start` body.
    pub(crate) synthesizes_entry_start: bool,
    pub(crate) capacity_estimate: FrontendArenaCapacityEstimate,
    pub(crate) resolved_file_references: ResolvedFileReferenceTable,
    pub(crate) module_origin: Option<StableModuleOriginIdentity>,
    pub(crate) source_module_origins:
        Option<Arc<crate::compiler_frontend::source_module_origin::SourceModuleOriginTable>>,
    pub(crate) public_source_trait_origins: Arc<FxHashMap<PathId, OriginTraitId>>,
    pub(crate) build_config_values:
        Arc<crate::compiler_frontend::build_config::ResolvedBuildConfigMap>,
    /// Named destinations the active builder registers for direct top-level const contributions.
    pub(crate) builder_root_slots: Option<&'a BuilderRootSlotSchema>,
    /// Provider materialisation contexts published earlier in this boundary.
    pub(crate) provider_materialisations: Option<&'a ProviderMaterialisationRegistry>,
}

/// Resolve the registered logical path and source identity for one prepared source path.
///
/// Every production preparation owner registers its candidate before handing it to the frontend,
/// so an unregistered source is a compiler invariant failure rather than a path that can receive
/// a fabricated identity. Filesystem paths remain in `SourceDatabase` and are not copied onto
/// token owners or prepared outputs.
#[cfg(test)]
fn source_identity_facts(
    source_files: &SourceDatabase,
    source_path: &Path,
    path_fork: &mut PathInternerFork,
) -> Result<(PathId, SourceId), FileFrontendPrepareFailure> {
    let record = source_files
        .get_by_canonical_path(source_path)
        .ok_or_else(|| {
            FileFrontendPrepareFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::SourceLoading,
                format!("source {source_path:?} was not registered before frontend preparation"),
            ))
        })?;
    let source_id = record.id;
    let logical_path = source_files
        .logical_path_in_fork(source_id, path_fork)
        .map_err(|error| match error {
            // Re-interning the authored source's logical path is an authored allocation: the
            // project's path table ran out while naming its own source, so the failure reaches
            // the typed source-capacity diagnostic lane instead of the infrastructure lane.
            SourceDatabaseError::Capacity(capacity) => {
                FileFrontendPrepareFailure::Diagnosed(FileFrontendPrepareError {
                    warnings: DiagnosticBag::new(),
                    diagnostic: token_lexical::source_span_capacity(
                        0,
                        u32::MAX,
                        capacity.resource(),
                        None,
                    ),
                })
            }
            SourceDatabaseError::Infrastructure(error) => {
                FileFrontendPrepareFailure::Infrastructure(error)
            }
        })?;

    Ok((logical_path, source_id))
}

/// Resolve the authoritative logical path for a registered source identity.
fn source_identity_facts_for_id(
    source_files: &SourceDatabase,
    source_id: SourceId,
    path_fork: &mut PathInternerFork,
) -> Result<PathId, FileFrontendPrepareFailure> {
    source_files.get(source_id).ok_or_else(|| {
        FileFrontendPrepareFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::SourceLoading,
            format!(
                "source identity {} was not registered before frontend preparation",
                source_id.index()
            ),
        ))
    })?;
    source_files
        .logical_path_in_fork(source_id, path_fork)
        .map_err(|error| match error {
            SourceDatabaseError::Capacity(capacity) => {
                FileFrontendPrepareFailure::Diagnosed(FileFrontendPrepareError {
                    warnings: DiagnosticBag::new(),
                    diagnostic: token_lexical::source_span_capacity(
                        0,
                        u32::MAX,
                        capacity.resource(),
                        None,
                    ),
                })
            }
            SourceDatabaseError::Infrastructure(error) => {
                FileFrontendPrepareFailure::Infrastructure(error)
            }
        })
}

/// Resolve the authoritative logical path for a canonical Moth token owner.
fn source_identity_facts_for_owner(
    source_files: &SourceDatabase,
    owner: &SourceTokenOwner,
    expected_source_id: SourceId,
    path_fork: &mut PathInternerFork,
) -> Result<PathId, FileFrontendPrepareFailure> {
    let source_id = owner.source_id();
    if source_id != expected_source_id {
        return Err(FileFrontendPrepareFailure::Infrastructure(
            InfrastructureFailure::internal(
                CompilerStage::SourceLoading,
                format!(
                    "canonical Moth token owner identity {} does not match its preparation slot {}",
                    source_id.index(),
                    expected_source_id.index(),
                ),
            ),
        ));
    }
    source_files.get(source_id).ok_or_else(|| {
        FileFrontendPrepareFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::SourceLoading,
            format!(
                "canonical Moth token owner {} was not registered before frontend preparation",
                source_id.index()
            ),
        ))
    })?;
    source_files
        .logical_path_in_fork(source_id, path_fork)
        .map_err(|error| match error {
            SourceDatabaseError::Capacity(capacity) => {
                FileFrontendPrepareFailure::Diagnosed(FileFrontendPrepareError {
                    warnings: DiagnosticBag::new(),
                    diagnostic: token_lexical::source_span_capacity(
                        0,
                        u32::MAX,
                        capacity.resource(),
                        None,
                    ),
                })
            }
            SourceDatabaseError::Infrastructure(error) => {
                FileFrontendPrepareFailure::Infrastructure(error)
            }
        })
}

impl CompilerFrontend<'static> {
    // -----------------------------
    //  TOKENIZER
    // -----------------------------
    /// Tokenize source text against an explicitly supplied string table.
    ///
    /// WHAT: resolves source file identity and runs tokenization without assuming ownership of the
    ///       string table. This allows per-file tokenization against local string-table forks.
    /// WHY: parallel and fork-based frontend preparation need to tokenize independently before
    ///      merging deltas back into the module/global table.
    #[cfg(test)]
    #[allow(
        clippy::too_many_arguments,
        reason = "pipeline tokenization keeps the source database, directives, source text, module path, entry mode, and mutable string/path/span state as separate borrows"
    )]
    pub(crate) fn tokenize_source(
        source_files: &SourceDatabase,
        style_directives: &StyleDirectiveRegistry,
        source_code: &str,
        module_path: &Path,
        tokenizer_entry_mode: TokenizerEntryMode,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
        span_builder: &mut ExtendedSpanBuilder,
    ) -> Result<(SourceTokenOwner, Arc<PathSyntaxTable>), FileFrontendPrepareFailure> {
        let (logical_path, source_id) =
            source_identity_facts(source_files, module_path, path_fork)?;
        Self::tokenize_source_with_identity(
            style_directives,
            source_code,
            logical_path,
            tokenizer_entry_mode,
            string_table,
            path_fork,
            source_id,
            span_builder,
        )
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "identity-bound tokenization keeps the directives, source text, logical path, entry mode, mutable string/path/span state, and source identity explicit"
    )]
    fn tokenize_source_with_identity(
        style_directives: &StyleDirectiveRegistry,
        source_code: &str,
        logical_path: PathId,
        tokenizer_entry_mode: TokenizerEntryMode,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
        source_id: SourceId,
        span_builder: &mut ExtendedSpanBuilder,
    ) -> Result<(SourceTokenOwner, Arc<PathSyntaxTable>), FileFrontendPrepareFailure> {
        let tokenized = tokenize(
            source_code,
            logical_path,
            tokenizer_entry_mode,
            style_directives,
            string_table,
            path_fork,
            source_id,
            span_builder,
        )
        .map_err(FileFrontendPrepareFailure::from_tokenization)?;
        if tokenized.logical_path != logical_path || tokenized.file_id != source_id {
            return Err(FileFrontendPrepareFailure::Infrastructure(
                InfrastructureFailure::internal(
                    CompilerStage::Tokenization,
                    "lexer source identity does not match its registered preparation identity",
                ),
            ));
        }
        let owner = SourceTokenOwner::new(tokenized.tokens);
        Ok((owner, tokenized.path_syntax))
    }

    /// Prepare one source file against a caller-provided local string table.
    ///
    /// WHAT: parses retained Moth tokens, tokenizes and prepares Moth template, or prepares plain
    ///       Markdown without merge/remap so callers can run file work in parallel.
    /// WHY: parallel frontend preparation needs each worker to own its local table without shared
    ///      mutable access to the module-global table, while Stage 0 remains the sole tokenizer
    pub(crate) fn prepare_file_frontend_local(
        context: &FrontendFilePrepareContext<'_>,
        input: FrontendFilePrepareInput<'_>,
        local_string_table: &mut StringTable,
        local_path_fork: &mut PathInternerFork,
    ) -> SourcePreparationDelta {
        add_frontend_counter(FrontendCounter::FilePreparationPassCount, 1);
        test_support::record_prepare(context.source_files, input.source_id);

        let FrontendFilePrepareInput {
            source,
            source_id,
            span_builder,
            const_template_offset,
            runtime_fragment_offset,
        } = input;
        let file_id = source_id;
        let mut span_builder = span_builder;
        let result = (|| match source {
            FrontendFilePrepareSource::PlainMarkdown { source_code } => {
                let source_file =
                    source_identity_facts_for_id(context.source_files, file_id, local_path_fork)?;
                prepare_plain_markdown_file(
                    PlainMarkdownPrepareInput {
                        source_code,
                        source_file,
                        file_id,
                    },
                    local_string_table,
                    local_path_fork,
                )
                .map_err(FileFrontendPrepareFailure::Infrastructure)
            }
            FrontendFilePrepareSource::Moth { owner, path_syntax } => {
                let source_file = source_identity_facts_for_owner(
                    context.source_files,
                    &owner,
                    file_id,
                    local_path_fork,
                )?;
                parse_file_headers_with_table(
                    owner,
                    source_file,
                    path_syntax,
                    context.options,
                    local_string_table,
                    local_path_fork,
                    const_template_offset,
                    runtime_fragment_offset,
                    &mut span_builder,
                )
            }
            FrontendFilePrepareSource::MothTemplate { source_code } => {
                let source_file =
                    source_identity_facts_for_id(context.source_files, file_id, local_path_fork)?;
                // Moth template is tokenized exactly once by its template-body preparation path.
                let tokenizer_entry_mode =
                    match TokenizerEntryMode::for_source_file_kind(SourceFileKind::MothTemplate) {
                        Some(mode) => mode,
                        None => crate::compiler_bug!(
                            CompilerStage::Tokenization,
                            "Moth template has a tokenizer entry mode"
                        ),
                    };
                let (owner, path_syntax) = Self::tokenize_source_with_identity(
                    context.style_directives,
                    source_code,
                    source_file,
                    tokenizer_entry_mode,
                    local_string_table,
                    local_path_fork,
                    file_id,
                    &mut span_builder,
                )?;

                prepare_moth_template_file(
                    owner,
                    source_file,
                    path_syntax,
                    context.style_directives,
                    local_string_table,
                    local_path_fork,
                )
            }
        })();
        SourcePreparationDelta {
            file_id,
            span_builder,
            result,
        }
    }
}

impl<'a> CompilerFrontend<'a> {
    // ---------------------------
    //  DEPENDENCY SORTING
    // ---------------------------
    pub(in crate::compiler_frontend) fn sort_headers(
        &mut self,
        headers: BoundModuleHeaders,
        resolved_file_references: &ResolvedFileReferenceTable,
    ) -> Result<SortedHeaders, PreparedFailure> {
        // Content-source ordering edges resolve through Stage 0's canonical targets, which this
        // compiler instance already retains as the module source identities.
        let content_source_targets = ContentSourceTargets::from_resolved_references(
            resolved_file_references,
            self.source_files.as_ref(),
            &mut self.string_table,
            &mut self.path_fork,
        )?;

        resolve_module_dependencies(
            headers,
            &content_source_targets,
            &mut self.string_table,
            &mut self.path_fork,
        )
    }

    pub(in crate::compiler_frontend) fn headers_to_ast(
        &mut self,
        request: AstBuildRequest<'_>,
        #[cfg(feature = "timers")] timing_context: Option<crate::timing::TimingContext>,
    ) -> Result<AstBuildResult, PreparedFailure> {
        let AstBuildRequest {
            sorted,
            module_anchor_path,
            synthesizes_entry_start,
            capacity_estimate,
            resolved_file_references,
            module_origin,
            source_module_origins,
            public_source_trait_origins,
            build_config_values,
            builder_root_slots,
            provider_materialisations,
        } = request;

        let entry_dir = match self.source_files.get_by_canonical_path(module_anchor_path) {
            Some(identity) => identity.logical_path,
            None => {
                let error = InfrastructureFailure::internal(
                    CompilerStage::SourceLoading,
                    format!(
                        "module anchor {module_anchor_path:?} was not registered before AST construction"
                    ),
                );
                return Err(PreparedFailure::Infrastructure(error.into()));
            }
        };

        let frozen_identity_handle = module_origin
            .as_ref()
            .map(|origin| FrozenIdentityHandle::for_domain(origin.package().clone()))
            .unwrap_or_else(FrozenIdentityHandle::new);
        let file_value_resolution = Some(Rc::new(FileValueResolutionServices {
            stage0_resolution_facts: Some(Arc::new(Stage0ResolutionFacts::ordinary(
                resolved_file_references,
                Arc::clone(self.source_files),
            ))),
            module_resources: Rc::new(RefCell::new(ModuleResourceTable::new())),
            qualified_reference_targets: Arc::clone(
                &sorted.binding_environment.qualified_reference_targets,
            ),
            module_origin,
            literal_domain: source_module_origins.map(|origins| {
                // Reached facades in a flattened unit do not publish the selected root's
                // interface. Their same-named declarations retain their owned-source identity.
                let mut public_paths: rustc_hash::FxHashSet<_> = sorted
                    .module_symbols
                    .module_root_public_exports
                    .iter()
                    .filter(|(root, _)| !origins.is_synthetic() || **root == entry_dir)
                    .flat_map(|(_, entries)| entries.iter())
                    .chain(
                        sorted
                            .module_symbols
                            .source_package_public_exports
                            .values()
                            .filter(|_| !origins.is_synthetic())
                            .flat_map(|entries| entries.iter()),
                    )
                    .filter_map(|entry| entry.target.source_path().copied())
                    .collect();
                if origins.is_synthetic() {
                    for header in &sorted.headers {
                        if matches!(
                            header.file_role,
                            crate::compiler_frontend::headers::parse_file_headers::FileRole::ReachedApiFacadeRoot(_)
                        ) {
                            public_paths.remove(&header.declaration_path);
                        }
                    }
                }
                crate::compiler_frontend::ast::LiteralDomain::Source {
                    origins,
                    public_paths: Arc::new(public_paths),
                }
            }),
            public_source_trait_origins,
            frozen_identity_handle,
        }));
        Ast::new(
            AstBuildInput {
                source_build_config_contract_names: Arc::new(
                    sorted
                        .source_build_config_contracts
                        .iter()
                        .map(|contract| contract.name.clone())
                        .collect(),
                ),
                recovery_policy: AstRecoveryPolicy::from_frontend_options(&self.options),
                headers: sorted.headers,
                source_token_owners: sorted.source_token_owners,
                module_symbols: sorted.module_symbols,
                binding_environment: sorted.binding_environment,
                top_level_const_fragments: sorted.top_level_const_fragments,
            },
            AstBuildContext {
                external_package_registry: Arc::clone(self.external_package_registry),
                style_directives: self.style_directives,
                string_table: &mut self.string_table,
                path_fork: &mut self.path_fork,
                synthesizes_entry_start,
                entry_dir,
                file_value_resolution,
                config_resolution: None,
                build_config_values,
                builder_root_slots,
                provider_materialisations,
                template_const_loop_iteration_limit: self
                    .options
                    .template_const_loop_iteration_limit,
                const_execution_limits: self.options.const_execution_limits,
                capacity_estimate,
                #[cfg(feature = "timers")]
                timing_context,
                #[cfg(feature = "timers")]
                timing_metric_family:
                    crate::compiler_frontend::ast::AstTimingMetricFamily::Frontend,
            },
        )
    }

    // -----------------------------
    //  HIR GENERATION
    // -----------------------------
    #[cfg(test)]
    pub(in crate::compiler_frontend) fn generate_hir(
        &mut self,
        ast: Ast,
        function_origin_lookup: HirFunctionOriginLookup,
        module_resources: Option<Rc<RefCell<ModuleResourceTable>>>,
        capacity_estimate: FrontendArenaCapacityEstimate,
    ) -> Result<HirLoweringResult, PreparedFailure> {
        self.generate_hir_with_owner(
            ast,
            function_origin_lookup,
            module_resources,
            capacity_estimate,
            None,
            None,
        )
    }

    pub(in crate::compiler_frontend) fn generate_hir_with_owner(
        &mut self,
        ast: Ast,
        function_origin_lookup: HirFunctionOriginLookup,
        module_resources: Option<Rc<RefCell<ModuleResourceTable>>>,
        capacity_estimate: FrontendArenaCapacityEstimate,
        frozen_identity_handle: Option<&FrozenIdentityHandle>,
        prior_diagnostics: Option<&mut DiagnosticBag>,
    ) -> Result<HirLoweringResult, PreparedFailure> {
        let static_if_function_provenance = ast.static_if_function_provenance.clone();
        let span_sources = SpanResolutionSources::new(
            Some(self.source_files.as_ref()),
            frozen_identity_handle.and_then(FrozenIdentityHandle::get),
        );
        let mut result = lower_module_with_owner(
            ast,
            &mut self.string_table,
            &mut self.path_fork,
            function_origin_lookup,
            module_resources,
            capacity_estimate,
            self.external_package_registry.as_ref(),
            frozen_identity_handle,
            prior_diagnostics,
            span_sources,
        )?;
        for (identity, provenance) in static_if_function_provenance {
            let function_id = match identity {
                AstFunctionIdentity::Authored(function_path) => {
                    let Some(function_id) =
                        result.hir_module.functions.iter().find_map(|function| {
                            (result.hir_module.side_table.function_name_path(function.id)
                                == Some(function_path))
                            .then_some(function.id)
                        })
                    else {
                        return Err(PreparedFailure::from(InfrastructureFailure::internal(
                            CompilerStage::HirConstruction,
                            format!(
                                "Static configuration provenance has no lowered HIR function for path {:?}",
                                function_path
                            ),
                        )));
                    };
                    function_id
                }
                AstFunctionIdentity::Entry => result.hir_module.start_function.ok_or_else(|| {
                    PreparedFailure::from(InfrastructureFailure::internal(
                        CompilerStage::HirConstruction,
                        "Static configuration provenance belongs to an entry body that HIR did not lower",
                    ))
                })?,
            };
            let Some(existing_provenance) =
                result.hir_module.function_provenance.get_mut(&function_id)
            else {
                return Err(PreparedFailure::from(InfrastructureFailure::internal(
                    CompilerStage::HirConstruction,
                    format!(
                        "HIR function {:?} is missing its provenance fact while applying static configuration provenance",
                        function_id
                    ),
                )));
            };
            existing_provenance.merge(&provenance);
        }
        Ok(result)
    }

    // ------------------------------
    //  BORROW CHECKING AND ANALYSIS
    // ------------------------------
    pub(in crate::compiler_frontend) fn prepare_borrow_check_result<T>(
        &mut self,
        result: Result<T, BorrowCheckError>,
        type_environment: &TypeEnvironment,
        prior_diagnostics: &mut DiagnosticBag,
        frozen_identity_handle: Option<&FrozenIdentityHandle>,
    ) -> Result<T, PreparedFailure> {
        match result {
            Ok(result) => Ok(result),
            Err(BorrowCheckError::Diagnostic(mut diagnostic)) => {
                if let Some(handle) = frozen_identity_handle {
                    diagnostic.attach_frozen_identity_handle_if_missing(handle.clone());
                }
                for warning in prior_diagnostics.iter_mut() {
                    if let Some(handle) = frozen_identity_handle {
                        warning.attach_frozen_identity_handle_if_missing(handle.clone());
                    }
                }
                prior_diagnostics.push(diagnostic);
                // The borrow diagnostic and preceding warnings carry no type-display facts, so only a
                // rendered path fact retains the issuing fork's snapshot.
                let batch = PreparedDiagnosticBatch::capture_with_required_paths(
                    std::mem::take(prior_diagnostics),
                    self.string_table.take_for_handoff(),
                    Some(type_environment),
                    || Some(Arc::new(self.path_fork.shared_table())),
                )
                .map_err(PreparedFailure::from)?;
                Err(PreparedFailure::Diagnosed(batch))
            }
            Err(BorrowCheckError::Infrastructure(error)) => Err(PreparedFailure::from(*error)),
        }
    }

    #[cfg(test)]
    pub(in crate::compiler_frontend) fn check_borrows(
        &self,
        hir_module: &HirModule,
        type_environment: &TypeEnvironment,
    ) -> Result<BorrowCheckReport, PreparedFailure> {
        match run_borrow_checker(
            hir_module,
            type_environment,
            self.external_package_registry.as_ref(),
            &self.path_fork,
            &self.string_table,
        ) {
            Ok(report) => Ok(report),
            Err(error) => match error.into_draft_or_infrastructure() {
                Ok(diagnostic) => Err(PreparedFailure::capture_diagnosed(
                    DiagnosticBag::from(diagnostic),
                    self.string_table.clone(),
                    None,
                    Some(Arc::new(self.path_fork.snapshot_table())),
                )),
                Err(error) => Err(PreparedFailure::from(error)),
            },
        }
    }
}
