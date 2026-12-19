//! Shared fixtures for constructing templates from source. Publish the tokenised
//! source before parsing so diagnostics and folded output refer to the same
//! input. The context helpers select constant or runtime parsing. The composed
//! wrapper fixture shares one TIR store between the wrapper and its application
//! so tests can inspect the same tree that folding consumes.
//!
//! `head_tests` covers head parsing and control flow. The directive suites
//! cover head items and formatters. `parser_tir_tests` inspects parser output,
//! while `tir/tests` can build TIR directly to isolate store and view rules.
//! `slot_constant_tests` and `wrapper_tests` cover composition. The rendering,
//! Markdown and whitespace suites check the resulting text.

use super::*;
use crate::compiler_frontend::ast::ast_nodes::Declaration;
use crate::compiler_frontend::ast::const_values::store::{ConstStringValue, ConstValueStore};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionView,
};
use crate::compiler_frontend::ast::templates::create_template_node::TemplatePathTables;
use crate::compiler_frontend::ast::templates::template::{TemplateSegmentOrigin, TemplateType};
use crate::compiler_frontend::ast::templates::template_folding::{
    TemplateEmission, TemplateFoldResult,
};
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrNodeId, TemplateIrNodeKind, TemplateIrStore, TemplatePreparationMode,
    TemplatePreparationOutcome, TemplateTirPhase, TirView, fold_prepared_template,
    prepare_tir_view,
};
use crate::compiler_frontend::ast::{ContextKind, ScopeContext, TopLevelDeclarationTable};
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    InvalidTemplateStructureCode, InvalidTemplateStructureView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::{
    CompactDiagnosticBagForTest, compact_bag_for_test,
};
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::render::{
    DiagnosticRenderContext, terminal, terse,
};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::SourceTokenOwner;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tests::ast_fixture_support::make_test_variable;
use crate::compiler_frontend::tokenizer::lexer::{LexedSource, TokenizeFailure, tokenize};
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TestSourceTokensBuilder, TokenIndex, TokenTag, TokenizerEntryMode,
};
use crate::compiler_frontend::value_mode::ValueMode;
use crate::compiler_tests::test_support::frontend_test_style_directives;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
struct TemplateSourceFixture {
    source_owner: SourceTokenOwner,
    source_path: PathId,
    opener_index: usize,
}

impl TemplateSourceFixture {
    fn canonical_owner(&self) -> Arc<SourceTokens> {
        Arc::clone(self.source_owner.tokens())
    }
}

fn publish_template_source(mut lexed: LexedSource) -> TemplateSourceFixture {
    let opener_index = (0..lexed.tokens.len())
        .find_map(|index| {
            let index = TokenIndex::try_from_index(index)?;
            let token = lexed.tokens.token(index).ok()?;
            (token.tag() == TokenTag::TEMPLATE_HEAD).then_some(index.index())
        })
        .expect("expected a template opener");

    // Template AST parsing is downstream of the prepared-file freeze boundary. Publish the
    // immutable path table on the sole canonical source owner instead of building a compatibility
    // token stream for the parser fixture.
    Arc::get_mut(&mut lexed.path_syntax)
        .expect("test lexer path table should be uniquely owned before publication")
        .freeze();
    Arc::get_mut(&mut lexed.tokens)
        .expect("test canonical token owner should be uniquely owned before publication")
        .attach_shared_path_syntax(Arc::clone(&lexed.path_syntax));
    let source_path = lexed.logical_path;
    let source_owner = SourceTokenOwner::new(lexed.tokens);

    TemplateSourceFixture {
        source_owner,
        source_path,
        opener_index,
    }
}

fn template_tokens_from_source(
    source: &str,
    string_table: &mut StringTable,
    span_builder: &mut ExtendedSpanBuilder,
    path_fork: &mut PathInternerFork,
) -> TemplateSourceFixture {
    let style_directives = frontend_test_style_directives();
    template_tokens_from_source_with_style_directives(
        source,
        &style_directives,
        string_table,
        span_builder,
        path_fork,
    )
}

fn template_tokens_from_source_with_style_directives(
    source: &str,
    style_directives: &StyleDirectiveRegistry,
    string_table: &mut StringTable,
    span_builder: &mut ExtendedSpanBuilder,
    path_fork: &mut PathInternerFork,
) -> TemplateSourceFixture {
    let lexed = tokenize(
        source,
        path_fork
            .try_intern_portable_path("main.moth/#const_template0", string_table)
            .expect("test path fits"),
        TokenizerEntryMode::SourceFile,
        style_directives,
        string_table,
        path_fork,
        crate::compiler_frontend::source::SourceId::COMPILATION_ROOT,
        span_builder,
    )
    .expect("tokenization should succeed");
    publish_template_source(lexed)
}

