//! Stage 0 module preparation regression tests.
//!
//! WHAT: file-preparation strategy selection, deterministic local-table merging and remapping, the
//!       exactly-once preparation invariant, and the prepared payload one module compile receives.
//! WHY: these tests exercise scheduling and merge invariants that integration cases cannot inspect
//!      directly, while keeping test code out of the production preparation module. Two cases
//!      deliberately cross into `compile_module` because they own the preparation/semantic seam
//!      itself: that retained syntax reaches semantic compilation without a second file
//!      preparation, and that a Stage 0 root role reaches interface projection intact. The
//!      semantic stages behind that call are tested with their own owners.

use super::super::prepared_source::{PreparedSourceInput, PreparedSourceKind};
use crate::builder_surface::SourceFileKindRegistry;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportResolutionTable;
use crate::compiler_frontend::CompilerFrontend;
use crate::compiler_frontend::compiler_messages::diagnostics::{
    boundary_accumulator::BoundaryAccumulator,
    families::templates::{self, MalformedCssTemplateView},
    foreign::SiteRef,
    freeze::InstallMode,
    test_support::compact_bag_for_test,
};
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::{
    CssTemplateWarning, DiagnosticBag, DiagnosticDiscoveryStops, DiagnosticSeverity,
    MalformedTemplateReason, PreparedFailure,
};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::SourceTokenOwner;
use crate::compiler_frontend::headers::parse_file_headers::{
    FileFrontendPrepareOutput, FileRole, Header, HeaderKind, HeaderParseOptions,
    PreparedHeaderSyntax, SourcePreparationDelta, parse_file_headers_with_table,
    prepare_header_syntax,
};
use crate::compiler_frontend::module_compilation::{
    ModuleCompilationContext, ModuleCompilationOutcome, ProviderMaterialisationRegistry,
    compile_module,
};
use crate::compiler_frontend::paths::module_roots::{ModuleRootRecord, ModuleRootTable};
use crate::compiler_frontend::paths::path_resolution::ProjectPathResolver;
use crate::compiler_frontend::paths::path_syntax::PathSyntaxTable;
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, ModuleRootRole, OriginFunctionId, StableModuleOriginIdentity,
    StablePackageIdentity,
};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, SourceDatabase, SourceDatabaseBuilder, SourceId, SourceSpan,
};
use crate::compiler_frontend::source_module_origin::SourceModuleOriginTable;
use crate::compiler_frontend::source_packages::root_file::PreparedSourcePackageRoots;
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::lexer::tokenize;
use crate::compiler_frontend::tokenizer::tokens::{TokenCursor, TokenTag, TokenizerEntryMode};
use crate::compiler_frontend::{
    FrontendFilePrepareContext, FrontendFilePrepareInput, FrontendFilePrepareSource,
};
use crate::projects::settings::Config;
use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Retain a canonical owner and its preparing path table under their registered source identity.
fn moth_prepared_input(
    source_files: &SourceDatabase,
    source_path: &Path,
    owner: SourceTokenOwner,
    path_syntax: Arc<PathSyntaxTable>,
) -> PreparedSourceInput {
    let identity = source_files
        .get_by_canonical_path(source_path)
        .expect("test source should have a registered identity");
    assert_eq!(
        owner.source_id(),
        identity.id,
        "test source owner should retain its registered identity"
    );
    PreparedSourceInput {
        source_id: identity.id,
        source: PreparedSourceKind::Moth { owner, path_syntax },
    }
}

/// Tokenize the registered source while borrowing its caller-owned span builder.
///
/// The tokenizer writes logical path identities through a fork minted from the source
/// database so prepared inputs stay in the database's numeric path domain.
fn tokenized_moth_prepared_input(
    source_files: &SourceDatabase,
    style_directives: &StyleDirectiveRegistry,
    string_table: &mut StringTable,
    source_path: PathBuf,
    source_code: &str,
    span_builder: &mut ExtendedSpanBuilder,
) -> PreparedSourceInput {
    let mut path_fork = source_files.fork_path_interner();
    let (owner, path_syntax) = CompilerFrontend::tokenize_source(
        source_files,
        style_directives,
        source_code,
        &source_path,
        TokenizerEntryMode::SourceFile,
        string_table,
        &mut path_fork,
        span_builder,
    )
    .expect("test source should tokenize");
    moth_prepared_input(source_files, &source_path, owner, path_syntax)
}

fn source_byte_count(input_files: &[PreparedSourceInput], source_files: &SourceDatabase) -> usize {
    input_files
        .iter()
        .map(|input| {
            source_files
                .retained_text(input.source_id())
                .expect("test source should retain its snapshot")
                .len()
        })
        .sum()
}

struct FrontendPreparationInputs {
    style_directives: StyleDirectiveRegistry,
    string_table: StringTable,
    path_fork: PathInternerFork,
    source_files: Arc<SourceDatabase>,
}

struct FrontendPreparationFixture {
    _temp_dir: tempfile::TempDir,
    frontend: FrontendPreparationInputs,
    input_files: Vec<PreparedSourceInput>,
    /// Original source builders retained across file preparation and merge.
    span_builders: SourceDatabaseBuilder,
    entry_file_path: PathBuf,
}

fn frontend_preparation_fixture(file_sources: &[(&str, &str)]) -> FrontendPreparationFixture {
    let temp_dir = tempfile::tempdir().expect("should create temp dir");
    let mut canonical_paths = Vec::new();

    for (file_name, source) in file_sources {
        let path = temp_dir.path().join(file_name);
        fs::write(&path, source).expect("test source file should be written");
        let canonical = fs::canonicalize(&path).expect("test source file should canonicalize");
        canonical_paths.push(canonical);
    }

    let entry_file_path = canonical_paths
        .first()
        .expect("fixture should include at least one source file")
        .clone();

    let mut string_table = StringTable::new();
    let mut source_files = SourceDatabase::build(
        canonical_paths.iter().map(PathBuf::as_path),
        &entry_file_path,
        None,
        &mut string_table,
    )
    .expect("source file table should build");
    // Tokenization must mint logical path identities in the source database's domain so the
    // prepared inputs and the fixture fork share one authoritative base.
    let mut path_fork = source_files.fork_path_interner();
    for (canonical, (_, source)) in canonical_paths.iter().zip(file_sources) {
        let source_id = source_files
            .get_by_canonical_path(canonical)
            .expect("test source should have a registered identity")
            .id;
        source_files
            .retain_text(source_id, (*source).to_owned())
            .expect("test source snapshot should be retained");
    }

    let mut span_builders = SourceDatabaseBuilder::new(source_files);
    let (source_files, mut source_spans) = span_builders.split();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut input_files = Vec::with_capacity(canonical_paths.len());
    for (canonical, (_, source)) in canonical_paths.iter().zip(file_sources) {
        let source_id = source_files
            .get_by_canonical_path(canonical)
            .expect("test source should have a registered identity")
            .id;
        let mut span_builder = source_spans.take_span_builder(source_id);
        let (owner, path_syntax) = CompilerFrontend::tokenize_source(
            source_files,
            &style_directives,
            source,
            canonical,
            TokenizerEntryMode::SourceFile,
            &mut string_table,
            &mut path_fork,
            &mut span_builder,
        )
        .expect("fixture source should tokenize");
        input_files.push(moth_prepared_input(
            source_files,
            canonical,
            owner,
            path_syntax,
        ));
        source_spans.retain_span_builder(source_id, span_builder);
    }

    let frontend = FrontendPreparationInputs {
        style_directives,
        string_table,
        path_fork,
        source_files: Arc::clone(source_files),
    };

    FrontendPreparationFixture {
        _temp_dir: temp_dir,
        frontend,
        input_files,
        span_builders,
        entry_file_path,
    }
}

fn source_path_for_header(headers: &PreparedHeaderSyntax, header: &Header) -> PathId {
    headers
        .module_symbols
        .source_paths_by_source_id
        .get(&header.tokens.source())
        .copied()
        .expect("every retained header should have a source-path owner")
}

fn token_slice_for_header<'a>(
    headers: &'a PreparedHeaderSyntax,
    header: &Header,
) -> TokenCursor<'a> {
    let source = headers
        .source_token_owners
        .get(&header.tokens.source())
        .expect("every retained header should have a token owner");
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
fn find_symbol_id(
    mut cursor: TokenCursor<'_>,
    string_table: &StringTable,
    expected: &str,
) -> Option<crate::compiler_frontend::symbols::string_interning::StringId> {
    while let Some(token) = cursor.advance() {
        if token.tag() == TokenTag::SYMBOL
            && token
                .string_id()
                .is_some_and(|id| string_table.resolve(id) == expected)
        {
            return token.string_id();
        }
        if token.is_eof() {
            break;
        }
    }
    None
}

