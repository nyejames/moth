//! Variable declaration parsing regression tests.
//!
//! WHAT: validates mutability, explicit types, and named-type annotations in declarations.
//! WHY: declaration parsing is the entrypoint for most AST values and must preserve type intent.

use crate::compiler_frontend::ast::AstConstraintBoundary;
use crate::compiler_frontend::ast::ast_nodes::{AstFunctionIdentity, NodeKind};
use crate::compiler_frontend::ast::const_values::ConstValuePayload;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::call_argument::CallAccessMode;
use crate::compiler_frontend::ast::expressions::expression_store::ExpressionOperationView;
use crate::compiler_frontend::ast::module_ast::environment::TopLevelDeclarationTable;
use crate::compiler_frontend::ast::module_ast::scope_context::{ContextKind, ScopeContext};
use crate::compiler_frontend::compiler_errors::CompilationOutcome;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    calls_data::InvalidValueReceiverView,
    names_declarations::{DuplicateDeclarationView, ReservedNameCollisionView},
    token_lexical::{ExpectedTokenView, UnexpectedTokenShape, UnexpectedTokenView},
    types_borrows_targets::TypeMismatchView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticSeverity, DiagnosticToken, ReservedNameOwner, TypeMismatchContext,
    ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::display::display_type_with_resolver;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::declaration_syntax::declaration_shell::parse_declaration_syntax;
use crate::compiler_frontend::execution_constraints::ExecutionConstraint;
use crate::compiler_frontend::external_packages::{
    ExternalFunctionId, ExternalPackageRegistry, ExternalSymbolId,
};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, LocalSpan, SourceDatabase, SourceDatabaseBuilder, SourceId, SourceSpan,
};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::PathInternerBuilder;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::ast_fixture_support::start_function_body;
use crate::compiler_frontend::tests::parse_support::{
    LayoutSite, assert_ast_diagnostic, ast_error_label_spans, ast_error_primary_span,
    ast_first_error_type_display, freeze_ast_diagnostic_failure, parse_single_file_ast,
    parse_single_file_ast_build_result_with_registry, parse_single_file_ast_diagnostic,
};
use crate::compiler_frontend::tokenizer::lexer::tokenize;
use crate::compiler_frontend::tokenizer::tokens::{TokenIndex, TokenTag, TokenizerEntryMode};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// Resolves the first-token offset of one statement constraint boundary.
fn statement_boundary_start(boundary: &AstConstraintBoundary) -> u32 {
    let statement = boundary
        .statement
        .expect("the boundary should describe a statement");
    statement
        .start
        .local()
        .inline_range()
        .expect("an authored token start is always an inline span")
        .start()
}

/// Resolves the end offset of the final authored token of one statement boundary.
fn statement_boundary_end(boundary: &AstConstraintBoundary) -> u32 {
    let statement = boundary
        .statement
        .expect("the boundary should describe a statement");
    statement
        .end
        .local()
        .inline_range()
        .expect("an authored token end is always an inline span")
        .end()
}

/// Finds the statement boundary whose first token is `needle`.
fn statement_boundary_at<'a>(
    ast: &'a crate::compiler_frontend::ast::Ast,
    source: &str,
    needle: &str,
) -> &'a AstConstraintBoundary {
    let offset = u32::try_from(source.find(needle).expect("fixture contains the statement"))
        .expect("fixture offsets fit the span domain");
    ast.constraint_boundaries
        .iter()
        .find(|boundary| {
            boundary.statement.is_some() && statement_boundary_start(boundary) == offset
        })
        .unwrap_or_else(|| panic!("missing constraint boundary for `{needle}`"))
}

/// Finds the whole-function boundary for one authored function name.
fn function_boundary_named<'a>(
    ast: &'a crate::compiler_frontend::ast::Ast,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
    name: &str,
) -> &'a AstConstraintBoundary {
    ast.constraint_boundaries
        .iter()
        .find(|boundary| {
            boundary.statement.is_none()
                && matches!(
                    boundary.function,
                    AstFunctionIdentity::Authored(path)
                        if path_fork
                            .component(path)
                            .is_some_and(|component| string_table.resolve(component) == name)
                )
        })
        .unwrap_or_else(|| panic!("missing whole-function constraint boundary for `{name}`"))
}

/// Asserts the constraints one boundary declares itself.
fn assert_boundary_constraints(boundary: &AstConstraintBoundary, expected: &[ExecutionConstraint]) {
    let declared = ExecutionConstraint::ALL
        .into_iter()
        .filter(|constraint| boundary.required.span(*constraint).is_some())
        .collect::<Vec<_>>();
    assert_eq!(
        declared, expected,
        "unexpected constraints at the recorded boundary"
    );
}

#[test]
fn authored_bindings_reject_reserved_names_at_the_name() {
    for (source, name) in [
        (
            "identity type Into {value Into -> Into: return value}\n",
            "Into",
        ),
        (
            "identity type When {value When -> When: return value}\n",
            "When",
        ),
        (
            "run {:\n    value I32? = 1\n    if value is |_into| {}\n}\n",
            "_into",
        ),
        (
            "Thing = (: Ready = (field I32))\nrun {:\n    value = Thing::Ready(field = 1)\n    if value {\n        case Ready |field as _into|: io.line(\"ready\")\n    }\n}\n",
            "_into",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0039", None);
        let mut spans = ExtendedSpanBuilder::new();
        let name_span = LocalSpan::exact(
            source.find(name).expect("fixture contains the binding") as u32,
            name.len() as u32,
            &mut spans,
        )
        .expect("binding span fits");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(SourceSpan::new(SourceId::COMPILATION_ROOT, name_span)),
            "{source}"
        );
    }
}

#[test]
fn authored_value_bindings_reject_wrong_case_at_the_name() {
    for (source, name) in [
        ("run {:\n    BadLocal = 1\n}\n", "BadLocal"),
        ("run {:\n    BAD_CONST #= 1\n}\n", "BAD_CONST"),
        (
            "pair { -> I32, I32:\n    return 1, 2\n}\nrun {:\n    good, BadResult = pair()\n}\n",
            "BadResult",
        ),
        ("run {:\n    loop 0 to 2 |BadItem| {}\n}\n", "BadItem"),
        (
            "run {:\n    values = [1]\n    text String = [loop values |BadItem|:[BadItem]]\n}\n",
            "BadItem",
        ),
        ("run {:\n    value #= (BadField = 1)\n}\n", "BadField"),
        (
            "run {:\n    value I32? = 1\n    if value is |BadCapture| {}\n}\n",
            "BadCapture",
        ),
        (
            "Thing = (: Ready = (field I32))\nrun {:\n    value = Thing::Ready(field = 1)\n    if value {\n        case Ready |field as BadCapture|: io.line(\"ready\")\n    }\n}\n",
            "BadCapture",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0021", None);
        let mut spans = ExtendedSpanBuilder::new();
        let name_span = LocalSpan::exact(
            source.find(name).expect("fixture contains the binding") as u32,
            name.len() as u32,
            &mut spans,
        )
        .expect("binding span fits");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(SourceSpan::new(SourceId::COMPILATION_ROOT, name_span)),
            "{source}"
        );
    }
}

#[test]
fn prefixed_statement_probe_respects_nested_syntax_and_boundaries() {
    for (statement, code, reason) in [
        (
            "~make().field = 1",
            "MOTH-RULE-0044",
            "invalid_assignment_target.mutable_marker_requires_existing_place",
        ),
        (
            "~(value) = 1",
            "MOTH-RULE-0044",
            "invalid_assignment_target.mutable_marker_requires_existing_place",
        ),
        (
            "~true\nnext = 1",
            "MOTH-RULE-0047",
            "invalid_receiver_call.mutable_marker_on_non_receiver_call",
        ),
    ] {
        let source = format!("value ~= 0\n{statement}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, code, Some(reason));
        let mut spans = ExtendedSpanBuilder::new();
        let marker = LocalSpan::exact(source.find(statement).unwrap() as u32, 1, &mut spans)
            .expect("marker span fits");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(SourceSpan::new(SourceId::COMPILATION_ROOT, marker)),
            "{statement}",
        );
    }
}

#[test]
fn prefixed_receiver_calls_keep_nested_named_arguments_out_of_write_dispatch() {
    let source = "Point = (\n    x I32 = 0,\n)\n\
        combine {left I32, right I32  -> I32:\n    return left + right\n}\n\
        update {this ~Point, amount I32 :\n    ~this.x = amount\n}\n\
        point ~= Point()\n\
        ~point.update(amount = combine(left = 1, right = 2))\n\
        ~point.x = 3\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let body = start_function_body(&ast);
    let NodeKind::ExpressionStatement(call_id) = body[1].kind else {
        panic!("expected receiver call statement");
    };
    let call = ast
        .expressions
        .view(call_id)
        .expect("receiver call expression");
    let ExpressionOperationView::MethodCall { call, .. } = call.operation() else {
        panic!("expected separate method receiver");
    };
    assert_eq!(
        call.metadata().receiver_access,
        Some(CallAccessMode::Mutable)
    );
    assert!(matches!(body[2].kind, NodeKind::Assignment { .. }));
}

