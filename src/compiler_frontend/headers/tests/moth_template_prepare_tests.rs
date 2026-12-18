//! Moth template synthetic-header preparation tests.
//!
//! WHAT: verifies that `.mtf` files enter the frontend as one normal private
//! `content #String` constant with compact directive and body-range facts.
use super::prepare_moth_template_file;
use crate::builder_surface::PackageOrigin;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceResolutions;
use crate::builder_surface::{SourceFileKind, SourceFileKindRegistry, SourcePackageRegistry};
use crate::compiler_frontend::ast::ast_nodes::NodeKind;
use crate::compiler_frontend::ast::{
    Ast, AstBuildContext, AstBuildInput, FileValueResolutionServices,
};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::compiler_errors::{
    CompilationOutcome, CompilationResult, InfrastructureErrors,
};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::compiler_messages::diagnostics::freeze::InstallMode;
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, PreparedFailure};
use crate::compiler_frontend::datatypes::parsed::ParsedTypeRef;
use crate::compiler_frontend::declaration_syntax::binding_mode::BindingMode;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::folded_value::{OwnedFoldedString, PublicFoldedValue};
use crate::compiler_frontend::headers::SourceTokenOwner;
use crate::compiler_frontend::headers::parse_file_headers::parse_file_headers_tests::diagnostic_view_for_test;
use crate::compiler_frontend::headers::parse_file_headers::{
    FileFrontendPrepareError, FileFrontendPrepareFailure, FileFrontendPrepareOutput, HeaderKind,
    HeaderParseOptions, HeaderPreparationFailure, SourcePreparationDelta, bind_module_headers,
    prepare_file_from_tokens, prepare_header_syntax,
};
use crate::compiler_frontend::headers::types::{
    FileRole, HeaderExportMode, SyntheticContentPayload,
};
use crate::compiler_frontend::module_compilation::{
    AstRecoveryPolicy, DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS,
};
use crate::compiler_frontend::module_dependencies::{
    ContentSourceTargets, resolve_module_dependencies,
};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::module_roots::{ModuleRootRecord, ModuleRootTable};
use crate::compiler_frontend::paths::path_resolution::ProjectPathResolver;
use crate::compiler_frontend::pipeline::{
    CompilerFrontend, FrontendFilePrepareContext, FrontendFilePrepareInput,
    FrontendFilePrepareSource,
};
use crate::compiler_frontend::public_interface::{
    ProviderDependencyKind, PublicConstantSemantics, PublicDeclarationRecord,
    PublicDeclarationSemantics, PublicSemanticInterface, SourceProviderDependency,
    SourceProviderDependencySet,
};
use crate::compiler_frontend::semantic_identity::ModuleRootRole;
use crate::compiler_frontend::semantic_identity::{
    ExportBinding, OriginConstantId, OriginDeclarationId, PublicExportRoute,
    StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, FrozenIdentityHandle, SourceDatabase, SourceId, SourceKind,
    SourceRegistrationIndex,
};
use crate::compiler_frontend::source_packages::root_file::PreparedSourcePackageRoots;
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::parse_support::ast_error_primary_span;
use crate::compiler_frontend::tokenizer::lexer::tokenize;
use crate::compiler_frontend::tokenizer::tokens::{
    TokenCursor, TokenRef, TokenTag, TokenizerEntryMode,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use tempfile::TempDir;

fn source_span_for(
    source: &str,
    needle: &str,
    occurrence: usize,
) -> crate::compiler_frontend::source::SourceSpan {
    let (start, matched) = source
        .match_indices(needle)
        .nth(occurrence)
        .unwrap_or_else(|| panic!("expected occurrence {occurrence} of {needle:?}"));
    let mut span_builder = ExtendedSpanBuilder::new();
    crate::compiler_frontend::source::SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        crate::compiler_frontend::source::LocalSpan::exact(
            start as u32,
            matched.len() as u32,
            &mut span_builder,
        )
        .expect("template test source span should fit"),
    )
}

fn prepare_directly(source: &str) -> (FileFrontendPrepareOutput, StringTable, ExtendedSpanBuilder) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_path = path_fork
        .try_intern_portable_path("test.mtf", &mut string_table)
        .expect("test path fits");
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut span_builder = ExtendedSpanBuilder::new();
    let lexed = tokenize(
        source,
        source_path,
        TokenizerEntryMode::for_source_file_kind(SourceFileKind::MothTemplate)
            .expect("Moth template should tokenize"),
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("Moth template body should tokenize");
    let owner = SourceTokenOwner::new(lexed.tokens);
    let output = prepare_moth_template_file(
        owner,
        source_path,
        lexed.path_syntax,
        &style_directives,
        &mut string_table,
        &mut path_fork,
    )
    .expect("freshly tokenized Moth template should own a preparing path table");
    (output, string_table, span_builder)
}

/// Prepare one `.mtf` body and return its typed diagnosis.
fn prepare_diagnostic(
    source: &str,
) -> crate::compiler_frontend::compiler_messages::diagnostics::test_support::CompactDiagnosticBagForTest
{
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_path = path_fork
        .try_intern_portable_path("test.mtf", &mut string_table)
        .expect("test path fits");
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut span_builder = ExtendedSpanBuilder::new();
    let lexed = tokenize(
        source,
        source_path,
        TokenizerEntryMode::for_source_file_kind(SourceFileKind::MothTemplate)
            .expect("Moth template should tokenize"),
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("Moth template body should tokenize");
    let owner = SourceTokenOwner::new(lexed.tokens);
    let failure = match prepare_moth_template_file(
        owner,
        source_path,
        lexed.path_syntax,
        &style_directives,
        &mut string_table,
        &mut path_fork,
    ) {
        Ok(_) => panic!("fixture should be rejected during template preparation"),
        Err(failure) => failure,
    };
    let FileFrontendPrepareFailure::Diagnosed(error) = failure else {
        panic!("expected a typed diagnostic, found {failure:?}");
    };
    diagnostic_view_for_test(error.diagnostic)
}

#[test]
fn template_head_export_operand_is_not_a_structural_reference() {
    // A `.mtf` template head owns its directive rejection; the export operand row must not
    // become a Stage 0 provider, content or ordering fact before that owner reports.
    let (output, _string_table, _span_builder) =
        prepare_directly("[: [$export @missing symbol: body] ]");
    assert!(
        output.qualified_references.is_empty(),
        "an export operand must not become a qualified occurrence"
    );
    assert!(
        output.structural_file_references.references().is_empty(),
        "an export operand must not become a structural file reference"
    );
}

#[test]
fn template_head_export_operand_only_leaves_trailing_classification_ordinary() {
    // Only the immediate route operand is directive-owned. The trailing `@app.js one` keeps the
    // ordinary qualified-selection shape instead of being swallowed with a malformed directive
    // run.
    let source = "[: [$export @forms @app.js one: body] ]";
    let (output, string_table, _span_builder) = prepare_directly(source);
    assert_eq!(output.qualified_references.len(), 1);
    let occurrence = &output.qualified_references[0];
    assert_eq!(
        occurrence.dependency.span,
        source_span_for(source, "@app.js", 0)
    );
    assert_eq!(string_table.resolve(occurrence.selected), "one");
    assert!(output.structural_file_references.references().is_empty());

    // A trailing bare path with no following symbol keeps the ordinary file-value class.
    let source = "[: [$export @forms @asset.png: body] ]";
    let (output, _string_table, _span_builder) = prepare_directly(source);
    assert!(output.qualified_references.is_empty());
    let references = output.structural_file_references.references();
    assert_eq!(references.len(), 1);
    assert_eq!(
        references[0].class,
        crate::compiler_frontend::paths::file_references::PreparedFileReferenceClass::ResourceFile
    );
    assert_eq!(references[0].span, source_span_for(source, "@asset.png", 0));
}

#[test]
fn canonical_source_keeps_preparing_path_table_separate_until_preparation() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_path = path_fork
        .try_intern_portable_path("invalid-lifecycle.mtf", &mut string_table)
        .expect("test path fits");
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut span_builder = ExtendedSpanBuilder::new();
    let lexed = tokenize(
        "# Heading",
        source_path,
        TokenizerEntryMode::for_source_file_kind(SourceFileKind::MothTemplate)
            .expect("Moth template should have a tokenizer entry mode"),
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("test Moth template should tokenize");
    let owner = SourceTokenOwner::new(lexed.tokens);
    assert!(
        owner.tokens_ref().path_syntax_table().is_err(),
        "lexer output keeps the preparing path table separate from immutable source tokens"
    );
    let output = prepare_moth_template_file(
        owner,
        source_path,
        lexed.path_syntax,
        &style_directives,
        &mut string_table,
        &mut path_fork,
    )
    .expect("preparation should publish the canonical source owner");
    assert_eq!(output.file_id, SourceId::COMPILATION_ROOT);
}

fn prepare_via_pipeline(source: &str) -> SourcePreparationDelta {
    let mut source_files = SourceDatabase::empty();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let entry_file_path = PathBuf::from("src/@entry.moth");
    let options = HeaderParseOptions::default();
    let input_path = PathBuf::from("src/intro.mtf");
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_id = source_files
        .insert(
            input_path.clone(),
            SourceKind::Compiler(SourceFileKind::MothTemplate),
            &entry_file_path,
            None,
            &mut string_table,
        )
        .expect("test Moth template source identity should register");
    let input = FrontendFilePrepareInput {
        source: FrontendFilePrepareSource::MothTemplate {
            source_code: source,
        },
        source_id,
        span_builder: ExtendedSpanBuilder::new(),
        const_template_offset: 0,
        runtime_fragment_offset: 0,
    };
    let context = FrontendFilePrepareContext {
        source_files: &source_files,
        style_directives: &style_directives,
        options: &options,
    };

    CompilerFrontend::prepare_file_frontend_local(
        &context,
        input,
        &mut string_table,
        &mut path_fork,
    )
}

fn ast_from_moth_template_source(source: &str) -> (Ast, StringTable, PathInternerFork) {
    let style_directives = StyleDirectiveRegistry::built_ins();
    let external_package_registry = Arc::new(ExternalPackageRegistry::new());
    let input_path = PathBuf::from("src/intro.mtf");
    let source_root = input_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let source_file_kinds = SourceFileKindRegistry::new();
    let project_path_resolver = ProjectPathResolver::new_with_module_roots(
        source_root.clone(),
        source_root,
        PreparedSourcePackageRoots::default(),
        &source_file_kinds,
        ModuleRootTable::empty(),
    );
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    // One-row inventory, same constructor as the standalone Moth template service: authored
    // kind is registered here so preparation stamps `file_id` and binding applies template scope.
    let registration_index = SourceRegistrationIndex::from_rows(std::iter::once((
        input_path.as_path(),
        SourceKind::Compiler(SourceFileKind::MothTemplate),
    )));
    let source_files = SourceDatabase::from_registration_index_sorted_by_logical_path(
        &registration_index,
        &input_path,
        Some(&project_path_resolver),
        &mut string_table,
    )
    .expect("Moth template source identity should register");
    let entry_file_id = source_files
        .get_by_canonical_path(&input_path)
        .map(|identity| identity.id)
        .expect("standalone Moth template source identity was not registered");
    let options = HeaderParseOptions {
        selected_file: Some((entry_file_id, FileRole::ActiveEntryRoot)),
        ..Default::default()
    };
    let context = FrontendFilePrepareContext {
        source_files: &source_files,
        style_directives: &style_directives,
        options: &options,
    };
    let input = FrontendFilePrepareInput {
        source: FrontendFilePrepareSource::MothTemplate {
            source_code: source,
        },
        source_id: entry_file_id,
        span_builder: ExtendedSpanBuilder::new(),
        const_template_offset: 0,
        runtime_fragment_offset: 0,
    };
    let SourcePreparationDelta { result, .. } = CompilerFrontend::prepare_file_frontend_local(
        &context,
        input,
        &mut string_table,
        &mut path_fork,
    );
    let mut prepared_file = result.expect("Moth template source should prepare");
    assert_eq!(
        prepared_file.file_id, entry_file_id,
        "registered Moth template source should stamp its source identity"
    );
    prepared_file
        .freeze_path_syntax(&string_table, &mut path_fork)
        .expect("single-file Moth template output should satisfy the prepared-file invariant gate");

    let prepared_syntax = prepare_header_syntax(
        &mut [prepared_file],
        &mut string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut path_fork,
    )
    .expect("Moth template header syntax should prepare");
    let headers = bind_module_headers(
        prepared_syntax,
        &external_package_registry,
        ExternalImportSourceResolutions::default(),
        &SourceProviderDependencySet::default(),
        Some(&project_path_resolver),
        &source_files,
        &mut string_table,
        &mut path_fork,
    )
    .expect("Moth template headers should bind");
    let sorted_headers = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("headers should sort");
    let entry_dir = path_fork
        .try_intern_portable_path("src/@entry.moth", &mut string_table)
        .expect("test path fits");

    let ast = Ast::new(
        AstBuildInput {
            headers: sorted_headers.headers,
            source_token_owners: sorted_headers.source_token_owners,
            module_symbols: sorted_headers.module_symbols,
            binding_environment: sorted_headers.binding_environment,
            top_level_const_fragments: sorted_headers.top_level_const_fragments,
            recovery_policy: AstRecoveryPolicy::configured_defaults(),
            source_build_config_contract_names: Arc::new(Default::default()),
        },
        AstBuildContext {
            synthesizes_entry_start: true,
            external_package_registry: Arc::clone(&external_package_registry),
            style_directives: &style_directives,
            string_table: &mut string_table,
            path_fork: &mut path_fork,
            entry_dir,
            file_value_resolution: None,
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
    )
    .expect("Moth template content constant should build through AST")
    .ast;
    (ast, string_table, path_fork)
}

/// One official Core prelude provider that exports nothing.
fn empty_core_prelude_interface(package_prefix: &str) -> PublicSemanticInterface {
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::source_package(PackageOrigin::Core, package_prefix),
        format!("{package_prefix}/@package.moth"),
        ModuleRootRole::Support,
    );
    PublicSemanticInterface {
        module_origin,
        export_bindings: Vec::new(),
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: Vec::new(),
        reusable_evidence: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    }
}

/// One completed provider interface publishing one leaf at the root and under a nested route.
///
/// WHY: the prelude's root-only rule must be observable when the same provider also publishes a
///      nested binding for the same leaf, not only when the leaf exists exclusively on a route.
fn core_prelude_interface_with_root_and_nested_constant(
    package_prefix: &str,
    constant_name: &str,
    root_text: &str,
    nested_text: &str,
    nested_route: PublicExportRoute,
) -> PublicSemanticInterface {
    let mut interface = constant_core_prelude_interface(
        package_prefix,
        constant_name,
        root_text,
        PublicExportRoute::ROOT,
    );
    let nested_origin = OriginDeclarationId::Constant(OriginConstantId::new(
        interface.module_origin.clone(),
        format!("{constant_name}__nested_route"),
    ));
    interface.export_bindings.push(ExportBinding::new(
        interface.module_origin.clone(),
        nested_route,
        constant_name.to_owned(),
        nested_origin.clone(),
    ));
    interface.declarations.push(PublicDeclarationRecord {
        origin: nested_origin,
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Constant(PublicConstantSemantics {
            type_identity: CanonicalTypeIdentity::string(),
            folded_value: PublicFoldedValue::String(OwnedFoldedString::Text(
                nested_text.to_owned(),
            )),
            template_sites: Vec::new(),
        }),
    });
    interface
}

/// One completed provider interface exporting a single public compile-time string constant.
///
/// WHY: the prelude merge reads constant declarations only, so provider-lane tests need the same
///      export-binding and declaration pair production publishes without compiling a package.
fn constant_core_prelude_interface(
    package_prefix: &str,
    constant_name: &str,
    folded_text: &str,
    route: PublicExportRoute,
) -> PublicSemanticInterface {
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::source_package(PackageOrigin::Core, package_prefix),
        format!("{package_prefix}/@package.moth"),
        ModuleRootRole::Support,
    );
    let constant_origin = OriginDeclarationId::Constant(OriginConstantId::new(
        module_origin.clone(),
        constant_name.to_owned(),
    ));
    PublicSemanticInterface {
        module_origin: module_origin.clone(),
        export_bindings: vec![ExportBinding::new(
            module_origin,
            route,
            constant_name.to_owned(),
            constant_origin.clone(),
        )],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![PublicDeclarationRecord {
            origin: constant_origin,
            synthetic_interface_provenance: Default::default(),
            semantics: PublicDeclarationSemantics::Constant(PublicConstantSemantics {
                type_identity: CanonicalTypeIdentity::string(),
                folded_value: PublicFoldedValue::String(OwnedFoldedString::Text(
                    folded_text.to_owned(),
                )),
                template_sites: Vec::new(),
            }),
        }],
        reusable_evidence: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    }
}