fn find_symbol_span(
    mut cursor: TokenCursor<'_>,
    string_table: &StringTable,
    expected: &str,
) -> Option<SourceSpan> {
    while let Some(token) = cursor.advance() {
        if token.tag() == TokenTag::SYMBOL
            && token
                .string_id()
                .is_some_and(|id| string_table.resolve(id) == expected)
        {
            return Some(token.source_span());
        }
        if token.is_eof() {
            break;
        }
    }
    None
}
fn header_source_file_names(
    headers: &PreparedHeaderSyntax,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Vec<String> {
    headers
        .headers
        .iter()
        .map(|header| {
            path_fork
                .render_native(
                    source_path_for_header(headers, header),
                    string_table,
                    &mut Vec::new(),
                )
                .file_name()
                .expect("test logical source path should have a file name")
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

fn chunked_fixture_sources() -> Vec<(String, String)> {
    (0..super::FILE_PREPARATION_ALWAYS_PARALLEL_FILE_COUNT)
        .map(|index| {
            (
                format!("{index}.moth"),
                format!("value_{index} #= {index}\n"),
            )
        })
        .collect()
}

fn fixture_source_refs(file_sources: &[(String, String)]) -> Vec<(&str, &str)> {
    file_sources
        .iter()
        .map(|(file_name, source)| (file_name.as_str(), source.as_str()))
        .collect()
}

#[test]
fn fused_preparation_merges_local_forks_and_resolves_source_and_generated_strings() {
    let temp_dir = tempfile::tempdir().expect("should create temp dir");
    let file_a = temp_dir.path().join("a.moth");
    let file_b = temp_dir.path().join("b.moth");
    // File A is the entry file with a runtime statement and a const template (which generates
    // a synthetic header name during header parsing).
    fs::write(&file_a, "alpha = 1\n[:[hello]]\n").unwrap();
    // File B is a normal source file with an exported constant declaration.
    fs::write(&file_b, "beta #= 2\n").unwrap();

    let canonical_a = fs::canonicalize(&file_a).unwrap();
    let canonical_b = fs::canonicalize(&file_b).unwrap();

    let mut string_table = StringTable::new();
    let source_files = Arc::new(
        SourceDatabase::build(
            &[&canonical_a, &canonical_b],
            &canonical_a,
            None,
            &mut string_table,
        )
        .expect("source file table should build"),
    );

    let module_table_size_before = string_table.len();

    let style_directives = StyleDirectiveRegistry::built_ins();
    let external_package_registry = Arc::new(ExternalPackageRegistry::new());
    let mut frontend = CompilerFrontend::new(
        Config::new(temp_dir.path().to_path_buf()).frontend_options(),
        string_table,
        source_files.fork_path_interner(),
        &style_directives,
        &external_package_registry,
        None,
        &source_files,
    );

    let options = HeaderParseOptions {
        root_file_ids: Default::default(),
        selected_file: frontend
            .source_files
            .get_by_canonical_path(&canonical_a)
            .map(|i| (i.id, FileRole::ActiveEntryRoot)),
        reached_root_roles: &[],
    };

    // Helper to prepare one file using the local-table variant and merge its delta back
    // into the module string table, returning the remapped output. Tokenization borrows the
    // source's span builder, and preparation returns it inside the delta before any outcome
    // can escape.
    let mut retained_span_builders = Vec::new();
    let mut prepare_and_merge = |source_code: &str,
                                 source_path: &std::path::PathBuf,
                                 const_template_offset: usize,
                                 runtime_fragment_offset: usize| {
        let source_id = frontend
            .source_files
            .get_by_canonical_path(source_path)
            .expect("test source should have a registered identity")
            .id;
        let mut span_builder = ExtendedSpanBuilder::new();
        let (owner, path_syntax) = CompilerFrontend::tokenize_source(
            frontend.source_files,
            frontend.style_directives,
            source_code,
            source_path,
            TokenizerEntryMode::SourceFile,
            &mut frontend.string_table,
            &mut frontend.path_fork,
            &mut span_builder,
        )
        .expect("test source should tokenize");

        let fork_source = frontend.string_table.fork_source();
        let (mut local_string_table, base_len) = fork_source.fork_for_module().into_parts();
        let mut local_path_fork = frontend.path_fork.fork_source().fork_for_module();

        let SourcePreparationDelta {
            span_builder,
            result,
            ..
        } = {
            let prepare_context = FrontendFilePrepareContext {
                source_files: frontend.source_files,
                style_directives: frontend.style_directives,
                options: &options,
            };
            let input = FrontendFilePrepareInput {
                source: FrontendFilePrepareSource::Moth { owner, path_syntax },
                source_id,
                span_builder,
                const_template_offset,
                runtime_fragment_offset,
            };

            CompilerFrontend::prepare_file_frontend_local(
                &prepare_context,
                input,
                &mut local_string_table,
                &mut local_path_fork,
            )
        };
        retained_span_builders.push((source_id, span_builder));

        let remap = frontend
            .string_table
            .merge_delta_from(&local_string_table, base_len);
        let path_remap = frontend
            .path_fork
            .merge_delta_from(&local_path_fork, &remap)
            .expect("chunk-local paths should merge into the module path fork");
        match result {
            Ok(mut output) => {
                output
                    .remap_string_ids(&remap)
                    .expect("chunk-local output should remap into the module table");
                output
                    .remap_path_ids(&path_remap)
                    .expect("chunk-local output paths should remap into the module table");
                output
                    .freeze_path_syntax(&frontend.string_table, &mut frontend.path_fork)
                    .expect("remapped output should pass the prepared-file invariant gate");
                Ok(output)
            }
            Err(
                crate::compiler_frontend::headers::parse_file_headers::FileFrontendPrepareFailure::Diagnosed(
                    mut error,
                ),
            ) => {
                error.remap_string_ids(&remap);
                error.remap_path_ids(&path_remap);
                Err(error)
            }
            Err(
                crate::compiler_frontend::headers::parse_file_headers::FileFrontendPrepareFailure::Infrastructure(
                    error,
                ),
            ) => panic!("test preparation encountered infrastructure failure: {error:?}"),
        }
    };

    // Prepare file A (entry) — tokenization creates "alpha" and "hello"; header parsing
    // creates the synthetic "#const_template0" name for the const template.
    let output_a = prepare_and_merge("alpha = 1\n[:[hello]]\n", &canonical_a, 0, 0)
        .expect("file A preparation should succeed");

    // Prepare file B — tokenization creates "beta".
    let output_b = prepare_and_merge(
        "beta #= 2\n",
        &canonical_b,
        output_a.const_template_count,
        output_a.runtime_fragment_count,
    )
    .expect("file B preparation should succeed");

    // The module table should have grown: source strings (alpha, hello, beta) plus
    // header-generated strings (#const_template0 and possibly others).
    assert!(
        frontend.string_table.len() > module_table_size_before + 2,
        "module table should contain source strings plus header-generated strings"
    );

    // Aggregate the remapped outputs. Preparation is where Stage 0's merge finishes, so every
    // assertion below reads the prepared syntax directly: binding against provider interfaces
    // would add a provider-dependent stage that cannot change a string identity.
    let headers = prepare_header_syntax(
        &mut [output_a, output_b],
        &mut frontend.string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut frontend.path_fork,
    )
    .expect("header syntax preparation should succeed");

    let beta_header = headers.headers.iter().find(|h| {
        frontend
            .path_fork
            .component(h.declaration_path)
            .map(|id| frontend.string_table.resolve(id))
            == Some("beta")
    });
    assert!(
        beta_header.is_some(),
        "beta header should exist with name resolvable through module table"
    );

    // Verify header-generated string "#const_template0" resolves correctly after merge.
    let const_template_header = headers
        .headers
        .iter()
        .find(|h| matches!(h.kind, HeaderKind::ConstTemplate { .. }));
    assert!(
        const_template_header.is_some(),
        "const template header should exist"
    );
    let const_template_name = const_template_header.unwrap().declaration_path;
    let const_template_name = frontend
        .path_fork
        .component(const_template_name)
        .map(|id| frontend.string_table.resolve(id))
        .expect("const template should have a name");
    assert_eq!(
        const_template_name, "#const_template0",
        "generated const template name should resolve through module table"
    );

    // Verify token symbols inside the const template also resolve.
    let hello_token = find_symbol_id(
        token_slice_for_header(&headers, const_template_header.unwrap()),
        &frontend.string_table,
        "hello",
    );
    assert!(
        hello_token.is_some(),
        "hello symbol inside const template should resolve through module table"
    );

    // Verify that beta and the const template have different global IDs, proving
    // non-identity remapping occurred for at least one file's local suffix.
    let beta_id = frontend
        .path_fork
        .component(beta_header.unwrap().declaration_path)
        .expect("beta should have a name ID");
    let const_template_id = frontend
        .path_fork
        .component(const_template_header.unwrap().declaration_path)
        .expect("const template should have a name ID");
    assert_ne!(
        beta_id, const_template_id,
        "beta and #const_template0 should have different global IDs after non-identity remapping"
    );
}

//  ----------------------------------------------------------------------
//  Phase boundary: preparation retains PreparedHeaderSyntax for semantic compilation
//  ----------------------------------------------------------------------

/// Demonstrate the provider-independent preparation/semantic phase boundary and guard against
/// semantic compilation regaining source or token inputs.
///
/// WHAT: `prepare_module` runs on a `ModulePreparationContext` that carries no provider-interface
///       values — only style directives and the project path resolver — and retains a
///       `PreparedModule` carrying `PreparedHeaderSyntax`, the module string table and source
///       identities. `compile_module` runs on a separately constructed
///       `ModuleCompilationContext` that owns the provider interfaces, and consumes only the
///       retained payload through HIR and borrow validation. The `PreparedModule` type carries no
///       source text or tokens, so the type system prevents semantic compilation from rerunning
///       file preparation, and the boundary is where provider binding is scheduled.
#[test]
fn prepare_module_retains_header_syntax_for_semantic_compilation() {
    let temp_dir = tempfile::tempdir().expect("should create temp dir");
    let entry_file = temp_dir.path().join("@mod.moth");
    let parameter_name = format!("value_{}", "x".repeat(1_500));
    let source = format!(
        "$export\n\
        identity type T {{{parameter_name} T  -> T:\n\
            return {parameter_name}\n\
        }}\n"
    );
    fs::write(&entry_file, &source).unwrap();
    let canonical_entry = fs::canonicalize(&entry_file).unwrap();

    let mut string_table = StringTable::new();
    let mut source_files = SourceDatabase::build(
        std::iter::once(canonical_entry.as_path()),
        &canonical_entry,
        None,
        &mut string_table,
    )
    .expect("source file table should build");
    let source_id = source_files
        .get_by_canonical_path(&canonical_entry)
        .expect("test source should have a registered identity")
        .id;
    source_files
        .retain_text(source_id, source.to_owned())
        .expect("test source snapshot should be retained");

    let style_directives = StyleDirectiveRegistry::built_ins();
    // Tokenization is the source's first producer: it borrows the builder that discovery would
    // own. The builder stays live until preparation's last producer returns it into the owner.
    let mut source_span_builder = ExtendedSpanBuilder::new();
    let input_files = vec![tokenized_moth_prepared_input(
        &source_files,
        &style_directives,
        &mut string_table,
        canonical_entry.clone(),
        &source,
        &mut source_span_builder,
    )];

    // The builder owns every span the retained token stream indexes. Hand it to the exclusive
    // source owner before module preparation; preparation adopts the original builder through
    // the source owner and returns it there.
    let mut source_files = SourceDatabaseBuilder::new(source_files);
    source_files.retain_span_builder(source_id, source_span_builder);
    let (source_files_view, mut span_owners) = source_files.split();

    // Fork a local module string table sharing the fixture base so retained token StringIds
    // stay valid, mirroring the production per-module fork.
    let local_table = string_table.fork_source().fork_for_module().into_parts().0;

    let source_byte_count = source_byte_count(&input_files, source_files_view);

    let external_packages = Arc::new(ExternalPackageRegistry::new());
    let resolution_table = ExternalImportResolutionTable::default();

    // Build a real project path resolver so the semantic phase can run AST, HIR and borrow
    // validation over the retained payload, exercising the full preparation/semantic boundary.
    let project_root = canonical_entry
        .parent()
        .expect("entry file should have a parent directory")
        .to_path_buf();
    let source_file_kinds = SourceFileKindRegistry::new();
    let project_path_resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        project_root.clone(),
        PreparedSourcePackageRoots::default(),
        &source_file_kinds,
        ModuleRootTable::from_records(vec![ModuleRootRecord::new(
            project_root.clone(),
            canonical_entry.clone(),
        )]),
    );

    // Preparation is provider-independent. The preparation context carries no external
    // package registry, dependency resolution table or builder runtime packages — only style
    // directives and the project path resolver — so it can run before any provider interface
    // exists.
    let preparation_context = super::ModulePreparationContext {
        source_files: source_files_view,
        style_directives: &style_directives,
        module_error_allowance: None,
    };

    // Single-file preparation tests use the same deterministic synthetic normal-module origin
    // the single-file compilation path constructs: the configured project name, the empty logical
    // module path and `ModuleRootRole::Normal`.
    let stable_origin = StableModuleOriginIdentity::from_relative_logical_path(
        StablePackageIdentity::project_local("test-project"),
        std::path::Path::new(""),
        ModuleRootRole::Normal,
    )
    .expect("synthetic single-file module origin should construct");

    #[cfg(feature = "timers")]
    let prepared_result = preparation_context.prepare_module(
        stable_origin.clone(),
        input_files,
        &mut span_owners,
        &canonical_entry,
        &ModuleRootTable::empty(),
        local_table,
        source_files_view.fork_path_interner(),
        source_byte_count,
        None,
    );
    #[cfg(not(feature = "timers"))]
    let prepared_result = preparation_context.prepare_module(
        stable_origin.clone(),
        input_files,
        &mut span_owners,
        &canonical_entry,
        &ModuleRootTable::empty(),
        local_table,
        source_files_view.fork_path_interner(),
        source_byte_count,
    );
    let (prepared, preparation_warnings) =
        prepared_result.expect("module preparation should succeed");

    let return_name_span = prepared
        .semantic
        .prepared_header_syntax
        .headers
        .iter()
        .find_map(|header| {
            find_symbol_span(
                token_slice_for_header(&prepared.semantic.prepared_header_syntax, header),
                &prepared.semantic.string_table,
                &parameter_name,
            )
        })
        .expect("retained function body should contain its extended parameter-use span");
    assert_eq!(
        prepared
            .semantic
            .preparation_anchor_path(source_files_view)
            .expect("preparation retains the active root identity"),
        canonical_entry.as_path(),
        "the entry file is resolved through the shared source database"
    );

    // Provider binding and semantic compilation consume the retained prepared syntax.
    let source_provider_dependencies = Default::default();
    let provider_materialisations = ProviderMaterialisationRegistry::default();
    let compile_context = ModuleCompilationContext {
        source_files: source_files_view,
        options: Config::new(temp_dir.path().to_path_buf()).frontend_options(),
        project_path_resolver: Some(&project_path_resolver),
        style_directives: &style_directives,
        global_string_table: None,
        global_path_table: None,
        external_packages: Arc::clone(&external_packages),
        build_config_values: Arc::new(Default::default()),
        external_dependency_resolution_table: &resolution_table,
        external_import_source_owner: Default::default(),
        source_provider_dependencies: &source_provider_dependencies,
        provider_materialisations: &provider_materialisations,
        builder_runtime_packages: &[],
        builder_root_slots: None,
    };

    let generated_store = super::super::generated_store::BoundaryGeneratedFunctionStore::default();
    #[cfg(feature = "timers")]
    let semantic_result = compile_module(
        &compile_context,
        prepared.semantic,
        preparation_warnings,
        generated_store.known_generated(),
        None,
    );
    #[cfg(not(feature = "timers"))]
    let semantic_result = compile_module(
        &compile_context,
        prepared.semantic,
        preparation_warnings,
        generated_store.known_generated(),
    );
    let draft = semantic_result.expect("semantic compilation should succeed");
    // Semantic compilation adds no spans; install the returned preparation table before the
    // terminal owner checks its lifecycle state.
    source_files
        .finish_source(source_id)
        .expect("the module source should finalize after preparation");
    source_files
        .assemble_finalized_tables()
        .expect("the frozen module source table should assemble");
    let finalized_source_files = source_files
        .finish()
        .expect("source builder should validate after the last producer returned");
    let range = return_name_span.byte_range(&finalized_source_files);
    let snapshot = finalized_source_files
        .retained_text(source_id)
        .expect("retained source");
    assert_eq!(
        range.start() as usize,
        source
            .rfind(&parameter_name)
            .expect("return-site parameter"),
        "the retained token must resolve to the return use, not the earlier parameter declaration"
    );
    assert_eq!(
        &snapshot[range.start() as usize..range.end() as usize],
        parameter_name,
        "the original tokenizer overflow row must survive preparation and semantic compilation"
    );

    let draft = match draft {
        ModuleCompilationOutcome::Success {
            compiled: draft,
            warnings,
            sidecar_warnings,
        } => {
            assert!(warnings.is_empty());
            assert!(sidecar_warnings.is_empty());
            draft
        }
        ModuleCompilationOutcome::Diagnosed(diagnostics) => panic!(
            "a generic free-function declaration should compile, not diagnose: {diagnostics:?}"
        ),
    };

    assert_eq!(
        draft
            .normal_interface
            .as_ref()
            .expect("the compiled module publishes its normal facade")
            .module_origin,
        stable_origin,
        "the semantic draft should retain the module's stable origin"
    );
    assert!(
        draft.module.metadata.entry.is_none(),
        "an API facade root carries no entry metadata"
    );
    let materialisation_context = draft
        .module
        .metadata
        .materialisation_context
        .as_ref()
        .expect("a successful semantic module retains its materialisation context");
    let identity = GeneratedDeclarationIdentity::Public(OriginFunctionId::new_free(
        stable_origin,
        "identity".to_owned(),
    ));
    assert!(
        materialisation_context.contains_template(&identity),
        "the production semantic path should retain the declared generic free-function template"
    );
}

#[test]
fn support_api_only_root_compiles_public_interface_without_hir_start() {
    // A synthetic project-context root owns no export surface under the fixed root roles, so
    // only the support facade compiles a public interface through this path.
    compile_api_only_root_and_assert_boundary();
}

fn compile_api_only_root_and_assert_boundary() {
    let temp_dir = tempfile::tempdir().expect("should create temp dir");
    let entry_file = temp_dir.path().join("@package.moth");
    let source = "$export\nanswer #= 42\n";
    fs::write(&entry_file, source).expect("test source should be written");
    let canonical_entry = fs::canonicalize(&entry_file).expect("test source should canonicalize");

    let mut string_table = StringTable::new();
    let mut source_files = SourceDatabase::build(
        std::iter::once(canonical_entry.as_path()),
        &canonical_entry,
        None,
        &mut string_table,
    )
    .expect("source file table should build");
    let source_id = source_files
        .get_by_canonical_path(&canonical_entry)
        .expect("test source should have a registered identity")
        .id;
    source_files
        .retain_text(source_id, source.to_owned())
        .expect("test source snapshot should be retained");
    // Tokenization is the source's first producer and borrows the builder the owner adopts.
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut source_span_builder = ExtendedSpanBuilder::new();
    let input_files = vec![tokenized_moth_prepared_input(
        &source_files,
        &style_directives,
        &mut string_table,
        canonical_entry.clone(),
        source,
        &mut source_span_builder,
    )];

    // Hand the original builder to the exclusive source owner; module preparation then runs
    // against the owner's split view and returns the builder into it.
    let mut source_files = SourceDatabaseBuilder::new(source_files);
    source_files.retain_span_builder(source_id, source_span_builder);
    let (source_files_view, mut span_owners) = source_files.split();
    let local_table = string_table.fork_source().fork_for_module().into_parts().0;

    let project_root = canonical_entry
        .parent()
        .expect("entry file should have a parent")
        .to_path_buf();
    let project_path_resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        project_root.clone(),
        PreparedSourcePackageRoots::default(),
        &SourceFileKindRegistry::new(),
        ModuleRootTable::from_records(vec![ModuleRootRecord::new(
            project_root,
            canonical_entry.clone(),
        )]),
    );
    let stable_origin = StableModuleOriginIdentity::from_relative_logical_path(
        StablePackageIdentity::project_local("test-project"),
        std::path::Path::new("api"),
        ModuleRootRole::Support,
    )
    .expect("API-only stable origin should construct");
    let source_byte_count = source_byte_count(&input_files, source_files_view);
    let preparation_context = super::ModulePreparationContext {
        source_files: source_files_view,
        style_directives: &style_directives,
        module_error_allowance: None,
    };
    #[cfg(feature = "timers")]
    let prepared_result = preparation_context.prepare_module(
        stable_origin.clone(),
        input_files,
        &mut span_owners,
        &canonical_entry,
        &ModuleRootTable::empty(),
        local_table,
        source_files_view.fork_path_interner(),
        source_byte_count,
        None,
    );
    #[cfg(not(feature = "timers"))]
    let prepared_result = preparation_context.prepare_module(
        stable_origin.clone(),
        input_files,
        &mut span_owners,
        &canonical_entry,
        &ModuleRootTable::empty(),
        local_table,
        source_files_view.fork_path_interner(),
        source_byte_count,
    );
    let (prepared, preparation_warnings) =
        prepared_result.expect("API-only module preparation should succeed");

    let external_packages = Arc::new(ExternalPackageRegistry::new());
    let resolution_table = ExternalImportResolutionTable::default();
    let source_provider_dependencies = Default::default();
    let provider_materialisations = ProviderMaterialisationRegistry::default();
    let compile_context = ModuleCompilationContext {
        source_files: source_files_view,
        options: Config::new(temp_dir.path().to_path_buf()).frontend_options(),
        project_path_resolver: Some(&project_path_resolver),
        global_string_table: None,
        global_path_table: None,
        style_directives: &style_directives,
        external_packages,
        build_config_values: Arc::new(Default::default()),
        external_dependency_resolution_table: &resolution_table,
        external_import_source_owner: Default::default(),
        source_provider_dependencies: &source_provider_dependencies,
        provider_materialisations: &provider_materialisations,
        builder_runtime_packages: &[],
        builder_root_slots: None,
    };
    let generated_store = super::super::generated_store::BoundaryGeneratedFunctionStore::default();
    #[cfg(feature = "timers")]
    let semantic_result = compile_module(
        &compile_context,
        prepared.semantic,
        preparation_warnings,
        generated_store.known_generated(),
        None,
    );
    #[cfg(not(feature = "timers"))]
    let semantic_result = compile_module(
        &compile_context,
        prepared.semantic,
        preparation_warnings,
        generated_store.known_generated(),
    );
    let outcome =
        semantic_result.expect("API-only semantic compilation should not fail internally");
    // Semantic compilation adds no spans; finalize the retained preparation builder before the
    // terminal owner validation.
    source_files
        .finish_source(source_id)
        .expect("the API-only module source should finalize after preparation");
    source_files
        .assemble_finalized_tables()
        .expect("the frozen API-only table should assemble");
    let _source_files = source_files
        .finish()
        .expect("API-only fixture should validate after its last producer returned");
    let draft = match outcome {
        ModuleCompilationOutcome::Success {
            compiled: draft,
            warnings,
            sidecar_warnings,
        } => {
            assert!(warnings.is_empty());
            assert!(sidecar_warnings.is_empty());
            draft
        }
        ModuleCompilationOutcome::Diagnosed(diagnostics) => {
            panic!("API-only declarations should compile without diagnostics: {diagnostics:?}")
        }
    };

    let published = draft
        .support_interface
        .as_ref()
        .expect("the compiled module publishes its support facade");
    assert_eq!(published.module_origin, stable_origin);
    assert_eq!(published.export_bindings.len(), 1);
    assert_eq!(draft.module.executable.hir.start_function, None);
    assert!(draft.module.executable.hir.functions.is_empty());
    assert!(
        draft
            .module
            .executable
            .hir
            .function_origins
            .values()
            .all(|origin| !matches!(
                origin,
                crate::compiler_frontend::hir::functions::HirFunctionOrigin::EntryStart
            ))
    );
}

/// A diagnosed module stops before every later semantic stage.
///
/// WHAT: two independent body diagnostics are retained, the module allowance stop rides on the
///       diagnosed batch, and the known-generated store gains no records.
/// WHY: recovery must not publish a semantic result, HIR, borrow facts or generated sidecars
///      after an ordinary-body failure.
#[test]
fn diagnostic_recovery_skips_later_stages() {
    let temp_dir = tempfile::tempdir().expect("should create temp dir");
    let entry_file = temp_dir.path().join("@mod.moth");
    let source = "\
first {  -> I32:
    return missing
}
second {  -> I32:
    return also_missing
}
third {  -> I32:
    return third_missing
}
";
    fs::write(&entry_file, source).expect("test source should be written");
    let canonical_entry = fs::canonicalize(&entry_file).expect("test source should canonicalize");

    let mut string_table = StringTable::new();
    let mut source_files = SourceDatabase::build(
        std::iter::once(canonical_entry.as_path()),
        &canonical_entry,
        None,
        &mut string_table,
    )
    .expect("source file table should build");
    let source_id = source_files
        .get_by_canonical_path(&canonical_entry)
        .expect("test source should have a registered identity")
        .id;
    source_files
        .retain_text(source_id, source.to_owned())
        .expect("test source snapshot should be retained");

    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut source_span_builder = ExtendedSpanBuilder::new();
    let input_files = vec![tokenized_moth_prepared_input(
        &source_files,
        &style_directives,
        &mut string_table,
        canonical_entry.clone(),
        source,
        &mut source_span_builder,
    )];

    let mut source_files = SourceDatabaseBuilder::new(source_files);
    source_files.retain_span_builder(source_id, source_span_builder);
    let (source_files_view, mut span_owners) = source_files.split();
    let local_table = string_table.fork_source().fork_for_module().into_parts().0;
    let source_byte_count = source_byte_count(&input_files, source_files_view);

    let project_root = canonical_entry
        .parent()
        .expect("entry file should have a parent")
        .to_path_buf();
    let project_path_resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        project_root.clone(),
        PreparedSourcePackageRoots::default(),
        &SourceFileKindRegistry::new(),
        ModuleRootTable::from_records(vec![ModuleRootRecord::new(
            project_root,
            canonical_entry.clone(),
        )]),
    );
    let stable_origin = StableModuleOriginIdentity::from_relative_logical_path(
        StablePackageIdentity::project_local("test-project"),
        std::path::Path::new(""),
        ModuleRootRole::Normal,
    )
    .expect("single-file module origin should construct");
    let preparation_context = super::ModulePreparationContext {
        source_files: source_files_view,
        style_directives: &style_directives,
        module_error_allowance: None,
    };
    #[cfg(feature = "timers")]
    let prepared_result = preparation_context.prepare_module(
        stable_origin.clone(),
        input_files,
        &mut span_owners,
        &canonical_entry,
        &ModuleRootTable::empty(),
        local_table,
        source_files_view.fork_path_interner(),
        source_byte_count,
        None,
    );
    #[cfg(not(feature = "timers"))]
    let prepared_result = preparation_context.prepare_module(
        stable_origin,
        input_files,
        &mut span_owners,
        &canonical_entry,
        &ModuleRootTable::empty(),
        local_table,
        source_files_view.fork_path_interner(),
        source_byte_count,
    );
    let (prepared, preparation_warnings) =
        prepared_result.expect("module preparation should succeed");

    let mut config = Config::new(temp_dir.path().to_path_buf());
    config.max_errors_per_module = NonZeroU32::new(2);
    let external_packages = Arc::new(ExternalPackageRegistry::new());
    let resolution_table = ExternalImportResolutionTable::default();
    let source_provider_dependencies = Default::default();
    let provider_materialisations = ProviderMaterialisationRegistry::default();
    let compile_context = ModuleCompilationContext {
        source_files: source_files_view,
        options: config.frontend_options(),
        project_path_resolver: Some(&project_path_resolver),
        global_string_table: None,
        global_path_table: None,
        style_directives: &style_directives,
        external_packages,
        build_config_values: Arc::new(Default::default()),
        external_dependency_resolution_table: &resolution_table,
        external_import_source_owner: Default::default(),
        source_provider_dependencies: &source_provider_dependencies,
        provider_materialisations: &provider_materialisations,
        builder_runtime_packages: &[],
        builder_root_slots: None,
    };
    let generated_store = super::super::generated_store::BoundaryGeneratedFunctionStore::default();
    #[cfg(feature = "timers")]
    let semantic_result = compile_module(
        &compile_context,
        prepared.semantic,
        preparation_warnings,
        generated_store.known_generated(),
        None,
    );
    #[cfg(not(feature = "timers"))]
    let semantic_result = compile_module(
        &compile_context,
        prepared.semantic,
        preparation_warnings,
        generated_store.known_generated(),
    );
    let outcome = semantic_result.expect("a diagnosed module must not fail internally");
    source_files
        .finish_source(source_id)
        .expect("the module source should finalize after preparation");
    source_files
        .assemble_finalized_tables()
        .expect("the frozen module source table should assemble");
    let _source_files = source_files
        .finish()
        .expect("source builder should validate after the last producer returned");

    let batch = match outcome {
        ModuleCompilationOutcome::Success { .. } => {
            panic!("two failing ordinary bodies must not publish a semantic result")
        }
        ModuleCompilationOutcome::Diagnosed(batch) => batch,
    };
    assert!(batch.has_errors());
    assert_eq!(
        batch.diagnostic_count(),
        2,
        "the module allowance retains two independent body errors"
    );
    assert!(
        batch
            .discovery_stops()
            .contains(crate::compiler_frontend::compiler_messages::DiagnosticDiscoveryStops::MODULE_ERROR_ALLOWANCE),
        "the diagnosed batch carries the allowance stop"
    );
    assert_eq!(
        generated_store.published_record_count(),
        0,
        "a diagnosed module publishes no generated sidecars"
    );
}

