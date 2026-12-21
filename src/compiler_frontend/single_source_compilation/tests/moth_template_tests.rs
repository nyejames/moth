//! Direct Moth template compilation service tests.
//!
//! WHAT: the service's standalone contract — one in-memory template source in, one folded
//!       `content` value plus that module's resource facts and warnings out, and the prepared
//!       file-value bundle path for Stage 0 parity with integrated module folds.
//! WHY:  input normalization, ordering and duplicate-path diagnostics are owned by the HTML
//!       project's direct-API tests, which drive real files through the whole request shape. What
//!       those cannot show is that folding a template is a compiler entry point needing no project
//!       request, no builder and no filesystem.

use super::{FoldedMothTemplate, MothTemplateCompilationRequest, compile_moth_template_source};
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::InvalidNumberLiteralView;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::render::dev_server::render_compilation_result_html;
use crate::compiler_frontend::folded_value::{OwnedFoldedString, OwnedFoldedStringPiece};
use crate::compiler_frontend::headers::parse_file_headers::{
    FileFrontendPrepareOutput, HeaderParseOptions, SourcePreparationDelta,
};
use crate::compiler_frontend::paths::file_references::{
    PreparedFileReferenceClass, ResolvedFileReference, ResolvedFileReferenceOutcome,
    ResolvedFileReferenceTable, ResolvedFileReferenceTarget, ResourceSourceId,
};
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOriginId,
};
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::single_source_compilation::MothTemplateFileValueBundle;
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, LocalSpan, SourceDatabase, SourceDatabaseBuilder, SourceSpan,
};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::{
    CompilerFrontend, FrontendFilePrepareContext, FrontendFilePrepareInput,
    FrontendFilePrepareSource,
};
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use std::fs;
use std::path::Path;

const TEMPLATE_PATH: &str = "site/intro.mtf";
const MARKDOWN_PATH: &str = "site/docs/intro.md";

#[test]
fn plain_text_content_uses_the_text_fast_path_and_moves_owned_text() {
    let mut string_table = StringTable::new();
    let style_directives = StyleDirectiveRegistry::built_ins();

    let folded = compile_moth_template_source(
        MothTemplateCompilationRequest {
            source_path: Path::new("/templates/intro.mtf"),
            source_code: Some(String::from("# Intro")),
            style_directives: &style_directives,
            file_value_resolution: None,
        },
        &mut string_table,
    )
    .expect("an in-memory template source should fold");

    let FoldedMothTemplate {
        content,
        module_resources,
        warnings,
        source_database,
    } = folded;
    assert_eq!(
        content,
        OwnedFoldedString::Text(String::from("<h1>Intro</h1>"))
    );
    assert_eq!(
        content.into_text(),
        Some(String::from("<h1>Intro</h1>")),
        "plain text extraction should move the owned text"
    );
    assert!(
        module_resources.origins().is_empty(),
        "a plain request has no file values, so no resource origin is interned"
    );
    assert!(warnings.is_none());

    let source_id = source_database
        .get_by_canonical_path(Path::new("/templates/intro.mtf"))
        .expect("standalone source identity should remain retained")
        .id;
    assert_eq!(
        source_database.retained_text(source_id),
        Some("# Intro"),
        "the folded result should retain the exact standalone source snapshot",
    );
}

#[test]
fn standalone_preparation_diagnostic_retains_source_snapshot_context() {
    let mut string_table = StringTable::new();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let source_path = Path::new("/templates/broken.mtf");
    let source_code = "]";

    let failure = match compile_moth_template_source(
        MothTemplateCompilationRequest {
            source_path,
            source_code: Some(source_code.to_owned()),
            style_directives: &style_directives,
            file_value_resolution: None,
        },
        &mut string_table,
    ) {
        Ok(_) => panic!("an unescaped template close should be diagnosed during preparation"),
        Err(failure) => failure,
    };
    assert!(
        matches!(failure.failure, PreparedFailure::Diagnosed(_)),
        "preparation diagnostics should remain on the diagnosed path",
    );

    let source_database = failure
        .source_database
        .as_ref()
        .expect("preparation diagnostics should retain their source database");
    let source_id = source_database
        .get_by_canonical_path(source_path)
        .expect("diagnosed source identity should remain registered")
        .id;
    assert_eq!(
        source_database.retained_text(source_id),
        Some(source_code),
        "diagnosed preparation must retain the exact authored snapshot",
    );
}