// --------------------------
//  Basic declarations
// --------------------------

#[test]
fn parses_mutable_and_explicitly_typed_declarations() {
    let (ast, _, _) = parse_single_file_ast("count ~= 1\nname String = \"Ada\"\n");

    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(count_decl) = &body[0].kind else {
        panic!("expected mutable declaration");
    };
    assert_eq!(
        count_decl.type_id,
        builtin_type_ids::fixed_scalar(FixedScalar::I32)
    );
    assert_eq!(count_decl.value_mode, ValueMode::MutableOwned);

    let NodeKind::VariableDeclaration(name_decl) = &body[1].kind else {
        panic!("expected explicit string declaration");
    };
    assert_eq!(name_decl.type_id, builtin_type_ids::STRING);
    let initializer = ast
        .expressions
        .view(name_decl.value.initializer().expect("fixture initializer"))
        .expect("initializer belongs to AST");
    let ExpressionOperationView::Constant(value) = initializer.operation() else {
        panic!("expected folded string initializer");
    };
    assert!(matches!(
        ast.const_values.payload(value),
        Some(ConstValuePayload::String(_))
    ));
}

#[test]
fn resolves_named_type_annotations_against_prior_structs() {
    let (ast, _, _) =
        parse_single_file_ast("Point = (\n    x I32,\n)\n\norigin Point = Point(0)\n");

    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(origin_decl) = &body[0].kind else {
        panic!("expected typed declaration");
    };
    assert!(matches!(
        ast.type_environment.get(origin_decl.type_id),
        Some(TypeDefinition::Custom(definition)) if definition.is_field_only()
    ));
    let initializer = ast
        .expressions
        .view(
            origin_decl
                .value
                .initializer()
                .expect("fixture initializer"),
        )
        .expect("initializer belongs to AST");
    match initializer.operation() {
        ExpressionOperationView::Struct { .. } => {}
        ExpressionOperationView::Constant(value) => {
            assert!(matches!(
                ast.const_values.payload(value),
                Some(ConstValuePayload::Record(_))
            ));
        }
        _ => panic!("expected struct initializer"),
    }
}

// --------------------------
//  Reserved name rejections
// --------------------------

#[test]
fn rejects_user_declarations_named_error() {
    let failure = parse_single_file_ast_diagnostic("Error = 1\n");
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0039", None);
    let facts = diagnostic
        .family_view::<ReservedNameCollisionView>()
        .expect("the diagnostic is a reserved-name collision");
    assert_eq!(facts.reserved_by, ReservedNameOwner::BuiltinType);
    let Ok(CompilationOutcome::Diagnosed(reports)) = &failure else {
        panic!("reserved-name rejection should produce a diagnosed result");
    };
    let (report, _) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("the failure contains its first error report");
    assert_eq!(report.context().strings().resolve(facts.name), "Error");
}

#[test]
fn rejects_struct_redefinition_of_reserved_error_symbol() {
    let failure = parse_single_file_ast_diagnostic("Error = (\n    message String,\n)\n");
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0039", None);
    let facts = diagnostic
        .family_view::<ReservedNameCollisionView>()
        .expect("the diagnostic is a reserved-name collision");
    assert_eq!(facts.reserved_by, ReservedNameOwner::BuiltinType);
    let Ok(CompilationOutcome::Diagnosed(reports)) = &failure else {
        panic!("reserved-name rejection should produce a diagnosed result");
    };
    let (report, _) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("the failure contains its first error report");
    assert_eq!(report.context().strings().resolve(facts.name), "Error");
}

#[test]
fn allows_user_declarations_named_old_error_family_symbols() {
    parse_single_file_ast(
        "ErrorKind = (\n    message String,\n)\n\n\
         ErrorLocation = (\n    line I32,\n)\n\n\
         StackFrame = (\n    name String,\n)\n\n\
         kind = ErrorKind(\"custom\")\n\
         location = ErrorLocation(12)\n\
         frame = StackFrame(\"main\")\n",
    );
}

#[test]
fn rejects_keyword_shadow_variable_declarations() {
    let failure = parse_single_file_ast_diagnostic("_true = 1\n");
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0039", None);
    let facts = diagnostic
        .family_view::<ReservedNameCollisionView>()
        .expect("the diagnostic is a reserved-name collision");
    assert_eq!(facts.reserved_by, ReservedNameOwner::Keyword);
    let Ok(CompilationOutcome::Diagnosed(reports)) = &failure else {
        panic!("reserved-name rejection should produce a diagnosed result");
    };
    let (report, _) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("the failure contains its first error report");
    assert_eq!(report.context().strings().resolve(facts.name), "_true");
}

#[test]
fn redeclaration_retains_exact_duplicate_name_span() {
    let source = "value = \"π\"\nvalue I32 = 2\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0002", None);

    let duplicate_start = source
        .rfind("value I32")
        .expect("the duplicate declaration should be present") as u32;
    let mut expected_builder = ExtendedSpanBuilder::new();
    let expected_span =
        LocalSpan::exact(duplicate_start, "value".len() as u32, &mut expected_builder)
            .expect("the duplicate name span should fit the inline representation");

    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(crate::compiler_frontend::source::SourceSpan::new(
            SourceId::COMPILATION_ROOT,
            expected_span,
        ))
    );
    let labels = ast_error_label_spans(diagnostic);
    assert_eq!(labels.len(), 1);
    assert_eq!(
        labels[0],
        Some(crate::compiler_frontend::source::SourceSpan::new(
            SourceId::COMPILATION_ROOT,
            LocalSpan::exact(0, "value".len() as u32, &mut expected_builder)
                .expect("the original name span should fit"),
        )),
    );
    let labels = diagnostic.durable_labels().collect::<Vec<_>>();
    assert_eq!(labels.len(), 1);
    assert!(matches!(
        labels[0].message,
        DurableLabelMessage::PreviousDeclaration
    ));
}

#[test]
fn body_local_redeclaration_shapes_use_duplicate_declaration() {
    // Every unambiguous body-local declaration shape after a visible name is a redeclaration,
    // even when the annotation is not a builtin type token.
    for (source, name) in [
        (
            "holder {  -> I32:\n    duplicated = 1\n    duplicated I32 = 2\n    return duplicated\n}\n",
            "duplicated",
        ),
        (
            "holder {  -> I32:\n    duplicated ~= 0\n    duplicated ~= 1\n    return duplicated\n}\n",
            "duplicated",
        ),
        (
            "Record = (\n    field I32,\n)\n\nholder {  -> I32:\n    duplicated = Record(field = 1)\n    duplicated Record = Record(field = 2)\n    return 1\n}\n",
            "duplicated",
        ),
        (
            "AccountId as I32\n\nholder {  -> I32:\n    duplicated = 1\n    duplicated AccountId = 2\n    return duplicated\n}\n",
            "duplicated",
        ),
        (
            "Box type T = (\n    value T,\n)\n\nholder {  -> I32:\n    duplicated = Box(value = 1)\n    duplicated Box of I32 = Box(value = 2)\n    return 1\n}\n",
            "duplicated",
        ),
        (
            "@core/io\n\nholder {  -> I32:\n    duplicated = 1\n    duplicated io.input.Input = 2\n    return duplicated\n}\n",
            "duplicated",
        ),
        (
            "holder {  -> I32:\n    duplicated = [1, 2]\n    duplicated [I32] = [3]\n    return 1\n}\n",
            "duplicated",
        ),
        (
            "holder {  -> I32:\n    duplicated = 1\n    duplicated #= 2\n    return duplicated\n}\n",
            "duplicated",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0002", None);
        assert!(
            diagnostic
                .family_view::<DuplicateDeclarationView>()
                .is_some(),
            "the diagnostic is a duplicate declaration: {source}",
        );

        let mut builder = ExtendedSpanBuilder::new();
        // The earlier binding is the first authored occurrence and the redeclaration is the
        // second; a later use of the same name must not be mistaken for either.
        let mut occurrences = source.match_indices(name).map(|(start, _)| start as u32);
        let previous_start = occurrences.next().expect("the earlier name must occur");
        let duplicate_start = occurrences
            .next()
            .expect("the redeclaration name must occur");
        let duplicate_span = LocalSpan::exact(duplicate_start, name.len() as u32, &mut builder)
            .expect("the duplicate name span must fit");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(SourceSpan::new(SourceId::COMPILATION_ROOT, duplicate_span)),
            "{source}",
        );

        let previous_span = LocalSpan::exact(previous_start, name.len() as u32, &mut builder)
            .expect("the earlier name span must fit");
        assert_eq!(
            ast_error_label_spans(diagnostic),
            vec![Some(SourceSpan::new(
                SourceId::COMPILATION_ROOT,
                previous_span
            ))],
            "{source}",
        );
    }
}