#[test]
fn file_preparation_strategy_uses_serial_for_tiny_modules() {
    assert_eq!(
        super::FilePreparationStrategy::for_module(
            super::FILE_PREPARATION_ALWAYS_SERIAL_FILE_COUNT,
            super::FILE_PREPARATION_MEDIUM_PARALLEL_MIN_BYTES * 2
        ),
        super::FilePreparationStrategy::Serial
    );
}

#[test]
fn file_preparation_strategy_uses_serial_for_medium_modules_below_byte_threshold() {
    assert_eq!(
        super::FilePreparationStrategy::for_module(
            5,
            super::FILE_PREPARATION_MEDIUM_PARALLEL_MIN_BYTES - 1
        ),
        super::FilePreparationStrategy::Serial
    );
}

#[test]
fn file_preparation_strategy_uses_chunked_parallel_for_large_modules() {
    assert_eq!(
        super::FilePreparationStrategy::for_module(
            super::FILE_PREPARATION_ALWAYS_PARALLEL_FILE_COUNT,
            1
        ),
        super::FilePreparationStrategy::ParallelChunked
    );
}

#[test]
fn file_preparation_strategy_uses_per_file_parallel_for_large_byte_medium_modules() {
    assert_eq!(
        super::FilePreparationStrategy::for_module(
            5,
            super::FILE_PREPARATION_MEDIUM_PARALLEL_MIN_BYTES
        ),
        super::FilePreparationStrategy::ParallelPerFile
    );
}

#[test]
fn chunk_planning_splits_eight_files_into_stable_source_order_chunks() {
    let plans =
        super::plan_file_preparation_chunks(super::FILE_PREPARATION_ALWAYS_PARALLEL_FILE_COUNT, 4);

    assert_eq!(
        plans,
        vec![
            super::FilePreparationChunkPlan {
                chunk_index: 0,
                file_range: 0..4,
            },
            super::FilePreparationChunkPlan {
                chunk_index: 1,
                file_range: 4..8,
            },
        ]
    );
}

