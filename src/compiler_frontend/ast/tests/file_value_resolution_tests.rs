//! Fold-level regression tests for value-position content file references.
//!
//! A direct `.mtf` or `.md` value in a constant initializer must reuse the synthetic `content`
//! declaration that preparation creates for that file. These tests intentionally compare the
//! folded string identity, rather than only its text, so a second content constant or a
//! re-interned value cannot pass.

use crate::builder_surface::SourceFileKind;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceResolutions;
use crate::compiler_frontend::ast::ast_nodes::NodeKind;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValuePayload,
};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView,
};
use crate::compiler_frontend::ast::file_value_resolution::resolve_file_value;
use crate::compiler_frontend::ast::{
    Ast, ContextKind, FileValueResolutionServices, ScopeContext, Stage0ResolutionFacts,
    TopLevelDeclarationTable,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::{
    InvalidCompileTimePathCode, InvalidCompileTimePathView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
    InvalidExpressionView, InvalidPathView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, InvalidCompileTimePathReason, InvalidExpressionReason, PathKind,
};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::SourceTokenOwner;
use crate::compiler_frontend::headers::moth_template_prepare::prepare_moth_template_file;
use crate::compiler_frontend::headers::parse_file_headers::{
    FileRole, HeaderParseOptions, bind_module_headers, prepare_file_from_tokens,
    prepare_header_syntax,
};
use crate::compiler_frontend::headers::plain_markdown_prepare::{
    PlainMarkdownPrepareInput, prepare_plain_markdown_file,
};
use crate::compiler_frontend::module_compilation::FrontendOptions;
use crate::compiler_frontend::paths::file_references::{
    PreparedFileReferenceClass, ResolvedFileReference, ResolvedFileReferenceFailure,
    ResolvedFileReferenceOutcome, ResolvedFileReferenceTable, ResolvedFileReferenceTarget,
    ResourceSourceId,
};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOriginId,
};
use crate::compiler_frontend::public_interface::SourceProviderDependencySet;
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, FrozenIdentityHandle, LocalSpan, SourceDatabase, SourceId, SourceSpan,
};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::lexer::{TokenizeFailure, tokenize};
use crate::compiler_frontend::tokenizer::tokens::{TokenTag, TokenizerEntryMode};
use crate::compiler_frontend::value_mode::ValueMode;
use crate::compiler_frontend::{AstBuildRequest, CompilerFrontend};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

#[test]
fn moth_file_value_from_module_root_folds_to_target_content_constant() {
    let (ast, string_table, path_fork) =
        compile_fixture(&[("@entry.moth", "intro #= @docs/intro.mtf\n")], &[]);

    assert_file_value_reuses_content(&ast, &string_table, &path_fork, "docs/intro.mtf/content");
}

#[test]
fn ordered_string_construction_keeps_resource_pieces_at_two_placements() {
    use crate::compiler_frontend::tests::ast_fixture_support::start_function_body;
    let (ast, _, _) = compile_fixture(
        &[(
            "@entry.moth",
            "labels #[String] = [:[@docs/intro.mtf][@docs/intro.md]]\nresult = labels\n",
        )],
        &[("docs/intro.md", "# Intro\n")],
    );
    let NodeKind::VariableDeclaration(decl) = &start_function_body(&ast)[0].kind else {
        panic!("expected result binding");
    };
    let initializer = ast
        .expressions
        .view(decl.value.initializer().expect("initializer"))
        .expect("result initializer");
    let value = match initializer.operation() {
        ExpressionOperationView::Reference(path) => {
            ast.const_values.value_for_path(&path).expect("const path")
        }
        ExpressionOperationView::Constant(value) => value,
        _ => panic!("expected a folded collection"),
    };
    let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(value) else {
        panic!("ordered [String] must publish Collection, not a const template");
    };
    assert_eq!(items.len(), 2);
    for item in items {
        assert!(
            matches!(
                ast.const_values.payload(*item),
                Some(ConstValuePayload::String(_))
            ),
            "each placement should stay a folded string, not a const template"
        );
    }
}

