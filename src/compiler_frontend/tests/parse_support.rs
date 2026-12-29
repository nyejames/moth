//! Parser-stage frontend test support.
//!
//! WHAT: turns single-file source snippets into ASTs or typed diagnostics.
//! WHY: parser and AST diagnostics tests need a stable frontend setup without depending on HIR
//!      lowering or borrow-checker helpers.

use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceResolutions;
use crate::compiler_frontend::CompilerFrontend;
use crate::compiler_frontend::ast::{
    Ast, AstBuildContext, AstBuildInput, AstBuildResult, FileValueResolutionServices,
    Stage0ResolutionFacts,
};
use crate::compiler_frontend::compiler_errors::{CompilationOutcome, CompilationResult};
use crate::compiler_frontend::compiler_messages::SourceScopeConstruct;
use crate::compiler_frontend::compiler_messages::diagnostic_types::TypeDisplayId;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::UnclosedSourceScopeView;
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::freeze::InstallMode;
use crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet;
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, DiagnosticDiscoveryStops, DiagnosticSeverity, InvalidCompileTimePathReason,
    PreparedFailure,
};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::SourceTokenOwner;
use crate::compiler_frontend::headers::parse_file_headers::{
    FileRole, HeaderParseOptions, HeaderPreparationFailure, bind_module_headers,
    prepare_file_from_tokens, prepare_header_syntax,
};
use crate::compiler_frontend::module_compilation::{
    AstRecoveryPolicy, DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS,
};
use crate::compiler_frontend::module_dependencies::{
    ContentSourceTargets, resolve_module_dependencies,
};
use crate::compiler_frontend::paths::file_references::{
    PreparedFileReferenceClass, PreparedFileReferenceTable, ResolvedFileMember,
    ResolvedFileReference, ResolvedFileReferenceFailure, ResolvedFileReferenceOutcome,
    ResolvedFileReferenceTable, ResourceSourceId,
};
use crate::compiler_frontend::paths::file_selection::{FileSelection, FileView};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::module_roots::{ModuleRootRecord, ModuleRootTable};
use crate::compiler_frontend::paths::path_resolution::ProjectPathResolver;
use crate::compiler_frontend::paths::path_syntax::PathSyntaxTable;
use crate::compiler_frontend::paths::resource_identity::PortableResourcePath;
use crate::compiler_frontend::public_interface::{
    DirectExportSeed, ProviderDependencyKind, PublicSemanticInterface, SourceProviderDependency,
    SourceProviderDependencySet, build_direct_export_seed,
};
use crate::compiler_frontend::semantic_identity::{
    ModuleRootFiles, ModuleRootRole, PublicExportRoute, StableModuleOriginIdentity,
};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, FrozenIdentityHandle, LocalSpan, SourceDatabase, SourceId, SourceSpan,
};
use crate::compiler_frontend::source_module_origin::SourceModuleOriginTable;
use crate::compiler_frontend::source_packages::root_file::{
    PreparedSourcePackageRoots, module_root_role_for_file_name,
};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::lexer::{TokenizeFailure, tokenize};
use crate::compiler_frontend::tokenizer::tokens::TokenizerEntryMode;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

/// Header options for one single-file fixture selected as its synthetic entry root.
pub(crate) fn synthetic_entry_options(file_id: SourceId) -> HeaderParseOptions<'static> {
    HeaderParseOptions {
        root_file_ids: Default::default(),
        selected_file: Some((file_id, FileRole::ActiveEntryRoot)),
        reached_root_roles: &[],
    }
}

