//! Header parsing regression tests.
//!
//! WHAT: validates top-level declaration classification, signature extraction, dependency edge
//!       generation, dependency normalization, and header-level diagnostics.
//! WHY: headers are the first compiler stage after tokenization; incorrect classification or
//!      dependency edges break everything downstream.

use super::*;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceResolutions;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, generics_traits_api, imports, names_declarations, project_config,
    token_lexical,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::{
    CompactDiagnosticBagForTest, compact_bag_for_test,
};
use crate::compiler_frontend::compiler_messages::diagnostics::view::{DiagnosticView, FamilyView};
use crate::compiler_frontend::compiler_messages::{
    InvalidDependencyClauseReason, InvalidSignatureMemberReason, ReservedNameOwner,
};
use crate::compiler_frontend::datatypes::parsed::{ParsedCollectionCapacity, ParsedTypeRef};
use crate::compiler_frontend::declaration_syntax::signature_members::{
    FunctionReturnSyntax, FunctionSignatureSyntax, ReturnChannelSyntax, ReturnSlotSyntax,
};
use crate::compiler_frontend::declaration_syntax::signature_members::{
    SignatureDefaultView, SignatureDependency, SignatureMemberSyntax,
};
use crate::compiler_frontend::external_packages::external_returns;
use crate::compiler_frontend::external_packages::{
    ExternalAbiType, ExternalFunctionDef, ExternalFunctionId, ExternalFunctionLowerings,
    ExternalNumericContract, ExternalPackageRegistry, ExternalReturnAlias, ExternalSymbolId,
    ExternalSymbolPath, ExternalTypeDef, ExternalTypeId, external_success_returns,
};
use crate::compiler_frontend::headers::const_fragments::create_top_level_const_template;
use crate::compiler_frontend::headers::dependency_clause_syntax::RetainedDependencyPath;
use crate::compiler_frontend::headers::module_symbols::GenericDeclarationKind;
use crate::compiler_frontend::headers::types::{
    DependencyBindingSyntax, DependencySelectionRange, HeaderBuildContext, HeaderExportMode,
    HeaderParseFailure, RetainedDependencyClause, SourceTokenOwner,
};
use crate::compiler_frontend::paths::path_resolution::ProjectPathResolver;
use crate::compiler_frontend::paths::path_syntax::PathSyntaxTable;
use crate::compiler_frontend::semantic_identity::{ModuleRootFiles, ModuleRootRole};
use crate::compiler_frontend::source::test_support::TestSourceContext;
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, LocalSpan, SourceDatabase, SourceDatabaseBuilder, SourceId, SourceSpan,
};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::identity::DependencyShellId;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::lexer::{LexedSource, tokenize};
use crate::compiler_frontend::tokenizer::tokens::{TokenCursor, TokenizerEntryMode};
use crate::compiler_frontend::traits::syntax::ConformanceTargetKind;

fn source_span_for(source: &str, needle: &str, occurrence: usize) -> SourceSpan {
    let (start, matched) = source
        .match_indices(needle)
        .nth(occurrence)
        .unwrap_or_else(|| panic!("expected occurrence {occurrence} of {needle:?}"));
    let mut span_builder = ExtendedSpanBuilder::new();
    SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::exact(start as u32, matched.len() as u32, &mut span_builder)
            .expect("test source span should fit"),
    )
}

use crate::compiler_frontend::value_mode::ValueMode;
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[path = "parse_file_headers_cast_trait_tests.rs"]
mod parse_file_headers_cast_trait_tests;
#[path = "parse_file_headers_closer_label_tests.rs"]
mod parse_file_headers_closer_label_tests;
#[path = "parse_file_headers_declaration_tests.rs"]
mod parse_file_headers_declaration_tests;
#[path = "parse_file_headers_default_tests.rs"]
mod parse_file_headers_default_tests;
#[path = "parse_file_headers_dependency_tests.rs"]
mod parse_file_headers_dependency_tests;
#[path = "parse_file_headers_entry_runtime_tests.rs"]
mod parse_file_headers_entry_runtime_tests;
#[path = "parse_file_headers_export_tests.rs"]
mod parse_file_headers_export_tests;
#[path = "parse_file_headers_module_role_tests.rs"]
mod parse_file_headers_module_role_tests;
#[path = "parse_file_headers_multifile_tests.rs"]
mod parse_file_headers_multifile_tests;
#[path = "parse_file_headers_prepared_tests.rs"]
mod parse_file_headers_prepared_tests;
#[path = "parse_file_headers_provider_collision_tests.rs"]
mod parse_file_headers_provider_collision_tests;
#[path = "parse_file_headers_qualified_reference_tests.rs"]
mod parse_file_headers_qualified_reference_tests;
#[path = "parse_file_headers_signature_choice_tests.rs"]
mod parse_file_headers_signature_choice_tests;
#[path = "parse_file_headers_source_config_tests.rs"]
mod parse_file_headers_source_config_tests;
#[path = "parse_file_headers_span_tests.rs"]
mod parse_file_headers_span_tests;
#[path = "parse_file_headers_trait_tests.rs"]
mod parse_file_headers_trait_tests;
#[path = "parse_file_headers_type_span_tests.rs"]
mod parse_file_headers_type_span_tests;
#[path = "source_directives_tests.rs"]
mod source_directives_tests;

struct HeaderTestDiagnostics {
    diagnostics: CompactDiagnosticBagForTest,
}

impl std::fmt::Debug for HeaderTestDiagnostics {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HeaderTestDiagnostics")
            .field("diagnostic_count", &self.diagnostics.len())
            .finish()
    }
}
#[allow(
    clippy::large_enum_variant,
    reason = "test outcomes keep parsed headers and compact diagnostic failures inline without boxing diagnostics"
)]
enum HeaderTestOutcome {
    Headers(BoundModuleHeaders),
    Diagnostics(HeaderTestDiagnostics),
}

pub(crate) fn diagnostic_view_for_test(diagnostic: DiagnosticDraft) -> CompactDiagnosticBagForTest {
    compact_bag_for_test(DiagnosticBag::from(diagnostic), None)
}