#[test]
fn ordered_asset_interpolations_remain_distinct_resource_strings() {
    let (ast, _, _) = compile_fixture(
        &[(
            "@entry.moth",
            "labels #[String] = [:[@assets/first.svg][@assets/second.svg]]\n",
        )],
        &[],
    );
    let labels = ast
        .const_values
        .iter_module_constant_views()
        .find(|row| {
            matches!(
                ast.const_values.payload(row.id),
                Some(ConstValuePayload::Collection(_))
            )
        })
        .expect("the authored labels collection must fold");
    let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(labels.id) else {
        panic!("expected folded collection");
    };
    let [first, second] = items.as_slice() else {
        panic!("expected both resources");
    };
    let resources = [first, second].map(|id| {
        let Some(ConstValuePayload::String(ConstStringValue::Pieces(pieces))) =
            ast.const_values.payload(*id)
        else {
            panic!("an ordered string must retain its resource anchor");
        };
        let [ConstStringPiece::Resource(resource)] = pieces.as_slice() else {
            panic!("expected exactly one resource piece per constituent");
        };
        resource
    });
    assert_ne!(resources[0], resources[1]);
}

#[test]
fn moth_file_value_from_same_module_source_folds_to_target_content_constant() {
    let (ast, string_table, path_fork) = compile_fixture(
        &[
            ("@entry.moth", ""),
            ("helper.moth", "intro #= @docs/intro.mtf\n"),
        ],
        &[],
    );

    assert_file_value_reuses_content(&ast, &string_table, &path_fork, "docs/intro.mtf/content");
}

#[test]
fn markdown_file_value_folds_to_target_content_constant() {
    let (ast, string_table, path_fork) = compile_fixture(
        &[("@entry.moth", "intro #= @docs/intro.md\n")],
        &[("docs/intro.md", "# Intro\n\nRendered markdown body.\n")],
    );

    assert_file_value_reuses_content(&ast, &string_table, &path_fork, "docs/intro.md/content");
}

#[test]
fn resource_file_value_folds_to_one_resource_piece_with_owner_relative_origin() {
    let owner_relative_path = portable_resource_path("vendor/drawing.js");
    let module_origin = test_module_origin();
    let (expression, expressions, constants, module_resources, _) = resolve_file_value_fixture(
        "@vendor/drawing.js",
        PreparedFileReferenceClass::ResourceFile,
        ResolvedFileReferenceOutcome::Target(ResolvedFileReferenceTarget::ResourceSource {
            source: ResourceSourceId::from_index(0),
            owner_relative_path: owner_relative_path.clone(),
        }),
    )
    .expect("resource value should resolve");

    let pieces = structural_string_pieces(expression, &expressions, &constants);
    let [ConstStringPiece::Resource(resource)] = pieces.as_slice() else {
        panic!("resource value should fold to exactly one Resource piece: {pieces:?}");
    };
    let expected_origin = StableResourceOriginId::module_owned(module_origin, owner_relative_path);
    assert_eq!(
        module_resources
            .borrow()
            .try_origin(*resource)
            .expect("resource handle should be interned")
            .origin,
        expected_origin
    );
}

#[test]
fn bare_site_root_file_value_folds_to_one_site_root_piece() {
    let (expression, expressions, constants, module_resources, _) = resolve_file_value_fixture(
        "@/",
        PreparedFileReferenceClass::SiteRoot,
        ResolvedFileReferenceOutcome::NoPhysicalTarget,
    )
    .expect("site root value should resolve");

    assert_eq!(
        structural_string_pieces(expression, &expressions, &constants),
        [ConstStringPiece::SiteRoot],
    );
    assert!(
        module_resources.borrow().origins().is_empty(),
        "site root should not intern a resource origin"
    );
}

#[test]
fn extensionless_file_value_reports_typed_diagnostic() {
    let result = resolve_file_value_fixture(
        "@docs/intro",
        PreparedFileReferenceClass::Extensionless,
        ResolvedFileReferenceOutcome::NoPhysicalTarget,
    );

    assert_invalid_expression_reason(result, InvalidExpressionReason::ExtensionlessFileValue);
}

#[test]
fn moth_file_value_reports_typed_no_value_diagnostic() {
    let result = resolve_file_value_fixture(
        "@helpers.moth",
        PreparedFileReferenceClass::SourceKindNoFileValue,
        ResolvedFileReferenceOutcome::NoPhysicalTarget,
    );

    assert_invalid_expression_reason(result, InvalidExpressionReason::MothFileHasNoValue);
}