/// Build the fixed template-prelude input set for a fixture with no package provider headers.
///
/// WHY: production always supplies every official Core prelude package, so a fixture provider set
///      that silently supplied only `@core/html` would stop exercising the merged prelude.
fn standard_template_prelude_dependencies<'a>(
    html: &'a PublicSemanticInterface,
    css: &'a PublicSemanticInterface,
) -> SourceProviderDependencySet<'a> {
    SourceProviderDependencySet::new(vec![
        SourceProviderDependency {
            kind: ProviderDependencyKind::TemplatePrelude {
                package_prefix: "core/html",
            },
            interface: html,
        },
        SourceProviderDependency {
            kind: ProviderDependencyKind::TemplatePrelude {
                package_prefix: "core/css",
            },
            interface: css,
        },
    ])
    .expect("both standard template prelude providers should register")
}

/// Header-binding outcome for one fixture preparation.
///
/// WHAT: keeps the ordinary frozen-diagnostic lane beside the infrastructure lane that malformed
///       provider input and cross-package prelude name collisions produce.
#[derive(Debug)]
enum FixtureHeaderBindingFailure {
    Diagnosed(DiagnosticDraft, StringTable),
    Infrastructure(Box<InfrastructureErrors>),
}

struct MothTemplateScopeFixture {
    _temp_dir: TempDir,
    project_root: PathBuf,
    html_root_file: PathBuf,
    css_root_file: PathBuf,
    entry_file_path: PathBuf,
    project_path_resolver: ProjectPathResolver,
    source_files: Arc<SourceDatabase>,
    base_string_table: StringTable,
    external_package_registry: ExternalPackageRegistry,
}

impl MothTemplateScopeFixture {
    fn new(files: &[(&str, &str)]) -> Self {
        let temp_dir = tempfile::tempdir().expect("test project root should be created");
        let project_root = temp_dir.path().join("project");
        let entry_root = project_root.join("src");
        let html_root = temp_dir.path().join("html_package");
        let css_root = temp_dir.path().join("css_package");

        fs::create_dir_all(&entry_root).expect("entry root should be created");
        fs::create_dir_all(&html_root).expect("HTML source-backed package should be created");
        fs::create_dir_all(&css_root).expect("CSS source-backed package should be created");
        let project_root =
            fs::canonicalize(project_root).expect("project root should canonicalize");
        let entry_root = fs::canonicalize(entry_root).expect("entry root should canonicalize");
        let html_root = fs::canonicalize(html_root).expect("HTML root should canonicalize");
        let css_root = fs::canonicalize(css_root).expect("CSS root should canonicalize");
        let html_root_file = html_root.join("@package.moth");
        let css_root_file = css_root.join("@package.moth");

        // The miniature `@core/html` root deliberately includes non-constant exports so the
        // Moth template implicit scope proves it is filtering by source declaration kind.
        fs::write(
            &html_root_file,
            r#"$export
p #String = [$html:<p style="[$slot style]">[$slot]</p>]
$export
collision #= "html"
$export
html_defaults #= HtmlDefaults(color = "green")
$export @forms
nested_html #= "nested"
$export
HtmlDefaults = | color String |
$export
render_html {  -> String:
    return "runtime"
}
"#,
        )
        .expect("HTML source-backed package root should be written");

        // The miniature `@core/css` root mirrors the official package: exported slot
        // contributions plus a private constant, a runtime value and a type export that must
        // all stay outside the flat prelude.
        fs::write(
            &css_root_file,
            r#"$export
center #String = [$in style:text-align: center;]
$export
css_runtime {  -> String:
    return "runtime"
}
$export
CssToken = | color String |
css_private #= "private"
"#,
        )
        .expect("CSS source-backed package root should be written");

        let mut canonical_files = vec![html_root_file.clone(), css_root_file.clone()];
        for (relative_path, source) in files {
            let path = project_root.join(relative_path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("source parent should be created");
            }
            fs::write(&path, source).expect("source file should be written");
            canonical_files.push(fs::canonicalize(path).expect("source path should canonicalize"));
        }

        let mut source_packages = SourcePackageRegistry::new();
        source_packages
            .register_filesystem_root("core/html", html_root.clone(), PackageOrigin::Core)
            .expect("test Core HTML source root should register");
        source_packages
            .register_filesystem_root("core/css", css_root.clone(), PackageOrigin::Core)
            .expect("test Core CSS source root should register");

        let source_file_kinds = SourceFileKindRegistry::new();

        let module_roots = prepared_module_roots(&entry_root, &canonical_files);
        let mut prep_string_table = StringTable::new();
        let project_path_resolver = ProjectPathResolver::new_with_module_roots(
            project_root.clone(),
            entry_root.clone(),
            crate::build_system::create_project_modules::source_package_discovery::
                build_source_package_boundary_indexes(
                    &source_packages,
                    None,
                    &source_file_kinds,
                    &crate::builder_surface::external_import_providers::registry::
                        ExternalImportProviderRegistry::default(),
                    &mut prep_string_table,
                )
                .expect("test source package boundary indexes should build")
                .prepared_source_package_roots(),
            &source_file_kinds,
            module_roots,
        );

        let mut string_table = StringTable::new();
        let entry_file_path = entry_root.join("@entry.moth");
        let source_files = SourceDatabase::build(
            canonical_files.iter(),
            &entry_file_path,
            Some(&project_path_resolver),
            &mut string_table,
        )
        .expect("source file identities should build");

        Self {
            _temp_dir: temp_dir,
            project_root,
            html_root_file,
            css_root_file,
            entry_file_path,
            project_path_resolver,
            source_files: Arc::new(source_files),
            base_string_table: string_table,
            external_package_registry: ExternalPackageRegistry::new(),
        }
    }