#[test]
fn chunk_planning_is_bounded_by_thread_policy_and_minimum_chunk_size() {
    let single_thread_plans = super::plan_file_preparation_chunks(40, 1);
    let four_thread_plans = super::plan_file_preparation_chunks(40, 4);
    let uneven_plans = super::plan_file_preparation_chunks(9, 4);

    assert_eq!(single_thread_plans.len(), 2);
    assert_eq!(single_thread_plans[0].file_range, 0..20);
    assert_eq!(single_thread_plans[1].file_range, 20..40);

    assert_eq!(four_thread_plans.len(), 8);
    assert_eq!(four_thread_plans.first().unwrap().file_range, 0..5);
    assert_eq!(four_thread_plans.last().unwrap().file_range, 35..40);

    assert_eq!(uneven_plans.len(), 2);
    assert!(
        uneven_plans
            .iter()
            .all(|plan| plan.file_range.len() >= super::FILE_PREPARATION_MIN_CHUNK_SIZE)
    );
}

#[test]
fn serial_file_preparation_produces_deterministic_ordered_output() {
    let temp_dir = tempfile::tempdir().expect("should create temp dir");
    let file_a = temp_dir.path().join("a.moth");
    let file_b = temp_dir.path().join("b.moth");
    let file_c = temp_dir.path().join("c.moth");

    // File A is the entry file with a runtime template, a const template, and a declaration.
    fs::write(&file_a, "alpha = 1\n[:[hello]]\n$runtime\n[runtime]\n").unwrap();
    // Files B and C contribute independently ordered value declarations.
    fs::write(&file_b, "beta #= 2\n").unwrap();
    fs::write(&file_c, "gamma #= 3\n").unwrap();

    let canonical_a = fs::canonicalize(&file_a).unwrap();
    let canonical_b = fs::canonicalize(&file_b).unwrap();
    let canonical_c = fs::canonicalize(&file_c).unwrap();

    let mut string_table = StringTable::new();
    let mut source_files = SourceDatabase::build(
        &[&canonical_a, &canonical_b, &canonical_c],
        &canonical_a,
        None,
        &mut string_table,
    )
    .expect("source file table should build");
    for (path, source) in [
        (&canonical_a, "alpha = 1\n[:[hello]]\n$runtime\n[runtime]\n"),
        (&canonical_b, "beta #= 2\n"),
        (&canonical_c, "gamma #= 3\n"),
    ] {
        let source_id = source_files
            .get_by_canonical_path(path)
            .expect("test source should have a registered identity")
            .id;
        source_files
            .retain_text(source_id, source.to_owned())
            .expect("test source snapshot should be retained");
    }
    // Each builder owns an exclusive database: rebuild the same deterministic registration for
    // the span owner below instead of sharing the frontend handle. Identical inputs keep source
    // identities aligned across both tables.
    let mut span_owner_sources = SourceDatabase::build(
        &[&canonical_a, &canonical_b, &canonical_c],
        &canonical_a,
        None,
        &mut string_table,
    )
    .expect("span owner source table should build");
    for (path, source) in [
        (&canonical_a, "alpha = 1\n[:[hello]]\n$runtime\n[runtime]\n"),
        (&canonical_b, "beta #= 2\n"),
        (&canonical_c, "gamma #= 3\n"),
    ] {
        let source_id = span_owner_sources
            .get_by_canonical_path(path)
            .expect("span owner source should have a registered identity")
            .id;
        span_owner_sources
            .retain_text(source_id, source.to_owned())
            .expect("span owner source snapshot should be retained");
    }
    let source_files = Arc::new(source_files);

    let module_table_size_before = string_table.len();

    let style_directives = StyleDirectiveRegistry::built_ins();
    let external_package_registry = Arc::new(ExternalPackageRegistry::new());
    let mut frontend = CompilerFrontend::new(
        Config::new(temp_dir.path().to_path_buf()).frontend_options(),
        string_table,
        source_files.fork_path_interner(),
        &style_directives,
        &external_package_registry,
        None,
        &source_files,
    );

    // Each tokenization borrows the source's original builder; the owner retains all three and
    // lends them back to preparation, which returns every builder before merging.
    let mut span_builder_a = ExtendedSpanBuilder::new();
    let mut span_builder_b = ExtendedSpanBuilder::new();
    let mut span_builder_c = ExtendedSpanBuilder::new();
    let input_files = vec![
        tokenized_moth_prepared_input(
            frontend.source_files,
            frontend.style_directives,
            &mut frontend.string_table,
            canonical_a.clone(),
            "alpha = 1\n[:[hello]]\n$runtime\n[runtime]\n",
            &mut span_builder_a,
        ),
        tokenized_moth_prepared_input(
            frontend.source_files,
            frontend.style_directives,
            &mut frontend.string_table,
            canonical_b.clone(),
            "beta #= 2\n",
            &mut span_builder_b,
        ),
        tokenized_moth_prepared_input(
            frontend.source_files,
            frontend.style_directives,
            &mut frontend.string_table,
            canonical_c.clone(),
            "gamma #= 3\n",
            &mut span_builder_c,
        ),
    ];
    let mut span_owners = SourceDatabaseBuilder::new(span_owner_sources);
    span_owners.retain_span_builder(
        frontend
            .source_files
            .get_by_canonical_path(&canonical_a)
            .unwrap()
            .id,
        span_builder_a,
    );
    span_owners.retain_span_builder(
        frontend
            .source_files
            .get_by_canonical_path(&canonical_b)
            .unwrap()
            .id,
        span_builder_b,
    );
    span_owners.retain_span_builder(
        frontend
            .source_files
            .get_by_canonical_path(&canonical_c)
            .unwrap()
            .id,
        span_builder_c,
    );
    let source_byte_count = source_byte_count(&input_files, &source_files);
    assert_eq!(
        super::FilePreparationStrategy::for_module(input_files.len(), source_byte_count),
        super::FilePreparationStrategy::Serial
    );

    let preparation_context = super::ModulePreparationContext {
        source_files: frontend.source_files,
        style_directives: frontend.style_directives,
        module_error_allowance: None,
    };
    let mut preparation_path_fork = source_files.fork_path_interner();
    let (headers, warnings) = preparation_context
        .prepare_module_files(
            &mut frontend.string_table,
            &mut preparation_path_fork,
            input_files,
            &mut span_owners.split().1,
            &Default::default(),
            Some((canonical_a.as_path(), FileRole::ActiveEntryRoot)),
            &[],
            source_byte_count,
        )
        .expect("serial preparation should succeed");

    // The module table should have grown with strings from all three files plus
    // header-generated strings.
    assert!(
        frontend.string_table.len() > module_table_size_before + 4,
        "module table should contain source strings from all files plus header-generated strings"
    );

    // Verify deterministic header ordering: input order is preserved before aggregation.
    let header_source_names =
        header_source_file_names(&headers, &frontend.string_table, &preparation_path_fork);
    let last_a = header_source_names
        .iter()
        .rposition(|name| name == "a.moth")
        .expect("file A headers should be present");
    let first_b = header_source_names
        .iter()
        .position(|name| name == "b.moth")
        .expect("file B headers should be present");
    let first_c = header_source_names
        .iter()
        .position(|name| name == "c.moth")
        .expect("file C headers should be present");
    assert!(
        last_a < first_b && first_b < first_c,
        "prepared headers should preserve input file order, got: {header_source_names:?}"
    );

    // Verify headers from all files exist and strings resolve.
    let beta_header = headers.headers.iter().find(|h| {
        preparation_path_fork
            .component(h.declaration_path)
            .map(|id| frontend.string_table.resolve(id))
            == Some("beta")
    });
    assert!(beta_header.is_some(), "Beta header should exist");

    let gamma_header = headers.headers.iter().find(|h| {
        preparation_path_fork
            .component(h.declaration_path)
            .map(|id| frontend.string_table.resolve(id))
            == Some("gamma")
    });
    assert!(gamma_header.is_some(), "Gamma header should exist");

    let const_template_header = headers
        .headers
        .iter()
        .find(|h| matches!(h.kind, HeaderKind::ConstTemplate { .. }));
    assert!(
        const_template_header.is_some(),
        "const template header should exist"
    );
    let const_template_path = const_template_header.unwrap().declaration_path;
    let const_template_name = preparation_path_fork
        .component(const_template_path)
        .map(|id| frontend.string_table.resolve(id))
        .expect("const template should have a name");
    assert_eq!(
        const_template_name, "#const_template0",
        "generated const template name should resolve through module table"
    );

    // Verify token symbols inside the const template resolve.
    let hello_token = find_symbol_id(
        token_slice_for_header(&headers, const_template_header.unwrap()),
        &frontend.string_table,
        "hello",
    );
    assert!(
        hello_token.is_some(),
        "hello symbol inside const template should resolve through module table"
    );

    // Verify runtime fragment count from entry file.
    assert_eq!(
        headers.entry_runtime_fragment_count, 1,
        "entry file should contribute exactly one runtime fragment"
    );

    // Verify const fragment from entry file.
    assert_eq!(
        headers.top_level_const_fragments.len(),
        1,
        "entry file should contribute exactly one const fragment"
    );

    assert!(
        warnings.is_empty(),
        "valid declarations should not produce warnings"
    );

    // Verify non-identity remapping: Beta and the const template should have different
    // global IDs, proving at least one file's local suffix was remapped.
    let beta_id = preparation_path_fork
        .component(beta_header.unwrap().declaration_path)
        .expect("Beta should have a name ID");
    let const_template_id = preparation_path_fork
        .component(const_template_header.unwrap().declaration_path)
        .expect("const template should have a name ID");
    assert_ne!(
        beta_id, const_template_id,
        "Beta and #const_template0 should have different global IDs after non-identity remapping"
    );
}

#[test]
fn parallel_file_preparation_produces_deterministic_ordered_output() {
    let temp_dir = tempfile::tempdir().expect("should create temp dir");

    let mut canonical_paths = Vec::new();
    let mut sources = Vec::new();
    for index in 0..super::FILE_PREPARATION_ALWAYS_PARALLEL_FILE_COUNT {
        let path = temp_dir.path().join(format!("{index}.moth"));
        let source = format!("value_{index} #= {index}\n");
        fs::write(&path, &source).unwrap();
        let canonical = fs::canonicalize(&path).unwrap();
        sources.push(source);
        canonical_paths.push(canonical);
    }

    let entry_file_path = canonical_paths
        .first()
        .expect("test should create an entry file")
        .clone();
    let mut string_table = StringTable::new();
    let mut source_files = SourceDatabase::build(
        canonical_paths.iter().map(PathBuf::as_path),
        &entry_file_path,
        None,
        &mut string_table,
    )
    .expect("source file table should build");
    for (canonical, source) in canonical_paths.iter().zip(&sources) {
        let source_id = source_files
            .get_by_canonical_path(canonical)
            .expect("test source should have a registered identity")
            .id;
        source_files
            .retain_text(source_id, source.clone())
            .expect("test source snapshot should be retained");
    }
    // Each builder owns an exclusive database: rebuild the same deterministic registration for
    // the span owner below instead of sharing the frontend handle. Identical inputs keep source
    // identities aligned across both tables.
    let mut span_owner_sources = SourceDatabase::build(
        canonical_paths.iter().map(PathBuf::as_path),
        &entry_file_path,
        None,
        &mut string_table,
    )
    .expect("span owner source table should build");
    for (canonical, source) in canonical_paths.iter().zip(&sources) {
        let source_id = span_owner_sources
            .get_by_canonical_path(canonical)
            .expect("span owner source should have a registered identity")
            .id;
        span_owner_sources
            .retain_text(source_id, source.clone())
            .expect("span owner source snapshot should be retained");
    }
    let source_files = Arc::new(source_files);

    let style_directives = StyleDirectiveRegistry::built_ins();
    // Each tokenization borrows its source's original builder; the owner retains all of them
    // and lends the split view to preparation, which returns every builder before merging.
    let mut builders = Vec::new();
    let input_files = canonical_paths
        .iter()
        .zip(&sources)
        .map(|(canonical, source)| {
            let mut span_builder = ExtendedSpanBuilder::new();
            let input = tokenized_moth_prepared_input(
                &source_files,
                &style_directives,
                &mut string_table,
                canonical.clone(),
                source,
                &mut span_builder,
            );
            builders.push((
                source_files.get_by_canonical_path(canonical).unwrap().id,
                span_builder,
            ));
            input
        })
        .collect::<Vec<PreparedSourceInput>>();
    let mut span_owners = SourceDatabaseBuilder::new(span_owner_sources);
    for (source_id, builder) in builders {
        span_owners.retain_span_builder(source_id, builder);
    }

    let external_package_registry = Arc::new(ExternalPackageRegistry::new());
    let mut frontend = CompilerFrontend::new(
        Config::new(temp_dir.path().to_path_buf()).frontend_options(),
        string_table,
        source_files.fork_path_interner(),
        &style_directives,
        &external_package_registry,
        None,
        &source_files,
    );

    let source_byte_count = source_byte_count(&input_files, &source_files);
    assert_eq!(
        super::FilePreparationStrategy::for_module(input_files.len(), source_byte_count),
        super::FilePreparationStrategy::ParallelChunked
    );

    let preparation_context = super::ModulePreparationContext {
        source_files: frontend.source_files,
        style_directives: frontend.style_directives,
        module_error_allowance: None,
    };
    let mut preparation_path_fork = source_files.fork_path_interner();
    let (headers, warnings) = preparation_context
        .prepare_module_files(
            &mut frontend.string_table,
            &mut preparation_path_fork,
            input_files,
            &mut span_owners.split().1,
            &Default::default(),
            Some((entry_file_path.as_path(), FileRole::ActiveEntryRoot)),
            &[],
            source_byte_count,
        )
        .expect("parallel preparation should succeed");

    assert!(warnings.is_empty(), "test declarations should not warn");

    let header_source_names =
        header_source_file_names(&headers, &frontend.string_table, &preparation_path_fork);
    let mut previous_file_last_header = None;
    for index in 0..super::FILE_PREPARATION_ALWAYS_PARALLEL_FILE_COUNT {
        let expected_name = format!("{index}.moth");
        let first_position = header_source_names
            .iter()
            .position(|name| name == &expected_name)
            .unwrap_or_else(|| panic!("{expected_name} headers should be present"));
        let last_position = header_source_names
            .iter()
            .rposition(|name| name == &expected_name)
            .expect("first position proves this file exists");

        if let Some(previous_file_last_header) = previous_file_last_header {
            assert!(
                previous_file_last_header < first_position,
                "parallel preparation should preserve file order, got: {header_source_names:?}"
            );
        }
        previous_file_last_header = Some(last_position);
    }
    assert_eq!(
        previous_file_last_header,
        Some(header_source_names.len() - 1),
        "all headers should belong to ordered file groups"
    );
}