fn diagnostic_primary_span(view: DiagnosticView<'_>) -> Option<SourceSpan> {
    match view.primary_site() {
        SiteRef::Absent => None,
        SiteRef::Local(span) | SiteRef::Foreign { span, .. } => Some(span),
    }
}

fn diagnostic_label_span(view: DiagnosticView<'_>, index: usize) -> Option<SourceSpan> {
    view.durable_labels()
        .nth(index)
        .and_then(|label| match label.site {
            SiteRef::Absent => None,
            SiteRef::Local(span) | SiteRef::Foreign { span, .. } => Some(span),
        })
}

fn diagnostic_previous_declaration_span(view: DiagnosticView<'_>) -> Option<SourceSpan> {
    view.durable_labels().find_map(|label| {
        matches!(label.message, DurableLabelMessage::PreviousDeclaration).then_some(())?;
        match label.site {
            SiteRef::Absent => None,
            SiteRef::Local(span) | SiteRef::Foreign { span, .. } => Some(span),
        }
    })
}

fn diagnostic_has_family<View: FamilyView>(view: &DiagnosticView<'_>) -> bool {
    view.family_view::<View>().is_some()
}

/// Assert the first header diagnostic is one exact scope-layout report.
///
/// WHAT: checks the stable code, typed reason, primary token and every related label role/span.
/// WHY: the Stage 2 declaration owners close their own scopes, so these tests are the primary
///      owner of their layout spans before AST ever receives the tokens.
#[track_caller]
fn assert_scope_layout_diagnostic(
    outcome: HeaderTestOutcome,
    case: &str,
    reason_key: &str,
    primary_span: SourceSpan,
    expected_closer: SourceSpan,
) {
    let errors = match outcome {
        HeaderTestOutcome::Headers(headers) => panic!(
            "{case}: expected MOTH-SYNTAX-0041, but headers parsed ({count} headers)",
            count = headers.headers.len()
        ),
        HeaderTestOutcome::Diagnostics(errors) => errors,
    };
    assert_eq!(
        errors.diagnostics.len(),
        1,
        "{case}: a scope-layout failure should retain exactly one diagnostic"
    );
    let diagnostic = errors
        .diagnostics
        .first()
        .expect("a rejected header should retain its diagnostic");
    assert_eq!(
        diagnostic.descriptor().code,
        "MOTH-SYNTAX-0041",
        "{case}: wrong diagnostic code"
    );
    assert_eq!(
        diagnostic.reason_key(),
        Some(reason_key),
        "{case}: wrong reason key"
    );
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(primary_span),
        "{case}: primary span is not the offending token"
    );

    let mut labels = diagnostic.durable_labels();
    let label = labels
        .next()
        .expect("scope-layout diagnostic needs a closer label");
    assert!(
        labels.next().is_none(),
        "{case}: unexpected related-label count"
    );
    assert!(
        matches!(label.message, DurableLabelMessage::ScopeCloserBeforeThis),
        "{case}: unexpected label role {:?}",
        label.message
    );
    assert!(
        matches!(label.site, SiteRef::Local(span) if span == expected_closer),
        "{case}: label bound to the wrong site"
    );
}

fn find_diagnostic_family<View: FamilyView>(
    bag: &CompactDiagnosticBagForTest,
) -> Option<DiagnosticView<'_>> {
    bag.views()
        .find(|diagnostic| diagnostic.family_view::<View>().is_some())
}

struct HeaderTestPrepareContext<'a> {
    source_id: SourceId,
    options: &'a HeaderParseOptions<'a>,
    style_directives: &'a StyleDirectiveRegistry,
}

fn owner_from_lexed_source(
    lexed: LexedSource,
) -> (
    SourceTokenOwner,
    Arc<crate::compiler_frontend::paths::path_syntax::PathSyntaxTable>,
) {
    let owner = SourceTokenOwner::new(lexed.tokens);
    (owner, lexed.path_syntax)
}

fn canonical_handoff(
    lexed: LexedSource,
) -> (
    SourceTokenOwner,
    Arc<crate::compiler_frontend::paths::path_syntax::PathSyntaxTable>,
) {
    owner_from_lexed_source(lexed)
}

/// Prepare one self-contained fixture whose output is not reused across a path-table boundary.
pub(crate) fn prepare_single_file(
    source: &str,
    file_path: &Path,
    entry_file_path: &Path,
    string_table: &mut StringTable,
) -> (FileFrontendPrepareOutput, ExtendedSpanBuilder) {
    let mut path_fork = PathInternerFork::empty();
    prepare_single_file_with_fork(
        source,
        file_path,
        entry_file_path,
        string_table,
        &mut path_fork,
    )
}