    fn register_prelude_type_symbol(&mut self, name: &'static str) {
        self.external_package_registry
            .register_prelude_symbol(
                name,
                crate::compiler_frontend::external_packages::ExternalSymbolId::Type(
                    crate::compiler_frontend::external_packages::ExternalTypeId(10_000),
                ),
            )
            .expect("test prelude symbol should register");
    }

    fn compile_moth_template_ast(
        &self,
        moth_template_relative_path: &str,
        prepared_relative_paths: &[&str],
    ) -> Result<(Ast, StringTable, PathInternerFork), PreparedFailure> {
        let (ast, string_table, path_fork) = self.compile_module_ast(prepared_relative_paths)?;

        self.assert_ast_contains_moth_template_content(
            &ast,
            &string_table,
            moth_template_relative_path,
        );

        Ok((ast, string_table, path_fork))
    }
    fn compile_moth_template_ast_with_providers(
        &self,
        moth_template_relative_path: &str,
        prepared_relative_paths: &[&str],
        source_provider_dependencies: &SourceProviderDependencySet<'_>,
    ) -> Result<(Ast, StringTable, PathInternerFork), PreparedFailure> {
        let (ast, string_table, path_fork) = self.compile_module_ast_with_providers(
            prepared_relative_paths,
            source_provider_dependencies,
        )?;

        self.assert_ast_contains_moth_template_content(
            &ast,
            &string_table,
            moth_template_relative_path,
        );

        Ok((ast, string_table, path_fork))
    }
    fn compile_module_ast(
        &self,
        prepared_relative_paths: &[&str],
    ) -> Result<(Ast, StringTable, PathInternerFork), PreparedFailure> {
        let html_interface = empty_core_prelude_interface("core/html");
        let css_interface = empty_core_prelude_interface("core/css");
        let provider_dependencies =
            standard_template_prelude_dependencies(&html_interface, &css_interface);
        self.compile_module_ast_with_providers(prepared_relative_paths, &provider_dependencies)
    }

    fn compile_module_ast_with_providers(
        &self,
        prepared_relative_paths: &[&str],
        source_provider_dependencies: &SourceProviderDependencySet<'_>,
    ) -> Result<(Ast, StringTable, PathInternerFork), PreparedFailure> {
        let mut path_fork = self.source_files.fork_path_interner();
        let (headers, mut string_table) = self
            .prepare_and_bind_headers_with_providers_with_table(
                prepared_relative_paths,
                source_provider_dependencies,
                &mut path_fork,
            )
            .map_err(|failure| match failure {
                FixtureHeaderBindingFailure::Diagnosed(diagnostic, string_table) => {
                    Self::capture_ast_diagnostic(diagnostic, string_table, &path_fork)
                }
                FixtureHeaderBindingFailure::Infrastructure(errors) => {
                    PreparedFailure::Infrastructure(errors)
                }
            })?;
        let sorted_headers = resolve_module_dependencies(
            headers,
            &ContentSourceTargets::empty(),
            &mut string_table,
            &mut path_fork,
        )?;
        let entry_dir = path_fork
            .try_intern_filesystem_path(&self.entry_file_path, &mut string_table)
            .expect("test path should be UTF-8");
        let style_directives = StyleDirectiveRegistry::built_ins();
        let external_package_registry = Arc::new(self.external_package_registry.clone());
        // Production installs shared value services for every module. The fixture keeps no Stage 0
        // file facts, but qualified primaries still need the binding-owned target map.
        let qualified_reference_targets = Arc::clone(
            &sorted_headers
                .binding_environment
                .qualified_reference_targets,
        );
        let file_value_resolution = (!qualified_reference_targets.is_empty()).then(|| {
            Rc::new(FileValueResolutionServices {
                stage0_resolution_facts: None,
                module_resources: Rc::new(RefCell::new(ModuleResourceTable::new())),
                qualified_reference_targets,
                module_origin: None,
                public_source_trait_origins: Arc::default(),
                frozen_identity_handle: FrozenIdentityHandle::new(),
            })
        });

        Ast::new(
            AstBuildInput {
                source_token_owners: sorted_headers.source_token_owners,
                headers: sorted_headers.headers,
                module_symbols: sorted_headers.module_symbols,
                binding_environment: sorted_headers.binding_environment,
                top_level_const_fragments: sorted_headers.top_level_const_fragments,
                recovery_policy: AstRecoveryPolicy::configured_defaults(),
                source_build_config_contract_names: Arc::new(Default::default()),
            },
            AstBuildContext {
                synthesizes_entry_start: true,
                external_package_registry: Arc::clone(&external_package_registry),
                style_directives: &style_directives,
                string_table: &mut string_table,
                path_fork: &mut path_fork,
                entry_dir,
                file_value_resolution,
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
                timing_metric_family:
                    crate::compiler_frontend::ast::AstTimingMetricFamily::Frontend,
            },
        )
        .map(|build_result| (build_result.ast, string_table, path_fork))
    }

    fn assert_ast_contains_moth_template_content(
        &self,
        ast: &Ast,
        string_table: &StringTable,
        moth_template_relative_path: &str,
    ) {
        let _ = (string_table, moth_template_relative_path);
        assert!(
            ast.const_values
                .iter_module_constant_views()
                .any(|row| *row.path != PathId::ROOT),
            "compiled AST should include Moth template content"
        );
    }

    fn prepare_and_bind_headers_for(
        &self,
        prepared_relative_paths: &[&str],
    ) -> Result<
        (
            crate::compiler_frontend::headers::parse_file_headers::BoundModuleHeaders,
            StringTable,
            PathInternerFork,
        ),
        FixtureHeaderBindingFailure,
    > {
        let html_interface = empty_core_prelude_interface("core/html");
        let css_interface = empty_core_prelude_interface("core/css");
        let provider_dependencies =
            standard_template_prelude_dependencies(&html_interface, &css_interface);
        let mut path_fork = self.source_files.fork_path_interner();
        self.prepare_and_bind_headers_with_providers(
            prepared_relative_paths,
            &provider_dependencies,
            &mut path_fork,
        )
        .map(|(headers, string_table)| (headers, string_table, path_fork))
    }

    /// Visible source names bound in one fixture Moth template file.
    ///
    /// WHY: prelude-scope tests assert the exact flat name set, so one accessor keeps the
    ///      template-source lookup and visibility read identical across them.
    fn visible_moth_template_source_names(
        &self,
        moth_template_relative_path: &str,
        prepared_relative_paths: &[&str],
    ) -> BTreeSet<String> {
        let (headers, mut string_table, mut path_fork) = self
            .prepare_and_bind_headers_for(prepared_relative_paths)
            .expect("headers should parse");
        let moth_template_canonical_path =
            self.project_root_path().join(moth_template_relative_path);
        let moth_template_logical_path = self
            .project_path_resolver
            .logical_path_for_canonical_file(&moth_template_canonical_path)
            .expect("Moth template logical path should resolve");
        let moth_template_source = path_fork
            .try_intern_filesystem_path(&moth_template_logical_path, &mut string_table)
            .expect("test path should be UTF-8");
        headers
            .binding_environment
            .visibility_for(&moth_template_source)
            .expect("Moth template visibility should exist")
            .visible_source_names
            .keys()
            .map(|name| string_table.resolve(*name).to_owned())
            .collect()
    }

    fn prepare_and_bind_headers_with_providers(
        &self,
        prepared_relative_paths: &[&str],
        source_provider_dependencies: &SourceProviderDependencySet<'_>,
        path_fork: &mut PathInternerFork,
    ) -> Result<
        (
            crate::compiler_frontend::headers::parse_file_headers::BoundModuleHeaders,
            StringTable,
        ),
        FixtureHeaderBindingFailure,
    > {
        self.prepare_and_bind_headers_with_providers_with_table(
            prepared_relative_paths,
            source_provider_dependencies,
            path_fork,
        )
    }

    fn prepare_and_bind_headers_with_providers_with_table(
        &self,
        prepared_relative_paths: &[&str],
        source_provider_dependencies: &SourceProviderDependencySet<'_>,
        path_fork: &mut PathInternerFork,
    ) -> Result<
        (
            crate::compiler_frontend::headers::parse_file_headers::BoundModuleHeaders,
            StringTable,
        ),
        FixtureHeaderBindingFailure,
    > {
        let style_directives = StyleDirectiveRegistry::built_ins();
        let external_package_registry = Arc::new(self.external_package_registry.clone());
        let mut string_table = self.base_string_table.clone();
        let mut prepared_files = Vec::new();
        let mut span_builders = Vec::new();

        for relative_path in prepared_relative_paths {
            let source_path = self.source_path_for_fixture_path(relative_path);
            let source_code = fs::read_to_string(&source_path).expect("source should be readable");
            let source_id = self
                .source_files
                .get_by_canonical_path(&source_path)
                .expect("fixture source should be registered")
                .id;
            // The fixture prepares several root-named files in one set; select each file's
            // fixture role through the shared single-module mapping.
            let options = crate::compiler_frontend::tests::parse_support::fixture_file_role(
                &source_path,
                &self.entry_file_path,
            )
            .map_or_else(HeaderParseOptions::default, |role| HeaderParseOptions {
                selected_file: Some((source_id, role)),
                ..Default::default()
            });
            let context = FrontendFilePrepareContext {
                source_files: &self.source_files,
                style_directives: &style_directives,
                options: &options,
            };
            let source_kind = source_path
                .extension()
                .and_then(|extension| extension.to_str())
                .and_then(SourceFileKind::from_extension)
                .unwrap_or(SourceFileKind::Moth);

            let mut span_builder = ExtendedSpanBuilder::new();
            let source = match source_kind {
                SourceFileKind::Moth => {
                    let (owner, path_syntax) = CompilerFrontend::tokenize_source(
                        &self.source_files,
                        &style_directives,
                        &source_code,
                        &source_path,
                        TokenizerEntryMode::SourceFile,
                        &mut string_table,
                        path_fork,
                        &mut span_builder,
                    )
                    .map_err(|error| match error {
                        FileFrontendPrepareFailure::Diagnosed(FileFrontendPrepareError {
                            diagnostic,
                            ..
                        }) => {
                            FixtureHeaderBindingFailure::Diagnosed(diagnostic, string_table.clone())
                        }
                        FileFrontendPrepareFailure::Infrastructure(error) => {
                            panic!("fixture tokenization hit infrastructure failure: {error:?}")
                        }
                    })?;
                    FrontendFilePrepareSource::Moth { owner, path_syntax }
                }
                SourceFileKind::MothTemplate => FrontendFilePrepareSource::MothTemplate {
                    source_code: source_code.as_str(),
                },
                SourceFileKind::PlainMarkdown => FrontendFilePrepareSource::PlainMarkdown {
                    source_code: source_code.as_str(),
                },
            };
            let input = FrontendFilePrepareInput {
                source,
                source_id,
                span_builder,
                const_template_offset: 0,
                runtime_fragment_offset: 0,
            };

            let SourcePreparationDelta {
                result,
                span_builder,
                ..
            } = CompilerFrontend::prepare_file_frontend_local(
                &context,
                input,
                &mut string_table,
                path_fork,
            );
            span_builders.push((source_id, span_builder));
            let mut output = result.map_err(|error| match error {
                FileFrontendPrepareFailure::Diagnosed(FileFrontendPrepareError {
                    diagnostic,
                    ..
                }) => FixtureHeaderBindingFailure::Diagnosed(diagnostic, string_table.clone()),
                FileFrontendPrepareFailure::Infrastructure(error) => {
                    panic!("fixture preparation hit infrastructure failure: {error:?}")
                }
            })?;
            output
                .freeze_path_syntax(&string_table, path_fork)
                .expect("fixture prepared output should satisfy the prepared-file invariant gate");
            prepared_files.push(output);
        }

        let prepared_syntax = prepare_header_syntax(
            &mut prepared_files,
            &mut string_table,
            &mut |source, diagnostic| {
                let _ = span_builders
                    .iter_mut()
                    .find(|(id, _)| *id == source)
                    .expect("prepared source retains its original span builder");
                crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(diagnostic, source)
            },
            path_fork,
        )
        .map_err(|failure| match failure {
            HeaderPreparationFailure::Diagnosed(bag) => {
                FixtureHeaderBindingFailure::Diagnosed(
                    first_diagnostic_from_bag(bag),
                    string_table.clone(),
                )
            }
            HeaderPreparationFailure::Infrastructure(error) => {
                panic!("aggregation fixture infrastructure failure: {error:?}")
            }
        })?;
        let headers = bind_module_headers(
            prepared_syntax,
            &external_package_registry,
            ExternalImportSourceResolutions::default(),
            source_provider_dependencies,
            Some(&self.project_path_resolver),
            &self.source_files,
            &mut string_table,
            path_fork,
        )
        .map_err(|failure| match failure {
            HeaderPreparationFailure::Diagnosed(bag) => FixtureHeaderBindingFailure::Diagnosed(
                first_diagnostic_from_bag(bag),
                string_table.clone(),
            ),
            HeaderPreparationFailure::Infrastructure(errors) => {
                FixtureHeaderBindingFailure::Infrastructure(errors)
            }
        })?;

        Ok((headers, string_table))
    }