#[test]
fn malformed_marker_spacing_on_an_existing_binding_keeps_the_marker_error() {
    // A binding marker after a visible name proves a declaration attempt, so its own spacing
    // diagnostic wins over expression parsing and matches the new-name behaviour.
    for (source, reason) in [
        (
            "holder {  -> I32:\n    count ~= 0\n    count ~ = 1\n    return count\n}\n",
            "common_syntax_mistake.invalid_mutable_binding_spacing",
        ),
        (
            "holder {  -> I32:\n    count ~= 0\n    count ~ I32 = 1\n    return count\n}\n",
            "common_syntax_mistake.invalid_mutable_binding_spacing",
        ),
        (
            "holder {  -> I32:\n    count = 1\n    count # I32 = 2\n    return count\n}\n",
            "common_syntax_mistake.invalid_compile_time_binding_spacing",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0031", Some(reason));
    }
}

#[test]
fn body_redeclaration_of_a_visible_source_declaration_labels_it() {
    // A shared source declaration keeps its authored binding span, so the earlier top-level
    // binding is the secondary label instead of an unlabelled duplicate.
    for (source, name) in [
        (
            "value #= 1\n\nholder {  -> I32:\n    value I32 = 2\n    return value\n}\n",
            "value",
        ),
        (
            "helper {  -> I32:\n    return 1\n}\n\nholder {  -> I32:\n    helper ~= 2\n    return 1\n}\n",
            "helper",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0002", None);
        let mut builder = ExtendedSpanBuilder::new();
        let mut occurrences = source.match_indices(name).map(|(start, _)| start as u32);
        let previous_start = occurrences.next().expect("the top-level name must occur");
        let duplicate_start = occurrences
            .next()
            .expect("the body redeclaration must occur");
        let duplicate_span = LocalSpan::exact(duplicate_start, name.len() as u32, &mut builder)
            .expect("the duplicate name span must fit");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(SourceSpan::new(SourceId::COMPILATION_ROOT, duplicate_span)),
            "{source}",
        );
        let previous_span = LocalSpan::exact(previous_start, name.len() as u32, &mut builder)
            .expect("the top-level name span must fit");
        assert_eq!(
            ast_error_label_spans(diagnostic),
            vec![Some(SourceSpan::new(
                SourceId::COMPILATION_ROOT,
                previous_span
            ))],
            "{source}: the shared declaration is the previous declaration",
        );
    }
}

#[test]
fn prefixed_write_updates_an_existing_mutable_binding() {
    parse_single_file_ast(
        "holder {  -> I32:\n    count ~= 0\n    ~count = 1\n    return count\n}\n",
    );
}

#[test]
fn plain_write_to_an_existing_mutable_binding_requires_the_prefix() {
    let failure = parse_single_file_ast_diagnostic(
        "holder {  -> I32:\n    count ~= 0\n    count = 1\n    return count\n}\n",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0044",
        Some("invalid_assignment_target.missing_write_prefix"),
    );
}

fn body_prelude_registry() -> ExternalPackageRegistry {
    let mut registry = ExternalPackageRegistry::new();
    registry
        .register_prelude_symbol(
            "prelude_print",
            ExternalSymbolId::Function(ExternalFunctionId::IoPrint),
        )
        .expect("the prelude function alias must register");
    registry
}

#[test]
fn body_local_prelude_collisions_retain_authored_name_span() {
    // Prelude symbols are compiler-owned aliases without an authored binding location; an
    // explicit dependency alias keeps the authored alias span for the secondary label.
    for (source, name, previous_label) in [
        ("io = 1\n", "io", false),
        ("io I32 = 1\n", "io", false),
        ("prelude_print = 1\n", "prelude_print", false),
        ("prelude_print I32 = 1\n", "prelude_print", false),
        ("if true {\n    io = 1\n}\n", "io", false),
        (
            "pair {  -> I32, I32:\n    return 1, 2\n}\nvalue, io = pair()\n",
            "io",
            false,
        ),
        (
            "pair {  -> I32, I32:\n    return 1, 2\n}\nvalue I32, io I32 = pair()\n",
            "io",
            false,
        ),
        (
            "@core/io line as host_line\nhost_line I32 = 1\n",
            "host_line",
            true,
        ),
        ("@core/io as output\noutput = 1\n", "output", false),
        (
            "@core/io line as host_line\npair {  -> I32, I32:\n    return 1, 2\n}\nvalue, host_line I32 = pair()\n",
            "host_line",
            true,
        ),
    ] {
        let failure =
            parse_single_file_ast_build_result_with_registry(source, body_prelude_registry())
                .err()
                .expect("a body binding must not replace a visible prelude binding");
        let failure = freeze_ast_diagnostic_failure(failure);
        let Ok(CompilationOutcome::Diagnosed(reports)) = &failure else {
            panic!("the duplicate declaration should produce a diagnosed result");
        };
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0002", None);
        let facts = diagnostic
            .family_view::<DuplicateDeclarationView>()
            .expect("the diagnostic is a duplicate declaration");
        let (report, _) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .expect("the failure contains its first error report");
        assert_eq!(
            report.context().strings().resolve(facts.name),
            name,
            "{source}"
        );
        let duplicate_start = source
            .rfind(name)
            .expect("the duplicate declaration name must be present")
            as u32;
        let mut expected_builder = ExtendedSpanBuilder::new();
        let expected_span =
            LocalSpan::exact(duplicate_start, name.len() as u32, &mut expected_builder)
                .expect("the duplicate name span must fit the inline representation");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(SourceSpan::new(SourceId::COMPILATION_ROOT, expected_span)),
            "{source}",
        );
        let labels = ast_error_label_spans(diagnostic);
        if previous_label {
            let alias_start = source
                .find(name)
                .expect("the dependency alias name must be present")
                as u32;
            let alias_span =
                LocalSpan::exact(alias_start, name.len() as u32, &mut expected_builder)
                    .expect("the dependency alias span must fit the inline representation");
            assert_eq!(
                labels,
                vec![Some(SourceSpan::new(
                    SourceId::COMPILATION_ROOT,
                    alias_span
                ))],
                "{source}: the authored dependency alias is the earlier binding",
            );
        } else {
            assert!(
                labels.is_empty(),
                "{source}: prelude collisions have no secondary declaration label",
            );
        }
        assert_eq!(
            reports.iter().count(),
            1,
            "{source}: expected one duplicate diagnostic for {name}",
        );
    }
}

#[test]
fn body_local_prelude_lookup_preserves_namespace_and_function_calls() {
    let (result, _, _) = parse_single_file_ast_build_result_with_registry(
        "message = \"hello\"\nio.print(message)\nprelude_print(message)\n",
        body_prelude_registry(),
    )
    .expect("ordinary locals and original prelude calls must remain valid");
    let body = start_function_body(&result.ast);
    assert!(matches!(body[0].kind, NodeKind::VariableDeclaration(_)));
    for statement in &body[1..] {
        let NodeKind::ExpressionStatement(expression) = statement.kind else {
            panic!("the prelude use must remain an expression statement");
        };
        assert!(matches!(
            result.ast.expressions.view(expression).unwrap().operation(),
            ExpressionOperationView::Call(_)
        ));
    }
    assert_eq!(body.len(), 3);
}

#[test]
fn malformed_multi_bind_keeps_missing_target_priority_over_name_collision() {
    let source = "pair {  -> I32, I32:\n    return 1, 2\n}\nio, = pair()\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0002",
        Some("invalid_multi_bind.missing_target_after_comma"),
    );
    let facts = diagnostic
        .family_view::<UnexpectedTokenView>()
        .expect("the diagnostic is an unexpected token");
    assert!(matches!(
        facts.shape,
        UnexpectedTokenShape::MultiBind {
            target_name: None,
            ..
        }
    ));
    let comma = source.rfind(',').expect("the target comma must occur") as u32;
    let mut builder = ExtendedSpanBuilder::new();
    let span = LocalSpan::exact(comma, 1, &mut builder).expect("the comma span must fit");
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, span)),
    );
}

#[test]
fn multi_bind_reports_double_equals_as_equality_mistake() {
    let source = "a ~= 1\nb ~= 2\n~a, ~b == [3, 4]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0031",
        Some("common_syntax_mistake.equality_operator"),
    );
    let operator_start = source.rfind("==").expect("equality should be present") as u32;
    let operator_span = LocalSpan::exact(operator_start, 2, &mut ExtendedSpanBuilder::new())
        .expect("the operator span should fit inline");

    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, operator_span))
    );
}