/// Prepare one API facade root fixture selected as a normal `@mod.moth` module root.
pub(crate) fn prepare_api_root_with_fork(
    source: &str,
    file_path: &Path,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> (FileFrontendPrepareOutput, ExtendedSpanBuilder) {
    prepare_single_file_with_fork_role(
        source,
        file_path,
        Some(FileRole::ActiveApiOnlyModuleRoot(
            crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal,
        )),
        string_table,
        path_fork,
    )
}

/// Prepare one file in the caller-owned path table that will later consume its output.
pub(crate) fn prepare_single_file_with_fork(
    source: &str,
    file_path: &Path,
    entry_file_path: &Path,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> (FileFrontendPrepareOutput, ExtendedSpanBuilder) {
    let selected_role = (entry_file_path == file_path).then_some(FileRole::ActiveEntryRoot);
    prepare_single_file_with_fork_role(source, file_path, selected_role, string_table, path_fork)
}

fn prepare_single_file_with_fork_role(
    source: &str,
    file_path: &Path,
    selected_role: Option<FileRole>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> (FileFrontendPrepareOutput, ExtendedSpanBuilder) {
    let options =
        selected_role.map_or_else(HeaderParseOptions::default, |role| HeaderParseOptions {
            selected_file: Some((SourceId::COMPILATION_ROOT, role)),
            ..Default::default()
        });
    let style_directives = StyleDirectiveRegistry::built_ins();
    let context = HeaderTestPrepareContext {
        source_id: SourceId::COMPILATION_ROOT,
        options: &options,
        style_directives: &style_directives,
    };
    let mut span_builder = ExtendedSpanBuilder::new();
    let output = prepare_test_source_file(
        source,
        file_path,
        &context,
        string_table,
        0,
        0,
        &mut span_builder,
        path_fork,
    )
    .expect("preparation should succeed");
    (output, span_builder)
}

#[allow(
    clippy::too_many_arguments,
    reason = "test builder mirrors the production preparation boundary inputs: source, path, shared context, and mutable string/span/path state plus the two offsets"
)]
fn prepare_test_source_file(
    source: &str,
    file_path: &Path,
    context: &HeaderTestPrepareContext<'_>,
    string_table: &mut StringTable,
    const_template_offset: usize,
    runtime_fragment_offset: usize,
    span_builder: &mut ExtendedSpanBuilder,
    path_fork: &mut PathInternerFork,
) -> Result<FileFrontendPrepareOutput, FileFrontendPrepareFailure> {
    let interned_path = path_fork
        .try_intern_filesystem_path(file_path, string_table)
        .expect("test path should be UTF-8");
    let file_tokens = tokenize(
        source,
        interned_path,
        TokenizerEntryMode::SourceFile,
        context.style_directives,
        string_table,
        path_fork,
        context.source_id,
        span_builder,
    )
    .map_err(FileFrontendPrepareFailure::from_tokenization)?;

    let (owner, path_syntax) = owner_from_lexed_source(file_tokens);
    prepare_file_from_tokens(
        owner,
        interned_path,
        path_syntax,
        context.options,
        string_table,
        const_template_offset,
        runtime_fragment_offset,
        span_builder,
        path_fork,
    )
}

fn prepare_tampered_path_clause(source: &str, file_path: &str) -> FileFrontendPrepareFailure {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from(file_path);
    let interned_path = path_fork
        .try_intern_filesystem_path(&file_path, &mut string_table)
        .expect("test path should be UTF-8");
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens = tokenize(
        source,
        interned_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("tokenization should succeed");
    let (owner, _path_syntax) = owner_from_lexed_source(file_tokens);
    let invalid_path_syntax = Arc::new(PathSyntaxTable::new());

    let options = crate::compiler_frontend::tests::parse_support::fixture_file_role(
        &file_path,
        Path::new("src/@entry.moth"),
    )
    .map_or_else(HeaderParseOptions::default, |role| HeaderParseOptions {
        selected_file: Some((SourceId::COMPILATION_ROOT, role)),
        ..Default::default()
    });
    match prepare_file_from_tokens(
        owner,
        interned_path,
        invalid_path_syntax,
        &options,
        &mut string_table,
        0,
        0,
        &mut span_builder,
        &mut path_fork,
    ) {
        Ok(_) => panic!("a tampered path handle must fail preparation"),
        Err(error) => error,
    }
}

fn expect_prepare_infrastructure(error: FileFrontendPrepareFailure, case: &str) {
    match error {
        FileFrontendPrepareFailure::Infrastructure(_) => {}
        FileFrontendPrepareFailure::Diagnosed(FileFrontendPrepareError { diagnostic, .. }) => {
            let diagnostic_bag = diagnostic_view_for_test(diagnostic);
            let diagnostic = diagnostic_bag
                .first()
                .expect("unexpected preparation diagnostic should compact");
            panic!(
                "{case}: malformed path lookup must not fabricate a user diagnostic: {}",
                diagnostic.descriptor().code
            )
        }
    }
}

#[test]
fn private_dependency_clause_propagates_path_lookup_infrastructure_failure() {
    expect_prepare_infrastructure(
        prepare_tampered_path_clause("@core/math sin\n", "src/helper.moth"),
        "private dependency clause",
    );
}

#[test]
fn public_dependency_clause_propagates_path_lookup_infrastructure_failure() {
    expect_prepare_infrastructure(
        prepare_tampered_path_clause("$export\n@core/math sin\n", "src/@mod.moth"),
        "public dependency clause",
    );
}

#[test]
fn file_preparation_reports_wrong_table_path_lookup_as_infrastructure() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/@entry.moth");
    let interned_path = path_fork
        .try_intern_filesystem_path(&file_path, &mut string_table)
        .expect("test path should be UTF-8");
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens = tokenize(
        "@core/math sin\n",
        interned_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("tokenization should succeed");
    let other_path = path_fork
        .try_intern_portable_path("other.moth", &mut string_table)
        .expect("test path fits");
    let mut other_span_builder = ExtendedSpanBuilder::new();
    let other_tokens = tokenize(
        "@other/path sin\n",
        other_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut other_span_builder,
    )
    .expect("other file should tokenize");
    let (owner, _file_path_syntax) = owner_from_lexed_source(file_tokens);
    let (_other_owner, other_path_syntax) = owner_from_lexed_source(other_tokens);
    // The source owner keeps its own identity; only the preparing path table is another file's.
    expect_prepare_infrastructure(
        match prepare_file_from_tokens(
            owner,
            interned_path,
            other_path_syntax,
            &HeaderParseOptions::default(),
            &mut string_table,
            0,
            0,
            &mut span_builder,
            &mut PathInternerFork::empty(),
        ) {
            Ok(_) => panic!("a wrong file-owned path table must fail preparation"),
            Err(error) => error,
        },
        "public preparation boundary",
    );
}

pub(crate) fn prepare_active_root_with_role(
    source: &str,
    file_path: &Path,
    active_root_role: ModuleRootRole,
    string_table: &mut StringTable,
    span_builder: &mut ExtendedSpanBuilder,
    path_fork: &mut PathInternerFork,
) -> Result<FileFrontendPrepareOutput, FileFrontendPrepareFailure> {
    let options = HeaderParseOptions {
        selected_file: Some((
            SourceId::COMPILATION_ROOT,
            FileRole::ActiveApiOnlyModuleRoot(active_root_role),
        )),
        ..Default::default()
    };
    let style_directives = StyleDirectiveRegistry::built_ins();
    let context = HeaderTestPrepareContext {
        source_id: SourceId::COMPILATION_ROOT,
        options: &options,
        style_directives: &style_directives,
    };

    prepare_test_source_file(
        source,
        file_path,
        &context,
        string_table,
        0,
        0,
        span_builder,
        path_fork,
    )
}

fn expect_aggregation_diagnostics(failure: HeaderPreparationFailure) -> DiagnosticBag {
    match failure {
        HeaderPreparationFailure::Diagnosed(bag) => bag,
        HeaderPreparationFailure::Infrastructure(error) => {
            panic!("aggregation fixture infrastructure failure: {error:?}")
        }
    }
}

/// Test helper: run both header preparation and binding, returning the raw result.
fn prepare_and_bind_headers_result(
    mut prepared_outputs: Vec<FileFrontendPrepareOutput>,
    _span_builders: &mut [ExtendedSpanBuilder],
    external_package_registry: &ExternalPackageRegistry,
    external_imports: ExternalImportSourceResolutions<'_>,
    project_path_resolver: Option<&ProjectPathResolver>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<BoundModuleHeaders, DiagnosticBag> {
    let prepared = prepare_header_syntax(
        &mut prepared_outputs,
        string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        path_fork,
    )
    .map_err(expect_aggregation_diagnostics)?;
    bind_module_headers(
        prepared,
        external_package_registry,
        external_imports,
        &crate::compiler_frontend::public_interface::SourceProviderDependencySet::default(),
        project_path_resolver,
        &crate::compiler_frontend::source::SourceDatabase::empty(),
        string_table,
        path_fork,
    )
    .map_err(expect_aggregation_diagnostics)
}

pub(crate) fn parse_single_file_headers(source: &str) -> BoundModuleHeaders {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/@entry.moth");
    let (output, mut span_builder) = prepare_single_file_with_fork(
        source,
        &file_path,
        &file_path,
        &mut string_table,
        &mut path_fork,
    );

    prepare_and_bind_headers_result(
        vec![output],
        std::slice::from_mut(&mut span_builder),
        &ExternalPackageRegistry::new(),
        ExternalImportSourceResolutions::default(),
        None,
        &mut string_table,
        &mut path_fork,
    )
    .expect("headers should parse")
}

fn parse_single_file_headers_with_warnings(
    source: &str,
) -> (BoundModuleHeaders, CompactDiagnosticBagForTest) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/@entry.moth");
    let (mut output, mut span_builder) = prepare_single_file_with_fork(
        source,
        &file_path,
        &file_path,
        &mut string_table,
        &mut path_fork,
    );
    let warnings = compact_bag_for_test(std::mem::take(&mut output.warnings), None);

    let headers = prepare_and_bind_headers_result(
        vec![output],
        std::slice::from_mut(&mut span_builder),
        &ExternalPackageRegistry::new(),
        ExternalImportSourceResolutions::default(),
        None,
        &mut string_table,
        &mut path_fork,
    )
    .expect("headers should parse");

    (headers, warnings)
}

pub(crate) fn parse_single_file_headers_with_table(
    source: &str,
) -> (BoundModuleHeaders, StringTable) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/@entry.moth");
    let (output, mut span_builder) = prepare_single_file_with_fork(
        source,
        &file_path,
        &file_path,
        &mut string_table,
        &mut path_fork,
    );

    let headers = prepare_and_bind_headers_result(
        vec![output],
        std::slice::from_mut(&mut span_builder),
        &ExternalPackageRegistry::new(),
        ExternalImportSourceResolutions::default(),
        None,
        &mut string_table,
        &mut path_fork,
    )
    .expect("headers should parse");

    (headers, string_table)
}

fn parse_single_file_headers_with_entry(
    source: &str,
    file_path: &str,
    entry_file_path: &str,
) -> HeaderTestOutcome {
    let file_path = PathBuf::from(file_path);
    let entry_file_path = PathBuf::from(entry_file_path);
    let options = crate::compiler_frontend::tests::parse_support::fixture_file_role(
        &file_path,
        &entry_file_path,
    )
    .map_or_else(HeaderParseOptions::default, |role| HeaderParseOptions {
        selected_file: Some((SourceId::COMPILATION_ROOT, role)),
        ..Default::default()
    });
    parse_single_file_headers_with_options(source, &file_path, options)
}

/// Prepare one file as a foreign module root reached by a flattened synthetic unit.
fn parse_single_file_headers_with_reached_role(
    source: &str,
    file_path: &str,
    reached_role: FileRole,
) -> HeaderTestOutcome {
    let file_path = PathBuf::from(file_path);
    let options = HeaderParseOptions {
        root_file_ids: ModuleRootFiles::default(),
        selected_file: None,
        reached_root_roles: &[(SourceId::COMPILATION_ROOT, reached_role)],
    };
    parse_single_file_headers_with_options(source, &file_path, options)
}

fn parse_single_file_headers_with_options(
    source: &str,
    file_path: &Path,
    options: HeaderParseOptions<'_>,
) -> HeaderTestOutcome {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let external_package_registry = ExternalPackageRegistry::new();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let interned_path = path_fork
        .try_intern_filesystem_path(file_path, &mut string_table)
        .expect("test path should be UTF-8");
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens = tokenize(
        source,
        interned_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("tokenization should succeed");

    let (owner, path_syntax) = owner_from_lexed_source(file_tokens);
    let prepare_result = prepare_file_from_tokens(
        owner,
        interned_path,
        path_syntax,
        &options,
        &mut string_table,
        0,
        0,
        &mut span_builder,
        &mut path_fork,
    );

    let output = match prepare_result {
        Ok(output) => output,
        Err(FileFrontendPrepareFailure::Diagnosed(FileFrontendPrepareError {
            diagnostic, ..
        })) => {
            return HeaderTestOutcome::Diagnostics(HeaderTestDiagnostics {
                diagnostics: diagnostic_view_for_test(diagnostic),
            });
        }
        Err(FileFrontendPrepareFailure::Infrastructure(error)) => {
            panic!("header test fixture hit infrastructure failure: {error:?}")
        }
    };

    match prepare_and_bind_headers_result(
        vec![output],
        std::slice::from_mut(&mut span_builder),
        &external_package_registry,
        ExternalImportSourceResolutions::default(),
        None,
        &mut string_table,
        &mut path_fork,
    ) {
        Ok(headers) => HeaderTestOutcome::Headers(headers),
        Err(diagnostics) => HeaderTestOutcome::Diagnostics(HeaderTestDiagnostics {
            diagnostics: compact_bag_for_test(diagnostics, None),
        }),
    }
}

fn expect_header_error(outcome: HeaderTestOutcome, message: &str) -> HeaderTestDiagnostics {
    match outcome {
        HeaderTestOutcome::Headers(_) => panic!("{message}"),
        HeaderTestOutcome::Diagnostics(errors) => errors,
    }
}

fn expect_header_success(outcome: HeaderTestOutcome, message: &str) -> BoundModuleHeaders {
    match outcome {
        HeaderTestOutcome::Headers(headers) => headers,
        HeaderTestOutcome::Diagnostics(errors) => panic!("{message}: {errors:?}"),
    }
}

fn first_function_signature(headers: &BoundModuleHeaders) -> &FunctionSignatureSyntax {
    headers
        .headers
        .iter()
        .find_map(|header| match &header.kind {
            HeaderKind::Function { signature, .. } => Some(signature),
            _ => None,
        })
        .expect("expected function header")
}

fn start_function_header(headers: &BoundModuleHeaders) -> &Header {
    headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::StartFunction))
        .expect("expected start function header")
}