    fn compile_moth_template_ast_ok(
        &self,
        moth_template_relative_path: &str,
        prepared_relative_paths: &[&str],
    ) -> (Ast, StringTable, PathInternerFork) {
        self.compile_moth_template_ast(moth_template_relative_path, prepared_relative_paths)
            .expect("Moth template fixture should compile")
    }

    fn compile_moth_template_diagnostic(
        self,
        moth_template_relative_path: &str,
        prepared_relative_paths: &[&str],
    ) -> CompilationResult<()> {
        let result =
            self.compile_moth_template_ast(moth_template_relative_path, prepared_relative_paths);
        let source_files = self.source_files;
        match result {
            Ok(_) => panic!("Moth template fixture should fail"),
            Err(failure) => Self::freeze_ast_failure(failure, source_files),
        }
    }

    fn compile_moth_template_diagnostic_with_providers(
        self,
        moth_template_relative_path: &str,
        prepared_relative_paths: &[&str],
        source_provider_dependencies: &SourceProviderDependencySet<'_>,
    ) -> CompilationResult<()> {
        let result = self.compile_moth_template_ast_with_providers(
            moth_template_relative_path,
            prepared_relative_paths,
            source_provider_dependencies,
        );
        let source_files = self.source_files;
        match result {
            Ok(_) => panic!("Moth template fixture should fail"),
            Err(failure) => Self::freeze_ast_failure(failure, source_files),
        }
    }

    fn capture_ast_diagnostic(
        diagnostic: DiagnosticDraft,
        string_table: StringTable,
        path_fork: &PathInternerFork,
    ) -> PreparedFailure {
        PreparedFailure::Diagnosed(PreparedDiagnosticBatch::capture_from_bag(
            DiagnosticBag::from(diagnostic),
            string_table,
            None,
            Some(Arc::new(path_fork.snapshot_table())),
        ))
    }

    fn freeze_ast_failure(
        failure: PreparedFailure,
        source_files: Arc<SourceDatabase>,
    ) -> CompilationResult<()> {
        let mut accumulator = BoundaryAccumulator::new();
        match failure {
            PreparedFailure::Diagnosed(batch) => {
                accumulator.append_prepared(batch, Some((source_files, None)));
            }
            PreparedFailure::Infrastructure(errors) => {
                accumulator.append_infrastructure(errors);
            }
        }
        accumulator
            .finish(InstallMode::Frozen)
            .map(CompilationOutcome::Diagnosed)
    }

    fn project_root_path(&self) -> &Path {
        &self.project_root
    }

    fn source_path_for_fixture_path(&self, relative_path: &str) -> PathBuf {
        if relative_path == "@core/html/@package.moth" {
            return self.html_root_file.clone();
        }
        if relative_path == "@core/css/@package.moth" {
            return self.css_root_file.clone();
        }

        self.project_root_path().join(relative_path)
    }
}

fn prepared_module_roots(entry_root: &Path, files: &[PathBuf]) -> ModuleRootTable {
    let mut roots_by_directory = BTreeMap::<PathBuf, PathBuf>::new();

    for file in files {
        if !file.starts_with(entry_root) {
            continue;
        }

        let Some(file_name) = file.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !file_name.starts_with('@')
            || file.extension().and_then(|ext| ext.to_str()) != Some("moth")
        {
            continue;
        }

        let directory = file
            .parent()
            .expect("fixture source file should have a parent")
            .to_path_buf();
        roots_by_directory.insert(directory, file.clone());
    }

    let records = roots_by_directory
        .into_iter()
        .map(|(directory, root_file)| ModuleRootRecord::new(directory, root_file))
        .collect();

    ModuleRootTable::from_records(records)
}

fn first_diagnostic_from_bag(bag: DiagnosticBag) -> DiagnosticDraft {
    bag.into_diagnostics()
        .into_iter()
        .next()
        .expect("diagnostic bag should contain an error")
}

fn assert_ast_failure_diagnostic<'a>(
    failure: &'a CompilationResult<()>,
    expected_code: &str,
    expected_reason_key: Option<&str>,
) -> DiagnosticView<'a> {
    let Ok(CompilationOutcome::Diagnosed(reports)) = failure else {
        panic!("expected diagnosed Moth template result, got {failure:?}");
    };
    let diagnostic = reports
        .iter_severity(crate::compiler_frontend::compiler_messages::DiagnosticSeverity::Error)
        .next()
        .expect("Moth template result should contain an error diagnostic")
        .1;
    assert_eq!(diagnostic.descriptor().code, expected_code);
    assert_eq!(diagnostic.reason_key(), expected_reason_key);
    diagnostic
}

fn prepare_moth_source(
    source: &str,
    file_path: &Path,
    entry_file_path: &Path,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> (FileFrontendPrepareOutput, ExtendedSpanBuilder) {
    let source_path = path_fork
        .try_intern_filesystem_path(file_path, string_table)
        .expect("test path should be UTF-8");
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut span_builder = ExtendedSpanBuilder::new();
    let lexed = tokenize(
        source,
        source_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        string_table,
        path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("Moth source should tokenize");
    let owner = SourceTokenOwner::new(lexed.tokens);
    let options = crate::compiler_frontend::tests::parse_support::fixture_file_role(
        file_path,
        entry_file_path,
    )
    .map_or_else(HeaderParseOptions::default, |role| HeaderParseOptions {
        selected_file: Some((SourceId::COMPILATION_ROOT, role)),
        ..Default::default()
    });
    let output = prepare_file_from_tokens(
        owner,
        source_path,
        lexed.path_syntax,
        &options,
        string_table,
        0,
        0,
        &mut span_builder,
        path_fork,
    )
    .expect("Moth header preparation should succeed");
    (output, span_builder)
}
fn content_header(
    output: &FileFrontendPrepareOutput,
) -> &crate::compiler_frontend::headers::types::Header {
    assert_eq!(output.headers.len(), 1);
    &output.headers[0]
}

fn content_constant(
    output: &FileFrontendPrepareOutput,
) -> &crate::compiler_frontend::declaration_syntax::declaration_shell::DeclarationSyntax {
    let HeaderKind::Constant { declaration, .. } = &content_header(output).kind else {
        panic!("Moth template should produce a constant header");
    };
    declaration
}

fn retained_body_tokens<'a>(output: &'a FileFrontendPrepareOutput) -> TokenCursor<'a> {
    let header = content_header(output);
    output
        .source_token_stream
        .as_ref()
        .expect("Moth template should retain its canonical source owner")
        .cursor(header.tokens)
        .expect("retained body range should resolve")
}

fn first_body_token_with_tag<'a>(
    output: &'a FileFrontendPrepareOutput,
    tag: TokenTag,
) -> Option<TokenRef<'a>> {
    let mut cursor = retained_body_tokens(output);
    while let Some(token) = cursor.advance() {
        if token.tag() == tag {
            return Some(token);
        }
        if token.is_eof() {
            break;
        }
    }
    None
}

fn body_has_tag(output: &FileFrontendPrepareOutput, tag: TokenTag) -> bool {
    first_body_token_with_tag(output, tag).is_some()
}

fn body_has_string(
    output: &FileFrontendPrepareOutput,
    string_table: &StringTable,
    expected: &str,
) -> bool {
    let mut cursor = retained_body_tokens(output);
    while let Some(token) = cursor.advance() {
        if token.tag() == TokenTag::STRING_SLICE_LITERAL
            && token
                .string_id()
                .is_some_and(|id| string_table.resolve(id) == expected)
        {
            return true;
        }
        if token.is_eof() {
            break;
        }
    }
    false
}

/// Fold one module constant identified by its final path component.
///
/// WHAT: resolves a named declaration through the same path fork domain that produced the AST
/// rows, instead of relying on row ordering.
fn folded_module_constant_value(
    ast: &Ast,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
    name: &str,
) -> Option<String> {
    let value_id = ast
        .const_values
        .iter_module_constant_views()
        .find(|row| {
            path_fork
                .try_component(*row.path)
                .is_some_and(|component| string_table.resolve(component) == name)
        })
        .map(|row| row.id)?;
    let value = ast.const_values.string_value(value_id)?;
    Some(string_table.resolve(value).to_owned())
}