#[test]
fn chunked_file_preparation_merges_in_source_order_after_out_of_order_completion() {
    let file_sources = chunked_fixture_sources();
    let file_source_refs = fixture_source_refs(&file_sources);
    let mut fixture = frontend_preparation_fixture(&file_source_refs);

    let options = HeaderParseOptions {
        root_file_ids: Default::default(),
        selected_file: fixture
            .frontend
            .source_files
            .get_by_canonical_path(&fixture.entry_file_path)
            .map(|identity| (identity.id, FileRole::ActiveEntryRoot)),
        reached_root_roles: &[],
    };
    let fork_source = fixture.frontend.string_table.fork_source();
    let base_len = fork_source.base_len();
    let input_file_count = fixture.input_files.len();

    let mut chunks = {
        let (source_files_view, mut span_owners) = fixture.span_builders.split();
        let prepare_context = FrontendFilePrepareContext {
            source_files: source_files_view,
            style_directives: &fixture.frontend.style_directives,
            options: &options,
        };

        super::ModulePreparationContext::prepare_module_file_chunks(
            std::mem::take(&mut fixture.input_files),
            &fork_source,
            &fixture.frontend.path_fork.fork_source(),
            &prepare_context,
            0,
            0,
            super::FilePreparationStrategy::ParallelChunked,
            &mut span_owners,
        )
        .expect("fixture chunks should prepare against the fixture path fork")
    };
    for chunk in &mut chunks {
        for (source, builder) in chunk.span_builders.drain(..) {
            fixture.span_builders.retain_span_builder(source, builder);
        }
    }
    chunks.reverse();

    let mut chunk_path_fork = fixture.frontend.path_fork.fork_source().fork_for_module();
    let (headers, warnings) = super::ModulePreparationContext::merge_file_preparation_chunks(
        &mut fixture.frontend.string_table,
        &mut chunk_path_fork,
        chunks,
        input_file_count,
        base_len,
        None,
    )
    .expect("chunk merge should succeed");

    assert!(warnings.is_empty(), "test declarations should not warn");

    let header_source_names =
        header_source_file_names(&headers, &fixture.frontend.string_table, &chunk_path_fork);
    let mut previous_file_last_header = None;
    for index in 0..super::FILE_PREPARATION_ALWAYS_PARALLEL_FILE_COUNT {
        let expected_name = format!("{index}.moth");
        let first_position = header_source_names
            .iter()
            .position(|name| name == &expected_name)
            .unwrap_or_else(|| panic!("{expected_name} headers should be present"));
        let last_position = header_source_names
            .iter()
            .rposition(|name| name == &expected_name)
            .expect("first position proves this file exists");

        if let Some(previous_file_last_header) = previous_file_last_header {
            assert!(
                previous_file_last_header < first_position,
                "chunked preparation should preserve file order, got: {header_source_names:?}"
            );
        }
        previous_file_last_header = Some(last_position);
    }
}

/// A module whose entry file is valid and whose numbered non-entry files each run a top-level
/// runtime statement, which per-file preparation diagnoses independently.
fn malformed_independent_file_sources(malformed_count: usize) -> Vec<(String, String)> {
    let mut file_sources = vec![(String::from("00.moth"), String::from("entry #= 0\n"))];
    file_sources.extend((1..=malformed_count).map(|index| {
        (
            format!("{index:02}.moth"),
            format!("runtime_{index} = {index}\n"),
        )
    }));
    file_sources
}

/// A module whose entry file is valid and whose numbered non-entry files each declare a reserved
/// builtin name. Per-file preparation succeeds; module symbol aggregation diagnoses every file.
fn reserved_name_file_sources(file_count: usize) -> Vec<(String, String)> {
    let mut file_sources = vec![(String::from("00.moth"), String::from("entry #= 0\n"))];
    file_sources.extend(
        (1..=file_count).map(|index| (format!("{index:02}.moth"), format!("Error #= {index}\n"))),
    );
    file_sources
}

/// A module whose numbered non-entry files each author an invalid qualified-reference path.
///
/// WHAT: every file writes one constant initializer selecting a symbol through `@../hop`, which
///       dependency-path validation rejects with the parent-directory-segment diagnostic.
/// WHY: qualified-reference recognition runs during file preparation, so these fixtures reach the
///      same per-file diagnostic allowance and chunk-merge boundary as ordinary header errors.
fn malformed_qualified_file_sources(malformed_count: usize) -> Vec<(String, String)> {
    let mut file_sources = vec![(String::from("00.moth"), String::from("entry #= 0\n"))];
    file_sources.extend((1..=malformed_count).map(|index| {
        (
            format!("{index:02}.moth"),
            format!("value_{index} #= @../hop selected_{index}\n"),
        )
    }));
    file_sources
}

struct PreparationAllowanceOutcome {
    all_source_ids: Vec<SourceId>,
    retained_source_ids: Vec<SourceId>,
    stops: DiagnosticDiscoveryStops,
    diagnostic_count: usize,
}

/// Freeze one diagnosed preparation batch and read back the source identity of each retained
/// primary error in canonical report order.
fn inspect_diagnosed_preparation(
    batch: PreparedDiagnosticBatch,
) -> (Vec<SourceId>, DiagnosticDiscoveryStops, usize) {
    let stops = batch.discovery_stops();
    let diagnostic_count = batch.diagnostic_count();
    let mut accumulator = BoundaryAccumulator::new();
    accumulator.append_prepared(batch, None);
    let reports = accumulator
        .finish(InstallMode::Unfrozen)
        .expect("preparation diagnostics should freeze");
    let retained_source_ids = reports
        .iter_severity(DiagnosticSeverity::Error)
        .map(|(_, view)| match view.primary_site() {
            SiteRef::Local(span) => span.source(),
            other => {
                panic!("a preparation diagnostic should have a local primary span, got {other:?}")
            }
        })
        .collect();
    (retained_source_ids, stops, diagnostic_count)
}

/// Prepare one malformed multi-file module from `file_sources` under `strategy` and merge it with
/// `allowance`.
///
/// Per-file body diagnostics and header-aggregation diagnostics both reach the same truncating
/// merge boundary, so the same harness covers either fixture shape. Completion order is
/// deliberately reversed for the reordered arm, the merged path delta is checked against every
/// chunk, and every source's span builder is finalized after the truncating merge returns.
fn prepared_file_error_allowance(
    file_sources: &[(String, String)],
    strategy: super::FilePreparationStrategy,
    reverse_chunks: bool,
    allowance: Option<NonZeroU32>,
) -> PreparationAllowanceOutcome {
    let file_source_refs = fixture_source_refs(file_sources);
    let mut fixture = frontend_preparation_fixture(&file_source_refs);
    let options = HeaderParseOptions {
        root_file_ids: Default::default(),
        selected_file: fixture
            .frontend
            .source_files
            .get_by_canonical_path(&fixture.entry_file_path)
            .map(|identity| (identity.id, FileRole::ActiveEntryRoot)),
        reached_root_roles: &[],
    };
    let fork_source = fixture.frontend.string_table.fork_source();
    let base_len = fork_source.base_len();
    let input_file_count = fixture.input_files.len();
    let all_source_ids: Vec<SourceId> = fixture
        .input_files
        .iter()
        .map(PreparedSourceInput::source_id)
        .collect();

    let mut chunks = {
        let (source_files_view, mut span_owners) = fixture.span_builders.split();
        let prepare_context = FrontendFilePrepareContext {
            source_files: source_files_view,
            style_directives: &fixture.frontend.style_directives,
            options: &options,
        };
        super::ModulePreparationContext::prepare_module_file_chunks(
            std::mem::take(&mut fixture.input_files),
            &fork_source,
            &fixture.frontend.path_fork.fork_source(),
            &prepare_context,
            0,
            0,
            strategy,
            &mut span_owners,
        )
        .expect("fixture chunks should prepare against the fixture path fork")
    };
    let mut restored_span_owner_count = 0usize;
    for chunk in &mut chunks {
        for (source, builder) in chunk.span_builders.drain(..) {
            fixture.span_builders.retain_span_builder(source, builder);
            restored_span_owner_count += 1;
        }
    }
    assert_eq!(
        restored_span_owner_count,
        all_source_ids.len(),
        "every chunk must return its span builder before the merge can diagnose"
    );
    let chunk_path_delta: usize = chunks
        .iter()
        .map(|chunk| chunk.local_path_fork.len() - chunk.local_path_fork.base_len())
        .sum();
    if reverse_chunks {
        chunks.reverse();
    }

    let mut chunk_path_fork = fixture.frontend.path_fork.fork_source().fork_for_module();
    let batch = match super::ModulePreparationContext::merge_file_preparation_chunks(
        &mut fixture.frontend.string_table,
        &mut chunk_path_fork,
        chunks,
        input_file_count,
        base_len,
        allowance,
    ) {
        Err(PreparedFailure::Diagnosed(batch)) => batch,
        Err(PreparedFailure::Infrastructure(error)) => panic!(
            "the fixture must produce preparation diagnostics, got infrastructure: {error:?}"
        ),
        Ok(_) => panic!("the fixture must not prepare successfully"),
    };
    assert_eq!(
        chunk_path_fork.len() - chunk_path_fork.base_len(),
        chunk_path_delta,
        "every chunk path delta must merge even when its diagnostics are dropped"
    );

    for source_id in &all_source_ids {
        assert!(
            !fixture
                .span_builders
                .is_source_finalized(*source_id)
                .expect("fixture source should be registered"),
            "a preparation span builder must still be live before its final producer returns"
        );
        fixture
            .span_builders
            .finish_source(*source_id)
            .expect("every source span builder should finalize after preparation");
        assert!(
            fixture
                .span_builders
                .is_source_finalized(*source_id)
                .expect("fixture source should be registered"),
            "every source span builder should be finalized, including discarded diagnostics"
        );
    }

    let (retained_source_ids, stops, diagnostic_count) = inspect_diagnosed_preparation(batch);
    PreparationAllowanceOutcome {
        all_source_ids,
        retained_source_ids,
        stops,
        diagnostic_count,
    }
}

/// Parallel preparation may find more independent file errors than the module allowance; only the
/// first `limit` groups in canonical file order survive, under every scheduling strategy.
#[test]
fn diagnostic_recovery_parallel_preparation() {
    const LIMIT: u32 = 5;
    let allowance = NonZeroU32::new(LIMIT);
    let file_sources = malformed_independent_file_sources(7);

    let serial = prepared_file_error_allowance(
        &file_sources,
        super::FilePreparationStrategy::Serial,
        false,
        allowance,
    );
    let per_file = prepared_file_error_allowance(
        &file_sources,
        super::FilePreparationStrategy::ParallelPerFile,
        false,
        allowance,
    );
    let chunked_reordered = prepared_file_error_allowance(
        &file_sources,
        super::FilePreparationStrategy::ParallelChunked,
        true,
        allowance,
    );

    let expected_retained = serial.all_source_ids[1..=LIMIT as usize].to_vec();
    for (label, outcome) in [
        ("serial", &serial),
        ("parallel per-file", &per_file),
        ("reordered chunked", &chunked_reordered),
    ] {
        assert_eq!(
            outcome.diagnostic_count, LIMIT as usize,
            "{label} preparation must retain exactly the module allowance"
        );
        assert_eq!(
            outcome.retained_source_ids, expected_retained,
            "{label} preparation must retain the first {LIMIT} error groups in canonical file order"
        );
        assert!(
            outcome
                .stops
                .contains(DiagnosticDiscoveryStops::MODULE_ERROR_ALLOWANCE),
            "{label} preparation must record the allowance stop"
        );
        assert!(
            !outcome
                .stops
                .contains(DiagnosticDiscoveryStops::PROJECT_SCHEDULING_CUTOFF),
            "{label} preparation is eager Stage 0 work and must not claim a scheduling cutoff"
        );
    }
    assert_eq!(
        serial.retained_source_ids, per_file.retained_source_ids,
        "worker count must not change which diagnostic groups survive"
    );
    assert_eq!(
        serial.retained_source_ids, chunked_reordered.retained_source_ids,
        "chunk completion order must not change which diagnostic groups survive"
    );

    let unlimited = prepared_file_error_allowance(
        &file_sources,
        super::FilePreparationStrategy::Serial,
        false,
        None,
    );
    assert_eq!(
        unlimited.retained_source_ids,
        unlimited.all_source_ids[1..].to_vec(),
        "`None` must keep every prepared error"
    );
    assert!(
        unlimited.stops.is_empty(),
        "an unlimited preparation must not claim a stop"
    );

    let exactly_at_limit = prepared_file_error_allowance(
        &file_sources,
        super::FilePreparationStrategy::Serial,
        false,
        NonZeroU32::new((unlimited.all_source_ids.len() - 1) as u32),
    );
    assert_eq!(
        exactly_at_limit.retained_source_ids,
        exactly_at_limit.all_source_ids[1..].to_vec(),
        "a preparation exactly at its allowance must keep every error"
    );
    assert!(
        exactly_at_limit.stops.is_empty(),
        "reaching the allowance exactly must not claim skipped work"
    );
}