fn declared_header_names(headers: &BoundModuleHeaders, string_table: &StringTable) -> Vec<String> {
    let mut names = headers
        .module_symbols
        .declared_names_by_file
        .values()
        .flat_map(|names| {
            names
                .iter()
                .map(|name| string_table.resolve(*name).to_owned())
        })
        .collect::<Vec<_>>();
    names.sort_unstable();
    names
}

/// Return a borrowed canonical cursor for a header's retained body syntax.
///
/// Segmented start syntax is traversed through the canonical source owner; production headers
/// retain only the checked sequence ID instead of a token vector.
fn header_body_tokens<'a>(headers: &'a BoundModuleHeaders, header: &Header) -> TokenCursor<'a> {
    let source = headers
        .source_token_owners
        .get(&header.tokens.source())
        .expect("header body range has no prepared source token owner");
    if let Some(sequence) = header.token_sequence {
        return TokenCursor::from_sequence(
            source
                .tokens_ref()
                .token_sequence(sequence)
                .expect("header sequence should resolve through its source owner"),
        )
        .expect("header sequence cursor should be valid");
    }
    source
        .tokens_ref()
        .cursor(header.tokens)
        .expect("header range should resolve through its source owner")
}
fn default_tokens<'a>(
    headers: &'a BoundModuleHeaders,
    member: &SignatureMemberSyntax,
) -> TokenCursor<'a> {
    let source = headers
        .source_token_owners
        .get(
            &member
                .span
                .expect("expected authored parameter span")
                .source(),
        )
        .expect("default has no prepared source owner")
        .tokens_ref();
    match member
        .default
        .expect("expected a retained default")
        .view(source)
        .unwrap()
    {
        SignatureDefaultView::Range(range) => source.cursor(range).unwrap(),
        SignatureDefaultView::Sequence(sequence) => sequence.cursor().unwrap(),
    }
}