fn folded_content_value(
    ast: &Ast,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> String {
    folded_module_constant_value(ast, string_table, path_fork, "content")
        .expect("Moth template content constant should fold to a string")
}

fn folded_content_contains(
    ast: &Ast,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
    expected: &str,
) {
    let content = folded_content_value(ast, string_table, path_fork);
    assert!(
        content.contains(expected),
        "folded content should contain {expected:?}, got {content:?}"
    );
}

fn folded_constant_value(
    ast: &Ast,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
    name: &str,
) -> String {
    folded_module_constant_value(ast, string_table, path_fork, name)
        .unwrap_or_else(|| panic!("module constant {name} should fold to a string"))
}

#[test]
fn moth_template_preparation_produces_private_content_constant() {
    let (output, string_table, _span_builder) = prepare_directly("# Heading");
    let header = content_header(&output);
    let declaration = content_constant(&output);
    assert_eq!(
        declaration.span, None,
        "the generated content declaration should not claim an authored source span"
    );
    assert!(
        declaration.initializer_range.is_none(),
        "Moth template declaration shells must not retain body token vectors"
    );
    assert!(
        matches!(
            header.synthetic_content_payload,
            Some(SyntheticContentPayload::MothTemplate {
                markdown_directive: _
            })
        ),
        "Moth template header should retain compact directive payload"
    );
    assert!(
        !header.tokens.is_empty(),
        "non-empty body should retain a body range"
    );

    assert_eq!(output.file_role, FileRole::Normal);
    assert!(output.file_dependency_clauses.is_empty());
    assert!(output.top_level_const_fragments.is_empty());
    let source_owner = output
        .source_token_stream
        .as_ref()
        .expect("prepared Moth template source retains its token owner");
    assert_ne!(output.source_file, PathId::ROOT);
    assert_ne!(header.declaration_path, PathId::ROOT);
    assert_eq!(source_owner.source(), output.file_id);
    assert_eq!(declaration.binding_mode, BindingMode::CompileTimeConstant);
    let ParsedTypeRef::Named { name, span, .. } = &declaration.type_annotation else {
        panic!("expected the predefined String alias annotation");
    };
    assert_eq!(string_table.resolve(*name), "String");
    assert_eq!(*span, declaration.span);
}
#[test]
fn simple_markdown_body_uses_original_body_token_span() {
    let source = "# Heading";
    let (output, string_table, span_builder) = prepare_directly(source);
    let body_token = first_body_token_with_tag(&output, TokenTag::STRING_SLICE_LITERAL)
        .expect("body text should be preserved as a string literal token");
    let body_range = body_token
        .span()
        .resolve_with(span_builder.resolver_for(SourceId::COMPILATION_ROOT));
    assert!(
        body_range.end() > body_range.start(),
        "body token should retain a resolved span"
    );
    assert_eq!(
        body_token.string_id().map(|id| string_table.resolve(id)),
        Some("# Heading")
    );
}
#[test]
fn nested_templates_remain_structural_inside_retained_body_range() {
    let source = "before [:inner] after";
    let (output, _string_table, span_builder) = prepare_directly(source);
    let mut cursor = retained_body_tokens(&output);
    let mut template_head_count = 0;
    let mut nested_span = None;
    while let Some(token) = cursor.advance() {
        if token.tag() == TokenTag::TEMPLATE_HEAD {
            template_head_count += 1;
            nested_span = Some(
                token
                    .span()
                    .resolve_with(span_builder.resolver_for(SourceId::COMPILATION_ROOT)),
            );
        }
        if token.is_eof() {
            break;
        }
    }
    assert_eq!(template_head_count, 1);
    let nested_range = nested_span.expect("nested template opener should be present");
    assert!(
        nested_range.start() > 0,
        "nested template opener should keep its original body position"
    );
}
#[test]
fn simple_markdown_body_folds_like_markdown_template() {
    let (ast, string_table, path_fork) = ast_from_moth_template_source("# Heading");

    assert_eq!(
        folded_content_value(&ast, &string_table, &path_fork),
        "<h1>Heading</h1>"
    );
}

#[test]
fn nested_moth_template_defaults_to_markdown_formatting() {
    let (ast, string_table, path_fork) = ast_from_moth_template_source("[:# Nested]");

    assert_eq!(
        folded_content_value(&ast, &string_table, &path_fork),
        "<h1>Nested</h1>"
    );
}

#[test]
fn explicit_nested_raw_directive_overrides_moth_template_markdown_default() {
    let (ast, string_table, path_fork) = ast_from_moth_template_source("[$raw:# Nested]");

    assert_eq!(
        folded_content_value(&ast, &string_table, &path_fork),
        "# Nested"
    );
}

#[test]
fn explicit_nested_non_formatter_directive_overrides_moth_template_markdown_default() {
    let (ast, string_table, path_fork) = ast_from_moth_template_source("[$fresh:# Nested]");

    assert_eq!(
        folded_content_value(&ast, &string_table, &path_fork),
        "# Nested"
    );
}

#[test]
fn moth_template_compile_time_if_folds_inside_content_constant() {
    let (ast, string_table, path_fork) = ast_from_moth_template_source("[if true: visible]");

    folded_content_contains(&ast, &string_table, &path_fork, "visible");
}

#[test]
fn moth_template_compile_time_collection_loop_folds_inside_content_constant() {
    let (ast, string_table, path_fork) =
        ast_from_moth_template_source(r#"[loop ["one", "two"] |item|: [item] ]"#);

    let content = folded_content_value(&ast, &string_table, &path_fork);
    assert!(
        content.contains("one") && content.contains("two"),
        "folded loop content should contain both collection items, got {content:?}"
    );
}
#[test]
fn empty_moth_template_body_retains_empty_body_range_and_directive_payload() {
    let (output, string_table, _span_builder) = prepare_directly("");
    let header = content_header(&output);
    let declaration = content_constant(&output);

    assert!(header.tokens.is_empty());
    assert!(declaration.initializer_range.is_none());
    let Some(SyntheticContentPayload::MothTemplate { markdown_directive }) =
        header.synthetic_content_payload
    else {
        panic!("expected Moth template payload");
    };
    assert_eq!(string_table.resolve(markdown_directive), "md");
}

#[test]
fn backslash_remains_body_text_inside_markdown_initializer() {
    let (output, string_table, _span_builder) = prepare_directly(r"before \n after");
    assert!(body_has_string(&output, &string_table, r"before \n after"));
}

#[test]
fn unescaped_outer_close_diagnostic_flows_through_pipeline_preparation() {
    let SourcePreparationDelta {
        result: Err(error),
        span_builder: _span_builder,
        ..
    } = prepare_via_pipeline("]")
    else {
        panic!("unescaped implicit Moth template close should fail during preparation");
    };
    let FileFrontendPrepareFailure::Diagnosed(FileFrontendPrepareError {
        warnings,
        diagnostic,
        ..
    }) = error
    else {
        panic!("unescaped template close must be a source diagnostic");
    };

    assert!(warnings.as_slice().is_empty());
    let diagnostic_bag = diagnostic_view_for_test(diagnostic);
    let diagnostic = diagnostic_bag
        .first()
        .expect("unescaped template-close diagnostic should compact");
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0032");
    assert_eq!(
        diagnostic
            .family_view::<templates::UnescapedImplicitTemplateCloseView>()
            .expect("unescaped template-close family")
            .source_kind,
        SourceFileKind::MothTemplate
    );
}

#[test]
fn double_dash_remains_body_text() {
    let (output, string_table, _span_builder) = prepare_directly("alpha -- still text\nbeta");
    assert!(body_has_string(
        &output,
        &string_table,
        "alpha -- still text\nbeta"
    ));
}

#[test]
fn declaration_like_text_remains_markdown_body_text() {
    let (output, string_table, _span_builder) =
        prepare_directly("@docs/intro\ncontent #String = value");
    let declaration = content_constant(&output);
    assert!(declaration.initializer_references.is_empty());
    assert!(body_has_string(
        &output,
        &string_table,
        "@docs/intro\ncontent #String = value",
    ));
}

#[test]
fn module_root_export_syntax_can_target_moth_template_content() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let root_file_path = PathBuf::from("src/@mod.moth");
    let entry_path = PathBuf::from("src/@entry.moth");

    let (root_output, _span_builder) = prepare_moth_source(
        "$export\n@intro content as intro\n",
        &root_file_path,
        &entry_path,
        &mut string_table,
        &mut path_fork,
    );

    assert_eq!(root_output.file_dependency_clauses.len(), 1);
    assert_eq!(
        root_output.file_dependency_clauses[0].export_mode,
        HeaderExportMode::Public { route: None }
    );
    assert_ne!(
        root_output.file_dependency_clauses[0].dependency.path,
        PathId::ROOT
    );
    let selections = root_output.file_dependency_clauses[0]
        .selections(&root_output.dependency_selections)
        .expect("retained template export selection range should be valid");
    assert_eq!(selections.len(), 1);
    assert_eq!(string_table.resolve(selections[0].source_name), "content");
    assert_eq!(
        selections[0]
            .local_alias
            .as_ref()
            .map(|alias| string_table.resolve(alias.name)),
        Some("intro")
    );
}

#[test]
fn moth_template_body_sees_flat_html_prelude_constants() {
    let fixture = MothTemplateScopeFixture::new(&[("src/intro.mtf", "[p:]")]);
    let (ast, string_table, path_fork) = fixture.compile_moth_template_ast_ok(
        "src/intro.mtf",
        &["@core/html/@package.moth", "src/intro.mtf"],
    );

    folded_content_contains(&ast, &string_table, &path_fork, "<p style=\"\"></p>");
}

#[test]
fn moth_template_note_is_a_discarded_implicit_body_child() {
    // A `.mtf` document is one implicit parent template body, so a top-level note is a valid
    // child there even though the same spelling is rejected in `.moth` source.
    let fixture = MothTemplateScopeFixture::new(&[("src/intro.mtf", "[$note: hidden]visible")]);
    let (ast, string_table, path_fork) = fixture.compile_moth_template_ast_ok(
        "src/intro.mtf",
        &["@core/html/@package.moth", "src/intro.mtf"],
    );

    let content = folded_content_value(&ast, &string_table, &path_fork);
    assert!(
        content.contains("visible"),
        "the implicit body must keep the sibling text, got {content:?}"
    );
    assert!(
        !content.contains("hidden"),
        "the implicit body must discard the note text, got {content:?}"
    );
}

#[test]
fn moth_template_body_sees_flat_html_and_css_prelude_constants() {
    // Both official prelude providers contribute to one `.mtf` body: `p` from `@core/html` and
    // the `center` slot contribution from `@core/css`. The style value must travel through the
    // same ordinary constant materialisation as any imported constant.
    let fixture = MothTemplateScopeFixture::new(&[("src/intro.mtf", "[p, center: Hello]")]);
    let (ast, string_table, path_fork) = fixture.compile_moth_template_ast_ok(
        "src/intro.mtf",
        &[
            "@core/html/@package.moth",
            "@core/css/@package.moth",
            "src/intro.mtf",
        ],
    );

    folded_content_contains(&ast, &string_table, &path_fork, "text-align: center;");
    folded_content_contains(&ast, &string_table, &path_fork, "Hello");
}

#[test]
fn moth_template_header_visibility_contains_html_prelude_constants() {
    let fixture = MothTemplateScopeFixture::new(&[("src/intro.mtf", "[p]")]);
    let names = fixture.visible_moth_template_source_names(
        "src/intro.mtf",
        &["@core/html/@package.moth", "src/intro.mtf"],
    );

    assert!(
        names.contains("p"),
        "Moth template visibility should include the @core/html prelude p; visible names: {names:?}"
    );
}

#[test]
fn moth_template_prelude_excludes_private_runtime_and_type_exports() {
    // The flat prelude merges public compile-time constants only. `@core/css` publishes
    // `center`, while its private constant, runtime function and type export must stay
    // unavailable by bare name just like `@core/html`'s type and runtime exports.
    let fixture = MothTemplateScopeFixture::new(&[("src/intro.mtf", "Prelude exclusion probe")]);
    let names = fixture.visible_moth_template_source_names(
        "src/intro.mtf",
        &[
            "@core/html/@package.moth",
            "@core/css/@package.moth",
            "src/intro.mtf",
        ],
    );

    for present in ["p", "center"] {
        assert!(
            names.contains(present),
            "prelude should include {present}; visible names: {names:?}"
        );
    }
    for excluded in [
        "css_private",
        "css_runtime",
        "CssToken",
        "HtmlDefaults",
        "render_html",
        "nested_html",
    ] {
        assert!(
            !names.contains(excluded),
            "prelude must exclude {excluded}; visible names: {names:?}"
        );
    }
}

#[test]
fn moth_template_body_selects_same_module_helper_constant_explicitly() {
    let fixture = MothTemplateScopeFixture::new(&[
        (
            "src/docs/home_constants.moth",
            "local_label #= \"from helper\"\n",
        ),
        ("src/docs/intro.mtf", "[@home_constants local_label]"),
    ]);
    let (ast, string_table, path_fork) = fixture.compile_moth_template_ast_ok(
        "src/docs/intro.mtf",
        &[
            "@core/html/@package.moth",
            "src/docs/home_constants.moth",
            "src/docs/intro.mtf",
        ],
    );

    folded_content_contains(&ast, &string_table, &path_fork, "from helper");
}

#[test]
fn moth_template_does_not_see_same_directory_facade_exported_constant() {
    let fixture = MothTemplateScopeFixture::new(&[
        (
            "src/docs/@mod.moth",
            "$export\nlocal_label #= \"from root\"\n",
        ),
        ("src/docs/intro.mtf", "[local_label]"),
    ]);
    let diagnostic = fixture.compile_moth_template_diagnostic(
        "src/docs/intro.mtf",
        &[
            "@core/html/@package.moth",
            "src/docs/@mod.moth",
            "src/docs/intro.mtf",
        ],
    );

    assert_ast_failure_diagnostic(&diagnostic, "MOTH-IMPORT-0030", None);
}

#[test]
fn moth_template_qualified_root_local_declaration_is_not_addressable() {
    let fixture = MothTemplateScopeFixture::new(&[
        (
            "src/docs/@mod.moth",
            "$export\nlocal_label #= \"from root\"\n",
        ),
        ("src/docs/intro.mtf", "[@mod local_label]"),
    ]);
    let diagnostic = fixture.compile_moth_template_diagnostic(
        "src/docs/intro.mtf",
        &[
            "@core/html/@package.moth",
            "src/docs/@mod.moth",
            "src/docs/intro.mtf",
        ],
    );

    // Root facade source files are not qualified-reference targets; naming one is a missing
    // dependency target rather than an implicit-scope read.
    assert_ast_failure_diagnostic(&diagnostic, "MOTH-IMPORT-0005", None);
}

#[test]
fn html_prelude_constant_does_not_collide_with_an_explicit_qualified_selection() {
    // The qualified selection introduces no visible local name, so selecting a helper constant
    // spelled like an `@core/html` prelude constant must not be treated as a collision.
    let fixture = MothTemplateScopeFixture::new(&[
        ("src/docs/home_constants.moth", "p #= \"local p\"\n"),
        ("src/docs/intro.mtf", "[p:][@home_constants p]"),
    ]);
    let (ast, string_table, path_fork) = fixture.compile_moth_template_ast_ok(
        "src/docs/intro.mtf",
        &[
            "@core/html/@package.moth",
            "src/docs/home_constants.moth",
            "src/docs/intro.mtf",
        ],
    );

    folded_content_contains(&ast, &string_table, &path_fork, "<p style=\"\"></p>");
    folded_content_contains(&ast, &string_table, &path_fork, "local p");
}

#[test]
fn moth_template_without_local_bindings_sees_only_html_prelude_constants() {
    let fixture = MothTemplateScopeFixture::new(&[("src/docs/intro.mtf", "[collision]")]);
    let (ast, string_table, path_fork) = fixture.compile_moth_template_ast_ok(
        "src/docs/intro.mtf",
        &["@core/html/@package.moth", "src/docs/intro.mtf"],
    );

    folded_content_contains(&ast, &string_table, &path_fork, "html");
}

#[test]
fn html_prelude_constant_collides_with_an_existing_visible_binding() {
    // `.mtf` files have no authored declarations, so the only local binding the prelude can meet
    // is one reserved before it in the visible-name registry. The injected prelude symbol stands
    // in for that binding lane and proves the prelude still uses ordinary collision handling.
    let mut fixture = MothTemplateScopeFixture::new(&[("src/docs/intro.mtf", "[p]")]);
    fixture.register_prelude_type_symbol("p");

    let diagnostic = fixture.compile_moth_template_diagnostic(
        "src/docs/intro.mtf",
        &["@core/html/@package.moth", "src/docs/intro.mtf"],
    );

    let diagnostic = assert_ast_failure_diagnostic(&diagnostic, "MOTH-IMPORT-0009", None);
    assert!(
        ast_error_primary_span(diagnostic).is_some(),
        "collision primary span should remain separate from secondary labels"
    );
}

#[test]
fn exported_html_functions_are_not_visible_to_moth_template_body() {
    let fixture = MothTemplateScopeFixture::new(&[("src/intro.mtf", "[render_html]")]);
    let diagnostic = fixture.compile_moth_template_diagnostic(
        "src/intro.mtf",
        &["@core/html/@package.moth", "src/intro.mtf"],
    );
    assert_ast_failure_diagnostic(&diagnostic, "MOTH-RULE-0034", None);
}

#[test]
fn moth_template_sees_standard_prelude_constants_without_provider_headers() {
    // Simulates the production path: both official packages are separately compiled, their
    // completed interfaces are available through SourceProviderDependencySet, and their source
    // headers are not in the consumer module's prepared files. The fixed prelude must still
    // collect both constant exports under their flat names.
    let fixture =
        MothTemplateScopeFixture::new(&[("src/intro.mtf", "[test_constant][css_constant]")]);

    let html_interface = constant_core_prelude_interface(
        "core/html",
        "test_constant",
        "from html",
        PublicExportRoute::ROOT,
    );
    let css_interface = constant_core_prelude_interface(
        "core/css",
        "css_constant",
        "from css",
        PublicExportRoute::ROOT,
    );
    let provider_dependencies = SourceProviderDependencySet::new(vec![
        SourceProviderDependency {
            kind: ProviderDependencyKind::TemplatePrelude {
                package_prefix: "core/html",
            },
            interface: &html_interface,
        },
        SourceProviderDependency {
            kind: ProviderDependencyKind::TemplatePrelude {
                package_prefix: "core/css",
            },
            interface: &css_interface,
        },
    ])
    .expect("both standard template prelude providers should register");

    let (ast, string_table, path_fork) = fixture
        .compile_moth_template_ast_with_providers(
            "src/intro.mtf",
            &["src/intro.mtf"],
            &provider_dependencies,
        )
        .expect(".mtf body should see both Core constants through the provider interfaces");

    folded_content_contains(&ast, &string_table, &path_fork, "from html");
    folded_content_contains(&ast, &string_table, &path_fork, "from css");
}

#[test]
fn nested_route_provider_constant_stays_out_of_the_flat_prelude() {
    // The completed-interface prelude lane must apply the same root filter as the header lane:
    // a constant published under `@core/html/forms` is a separate route, not a flat name.
    let fixture = MothTemplateScopeFixture::new(&[("src/intro.mtf", "[nested_constant]")]);
    let html_interface = constant_core_prelude_interface(
        "core/html",
        "nested_constant",
        "from nested route",
        PublicExportRoute::from_canonical_spelling("forms".to_owned()),
    );
    let css_interface = empty_core_prelude_interface("core/css");
    let provider_dependencies =
        standard_template_prelude_dependencies(&html_interface, &css_interface);

    let diagnostic = fixture.compile_moth_template_diagnostic_with_providers(
        "src/intro.mtf",
        &["src/intro.mtf"],
        &provider_dependencies,
    );
    assert_ast_failure_diagnostic(&diagnostic, "MOTH-RULE-0034", None);
}

#[test]
fn rooted_leaf_on_a_routed_core_provider_enters_the_flat_prelude_once() {
    // The HTML provider publishes `shared` at the root and under `@forms`; the CSS provider
    // publishes the same leaf only under `@tables`. The prelude must take the HTML root binding
    // exactly once. Without the production route filter, the CSS route binding would resolve its
    // own declaration and collide across the two official packages instead of folding the root.
    let fixture = MothTemplateScopeFixture::new(&[("src/intro.mtf", "[shared]")]);
    let html_interface = core_prelude_interface_with_root_and_nested_constant(
        "core/html",
        "shared",
        "from root",
        "from html nested route",
        PublicExportRoute::from_canonical_spelling("forms".to_owned()),
    );
    let css_interface = constant_core_prelude_interface(
        "core/css",
        "shared",
        "from css nested route",
        PublicExportRoute::from_canonical_spelling("tables".to_owned()),
    );
    let provider_dependencies =
        standard_template_prelude_dependencies(&html_interface, &css_interface);

    let (ast, string_table, path_fork) = fixture
        .compile_moth_template_ast_with_providers(
            "src/intro.mtf",
            &["src/intro.mtf"],
            &provider_dependencies,
        )
        .expect("the rooted Core binding must satisfy the flat prelude");

    let folded = folded_content_value(&ast, &string_table, &path_fork);
    assert_eq!(
        folded.matches("from root").count(),
        1,
        "the flat prelude must take the root binding exactly once: {folded:?}"
    );
    assert!(
        !folded.contains("from html nested route") && !folded.contains("from css nested route"),
        "neither nested route binding may enter the flat prelude: {folded:?}"
    );
}

#[test]
fn cross_package_constant_reexport_does_not_enter_the_flat_prelude() {
    // A provider that re-exports another package's constant through its completed interface is
    // an imported alias, not a constant it declares. The alias must not enter the flat prelude,
    // and its spelling must not collide with the declaring package's real export.
    let fixture = MothTemplateScopeFixture::new(&[("src/intro.mtf", "[test_constant]")]);

    let html_interface = constant_core_prelude_interface(
        "core/html",
        "test_constant",
        "from html",
        PublicExportRoute::ROOT,
    );
    let reexported_declaration = html_interface.declarations[0].clone();
    let reexported_origin = reexported_declaration.origin.clone();
    let css_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::source_package(PackageOrigin::Core, "core/css"),
        "core/css/@package.moth".to_owned(),
        ModuleRootRole::Support,
    );
    let css_interface = PublicSemanticInterface {
        module_origin: css_origin.clone(),
        export_bindings: vec![ExportBinding::new(
            css_origin,
            PublicExportRoute::ROOT,
            "test_constant".to_owned(),
            reexported_origin,
        )],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![reexported_declaration],
        reusable_evidence: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };
    css_interface
        .validate_for_publication()
        .expect("a re-exporting interface must satisfy publication validation");
    let provider_dependencies = SourceProviderDependencySet::new(vec![
        SourceProviderDependency {
            kind: ProviderDependencyKind::TemplatePrelude {
                package_prefix: "core/html",
            },
            interface: &html_interface,
        },
        SourceProviderDependency {
            kind: ProviderDependencyKind::TemplatePrelude {
                package_prefix: "core/css",
            },
            interface: &css_interface,
        },
    ])
    .expect("both prelude providers should register separate interfaces");

    let (ast, string_table, path_fork) = fixture
        .compile_moth_template_ast_with_providers(
            "src/intro.mtf",
            &["src/intro.mtf"],
            &provider_dependencies,
        )
        .expect("an imported alias must not collide with the declaring provider's constant");

    folded_content_contains(&ast, &string_table, &path_fork, "from html");
}