/// Header role for one file in a single-module header fixture.
///
/// WHAT: maps the fixture's explicitly selected executable path and the canonical `@entry.moth`
///       spelling to the entry root, and the two API-facade spellings to their active facade
///       roles. Returns `None` for ordinary sources so the caller keeps
///       [`HeaderParseOptions::default`].
/// WHY: test fixtures prepare several root-named files in one set and identify the executable root
///       by path. Production derives roles from Stage 0's root inventory and the explicit
///       synthetic selection instead; this helper keeps that shape in the one test-only owner.
pub(crate) fn fixture_file_role(file_path: &Path, entry_file_path: &Path) -> Option<FileRole> {
    if entry_file_path == file_path {
        return Some(FileRole::ActiveEntryRoot);
    }
    let file_name = file_path.file_name()?.to_str()?;
    match file_name {
        "@entry.moth" => Some(FileRole::ActiveEntryRoot),
        "@package.moth" => Some(FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Support)),
        "@mod.moth" => Some(FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal)),
        _ => None,
    }
}

/// A path without a selector.
pub(crate) const URL_FILE: PreparedFileReferenceClass =
    PreparedFileReferenceClass::File(FileSelection::Direct(FileView::Url));
/// A path with `::Content`.
pub(crate) const CONTENT_FILE: PreparedFileReferenceClass =
    PreparedFileReferenceClass::File(FileSelection::Direct(FileView::Content));

pub(crate) fn portable_resource_path(path: &str) -> PortableResourcePath {
    PortableResourcePath::from_relative_logical_path(Path::new(path))
        .expect("fixture path should be a portable resource path")
}

/// The settled outcome of one direct `::Content` path.
pub(crate) fn content_outcome<Content>(
    path: &str,
    content: Content,
) -> ResolvedFileReferenceOutcome<Content> {
    ResolvedFileReferenceOutcome::Files(vec![ResolvedFileMember {
        owner_relative_path: portable_resource_path(path),
        scoped_owner: None,
        content: Some(content),
        resource: None,
        snapshot: None,
    }])
}

/// The settled outcome of one path without a selector.
pub(crate) fn url_outcome<Content>(
    path: &str,
    resource: Option<ResourceSourceId>,
) -> ResolvedFileReferenceOutcome<Content> {
    ResolvedFileReferenceOutcome::Files(vec![ResolvedFileMember {
        owner_relative_path: portable_resource_path(path),
        scoped_owner: None,
        content: None,
        resource,
        snapshot: None,
    }])
}

/// The publishable input behind a settled path without a selector.
pub(crate) fn url_source<Content>(
    outcome: &ResolvedFileReferenceOutcome<Content>,
) -> Option<ResourceSourceId> {
    match outcome {
        ResolvedFileReferenceOutcome::Files(members) => members.first()?.resource,
        _ => None,
    }
}

/// Build deterministic Stage 0 facts for parser tests without reading the filesystem.
///
/// The single-file parser fixture has no project inventory, so file-value paths are represented
/// as missing-target diagnostics while site roots and source-kind-only paths keep their structural
/// outcomes. This exercises the same AST handoff as a prepared module.
fn test_file_value_resolution_services(
    source_file: SourceId,
    references: &PreparedFileReferenceTable,
    path_syntax: &PathSyntaxTable,
    source_files: Arc<SourceDatabase>,
) -> Rc<FileValueResolutionServices> {
    let mut resolved_references = ResolvedFileReferenceTable::default();

    for reference in references.iter() {
        let outcome = match reference.class {
            PreparedFileReferenceClass::SiteRoot
            | PreparedFileReferenceClass::GeneratedLink
            | PreparedFileReferenceClass::Extensionless => {
                ResolvedFileReferenceOutcome::NoPhysicalTarget
            }
            PreparedFileReferenceClass::File(_) | PreparedFileReferenceClass::Files(_) => {
                ResolvedFileReferenceOutcome::Diagnostic(
                    ResolvedFileReferenceFailure::InvalidCompileTimePath {
                        path: path_syntax
                            .try_path(reference.path_syntax)
                            .expect("prepared reference should point into its path table")
                            .root,
                        reason: InvalidCompileTimePathReason::MissingTarget,
                        span: reference.span,
                    },
                )
            }
        };

        resolved_references
            .push(ResolvedFileReference {
                source_file,
                path_syntax: reference.path_syntax,
                class: reference.class,
                outcome,
            })
            .expect("parser fixture should contain unique path handles");
    }

    Rc::new(FileValueResolutionServices {
        stage0_resolution_facts: Some(Arc::new(Stage0ResolutionFacts::ordinary(
            resolved_references,
            source_files,
        ))),
        module_resources: Rc::new(RefCell::new(ModuleResourceTable::new())),
        qualified_reference_targets: Arc::default(),
        module_origin: None,
        literal_domain: None,
        public_source_trait_origins: Arc::default(),
        frozen_identity_handle: FrozenIdentityHandle::new(),
    })
}