#[test]
fn standalone_routed_package_call_is_rejected_at_binding() {
    // Same occurrence as the registered-package project service's successful intro.mtf.
    let source_code = "[@builder/test/routepkg/forms decorate(\"label\")]\n";
    let source_path = Path::new("/templates/intro.mtf");
    let failure = compile_moth_template_source(
        MothTemplateCompilationRequest {
            source_path,
            source_code: Some(source_code.to_owned()),
            style_directives: &StyleDirectiveRegistry::built_ins(),
            file_value_resolution: None,
        },
        &mut StringTable::new(),
    )
    .err()
    .expect("the standalone template service has no source package bindings");

    let mut accumulator = BoundaryAccumulator::new();
    let install = failure.append_to_boundary(&mut accumulator);
    let reports = accumulator
        .finish(install)
        .expect("the missing binding must remain an ordinary diagnostic");
    let mut diagnostics = reports.iter();
    let (report, view) = diagnostics.next().expect("a missing dependency diagnostic");
    assert_eq!(view.descriptor().code, "MOTH-IMPORT-0005");
    assert_eq!(view.reason_key(), None);
    assert!(view.durable_labels().next().is_none());
    assert!(diagnostics.next().is_none());
    let site = DiagnosticRenderContext::for_report(report)
        .site_position(view.primary_site())
        .expect("the unresolved binding must retain its authored occurrence");
    assert_eq!(site.host_path, Some(source_path));
    assert_eq!((site.start.line, site.start.column), (0, 30));
    assert_eq!((site.end.line, site.end.column), (0, 38));
    assert_eq!(
        &source_code[site.byte_range.start as usize..site.byte_range.end as usize],
        "decorate"
    );
}

#[test]
fn float_interpolation_renders_the_exact_f64_sum() {
    // Untyped decimal literals materialise at the exact default precision, so the interpolated
    // text is decided by the F64 digits.
    // Interpolation leaves the plain-text fast path and folds through Ast::new.
    let source_code = "[:[0.1 + 0.2]]";
    let style_directives = StyleDirectiveRegistry::built_ins();

    let folded = compile_moth_template_source(
        MothTemplateCompilationRequest {
            source_path: Path::new("/templates/float.mtf"),
            source_code: Some(source_code.to_owned()),
            style_directives: &style_directives,
            file_value_resolution: None,
        },
        &mut StringTable::new(),
    )
    .expect("an F64 interpolation should fold");
    let rendered = folded
        .content
        .into_text()
        .expect("a single F64 interpolation should fold to owned text");

    assert_eq!(
        rendered, "0.30000000000000004",
        "the exact f64 sum must render its full digits",
    );
}