#[test]
fn same_package_constant_reexport_enters_the_flat_prelude() {
    // A provider may spread its declarations across files and re-export an alias from its root.
    // The declaring file still belongs to the provider package, so the alias is the provider's
    // own surface and must enter the flat prelude under its exported name.
    let fixture = MothTemplateScopeFixture::new(&[("src/intro.mtf", "[stacked_constant]")]);

    let html_interface = empty_core_prelude_interface("core/html");
    let css_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::source_package(PackageOrigin::Core, "core/css"),
        "core/css/@package.moth".to_owned(),
        ModuleRootRole::Support,
    );
    let declaring_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::source_package(PackageOrigin::Core, "core/css"),
        "core/css/constants.moth".to_owned(),
        ModuleRootRole::Normal,
    );
    let constant_origin = OriginDeclarationId::Constant(OriginConstantId::new(
        declaring_origin,
        "constants_source_name".to_owned(),
    ));
    let css_interface = PublicSemanticInterface {
        module_origin: css_origin.clone(),
        export_bindings: vec![ExportBinding::new(
            css_origin,
            PublicExportRoute::ROOT,
            "stacked_constant".to_owned(),
            constant_origin.clone(),
        )],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![PublicDeclarationRecord {
            origin: constant_origin,
            synthetic_interface_provenance: Default::default(),
            semantics: PublicDeclarationSemantics::Constant(PublicConstantSemantics {
                type_identity: CanonicalTypeIdentity::string(),
                folded_value: PublicFoldedValue::String(OwnedFoldedString::Text(
                    "from css constants".to_owned(),
                )),
                template_sites: Vec::new(),
            }),
        }],
        reusable_evidence: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };
    css_interface
        .validate_for_publication()
        .expect("a same-package re-export must satisfy publication validation");
    let provider_dependencies =
        standard_template_prelude_dependencies(&html_interface, &css_interface);

    let (ast, string_table, path_fork) = fixture
        .compile_moth_template_ast_with_providers(
            "src/intro.mtf",
            &["src/intro.mtf"],
            &provider_dependencies,
        )
        .expect("a same-package re-export should enter the flat prelude");

    folded_content_contains(&ast, &string_table, &path_fork, "from css constants");
}