fn capture_diagnostic_failure(
    diagnostic: DiagnosticDraft,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> PreparedFailure {
    capture_diagnostic_bag_failure(DiagnosticBag::from(diagnostic), string_table, path_fork)
}

fn capture_diagnostic_bag_failure(
    bag: DiagnosticBag,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> PreparedFailure {
    PreparedFailure::capture_diagnosed(
        bag,
        string_table.clone(),
        None,
        Some(Arc::new(path_fork.snapshot_table())),
    )
}

pub(crate) fn freeze_ast_diagnostic_failure(failure: PreparedFailure) -> CompilationResult<()> {
    match failure {
        PreparedFailure::Diagnosed(batch) => {
            let mut accumulator = BoundaryAccumulator::new();
            accumulator.append_prepared(batch, None);
            accumulator
                .finish(InstallMode::Frozen)
                .map(CompilationOutcome::Diagnosed)
        }
        PreparedFailure::Infrastructure(errors) => Err(*errors),
    }
}

pub(crate) fn parse_single_file_ast_build_result(
    source: &str,
) -> Result<(AstBuildResult, PathInternerFork, StringTable), PreparedFailure> {
    parse_single_file_ast_build_result_with_registry(source, ExternalPackageRegistry::new())
}

/// Parse one single-file fixture whose authored filename selects its root role.
pub(crate) fn parse_single_file_ast_build_result_with_path(
    source: &str,
    path: &str,
) -> Result<(AstBuildResult, PathInternerFork, StringTable), PreparedFailure> {
    parse_single_file_ast_build_result_inner(
        source,
        path,
        ExternalPackageRegistry::new(),
        AstRecoveryPolicy::configured_defaults(),
    )
}

pub(crate) fn parse_single_file_ast_build_result_with_registry(
    source: &str,
    registry: ExternalPackageRegistry,
) -> Result<(AstBuildResult, PathInternerFork, StringTable), PreparedFailure> {
    parse_single_file_ast_build_result_with_recovery_policy(
        source,
        registry,
        AstRecoveryPolicy::configured_defaults(),
    )
}

pub(crate) fn parse_single_file_ast_build_result_with_recovery_policy(
    source: &str,
    registry: ExternalPackageRegistry,
    recovery_policy: AstRecoveryPolicy,
) -> Result<(AstBuildResult, PathInternerFork, StringTable), PreparedFailure> {
    parse_single_file_ast_build_result_inner(source, "@entry.moth", registry, recovery_policy)
}

/// Extra interface work requested by the authored HIR fixture.
pub(super) enum SingleFileInterface<'a> {
    Donor(&'a StableModuleOriginIdentity),
    Relay(&'a PublicSemanticInterface),
}

pub(super) fn parse_single_file_with_interface(
    source: &str,
    interface: SingleFileInterface<'_>,
) -> Result<SingleFileAst, PreparedFailure> {
    let path = match &interface {
        SingleFileInterface::Donor(_) => "@mod.moth",
        SingleFileInterface::Relay(_) => "@entry.moth",
    };
    build_single_file_ast(
        source,
        path,
        ExternalPackageRegistry::new(),
        AstRecoveryPolicy::configured_defaults(),
        Some(interface),
    )
}

pub(super) struct SingleFileAst {
    pub(super) build: AstBuildResult,
    pub(super) paths: PathInternerFork,
    pub(super) strings: StringTable,
    pub(super) export_seed: Option<DirectExportSeed>,
}

fn parse_single_file_ast_build_result_inner(
    source: &str,
    path: &str,
    registry: ExternalPackageRegistry,
    recovery_policy: AstRecoveryPolicy,
) -> Result<(AstBuildResult, PathInternerFork, StringTable), PreparedFailure> {
    let parsed = build_single_file_ast(source, path, registry, recovery_policy, None)?;
    Ok((parsed.build, parsed.paths, parsed.strings))
}

fn build_single_file_ast(
    source: &str,
    path: &str,
    registry: ExternalPackageRegistry,
    recovery_policy: AstRecoveryPolicy,
    interface: Option<SingleFileInterface<'_>>,
) -> Result<SingleFileAst, PreparedFailure> {
    let path = Path::new(path);
    let selected_role = path
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .and_then(module_root_role_for_file_name)
        .and_then(FileRole::for_active_module_root)
        .unwrap_or(FileRole::SyntheticEntryRoot);

    // Header binding collects public exports only for sources with canonical module membership.
    // Supply that inventory for facades without writing the in-memory source to disk.
    let mut fixture_root = std::env::temp_dir();
    let (canonical_file, module_roots) = if let Some(surface) = selected_role.active_surface() {
        fixture_root = fixture_root
            .canonicalize()
            .expect("fixture root should exist");
        let file = fixture_root.join(path);
        let directory = file
            .parent()
            .expect("fixture facade should have a directory");
        let root = ModuleRootRecord::from_roots(
            directory.to_path_buf(),
            ModuleRootFiles::single(surface, file.clone()),
        );
        (Some(file), ModuleRootTable::from_records(vec![root]))
    } else {
        (None, ModuleRootTable::empty())
    };
    let project_path_resolver = ProjectPathResolver::new_with_module_roots(
        fixture_root.clone(),
        fixture_root,
        PreparedSourcePackageRoots::default(),
        module_roots,
    );

    let mut strings = StringTable::new();
    let string_table = &mut strings;
    let registered_file = canonical_file
        .as_deref()
        .or_else(|| interface.as_ref().map(|_| path));
    let (source_files, registered_source) = if let Some(file) = registered_file {
        let resolver = canonical_file.as_ref().map(|_| &project_path_resolver);
        let mut files = SourceDatabase::build([file], file, resolver, string_table)
            .expect("authored fixture source should register");
        let file_id = files
            .get_by_canonical_path(file)
            .expect("fixture source was registered")
            .id;
        files
            .retain_text(file_id, source)
            .expect("fixture source text should be retained");
        (files, Some(file_id))
    } else {
        // Entry-only parser fixtures keep their synthetic source identity for span assertions.
        (SourceDatabase::empty(), None)
    };
    let source_files = Arc::new(source_files);
    let mut path_fork = source_files.fork_path_interner();
    let (file_id, selected_path, source) = if let Some(file_id) = registered_source {
        let selected_path = source_files
            .logical_path_in_fork(file_id, &mut path_fork)
            .expect("registered fixture path should fit");
        let source = source_files
            .retained_text(file_id)
            .expect("registered fixture has its authored snapshot");
        (file_id, selected_path, source)
    } else {
        let selected_path = path_fork
            .try_intern_filesystem_path(path, string_table)
            .expect("fixture path should fit");
        (SourceId::COMPILATION_ROOT, selected_path, source)
    };

    let mut span_builder = ExtendedSpanBuilder::new();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let external_package_registry = Arc::new(registry);
    let lexed = match tokenize(
        source,
        selected_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        string_table,
        &mut path_fork,
        file_id,
        &mut span_builder,
    ) {
        Ok(lexed) => lexed,
        Err(TokenizeFailure::Diagnosed(diagnostic)) => {
            return Err(capture_diagnostic_failure(
                diagnostic,
                string_table,
                &path_fork,
            ));
        }
        Err(TokenizeFailure::Infrastructure(error)) => {
            panic!("parse fixture tokenization encountered infrastructure failure: {error:?}")
        }
    };
    let options = HeaderParseOptions {
        root_file_ids: Default::default(),
        selected_file: Some((file_id, selected_role)),
        reached_root_roles: &[],
    };

    let output = match prepare_file_from_tokens(
        SourceTokenOwner::new(lexed.tokens),
        selected_path,
        lexed.path_syntax,
        &options,
        string_table,
        0,
        0,
        &mut span_builder,
        &mut path_fork,
    ) {
        Ok(output) => output,
        Err(crate::compiler_frontend::headers::parse_file_headers::FileFrontendPrepareFailure::Diagnosed(
            crate::compiler_frontend::headers::parse_file_headers::FileFrontendPrepareError {
                diagnostic, ..
            },
        )) => return Err(capture_diagnostic_failure(diagnostic, string_table, &path_fork)),
        Err(crate::compiler_frontend::headers::parse_file_headers::FileFrontendPrepareFailure::Infrastructure(
            error,
        )) => panic!("single-file test preparation hit infrastructure failure: {error:?}"),
    };
    let source_file_id = output.file_id;
    let file_value_resolution = test_file_value_resolution_services(
        source_file_id,
        &output.structural_file_references,
        output.path_syntax.table(),
        Arc::clone(&source_files),
    );
    let providers = match interface {
        Some(SingleFileInterface::Relay(provider)) => {
            assert!(
                !output.file_dependency_clauses.is_empty(),
                "relay must name the donor in an authored dependency clause"
            );
            SourceProviderDependencySet::new(
                output
                    .file_dependency_clauses
                    .iter()
                    .map(|clause| SourceProviderDependency {
                        kind: ProviderDependencyKind::Authored {
                            shell: clause.dependency.dependency_shell_id,
                            route: PublicExportRoute::ROOT,
                        },
                        interface: provider,
                    })
                    .collect(),
            )
            .expect("relay dependency should resolve to the completed donor interface")
        }
        _ => SourceProviderDependencySet::default(),
    };

    let prepared_syntax = prepare_header_syntax(
        &mut [output],
        string_table,
        &mut |source, diagnostic| {
            assert_eq!(source, source_file_id);
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut path_fork,
    )
    .map_err(|failure| {
        let bag = match failure {
            HeaderPreparationFailure::Diagnosed(bag) => bag,
            HeaderPreparationFailure::Infrastructure(error) => {
                panic!("single-file test aggregation hit infrastructure failure: {error:?}")
            }
        };
        capture_diagnostic_bag_failure(bag, string_table, &path_fork)
    })?;

    let headers = bind_module_headers(
        prepared_syntax,
        external_package_registry.as_ref(),
        ExternalImportSourceResolutions::default(),
        &providers,
        Some(&project_path_resolver),
        &source_files,
        string_table,
        &mut path_fork,
    )
    .map_err(|failure| {
        let bag = match failure {
            HeaderPreparationFailure::Diagnosed(bag) => bag,
            HeaderPreparationFailure::Infrastructure(error) => {
                panic!("single-file test binding hit infrastructure failure: {error:?}")
            }
        };
        capture_diagnostic_bag_failure(bag, string_table, &path_fork)
    })?;

    let sorted = match resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        string_table,
        &mut path_fork,
    ) {
        Ok(sorted) => sorted,
        Err(PreparedFailure::Diagnosed(batch)) => {
            return Err(PreparedFailure::Diagnosed(batch));
        }
        Err(PreparedFailure::Infrastructure(error)) => {
            panic!("dependency sorting infrastructure failure: {error:?}")
        }
    };

    let export_seed = match interface {
        Some(SingleFileInterface::Donor(origin)) => Some(
            build_direct_export_seed(
                &SourceModuleOriginTable::from_synthetic_origin(&source_files, origin),
                file_id,
                &sorted.headers,
                &sorted.module_symbols,
                &providers,
                &external_package_registry,
                string_table,
                &path_fork,
            )
            .expect("donor export seed should project from authored headers"),
        ),
        _ => None,
    };

    let build_result = Ast::new(
        AstBuildInput {
            headers: sorted.headers,
            source_token_owners: sorted.source_token_owners,
            module_symbols: sorted.module_symbols,
            binding_environment: sorted.binding_environment,
            top_level_const_fragments: sorted.top_level_const_fragments,
            documents: sorted.documents,
            recovery_policy,
            source_build_config_contract_names: Arc::new(Default::default()),
        },
        AstBuildContext {
            synthesizes_entry_start: selected_role.synthesizes_entry_start(),
            external_package_registry,
            style_directives: &style_directives,
            path_fork: &mut path_fork,
            string_table,
            entry_dir: selected_path,
            file_value_resolution: Some(file_value_resolution),
            config_resolution: None,
            build_config_values: Arc::new(Default::default()),
            builder_root_slots: None,
            provider_materialisations: None,
            template_const_loop_iteration_limit: DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS,
            const_execution_limits: Default::default(),
            capacity_estimate: Default::default(),
            #[cfg(feature = "timers")]
            timing_context: None,
            #[cfg(feature = "timers")]
            timing_metric_family: crate::compiler_frontend::ast::AstTimingMetricFamily::Frontend,
        },
    )?;

    Ok(SingleFileAst {
        build: build_result,
        paths: path_fork,
        strings,
        export_seed,
    })
}

pub(crate) fn parse_single_file_ast_result(
    source: &str,
) -> Result<(Ast, PathInternerFork, StringTable), PreparedFailure> {
    parse_single_file_ast_build_result(source)
        .map(|(build_result, path_fork, string_table)| (build_result.ast, path_fork, string_table))
}

pub(crate) fn parse_single_file_ast(source: &str) -> (Ast, PathInternerFork, StringTable) {
    match parse_single_file_ast_result(source) {
        Ok(parsed) => parsed,
        Err(failure) => {
            let frozen = freeze_ast_diagnostic_failure(failure);
            panic!(
                "source should parse into AST: {}",
                crate::compiler_frontend::compiler_messages::render::terse::format_terse_compilation_result(&frozen).join("\n")
            )
        }
    }
}

pub(crate) fn parse_single_file_ast_diagnostic(source: &str) -> CompilationResult<()> {
    match parse_single_file_ast_result(source) {
        Ok(_) => panic!("source should fail during frontend parsing"),
        Err(failure) => freeze_ast_diagnostic_failure(failure),
    }
}

/// Parses one fixture under an explicit recovery policy and reports its stop metadata.
///
/// WHAT: returns the frozen diagnosed result plus the stop set the AST batch carried.
/// WHY: recovery tests need a synthetic token allowance and must observe stop flags, which the
///      frozen report set deliberately does not store.
pub(crate) fn parse_single_file_ast_diagnostic_with_policy(
    source: &str,
    recovery_policy: AstRecoveryPolicy,
) -> (CompilationResult<()>, DiagnosticDiscoveryStops) {
    match parse_single_file_ast_build_result_with_recovery_policy(
        source,
        ExternalPackageRegistry::new(),
        recovery_policy,
    ) {
        Ok(_) => panic!("source should fail during frontend parsing"),
        Err(PreparedFailure::Diagnosed(batch)) => {
            let stops = batch.discovery_stops();
            let mut accumulator = BoundaryAccumulator::new();
            accumulator.append_prepared(batch, None);
            let result = accumulator
                .finish(InstallMode::Frozen)
                .map(CompilationOutcome::Diagnosed);
            (result, stops)
        }
        Err(PreparedFailure::Infrastructure(errors)) => {
            (Err(*errors), DiagnosticDiscoveryStops::NONE)
        }
    }
}

fn diagnostic_reports(result: &CompilationResult<()>) -> &DiagnosticReportSet {
    match result {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        other => panic!("expected diagnosed AST result, found {other:?}"),
    }
}

pub(crate) fn first_ast_error_view(result: &CompilationResult<()>) -> DiagnosticView<'_> {
    let (_, diagnostic) = diagnostic_reports(result)
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("AST failure should contain an error diagnostic");
    diagnostic
}

/// The number of error diagnostics a frozen AST result carries.
pub(crate) fn ast_error_count(result: &CompilationResult<()>) -> usize {
    diagnostic_reports(result)
        .iter_severity(DiagnosticSeverity::Error)
        .count()
}

pub(crate) fn ast_first_error_type_display(
    result: &CompilationResult<()>,
    id: TypeDisplayId,
) -> String {
    let (report, diagnostic) = diagnostic_reports(result)
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("AST failure should contain an error diagnostic");
    let context = DiagnosticRenderContext::for_report(report);
    diagnostic
        .types()
        .display_for_render(id, context.string_table, context.path_table())
}

pub(crate) fn ast_first_error_rendered_message(result: &CompilationResult<()>) -> String {
    let (report, diagnostic) = diagnostic_reports(result)
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("AST failure should contain an error diagnostic");
    let render = diagnostic
        .family()
        .render
        .expect("a produced AST diagnostic has a family renderer");
    render(&diagnostic, DiagnosticRenderContext::for_report(report)).message
}

#[track_caller]
pub(crate) fn assert_ast_diagnostic<'a>(
    result: &'a CompilationResult<()>,
    expected_code: &str,
    expected_reason_key: Option<&str>,
) -> DiagnosticView<'a> {
    let diagnostic = first_ast_error_view(result);
    assert_eq!(
        diagnostic.descriptor().code,
        expected_code,
        "AST failure's first error should be {expected_code}"
    );
    assert_eq!(diagnostic.reason_key(), expected_reason_key);
    diagnostic
}