/// Qualified-reference recognition also runs during file preparation. Invalid authored paths must
/// stay user diagnostics under every preparation strategy, with the same module-allowance
/// truncation as ordinary header errors. A parallel worker that panicked or reordered retained
/// error groups would fail this test.
#[test]
fn diagnostic_recovery_parallel_preparation_reports_invalid_qualified_paths() {
    const LIMIT: u32 = 3;
    let allowance = NonZeroU32::new(LIMIT);
    let file_sources = malformed_qualified_file_sources(6);

    let serial = prepared_file_error_allowance(
        &file_sources,
        super::FilePreparationStrategy::Serial,
        false,
        allowance,
    );
    let per_file = prepared_file_error_allowance(
        &file_sources,
        super::FilePreparationStrategy::ParallelPerFile,
        false,
        allowance,
    );
    let chunked_reordered = prepared_file_error_allowance(
        &file_sources,
        super::FilePreparationStrategy::ParallelChunked,
        true,
        allowance,
    );

    let expected_retained = serial.all_source_ids[1..=LIMIT as usize].to_vec();
    for (label, outcome) in [
        ("serial", &serial),
        ("parallel per-file", &per_file),
        ("reordered chunked", &chunked_reordered),
    ] {
        assert_eq!(
            outcome.diagnostic_count, LIMIT as usize,
            "{label} preparation must retain exactly the module allowance"
        );
        assert_eq!(
            outcome.retained_source_ids, expected_retained,
            "{label} preparation must retain the first {LIMIT} invalid qualified paths in canonical file order"
        );
        assert!(
            outcome
                .stops
                .contains(DiagnosticDiscoveryStops::MODULE_ERROR_ALLOWANCE),
            "{label} preparation must record the allowance stop"
        );
        assert!(
            !outcome
                .stops
                .contains(DiagnosticDiscoveryStops::PROJECT_SCHEDULING_CUTOFF),
            "{label} preparation is eager Stage 0 work and must not claim a scheduling cutoff"
        );
    }
    assert_eq!(
        serial.retained_source_ids, per_file.retained_source_ids,
        "worker count must not change which invalid qualified paths survive"
    );
    assert_eq!(
        serial.retained_source_ids, chunked_reordered.retained_source_ids,
        "chunk completion order must not change which invalid qualified paths survive"
    );
}

/// Header aggregation sees every successfully prepared file at once, so its own failure batch must
/// also respect the module allowance under every preparation strategy.
#[test]
fn preparation_header_aggregation_respects_module_allowance() {
    const LIMIT: u32 = 2;
    let allowance = NonZeroU32::new(LIMIT);
    let file_sources = reserved_name_file_sources(7);

    let serial = prepared_file_error_allowance(
        &file_sources,
        super::FilePreparationStrategy::Serial,
        false,
        allowance,
    );
    let per_file = prepared_file_error_allowance(
        &file_sources,
        super::FilePreparationStrategy::ParallelPerFile,
        false,
        allowance,
    );
    let chunked_reordered = prepared_file_error_allowance(
        &file_sources,
        super::FilePreparationStrategy::ParallelChunked,
        true,
        allowance,
    );

    let expected_retained = serial.all_source_ids[1..=LIMIT as usize].to_vec();
    for (label, outcome) in [
        ("serial", &serial),
        ("parallel per-file", &per_file),
        ("reordered chunked", &chunked_reordered),
    ] {
        assert_eq!(
            outcome.diagnostic_count, LIMIT as usize,
            "{label} header aggregation must retain exactly the module allowance"
        );
        assert_eq!(
            outcome.retained_source_ids, expected_retained,
            "{label} header aggregation must retain the first {LIMIT} error groups in canonical file order"
        );
        assert!(
            outcome
                .stops
                .contains(DiagnosticDiscoveryStops::MODULE_ERROR_ALLOWANCE),
            "{label} dropped header diagnostics must record the allowance stop"
        );
        assert!(
            !outcome
                .stops
                .contains(DiagnosticDiscoveryStops::PROJECT_SCHEDULING_CUTOFF),
            "{label} preparation is eager Stage 0 work and must not claim a scheduling cutoff"
        );
    }
    assert_eq!(
        serial.retained_source_ids, per_file.retained_source_ids,
        "worker count must not change which header diagnostics survive"
    );
    assert_eq!(
        serial.retained_source_ids, chunked_reordered.retained_source_ids,
        "chunk completion order must not change which header diagnostics survive"
    );
}

#[test]
fn chunked_file_preparation_remaps_non_identity_later_chunks() {
    let file_sources = chunked_fixture_sources();
    let file_source_refs = fixture_source_refs(&file_sources);
    let mut fixture = frontend_preparation_fixture(&file_source_refs);
    let source_byte_count = source_byte_count(&fixture.input_files, &fixture.frontend.source_files);
    let input_files = std::mem::take(&mut fixture.input_files);

    let preparation_context = super::ModulePreparationContext {
        source_files: &fixture.frontend.source_files,
        style_directives: &fixture.frontend.style_directives,
        module_error_allowance: None,
    };
    let mut preparation_path_fork = fixture.frontend.path_fork.fork_source().fork_for_module();
    let (headers, warnings) = preparation_context
        .prepare_module_files(
            &mut fixture.frontend.string_table,
            &mut preparation_path_fork,
            input_files,
            &mut fixture.span_builders.split().1,
            &Default::default(),
            Some((fixture.entry_file_path.as_path(), FileRole::ActiveEntryRoot)),
            &[],
            source_byte_count,
        )
        .expect("chunked preparation should succeed");

    assert!(warnings.is_empty(), "test declarations should not warn");

    let header_names: Vec<_> = headers
        .headers
        .iter()
        .filter_map(|header| {
            preparation_path_fork
                .component(header.declaration_path)
                .map(|id| fixture.frontend.string_table.resolve(id).to_owned())
        })
        .collect();

    for index in 0..super::FILE_PREPARATION_ALWAYS_PARALLEL_FILE_COUNT {
        let expected_name = format!("value_{index}");
        assert!(
            header_names.contains(&expected_name),
            "expected remapped declaration `{expected_name}` in {header_names:?}"
        );
    }
}

/// Every prepared output carries the `SourceId` its input already held, under all three
/// preparation strategies.
///
/// WHAT: identity is assigned at the source-registration barrier, before a strategy is selected,
///       so preparation reads an identity rather than producing one.
/// WHY: a worker that allocated or re-derived an identity would make `SourceId` depend on the
///      scheduling strategy. The prepared-file invariant gate checks that a file's identity
///      agrees with its own header streams, not that it agrees with the database, so a
///      consistently wrong identity satisfies it. `ParallelPerFile` has no other end-to-end
///      preparation coverage at all.
#[test]
fn every_preparation_strategy_stamps_the_registered_source_identity() {
    for strategy in [
        super::FilePreparationStrategy::Serial,
        super::FilePreparationStrategy::ParallelPerFile,
        super::FilePreparationStrategy::ParallelChunked,
    ] {
        // Descending names make input order the reverse of canonical logical order, so an
        // identity re-derived from a file's position in the module would not match the one the
        // database assigned.
        let file_sources: Vec<_> = (0..super::FILE_PREPARATION_ALWAYS_PARALLEL_FILE_COUNT)
            .rev()
            .map(|index| {
                (
                    format!("{index}.moth"),
                    format!("value_{index} #= {index}\n"),
                )
            })
            .collect();
        let file_source_refs = fixture_source_refs(&file_sources);
        let mut fixture = frontend_preparation_fixture(&file_source_refs);

        // The identity each input carries was assigned by the source database at registration,
        // before any strategy existed to influence it.
        let registered_ids: Vec<SourceId> = fixture
            .input_files
            .iter()
            .map(PreparedSourceInput::source_id)
            .collect();
        assert!(
            registered_ids.windows(2).any(|pair| pair[0] > pair[1]),
            "the fixture must not present inputs in identity order, or a position-derived \
             identity would pass: {registered_ids:?}"
        );

        let options = HeaderParseOptions {
            root_file_ids: Default::default(),
            selected_file: fixture
                .frontend
                .source_files
                .get_by_canonical_path(&fixture.entry_file_path)
                .map(|record| (record.id, FileRole::ActiveEntryRoot)),
            reached_root_roles: &[],
        };
        let fork_source = fixture.frontend.string_table.fork_source();

        let chunks = {
            let (source_files_view, mut span_owners) = fixture.span_builders.split();
            let prepare_context = FrontendFilePrepareContext {
                source_files: source_files_view,
                style_directives: &fixture.frontend.style_directives,
                options: &options,
            };

            super::ModulePreparationContext::prepare_module_file_chunks(
                std::mem::take(&mut fixture.input_files),
                &fork_source,
                &fixture.frontend.path_fork.fork_source(),
                &prepare_context,
                0,
                0,
                strategy,
                &mut span_owners,
            )
            .expect("fixture chunks should prepare against the fixture path fork")
        };

        if strategy == super::FilePreparationStrategy::ParallelChunked {
            assert!(
                chunks.len() > 1,
                "the chunked arm is vacuous unless the fixture spans several chunks, got \
                 {} for {} files",
                chunks.len(),
                registered_ids.len()
            );
        }

        let mut stamped_file_count = 0usize;
        for chunk in &chunks {
            for prepared_file in &chunk.results {
                let Ok(output) = &prepared_file.result else {
                    panic!("every fixture source should prepare under {strategy:?}");
                };
                assert_eq!(
                    output.file_id, registered_ids[prepared_file.file_index],
                    "{strategy:?} must stamp the registered identity on file index {}",
                    prepared_file.file_index
                );
                stamped_file_count += 1;
            }
        }

        assert_eq!(
            stamped_file_count,
            registered_ids.len(),
            "{strategy:?} should prepare every selected source once"
        );
    }
}

#[test]
fn indexed_file_preparation_returns_warnings_for_publication() {
    let mut fixture = frontend_preparation_fixture(&[("main.moth", "value #= 1\n")]);
    let input = fixture
        .input_files
        .pop()
        .expect("fixture should contain one source");
    let source_id = input.source_id();
    let stable_origin = StableModuleOriginIdentity::from_relative_logical_path(
        StablePackageIdentity::project_local("preparation-warning-owner"),
        Path::new(""),
        ModuleRootRole::Normal,
    )
    .expect("test module origin should construct");
    let source_module_origins = Arc::new(super::SourceModuleOriginTable::from_synthetic_origin(
        &fixture.frontend.source_files,
        &stable_origin,
    ));
    let preparation_context = super::ModulePreparationContext {
        source_files: &fixture.frontend.source_files,
        style_directives: &fixture.frontend.style_directives,
        module_error_allowance: None,
    };
    let mut selected_source_texts = super::super::source_loading::SelectedSourceTextMap::default();
    let mut syntax = preparation_context
        .begin_syntax_discovery(
            stable_origin,
            super::RegisteredModuleSources {
                candidate_source_ids: vec![source_id],
                source_module_origins,
            },
            Default::default(),
            Some((fixture.entry_file_path.clone(), FileRole::ActiveEntryRoot)),
            std::mem::take(&mut fixture.frontend.string_table),
            std::mem::replace(&mut fixture.frontend.path_fork, PathInternerFork::empty()),
            &mut selected_source_texts,
            #[cfg(feature = "timers")]
            None,
        )
        .expect("syntax discovery should start for the fixture source");
    // Header preparation currently has no warning producer. Stage a typed warning before
    // preparing the source so it crosses both preparation and indexed output retention.
    let property = syntax.string_table.intern("123");
    syntax.warnings.push(templates::malformed_template(
        MalformedTemplateReason::Css(CssTemplateWarning::InvalidPropertyName { name: property }),
        None,
    ));
    let (_, mut source_spans) = fixture.span_builders.split();
    let output = syntax
        .prepare_source(input, &mut source_spans)
        .expect("the fixture source should prepare successfully");

    syntax
        .retain_prepared_output(0, output)
        .expect("the prepared output should occupy its candidate slot");
    let (prepared, warnings) = syntax
        .finish()
        .expect("successful header preparation should finish");
    assert_eq!(
        warnings.len(),
        1,
        "indexed file preparation should publish the staged warning exactly once"
    );
    let compact = compact_bag_for_test(DiagnosticBag::from_diagnostics(warnings), None);
    assert_eq!(compact.len(), 1);
    let facts = compact
        .first()
        .and_then(|warning| warning.family_view::<MalformedCssTemplateView>())
        .expect("the retained warning should be the CSS diagnostic");
    assert_eq!(
        prepared
            .semantic
            .string_table
            .resolve(facts.property_name.expect("property name should survive"),),
        "123"
    );
}