#[test]
fn duplicate_prelude_constants_across_official_packages_fail_before_body_evaluation() {
    // Both official Core packages exporting one public constant name breaks a fixed
    // compiler-shipped contract: no consumer source can repair it and no template needs to
    // reference the name. Header binding therefore returns an internal infrastructure failure,
    // naming both packages, before any consumer body reaches const folding. Reversing the
    // provider input order must not change the rejected names or the message.
    let fixture = MothTemplateScopeFixture::new(&[("src/intro.mtf", "no prelude reference")]);
    let mut messages = Vec::new();

    for (first, second) in [("core/html", "core/css"), ("core/css", "core/html")] {
        let first_interface = constant_core_prelude_interface(
            first,
            "shared_name",
            "from first",
            PublicExportRoute::ROOT,
        );
        let second_interface = constant_core_prelude_interface(
            second,
            "shared_name",
            "from second",
            PublicExportRoute::ROOT,
        );
        let provider_dependencies = SourceProviderDependencySet::new(vec![
            SourceProviderDependency {
                kind: ProviderDependencyKind::TemplatePrelude {
                    package_prefix: first,
                },
                interface: &first_interface,
            },
            SourceProviderDependency {
                kind: ProviderDependencyKind::TemplatePrelude {
                    package_prefix: second,
                },
                interface: &second_interface,
            },
        ])
        .expect("both standard template prelude providers should register");

        let failure = match fixture.compile_moth_template_ast_with_providers(
            "src/intro.mtf",
            &["src/intro.mtf"],
            &provider_dependencies,
        ) {
            Err(PreparedFailure::Infrastructure(errors)) => errors.primary,
            Err(other) => {
                panic!("a duplicate prelude name must fail in the infrastructure lane: {other:?}")
            }
            Ok(_) => panic!("a duplicate prelude name must be rejected"),
        };
        assert_eq!(failure.stage, CompilerStage::HeaderParsing);
        for expected in ["'@core/html'", "'@core/css'", "'shared_name'"] {
            assert!(
                failure.message().contains(expected),
                "collision message should name {expected}: {}",
                failure.message()
            );
        }
        messages.push(failure.message().to_owned());
    }

    assert_eq!(
        messages[0], messages[1],
        "the collision message must not depend on provider input order"
    );
}
#[test]
fn moth_template_unknown_template_condition_is_rejected_by_const_template_folding() {
    let fixture = MothTemplateScopeFixture::new(&[("src/intro.mtf", "[if show: visible]")]);
    let diagnostic = fixture.compile_moth_template_diagnostic(
        "src/intro.mtf",
        &["@core/html/@package.moth", "src/intro.mtf"],
    );
    assert_ast_failure_diagnostic(&diagnostic, "MOTH-RULE-0034", None);
}

#[test]
fn moth_template_const_record_field_access_folds_in_template_head() {
    let fixture = MothTemplateScopeFixture::new(&[("src/intro.mtf", "[html_defaults.color]")]);
    let (ast, string_table, path_fork) = fixture.compile_moth_template_ast_ok(
        "src/intro.mtf",
        &["@core/html/@package.moth", "src/intro.mtf"],
    );

    folded_content_contains(&ast, &string_table, &path_fork, "green");
}

#[test]
fn moth_template_body_selects_sibling_content_constant_explicitly() {
    let fixture = MothTemplateScopeFixture::new(&[
        ("src/docs/other.mtf", "shared body"),
        ("src/docs/intro.mtf", "[@other content]"),
    ]);
    let (ast, string_table, path_fork) = fixture.compile_moth_template_ast_ok(
        "src/docs/intro.mtf",
        &[
            "@core/html/@package.moth",
            "src/docs/other.mtf",
            "src/docs/intro.mtf",
        ],
    );

    folded_content_contains(&ast, &string_table, &path_fork, "shared body");
}
#[test]
fn generated_self_content_is_not_visible_to_moth_template_body() {
    let fixture = MothTemplateScopeFixture::new(&[("src/docs/intro.mtf", "[content]")]);
    let failure = fixture.compile_moth_template_diagnostic(
        "src/docs/intro.mtf",
        &["@core/html/@package.moth", "src/docs/intro.mtf"],
    );
    assert_ast_failure_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.constant_not_visible"),
    );
}

#[test]
fn moth_dependency_binds_template_content_as_folded_string_constant() {
    let fixture = MothTemplateScopeFixture::new(&[
        ("src/@entry.moth", ""),
        (
            "src/main.moth",
            "@intro content as intro_content\nfrom_intro #String = intro_content\n",
        ),
        ("src/intro.mtf", "# Intro"),
    ]);
    let (ast, string_table, path_fork) = fixture
        .compile_module_ast(&[
            "@core/html/@package.moth",
            "src/intro.mtf",
            "src/main.moth",
            "src/@entry.moth",
        ])
        .expect("module using imported Moth template content should compile through AST");

    assert_eq!(
        folded_constant_value(&ast, &string_table, &path_fork, "from_intro"),
        "<h1>Intro</h1>"
    );
}

#[test]
fn moth_namespace_dependency_binds_template_content_as_folded_string_constant() {
    let fixture = MothTemplateScopeFixture::new(&[
        ("src/@entry.moth", ""),
        (
            "src/main.moth",
            "@intro\nfrom_intro #String = intro.content\n",
        ),
        ("src/intro.mtf", "# Intro"),
    ]);
    let (ast, string_table, path_fork) = fixture
        .compile_module_ast(&[
            "@core/html/@package.moth",
            "src/main.moth",
            "src/@entry.moth",
            "src/intro.mtf",
        ])
        .expect("module using namespace-imported Moth template content should compile through AST");

    assert_eq!(
        folded_constant_value(&ast, &string_table, &path_fork, "from_intro"),
        "<h1>Intro</h1>"
    );
}

#[test]
fn imported_bd_file_produces_no_runtime_or_start_behavior() {
    let fixture = MothTemplateScopeFixture::new(&[
        ("src/@entry.moth", ""),
        (
            "src/main.moth",
            "@intro\nfrom_intro #String = intro.content\n",
        ),
        ("src/intro.mtf", "# Heading"),
    ]);

    let (headers, mut string_table, path_fork) = fixture
        .prepare_and_bind_headers_for(&[
            "@core/html/@package.moth",
            "src/intro.mtf",
            "src/main.moth",
            "src/@entry.moth",
        ])
        .expect("headers should parse");

    assert_eq!(
        headers.entry_runtime_fragment_count, 0,
        "module with empty entry should have no runtime fragments"
    );
    let content_name = string_table.intern("content");
    assert!(
        headers.top_level_const_fragments.is_empty(),
        "no top-level const fragments from non-entry files"
    );
    let moth_template_headers: Vec<_> = headers
        .headers
        .iter()
        .filter(|h| {
            h.declaration_path != PathId::ROOT
                && path_fork
                    .try_component(h.declaration_path)
                    .is_some_and(|component| component == content_name)
        })
        .collect();

    assert_eq!(
        moth_template_headers.len(),
        1,
        ".mtf file should contribute exactly one header"
    );
    assert!(
        matches!(moth_template_headers[0].kind, HeaderKind::Constant { .. }),
        ".mtf header should be a constant, got {:?}",
        moth_template_headers[0].kind
    );

    let (ast, ast_string_table, mut ast_path_fork) = fixture
        .compile_module_ast(&[
            "@core/html/@package.moth",
            "src/intro.mtf",
            "src/main.moth",
            "src/@entry.moth",
        ])
        .expect("module AST should build");

    // Only a function whose declaration path descends from the imported `.mtf` file's own
    // path domain would violate the template's no-runtime contract. The entry root may
    // contribute its implicit `start`, and the `@core/html` provider module emits its own
    // functions.
    let template_source_path = fixture.source_path_for_fixture_path("src/intro.mtf");
    let template_source_id = fixture
        .source_files
        .get_by_canonical_path(&template_source_path)
        .expect("imported template source should be registered")
        .id;
    let template_source = fixture
        .source_files
        .logical_path_in_fork(template_source_id, &mut ast_path_fork)
        .expect("template logical path should re-intern into the AST path fork");
    let template_function_nodes: Vec<_> = ast
        .nodes
        .iter()
        .filter(|node| match &node.kind {
            NodeKind::Function(name, ..) => ast_path_fork.starts_with(*name, template_source),
            _ => false,
        })
        .collect();
    assert!(
        template_function_nodes.is_empty(),
        "imported .mtf file should not produce any AST function nodes"
    );

    fixture.assert_ast_contains_moth_template_content(&ast, &ast_string_table, "src/intro.mtf");
}

