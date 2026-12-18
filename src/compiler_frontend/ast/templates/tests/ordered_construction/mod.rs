//! Ordered construction at the AST boundary.
//!
//! Declarations and selection cover when calls run; replay checks what each
//! occurrence receives. Capacity tests separate emitted bounds from inactive
//! proofs. Share the two declaration schedules and value and diagnostic checks here.

use crate::compiler_frontend::ast::Ast;
use crate::compiler_frontend::ast::ast_nodes::NodeKind;
use crate::compiler_frontend::ast::const_values::store::ConstStringValue;
use crate::compiler_frontend::ast::const_values::{
    ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExprId, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::compiler_errors::CompilationResult;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data::InvalidCollectionTypeView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::InvalidTemplateStructureView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::TypeMismatchView;
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::{
    InvalidTemplateStructureReason, OrderedConstructionRestriction, RedundantTemplateBodyRepair,
    TypeMismatchContext,
};
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::tests::ast_fixture_support::start_function_body;
use crate::compiler_frontend::tests::parse_support::{
    assert_ast_diagnostic, ast_error_count, ast_error_label_spans, ast_error_primary_span,
    ast_first_error_rendered_message, parse_single_file_ast, parse_single_file_ast_diagnostic,
};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

mod capacity;
mod declarations;
mod decorators;
mod diagnostics;
mod inactive_capacity;
mod inference;
mod replay;
mod selection;
mod spread;
mod values;

// Both declaration schedules must agree: the ordinary schedule and one with an
// unrelated immutable const receiver method that these fixtures never call.
const DECLARATION_SCHEDULE_PREFIXES: [&str; 2] = [
    "",
    "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
];

fn i32_value(value: i64) -> FixedScalarValue {
    FixedScalarValue::signed(FixedScalar::I32, value).expect("test literal fits I32")
}

fn expression_view(ast: &Ast, id: ExprId) -> ExpressionView<'_> {
    ast.expressions
        .view(id)
        .expect("expression id from parsed AST")
}

#[track_caller]
fn folded_result(ast: &Ast) -> &ConstValuePayload {
    let NodeKind::VariableDeclaration(decl) = &start_function_body(ast)[0].kind else {
        panic!("expected a result binding");
    };
    let initializer = expression_view(ast, decl.value.initializer().expect("fixture initializer"));
    let value = match initializer.operation() {
        ExpressionOperationView::Reference(path) => {
            ast.const_values.value_for_path(&path).expect("const path")
        }
        ExpressionOperationView::Constant(value) => value,
        _ => panic!("expected a folded constant"),
    };
    ast.const_values
        .payload(value)
        .expect("folded result payload")
}

#[track_caller]
fn folded_collection<'a>(ast: &'a Ast, source: &str) -> &'a [ConstValueId] {
    let ConstValuePayload::Collection(items) = folded_result(ast) else {
        panic!("expected a folded collection for {source}");
    };
    items
}

#[track_caller]
fn assert_i32_items(store: &ConstValueStore, items: &[ConstValueId], expected: &[i64]) {
    assert_eq!(items.len(), expected.len());
    for (item, expected) in items.iter().zip(expected) {
        assert!(matches!(
            store.payload(*item),
            Some(ConstValuePayload::FixedScalar(value)) if *value == i32_value(*expected)
        ));
    }
}

#[track_caller]
fn folded_result_i32(ast: &Ast) -> FixedScalarValue {
    match folded_result(ast) {
        ConstValuePayload::FixedScalar(scalar) => *scalar,
        _ => panic!("expected a folded integer"),
    }
}

#[track_caller]
fn assert_capacity_overflow(
    failure: &CompilationResult<()>,
) -> (DiagnosticView<'_>, InvalidCollectionTypeView) {
    let diagnostic = assert_ast_diagnostic(
        failure,
        "MOTH-SYNTAX-0016",
        Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
    );
    let facts = diagnostic
        .family_view::<InvalidCollectionTypeView>()
        .expect("collection capacity facts");
    (diagnostic, facts)
}

#[track_caller]
fn assert_inline_span_at_marker(
    span: Option<SourceSpan>,
    source: &str,
    marker: &str,
    length: usize,
) {
    let range = span
        .expect("authored diagnostic span")
        .local()
        .inline_range()
        .expect("short span");
    let start = source.find(marker).expect("fixture marker");
    assert_eq!(
        (range.start() as usize, range.end() as usize),
        (start, start + length),
        "{source}"
    );
}

#[track_caller]
fn assert_folded_text_result(source: &str, expected: &str) {
    let (ast, _, strings) = parse_single_file_ast(source);
    let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast) else {
        panic!("expected a folded String for {source}");
    };
    assert_eq!(strings.resolve(*text), expected);
}