fn symbol_tokens_in_header_body(
    headers: &BoundModuleHeaders,
    header: &Header,
    string_table: &StringTable,
) -> Vec<String> {
    let mut cursor = header_body_tokens(headers, header);
    let mut symbols = Vec::new();
    while let Some(token) = cursor.advance() {
        if token.tag() == crate::compiler_frontend::tokenizer::tokens::TokenTag::SYMBOL
            && let Some(symbol) = token.string_id()
        {
            symbols.push(string_table.resolve(symbol).to_owned());
        }
        if token.is_eof() {
            break;
        }
    }
    symbols
}

#[test]
fn start_function_dependencies_stay_empty_even_with_imported_runtime_template_tokens() {
    let headers = parse_single_file_headers("func basic()\n[basic]\n");
    let start_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::StartFunction))
        .expect("expected start function header");

    assert!(
        start_header.local_ordering_hints.is_empty(),
        "start function headers must not carry dependency-graph edges"
    );
}

#[test]
fn compile_time_constant_headers_are_parsed() {
    let headers = parse_single_file_headers("theme #= \"dark\"\n");
    assert!(
        headers
            .headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::Constant { .. })),
        "expected compile-time constant header"
    );
}

#[test]
fn capacity_references_extract_value_refs_without_treating_element_type_as_value_ref() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/test.moth");
    let source = "make {items ~[capacity MyType]  -> I32:\n    return 1\n}\n";
    let (output, mut span_builder) = prepare_single_file_with_fork(
        source,
        &file_path,
        &file_path,
        &mut string_table,
        &mut path_fork,
    );

    let headers = prepare_and_bind_headers_result(
        vec![output],
        std::slice::from_mut(&mut span_builder),
        &ExternalPackageRegistry::new(),
        ExternalImportSourceResolutions::default(),
        None,
        &mut string_table,
        &mut path_fork,
    )
    .expect("headers should parse");

    let make_header = headers
        .headers
        .iter()
        .find(|h| {
            matches!(h.kind, HeaderKind::Function { .. }) && h.declaration_path != PathId::ROOT
        })
        .expect("make header should exist");

    let capacity_names: Vec<_> = make_header
        .capacity_references
        .iter()
        .map(|r| string_table.resolve(r.name))
        .collect();

    assert!(
        capacity_names.contains(&"capacity"),
        "bare capacity syntax should reference the capacity constant"
    );
    assert!(
        !capacity_names.contains(&"MyType"),
        "element type name must not be treated as a capacity value reference"
    );
}