#[test]
fn multi_bind_reports_reserved_keyword_target_name() {
    let source = "pair {  -> I32, I32:\n    return 1, 2\n}\nbx, by = pair()\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0039", None);
    let facts = diagnostic
        .family_view::<ReservedNameCollisionView>()
        .expect("the multi-bind target must report a reserved name collision");
    assert_eq!(facts.reserved_by, ReservedNameOwner::Keyword);

    let keyword_start = source.rfind("by").expect("the reserved target must occur") as u32;
    let mut builder = ExtendedSpanBuilder::new();
    let keyword_span = LocalSpan::exact(keyword_start, "by".len() as u32, &mut builder)
        .expect("the keyword span must fit");
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, keyword_span)),
    );
}

#[test]
fn reserved_binding_declaration_precedes_later_assignment_name_before_minus() {
    let source = "f {a I32  -> I32:\n    by = a\n    x = by - 1\n    return x\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0039", None);
    let facts = diagnostic
        .family_view::<ReservedNameCollisionView>()
        .expect("the declaration must report a reserved name collision");
    assert_eq!(facts.reserved_by, ReservedNameOwner::Keyword);

    let declaration_start = source
        .find("by")
        .expect("the declaration target must occur") as u32;
    let mut builder = ExtendedSpanBuilder::new();
    let declaration_span = LocalSpan::exact(declaration_start, "by".len() as u32, &mut builder)
        .expect("the keyword span must fit");
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(
            SourceId::COMPILATION_ROOT,
            declaration_span
        )),
        "the earlier declaration must be the first diagnostic, not the later minus",
    );

    let Ok(CompilationOutcome::Diagnosed(reports)) = &failure else {
        panic!("the reserved declaration must produce a diagnosed result");
    };
    assert_eq!(
        reports.iter_severity(DiagnosticSeverity::Error).count(),
        1,
        "the reserved declaration must remain the only reported error",
    );
}

#[test]
fn assignment_name_before_spaced_minus_reports_reserved_collision() {
    let source = "f {a I32  -> I32:\n    x = by - 1\n    return x\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0039", None);
    let facts = diagnostic
        .family_view::<ReservedNameCollisionView>()
        .expect("the assignment name must report a reserved name collision");
    assert_eq!(facts.reserved_by, ReservedNameOwner::Keyword);

    let keyword_start = source.find("by").expect("the reserved name must occur") as u32;
    let mut builder = ExtendedSpanBuilder::new();
    let keyword_span = LocalSpan::exact(keyword_start, "by".len() as u32, &mut builder)
        .expect("the keyword span must fit");
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, keyword_span)),
        "the collision must point at the reserved name, not the minus",
    );

    let Ok(CompilationOutcome::Diagnosed(reports)) = &failure else {
        panic!("the assignment name must produce a diagnosed result");
    };
    assert_eq!(
        reports.iter_severity(DiagnosticSeverity::Error).count(),
        1,
        "the reserved name must remain the only reported error",
    );
}

#[test]
fn compound_assignment_name_before_spaced_minus_reports_reserved_collision() {
    let source = "f {a I32  -> I32:\n    x ~= 0\n    ~x += by - 1\n    return x\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0039", None);
    let facts = diagnostic
        .family_view::<ReservedNameCollisionView>()
        .expect("the compound assignment name must report a reserved name collision");
    assert_eq!(facts.reserved_by, ReservedNameOwner::Keyword);

    let keyword_start = source.find("by").expect("the reserved name must occur") as u32;
    let mut builder = ExtendedSpanBuilder::new();
    let keyword_span = LocalSpan::exact(keyword_start, "by".len() as u32, &mut builder)
        .expect("the keyword span must fit");
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, keyword_span)),
        "the collision must point at the reserved name after the compound assignment",
    );
}

#[test]
fn body_local_prelude_malformed_host_statement_keeps_missing_parenthesis_diagnostic() {
    let source = "@core/io line as print\nprint\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0001", None);
    let facts = diagnostic
        .family_view::<ExpectedTokenView>()
        .expect("the diagnostic is an expected-token failure");
    assert_eq!(
        facts.expected,
        DiagnosticToken::from_static_tag(TokenTag::OPEN_PARENTHESIS),
    );
    assert_eq!(
        facts.found,
        Some(DiagnosticToken::from_static_tag(TokenTag::NEWLINE)),
    );
    let mut builder = ExtendedSpanBuilder::new();
    let span = LocalSpan::exact((source.len() - 1) as u32, 1, &mut builder)
        .expect("the newline span must fit");
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, span)),
    );
}

//  Type mismatch diagnostics
// --------------------------

#[test]
fn rejects_initializer_type_mismatch() {
    let failure = parse_single_file_ast_diagnostic("result F64 = true\n");
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let facts = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("the diagnostic is a type mismatch");
    assert_eq!(facts.context, TypeMismatchContext::Declaration);
    assert_eq!(
        ast_first_error_type_display(&failure, facts.expected),
        "F64"
    );
    assert_eq!(ast_first_error_type_display(&failure, facts.found), "Bool");
}

#[test]
fn rejects_multiline_regular_division_with_operator_on_next_line() {
    assert_declaration_type_mismatch("result I32 = 5\n / 2\n");
}

#[test]
fn rejects_multiline_regular_division_with_operator_at_end_of_line() {
    assert_declaration_type_mismatch("result I32 = 5 /\n 2\n");
}

fn assert_declaration_type_mismatch(source: &str) {
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
}

#[test]
fn rejects_capacity_without_element_for_new_and_visible_body_bindings() {
    for source in [
        "run { :\n    items [8] = [1]\n}\n",
        "run { :\n    items [8] = []\n}\n",
        "make {-> [String]: return [\"a\"]}\nrun {:\n    items [8] = make()\n}\n",
        "run { :\n    known = [1]\n    known [8] = [1]\n}\n",
        "run { :\n    known = [1]\n    known [8]? = none\n}\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some("invalid_collection_type.shorthand_capacity_not_allowed"),
        );
    }
}

#[test]
fn rejects_a_value_binding_as_either_a_plain_type_or_collection_element() {
    for source in [
        "capacity #I32 = 1\nrun { :\n    items ~[capacity] = [1, 2]\n}\n",
        "capacity #I32 = 1\nrun {  -> I32:\n    x capacity = 1\n    return x\n}\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0036", None);
        let mut spans = ExtendedSpanBuilder::new();
        let start = source.rfind("capacity").unwrap() as u32;
        let name =
            LocalSpan::exact(start, "capacity".len() as u32, &mut spans).expect("type name fits");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(SourceSpan::new(SourceId::COMPILATION_ROOT, name))
        );
    }
}

#[test]
fn optional_nested_collection_keeps_each_type_boundary() {
    let (ast, _, _) = parse_single_file_ast("items [[I32]]? = none\n");
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(decl) = &body[0].kind else {
        panic!("expected declaration");
    };

    let outer = ast
        .type_environment
        .option_inner_type(decl.type_id)
        .and_then(|type_id| ast.type_environment.collection_shape(type_id))
        .expect("the option contains the outer collection");
    let inner = ast
        .type_environment
        .collection_shape(outer.element_type)
        .expect("the outer collection contains inner collections");
    assert_eq!(outer.fixed_capacity, None);
    assert_eq!(inner.fixed_capacity, None);
    assert_eq!(
        inner.element_type,
        builtin_type_ids::fixed_scalar(FixedScalar::I32)
    );
}

#[test]
fn fixed_collection_alias_literal_is_accepted() {
    let (ast, _, string_table) = parse_single_file_ast(
        r#"
    Names as [2 String]
    names Names = ["Priya"]
    "#,
    );
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(decl) = &body[0].kind else {
        panic!("expected declaration");
    };

    assert_eq!(
        display_type_with_resolver(
            decl.type_id,
            &ast.type_environment,
            &string_table,
            &PathInternerBuilder::new().freeze(),
        ),
        "[2 String]"
    );
}

#[test]
fn nested_fixed_collection_literal_is_accepted() {
    let (ast, _, string_table) = parse_single_file_ast("grid [2 [3 I32]] = [[1], [2]]\n");
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(decl) = &body[0].kind else {
        panic!("expected declaration");
    };

    assert_eq!(
        display_type_with_resolver(
            decl.type_id,
            &ast.type_environment,
            &string_table,
            &PathInternerBuilder::new().freeze(),
        ),
        "[2 [3 I32]]"
    );
}

#[test]
fn immutable_fixed_collection_from_function_call_is_allowed() {
    let (ast, _, string_table) = parse_single_file_ast(
        r#"
    make {  -> [2 I32]:
        return [1]
    }
    
    items [2 I32] = make()
    "#,
    );
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(decl) = &body[0].kind else {
        panic!("expected declaration");
    };

    assert_eq!(
        display_type_with_resolver(
            decl.type_id,
            &ast.type_environment,
            &string_table,
            &PathInternerBuilder::new().freeze(),
        ),
        "[2 I32]"
    );
}