#[test]
fn rooted_file_value_with_suffix_reports_only_root_slash_diagnostic() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_path = path_fork
        .try_intern_portable_path("@entry.moth", &mut string_table)
        .expect("test path fits");
    let mut span_builder = ExtendedSpanBuilder::new();
    let error = match tokenize(
        "@/logo.svg",
        source_path,
        TokenizerEntryMode::SourceFile,
        &StyleDirectiveRegistry::built_ins(),
        &mut string_table,
        &mut path_fork,
        crate::compiler_frontend::source::SourceId::COMPILATION_ROOT,
        &mut span_builder,
    ) {
        Ok(_) => panic!("a public root path cannot have a suffix"),
        Err(TokenizeFailure::Diagnosed(diagnostic)) => diagnostic,
        Err(TokenizeFailure::Infrastructure(error)) => {
            panic!("file-value fixture tokenization encountered infrastructure failure: {error:?}")
        }
    };

    let compact = compact_bag_for_test(DiagnosticBag::from(error), None);
    let diagnostic = compact.first().expect("tokenizer emits one diagnostic");
    let facts = diagnostic
        .family_view::<InvalidPathView>()
        .expect("root-path suffix should retain its typed path fact");
    assert_eq!(facts.path_kind, PathKind::OnlyRootSlashSupported);
}

#[test]
fn resource_file_value_in_struct_field_default_resolves_to_one_resource_piece() {
    let (ast, string_table, path_fork) = compile_fixture(
        &[(
            "@entry.moth",
            "Drawing = (\n    drawing_url String = @vendor/drawing.js,\n)\nvalue #= Drawing()\n",
        )],
        &[],
    );

    let value_row = ast
        .const_values
        .iter_module_constant_views()
        .find(|row| {
            path_fork
                .component(*row.path)
                .map(|id| string_table.resolve(id))
                == Some("value")
        })
        .expect("struct constructor constant should exist");
    let ConstValuePayload::Record(fields) = ast
        .const_values
        .payload(value_row.id)
        .expect("struct constructor value should be stored")
    else {
        panic!("struct constructor should fold to a record");
    };
    let field = fields
        .iter()
        .find(|field| {
            path_fork
                .component(field.name)
                .map(|id| string_table.resolve(id))
                == Some("drawing_url")
        })
        .expect("resource field should be present in struct constructor");
    let ConstValuePayload::String(ConstStringValue::Pieces(pieces)) = ast
        .const_values
        .payload(field.value)
        .expect("resource field default should be stored")
    else {
        panic!("resource field default should fold to a structural string");
    };
    assert!(
        matches!(pieces.as_slice(), [ConstStringPiece::Resource(_)]),
        "struct field default should fold to exactly one Resource piece: {pieces:?}",
    );
}

#[test]
fn resource_file_value_in_function_parameter_default_resolves_through_stage_zero() {
    let (ast, string_table, path_fork) = compile_fixture(
        &[(
            "@entry.moth",
            "draw {drawing_url String = @vendor/drawing.js  -> String:\n    return \"ok\"\n}\n",
        )],
        &[],
    );
    let function = ast.nodes.iter().find_map(|node| match &node.kind {
        NodeKind::Function(path, signature, _)
            if path_fork
                .component(*path)
                .map(|id| string_table.resolve(id))
                == Some("draw") =>
        {
            Some(signature)
        }
        _ => None,
    });
    let parameter = function
        .and_then(|signature| {
            signature.parameters.iter().find(|parameter| {
                path_fork
                    .component(parameter.id)
                    .map(|id| string_table.resolve(id))
                    == Some("drawing_url")
            })
        })
        .expect("function parameter default should be retained in the AST signature");
    let default = parameter
        .default
        .expect("function parameter default should be retained in the AST signature");
    let ConstValuePayload::String(ConstStringValue::Pieces(pieces)) = ast
        .const_values
        .payload(default)
        .expect("function parameter default should be stored")
    else {
        panic!("function parameter default should fold to a structural string");
    };
    assert!(
        matches!(pieces.as_slice(), [ConstStringPiece::Resource(_)]),
        "function parameter default should fold to exactly one Resource piece: {pieces:?}",
    );
}