#[test]
fn custom_inline_and_payload_capacities_bind_in_authored_order() {
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let file = PathBuf::from("src/test.moth");
    let source = "size #= 3\nShape = (child = (items [size I32], cb {values [size I32]}) : Ready = (nested = (items [size I32])))\n";
    let (output, mut spans) =
        prepare_single_file_with_fork(source, &file, &file, &mut strings, &mut paths);
    let headers = prepare_and_bind_headers_result(
        vec![output],
        std::slice::from_mut(&mut spans),
        &ExternalPackageRegistry::new(),
        ExternalImportSourceResolutions::default(),
        None,
        &mut strings,
        &mut paths,
    )
    .expect("custom capacity references should bind");
    let header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Custom { .. }))
        .expect("custom header");
    let mut bindings = Vec::new();
    header
        .kind
        .visit_member_lists(|members| {
            for member in members {
                member.visit_dependencies(&mut |dependency| {
                    if let SignatureDependency::Type(ParsedTypeRef::Collection {
                        fixed_capacity:
                            Some(ParsedCollectionCapacity::BareConstant { local_binding, .. }),
                        ..
                    }) = dependency
                    {
                        bindings.push(*local_binding);
                    }
                    Ok::<_, std::convert::Infallible>(())
                })?;
            }
            Ok::<_, std::convert::Infallible>(())
        })
        .unwrap_or_else(|never| match never {});
    assert_eq!(bindings.len(), 3);
    assert!(bindings[0].is_some());
    assert_eq!(bindings[0], bindings[1]);
    assert_eq!(bindings[1], bindings[2]);
}

fn prepare_source_contract_syntax(source: &str) -> Result<PreparedHeaderSyntax, DiagnosticBag> {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/@entry.moth");
    let (output, _) = prepare_single_file_with_fork(
        source,
        &file_path,
        &file_path,
        &mut string_table,
        &mut path_fork,
    );
    prepare_header_syntax(
        &mut [output],
        &mut string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut path_fork,
    )
    .map_err(expect_aggregation_diagnostics)
}

#[test]
fn malformed_nested_template_constant_initializer_reports_eof_delimiter_error() {
    let result = parse_single_file_headers_with_entry(
        "broken #= [:\n<table>\n    [:<tr>[:<td>[from]]]\n</table>\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );

    assert!(
        matches!(&result, HeaderTestOutcome::Diagnostics(_)),
        "nested unterminated templates should fail instead of hanging"
    );
    let errors = expect_header_error(result, "expected parse errors");

    assert!(
        errors
            .diagnostics
            .views()
            .any(|diagnostic| { diagnostic.descriptor().code == "MOTH-SYNTAX-0022" })
    );
}

/// Match punctuation and contextual closure delimiters must not change the owned function range.
#[test]
fn function_body_retains_closures_and_malformed_arm_headers() {
    let sources = [
        (
            "work {:\n    if accepts({candidate: return candidate}) {\n        wrapped = [accepts({candidate: return candidate}):accepted]\n    }\n}\nnext {:}\n",
            3,
        ),
        (
            "work {:\n    label = [:héllo]\n    if value {\n        case -1\n        case 0: use_it([:case Ready: {ok}; =>])\n        else:\n    }\n}\nnext {:}\n",
            2,
        ),
    ];

    for (source, closer_occurrence) in sources {
        let headers = parse_single_file_headers(source);
        let header = headers
            .headers
            .iter()
            .find(|header| header.name_span == Some(source_span_for(source, "work", 0)))
            .expect("expected the function header");
        let closing_brace = source_span_for(source, "}", closer_occurrence);
        // The half-open range excludes the callable's own `}` but includes every nested scope.
        let range = header_body_tokens(&headers, header).range();
        let terminator = headers
            .source_token_owners
            .get(&range.source())
            .expect("the function body range has a prepared source owner")
            .tokens_ref()
            .token(range.end())
            .expect("the function body terminator should resolve");
        assert_eq!(
            terminator.tag(),
            crate::compiler_frontend::tokenizer::tokens::TokenTag::CLOSE_CURLY,
            "the captured function body should end at a brace: {source:?}"
        );
        assert_eq!(
            terminator.source_span(),
            closing_brace,
            "the captured function body should end at its own closing brace: {source:?}"
        );
    }
}

/// Verifies that header preparation and binding correctly aggregate per-file outputs from multiple source files.
///
/// WHAT: entry file contributes runtime templates, const templates, and a start function;
///       a non-entry package file contributes declarations; a module-root file contributes its
///       public surface.
/// WHY: this is the primary observable boundary for per-file header output.
pub(crate) fn parse_multi_file_headers(
    sources: &[(String, String)],
    entry_path: &str,
) -> BoundModuleHeaders {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let entry_file_path = PathBuf::from(entry_path);
    let external_package_registry = ExternalPackageRegistry::new();
    let options = HeaderParseOptions::default();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let prepare_context = HeaderTestPrepareContext {
        source_id: SourceId::COMPILATION_ROOT,
        options: &options,
        style_directives: &style_directives,
    };

    let mut prepared_outputs = Vec::new();
    let mut span_builders = Vec::with_capacity(sources.len());
    let mut const_template_offset = 0usize;
    let mut runtime_fragment_offset = 0usize;

    for (source, path_str) in sources {
        let file_path = PathBuf::from(path_str);
        let source_id = SourceId::from_index(span_builders.len());
        let options = crate::compiler_frontend::tests::parse_support::fixture_file_role(
            &file_path,
            &entry_file_path,
        )
        .map_or_else(HeaderParseOptions::default, |role| HeaderParseOptions {
            selected_file: Some((source_id, role)),
            ..Default::default()
        });
        let mut span_builder = ExtendedSpanBuilder::new();
        let output = prepare_test_source_file(
            source,
            &file_path,
            &HeaderTestPrepareContext {
                source_id,
                options: &options,
                ..prepare_context
            },
            &mut string_table,
            const_template_offset,
            runtime_fragment_offset,
            &mut span_builder,
            &mut path_fork,
        )
        .expect("preparation should succeed");

        const_template_offset += output.const_template_count;
        runtime_fragment_offset += output.runtime_fragment_count;
        prepared_outputs.push(output);
        span_builders.push(span_builder);
    }

    prepare_and_bind_headers_result(
        prepared_outputs,
        &mut span_builders,
        &external_package_registry,
        ExternalImportSourceResolutions::default(),
        None,
        &mut string_table,
        &mut path_fork,
    )
    .expect("headers should parse")
}

/// Parse multiple files and return the full result together with collected warnings and the
/// string table so tests can inspect both success and failure paths.
fn parse_multi_file_headers_with_result(
    sources: &[(String, String)],
    entry_path: &str,
) -> (
    Result<BoundModuleHeaders, DiagnosticBag>,
    CompactDiagnosticBagForTest,
    StringTable,
) {
    let (result, warnings, string_table, _path_fork) =
        parse_multi_file_headers_with_path(sources, entry_path);
    (result, warnings, string_table)
}

fn parse_multi_file_headers_with_path(
    sources: &[(String, String)],
    entry_path: &str,
) -> (
    Result<BoundModuleHeaders, DiagnosticBag>,
    CompactDiagnosticBagForTest,
    StringTable,
    PathInternerFork,
) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let entry_file_path = PathBuf::from(entry_path);
    let external_package_registry = ExternalPackageRegistry::new();
    let options = HeaderParseOptions::default();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let prepare_context = HeaderTestPrepareContext {
        source_id: SourceId::COMPILATION_ROOT,
        options: &options,
        style_directives: &style_directives,
    };

    let mut prepared_outputs = Vec::new();
    let mut span_builders = Vec::with_capacity(sources.len());
    let mut warnings = DiagnosticBag::new();
    let mut diagnostic_bag = DiagnosticBag::new();
    let mut const_template_offset = 0usize;
    let mut runtime_fragment_offset = 0usize;

    for (source, path_str) in sources {
        let file_path = PathBuf::from(path_str);
        let source_id = SourceId::from_index(span_builders.len());
        let options = crate::compiler_frontend::tests::parse_support::fixture_file_role(
            &file_path,
            &entry_file_path,
        )
        .map_or_else(HeaderParseOptions::default, |role| HeaderParseOptions {
            selected_file: Some((source_id, role)),
            ..Default::default()
        });
        let mut span_builder = ExtendedSpanBuilder::new();
        match prepare_test_source_file(
            source,
            &file_path,
            &HeaderTestPrepareContext {
                source_id,
                options: &options,
                ..prepare_context
            },
            &mut string_table,
            const_template_offset,
            runtime_fragment_offset,
            &mut span_builder,
            &mut path_fork,
        ) {
            Ok(mut output) => {
                const_template_offset += output.const_template_count;
                runtime_fragment_offset += output.runtime_fragment_count;
                warnings.append(std::mem::take(&mut output.warnings));
                prepared_outputs.push(output);
            }
            Err(FileFrontendPrepareFailure::Diagnosed(FileFrontendPrepareError {
                warnings: file_warnings,
                diagnostic,
                ..
            })) => {
                warnings.append(file_warnings);
                diagnostic_bag.push(diagnostic);
            }
            Err(FileFrontendPrepareFailure::Infrastructure(error)) => {
                panic!("multi-file header test hit infrastructure failure: {error:?}")
            }
        }
        span_builders.push(span_builder);
    }

    if diagnostic_bag.has_errors() {
        return (
            Err(diagnostic_bag),
            compact_bag_for_test(warnings, None),
            string_table,
            path_fork,
        );
    }

    let result = prepare_and_bind_headers_result(
        prepared_outputs,
        &mut span_builders,
        &external_package_registry,
        ExternalImportSourceResolutions::default(),
        None,
        &mut string_table,
        &mut path_fork,
    );

    (
        result,
        compact_bag_for_test(warnings, None),
        string_table,
        path_fork,
    )
}