pub(crate) fn ast_error_primary_span(diagnostic: DiagnosticView<'_>) -> Option<SourceSpan> {
    match diagnostic.primary_site() {
        SiteRef::Absent => None,
        SiteRef::Local(span) | SiteRef::Foreign { span, .. } => Some(span),
    }
}

pub(crate) fn ast_error_label_spans(diagnostic: DiagnosticView<'_>) -> Vec<Option<SourceSpan>> {
    diagnostic
        .durable_labels()
        .map(|label| match label.site {
            SiteRef::Absent => None,
            SiteRef::Local(span) | SiteRef::Foreign { span, .. } => Some(span),
        })
        .collect()
}

/// The zero-width span of the end-of-file token that follows `source`.
///
/// WHAT: builds the same anchor the lexer emits when it reaches the end of authored text.
/// WHY: unclosed-scope reports point at the truncation, so a test must compare against that exact
///      span rather than a nearby authored token.
pub(crate) fn source_end_span(source: &str) -> SourceSpan {
    let mut span_builder = ExtendedSpanBuilder::new();
    SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::exact(source.len() as u32, 0, &mut span_builder)
            .expect("an end-of-file fixture span fits the inline domain"),
    )
}

/// One authored site in a scope-layout table row, located by its literal source text.
///
/// WHAT: a needle plus which occurrence of it the row means.
/// WHY: layout rows assert exact authored spans, and a needle stays readable where a hand-counted
///      byte offset would silently rot when a fixture line changes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LayoutSite<'a> {
    needle: &'a str,
    occurrence: usize,
}