#[test]
fn moth_template_dynamic_loop_condition_rejected_by_const_folding() {
    let fixture = MothTemplateScopeFixture::new(&[("src/intro.mtf", "[loop show: visible]")]);
    let diagnostic = fixture.compile_moth_template_diagnostic(
        "src/intro.mtf",
        &["@core/html/@package.moth", "src/intro.mtf"],
    );
    assert_ast_failure_diagnostic(&diagnostic, "MOTH-RULE-0034", None);
}

#[test]
fn moth_template_external_prelude_call_reports_invalid_value_receiver_first() {
    let fixture = MothTemplateScopeFixture::new(&[("src/intro.mtf", "[io.line([: [\"test\"]])]")]);
    let diagnostic = fixture.compile_moth_template_diagnostic(
        "src/intro.mtf",
        &["@core/html/@package.moth", "src/intro.mtf"],
    );
    // This helper checks the first AST error; do not skip the receiver diagnostic to search for a
    // later constant-folding family.
    assert_ast_failure_diagnostic(&diagnostic, "MOTH-RULE-0087", None);
}

// -----------------------------------------------------------------------------
// TIR-backed construction alignment tests
// -----------------------------------------------------------------------------
//
// WHAT: prove that `.mtf` files reach the same normal template parsing and TIR
// construction path as authored `$md` templates, rather than a
// Moth template-specific old-authority object.

#[test]
fn moth_template_retains_body_range_and_normal_markdown_payload() {
    let (output, string_table, _span_builder) = prepare_directly("# Heading\n\nParagraph.");
    let header = content_header(&output);
    let declaration = content_constant(&output);

    assert!(
        declaration.initializer_range.is_none(),
        "Moth template declaration shell must not retain wrapper or body tokens"
    );
    assert!(
        body_has_tag(&output, TokenTag::STRING_SLICE_LITERAL),
        "body range should contain the original markdown tokens"
    );
    let Some(SyntheticContentPayload::MothTemplate { markdown_directive }) =
        header.synthetic_content_payload
    else {
        panic!("expected Moth template payload");
    };
    assert_eq!(string_table.resolve(markdown_directive), "md");
    assert!(
        !body_has_tag(&output, TokenTag::TEMPLATE_CLOSE),
        "canonical body range must not include a fabricated wrapper close"
    );
    assert!(
        declaration.initializer_references.is_empty(),
        "pure markdown body should not introduce symbol references"
    );
}

#[test]
fn empty_moth_template_body_folds_to_empty_string() {
    let (ast, string_table, path_fork) = ast_from_moth_template_source("");

    assert_eq!(
        folded_content_value(&ast, &string_table, &path_fork),
        "",
        "an empty Moth template body should fold to an empty string"
    );
}

#[test]
fn moth_template_folded_output_matches_authored_markdown_template() {
    let source = "# Heading";
    let (bd_ast, bd_string_table, bd_path_fork) = ast_from_moth_template_source(source);
    let bd_folded = folded_content_value(&bd_ast, &bd_string_table, &bd_path_fork);

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/content.moth");
    let entry_file_path = PathBuf::from("src/@entry.moth");
    let (prepared_file, _) = prepare_moth_source(
        &format!("content #= [$md: {source}]"),
        &file_path,
        &entry_file_path,
        &mut string_table,
        &mut path_fork,
    );

    let external_package_registry = Arc::new(ExternalPackageRegistry::new());
    let project_path = std::env::temp_dir();
    let project_path_resolver = ProjectPathResolver::new_with_module_roots(
        project_path.clone(),
        project_path,
        PreparedSourcePackageRoots::default(),
        &SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    );

    let prepared_syntax = prepare_header_syntax(
        &mut [prepared_file],
        &mut string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut path_fork,
    )
    .expect("authored md header syntax should prepare");
    let headers = bind_module_headers(
        prepared_syntax,
        &external_package_registry,
        ExternalImportSourceResolutions::default(),
        &SourceProviderDependencySet::default(),
        Some(&project_path_resolver),
        &crate::compiler_frontend::source::SourceDatabase::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("authored md headers should bind");
    let sorted_headers = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("headers should sort");
    let entry_dir = path_fork
        .try_intern_portable_path("src/@entry.moth", &mut string_table)
        .expect("test path fits");

    let authored_ast = Ast::new(
        AstBuildInput {
            headers: sorted_headers.headers,
            source_token_owners: sorted_headers.source_token_owners,
            module_symbols: sorted_headers.module_symbols,
            binding_environment: sorted_headers.binding_environment,
            top_level_const_fragments: sorted_headers.top_level_const_fragments,
            recovery_policy: AstRecoveryPolicy::configured_defaults(),
            source_build_config_contract_names: Arc::new(Default::default()),
        },
        AstBuildContext {
            synthesizes_entry_start: true,
            external_package_registry,
            style_directives: &StyleDirectiveRegistry::built_ins(),
            string_table: &mut string_table,
            path_fork: &mut path_fork,
            entry_dir,
            file_value_resolution: None,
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
    )
    .expect("authored md template constant should build through AST")
    .ast;
    let authored_folded =
        folded_constant_value(&authored_ast, &string_table, &path_fork, "content");
    assert_eq!(
        bd_folded, authored_folded,
        "Moth template folded output should match authored $md template folded output"
    );
}

/// One template head records one occurrence and owns its path row.
///
/// WHAT: `[@settings site_name]` retains the path, the selected symbol and the shell on the
///       prepared `.mtf` output, and the path row is not also a file value.
/// WHY: a `.mtf` body has no authored dependency clauses, so its occurrence shells must start at
///       ordinal zero while the synthetic `content` constant stays the only header.
#[test]
fn moth_template_head_records_qualified_reference_occurrence() {
    let source = "[@settings site_name]";
    let (output, string_table, span_builder) = prepare_directly(source);

    assert_eq!(output.qualified_references.len(), 1);
    let occurrence = &output.qualified_references[0];
    assert_eq!(string_table.resolve(occurrence.selected), "site_name");
    assert_eq!(
        occurrence.dependency.dependency_shell_id.source,
        output.file_id
    );
    assert_eq!(occurrence.dependency.dependency_shell_id.ordinal, 0);
    assert!(
        output.structural_file_references.references().is_empty(),
        "the occurrence path must not become an extensionless file value"
    );
    let resolve = |span: crate::compiler_frontend::source::SourceSpan| {
        let range = span.resolve_with(span_builder.resolver_for(output.file_id));
        source
            .get(range.start() as usize..range.end() as usize)
            .unwrap_or_default()
    };
    assert_eq!(resolve(occurrence.dependency.span), "@settings");
    assert_eq!(resolve(occurrence.selected_span), "site_name");

    let declaration = content_constant(&output);
    assert!(
        declaration
            .initializer_references
            .iter()
            .all(|reference| string_table.resolve(reference.name) != "site_name"),
        "the selected name is owned by the occurrence, not by bare reference scanning"
    );
}

/// Nested template heads contribute occurrences in canonical body order.
#[test]
fn nested_moth_template_heads_record_ordered_occurrences() {
    let source = "before [p: [@first one] [@second two]] after";
    let (output, string_table, _span_builder) = prepare_directly(source);

    let selections: Vec<&str> = output
        .qualified_references
        .iter()
        .map(|occurrence| string_table.resolve(occurrence.selected))
        .collect();
    assert_eq!(selections, vec!["one", "two"]);
    let ordinals: Vec<u32> = output
        .qualified_references
        .iter()
        .map(|occurrence| occurrence.dependency.dependency_shell_id.ordinal)
        .collect();
    assert_eq!(ordinals, vec![0, 1], "shells must stay unique and ordered");
}

/// A newline ends the selection inside a template head too.
#[test]
fn newline_between_moth_template_path_and_symbol_records_no_occurrence() {
    let source = "[:[@settings\nsite_name]]";
    let (output, _string_table, _span_builder) = prepare_directly(source);

    assert!(
        output.qualified_references.is_empty(),
        "the same-line rule applies unchanged inside template heads"
    );
}

/// A bare content file value in a template head keeps its existing meaning.
#[test]
fn moth_template_content_file_value_without_symbol_stays_content_source() {
    let source = "[@docs/intro.mtf]";
    let (output, _string_table, _span_builder) = prepare_directly(source);

    assert!(output.qualified_references.is_empty());
    let references = output.structural_file_references.references();
    assert_eq!(references.len(), 1);
    assert_eq!(
        references[0].class,
        crate::compiler_frontend::paths::file_references::PreparedFileReferenceClass::ContentSource
    );
}

/// An occurrence path in a template head gets the same path diagnostics as an ordinary clause.
#[test]
fn moth_template_occurrence_paths_reuse_dependency_path_diagnostics() {
    for (source, reason_key) in [
        ("[@/ name]", "invalid_import_path.public_root"),
        (
            "[@./x name]",
            "invalid_import_path.current_directory_segment",
        ),
        (
            "[@../x name]",
            "invalid_import_path.parent_directory_segment",
        ),
    ] {
        let diagnostics = prepare_diagnostic(source);
        let diagnostic = diagnostics
            .views()
            .next()
            .expect("expected one path diagnostic");
        assert_eq!(diagnostic.reason_key(), Some(reason_key), "{source}");
    }

    let diagnostics = prepare_diagnostic("[@helper.moth name]");
    let diagnostic = diagnostics
        .views()
        .next()
        .expect("expected the explicit extension diagnostic");
    assert_eq!(diagnostic.descriptor().code, "MOTH-IMPORT-0020");
}

/// Aliases stay illegal after an inline selected symbol in a template head.
#[test]
fn moth_template_occurrence_alias_is_reported_at_the_alias() {
    let diagnostics = prepare_diagnostic("[@math square as squared]");
    let diagnostic = diagnostics
        .views()
        .next()
        .expect("expected the alias diagnostic");
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0031");
    assert_eq!(
        diagnostic.reason_key(),
        Some("common_syntax_mistake.invalid_as_operator")
    );
}

/// The `.mtf` occurrence keeps its path row, spans and shell through the per-file string remap.
#[test]
fn moth_template_occurrences_survive_string_remapping() {
    let source = "[@math square]";
    let (mut output, original_strings, _span_builder) = prepare_directly(source);
    let original = output
        .qualified_references
        .first()
        .expect("the template head should retain one occurrence")
        .clone();

    let mut merged = StringTable::new();
    merged.intern("unrelated");
    let remap = merged.merge_from(&original_strings);
    output
        .remap_string_ids(&remap)
        .expect("per-file strings should remap");

    let rebound = output
        .qualified_references
        .first()
        .expect("the occurrence must survive the string remap")
        .clone();
    assert_eq!(rebound.selected, remap.get(original.selected));
    assert_eq!(merged.resolve(rebound.selected), "square");
    assert_eq!(
        rebound.dependency.path_syntax,
        original.dependency.path_syntax
    );
    assert_eq!(
        rebound.dependency.span.local(),
        original.dependency.span.local()
    );
    assert_eq!(
        rebound.selected_span.local(),
        original.selected_span.local()
    );
    assert_eq!(
        rebound.dependency.dependency_shell_id,
        original.dependency.dependency_shell_id
    );
}