#[test]
fn generic_identity_preserves_fixed_collection_shape() {
    let (ast, _, string_table) = parse_single_file_ast(
        r#"
    identity type Item {value Item  -> Item:
        return value
    }
    
    items [2 I32] = [1]
    same = identity(items)
    "#,
    );
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(decl) = &body[1].kind else {
        panic!("expected declaration");
    };

    assert_eq!(
        display_type_with_resolver(
            decl.type_id,
            &ast.type_environment,
            &string_table,
            &PathInternerBuilder::new().freeze(),
        ),
        "[2 I32]"
    );
}

#[test]
fn fixed_collection_struct_field_default_allows_empty_literal() {
    parse_single_file_ast(
        r#"
Buffer = (
    items [2 I32] = [],
)

buffer ~= Buffer()
"#,
    );
}

#[test]
fn mutable_empty_fixed_collection_is_allowed() {
    let (ast, _, string_table) = parse_single_file_ast("items ~[2 I32] = []\n");
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(decl) = &body[0].kind else {
        panic!("expected declaration");
    };

    assert_eq!(
        display_type_with_resolver(
            decl.type_id,
            &ast.type_environment,
            &string_table,
            &PathInternerBuilder::new().freeze(),
        ),
        "[2 I32]"
    );
}

#[test]
fn normal_collection_declaration() {
    let (ast, _, string_table) = parse_single_file_ast("items [I32] = [1, 2]\n");
    let body = start_function_body(&ast);
    let NodeKind::VariableDeclaration(decl) = &body[0].kind else {
        panic!("expected declaration");
    };
    assert_eq!(
        display_type_with_resolver(
            decl.type_id,
            &ast.type_environment,
            &string_table,
            &PathInternerBuilder::new().freeze(),
        ),
        "[I32]"
    );
}

#[test]
fn fixed_and_growable_assignment_mismatch_is_rejected() {
    let failure = parse_single_file_ast_diagnostic(
        r#"
growable [I32] = [1]
items [2 I32] = growable
"#,
    );
    assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
}

#[test]
fn exact_fixed_capacity_mismatch_is_rejected() {
    let failure = parse_single_file_ast_diagnostic(
        r#"
three [3 I32] = [1]
items [2 I32] = three
"#,
    );
    assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
}

#[test]
fn retained_binding_markers_work_beyond_the_inline_span_limit() {
    let mut source = String::from("--");
    source.extend(std::iter::repeat_n('x', 1 << 22));
    source.push_str(
        "\ncompute #{-> I32:\n    count ~= 1\n    ~count += 2\n    return count\n}\n\
         answer #= compute()\n\
         result = answer\n",
    );

    let (ast, _, _) = parse_single_file_ast(&source);
    let [node] = start_function_body(&ast) else {
        panic!("only the result binding should reach the entry");
    };
    let NodeKind::VariableDeclaration(result) = &node.kind else {
        panic!("expected the result binding");
    };
    let initializer = ast
        .expressions
        .view(result.value.initializer().unwrap())
        .unwrap();
    let value = match initializer.operation() {
        ExpressionOperationView::Reference(path) => ast.const_values.value_for_path(&path).unwrap(),
        ExpressionOperationView::Constant(value) => value,
        _ => panic!("expected a folded module constant"),
    };
    let expected = FixedScalarValue::signed(FixedScalar::I32, 3).unwrap();
    assert!(matches!(
        ast.const_values.payload(value),
        Some(ConstValuePayload::FixedScalar(actual)) if *actual == expected
    ));

    source.insert(source.rfind("~=").unwrap() + 1, ' ');
    let failure = parse_single_file_ast_diagnostic(&source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0031",
        Some("common_syntax_mistake.invalid_mutable_binding_spacing"),
    );
}

#[test]
fn initializer_terminator_preserves_the_parsed_declaration_anchor() {
    let padding = "🦋".repeat(600);
    let long_type = "LongType".repeat(150);
    let long_target = format!("{long_type} = 1");
    for (target, expected_anchor) in [
        ("= 1", "="),
        ("I32 = 1", "I32"),
        ("~= 1", "~"),
        ("#= 1", "#"),
        (long_target.as_str(), long_type.as_str()),
    ] {
        let source = format!("padding #= \"{padding}\"\nvalue {target}\n");
        let mut strings = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let source_path = path_fork
            .try_intern_portable_path("declarations.moth", &mut strings)
            .expect("test path fits");
        let canonical_path = PathBuf::from("declarations.moth");
        let mut sources =
            SourceDatabase::build([&canonical_path], &canonical_path, None, &mut strings)
                .expect("the authored source must register before tokenization");
        let file_id = sources.get_by_canonical_path(&canonical_path).unwrap().id;
        sources
            .retain_text(file_id, source)
            .expect("the original source snapshot must load");
        let source = sources.retained_text(file_id).unwrap();
        let mut builder = ExtendedSpanBuilder::new();
        let lexed = tokenize(
            source,
            source_path,
            TokenizerEntryMode::SourceFile,
            &StyleDirectiveRegistry::built_ins(),
            &mut strings,
            &mut path_fork,
            file_id,
            &mut builder,
        )
        .expect("the source must tokenize");
        let name = strings.intern("value");
        let declaration_position = (0..lexed.tokens.len())
            .find_map(|index| {
                let index = TokenIndex::try_from_index(index)?;
                let token = lexed.tokens.token(index).ok()?;
                (token.tag() == TokenTag::SYMBOL && token.string_id() == Some(name))
                    .then_some(index.index() + 1)
            })
            .expect("the tokenized source must contain the declaration name");
        let full_range = lexed
            .tokens
            .full_range()
            .expect("the tokenized source must expose a checked full range");
        let mut canonical_cursor = lexed
            .tokens
            .cursor(full_range)
            .expect("the tokenized source must expose canonical tokens");
        canonical_cursor
            .set_position(
                TokenIndex::try_from_index(declaration_position)
                    .expect("the declaration position must fit the canonical index domain"),
            )
            .expect("the canonical cursor must seek to the declaration position");
        let (declaration, declaration_position) = {
            let mut declaration_cursor =
                crate::compiler_frontend::declaration_syntax::DeclarationCursor::new(
                    canonical_cursor,
                );
            let declaration =
                parse_declaration_syntax(&mut declaration_cursor, name, &mut strings, None)
                    .expect("the authored declaration must produce its shell");
            let declaration_position = declaration_cursor.position();
            (declaration, declaration_position)
        };
        let expected_start = source.rfind("value ").unwrap() as u32 + "value ".len() as u32;
        let expected_range = (
            expected_start,
            expected_start + expected_anchor.len() as u32,
        );
        let declaration_span = declaration
            .span
            .expect("the authored declaration must retain its source span");
        assert_eq!(declaration_span.source(), file_id);
        let range = declaration_span.resolve_with(builder.resolver_for(file_id));
        assert_eq!(
            (range.start(), range.end()),
            expected_range,
            "target {target}"
        );
        assert!(
            !builder.is_empty(),
            "the preceding long literal must use the original span table"
        );

        let _context = ScopeContext::new_for_tests(
            ContextKind::Function,
            source_path,
            Rc::new(TopLevelDeclarationTable::new(
                vec![],
                &PathInternerFork::empty(),
            )),
            Arc::new(ExternalPackageRegistry::new()),
            0,
        )
        .with_declaring_file_id(file_id);

        let source_owner = &lexed.tokens;
        let source_range = source_owner
            .full_range()
            .expect("the tokenized source must expose a checked full range");
        let mut owner = AstCursor::from_source_tokens(source_owner, source_range)
            .expect("the tokenized source must expose an AST cursor");
        owner
            .set_position(declaration_position)
            .expect("the canonical cursor must seek to the declaration position");
        let mut initializer = super::declaration_initializer_stream(
            Some(&owner),
            declaration.initializer_range,
            declaration.span,
        )
        .expect("initializer must retain its declaration's source owner");
        assert_eq!(initializer.source_id(), file_id);
        let eof_position = initializer.length();
        initializer
            .set_position(eof_position)
            .expect("initializer EOF position must be within its range");
        assert_eq!(initializer.current_span(), declaration_span);
        let mut source_builder = SourceDatabaseBuilder::new(sources);
        source_builder.retain_span_builder(file_id, builder);
        source_builder
            .finish_source(file_id)
            .expect("the original table must freeze after the final span producer");
        source_builder
            .assemble_finalized_tables()
            .expect("the frozen declaration table should assemble");
        let sources = source_builder
            .finish()
            .expect("the original source owner should satisfy lifecycle invariants");
        let range = initializer.current_span().byte_range(&sources);
        assert_eq!(
            (range.start(), range.end()),
            expected_range,
            "target {target}"
        );
    }
}