fn with_test_path_context(
    context: ScopeContext,
    source_scope: &PathId,
    style_directives: &StyleDirectiveRegistry,
) -> ScopeContext {
    context
        .with_style_directives(style_directives)
        .with_source_file_scope(source_scope.to_owned())
}

fn new_constant_context(scope: PathId, path_fork: &PathInternerFork) -> ScopeContext {
    let style_directives = frontend_test_style_directives();
    new_constant_context_with_style_directives(scope, &style_directives, path_fork)
}

/// Builds the independent constant context a const-required template owns.
///
/// WHY: emission gives a const template a fresh root scope, and a const-required template owns its
///      numeric boundary so retained positions complete inside construction. Tests must match that
///      ownership instead of joining a parent body's domain.
fn new_constant_context_with_style_directives(
    scope: PathId,
    style_directives: &StyleDirectiveRegistry,
    path_fork: &PathInternerFork,
) -> ScopeContext {
    with_test_path_context(
        ScopeContext::new_for_tests(
            ContextKind::Constant,
            scope.to_owned(),
            Rc::new(TopLevelDeclarationTable::new(vec![], path_fork)),
            Arc::new(ExternalPackageRegistry::default()),
            0,
        ),
        &scope,
        style_directives,
    )
}

fn fold_template_in_context(
    template: &Template,
    context: &ScopeContext,
    string_table: &mut StringTable,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> StringId {
    // Every caller supplies a parser-emitted or direct module-local TIR
    // reference, so folding never needs a content-finalizer fallback here.

    let mut fold_context =
        context.new_tir_fold_context(string_table, expression_builder, const_values);
    fold_template_with_fold_context(
        template,
        &context.template_ir_store,
        &mut fold_context,
        TemplatePreparationMode::Value,
    )
    .expect("template should fold")
}

fn fold_template_with_fold_context(
    template: &Template,
    store_handle: &Rc<RefCell<TemplateIrStore>>,
    fold_context: &mut crate::compiler_frontend::ast::templates::template_folding::TirFoldContext<
        '_,
    >,
    preparation_mode: TemplatePreparationMode,
) -> Result<StringId, crate::compiler_frontend::ast::templates::error::TemplateError> {
    let store = store_handle.borrow();
    let reference = &template.tir_reference;
    let view = TirView::with_minimum_phase(
        &store,
        reference.root,
        reference.phase,
        TemplateTirPhase::Composed,
        reference.context,
    )?;
    let prepared = prepare_tir_view(
        &view,
        &*fold_context.expression_builder,
        &*fold_context.const_values,
        preparation_mode,
        fold_context.external_package_registry,
    )?;
    if !matches!(prepared.outcome, TemplatePreparationOutcome::Foldable) {
        panic!("test template expected to be foldable")
    }
    // This test helper returns only rendered text for parser assertions.
    let TemplateFoldResult { emission, .. } =
        fold_prepared_template(&prepared, view, fold_context)?;
    match emission {
        TemplateEmission::Output(ConstStringValue::Text(output)) => Ok(output),
        TemplateEmission::Output(ConstStringValue::Pieces(_)) => {
            panic!("structural emission reached a text-only test helper")
        }
        TemplateEmission::NoOutput => Ok(fold_context.string_table.intern("")),
        TemplateEmission::Collection { .. } => {
            panic!("ordered collection emission reached a text-only test helper")
        }
    }
}

fn effective_tir_style(template: &Template, context: &ScopeContext) -> Style {
    let reference = &template.tir_reference;
    let store = context.template_ir_store.borrow();
    let view = TirView::new(&store, reference.root, reference.phase, reference.context)
        .expect("template reference should resolve through its module TIR store");
    let template_ir = view
        .root_template()
        .expect("template TIR entry should remain available");

    template_ir.style.clone()
}

fn effective_tir_kind(template: &Template, context: &ScopeContext) -> TemplateType {
    let store = context.template_ir_store.borrow();
    store
        .get_template(template.tir_reference.root)
        .expect("template TIR entry should remain available")
        .kind
        .clone()
}

fn runtime_template_context(
    scope: &PathId,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> ScopeContext {
    let style_directives = frontend_test_style_directives();
    runtime_template_context_with_style_directives(
        scope,
        &style_directives,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    )
}

fn runtime_template_context_with_style_directives(
    scope: &PathId,
    style_directives: &StyleDirectiveRegistry,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> ScopeContext {
    let value_name = string_table.intern("value");
    let value = expression_builder
        .string_slice(
            const_values,
            string_table.intern("dynamic"),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("test string slice should construct")
        .id();
    let declaration = make_test_variable(
        path_fork
            .try_intern_child(*scope, value_name)
            .expect("test path fits"),
        value,
        expression_builder,
    );

    with_test_path_context(
        ScopeContext::new_for_tests(
            ContextKind::Template,
            scope.to_owned(),
            Rc::new(TopLevelDeclarationTable::new(vec![declaration], path_fork)),
            Arc::new(ExternalPackageRegistry::default()),
            0,
        ),
        scope,
        style_directives,
    )
}

fn constant_template_context(
    scope: &PathId,
    declarations: &[Declaration],
    path_fork: &PathInternerFork,
) -> ScopeContext {
    let style_directives = frontend_test_style_directives();
    constant_template_context_with_style_directives(
        scope,
        declarations,
        &style_directives,
        path_fork,
    )
}

fn constant_template_context_with_style_directives(
    scope: &PathId,
    declarations: &[Declaration],
    style_directives: &StyleDirectiveRegistry,
    path_fork: &PathInternerFork,
) -> ScopeContext {
    with_test_path_context(
        ScopeContext::new_for_tests(
            ContextKind::Constant,
            scope.to_owned(),
            Rc::new(TopLevelDeclarationTable::new(
                declarations.to_vec(),
                path_fork,
            )),
            Arc::new(ExternalPackageRegistry::default()),
            0,
        ),
        scope,
        style_directives,
    )
}

fn folded_template_output(source: &str) -> String {
    let style_directives = frontend_test_style_directives();
    folded_template_output_with_style_directives(source, &style_directives)
}

fn folded_template_output_with_style_directives(
    source: &str,
    style_directives: &StyleDirectiveRegistry,
) -> String {
    let mut string_table = StringTable::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let fixture = template_tokens_from_source_with_style_directives(
        source,
        style_directives,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = fixture.source_path;
    let context =
        new_constant_context_with_style_directives(source_path, style_directives, &path_fork);
    let canonical_owner = fixture.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(fixture.opener_index)
        .expect("test token stream position must remain in canonical range");
    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    let template = Template::new_with_type_interner(
        &mut token_stream,
        source_path,
        &context,
        &mut type_interner,
        &mut expression_builder,
        &mut const_values,
        TemplatePosition::Value,
        crate::compiler_frontend::ast::templates::tir::TemplateReceivingEvidence::text(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("template should parse")
    .template;
    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    string_table.resolve(folded).to_owned()
}

fn template_parse_error(source: &str) -> String {
    let style_directives = frontend_test_style_directives();
    template_parse_error_with_style_directives(source, &style_directives)
}

fn template_parse_rendered_error_with_style_directives(
    source: &str,
    style_directives: &StyleDirectiveRegistry,
) -> String {
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = path_fork
        .try_intern_portable_path("main.moth/#const_template0", &mut string_table)
        .expect("test path fits");
    let fixture = match tokenize(
        source,
        scope,
        TokenizerEntryMode::SourceFile,
        style_directives,
        &mut string_table,
        &mut path_fork,
        crate::compiler_frontend::source::SourceId::COMPILATION_ROOT,
        &mut span_builder,
    ) {
        Ok(lexed) => publish_template_source(lexed),
        Err(TokenizeFailure::Diagnosed(diagnostic)) => {
            let compacted = compact_template_diagnostic(diagnostic);
            let view = compacted
                .first()
                .expect("template source diagnostic compacts to one record");
            return render_template_diagnostic(view, &string_table);
        }
        Err(TokenizeFailure::Infrastructure(error)) => {
            panic!("template fixture tokenization encountered infrastructure failure: {error:?}")
        }
    };
    let source_path = fixture.source_path;

    let context =
        new_constant_context_with_style_directives(source_path, style_directives, &path_fork);
    let canonical_owner = fixture.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(fixture.opener_index)
        .expect("test token stream position must remain in canonical range");
    let error = Template::new(
        &mut token_stream,
        source_path,
        &context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect_err("template should fail to parse");
    let diagnostic = expect_template_diagnostic(error);
    let view = diagnostic
        .first()
        .expect("template source diagnostic compacts to one record");
    render_template_diagnostic(view, &string_table)
}

/// Compact a single template source diagnostic for typed test assertions.
fn compact_template_diagnostic(diagnostic: DiagnosticDraft) -> CompactDiagnosticBagForTest {
    compact_bag_for_test(DiagnosticBag::from(diagnostic), None)
}

fn expect_template_diagnostic(error: TemplateError) -> CompactDiagnosticBagForTest {
    match error {
        TemplateError::Diagnostic(diagnostic)
        | TemplateError::NonConstantReferenceInConstant(diagnostic) => {
            compact_template_diagnostic(diagnostic)
        }
        TemplateError::Diagnostics(batch) => compact_bag_for_test(batch, None),
        TemplateError::DeferredConstruction(_) | TemplateError::DirectiveOperand(_) => {
            panic!("unexpected unresolved construction in prepared template test")
        }
        TemplateError::Budget(exhaustion) => {
            compact_template_diagnostic(exhaustion.into_diagnostic())
        }
        TemplateError::Infrastructure(error) => {
            panic!("expected a template source diagnostic, got infrastructure failure: {error:?}")
        }
    }
}

fn assert_invalid_template_structure(
    diagnostic: &CompactDiagnosticBagForTest,
    expected_reason: InvalidTemplateStructureReason,
) {
    let facts = diagnostic
        .first()
        .expect("template source diagnostic should compact to one record")
        .family_view::<InvalidTemplateStructureView>()
        .expect("template diagnostic should retain typed structure facts");
    let (expected_code, _expected_type, expected_limit) =
        InvalidTemplateStructureCode::split(expected_reason);
    assert_eq!(facts.reason, expected_code);
    assert_eq!(facts.limit, expected_limit);
}

fn render_template_diagnostic(
    diagnostic: DiagnosticView<'_>,
    string_table: &StringTable,
) -> String {
    let render_context = DiagnosticRenderContext::new(string_table);
    let mut rendered = terse::format_terse_diagnostic_view(diagnostic, render_context);

    let guidance = terminal::format_guidance_view(diagnostic, render_context);
    if !guidance.is_empty() {
        rendered.push('\n');
        rendered.push_str(&guidance.join("\n"));
    }
    rendered
}

fn template_parse_error_with_style_directives(
    source: &str,
    style_directives: &StyleDirectiveRegistry,
) -> String {
    template_parse_rendered_error_with_style_directives(source, style_directives)
}

fn template_warnings_with_style_directives(
    source: &str,
    runtime_context: bool,
    style_directives: &StyleDirectiveRegistry,
) -> Vec<crate::compiler_frontend::compiler_messages::DiagnosticDraft> {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let fixture = template_tokens_from_source_with_style_directives(
        source,
        style_directives,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = fixture.source_path;
    let context = if runtime_context {
        runtime_template_context_with_style_directives(
            &source_path,
            style_directives,
            &mut expression_builder,
            &mut const_values,
            &mut string_table,
            &mut path_fork,
        )
    } else {
        new_constant_context_with_style_directives(source_path, style_directives, &path_fork)
    };
    let canonical_owner = fixture.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(fixture.opener_index)
        .expect("test token stream position must remain in canonical range");
    let _ = Template::new(
        &mut token_stream,
        source_path,
        &context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect("template should parse for warning checks");
    context.take_emitted_warnings()
}

fn collect_body_text_from_tir(
    template: &Template,
    store: &TemplateIrStore,
    string_table: &StringTable,
) -> Vec<String> {
    let reference = &template.tir_reference;
    let template_ir = match store.get_template(reference.root) {
        Some(t) => t,
        None => return Vec::new(),
    };
    let root_node = match store.get_node(template_ir.root) {
        Some(n) => n,
        None => return Vec::new(),
    };
    let children: Vec<TemplateIrNodeId> = match &root_node.kind {
        TemplateIrNodeKind::Sequence { children } => children.clone(),
        TemplateIrNodeKind::Text { text, origin, .. } if *origin == TemplateSegmentOrigin::Body => {
            return vec![string_table.resolve(*text).to_owned()];
        }
        _ => return Vec::new(),
    };
    children
        .iter()
        .filter_map(|&child_id| {
            let child = store.get_node(child_id)?;
            match &child.kind {
                TemplateIrNodeKind::Text { text, origin, .. }
                    if *origin == TemplateSegmentOrigin::Body =>
                {
                    Some(string_table.resolve(*text).to_owned())
                }
                _ => None,
            }
        })
        .collect()
}

fn tir_root_has_head_dynamic_expression(
    template: &Template,
    store: &TemplateIrStore,
    expression_builder: &AstExpressionBuilder,
    predicate: impl Fn(ExpressionView<'_>) -> bool,
) -> bool {
    let reference = &template.tir_reference;
    let Some(template_ir) = store.get_template(reference.root) else {
        return false;
    };
    let Some(root) = store.get_node(template_ir.root) else {
        return false;
    };

    let matches_node = |node_id| {
        store.get_node(node_id).is_some_and(|node| {
            matches!(
                &node.kind,
                TemplateIrNodeKind::DynamicExpression {
                    expression,
                    origin: TemplateSegmentOrigin::Head,
                    ..
                } if predicate(
                    expression_builder
                        .view(*expression)
                        .expect("dynamic expression should belong to the builder"),
                )
            )
        })
    };

    match &root.kind {
        TemplateIrNodeKind::Sequence { children } => children.iter().copied().any(matches_node),
        TemplateIrNodeKind::DynamicExpression {
            expression,
            origin: TemplateSegmentOrigin::Head,
            ..
        } => predicate(
            expression_builder
                .view(*expression)
                .expect("dynamic expression should belong to the builder"),
        ),
        _ => false,
    }
}

fn is_default_error_span(span: Option<crate::compiler_frontend::source::SourceSpan>) -> bool {
    span.is_none()
}

/// One composed source-level wrapper application plus the owners that inspect or fold it.
///
/// WHAT: pairs the parsed application template and its exact scope context with the string,
///       expression and constant owners that produced it.
/// WHY: folding only needs the text, but composition tests must inspect the exact composed TIR
///      behind the same context, so one setup serves both without a second parser path.
struct ComposedWrapperApplicationFixture {
    template: Template,
    context: ScopeContext,
    string_table: StringTable,
    expression_builder: AstExpressionBuilder,
    const_values: ConstValueStore,
}

/// Declares `wrapper_source` as `wrapper` and parses `application_source` around it.
///
/// WHAT: mirrors an authored `wrapper #= [...]` declaration followed by an
///       application `[wrapper: ...]` in one module.
/// WHY: source-level guard resolution needs the real wrapper-composition path,
///      not a hand-built TIR fixture.
fn composed_wrapper_application_fixture(
    wrapper_source: &str,
    application_source: &str,
) -> ComposedWrapperApplicationFixture {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let shared_store = Rc::new(RefCell::new(TemplateIrStore::new()));

    let scope = path_fork
        .try_intern_portable_path("main.moth/#const_template0", &mut string_table)
        .expect("test path fits");
    let wrapper_name = string_table.intern("wrapper");
    let wrapper_path = path_fork
        .try_intern_child(scope, wrapper_name)
        .expect("test path fits");

    let wrapper_file_tokens = template_tokens_from_source(
        wrapper_source,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let wrapper_source_path = wrapper_file_tokens.source_path;
    let wrapper_context = new_constant_context(wrapper_source_path, &path_fork)
        .with_template_ir_store(Rc::clone(&shared_store));
    let canonical_owner = wrapper_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut wrapper_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    wrapper_tokens
        .set_position(wrapper_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let wrapper = Template::new(
        &mut wrapper_tokens,
        wrapper_source_path,
        &wrapper_context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect("supplied wrapper declaration should parse");
    let wrapper_value = expression_builder
        .template(wrapper, ValueMode::ImmutableOwned)
        .expect("wrapper template should convert to an expression")
        .id();
    let declaration = make_test_variable(wrapper_path, wrapper_value, &expression_builder);

    let application_file_tokens = template_tokens_from_source(
        application_source,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let application_source_path = application_file_tokens.source_path;
    let application_context =
        constant_template_context(&application_source_path, &[declaration], &path_fork)
            .with_template_ir_store(Rc::clone(&shared_store));
    let canonical_owner = application_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut application_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    application_tokens
        .set_position(application_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let template = Template::new(
        &mut application_tokens,
        application_source_path,
        &application_context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect("supplied wrapper application should parse");

    ComposedWrapperApplicationFixture {
        template,
        context: application_context,
        string_table,
        expression_builder,
        const_values,
    }
}

/// Folds one composed wrapper application to its rendered text.
fn folded_wrapper_application(wrapper_source: &str, application_source: &str) -> String {
    let ComposedWrapperApplicationFixture {
        template,
        context,
        mut string_table,
        mut expression_builder,
        mut const_values,
    } = composed_wrapper_application_fixture(wrapper_source, application_source);

    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );
    string_table.resolve(folded).to_owned()
}

mod directive_built_in_tests;
mod directive_style_tests;
mod head_tests;
mod markdown_tests;
mod parser_tir_malformed_tests;
mod parser_tir_tests;
mod render_tests;
mod slot_constant_tests;
mod whitespace_tests;
mod wrapper_tests;