fn empty_void_function_def(name: &str) -> ExternalFunctionDef {
    ExternalFunctionDef {
        name: name.to_owned(),
        parameters: Vec::new(),
        return_contract: external_returns(
            external_success_returns(ExternalAbiType::Void, ExternalReturnAlias::Fresh),
            None,
        ),
        const_eval: None,
        numeric_contract: ExternalNumericContract::Unknown,
        lowerings: ExternalFunctionLowerings::default(),
    }
}

fn registry_with_prelude_function_symbol(name: &'static str) -> ExternalPackageRegistry {
    let mut registry = ExternalPackageRegistry::new();
    let package_id = registry
        .register_package(
            "@builder/test/prelude_symbol",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package registration should not collide");
    let function_id = ExternalFunctionId::Synthetic(7_000);
    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_single(name),
            function_id,
            empty_void_function_def(name),
        )
        .expect("test function registration should not collide");
    registry
        .register_prelude_symbol(name, ExternalSymbolId::Function(function_id))
        .expect("prelude symbol registration should not collide");
    registry
}

fn registry_with_prelude_type_symbol(name: &'static str) -> ExternalPackageRegistry {
    let mut registry = ExternalPackageRegistry::new();
    let package_id = registry
        .register_package(
            "@builder/test/prelude_type",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package registration should not collide");
    let type_id = ExternalTypeId(7_100);
    registry
        .register_type_at_path(
            package_id,
            ExternalSymbolPath::from_single(name),
            type_id,
            ExternalTypeDef {
                name: name.to_owned(),
                package_id,
                abi_type: ExternalAbiType::Handle,
            },
        )
        .expect("test type registration should not collide");
    registry
        .register_prelude_symbol(name, ExternalSymbolId::Type(type_id))
        .expect("prelude type registration should not collide");
    registry
}

fn assert_generic_dependency_name_collision(source: &str) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/@entry.moth");
    let options = HeaderParseOptions::default();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let context = HeaderTestPrepareContext {
        source_id: SourceId::COMPILATION_ROOT,
        options: &options,
        style_directives: &style_directives,
    };
    let mut span_builder = ExtendedSpanBuilder::new();
    let diagnostic = match prepare_test_source_file(
        source,
        &file_path,
        &context,
        &mut string_table,
        0,
        0,
        &mut span_builder,
        &mut path_fork,
    ) {
        Ok(_) => panic!("dependency names must reserve matching generic parameter names"),
        Err(FileFrontendPrepareFailure::Diagnosed(FileFrontendPrepareError {
            diagnostic, ..
        })) => diagnostic,
        Err(FileFrontendPrepareFailure::Infrastructure(error)) => {
            panic!("generic-name collision became infrastructure failure: {error:?}")
        }
    };

    let diagnostic_bag = diagnostic_view_for_test(diagnostic);
    let diagnostic = diagnostic_bag
        .first()
        .expect("generic-parameter collision diagnostic should compact");
    assert_eq!(
        diagnostic.reason_key(),
        Some("invalid_declaration.generic_parameter_name_collision"),
        "unexpected dependency-name diagnostic"
    );
}