#[test]
fn chunked_file_preparation_remaps_warnings_in_source_order() {
    let file_sources = chunked_fixture_sources();
    let file_source_refs = fixture_source_refs(&file_sources);
    let mut fixture = frontend_preparation_fixture(&file_source_refs);
    let options = HeaderParseOptions {
        root_file_ids: Default::default(),
        selected_file: fixture
            .frontend
            .source_files
            .get_by_canonical_path(&fixture.entry_file_path)
            .map(|identity| (identity.id, FileRole::ActiveEntryRoot)),
        reached_root_roles: &[],
    };
    let fork_source = fixture.frontend.string_table.fork_source();
    let base_len = fork_source.base_len();
    let input_file_count = fixture.input_files.len();
    let mut chunks = {
        let (source_files, mut span_owners) = fixture.span_builders.split();
        let prepare_context = FrontendFilePrepareContext {
            source_files,
            style_directives: &fixture.frontend.style_directives,
            options: &options,
        };
        super::ModulePreparationContext::prepare_module_file_chunks(
            std::mem::take(&mut fixture.input_files),
            &fork_source,
            &fixture.frontend.path_fork.fork_source(),
            &prepare_context,
            0,
            0,
            super::FilePreparationStrategy::ParallelChunked,
            &mut span_owners,
        )
        .expect("fixture chunks should prepare")
    };
    assert!(
        chunks.len() > 1,
        "warning remapping requires multiple chunks"
    );
    let expected_names: Vec<_> = (0..input_file_count)
        .map(|index| format!("warning_for_file_{index}"))
        .collect();
    for chunk in &mut chunks {
        for file in &mut chunk.results {
            let property = chunk
                .local_string_table
                .intern(&expected_names[file.file_index]);
            let output = file.result.as_mut().expect("fixture source should prepare");
            output.warnings.push(templates::malformed_template(
                MalformedTemplateReason::Css(CssTemplateWarning::InvalidPropertyName {
                    name: property,
                }),
                None,
            ));
        }
        for (source, builder) in chunk.span_builders.drain(..) {
            fixture.span_builders.retain_span_builder(source, builder);
        }
    }
    chunks.reverse();

    let mut path_fork = fixture.frontend.path_fork.fork_source().fork_for_module();
    let (_headers, warnings) = super::ModulePreparationContext::merge_file_preparation_chunks(
        &mut fixture.frontend.string_table,
        &mut path_fork,
        chunks,
        input_file_count,
        base_len,
        None,
    )
    .expect("chunk merge should succeed");
    let compact = compact_bag_for_test(DiagnosticBag::from_diagnostics(warnings), None);
    let names: Vec<_> = compact
        .views()
        .map(|warning| {
            let facts = warning
                .family_view::<MalformedCssTemplateView>()
                .expect("each staged warning should remain a CSS warning");
            fixture.frontend.string_table.resolve(
                facts
                    .property_name
                    .expect("each warning should retain its property name"),
            )
        })
        .collect();
    assert_eq!(
        names, expected_names,
        "warnings must survive in source order with remapped names"
    );
}

//  ----------------------------------------------------------------------
//  Malformed file-preparation payload rejection
//  ----------------------------------------------------------------------

fn parsed_prepared_output(
    source_name: &str,
    source_code: &str,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    span_builder: &mut ExtendedSpanBuilder,
    source_id: SourceId,
) -> FileFrontendPrepareOutput {
    let source_path = PathBuf::from(source_name);
    let source_identity = path_fork
        .try_intern_filesystem_path(&source_path, string_table)
        .expect("test source path should be UTF-8");
    let style_directives = StyleDirectiveRegistry::built_ins();
    let lexed = tokenize(
        source_code,
        source_identity,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        string_table,
        path_fork,
        source_id,
        span_builder,
    )
    .expect("test source should tokenize");
    let owner = SourceTokenOwner::new(lexed.tokens);
    let path_syntax = lexed.path_syntax;

    let options =
        crate::compiler_frontend::tests::parse_support::synthetic_entry_options(source_id);
    parse_file_headers_with_table(
        owner,
        source_identity,
        path_syntax,
        &options,
        string_table,
        path_fork,
        0,
        0,
        span_builder,
    )
    .expect("test source should prepare")
}

/// Build a chunk with one successful result per supplied file index.
fn dummy_preparation_chunk(
    chunk_index: usize,
    file_indexes: Vec<usize>,
) -> super::FilePreparationChunk {
    let mut local_string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builders = Vec::with_capacity(file_indexes.len());
    let results = file_indexes
        .into_iter()
        .map(|file_index| {
            let mut builder = ExtendedSpanBuilder::new();
            let output = parsed_prepared_output(
                &format!("file_{file_index}.moth"),
                "x #= 1\n",
                &mut local_string_table,
                &mut path_fork,
                &mut builder,
                SourceId::COMPILATION_ROOT,
            );
            span_builders.push((SourceId::COMPILATION_ROOT, builder));
            let source_id = output.file_id;
            super::PreparedFileResult {
                file_index,
                source_id,
                string_domain: super::PreparedFileStringDomain::ChunkLocal,
                result: Ok(output),
            }
        })
        .collect();

    super::FilePreparationChunk {
        chunk_index,
        local_string_table,
        results,
        local_path_fork: path_fork,
        span_builders,
    }
}
/// Merge malformed chunks through the real merge path and assert the boundary returns an
/// infrastructure `InfrastructureFailure` whose message contains `expected_fragment`.
fn assert_malformed_chunks_rejected(
    chunks: Vec<super::FilePreparationChunk>,
    module_file_count: usize,
    expected_fragment: &str,
) {
    use crate::compiler_frontend::compiler_messages::PreparedFailure;

    let mut string_table = StringTable::new();
    let error = match super::ModulePreparationContext::merge_file_preparation_chunks(
        &mut string_table,
        &mut PathInternerFork::empty(),
        chunks,
        module_file_count,
        0,
        None,
    ) {
        Err(PreparedFailure::Infrastructure(error)) => error,
        Err(PreparedFailure::Diagnosed(_)) => {
            panic!("malformed chunk payload should be an infrastructure failure, not diagnostics")
        }
        Ok(_) => panic!("malformed chunk payload should be rejected, but merge succeeded"),
    };
    let error = &error.primary;

    assert!(
        error.message.contains(expected_fragment),
        "error message `{}` should contain `{expected_fragment}`",
        error.message,
    );
}

#[test]
fn merge_rejects_unfilled_file_slot() {
    let chunk = dummy_preparation_chunk(0, vec![0, 1, 2]);

    assert_malformed_chunks_rejected(vec![chunk], 4, "left file index 3 unfilled");
}

#[test]
fn merge_rejects_occupied_file_slot() {
    let chunk = dummy_preparation_chunk(0, vec![0, 0]);

    assert_malformed_chunks_rejected(vec![chunk], 1, "occupies file index 0 more than once");
}

#[test]
fn merge_rejects_out_of_range_file_index() {
    let chunk = dummy_preparation_chunk(0, vec![4]);

    assert_malformed_chunks_rejected(vec![chunk], 4, "has only 4 files");
}

#[test]
fn merge_rejects_source_identity_mismatch() {
    let mut chunk = dummy_preparation_chunk(0, vec![0]);
    chunk.results[0].source_id = crate::compiler_frontend::source::SourceId::from_index(1);

    assert_malformed_chunks_rejected(vec![chunk], 1, "does not match its slot owner");
}

#[test]
fn merge_rejects_duplicate_chunk_indexes() {
    let chunk_zero = dummy_preparation_chunk(0, vec![0]);
    let duplicate_zero = dummy_preparation_chunk(0, vec![1]);

    assert_malformed_chunks_rejected(
        vec![chunk_zero, duplicate_zero],
        2,
        "two file preparation chunks claim chunk index 0",
    );
}

#[test]
fn merge_rejects_chunk_forked_from_a_foreign_path_base() {
    // A production chunk forks its local path identities from the module fork's base. This
    // fixture mints the chunk fork from the source database while the merge destination is an
    // empty standalone fork, so the merge would silently alias worker-local IDs onto the wrong
    // base; the boundary must reject the infrastructure mismatch instead of repairing it.
    let mut fixture = frontend_preparation_fixture(&[("a.moth", "alpha #= 1\n")]);
    let input_file_count = fixture.input_files.len();
    let options = HeaderParseOptions {
        root_file_ids: Default::default(),
        selected_file: fixture
            .frontend
            .source_files
            .get_by_canonical_path(&fixture.entry_file_path)
            .map(|identity| (identity.id, FileRole::ActiveEntryRoot)),
        reached_root_roles: &[],
    };
    let fork_source = fixture.frontend.string_table.fork_source();
    let chunks = {
        let (source_files_view, mut span_owners) = fixture.span_builders.split();
        let prepare_context = FrontendFilePrepareContext {
            source_files: source_files_view,
            style_directives: &fixture.frontend.style_directives,
            options: &options,
        };
        super::ModulePreparationContext::prepare_module_file_chunks(
            std::mem::take(&mut fixture.input_files),
            &fork_source,
            &fixture.frontend.path_fork.fork_source(),
            &prepare_context,
            0,
            0,
            super::FilePreparationStrategy::Serial,
            &mut span_owners,
        )
        .expect("fixture chunks should prepare against the fixture path fork")
    };

    use crate::compiler_frontend::compiler_messages::PreparedFailure;

    let mut string_table = fixture
        .frontend
        .string_table
        .fork_source()
        .fork_for_module()
        .into_parts()
        .0;
    let mut foreign_fork = PathInternerFork::empty();
    let destination_len_before = foreign_fork.len();
    let destination_base_len_before = foreign_fork.base_len();
    match super::ModulePreparationContext::merge_file_preparation_chunks(
        &mut string_table,
        &mut foreign_fork,
        chunks,
        input_file_count,
        fork_source.base_len(),
        None,
    ) {
        Err(PreparedFailure::Infrastructure(_)) => {}
        Err(PreparedFailure::Diagnosed(_)) => {
            panic!("a foreign merge base must be an infrastructure failure, not diagnostics")
        }
        Ok(_) => panic!("a foreign merge base must be rejected, but merge succeeded"),
    }
    assert_eq!(
        foreign_fork.len(),
        destination_len_before,
        "a rejected foreign base must not mutate the destination fork",
    );
    assert_eq!(
        foreign_fork.base_len(),
        destination_base_len_before,
        "a rejected foreign base must preserve the destination identity base",
    );
}

#[test]
fn merge_skips_frozen_already_global_output_when_later_chunk_remap_is_non_identity() {
    #[cfg(all(feature = "timers", feature = "benchmark_counters"))]
    use crate::compiler_frontend::instrumentation::{
        capture_counters_for_test, log_frontend_counters, reset_frontend_counters,
    };
    #[cfg(all(feature = "timers", feature = "benchmark_counters"))]
    use crate::timing::start_benchmark_collection;

    #[cfg(all(feature = "timers", feature = "benchmark_counters"))]
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    #[cfg(all(feature = "timers", feature = "benchmark_counters"))]
    let _counter_capture = capture_counters_for_test();
    #[cfg(all(feature = "timers", feature = "benchmark_counters"))]
    reset_frontend_counters();
    #[cfg(all(feature = "timers", feature = "benchmark_counters"))]
    let timing_session = start_benchmark_collection(true).expect("timing session should start");

    let mut string_table = StringTable::new();
    let mut source_files = SourceDatabase::build(
        [
            PathBuf::from("synthetic.moth"),
            PathBuf::from("first.moth"),
            PathBuf::from("second.moth"),
        ],
        Path::new("synthetic.moth"),
        None,
        &mut string_table,
    )
    .expect("merge fixture source identities should register");
    let synthetic_id = source_files
        .get_by_canonical_path(Path::new("synthetic.moth"))
        .unwrap()
        .id;
    let first_id = source_files
        .get_by_canonical_path(Path::new("first.moth"))
        .unwrap()
        .id;
    let second_id = source_files
        .get_by_canonical_path(Path::new("second.moth"))
        .unwrap()
        .id;
    source_files
        .retain_text(
            synthetic_id,
            "io.line([: [@docs/synthetic.md]])\n".to_owned(),
        )
        .unwrap();
    source_files.retain_text(first_id, String::new()).unwrap();
    source_files.retain_text(second_id, String::new()).unwrap();
    let mut source_owner = SourceDatabaseBuilder::new(source_files);
    let mut synthetic_path_fork = PathInternerFork::empty();
    let mut synthetic_spans = ExtendedSpanBuilder::new();
    let mut synthetic_output = parsed_prepared_output(
        "synthetic-output.moth",
        "io.line([: [@docs/synthetic.md]])\n",
        &mut string_table,
        &mut synthetic_path_fork,
        &mut synthetic_spans,
        synthetic_id,
    );
    synthetic_output
        .freeze_path_syntax(&string_table, &mut synthetic_path_fork)
        .expect("synthetic output should freeze before chunk aggregation");

    // Parallel chunks fork from one base. Merging the first chunk makes the second chunk's
    // local string ID remap non-identity, exactly like a retained synthetic output sharing a
    // chunk with a later prepared source.
    let fork_source = string_table.fork_source();
    let base_len = fork_source.base_len();
    let (mut first_local_table, _) = fork_source.fork_for_module().into_parts();
    let (mut second_local_table, _) = fork_source.fork_for_module().into_parts();
    let mut first_spans = ExtendedSpanBuilder::new();
    let mut second_spans = ExtendedSpanBuilder::new();
    let mut first_path_fork = PathInternerFork::empty();
    let mut second_path_fork = PathInternerFork::empty();
    let first_output = parsed_prepared_output(
        "first-output.moth",
        "",
        &mut first_local_table,
        &mut first_path_fork,
        &mut first_spans,
        first_id,
    );
    let second_output = parsed_prepared_output(
        "second-output.moth",
        "",
        &mut second_local_table,
        &mut second_path_fork,
        &mut second_spans,
        second_id,
    );
    let first_chunk = super::FilePreparationChunk {
        chunk_index: 0,
        local_string_table: first_local_table,
        local_path_fork: first_path_fork,
        results: vec![super::PreparedFileResult {
            file_index: 0,
            source_id: first_output.file_id,
            string_domain: super::PreparedFileStringDomain::ChunkLocal,
            result: Ok(first_output),
        }],
        span_builders: Vec::new(),
    };
    let second_chunk = super::FilePreparationChunk {
        chunk_index: 1,
        local_string_table: second_local_table,
        local_path_fork: second_path_fork,
        results: vec![
            super::PreparedFileResult {
                file_index: 1,
                source_id: synthetic_output.file_id,
                string_domain: super::PreparedFileStringDomain::AlreadyGlobal,
                result: Ok(synthetic_output),
            },
            super::PreparedFileResult {
                file_index: 2,
                source_id: second_output.file_id,
                string_domain: super::PreparedFileStringDomain::ChunkLocal,
                result: Ok(second_output),
            },
        ],
        span_builders: Vec::new(),
    };

    source_owner.retain_span_builder(synthetic_id, synthetic_spans);
    source_owner.retain_span_builder(first_id, first_spans);
    source_owner.retain_span_builder(second_id, second_spans);
    let (headers, warnings) = super::ModulePreparationContext::merge_file_preparation_chunks(
        &mut string_table,
        &mut PathInternerFork::empty(),
        vec![first_chunk, second_chunk],
        3,
        base_len,
        None,
    )
    .expect("already-global output must bypass the second non-identity payload remap");

    assert_eq!(headers.headers.len(), 3);
    assert!(warnings.is_empty());

    #[cfg(all(feature = "timers", feature = "benchmark_counters"))]
    {
        log_frontend_counters();
        let observations = timing_session.finish();
        let counter_value = |name: &str| {
            observations
                .counters
                .iter()
                .find(|counter| counter.name == name)
                .map(|counter| counter.value)
                .unwrap_or(-1.0)
        };

        assert_eq!(
            counter_value("already_global_prepared_output_remap_skip_count"),
            1.0
        );
        assert_eq!(counter_value("file_prepare_output_remap_calls"), 1.0);
        assert_eq!(
            counter_value("prepared_file_invariant_validation_count"),
            3.0,
            "the synthetic output should validate once before aggregation and each of the two chunk-local outputs once during merge"
        );
    }
}

