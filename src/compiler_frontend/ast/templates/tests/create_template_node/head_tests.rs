//! Shared head fixtures parse source or build TIR directly to isolate view
//! transitions. `template_head_tests` covers grammar and diagnostic sites,
//! `handler_runtime_tests` covers preparation and `control_flow_tests`
//! inspects the resulting conditional and loop structure.

use super::*;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExprId, ExpressionOperationView,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstRecordState;
use crate::compiler_frontend::ast::statements::match_patterns::MatchPattern;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, TemplateConstValueKind, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_body_parser::{
    NestedTemplateParseOptions, TemplateBodyEndPolicy, TemplateBodyParseRequest,
    parse_template_body,
};
use crate::compiler_frontend::ast::templates::template_build_state::TemplateBuildState;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateControlFlowValidationMode,
    validate_runtime_template_control_flow_slot_artifacts,
};
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::ast::templates::template_folding::TemplateFoldResult;
use crate::compiler_frontend::ast::templates::template_head_parser::{
    TemplateHeadParseRequest, parse_template_head,
};
use crate::compiler_frontend::ast::templates::tir::TirExpressionOverlayId;
use crate::compiler_frontend::ast::templates::tir::refs::TemplateTirChildReference;
use crate::compiler_frontend::ast::templates::tir::{
    ExpressionSiteId, SlotOccurrenceId, TemplateConstructionContext, TemplateIrBuilder,
    TemplateIrId, TemplateIrNodeId, TemplateIrNodeKind, TemplateIrStore, TemplateIrSummary,
    TemplateLoopHeaderExpressionSites, TemplateTirPhase, TemplateTirReference, TemplateViewContext,
    TirExpressionOverlay, TirSlotResolution, TirSlotResolutionOverlay,
};
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::ast::templates::tir::{
    TemplatePreparationOutcome, TirView, fold_prepared_template,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::{
    FileValueResolutionServices, ScopeContext, Stage0ResolutionFacts, TopLevelDeclarationTable,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::CompactDiagnosticBagForTest;
use crate::compiler_frontend::datatypes::definitions::{CustomTypeDefinition, FieldDefinition};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{NominalTypeId, TypeId, builtin_type_ids};
use crate::compiler_frontend::headers::binding_environment::FileVisibility;
use crate::compiler_frontend::headers::synthetic_content_header::content_constant_path;
use crate::compiler_frontend::paths::file_references::{
    PreparedFileReferenceClass, ResolvedFileReference, ResolvedFileReferenceOutcome,
    ResolvedFileReferenceTable, ResolvedFileReferenceTarget,
};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::source::FrozenIdentityHandle;
use crate::compiler_frontend::source::SourceDatabase;
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::type_coercion::compatibility::TypeCompatibilityCache;
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
fn synthetic_source_span(start: u32, end: u32) -> SourceSpan {
    let mut span_builder = ExtendedSpanBuilder::new();
    SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::exact(start, end - start, &mut span_builder)
            .expect("synthetic test span should fit"),
    )
}

fn assert_stale_template_directive_argument_is_infrastructure(source: &str) {
    let mut string_table = StringTable::new();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let file_tokens =
        template_tokens_from_source(source, &mut string_table, &mut span_builder, &mut path_fork);
    let scope = file_tokens.source_path;
    let stale_name = string_table.intern("stale_template");
    let stale_template = Template {
        tir_reference: TemplateTirReference {
            root: TemplateIrId::new(99),
            phase: TemplateTirPhase::Parsed,
            context: TemplateViewContext::default(),
        },
        span: None,
        body_only_directive_span: None,
    };
    let declaration = {
        let value = expression_builder
            .template(stale_template, ValueMode::ImmutableOwned)
            .expect("stale template expression should build")
            .id();
        make_test_variable(
            path_fork
                .try_intern_child(scope, stale_name)
                .expect("stale declaration path should intern"),
            value,
            &expression_builder,
        )
    };
    let style_directives = frontend_test_style_directives();
    let context = with_test_path_context(
        ScopeContext::new_for_tests(
            ContextKind::Template,
            scope,
            Rc::new(TopLevelDeclarationTable::new(vec![declaration], &path_fork)),
            Arc::new(ExternalPackageRegistry::default()),
            0,
        ),
        &scope,
        &style_directives,
    );
    let source_path = file_tokens.source_path;
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream should start at the template opener");
    let error = Template::new(
        &mut token_stream,
        source_path,
        &context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect_err("stale directive argument authority must fail during expression parsing");
    let TemplateError::Infrastructure(error) = error else {
        panic!("stale directive argument authority must remain an infrastructure failure");
    };
    // The contract is the failure lane: stale authority is an internal AST-construction
    // failure, never a diagnostic or panic. Which authority check trips first is incidental.
    let error = &error.primary;
    assert_eq!(
        error.kind,
        InfrastructureFailureKind::Internal,
        "unexpected infrastructure error: {error:?}"
    );
    assert_eq!(error.stage, CompilerStage::AstConstruction);
}

fn imported_const_template_context(
    scope: &PathId,
    declaration: Declaration,
    visible_name: StringId,
    path_fork: &PathInternerFork,
) -> ScopeContext {
    let mut visible_declarations = FxHashSet::default();
    visible_declarations.insert(declaration.id);

    let mut visible_bindings = FxHashMap::default();
    visible_bindings.insert(
        visible_name,
        crate::compiler_frontend::headers::binding_environment::SourceDeclarationTarget::Local(
            declaration.id,
        ),
    );

    // Production scopes install one header-built `FileVisibility` package rather than
    // assembling it field by field, so the fixture does the same.
    let file_visibility = FileVisibility {
        visible_declaration_paths: Arc::new(visible_declarations),
        visible_source_names: visible_bindings,
        ..FileVisibility::default()
    };

    constant_template_context(scope, &[declaration], path_fork)
        .with_file_visibility(Arc::new(file_visibility))
}

/// Builds the store-backed option-capture fixture with a conditional body that
/// emits the greeting and captured string.
fn const_required_option_capture_template_with_direct_tir(
    scrutinee: ExprId,
    expression_builder: &mut AstExpressionBuilder,
    capture_name: StringId,
    capture_path: PathId,
    inner_type_id: TypeId,
    context: &ScopeContext,
    string_table: &mut StringTable,
) -> Template {
    let span = None;

    let capture_reference = expression_builder
        .reference_with_type_id(
            capture_path,
            inner_type_id,
            span,
            ValueMode::ImmutableOwned,
            ConstRecordState::RuntimeValue,
        )
        .expect("capture reference should build")
        .id();

    let hello_id = string_table.intern("Hello ");
    let store_handle = context.template_ir_store();

    let template_id = {
        let mut store = store_handle.borrow_mut();
        let mut builder = TemplateIrBuilder::new(&mut store);

        let hello_node =
            builder.push_text_node(hello_id, "Hello ".len(), TemplateSegmentOrigin::Body, span);
        let capture_node = builder.push_dynamic_expression_node(
            capture_reference,
            TemplateSegmentOrigin::Body,
            span,
        );
        let conditional_body = builder.push_sequence_node(vec![hello_node, capture_node], span);

        let selector = TemplateBranchSelector::OptionPresentCapture {
            scrutinee,
            pattern: Box::new(MatchPattern::OptionPresentCapture {
                name: capture_name,
                binding_path: capture_path,
                inner_type_id,
                span,
                binding_span: None,
            }),
        };
        let conditional_root = builder.push_conditional_node(selector, conditional_body, span);

        let summary = TemplateIrSummary {
            estimated_output_bytes: "Hello ".len(),
            text_node_count: 1,
            text_byte_count: "Hello ".len(),
            dynamic_expression_count: 1,
            max_depth: 2,
            ..TemplateIrSummary::default()
        };

        builder.finish_template(
            conditional_root,
            Style::default(),
            TemplateType::String,
            summary,
            span,
        )
    };

    let context = TemplateViewContext::default();

    Template {
        tir_reference: TemplateTirReference {
            root: template_id,
            phase: TemplateTirPhase::Composed,
            context,
        },
        span: None,
        body_only_directive_span: None,
    }
}

#[test]
fn slot_loop_operation_reports_the_outer_use_and_owning_header() {
    use crate::compiler_frontend::compiler_messages::SlotLoopOperation;
    use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;

    for (source, operation, token) in [
        (
            "[loop from [I32] |n|:[1000 +\n n]]",
            SlotLoopOperation::Arithmetic,
            "+",
        ),
        (
            "[loop from [I32] |n|:[if 0 < n:yes]]",
            SlotLoopOperation::Condition,
            "<",
        ),
        (
            "[loop from [Bool] |b|:[if true and b:yes]]",
            SlotLoopOperation::Condition,
            "and",
        ),
        (
            "[loop from [Bool] |b|:[if false or b:yes]]",
            SlotLoopOperation::Condition,
            "or",
        ),
        (
            "[loop from [String] |s|:[s.length()]]",
            SlotLoopOperation::Call,
            "length",
        ),
        (
            "[loop from [[I32]] |row|:[loop row |v|:[v]]]",
            SlotLoopOperation::Source,
            "row",
        ),
        (
            "[loop from [I32] |n|:[loop 0 to 4 by 1 + n |i|:[i]]]",
            SlotLoopOperation::Step,
            "+",
        ),
        (
            "[loop from [I32] |n|:[0 < n]]",
            SlotLoopOperation::Other,
            "<",
        ),
    ] {
        let diagnostic = parse_template_error(source);
        assert_invalid_template_structure(
            &diagnostic,
            InvalidTemplateStructureReason::SlotLoopUnsupportedOperation { operation },
        );
        let view = diagnostic.first().unwrap();
        let mut labels = view.durable_labels();
        let header = labels.next().expect("slot loop header");
        assert!(matches!(
            header.message,
            DurableLabelMessage::SlotLoopStartsHere
        ));
        assert!(labels.next().is_none());
        for (site, expected) in [(view.primary_site(), token), (header.site, "loop")] {
            let SiteRef::Local(span) = site else {
                panic!("expected local slot loop site");
            };
            let range = span.local().inline_range().unwrap();
            assert_eq!(
                &source[range.start() as usize..range.end() as usize],
                expected,
                "{source}"
            );
            if expected == "loop" {
                assert_eq!(range.start(), 1);
            }
        }
    }
}

fn parse_template_error(source: &str) -> CompactDiagnosticBagForTest {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let file_tokens =
        template_tokens_from_source(source, &mut string_table, &mut span_builder, &mut path_fork);
    let source_path = file_tokens.source_path;
    let context = new_constant_context(source_path, &path_fork);
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream should start at the template opener");

    expect_template_diagnostic(
        Template::new(
            &mut token_stream,
            source_path,
            &context,
            &mut expression_builder,
            &mut const_values,
            &mut string_table,
            &mut path_fork,
        )
        .expect_err("template source should fail"),
    )
}

fn parse_control_flow_template_after_composition(
    source: &str,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> (Template, ScopeContext, StringTable) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens =
        template_tokens_from_source(source, &mut string_table, &mut span_builder, &mut path_fork);
    let source_path = file_tokens.source_path;
    let context = new_constant_context(source_path, &path_fork);
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream should start at the template opener");
    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    let template = Template::new_nested_template(
        &mut token_stream,
        source_path,
        &context,
        &mut type_interner,
        expression_builder,
        const_values,
        NestedTemplateParseOptions::runtime_capable(),
        TemplatePathTables {
            string_table: &mut string_table,
            path_fork: &mut path_fork,
        },
    )
    .and_then(|child| child.into_prepared())
    .expect("control-flow template should parse through composition")
    .template;

    (template, context, string_table)
}

fn parse_control_flow_template_after_composition_error(
    source: &str,
) -> CompactDiagnosticBagForTest {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens =
        template_tokens_from_source(source, &mut string_table, &mut span_builder, &mut path_fork);
    let source_path = file_tokens.source_path;
    let context = new_constant_context(source_path, &path_fork);
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream should start at the template opener");
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    expect_template_diagnostic(
        Template::new_nested_template(
            &mut token_stream,
            source_path,
            &context,
            &mut type_interner,
            &mut expression_builder,
            &mut const_values,
            NestedTemplateParseOptions::runtime_capable(),
            TemplatePathTables {
                string_table: &mut string_table,
                path_fork: &mut path_fork,
            },
        )
        .expect_err("control-flow template should fail during composition"),
    )
}

fn parse_runtime_template_without_validation(
    source: &str,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> (Template, ScopeContext, StringTable) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens =
        template_tokens_from_source(source, &mut string_table, &mut span_builder, &mut path_fork);
    let source_path = file_tokens.source_path;
    let context = new_constant_context(source_path, &path_fork);
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream should start at the template opener");
    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    let mut build_state = TemplateBuildState::new();
    let mut construction_context = TemplateConstructionContext::new(
        context.template_ir_store.clone(),
        Some(token_stream.current_span()),
    );

    construction_context
        .set_output(crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text);
    let opening_span = Some(token_stream.current_span());
    let parsed_head = parse_template_head(
        &mut token_stream,
        TemplateHeadParseRequest {
            context: &context,
            type_interner: &mut type_interner,
            expression_builder,
            const_values,
            build_state: &mut build_state,
            construction_context: &mut construction_context,
            control_flow_validation: TemplateControlFlowValidationMode::RuntimeCapable,
            string_table: &mut string_table,
            path_fork: &mut path_fork,
            opening_span,
            single_expression_child: false,
            position: TemplatePosition::Value,
        },
    )
    .expect("template head should parse");

    parse_template_body(
        &mut token_stream,
        &mut build_state,
        &mut construction_context,
        TemplateBodyParseRequest {
            context: &context,
            head_receiver_output: None,
            end_policy: TemplateBodyEndPolicy::RequireClose,
            type_interner: &mut type_interner,
            expression_builder,
            const_values,
            body_mode: parsed_head.body_mode,
            control_flow_validation: TemplateControlFlowValidationMode::RuntimeCapable,
            string_table: &mut string_table,
            path_fork: &mut path_fork,
            default_style: None,
            source_path,
            opening_span,
        },
    )
    .expect("template body should parse");

    // Finish the construction context to install a module-store `tir_reference`
    // without running render-unit preparation or runtime validation. This lets
    // focused tests call the view-based runtime validator directly.
    let style = build_state.style.to_owned();
    let kind = build_state.kind.to_owned();
    let span = construction_context.span();
    let tir_reference = construction_context
        .finish(style, kind, TemplateTirPhase::Parsed)
        .expect("parsed template TIR is finite");

    let template = Template {
        tir_reference,
        span,
        body_only_directive_span: None,
    };

    (template, context, string_table)
}

/// Prepares an already-constructed template's const view the way construction does.
///
/// WHAT: builds the same Composed-or-later `TirView` from the template's durable reference that
///       `Template::new_nested_template` builds at its preparation stage, then runs the same
///       production `prepare_tir_view` in `ConstRequired` mode.
/// WHY:  production reaches const preparation exactly once, inside construction, and carries the
///       result into folding. A test that mutates a template after construction — installing an
///       expression overlay, or corrupting a root node — has no production entry point that will
///       re-classify it. This helper composes the two production functions rather than
///       duplicating their logic, and lives in the test module so no production module carries a
///       validation entry that production never calls.
fn prepare_const_required_view_directly(
    template: &Template,
    tir_store: &TemplateIrStore,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
) -> Result<TemplatePreparation, TemplateError> {
    let reference = &template.tir_reference;
    let view = TirView::with_minimum_phase(
        tir_store,
        reference.root,
        reference.phase,
        TemplateTirPhase::Composed,
        reference.context,
    )
    .map_err(TemplateError::from)?;

    prepare_tir_view(
        &view,
        expressions,
        const_values,
        TemplatePreparationMode::ConstRequired,
        None,
    )
}

/// Constructs a const-required template and keeps the preparation construction carried.
///
/// `parse_const_required_template` drops the preparation because most callers only need the
/// handle. A test whose subject is the const classification itself must keep it: it is the
/// value production passes to folding.
fn const_required_construction(
    source: &str,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> PreparedTemplateConstruction {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens =
        template_tokens_from_source(source, &mut string_table, &mut span_builder, &mut path_fork);
    let source_path = file_tokens.source_path;
    let context = new_constant_context(source_path, &path_fork);
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream should start at the template opener");
    Template::new_const_required(
        &mut token_stream,
        source_path,
        &context,
        expression_builder,
        const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect("const-required template should parse")
}

fn parse_const_required_template(
    source: &str,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> (Template, ScopeContext, StringTable) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens =
        template_tokens_from_source(source, &mut string_table, &mut span_builder, &mut path_fork);
    let source_path = file_tokens.source_path;
    let context = new_constant_context(source_path, &path_fork);
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream should start at the template opener");
    let template = Template::new_const_required(
        &mut token_stream,
        source_path,
        &context,
        expression_builder,
        const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect("const-required template should parse")
    .template;

    (template, context, string_table)
}

fn parse_const_required_template_error(source: &str) -> CompactDiagnosticBagForTest {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let file_tokens =
        template_tokens_from_source(source, &mut string_table, &mut span_builder, &mut path_fork);
    let source_path = file_tokens.source_path;
    let context = new_constant_context(source_path, &path_fork);
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream should start at the template opener");
    expect_template_diagnostic(
        Template::new_const_required(
            &mut token_stream,
            source_path,
            &context,
            &mut expression_builder,
            &mut const_values,
            &mut string_table,
            &mut path_fork,
        )
        .expect_err("const-required template source should fail"),
    )
}

fn assert_internal_template_error_contains(error: TemplateError, expected_message: &str) {
    let TemplateError::Infrastructure(error) = error else {
        panic!("malformed template authority should remain an infrastructure error");
    };
    let error = &error.primary;
    assert!(
        error.message.contains(expected_message),
        "error message should contain {expected_message:?}, got: {}",
        error.message
    );
}

fn find_first_conditional_selector_site_id(
    template: &Template,
    store: &TemplateIrStore,
) -> Option<ExpressionSiteId> {
    let reference = &template.tir_reference;
    let template_ir = store.get_template(reference.root)?;
    find_conditional_selector_site_id_in_subtree(store, template_ir.root)
}

fn find_conditional_selector_site_id_in_subtree(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
) -> Option<ExpressionSiteId> {
    let node = store.get_node(node_id)?;
    match &node.kind {
        TemplateIrNodeKind::Conditional {
            selector_site_id, ..
        } => Some(*selector_site_id),
        TemplateIrNodeKind::Sequence { children } => children
            .iter()
            .find_map(|child| find_conditional_selector_site_id_in_subtree(store, *child)),
        _ => None,
    }
}

fn find_first_conditional_span(template: &Template, store: &TemplateIrStore) -> Option<SourceSpan> {
    let reference = &template.tir_reference;
    let template_ir = store.get_template(reference.root)?;
    find_conditional_span_in_subtree(store, template_ir.root)
}

fn find_conditional_span_in_subtree(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
) -> Option<SourceSpan> {
    let node = store.get_node(node_id)?;
    match &node.kind {
        TemplateIrNodeKind::Conditional { .. } => node.span,
        TemplateIrNodeKind::Sequence { children } => children
            .iter()
            .find_map(|child| find_conditional_span_in_subtree(store, *child)),
        _ => None,
    }
}

fn find_first_loop_header_site_id(
    template: &Template,
    store: &TemplateIrStore,
) -> Option<ExpressionSiteId> {
    let reference = &template.tir_reference;
    let template_ir = store.get_template(reference.root)?;
    find_loop_header_site_id_in_subtree(store, template_ir.root)
}

fn find_loop_header_site_id_in_subtree(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
) -> Option<ExpressionSiteId> {
    let node = store.get_node(node_id)?;
    match &node.kind {
        TemplateIrNodeKind::Loop {
            header_sites: TemplateLoopHeaderExpressionSites::Conditional { condition },
            ..
        } => Some(*condition),
        TemplateIrNodeKind::Sequence { children } => children
            .iter()
            .find_map(|child| find_loop_header_site_id_in_subtree(store, *child)),
        _ => None,
    }
}

fn install_expression_overlay_on_template(
    template: &mut Template,
    store: &mut TemplateIrStore,
    site_id: ExpressionSiteId,
    expression: ExprId,
) {
    let overlay_id = store
        .allocate_expression_overlay(TirExpressionOverlay {
            overrides: vec![(site_id, expression)],
        })
        .expect("test overlay allocation");
    let context = TemplateViewContext {
        expression_overlay: Some(overlay_id),
        slot_resolution: None,
    };

    {
        let reference = &mut template.tir_reference;
        reference.phase = TemplateTirPhase::Finalized;
        reference.context = context;
    }
}

fn find_first_slot_occurrence_id(
    template: &Template,
    store: &TemplateIrStore,
) -> Option<(SlotOccurrenceId, SlotKey)> {
    let reference = &template.tir_reference;
    let template_ir = store.get_template(reference.root)?;
    find_slot_occurrence_id_in_subtree(store, template_ir.root)
}

fn find_slot_occurrence_id_in_subtree(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
) -> Option<(SlotOccurrenceId, SlotKey)> {
    let node = store.get_node(node_id)?;
    match &node.kind {
        TemplateIrNodeKind::Slot { placeholder } => {
            Some((placeholder.occurrence_id, placeholder.key))
        }
        TemplateIrNodeKind::Sequence { children } => children
            .iter()
            .find_map(|child| find_slot_occurrence_id_in_subtree(store, *child)),
        TemplateIrNodeKind::Conditional { body, .. } => {
            find_slot_occurrence_id_in_subtree(store, *body)
        }
        TemplateIrNodeKind::Loop {
            body,
            aggregate_wrapper,
            ..
        } => find_slot_occurrence_id_in_subtree(store, *body).or_else(|| {
            aggregate_wrapper.and_then(|wrapper| find_slot_occurrence_id_in_subtree(store, wrapper))
        }),
        TemplateIrNodeKind::ChildTemplate { reference } => {
            let template_id = reference.root;
            let template_ir = store.get_template(template_id)?;
            find_slot_occurrence_id_in_subtree(store, template_ir.root)
        }
        TemplateIrNodeKind::InsertContribution { template } => {
            let template_ir = store.get_template(*template)?;
            find_slot_occurrence_id_in_subtree(store, template_ir.root)
        }
        _ => None,
    }
}

fn install_slot_resolution_overlay_on_template(
    template: &mut Template,
    store: &mut TemplateIrStore,
    occurrence_id: SlotOccurrenceId,
    resolution: TirSlotResolution,
) {
    let overlay_id = store
        .allocate_slot_resolution_overlay(TirSlotResolutionOverlay {
            resolutions: vec![(occurrence_id, resolution)],
        })
        .expect("test overlay allocation");
    let context = TemplateViewContext {
        expression_overlay: None,
        slot_resolution: Some(overlay_id),
    };

    {
        let reference = &mut template.tir_reference;
        reference.phase = TemplateTirPhase::Finalized;
        reference.context = context;
    }
}

fn body_node_static_text(
    body_node: TemplateIrNodeId,
    context: &ScopeContext,
    string_table: &StringTable,
    expression_builder: &AstExpressionBuilder,
    const_values: &ConstValueStore,
) -> String {
    let store = context.template_ir_store.borrow();
    let mut rendered = String::new();
    collect_static_tir_fragments(
        body_node,
        &store,
        string_table,
        expression_builder,
        const_values,
        &mut rendered,
    );
    rendered
}

fn collect_static_tir_fragments(
    node_id: crate::compiler_frontend::ast::templates::tir::TemplateIrNodeId,
    store: &TemplateIrStore,
    string_table: &StringTable,
    expression_builder: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    output: &mut String,
) {
    let Some(node) = store.get_node(node_id) else {
        return;
    };

    match &node.kind {
        TemplateIrNodeKind::Sequence { children } => {
            for child in children {
                collect_static_tir_fragments(
                    *child,
                    store,
                    string_table,
                    expression_builder,
                    const_values,
                    output,
                );
            }
        }

        TemplateIrNodeKind::Text { text, .. } => output.push_str(string_table.resolve(*text)),

        TemplateIrNodeKind::DynamicExpression { expression, .. } => {
            let view = expression_builder
                .view(*expression)
                .expect("dynamic expression should exist in the builder");
            if let ExpressionOperationView::Constant(constant) = view.operation()
                && let Some(value) = const_values.string_value(constant)
            {
                output.push_str(string_table.resolve(value));
            }
        }

        TemplateIrNodeKind::ChildTemplate { reference } => {
            let child_id = reference.root;
            if let Some(template) = store.get_template(child_id) {
                collect_static_tir_fragments(
                    template.root,
                    store,
                    string_table,
                    expression_builder,
                    const_values,
                    output,
                );
            }
        }
        TemplateIrNodeKind::InsertContribution { template } => {
            if let Some(template) = store.get_template(*template) {
                collect_static_tir_fragments(
                    template.root,
                    store,
                    string_table,
                    expression_builder,
                    const_values,
                    output,
                );
            }
        }

        TemplateIrNodeKind::SuppliedGuard { body, .. } => {
            collect_static_tir_fragments(
                *body,
                store,
                string_table,
                expression_builder,
                const_values,
                output,
            );
        }

        TemplateIrNodeKind::Conditional { body, .. } => {
            collect_static_tir_fragments(
                *body,
                store,
                string_table,
                expression_builder,
                const_values,
                output,
            );
        }

        TemplateIrNodeKind::Loop {
            body,
            aggregate_wrapper,
            ..
        } => {
            collect_static_tir_fragments(
                *body,
                store,
                string_table,
                expression_builder,
                const_values,
                output,
            );
            if let Some(aggregate_wrapper) = aggregate_wrapper {
                collect_static_tir_fragments(
                    *aggregate_wrapper,
                    store,
                    string_table,
                    expression_builder,
                    const_values,
                    output,
                );
            }
        }

        TemplateIrNodeKind::Slot { .. }
        | TemplateIrNodeKind::AggregateOutput
        | TemplateIrNodeKind::RuntimeSlotSite { .. }
        | TemplateIrNodeKind::RuntimeSlotContributionSource { .. } => {}
        // A retained position has no static fragment yet: its value is installed by body-root
        // numeric completion.
        TemplateIrNodeKind::RetainedNumericIntake(_) | TemplateIrNodeKind::Provenance(_) => {}
    }
}

fn body_node_contains_unresolved_slots(
    body_node: TemplateIrNodeId,
    context: &ScopeContext,
) -> bool {
    let store = context.template_ir_store.borrow();
    tir_subtree_contains_slot(body_node, &store)
}

fn tir_subtree_contains_slot(
    node_id: crate::compiler_frontend::ast::templates::tir::TemplateIrNodeId,
    store: &TemplateIrStore,
) -> bool {
    let Some(node) = store.get_node(node_id) else {
        return false;
    };

    match &node.kind {
        TemplateIrNodeKind::SuppliedGuard { .. } => true,

        TemplateIrNodeKind::Slot { .. } => true,

        TemplateIrNodeKind::Sequence { children } => children
            .iter()
            .any(|child| tir_subtree_contains_slot(*child, store)),

        TemplateIrNodeKind::ChildTemplate { reference } => store
            .get_template(reference.root)
            .is_some_and(|template| tir_subtree_contains_slot(template.root, store)),
        TemplateIrNodeKind::InsertContribution { template } => store
            .get_template(*template)
            .is_some_and(|template| tir_subtree_contains_slot(template.root, store)),

        TemplateIrNodeKind::Conditional { body, .. } => tir_subtree_contains_slot(*body, store),

        TemplateIrNodeKind::Loop {
            body,
            aggregate_wrapper,
            ..
        } => {
            tir_subtree_contains_slot(*body, store)
                || aggregate_wrapper
                    .is_some_and(|wrapper| tir_subtree_contains_slot(wrapper, store))
        }

        TemplateIrNodeKind::Text { .. }
        | TemplateIrNodeKind::DynamicExpression { .. }
        | TemplateIrNodeKind::AggregateOutput
        | TemplateIrNodeKind::RuntimeSlotSite { .. }
        | TemplateIrNodeKind::RuntimeSlotContributionSource { .. } => false,
        // A retained position is not an unresolved slot declaration.
        TemplateIrNodeKind::RetainedNumericIntake(_) | TemplateIrNodeKind::Provenance(_) => false,
    }
}

fn assert_body_node_static_contains(
    body_node: TemplateIrNodeId,
    context: &ScopeContext,
    string_table: &StringTable,
    expression_builder: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    expected: &str,
) {
    let rendered = body_node_static_text(
        body_node,
        context,
        string_table,
        expression_builder,
        const_values,
    );
    assert!(
        rendered.contains(expected),
        "expected {rendered:?} to contain {expected:?}"
    );
}

fn assert_body_node_static_excludes(
    body_node: TemplateIrNodeId,
    context: &ScopeContext,
    string_table: &StringTable,
    expression_builder: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    unexpected: &str,
) {
    let rendered = body_node_static_text(
        body_node,
        context,
        string_table,
        expression_builder,
        const_values,
    );
    assert!(
        !rendered.contains(unexpected),
        "expected {rendered:?} to exclude {unexpected:?}"
    );
}

fn control_flow_root(template: &Template, store: &TemplateIrStore) -> TemplateIrNodeId {
    let root = store
        .get_template(template.tir_reference.root)
        .expect("template should exist in the store")
        .root;
    match &store
        .get_node(root)
        .expect("template root should exist")
        .kind
    {
        TemplateIrNodeKind::Sequence { children } => {
            let [control] = children.as_slice() else {
                panic!("expected a single control-flow child, found {children:?}");
            };
            *control
        }
        _ => root,
    }
}

fn expect_conditional_node(template: &Template, context: &ScopeContext) -> TemplateIrNodeId {
    let store = context.template_ir_store.borrow();
    let control_flow_node_id = control_flow_root(template, &store);
    let node = store
        .get_node(control_flow_node_id)
        .expect("control-flow node should exist in the store");
    assert!(
        matches!(node.kind, TemplateIrNodeKind::Conditional { .. }),
        "expected Conditional control-flow node"
    );
    control_flow_node_id
}

fn expect_loop_node(template: &Template, context: &ScopeContext) -> TemplateIrNodeId {
    let store = context.template_ir_store.borrow();
    let control_flow_node_id = control_flow_root(template, &store);
    let node = store
        .get_node(control_flow_node_id)
        .expect("control-flow node should exist in the store");
    assert!(
        matches!(node.kind, TemplateIrNodeKind::Loop { .. }),
        "expected Loop control-flow node"
    );
    control_flow_node_id
}

fn conditional_body_node(
    conditional_node: TemplateIrNodeId,
    context: &ScopeContext,
) -> TemplateIrNodeId {
    let store = context.template_ir_store.borrow();
    let node = store
        .get_node(conditional_node)
        .expect("conditional node should exist");
    let TemplateIrNodeKind::Conditional { body, .. } = &node.kind else {
        panic!("expected Conditional node");
    };
    *body
}

fn loop_body_node(loop_node: TemplateIrNodeId, context: &ScopeContext) -> TemplateIrNodeId {
    let store = context.template_ir_store.borrow();
    let node = store.get_node(loop_node).expect("loop node should exist");
    let TemplateIrNodeKind::Loop { body, .. } = &node.kind else {
        panic!("expected Loop node");
    };
    *body
}

fn loop_aggregate_wrapper_node(
    loop_node: TemplateIrNodeId,
    context: &ScopeContext,
) -> TemplateIrNodeId {
    let store = context.template_ir_store.borrow();
    let node = store.get_node(loop_node).expect("loop node should exist");
    let TemplateIrNodeKind::Loop {
        aggregate_wrapper, ..
    } = &node.kind
    else {
        panic!("expected Loop node");
    };
    aggregate_wrapper
        .as_ref()
        .copied()
        .expect("loop should have an aggregate wrapper installed")
}

#[path = "template_head_tests.rs"]
mod template_head_tests;

#[path = "handler_runtime_tests.rs"]
mod handler_runtime_tests;

#[path = "control_flow_tests.rs"]
mod control_flow_tests;