#[test]
fn single_declarations_reject_zero_and_multiple_success_slots() {
    for (producer, produced_count) in [
        ("none_here { :\n    return\n}\n", 0),
        (
            "none_here {  -> I32, String:\n    return 1, \"one\"\n}\n",
            2,
        ),
    ] {
        for receiver in ["value = none_here()", "value I32 = none_here()"] {
            let source = format!("{producer}\n{receiver}\n");
            let failure = parse_single_file_ast_diagnostic(&source);
            let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0087", None);
            assert!(ast_error_primary_span(diagnostic).is_some(), "{source}");
            let facts = diagnostic
                .family_view::<InvalidValueReceiverView>()
                .expect("the diagnostic is an invalid value receiver");
            assert_eq!(
                facts.receiver,
                ValueReceiverContext::Declaration,
                "{source}"
            );
            assert_eq!(facts.target_count, 1, "{source}");
            assert_eq!(facts.produced_count, produced_count, "{source}");
        }
    }
}

#[test]
fn assignments_reject_zero_and_multiple_success_slots() {
    for (producer, produced_count) in [
        ("produce { :\n    return\n}\n", 0),
        ("produce {  -> I32, String:\n    return 1, \"one\"\n}\n", 2),
    ] {
        let source = format!("{producer}\nvalue ~= 0\n~value = produce()\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0087", None);
        let facts = diagnostic
            .family_view::<InvalidValueReceiverView>()
            .expect("the diagnostic is an invalid value receiver");
        assert_eq!(facts.receiver, ValueReceiverContext::Assignment, "{source}");
        assert_eq!(facts.target_count, 1, "{source}");
        assert_eq!(facts.produced_count, produced_count, "{source}");
    }
}

#[test]
fn rejects_double_equals_statement_as_equality_mistake() {
    let failure = parse_single_file_ast_diagnostic("x = 1\nx == 1\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0031",
        Some("common_syntax_mistake.equality_operator"),
    );
}

#[test]
fn typed_declaration_reports_equality_written_after_its_separator() {
    let source = "x I32 == 1\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0031",
        Some("common_syntax_mistake.equality_operator"),
    );
    let operator_start = source.find("==").expect("operator should be present") as u32;
    let operator_span = LocalSpan::exact(operator_start, 2, &mut ExtendedSpanBuilder::new())
        .expect("the operator span should fit inline");

    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, operator_span))
    );
}

#[test]
fn rejects_discarded_comparison_statement_with_comparison_reason() {
    let failure = parse_single_file_ast_diagnostic("x = 1\nx is 1\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0025",
        Some("invalid_standalone_statement.comparison"),
    );
}

#[test]
fn doc_attaches_to_an_entry_local_declaration() {
    let (ast, path_fork, string_table) = parse_single_file_ast("$doc [:Local docs.]\nvalue = 1\n");
    assert_eq!(
        ast.doc_fragments.len(),
        1,
        "the declaration should retain one attached doc record"
    );
    let target = ast.doc_fragments[0].target;
    let target_name = path_fork
        .try_component(target)
        .expect("the doc target is a declaration path");
    assert_eq!(string_table.resolve(target_name), "value");
    assert_eq!(
        string_table.resolve(ast.doc_fragments[0].value),
        "Local docs."
    );
    assert!(
        ast.doc_fragments[0].span.is_some(),
        "source docs retain their authored operand span"
    );
}

#[test]
fn todo_attaches_to_a_return_statement_without_runtime_work() {
    let (ast, _path_fork, _string_table) = parse_single_file_ast(
        "calculate {  -> I32:\n    $todo [: Implement the rest.]\n    return 1\n}\n",
    );
    assert!(
        ast.doc_fragments.is_empty(),
        "`$todo` is validation-only and publishes no metadata"
    );
}

#[test]
fn todo_before_a_top_level_runtime_fragment_is_accepted() {
    let (ast, _path_fork, _string_table) = parse_single_file_ast(
        "Record = (value I32)\n\
         $todo Record(3).note()\n$runtime\n[:[1]]\n\
         [:fixed]\n\
         $runtime $todo Record(4).note()\n[:[2]]\n\
         note #{this Record -> String: return \"checked\"}\n",
    );
    assert_eq!(
        ast.const_values.execution_meter().borrow().entered_calls,
        2,
        "each retained operand folds exactly once"
    );
    assert!(
        ast.doc_fragments.is_empty(),
        "`$todo` never becomes documentation metadata"
    );
}

#[test]
fn doc_before_a_top_level_runtime_fragment_is_wrong_target() {
    let source = "$doc [: Runtime docs.]\n$runtime\n[: [1]]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.wrong_target"),
    );
}

#[test]
fn adjacent_source_directive_operands_are_rejected() {
    let source = "calculate {  -> I32:\n    $todo [: one] [: two]\n    return 1\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.unexpected_arguments"),
    );
}

#[test]
fn runtime_marker_rejects_a_note_template() {
    let failure = parse_single_file_ast_diagnostic("$runtime\n[$note: hidden]\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.wrong_context"),
    );
}

#[test]
fn runtime_marker_rejects_a_multiline_note_at_the_authored_directive() {
    let source = "$runtime\n[\n    $note: hidden\n]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.wrong_context"),
    );
    let mut spans = ExtendedSpanBuilder::new();
    let note = LocalSpan::exact(
        source
            .find("$note")
            .expect("fixture contains the directive") as u32,
        "$note".len() as u32,
        &mut spans,
    )
    .expect("directive span fits");
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, note)),
    );
}

#[test]
fn direct_note_root_fragment_is_rejected_at_the_directive() {
    let source = "[$note: hidden]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.wrong_context"),
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(note_span(source)),
        "a direct root note must be reported at its own directive"
    );
}

#[test]
fn direct_multiline_note_root_fragment_is_rejected_at_the_directive() {
    let source = "[\n    $note: hidden\n]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.wrong_context"),
    );
    assert_eq!(ast_error_primary_span(diagnostic), Some(note_span(source)));
}

/// The five-byte `$note` directive span inside `source`.
///
/// WHY: every note placement reports the authored directive, never the enclosing bracket.
fn note_span(source: &str) -> SourceSpan {
    let mut spans = ExtendedSpanBuilder::new();
    let offset = source
        .find("$note")
        .expect("fixture contains the directive") as u32;
    let note =
        LocalSpan::exact(offset, "$note".len() as u32, &mut spans).expect("directive span fits");
    SourceSpan::new(SourceId::COMPILATION_ROOT, note)
}

#[test]
fn template_inside_an_executable_block_is_not_direct_metadata() {
    let source = "if false {\n[:unexpected]\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0025",
        Some("invalid_standalone_statement.standalone_template"),
    );
}

#[test]
fn a_standalone_template_in_a_catch_has_no_expression_replay_consumer() {
    for amount in ["amount = 2", "amount I32 = 2"] {
        let source = format!(
            "one #{{-> I32: return 1}}\nrisky {{-> I32, Error!: return! Error(\"no\")}}\n\
            read {{-> I32:\n value = risky() catch |err| {{\n  {amount}\n  [$html:x[amount]]\n  then 0\n }}\n return value }}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0025",
            Some("invalid_standalone_statement.standalone_template"),
        );
        let range = ast_error_primary_span(diagnostic)
            .unwrap()
            .local()
            .inline_range()
            .unwrap();
        assert_eq!(range.start() as usize, source.find("[$html").unwrap());
    }
}

#[test]
fn note_in_statement_position_is_rejected_at_the_directive() {
    // The statement owner parses the template first, so the note placement rule names the
    // misunderstanding instead of the generic standalone-template rule.
    for source in [
        "run { :\n    [$note: hidden]\n}\n",
        "if false {\n    [$note: hidden]\n}\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0021",
            Some("invalid_template_directive.wrong_context"),
        );
        assert_eq!(ast_error_primary_span(diagnostic), Some(note_span(source)));
    }
}

#[test]
fn note_after_a_root_fragment_reports_the_line_boundary_first() {
    // The line rule owns any code after a root fragment, so a same-line note gets the layout
    // repair before its own placement error.
    let source = "[:x] [$note: hi]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0030",
        Some("invalid_statement_position.content_after_root_fragment"),
    );
    let span = ast_error_primary_span(diagnostic).expect("the follow-on template keeps its span");
    assert_eq!(span.source(), SourceId::COMPILATION_ROOT);
    let spans = ExtendedSpanBuilder::new();
    let range = span.resolve_with(spans.resolver_for(SourceId::COMPILATION_ROOT));
    assert_eq!(
        range.start(),
        source.rfind('[').expect("fixture has a second opener") as u32,
        "the diagnosis should point at the second template opener"
    );
}