#[test]
fn content_file_value_behind_child_module_boundary_surfaces_stage0_diagnostic() {
    // Stage 0 owns the module-boundary verdict, so this fixture hands the value lane the settled
    // rejection row directly. The value site must surface Stage 0's diagnostic verbatim instead
    // of resolving the path or inventing a target.
    let mut boundary_strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let result = resolve_file_value_fixture(
        "@child/existing.mtf",
        PreparedFileReferenceClass::ContentSource,
        ResolvedFileReferenceOutcome::Diagnostic(
            ResolvedFileReferenceFailure::InvalidCompileTimePath {
                path: path_fork
                    .try_intern_portable_path("child/existing.mtf", &mut boundary_strings)
                    .expect("test path fits"),
                reason: InvalidCompileTimePathReason::EscapesModuleBoundary,
                span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
            },
        ),
    );

    assert_surfaced_stage0_boundary_diagnostic(
        result,
        InvalidCompileTimePathReason::EscapesModuleBoundary,
    );
}

#[test]
fn resource_file_value_behind_support_facade_surfaces_stage0_diagnostic() {
    let mut boundary_strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let result = resolve_file_value_fixture(
        "@support/existing.svg",
        PreparedFileReferenceClass::ResourceFile,
        ResolvedFileReferenceOutcome::Diagnostic(
            ResolvedFileReferenceFailure::InvalidCompileTimePath {
                path: path_fork
                    .try_intern_portable_path("support/existing.svg", &mut boundary_strings)
                    .expect("test path fits"),
                reason: InvalidCompileTimePathReason::EscapesModuleBoundary,
                span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
            },
        ),
    );

    assert_surfaced_stage0_boundary_diagnostic(
        result,
        InvalidCompileTimePathReason::EscapesModuleBoundary,
    );
}