fn malformed_direct_selection_clause(range: DependencySelectionRange) -> RetainedDependencyClause {
    let provider = RetainedDependencyPath {
        span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
        path: PathId::ROOT,
        path_syntax: crate::compiler_frontend::paths::path_syntax::PathSyntaxId::NONE,
        target: crate::compiler_frontend::headers::dependency_target::DependencyTargetKind::Source,
        provider_target: None,
        local_source_id: None,
        dependency_shell_id: DependencyShellId::new(SourceId::COMPILATION_ROOT, 0),
    };
    RetainedDependencyClause {
        dependency: provider,

        binding: DependencyBindingSyntax::DirectSelections { range },
        export_mode: HeaderExportMode::Private,
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedTypeAnchorSnapshot {
    span: SourceSpan,
    expected_text: String,
}

fn push_parsed_type_anchor(
    span: Option<SourceSpan>,
    expected_text: String,
    snapshots: &mut Vec<ParsedTypeAnchorSnapshot>,
) {
    snapshots.push(ParsedTypeAnchorSnapshot {
        span: span.expect("authored parsed type anchor should retain its span"),
        expected_text,
    });
}

fn collect_parsed_type_anchor_snapshots(
    parsed_type: &ParsedTypeRef,
    string_table: &StringTable,
    snapshots: &mut Vec<ParsedTypeAnchorSnapshot>,
) {
    match parsed_type {
        ParsedTypeRef::Inferred => {}
        ParsedTypeRef::Named { name, span, .. } => {
            push_parsed_type_anchor(*span, string_table.resolve(*name).to_owned(), snapshots)
        }
        ParsedTypeRef::Qualified { path, span, .. } => {
            push_parsed_type_anchor(*span, string_table.resolve(path[0]).to_owned(), snapshots)
        }
        ParsedTypeRef::Applied {
            base,
            arguments,
            span,
        } => {
            push_parsed_type_anchor(*span, "of".to_owned(), snapshots);
            collect_parsed_type_anchor_snapshots(base, string_table, snapshots);
            for argument in arguments {
                collect_parsed_type_anchor_snapshots(argument, string_table, snapshots);
            }
        }
        ParsedTypeRef::BuiltinBool { span } | ParsedTypeRef::BuiltinChar { span } => {
            let expected_text = match parsed_type {
                ParsedTypeRef::BuiltinBool { .. } => "Bool",
                ParsedTypeRef::BuiltinChar { .. } => "Char",
                _ => unreachable!("matched builtin type"),
            };
            push_parsed_type_anchor(*span, expected_text.to_owned(), snapshots);
        }
        ParsedTypeRef::BuiltinFixedScalar { scalar, span } => {
            push_parsed_type_anchor(*span, scalar.name().to_owned(), snapshots);
        }
        ParsedTypeRef::BuiltinNumber { scale, span } => {
            push_parsed_type_anchor(*span, scale.to_string(), snapshots);
        }
        ParsedTypeRef::Collection {
            element,
            span,
            fixed_capacity,
        } => {
            push_parsed_type_anchor(*span, "[".to_owned(), snapshots);
            collect_parsed_type_anchor_snapshots(element, string_table, snapshots);
            if let Some(capacity) = fixed_capacity {
                match capacity {
                    ParsedCollectionCapacity::Literal { value, span } => {
                        push_parsed_type_anchor(*span, value.to_string(), snapshots)
                    }
                    ParsedCollectionCapacity::BareConstant { name, span, .. } => {
                        push_parsed_type_anchor(
                            *span,
                            string_table.resolve(*name).to_owned(),
                            snapshots,
                        )
                    }
                }
            }
        }
        ParsedTypeRef::Map { key, value, span } => {
            push_parsed_type_anchor(*span, "[".to_owned(), snapshots);
            collect_parsed_type_anchor_snapshots(key, string_table, snapshots);
            collect_parsed_type_anchor_snapshots(value, string_table, snapshots);
        }
        ParsedTypeRef::Optional { inner, span } => {
            push_parsed_type_anchor(*span, "?".to_owned(), snapshots);
            collect_parsed_type_anchor_snapshots(inner, string_table, snapshots);
        }
        ParsedTypeRef::This { .. } => {}
    }
}

fn snapshot_prepared_type_anchors(
    prepared: &FileFrontendPrepareOutput,
    string_table: &StringTable,
) -> (usize, usize, Vec<ParsedTypeAnchorSnapshot>) {
    let mut type_alias_count = 0;
    let mut inferred_count = 0;
    let mut anchors = Vec::new();
    for header in &prepared.headers {
        match &header.kind {
            HeaderKind::TypeAlias { target } => {
                type_alias_count += 1;
                collect_parsed_type_anchor_snapshots(target, string_table, &mut anchors);
            }
            HeaderKind::Constant { declaration } => {
                inferred_count += usize::from(matches!(
                    declaration.type_annotation,
                    ParsedTypeRef::Inferred
                ));
                collect_parsed_type_anchor_snapshots(
                    &declaration.type_annotation,
                    string_table,
                    &mut anchors,
                );
            }
            _ => {}
        }
    }
    (type_alias_count, inferred_count, anchors)
}