#[test]
fn stray_closer_after_a_root_fragment_keeps_its_own_diagnostic() {
    // The line rule passes a `;` on, so the top-level closer check names the stray closer.
    let failure = parse_single_file_ast_diagnostic("[:x];\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0030",
        Some("invalid_statement_position.unexpected_scope_close_at_top_level"),
    );
}

#[test]
fn malformed_statement_template_reports_its_own_error_first() {
    // Statement dispatch parses a template before calling it standalone, so the authored
    // template error is the first one the user needs to fix.
    let failure = parse_single_file_ast_diagnostic("run { :\n    [1 + ]\n}\n");
    assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0024", None);
}

#[test]
fn removed_hash_template_spelling_is_rejected() {
    let source = "#[: removed]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
}

#[test]
fn doc_attaches_to_a_function_local_declaration() {
    let source =
        "calculate {  -> I32:\n    $doc [:Local docs.]\n    value = 1\n    return value\n}\n";
    let (ast, _path_fork, string_table) = parse_single_file_ast(source);
    assert_eq!(ast.doc_fragments.len(), 1);
    assert_eq!(
        string_table.resolve(ast.doc_fragments[0].value),
        "Local docs."
    );
}

#[test]
fn doc_operand_accepts_a_compile_time_string_binding() {
    let source = "label #= \"Constant docs\"\n$doc label\ncalculate {  -> I32:\n    return 1\n}\n";
    let (ast, _path_fork, string_table) = parse_single_file_ast(source);
    assert_eq!(ast.doc_fragments.len(), 1);
    assert_eq!(
        string_table.resolve(ast.doc_fragments[0].value),
        "Constant docs"
    );
}

#[test]
fn template_head_doc_and_todo_forms_are_rejected() {
    for source in ["[$doc: text]\n", "[$todo: text]\n"] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0021",
            Some("invalid_template_directive.wrong_context"),
        );
    }
}

#[test]
fn local_source_directive_target_must_start_on_a_later_line() {
    let failure = parse_single_file_ast_diagnostic("f { :\n    $doc [:x] value = 1\n}\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.dangling_modifier"),
    );
}

#[test]
fn local_multiline_directive_run_attaches_each_annotation() {
    let (ast, _path_fork, string_table) =
        parse_single_file_ast("f { :\n    $doc [:First.]\n    $todo [:Later.]\n    value = 1\n}\n");
    assert_eq!(ast.doc_fragments.len(), 1);
    assert_eq!(string_table.resolve(ast.doc_fragments[0].value), "First.");
}

#[test]
fn local_multiline_duplicate_directives_are_rejected() {
    let failure = parse_single_file_ast_diagnostic(
        "f { :\n    $todo [:First.]\n    $todo [:Second.]\n    value = 1\n}\n",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.duplicate_modifier"),
    );
}

#[test]
fn local_doc_attaches_to_explicitly_typed_declaration() {
    let (ast, _path_fork, string_table) =
        parse_single_file_ast("f { :\n    $doc [:Typed docs.]\n    text #String = \"x\"\n}\n");
    assert_eq!(ast.doc_fragments.len(), 1);
    assert_eq!(
        string_table.resolve(ast.doc_fragments[0].value),
        "Typed docs."
    );
}

#[test]
fn generic_body_local_docs_publish_one_authored_fragment() {
    let (ast, _path_fork, string_table) = parse_single_file_ast(
        "draw type T {name T  -> String:\n    $doc [:Local docs.]\n    text #String = \"x\"\n    return text\n}\nfirst = draw(1)\nsecond = draw(\"a\")\n",
    );
    assert_eq!(
        ast.doc_fragments.len(),
        1,
        "a generic body must publish its authored local docs once, not once per instance"
    );
    assert_eq!(
        string_table.resolve(ast.doc_fragments[0].value),
        "Local docs."
    );
}

#[test]
fn local_doc_attaches_to_a_nominally_typed_declaration() {
    let source = "Note = (text String)\nf {  -> String:\n    $doc [:Nominal docs.]\n    note Note = Note(text = \"x\")\n    return note.text\n}\n";
    let (ast, _path_fork, string_table) = parse_single_file_ast(source);
    assert_eq!(ast.doc_fragments.len(), 1);
    assert_eq!(
        string_table.resolve(ast.doc_fragments[0].value),
        "Nominal docs."
    );
}

#[test]
fn constraints_attach_to_statements_inside_match_and_ordered_arms() {
    for header in [
        "if value {\n        case 1:",
        "if {\n        case value is 1:",
    ] {
        let source = format!(
            "run {{value I32 -> I32:\n    {header}\n            must NOT_USE_FAST_MATH\n            return value + 1\n        else: return value\n    }}\n}}\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_boundary_constraints(
            statement_boundary_at(&ast, &source, "return value + 1"),
            &[ExecutionConstraint::NotUseFastMath],
        );
    }
}

#[test]
fn prepared_directives_require_a_statement_before_folding() {
    for (directive, name) in [("$fast_math", "$fast_math"), ("$todo missing()", "$todo")] {
        let source = format!("{directive}\ncatch {{ then 1 }}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0021",
            Some("invalid_template_directive.dangling_modifier"),
        );
        let range = ast_error_primary_span(diagnostic)
            .unwrap()
            .local()
            .inline_range()
            .unwrap();
        assert_eq!(&source[range.start() as usize..range.end() as usize], name);
    }
}

#[test]
fn source_directive_at_a_match_arm_boundary_is_dangling() {
    let source = "Signal = (:\n    Ready,\n    Waiting,\n)\nf {  -> String:\n    value = Signal::Ready\n    if value {\n        case Ready:\n            $todo [:dangling]\n        case Waiting: return \"waiting\"\n    }\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.dangling_modifier"),
    );
}

#[test]
fn statement_prefixes_reject_compile_time_function_bodies_at_every_depth() {
    // A compile-time body never reaches runtime HIR, so no statement inside one is a target, at
    // any depth. Parsing stops at the first rejected prefix, so each depth gets its own source.
    for (prefix, code, reason) in [
        (
            "$fast_math",
            "MOTH-SYNTAX-0021",
            "invalid_template_directive.compile_time_function_target",
        ),
        (
            "must NOT_USE_FAST_MATH",
            "MOTH-RULE-0093",
            "invalid_constraint_use.compile_time_target",
        ),
        (
            "must NOT_FAIL",
            "MOTH-RULE-0093",
            "invalid_constraint_use.compile_time_target",
        ),
    ] {
        let bodies = [
            format!("    {prefix}\n    return 1\n"),
            format!("    if true {{\n        {prefix}\n        return 1\n    }}\n"),
            format!("    loop true {{\n        {prefix}\n        break\n    }}\n"),
        ];
        for body in bodies {
            let source = format!("square #{{  -> I32:\n{body}}}\n");
            let failure = parse_single_file_ast_diagnostic(&source);
            assert_ast_diagnostic(&failure, code, Some(reason));
        }
    }
}

#[test]
fn each_boundary_keeps_only_the_constraints_it_declares() {
    let source = "\
first {must NOT_FAIL -> I32:
    must NOT_USE_FAST_MATH
    if true {
        must NOT_FAIL
        value = 1
    }
    must NOT_FAIL
    must NOT_USE_FAST_MATH
    return 0
}
second {must NOT_USE_FAST_MATH -> I32:
    must NOT_FAIL
    return 1
}
";
    let (ast, path_fork, string_table) = parse_single_file_ast(source);

    for (name, expected) in [
        ("first", ExecutionConstraint::NotFail),
        ("second", ExecutionConstraint::NotUseFastMath),
    ] {
        assert_boundary_constraints(
            function_boundary_named(&ast, &path_fork, &string_table, name),
            &[expected],
        );
    }
    for (statement, expected) in [
        ("if true {", &[ExecutionConstraint::NotUseFastMath][..]),
        ("value = 1", &[ExecutionConstraint::NotFail]),
        // The earlier sibling's constraint ended with its statement.
        (
            "return 0",
            &[
                ExecutionConstraint::NotUseFastMath,
                ExecutionConstraint::NotFail,
            ],
        ),
        // A different function body never sees the first function's constraints.
        ("return 1", &[ExecutionConstraint::NotFail]),
    ] {
        assert_boundary_constraints(statement_boundary_at(&ast, source, statement), expected);
    }
}

#[test]
fn fast_math_covers_one_statement_and_requires_no_boundary() {
    let source = "\
run {  -> U8:
    first U8 = 200 + 1
    $fast_math
    if true {
        second U8 = 200 + 56
    }
    third U8 = 200 + 2
    return third
}
";
    let (ast, _path_fork, _string_table) = parse_single_file_ast(source);
    assert!(
        ast.constraint_boundaries.is_empty(),
        "a numeric mode is not a verification obligation"
    );
    assert_eq!(
        ast.fast_operation_witnesses.len(),
        1,
        "only the operation inside the annotated statement selects fast semantics: {:?}",
        ast.fast_operation_witnesses
    );
}