impl<'a> LayoutSite<'a> {
    /// The first occurrence of `needle`.
    pub(crate) const fn first(needle: &'a str) -> Self {
        Self {
            needle,
            occurrence: 0,
        }
    }

    /// The `occurrence`-th zero-based occurrence of `needle`.
    pub(crate) const fn nth(needle: &'a str, occurrence: usize) -> Self {
        Self { needle, occurrence }
    }

    /// The authored span of this site inside `source`.
    pub(crate) fn span_in(self, source: &str) -> SourceSpan {
        let start = authored_needle_offset(source, self.needle, self.occurrence);
        let mut extended = ExtendedSpanBuilder::new();
        let span = LocalSpan::exact(start as u32, self.needle.len() as u32, &mut extended)
            .expect("scope-layout fixture site fits the inline span domain");
        SourceSpan::new(SourceId::COMPILATION_ROOT, span)
    }
}

fn authored_needle_offset(source: &str, needle: &str, occurrence: usize) -> usize {
    assert!(!needle.is_empty(), "a layout site needs authored text");
    let mut search_from = 0;
    let mut found = None;
    for _ in 0..=occurrence {
        let index = source[search_from..].find(needle).unwrap_or_else(|| {
            panic!("scope-layout fixture does not contain `{needle}` occurrence {occurrence}")
        });
        found = Some(search_from + index);
        search_from += index + needle.len();
    }
    found.expect("the occurrence loop runs at least once")
}