#[test]
fn direct_template_tail_finalizes_extended_diagnostic_spans() {
    // An untyped whole literal materialises at the exact I32 default, so the direct service must
    // diagnose the out-of-range value instead of returning a folded template with a pending width.
    let style_directives = StyleDirectiveRegistry::built_ins();
    let directory = tempfile::tempdir().expect("the direct template directory should exist");
    let source_path = directory.path().join("wide.mtf");
    let source_code = format!(
        "{}\n$runtime\n[:[3_000_000_000]]",
        " ".repeat(4 * 1024 * 1024 + 1)
    );
    fs::write(&source_path, &source_code).expect("the direct template should be written");

    let mut string_table = StringTable::new();
    let failure = compile_moth_template_source(
        MothTemplateCompilationRequest {
            source_path: &source_path,
            source_code: Some(source_code.clone()),
            style_directives: &style_directives,
            file_value_resolution: None,
        },
        &mut string_table,
    )
    .err()
    .expect("an out-of-range untyped interpolation must not fold");
    let source_id = failure
        .source_database
        .as_ref()
        .expect("the direct service should retain its finalized source database")
        .get_by_canonical_path(&source_path)
        .expect("the direct source should remain registered")
        .id;
    drop(style_directives);
    fs::write(&source_path, "mutated direct template\n")
        .expect("the diagnosed direct source should be replaced");

    let mut accumulator = BoundaryAccumulator::new();
    let install = failure.append_to_boundary(&mut accumulator);
    let failure: crate::compiler_frontend::compiler_errors::CompilationResult<()> = accumulator
        .finish(install)
        .map(crate::compiler_frontend::compiler_errors::CompilationOutcome::Diagnosed);
    let Ok(crate::compiler_frontend::compiler_errors::CompilationOutcome::Diagnosed(reports)) =
        &failure
    else {
        panic!("direct interpolation failure should produce a diagnosed result");
    };
    assert_eq!(
        reports
            .iter()
            .map(|(_, view)| view.reason_key())
            .collect::<Vec<_>>(),
        [Some("invalid_number_literal.outside_fixed_scalar_range")],
        "the I32 default must diagnose the out-of-range interpolation literal",
    );
    assert_eq!(
        reports
            .iter()
            .map(|(_, view)| {
                view.family_view::<InvalidNumberLiteralView>()
                    .expect("number literal diagnostic should retain typed facts")
                    .scalar
            })
            .collect::<Vec<_>>(),
        [Some(FixedScalar::I32)],
        "the overflowing default interpolation must target I32",
    );
    let (report, view) = reports
        .iter()
        .next()
        .expect("the direct interpolation failure should produce a diagnostic");
    let span = match view.primary_site() {
        crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Local(span) => {
            span
        }
        _ => panic!("the direct diagnostic should own a local source span"),
    };
    assert_eq!(span.source(), source_id);
    let range = span.byte_range(report.context());
    assert!(
        range.start() > 4 * 1024 * 1024,
        "the diagnostic should resolve through a span beyond the inline start limit"
    );
    assert!(
        span.local().is_extended(),
        "the direct diagnostic must actually use extended-span encoding"
    );
    assert_eq!(
        &source_code[range.start() as usize..range.end() as usize],
        "3_000_000_000",
        "the direct service tail should retain the exact diagnostic span"
    );
    let rendered = render_compilation_result_html(&failure, directory.path());
    assert!(rendered.contains(r#"<span class="source-line">[:[3_000_000_000]]</span>"#));
    assert!(!rendered.contains("mutated direct template"));
}

#[test]
fn bundle_request_folds_resource_site_root_and_nested_content_structurally() {
    let mut string_table = StringTable::new();
    let style_directives = StyleDirectiveRegistry::built_ins();

    let template_path = Path::new(TEMPLATE_PATH);
    let markdown_path = Path::new(MARKDOWN_PATH);
    // The template names a nested Markdown content source, a resource file and the site root.
    let template_source = format!(
        "{}# Intro\n\n[@docs/intro.md]\n\n[@assets/logo.svg] [@/]",
        "\n".repeat(5_000),
    );
    let markdown_source = format!("{}Nested intro body.", "\n".repeat(5_000));
    let mut source_files = SourceDatabase::build(
        [template_path, markdown_path],
        template_path,
        None,
        &mut string_table,
    )
    .expect("bundle source identities should build");
    let template_id = source_files
        .get_by_canonical_path(template_path)
        .expect("template source should have a source identity")
        .id;
    source_files
        .retain_text(template_id, template_source.to_owned())
        .expect("template source should retain its text");
    let markdown_id = source_files
        .get_by_canonical_path(markdown_path)
        .expect("markdown source should have a source identity")
        .id;
    source_files
        .retain_text(markdown_id, markdown_source.clone())
        .expect("markdown source should retain its text");
    let mut path_fork = source_files.fork_path_interner();

    let file_id = |source_files: &SourceDatabase, path: &Path| {
        source_files
            .get_by_canonical_path(path)
            .unwrap_or_else(|| panic!("bundle file {path:?} should have a source identity"))
            .id
    };

    let (prepared_template, mut template_span_builder) = prepare_bundle_source(
        &source_files,
        template_path,
        &template_source,
        &style_directives,
        &mut string_table,
        &mut path_fork,
    );
    let (prepared_markdown, mut markdown_span_builder) = prepare_bundle_source(
        &source_files,
        markdown_path,
        &markdown_source,
        &style_directives,
        &mut string_table,
        &mut path_fork,
    );
    let template_reference_span = prepared_template
        .structural_file_references
        .references()
        .iter()
        .find(|reference| reference.class == PreparedFileReferenceClass::ContentSource)
        .expect("prepared template should retain its nested content source span")
        .span;
    let source_prefix = "\n".repeat(2_000);
    let template_marker_span = SourceSpan::new(
        template_id,
        LocalSpan::exact(0, 2_000, &mut template_span_builder)
            .expect("the prepared template marker should fit its source span table"),
    );
    let markdown_marker_span = SourceSpan::new(
        markdown_id,
        LocalSpan::exact(0, 2_000, &mut markdown_span_builder)
            .expect("the prepared content marker should fit its source span table"),
    );
    // The bundle compiler forks from its source database, so publish the preparation fork's
    // complete path domain before handing that database to the bundle owner.
    source_files.adopt_path_builder(path_fork.fork_path_builder());

    // This is the Stage 0 fact the caller supplies: one content target, one resource source and
    // the site root's no-target outcome, keyed by the prepared occurrence identities.
    let mut resolved_file_references = ResolvedFileReferenceTable::new();
    for reference in prepared_template.structural_file_references.references() {
        let source_file = reference.source_file;
        let outcome = match reference.class {
            PreparedFileReferenceClass::ContentSource => {
                ResolvedFileReferenceOutcome::Target(ResolvedFileReferenceTarget::ContentSource {
                    source: file_id(&source_files, markdown_path),
                })
            }
            PreparedFileReferenceClass::ResourceFile => {
                ResolvedFileReferenceOutcome::Target(ResolvedFileReferenceTarget::ResourceSource {
                    source: ResourceSourceId::from_index(0),
                    owner_relative_path: portable_resource_path("assets/logo.svg"),
                })
            }
            PreparedFileReferenceClass::SiteRoot => ResolvedFileReferenceOutcome::NoPhysicalTarget,
            PreparedFileReferenceClass::SourceKindNoFileValue
            | PreparedFileReferenceClass::Extensionless => continue,
        };
        resolved_file_references
            .push(ResolvedFileReference {
                source_file,
                path_syntax: reference.path_syntax,
                class: reference.class,
                outcome,
            })
            .expect("bundle resolved rows should be unique");
    }

    let module_origin = direct_test_module_origin();
    let mut source_builder = SourceDatabaseBuilder::new(source_files);
    source_builder.retain_span_builder(template_id, template_span_builder);
    source_builder.retain_span_builder(markdown_id, markdown_span_builder);
    let bundle = MothTemplateFileValueBundle {
        prepared_entry: prepared_template,
        prepared_content_sources: vec![prepared_markdown],
        resolved_file_references,
        source_files: source_builder,
        module_origin: Some(module_origin.clone()),
    };

    let FoldedMothTemplate {
        content,
        module_resources,
        warnings,
        source_database,
    } = compile_moth_template_source(
        MothTemplateCompilationRequest {
            source_path: template_path,
            source_code: None,
            style_directives: &style_directives,
            file_value_resolution: Some(bundle),
        },
        &mut string_table,
    )
    .expect("a bundle-bearing template should fold against the resolved bundle");
    drop(style_directives);

    let expected_resource_origin = StableResourceOriginId::module_owned(
        module_origin,
        portable_resource_path("assets/logo.svg"),
    );
    let OwnedFoldedString::Pieces(pieces) = &content else {
        panic!("bundle content with resource and site-root values must stay structural");
    };
    assert!(
        pieces.contains(&OwnedFoldedStringPiece::Resource(
            expected_resource_origin.clone()
        )),
        "resource file value must keep its stable origin as a piece: {pieces:?}"
    );
    assert!(
        pieces.contains(&OwnedFoldedStringPiece::SiteRoot),
        "bare site root must stay a structural piece: {pieces:?}"
    );
    let resource_index = pieces
        .iter()
        .position(|piece| {
            piece == &OwnedFoldedStringPiece::Resource(expected_resource_origin.clone())
        })
        .expect("the returned content retains its resource");
    let site_root_index = pieces
        .iter()
        .position(|piece| piece == &OwnedFoldedStringPiece::SiteRoot)
        .expect("the returned content retains its site-root use");
    assert!(resource_index < site_root_index);
    let text = pieces
        .iter()
        .filter_map(|piece| match piece {
            OwnedFoldedStringPiece::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<String>();
    assert!(
        text.find("<h1>Intro</h1>")
            .expect("the returned text retains the template heading")
            < text
                .find("Nested intro body.")
                .expect("the returned text retains nested content"),
        "owned nested content keeps authored output order"
    );
    assert!(
        pieces.iter().any(|piece| matches!(
            piece,
            OwnedFoldedStringPiece::Text(text) if text.contains("<h1>Intro</h1>")
        )),
        "the template's own Markdown should fold into a text piece: {pieces:?}"
    );
    assert_eq!(
        content.into_text(),
        None,
        "structural content must not flatten unresolved pieces"
    );
    assert!(
        module_resources
            .origins()
            .iter()
            .any(|origin| origin.origin == expected_resource_origin),
        "the folded module's resource table must report the resolved origin as a source fact"
    );
    assert!(warnings.is_none());

    let template_id = source_database
        .get_by_canonical_path(template_path)
        .expect("folded bundle should retain the template source identity")
        .id;
    let markdown_id = source_database
        .get_by_canonical_path(markdown_path)
        .expect("folded bundle should retain the content source identity")
        .id;
    let template_marker_range = template_marker_span.byte_range(source_database.as_ref());
    assert_eq!(
        &template_source
            [template_marker_range.start() as usize..template_marker_range.end() as usize],
        source_prefix,
        "the finalized template source should resolve its retained extended span",
    );
    let template_reference_range = template_reference_span.byte_range(source_database.as_ref());
    assert!(
        template_reference_range.start() > 4_095,
        "the nested content reference should retain its high source offset"
    );
    let template_reference_text = &template_source
        [template_reference_range.start() as usize..template_reference_range.end() as usize];
    assert!(
        template_reference_text.contains("docs/intro.md"),
        "the finalized template span should resolve through its retained source table: {template_reference_text:?}"
    );
    let markdown_marker_range = markdown_marker_span.byte_range(source_database.as_ref());
    assert_eq!(
        &markdown_source
            [markdown_marker_range.start() as usize..markdown_marker_range.end() as usize],
        source_prefix,
        "the finalized prepared-content source should resolve its retained extended span",
    );
    assert_eq!(
        source_database.retained_text(template_id),
        Some(template_source.as_str()),
        "bundle folding must preserve the exact template snapshot",
    );
    assert_eq!(
        source_database.retained_text(markdown_id),
        Some(markdown_source.as_str()),
        "bundle folding must preserve the exact dependency snapshot",
    );
}

fn prepare_bundle_source(
    source_files: &SourceDatabase,
    source_path: &Path,
    source_code: &str,
    style_directives: &StyleDirectiveRegistry,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> (FileFrontendPrepareOutput, ExtendedSpanBuilder) {
    let source_id = source_files
        .get_by_canonical_path(source_path)
        .unwrap_or_else(|| panic!("bundle source {source_path:?} should have a source identity"))
        .id;
    let source = match source_path.extension() {
        Some(extension) if extension == "md" => {
            FrontendFilePrepareSource::PlainMarkdown { source_code }
        }
        _ => FrontendFilePrepareSource::MothTemplate { source_code },
    };

    let options = HeaderParseOptions::default();
    let context = FrontendFilePrepareContext {
        source_files,
        style_directives,
        options: &options,
    };
    let input = FrontendFilePrepareInput {
        source,
        source_id,
        span_builder: ExtendedSpanBuilder::new(),
        const_template_offset: 0,
        runtime_fragment_offset: 0,
    };
    let SourcePreparationDelta {
        span_builder,
        result,
        ..
    } = CompilerFrontend::prepare_file_frontend_local(&context, input, string_table, path_fork);
    let mut prepared = result.expect("bundle source preparation should succeed");
    prepared
        .freeze_path_syntax(string_table, path_fork)
        .expect("bundle source should freeze its path syntax");
    (prepared, span_builder)
}

fn direct_test_module_origin() -> StableModuleOriginIdentity {
    StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("site"),
        String::new(),
        ModuleRootRole::Normal,
    )
}

fn portable_resource_path(path: &str) -> PortableResourcePath {
    PortableResourcePath::from_relative_logical_path(std::path::Path::new(path))
        .expect("test resource path should be portable")
}