#[test]
fn constraints_attach_to_loops_declarations_returns_and_root_statements() {
    let source = "\
run {  -> I32:
    must NOT_FAIL
    loop true {
        break
    }
    must NOT_USE_FAST_MATH
    value = 1
    must NOT_FAIL
    return value
}
must NOT_FAIL
entry = 1
$runtime
must NOT_USE_FAST_MATH
[: [entry]]
next_value = 2
";
    let (ast, _path_fork, _string_table) = parse_single_file_ast(source);

    for (statement, expected) in [
        ("loop true {", ExecutionConstraint::NotFail),
        ("value = 1", ExecutionConstraint::NotUseFastMath),
        ("return value", ExecutionConstraint::NotFail),
        ("entry = 1", ExecutionConstraint::NotFail),
        ("[: [entry]]", ExecutionConstraint::NotUseFastMath),
    ] {
        assert_boundary_constraints(statement_boundary_at(&ast, source, statement), &[expected]);
    }
    assert_eq!(
        statement_boundary_at(&ast, source, "entry = 1").function,
        AstFunctionIdentity::Entry
    );
    assert_eq!(
        ast.constraint_boundaries.len(),
        5,
        "the statement after a constrained runtime fragment requires nothing"
    );
}

#[test]
fn statement_constraint_boundary_covers_the_compound_assignment_rhs() {
    let source = "\
run {  -> I32:
    value ~= 1
    must NOT_USE_FAST_MATH
    ~value += 2
    return value
}
";
    let (ast, _path_fork, _string_table) = parse_single_file_ast(source);
    let boundary = statement_boundary_at(&ast, source, "~value += 2");
    assert_boundary_constraints(boundary, &[ExecutionConstraint::NotUseFastMath]);
    assert_eq!(
        statement_boundary_end(boundary) - statement_boundary_start(boundary),
        "~value += 2".len() as u32,
        "the boundary must end at the authored operand, not before the compound assignment"
    );
}

#[test]
fn mixed_prefix_runs_stack_in_any_order_across_comment_only_lines() {
    for run in [
        "$fast_math\n    must NOT_USE_FAST_MATH\n    must NOT_FAIL",
        "must NOT_FAIL\n    must NOT_USE_FAST_MATH\n    $fast_math",
        "must NOT_FAIL -- total\n    -- still attached\n    $fast_math\n    must NOT_USE_FAST_MATH",
    ] {
        let source =
            format!("run {{  -> U8:\n    {run}\n    value U8 = 200 + 56\n    return value\n}}\n");
        let (ast, _path_fork, _string_table) = parse_single_file_ast(&source);
        assert_boundary_constraints(
            statement_boundary_at(&ast, &source, "value U8"),
            &[
                ExecutionConstraint::NotUseFastMath,
                ExecutionConstraint::NotFail,
            ],
        );
        assert_eq!(ast.fast_operation_witnesses.len(), 1, "{source}");
    }
}

#[test]
fn statement_prefixes_reject_compile_time_declaration_targets() {
    for (prefix, code, reason) in [
        (
            "$fast_math",
            "MOTH-SYNTAX-0021",
            "invalid_template_directive.wrong_target",
        ),
        (
            "must NOT_FAIL",
            "MOTH-RULE-0093",
            "invalid_constraint_use.wrong_target",
        ),
    ] {
        for target in ["value #= 1", "value #I32 = 1"] {
            let source =
                format!("run {{  -> I32:\n    {prefix}\n    {target}\n    return value\n}}\n");
            let failure = parse_single_file_ast_diagnostic(&source);
            assert_ast_diagnostic(&failure, code, Some(reason));
        }
    }
}

#[test]
fn fast_math_rejects_statement_call_spelling() {
    let source = "run {  -> I32:\n    $fast_math()\n    return 1\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.unexpected_arguments"),
    );
}

#[test]
fn a_statement_constraint_needs_one_known_name_on_its_own_line() {
    for (prefix, reason, site) in [
        ("must", "name_expected", "must"),
        ("must 1", "name_expected", "must"),
        ("must NOT_CRASH", "unknown_constraint", "must NOT_CRASH"),
        ("must NOT_FAIL,", "not_on_own_line", "must NOT_FAIL"),
        (
            "must NOT_FAIL value = 1",
            "not_on_own_line",
            "must NOT_FAIL",
        ),
        (
            "$fast_math must NOT_FAIL",
            "not_on_own_line",
            "must NOT_FAIL",
        ),
        (
            "must NOT_FAIL $fast_math",
            "not_on_own_line",
            "must NOT_FAIL",
        ),
        (
            "must NOT_SUSPEND",
            "suspension_on_statement",
            "must NOT_SUSPEND",
        ),
    ] {
        let source = format!("run {{  -> I32:\n    {prefix}\n    return 1\n}}\n");
        assert_statement_constraint_rejected(&source, reason, site);
    }

    // The opening delimiter counts as sharing the constraint's line.
    assert_statement_constraint_rejected(
        "run {: must NOT_FAIL\n    value = 1\n}\n",
        "not_on_own_line",
        "must NOT_FAIL",
    );
}

/// Assert one rejected statement constraint and its primary site.
fn assert_statement_constraint_rejected(source: &str, reason: &str, site: &str) {
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0093",
        Some(&format!("invalid_constraint_use.{reason}")),
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::first(site).span_in(source)),
        "{source}"
    );
}

#[test]
fn blank_line_and_scope_boundary_break_statement_prefix_attachment() {
    for (prefix, code, reason) in [
        (
            "$fast_math",
            "MOTH-SYNTAX-0021",
            "invalid_template_directive.dangling_modifier",
        ),
        (
            "must NOT_FAIL",
            "MOTH-RULE-0093",
            "invalid_constraint_use.dangling",
        ),
    ] {
        for body in [
            format!("    {prefix}\n\n    return 1\n"),
            format!("    if true {{\n        {prefix}\n    }}\n    return 1\n"),
        ] {
            let failure = parse_single_file_ast_diagnostic(&format!("run {{  -> I32:\n{body}}}\n"));
            assert_ast_diagnostic(&failure, code, Some(reason));
        }
    }
}

#[test]
fn a_repeated_statement_constraint_cites_both_spans() {
    let source = "\
run {  -> I32:
    must NOT_FAIL
    $fast_math
    must NOT_FAIL
    return 1
}
";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0093",
        Some("invalid_constraint_use.duplicate"),
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::nth("must NOT_FAIL", 1).span_in(source))
    );
    assert_eq!(
        ast_error_label_spans(diagnostic),
        [Some(LayoutSite::first("must NOT_FAIL").span_in(source))]
    );
}

#[test]
fn duplicate_statement_fast_math_cites_the_earlier_span() {
    let source = "run {  -> I32:\n    $fast_math $fast_math\n    return 1\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.duplicate_modifier"),
    );
    let mut span_builder = ExtendedSpanBuilder::new();
    let first = LocalSpan::exact(
        source
            .find("$fast_math")
            .expect("fixture contains the directive") as u32,
        "$fast_math".len() as u32,
        &mut span_builder,
    )
    .expect("the first directive span fits inline");
    assert_eq!(
        ast_error_label_spans(diagnostic),
        [Some(SourceSpan::new(SourceId::COMPILATION_ROOT, first))],
        "the duplicate must cite the earlier authored directive"
    );
}

#[test]
fn fast_math_is_rejected_in_template_heads() {
    let failure = parse_single_file_ast_diagnostic("[: [$fast_math: body] ]");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.wrong_context"),
    );
}

#[test]
fn docs_and_constraints_stack_on_one_local_declaration() {
    let source = "run {  -> I32:\n    $doc [:Local docs.]\n    must NOT_FAIL\n    value = 1\n    return value\n}\n";
    let (ast, _path_fork, string_table) = parse_single_file_ast(source);
    assert_eq!(
        string_table.resolve(ast.doc_fragments[0].value),
        "Local docs."
    );
    assert_boundary_constraints(
        statement_boundary_at(&ast, source, "value = 1"),
        &[ExecutionConstraint::NotFail],
    );
}

#[test]
fn nested_entry_block_doc_attaches_to_the_local_declaration() {
    let source = "if false {\n    $doc [:Block docs.]\n    value #String = \"x\"\n}\n";
    let (ast, path_fork, string_table) = parse_single_file_ast(source);
    assert_eq!(ast.doc_fragments.len(), 1);
    assert_eq!(
        string_table.resolve(ast.doc_fragments[0].value),
        "Block docs."
    );
    let target_name = path_fork
        .try_component(ast.doc_fragments[0].target)
        .expect("the nested local declaration owns its doc target");
    assert_eq!(string_table.resolve(target_name), "value");
}