/// Build the smallest multi-file module that exercises Stage 0's resolved-reference handoff and
/// the complete header/dependency/AST pipeline. The fixture resolver is intentionally represented
/// by the resolved table below: this keeps the test focused on the AST contract and avoids any
/// filesystem work in value-position resolution.
fn compile_fixture(
    moth_files: &[(&str, &str)],
    markdown_files: &[(&str, &str)],
) -> (Ast, StringTable, PathInternerFork) {
    let templates = [("docs/intro.mtf", "shared body")];
    let entry_path = PathBuf::from("@entry.moth");

    let all_paths = moth_files
        .iter()
        .map(|(path, _)| PathBuf::from(path))
        .chain(templates.iter().map(|(path, _)| PathBuf::from(path)))
        .chain(markdown_files.iter().map(|(path, _)| PathBuf::from(path)))
        .collect::<Vec<_>>();

    let mut string_table = StringTable::new();
    let source_files = Arc::new(
        SourceDatabase::build(all_paths.iter(), &entry_path, None, &mut string_table)
            .expect("fixture source identities should build"),
    );
    let mut path_fork = source_files.fork_path_interner();
    let file_id_for = |path: &str| {
        source_files
            .get_by_canonical_path(&PathBuf::from(path))
            .map(|identity| identity.id)
            .unwrap_or_else(|| panic!("fixture file {path} should have a source identity"))
    };

    let style_directives = StyleDirectiveRegistry::built_ins();
    let options = HeaderParseOptions {
        selected_file: Some((file_id_for("@entry.moth"), FileRole::ActiveEntryRoot)),
        ..Default::default()
    };
    let mut prepared_outputs =
        Vec::with_capacity(moth_files.len() + templates.len() + markdown_files.len());

    for (path, source) in moth_files {
        let path_buf = PathBuf::from(path);
        let interned_path = path_fork
            .try_intern_filesystem_path(&path_buf, &mut string_table)
            .expect("test path should be UTF-8");
        let mut span_builder = ExtendedSpanBuilder::new();
        let lexed = tokenize(
            source,
            interned_path,
            TokenizerEntryMode::SourceFile,
            &style_directives,
            &mut string_table,
            &mut path_fork,
            file_id_for(path),
            &mut span_builder,
        )
        .expect("Moth tokenization should succeed");
        let owner = SourceTokenOwner::new(lexed.tokens);
        let path_syntax = lexed.path_syntax;
        let output = prepare_file_from_tokens(
            owner,
            interned_path,
            path_syntax,
            &options,
            &mut string_table,
            0,
            0,
            &mut span_builder,
            &mut path_fork,
        )
        .expect("Moth header preparation should succeed");

        prepared_outputs.push(output);
    }

    for (path, source) in templates {
        let path_buf = PathBuf::from(path);
        let interned_path = path_fork
            .try_intern_filesystem_path(&path_buf, &mut string_table)
            .expect("test path should be UTF-8");
        let entry_mode = TokenizerEntryMode::for_source_file_kind(SourceFileKind::MothTemplate)
            .expect("Moth template has a tokenizer entry mode");
        let mut span_builder = ExtendedSpanBuilder::new();
        let lexed = tokenize(
            source,
            interned_path,
            entry_mode,
            &style_directives,
            &mut string_table,
            &mut path_fork,
            file_id_for(path),
            &mut span_builder,
        )
        .expect("Moth template tokenization should succeed");
        let owner = SourceTokenOwner::new(lexed.tokens);
        let path_syntax = lexed.path_syntax;

        let mut output = prepare_moth_template_file(
            owner,
            interned_path,
            path_syntax,
            &style_directives,
            &mut string_table,
            &mut path_fork,
        )
        .expect("Moth template preparation should succeed");
        output
            .freeze_path_syntax(&string_table, &mut path_fork)
            .expect("prepared template should satisfy the path invariant");
        prepared_outputs.push(output);
    }

    for (path, source) in markdown_files {
        let path_buf = PathBuf::from(path);
        let interned_path = path_fork
            .try_intern_filesystem_path(&path_buf, &mut string_table)
            .expect("test path should be UTF-8");
        let mut output = prepare_plain_markdown_file(
            PlainMarkdownPrepareInput {
                source_code: source,
                source_file: interned_path,
                file_id: file_id_for(path),
            },
            &mut string_table,
            &mut path_fork,
        )
        .expect("plain Markdown preparation should succeed");
        output
            .freeze_path_syntax(&string_table, &mut path_fork)
            .expect("prepared markdown should satisfy the path invariant");
        prepared_outputs.push(output);
    }

    let mut resolved_references = ResolvedFileReferenceTable::new();
    let mut resource_source_index = 0;

    for output in &prepared_outputs {
        for reference in output.structural_file_references.iter() {
            let source_file = reference.source_file;
            let authored_path_id = output
                .path_syntax
                .table()
                .try_path(reference.path_syntax)
                .expect("prepared reference should point into its path table")
                .root;
            let mut path_scratch = Vec::new();
            let authored_path =
                path_fork.render_portable(authored_path_id, &string_table, &mut path_scratch);
            let outcome = match reference.class {
                PreparedFileReferenceClass::ContentSource => {
                    let target_path = PathBuf::from(&authored_path);
                    let target = source_files
                        .get_by_canonical_path(&target_path)
                        .map(|identity| identity.id)
                        .unwrap_or_else(|| panic!("content target {target_path:?} should exist"));
                    ResolvedFileReferenceOutcome::Target(
                        ResolvedFileReferenceTarget::ContentSource { source: target },
                    )
                }
                PreparedFileReferenceClass::ResourceFile => {
                    let owner_relative_path = portable_resource_path(&authored_path);
                    let source = ResourceSourceId::from_index(resource_source_index);
                    resource_source_index += 1;
                    ResolvedFileReferenceOutcome::Target(
                        ResolvedFileReferenceTarget::ResourceSource {
                            source,
                            owner_relative_path,
                        },
                    )
                }
                PreparedFileReferenceClass::SiteRoot => {
                    ResolvedFileReferenceOutcome::NoPhysicalTarget
                }
                PreparedFileReferenceClass::SourceKindNoFileValue
                | PreparedFileReferenceClass::Extensionless => continue,
            };
            resolved_references
                .push(ResolvedFileReference {
                    source_file,
                    path_syntax: reference.path_syntax,
                    class: reference.class,
                    outcome,
                })
                .expect("fixture resolved rows should be unique");
        }
    }

    let prepared_syntax = prepare_header_syntax(
        &mut prepared_outputs,
        &mut string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut path_fork,
    )
    .expect("header syntax preparation should succeed");
    let external_package_registry = Arc::new(ExternalPackageRegistry::new());
    let headers = bind_module_headers(
        prepared_syntax,
        &external_package_registry,
        ExternalImportSourceResolutions::default(),
        &SourceProviderDependencySet::default(),
        None,
        source_files.as_ref(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("header binding should succeed");

    let mut frontend = CompilerFrontend::new(
        FrontendOptions::default(),
        string_table,
        path_fork,
        &style_directives,
        &external_package_registry,
        None,
        &source_files,
    );
    let sorted = frontend
        .sort_headers(headers, &resolved_references)
        .expect("header sorting should succeed");
    let ast = frontend
        .headers_to_ast(
            AstBuildRequest {
                sorted,
                module_anchor_path: &entry_path,
                synthesizes_entry_start: true,
                capacity_estimate: Default::default(),
                resolved_file_references: resolved_references,
                module_origin: Some(test_module_origin()),
                source_module_origins: None,
                public_source_trait_origins: Arc::default(),
                build_config_values: Arc::new(Default::default()),
                builder_root_slots: None,
                provider_materialisations: None,
            },
            #[cfg(feature = "timers")]
            None,
        )
        .expect("AST construction should succeed")
        .ast;

    (ast, frontend.string_table, frontend.path_fork)
}

fn assert_file_value_reuses_content(
    ast: &Ast,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
    content_constant_suffix: &str,
) {
    let mut path_scratch = Vec::new();
    let content_id = ast
        .const_values
        .iter_module_constant_views()
        .find(|row| {
            path_fork
                .component(*row.path)
                .map(|id| string_table.resolve(id))
                == Some("content")
                && path_fork
                    .render_portable(*row.path, string_table, &mut path_scratch)
                    .ends_with(content_constant_suffix)
        })
        .expect("synthetic content constant should exist")
        .id;
    let file_value_id = ast
        .const_values
        .iter_module_constant_views()
        .find(|row| {
            path_fork
                .component(*row.path)
                .map(|id| string_table.resolve(id))
                == Some("intro")
        })
        .expect("file-value constant should exist")
        .id;

    let content_string = ast
        .const_values
        .string_value(content_id)
        .expect("synthetic content should fold to a string");
    let file_value_string = ast
        .const_values
        .string_value(file_value_id)
        .expect("file-value initializer should fold to a string");
    assert_eq!(
        file_value_string, content_string,
        "file-value constant must reuse the synthetic content StringId"
    );
}

/// The resolved expression, the builder it was appended into, and the stores that resolution
/// read or wrote, as returned by the file-value fixture.
type FileValueFixtureOutput = (
    ExprId,
    AstExpressionBuilder,
    crate::compiler_frontend::ast::const_values::store::ConstValueStore,
    Rc<RefCell<ModuleResourceTable>>,
    StableModuleOriginIdentity,
);

fn resolve_file_value_fixture(
    source: &str,
    class: PreparedFileReferenceClass,
    outcome: ResolvedFileReferenceOutcome,
) -> Result<FileValueFixtureOutput, ExpressionParseError> {
    let mut string_table = StringTable::new();
    let source_path_buf = PathBuf::from("@entry.moth");
    let source_files = Arc::new(
        SourceDatabase::build(
            std::iter::once(&source_path_buf),
            &source_path_buf,
            None,
            &mut string_table,
        )
        .expect("fixture source identity should build"),
    );
    let mut path_fork = source_files.fork_path_interner();
    let source_file = source_files
        .get_by_canonical_path(&source_path_buf)
        .expect("fixture source identity should be present")
        .id;
    let source_path = path_fork
        .try_intern_filesystem_path(&source_path_buf, &mut string_table)
        .expect("fixture source path should be UTF-8");
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut span_builder = ExtendedSpanBuilder::new();
    let lexed = tokenize(
        source,
        source_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        source_file,
        &mut span_builder,
    )
    .expect("file-value fixture should tokenize");
    let mut canonical_owner = lexed.tokens;
    let mut path_syntax = lexed.path_syntax;
    Arc::get_mut(&mut path_syntax)
        .expect("file-value fixture path syntax must be uniquely owned")
        .freeze();
    Arc::get_mut(&mut canonical_owner)
        .expect("file-value fixture tokens must be uniquely owned")
        .attach_shared_path_syntax(path_syntax);
    let path_token_index = canonical_owner
        .shapes()
        .iter()
        .position(|shape| shape.tag() == TokenTag::PATH)
        .expect("file-value fixture should contain a path token");
    let path_syntax_id = canonical_owner
        .shapes()
        .get(path_token_index)
        .and_then(|shape| shape.path_syntax_id())
        .expect("file-value fixture path token should carry a syntax handle");
    let mut resolved_references = ResolvedFileReferenceTable::new();
    resolved_references
        .push(ResolvedFileReference {
            source_file,
            path_syntax: path_syntax_id,
            class,
            outcome,
        })
        .expect("fixture resolved row should be unique");

    let module_origin = test_module_origin();
    let module_resources = Rc::new(RefCell::new(ModuleResourceTable::new()));
    let context = ScopeContext::new_for_tests(
        ContextKind::Expression,
        source_path,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    )
    .with_file_value_resolution(Rc::new(FileValueResolutionServices {
        stage0_resolution_facts: Some(Arc::new(Stage0ResolutionFacts::ordinary(
            resolved_references,
            Arc::clone(&source_files),
        ))),
        module_resources: Rc::clone(&module_resources),
        qualified_reference_targets: Arc::default(),
        module_origin: Some(module_origin.clone()),
        literal_domain: None,
        public_source_trait_origins: Arc::default(),
        frozen_identity_handle: FrozenIdentityHandle::new(),
    }))
    .with_declaring_file_id(source_file);

    let canonical_range = canonical_owner
        .full_range()
        .expect("file-value fixture should expose canonical source range");
    let mut cursor = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("file-value fixture should expose an AST cursor");
    cursor
        .set_position(path_token_index)
        .expect("file-value fixture path position must remain in canonical range");
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values =
        crate::compiler_frontend::ast::const_values::store::ConstValueStore::default();
    let expression = resolve_file_value(
        path_syntax_id,
        &cursor,
        &context,
        &mut crate::compiler_frontend::datatypes::environment::TypeEnvironment::new(),
        &mut expression_builder,
        &mut const_values,
        &ValueMode::ImmutableOwned,
        crate::compiler_frontend::ast::field_access::StoredTemplateUse::ORDINARY,
        &mut string_table,
        &mut path_fork,
    )?;

    Ok((
        expression.id(),
        expression_builder,
        const_values,
        module_resources,
        module_origin,
    ))
}

fn structural_string_pieces(
    expression: ExprId,
    expressions: &AstExpressionBuilder,
    constants: &crate::compiler_frontend::ast::const_values::store::ConstValueStore,
) -> Vec<ConstStringPiece> {
    use crate::compiler_frontend::ast::expressions::expression_store::ExpressionOperationView;
    let ExpressionOperationView::Constant(value) = expressions
        .view(expression)
        .expect("file-value expression belongs to builder")
        .operation()
    else {
        panic!("expected structural string, got non-constant file value");
    };
    let ConstValuePayload::String(ConstStringValue::Pieces(pieces)) = constants
        .payload(value)
        .expect("file-value constant has content")
    else {
        panic!("expected structural string, got non-piece file value");
    };
    pieces.clone()
}

fn assert_invalid_expression_reason(
    result: Result<FileValueFixtureOutput, ExpressionParseError>,
    expected_reason: InvalidExpressionReason,
) {
    let error = result.expect_err("invalid file value should produce a diagnostic");
    let ExpressionParseError::Diagnostic(diagnostic) = error else {
        panic!("expected user diagnostic, found infrastructure error: {error:?}")
    };
    let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let diagnostic = compact
        .first()
        .expect("invalid file value emits one diagnostic");
    let facts = diagnostic
        .family_view::<InvalidExpressionView>()
        .expect("invalid file value should retain typed expression facts");
    assert_eq!(facts.reason, expected_reason);
}

fn test_module_origin() -> StableModuleOriginIdentity {
    StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("file-value-tests"),
        String::new(),
        ModuleRootRole::Normal,
    )
}

fn assert_surfaced_stage0_boundary_diagnostic(
    result: Result<FileValueFixtureOutput, ExpressionParseError>,
    expected_reason: InvalidCompileTimePathReason,
) {
    let error = result.expect_err("a boundary-rejected file value must not resolve");
    let ExpressionParseError::Diagnostic(diagnostic) = error else {
        panic!("expected user diagnostic, found infrastructure error: {error:?}")
    };
    let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let diagnostic = compact
        .first()
        .expect("Stage 0 boundary failure emits one diagnostic");
    let facts = diagnostic
        .family_view::<InvalidCompileTimePathView>()
        .expect("Stage 0 failure should retain typed compile-time path facts");
    assert_eq!(
        facts.reason,
        InvalidCompileTimePathCode::of(&expected_reason)
    );
}

fn portable_resource_path(path: &str) -> PortableResourcePath {
    PortableResourcePath::from_relative_logical_path(Path::new(path))
        .expect("fixture resource path should be relative and portable")
}