#[test]
fn resolve_and_validate_preparation_anchor_rejects_mismatched_expected_origin() {
    // The active root maps to stable origin A in the source-origin table, but the expected
    // active origin passed by the caller is distinct origin B. Preparation must reject this
    // mismatch rather than trusting the loose expected-origin argument.
    let temp_dir = tempfile::tempdir().expect("should create temp dir");
    let entry_path = temp_dir.path().join("@entry.moth");
    fs::write(&entry_path, "").expect("test source file should be written");
    let canonical_entry = fs::canonicalize(&entry_path).expect("file should canonicalize");

    let mut string_table = StringTable::new();
    let source_files = SourceDatabase::build(
        std::iter::once(canonical_entry.clone()),
        &canonical_entry,
        None,
        &mut string_table,
    )
    .expect("source file table should build");

    let table_origin = StableModuleOriginIdentity::from_relative_logical_path(
        StablePackageIdentity::project_local("project-a"),
        std::path::Path::new(""),
        ModuleRootRole::Normal,
    )
    .expect("table origin should construct");
    let expected_origin = StableModuleOriginIdentity::from_relative_logical_path(
        StablePackageIdentity::project_local("project-b"),
        std::path::Path::new(""),
        ModuleRootRole::Normal,
    )
    .expect("expected origin should construct");

    let mut lookup = rustc_hash::FxHashMap::default();
    lookup.insert(canonical_entry.clone(), table_origin.clone());
    let source_module_origins =
        SourceModuleOriginTable::from_graph_ownership(&source_files, &lookup);

    let result = super::ModulePreparationContext::resolve_and_validate_preparation_anchor(
        &source_files,
        &source_module_origins,
        &expected_origin,
        &canonical_entry,
    );

    let error = match result {
        Err(error) => error,
        Ok(_) => panic!("a mismatched expected active origin must be rejected"),
    };
    assert!(
        error
            .message
            .contains("does not match the expected module origin"),
        "error message `{}` should state the origin mismatch",
        error.message,
    );
}

#[cfg(all(feature = "timers", feature = "benchmark_counters"))]
#[test]
fn serial_chunk_local_preparation_counts_each_selected_source_once() {
    use crate::compiler_frontend::instrumentation::{
        capture_counters_for_test, log_frontend_counters, reset_frontend_counters,
    };
    use crate::timing::start_benchmark_collection;

    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _counter_capture = capture_counters_for_test();

    reset_frontend_counters();
    let timing_session = start_benchmark_collection(true).expect("timing session should start");

    let file_sources = vec![
        ("a.moth", "alpha #= 1\n"),
        ("b.moth", "beta #= 2\n"),
        ("c.moth", "gamma #= 3\n"),
    ];
    let mut fixture = frontend_preparation_fixture(&file_sources);
    let selected_source_count = fixture.input_files.len() as f64;
    let source_byte_count = source_byte_count(&fixture.input_files, &fixture.frontend.source_files);
    let input_files = std::mem::take(&mut fixture.input_files);

    let preparation_context = super::ModulePreparationContext {
        source_files: &fixture.frontend.source_files,
        style_directives: &fixture.frontend.style_directives,
        module_error_allowance: None,
    };
    preparation_context
        .prepare_module_files(
            &mut fixture.frontend.string_table,
            &mut fixture.frontend.source_files.fork_path_interner(),
            input_files,
            &mut fixture.span_builders.split().1,
            &Default::default(),
            Some((fixture.entry_file_path.as_path(), FileRole::ActiveEntryRoot)),
            &[],
            source_byte_count,
        )
        .expect("serial preparation should succeed");

    log_frontend_counters();
    let observations = timing_session.finish();

    assert_counter_value(
        &observations.counters,
        "file_preparation_pass_count",
        selected_source_count,
    );
    assert_counter_value(
        &observations.counters,
        "prepared_file_count",
        selected_source_count,
    );
}

#[cfg(all(feature = "timers", feature = "benchmark_counters"))]
#[test]
fn chunked_file_preparation_skips_identity_payload_remap() {
    use crate::compiler_frontend::instrumentation::{
        capture_counters_for_test, log_frontend_counters, reset_frontend_counters,
    };
    use crate::timing::start_benchmark_collection;

    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _counter_capture = capture_counters_for_test();

    reset_frontend_counters();
    let timing_session = start_benchmark_collection(true).expect("timing session should start");

    let file_sources = chunked_fixture_sources();
    let file_source_refs = fixture_source_refs(&file_sources);
    let mut fixture = frontend_preparation_fixture(&file_source_refs);
    let source_byte_count = source_byte_count(&fixture.input_files, &fixture.frontend.source_files);
    let input_files = std::mem::take(&mut fixture.input_files);

    let preparation_context = super::ModulePreparationContext {
        source_files: &fixture.frontend.source_files,
        style_directives: &fixture.frontend.style_directives,
        module_error_allowance: None,
    };
    preparation_context
        .prepare_module_files(
            &mut fixture.frontend.string_table,
            &mut fixture.frontend.source_files.fork_path_interner(),
            input_files,
            &mut fixture.span_builders.split().1,
            &Default::default(),
            Some((fixture.entry_file_path.as_path(), FileRole::ActiveEntryRoot)),
            &[],
            source_byte_count,
        )
        .expect("chunked preparation should succeed");

    log_frontend_counters();
    let observations = timing_session.finish();

    // Each chunk forks the already-tokenized base string table, so both chunk merges are
    // identity remaps and neither chunk needs to rewrite prepared payload IDs.
    assert_counter_value(
        &observations.counters,
        "file_preparation_identity_remap_count",
        2.0,
    );
    assert_counter_value(
        &observations.counters,
        "file_preparation_non_identity_remap_count",
        0.0,
    );
    assert_counter_value(
        &observations.counters,
        "file_prepare_output_remap_calls",
        0.0,
    );
}

#[cfg(all(feature = "timers", feature = "benchmark_counters"))]
fn assert_counter_value(
    counters: &[crate::timing::BenchmarkObservationMetric],
    name: &str,
    expected: f64,
) {
    let actual = counters
        .iter()
        .find(|counter| counter.name == name)
        .map(|counter| counter.value)
        .unwrap_or(-1.0);

    assert_eq!(actual, expected, "counter `{name}` did not match");
}

#[test]
fn forced_path_exhaustion_during_chunk_merge_reports_capacity_diagnostic() {
    use crate::compiler_frontend::compiler_messages::{
        DiagnosticSeverity, PreparedFailure, SourceSpanCapacityResource,
        diagnostics::{
            boundary_accumulator::BoundaryAccumulator,
            families::token_lexical::SourceSpanCapacityView, freeze::InstallMode,
        },
    };
    use crate::compiler_frontend::symbols::path_interner::ForcedExhaustionGuard;

    // The chunk's local fork owns one local path node, so the merge must allocate into the
    // module fork; the gate rejects exactly that new allocation while lookups keep succeeding.
    let chunk = dummy_preparation_chunk(0, vec![0]);
    assert!(
        chunk.local_path_fork.try_depth(PathId::ROOT).is_some(),
        "fixture chunk must carry at least one interned path"
    );

    let mut string_table = StringTable::new();
    let ownership_marker = string_table.get_or_intern("chunk merge ownership marker".to_owned());
    let _gate = ForcedExhaustionGuard::new();
    let error = match super::ModulePreparationContext::merge_file_preparation_chunks(
        &mut string_table,
        &mut PathInternerFork::empty(),
        vec![chunk],
        1,
        0,
        None,
    ) {
        Err(error) => error,
        Ok(_) => panic!("authored path exhaustion must fail the chunk merge"),
    };

    let PreparedFailure::Diagnosed(batch) = error else {
        panic!("authored chunk-merge exhaustion must produce the diagnosed capacity lane");
    };
    let mut accumulator = BoundaryAccumulator::new();
    accumulator.append_prepared(batch, None);
    let reports = accumulator
        .finish(InstallMode::Unfrozen)
        .expect("capacity diagnostic should freeze");
    assert_eq!(reports.counts().errors, 1);
    let (report, diagnostic) = reports
        .iter()
        .next()
        .expect("exhaustion must retain one frozen diagnostic");
    assert_eq!(diagnostic.severity(), DiagnosticSeverity::Error);
    let facts = diagnostic
        .family_view::<SourceSpanCapacityView>()
        .expect("exhaustion must retain the typed capacity facts");
    assert_eq!(facts.start, 0);
    assert_eq!(facts.length, u32::MAX as usize);
    assert_eq!(facts.resource, SourceSpanCapacityResource::LogicalPath);
    assert_eq!(
        report.context().strings().resolve(ownership_marker),
        "chunk merge ownership marker",
        "the diagnosed batch must retain its original string-table identity"
    );
}

#[test]
fn adopted_facade_warning_follows_the_non_identity_string_remap() {
    let mut fixture = frontend_preparation_fixture(&[("main.moth", "")]);
    let input = fixture
        .input_files
        .pop()
        .expect("fixture should contain one source");
    let source_id = input.source_id();
    let stable_origin = StableModuleOriginIdentity::from_relative_logical_path(
        StablePackageIdentity::project_local("facade-warning-adoption"),
        Path::new(""),
        ModuleRootRole::Normal,
    )
    .expect("test module origin should construct");
    let source_module_origins = Arc::new(super::SourceModuleOriginTable::from_synthetic_origin(
        &fixture.frontend.source_files,
        &stable_origin,
    ));
    let preparation_context = super::ModulePreparationContext {
        source_files: &fixture.frontend.source_files,
        style_directives: &fixture.frontend.style_directives,
        module_error_allowance: None,
    };
    let mut selected_source_texts = super::super::source_loading::SelectedSourceTextMap::default();
    let mut syntax = preparation_context
        .begin_syntax_discovery(
            stable_origin,
            super::RegisteredModuleSources {
                candidate_source_ids: vec![source_id],
                source_module_origins,
            },
            Default::default(),
            Some((fixture.entry_file_path.clone(), FileRole::ActiveEntryRoot)),
            std::mem::take(&mut fixture.frontend.string_table),
            std::mem::replace(&mut fixture.frontend.path_fork, PathInternerFork::empty()),
            &mut selected_source_texts,
            #[cfg(feature = "timers")]
            None,
        )
        .expect("syntax discovery should start for the fixture source");
    syntax.string_table.intern("destination_only_identifier");

    // The prepared facade owns the warning's local StringId zero. The destination table has no
    // matching base row, so merging must remap it; the warning has to follow that remap.
    let mut facade_strings = StringTable::new();
    let warning_name = facade_strings.intern("facade_warning_identifier");
    let warning = templates::malformed_template(
        MalformedTemplateReason::Css(CssTemplateWarning::InvalidPropertyName {
            name: warning_name,
        }),
        None,
    );
    let prepared = super::FacadePreparedSource {
        output: FileFrontendPrepareOutput::empty_for_test(),
        string_table: facade_strings,
        string_base_len: 0,
        path_fork: PathInternerFork::empty(),
        source_byte_len: 0,
        warnings: vec![warning],
    };
    syntax
        .adopt_facade_preparation(prepared)
        .expect("the facade preparation should adopt");

    let warnings = std::mem::take(&mut syntax.warnings);
    let compact = compact_bag_for_test(DiagnosticBag::from_diagnostics(warnings), None);
    let facts = compact
        .views()
        .find_map(|warning| warning.family_view::<MalformedCssTemplateView>())
        .expect("the adopted warning should remain a CSS warning");
    assert_eq!(
        syntax
            .string_table
            .resolve(facts.property_name.expect("invalid property has a name")),
        "facade_warning_identifier",
        "the warning must resolve through the facade string remap, not the destination row"
    );
}