/// Assert the first AST error is an unclosed source scope with `expected_construct`.
///
/// WHAT: pins the stable code, the typed construct, the truncation primary site and the one
///       opener label against literal source text.
/// WHY: every construct that a `}` closes must report its own identity at the truncation rather
///       than fall back to the delimiter family.
pub(crate) fn assert_ast_unclosed_source_scope(
    result: &CompilationResult<()>,
    source: &str,
    case_name: &str,
    expected_construct: SourceScopeConstruct,
    expected_reason_key: &str,
    opener: LayoutSite<'_>,
) {
    let diagnostic = assert_ast_diagnostic(result, "MOTH-SYNTAX-0042", Some(expected_reason_key));
    let facts = diagnostic
        .family_view::<UnclosedSourceScopeView>()
        .expect("the unclosed scope should retain its typed construct");
    assert_eq!(
        facts.reason, expected_construct,
        "{case_name}: typed construct"
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(source_end_span(source)),
        "{case_name}: primary site"
    );
    assert_eq!(
        ast_error_label_spans(diagnostic),
        vec![Some(opener.span_in(source))],
        "{case_name}: opener label"
    );
}

/// Tokenizes one source file through a [`CompilerFrontend`] instance for test suites.
///
/// WHAT: provides a test-support helper that calls the real `tokenize_source` implementation.
/// WHY: tokenization-only tests need access to the tokenizer without taking ownership of the
///      frontend's string table, and this keeps test-only entry points out of production code.
///      The caller owns the span builder for the tokenized source and keeps it alive wherever its
///      assertions still resolve spans; this helper only borrows it for the lexical pass.
pub(crate) fn tokenize_source_for_test(
    frontend: &mut CompilerFrontend<'_>,
    source_code: &str,
    module_path: &std::path::Path,
    tokenizer_entry_mode: TokenizerEntryMode,
    span_builder: &mut ExtendedSpanBuilder,
) -> Result<(SourceTokenOwner, Arc<PathSyntaxTable>), DiagnosticDraft> {
    let (owner, path_syntax) = CompilerFrontend::tokenize_source(
        frontend.source_files.as_ref(),
        frontend.style_directives,
        source_code,
        module_path,
        tokenizer_entry_mode,
        &mut frontend.string_table,
        &mut frontend.path_fork,
        span_builder,
    )
    .map_err(|error| match error {
        crate::compiler_frontend::headers::parse_file_headers::FileFrontendPrepareFailure::Diagnosed(
            crate::compiler_frontend::headers::parse_file_headers::FileFrontendPrepareError {
                diagnostic, ..
            },
        ) => diagnostic,
        crate::compiler_frontend::headers::parse_file_headers::FileFrontendPrepareFailure::Infrastructure(
            error,
        ) => panic!("tokenization test hit infrastructure failure: {error:?}"),
    })?;
    Ok((owner, path_syntax))
}
