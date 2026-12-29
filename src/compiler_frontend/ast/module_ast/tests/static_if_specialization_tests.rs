//! Static `if` finalisation invariant tests.

use super::*;
use crate::compiler_frontend::ast::ast_nodes::IfBranchMetadata;
use crate::compiler_frontend::ast::expressions::expression_store::ExpressionOp;
use crate::compiler_frontend::ast::statements::value_production::expression_build::constant_result_block_slots;
use crate::compiler_frontend::ast::statements::value_production::types::ValueLexicalScope;
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::{CallableReturnShape, FunctionReturnContract};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

#[test]
fn terminating_value_body_lift_uses_explicit_branch_scope() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let branch_scope = path_fork
        .try_intern_portable_path("branch", &mut string_table)
        .expect("test path fits");
    let nested_scope = path_fork
        .try_intern_portable_path("nested", &mut string_table)
        .expect("test path fits");
    let span: Option<SourceSpan> = None;
    let mut builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let returned = builder
        .fixed_scalar(
            &mut const_values,
            FixedScalarValue::signed(FixedScalar::I32, 1).expect("1 fits I32"),
            span,
            ValueMode::ImmutableOwned,
        )
        .expect("typed scalar")
        .id();
    let nested_terminal = AstNode {
        kind: NodeKind::LexicalScope {
            condition_provenance: Default::default(),
            body: vec![AstNode {
                kind: NodeKind::Return(vec![returned]),
                span,
                scope: nested_scope,
            }],
        },
        span,
        scope: nested_scope,
    };
    let block = builder
        .append_value_block(
            ValueBlock::LexicalScope(ValueLexicalScope {
                condition_provenance: Default::default(),
                body: vec![nested_terminal],
                scope: branch_scope,
                result_type_ids: vec![builtin_type_ids::fixed_scalar(FixedScalar::I32)],
                folded_result: false,
            }),
            span,
        )
        .expect("valid value block");
    let value = builder
        .append_expression(
            ExpressionOp::ValueBlock(block),
            span,
            builtin_type_ids::fixed_scalar(FixedScalar::I32),
            ValueMode::ImmutableOwned,
        )
        .expect("typed value block")
        .id();
    let receiver = NodeKind::Return(vec![value]);

    let (_, lifted_scope, _) = take_terminal_receiver_body(&receiver, &builder, &const_values)
        .expect("valid expression owner")
        .expect("purely terminating selected body should replace its receiver");

    assert_eq!(lifted_scope, branch_scope);
    let ExpressionOperationView::ValueBlock(ValueBlock::LexicalScope(original)) =
        builder.view(value).expect("retained root").operation()
    else {
        panic!("lifting must preserve the shared expression operation");
    };
    assert_eq!(
        original.body.len(),
        1,
        "another candidate still owns its original body"
    );
}

#[test]
fn inactive_static_branch_drops_nested_provenance() {
    use crate::compiler_frontend::ast::generic_functions::IfGenericRequestRanges;
    use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
    use crate::compiler_frontend::ast::templates::tir::TemplateIrStore;
    use crate::compiler_frontend::synthetic_interface_provenance::{
        SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity, SyntheticInterfaceProvenance,
    };
    use std::cell::RefCell;
    use std::rc::Rc;

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let span: Option<SourceSpan> = None;
    let mut builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let function_path = path_fork
        .try_intern_portable_path("selected", &mut string_table)
        .expect("test path fits");
    let then_scope = path_fork
        .try_intern_portable_path("then", &mut string_table)
        .expect("test path fits");
    let else_scope = path_fork
        .try_intern_portable_path("else", &mut string_table)
        .expect("test path fits");
    let nested_scope = path_fork
        .try_intern_portable_path("nested", &mut string_table)
        .expect("test path fits");
    let nested_condition = builder
        .bool(&mut const_values, true, span, ValueMode::ImmutableOwned)
        .expect("typed bool")
        .id();
    let nested_condition = builder
        .with_synthetic_interface_provenance(
            builder.own(nested_condition),
            SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
                SyntheticInterfaceClass::ProjectContext,
                "source-config",
                "enabled",
            )),
        )
        .expect("occurrence provenance")
        .id();
    let nested_if = AstNode {
        kind: NodeKind::If(
            nested_condition,
            Vec::new(),
            Some(Vec::new()),
            IfBranchMetadata::new(
                IfGenericRequestRanges::default(),
                nested_scope,
                Some(nested_scope),
            ),
        ),
        span,
        scope: nested_scope,
    };
    let outer_condition = builder
        .bool(&mut const_values, false, span, ValueMode::ImmutableOwned)
        .expect("typed bool")
        .id();
    let outer_if = AstNode {
        kind: NodeKind::If(
            outer_condition,
            vec![nested_if],
            Some(Vec::new()),
            IfBranchMetadata::new(
                IfGenericRequestRanges::default(),
                then_scope,
                Some(else_scope),
            ),
        ),
        span,
        scope: then_scope,
    };
    let mut ast = vec![AstNode {
        kind: NodeKind::Function(function_path, FunctionSignature::default(), vec![outer_if]),
        span,
        scope: else_scope,
    }];

    let specialization = StaticIfSpecialization::run(
        &mut ast,
        &mut const_values,
        &mut builder,
        Rc::new(RefCell::new(TemplateIrStore::new())),
        &mut string_table,
        &TypeEnvironment::new(),
        None,
    )
    .expect("static literal conditions should specialize");

    assert!(
        specialization.function_provenance.is_empty(),
        "provenance from a nested condition in an inactive outer branch must be discarded: {:?}",
        specialization.function_provenance
    );
}

#[test]
fn selected_value_root_keeps_authored_sibling_immutable() {
    use crate::compiler_frontend::ast::generic_functions::IfGenericRequestRanges;
    use crate::compiler_frontend::ast::statements::value_production::types::{
        ProducedValues, ValueIfBlock,
    };
    use crate::compiler_frontend::ast::templates::tir::TemplateIrStore;
    use std::cell::RefCell;
    use std::rc::Rc;

    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let scope = paths
        .try_intern_portable_path("selected", &mut strings)
        .expect("scope");
    let mut builder = AstExpressionBuilder::new().unwrap();
    let mut constants = ConstValueStore::default();
    let condition = builder
        .bool(&mut constants, true, None, ValueMode::ImmutableOwned)
        .expect("condition")
        .id();
    let selected_value = builder
        .bool(&mut constants, false, None, ValueMode::ImmutableOwned)
        .expect("selected value")
        .id();
    let body = vec![AstNode {
        kind: NodeKind::ThenValue(ProducedValues {
            expressions: vec![selected_value],
            span: None,
        }),
        span: None,
        scope,
    }];
    let block = builder
        .append_value_block(
            ValueBlock::If(ValueIfBlock {
                condition,
                then_body: body.clone(),
                else_body: body,
                then_scope: scope,
                else_scope: scope,
                span: None,
                generic_request_ranges: IfGenericRequestRanges::default(),
                result_type_ids: vec![builtin_type_ids::BOOL],
            }),
            None,
        )
        .expect("authored block");
    let authored = builder
        .append_expression(
            ExpressionOp::ValueBlock(block),
            None,
            builtin_type_ids::BOOL,
            ValueMode::ImmutableOwned,
        )
        .expect("authored root")
        .id();
    let mut ast = vec![AstNode {
        kind: NodeKind::Return(vec![authored]),
        span: None,
        scope,
    }];
    StaticIfSpecialization::run(
        &mut ast,
        &mut constants,
        &mut builder,
        Rc::new(RefCell::new(TemplateIrStore::new())),
        &mut strings,
        &TypeEnvironment::new(),
        None,
    )
    .expect("selection");
    let NodeKind::Return(values) = &ast[0].kind else {
        panic!("producing receiver retained");
    };
    assert_ne!(values[0], authored);
    assert!(matches!(
        builder.view(authored).expect("sibling root").operation(),
        ExpressionOperationView::ValueBlock(ValueBlock::If(_)),
    ));
    let ExpressionOperationView::ValueBlock(ValueBlock::LexicalScope(selected)) =
        builder.view(values[0]).expect("selected root").operation()
    else {
        panic!("selected scoped body");
    };
    assert!(
        constant_result_block_slots(builder.view(values[0]).expect("selected root"))
            .expect("authored scope is not a malformed folded carrier")
            .is_none()
    );
    let NodeKind::ThenValue(produced) = &selected.body[0].kind else {
        panic!("produced value");
    };
    assert_eq!(
        produced.expressions,
        vec![selected_value],
        "unchanged child IDs are reused"
    );
}

#[test]
fn authored_start_and_entry_record_provenance_under_distinct_identities() {
    use crate::compiler_frontend::ast::generic_functions::IfGenericRequestRanges;
    use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
    use crate::compiler_frontend::ast::templates::tir::TemplateIrStore;
    use crate::compiler_frontend::synthetic_interface_provenance::{
        SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity, SyntheticInterfaceProvenance,
    };
    use crate::compiler_frontend::tests::ast_fixture_support::{entry_start_node, function_node};
    use std::cell::RefCell;
    use std::rc::Rc;

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let span: Option<SourceSpan> = None;
    let mut builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let start_path = path_fork
        .try_intern_portable_path("start", &mut string_table)
        .expect("test path fits");

    let mut build_provenance_condition =
        |member: &str, path_fork: &mut PathInternerFork, string_table: &mut StringTable| {
            let then_scope = path_fork
                .try_intern_portable_path(&format!("then-{member}"), string_table)
                .expect("test path fits");
            let else_scope = path_fork
                .try_intern_portable_path(&format!("else-{member}"), string_table)
                .expect("test path fits");
            let condition = builder
                .bool(&mut const_values, true, span, ValueMode::ImmutableOwned)
                .expect("typed bool")
                .id();
            let condition = builder
                .with_synthetic_interface_provenance(
                    builder.own(condition),
                    SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
                        SyntheticInterfaceClass::ProjectContext,
                        "source-config",
                        member,
                    )),
                )
                .expect("occurrence provenance")
                .id();
            AstNode {
                kind: NodeKind::If(
                    condition,
                    Vec::new(),
                    Some(Vec::new()),
                    IfBranchMetadata::new(
                        IfGenericRequestRanges::default(),
                        then_scope,
                        Some(else_scope),
                    ),
                ),
                span,
                scope: then_scope,
            }
        };

    let authored_if =
        build_provenance_condition("authored-start", &mut path_fork, &mut string_table);
    let entry_if = build_provenance_condition("entry-start", &mut path_fork, &mut string_table);

    let mut ast = vec![
        function_node(
            start_path,
            FunctionSignature::default(),
            vec![authored_if],
            span,
        ),
        entry_start_node(
            FunctionSignature {
                parameters: vec![],
                return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                    [],
                    None,
                )),
            },
            vec![entry_if],
        ),
    ];

    let specialization = StaticIfSpecialization::run(
        &mut ast,
        &mut const_values,
        &mut builder,
        Rc::new(RefCell::new(TemplateIrStore::new())),
        &mut string_table,
        &TypeEnvironment::new(),
        None,
    )
    .expect("static literal conditions should specialize");

    let provenance = specialization.function_provenance;
    let authored = provenance
        .get(&AstFunctionIdentity::Authored(start_path))
        .expect("the authored start must own its selected provenance");
    assert_eq!(
        authored.source_config_member_names().collect::<Vec<_>>(),
        vec!["authored-start"],
        "the authored start must not absorb the entry's provenance"
    );
    let entry = provenance
        .get(&AstFunctionIdentity::Entry)
        .expect("the entry must own its selected provenance");
    assert_eq!(
        entry.source_config_member_names().collect::<Vec<_>>(),
        vec!["entry-start"],
        "the entry must not absorb the authored start's provenance"
    );
}

#[test]
fn authored_static_choices_keep_a_catchs_exact_ancestry() {
    use crate::compiler_frontend::ast::expressions::expression_types::FallibleHandling;
    use crate::compiler_frontend::ast::expressions::failure_classification::project_failure_equation;
    use crate::compiler_frontend::ast::expressions::failure_facts::{
        ExpressionFailureFacts, FailureDisposition, ImplicitFailureContributor,
        ImplicitFailureSource,
    };
    use crate::compiler_frontend::ast::statements::control_flow_exits::StaticIfArm;
    use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
    use crate::compiler_frontend::ast::statements::value_production::types::{
        ProducedValues, ValueCatchBlock, ValueIfBlock,
    };
    use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId};
    use crate::compiler_frontend::tests::ast_fixture_support::{
        function_node, make_test_variable, node,
    };

    let mut paths = PathInternerFork::empty();
    let mut strings = StringTable::new();
    let owner = paths
        .try_intern_portable_path("fixture", &mut strings)
        .unwrap();
    let outer_scope = paths
        .try_intern_portable_path("fixture/outer", &mut strings)
        .unwrap();
    let terminal_scope = paths
        .try_intern_portable_path("fixture/terminal", &mut strings)
        .unwrap();
    let producing_scope = paths
        .try_intern_portable_path("fixture/producing", &mut strings)
        .unwrap();
    let dormant_scope = paths
        .try_intern_portable_path("fixture/dormant", &mut strings)
        .unwrap();
    let caught_target = paths
        .try_intern_portable_path("caught", &mut strings)
        .unwrap();
    let sibling_target = paths
        .try_intern_portable_path("sibling", &mut strings)
        .unwrap();
    let tail_target = paths
        .try_intern_portable_path("tail", &mut strings)
        .unwrap();
    let message_target = paths
        .try_intern_portable_path("message", &mut strings)
        .unwrap();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut span = |offset| {
        SourceSpan::new(
            SourceId::from_index(0),
            LocalSpan::exact(offset, 3, &mut span_builder).unwrap(),
        )
    };
    let check_span = span(30);
    let first_span = span(10);
    let second_span = span(60);
    let message_span = span(95);
    let mut builder = AstExpressionBuilder::new().unwrap();
    let mut constants = ConstValueStore::default();
    let yes = builder
        .bool(&mut constants, true, None, ValueMode::ImmutableOwned)
        .unwrap()
        .id();
    let no = builder
        .bool(&mut constants, false, None, ValueMode::ImmutableOwned)
        .unwrap()
        .id();

    let make_call = |builder: &mut AstExpressionBuilder, target, disposition, result_type, span| {
        let call = builder
            .function_call_with_typed_arguments(target, vec![], vec![result_type], span)
            .unwrap();
        let mut facts = ExpressionFailureFacts {
            disposition,
            ..Default::default()
        };
        facts.record_implicit(ImplicitFailureContributor {
            span,
            codes: &[],
            source: ImplicitFailureSource::PrivateCall(target),
        });
        builder.with_failure_facts(call, facts).unwrap().id()
    };
    let protected = make_call(
        &mut builder,
        caught_target,
        FailureDisposition::HandledByCatch {
            error_type_id: builtin_type_ids::BOOL,
        },
        builtin_type_ids::BOOL,
        Some(check_span),
    );
    let sibling = make_call(
        &mut builder,
        sibling_target,
        FailureDisposition::Pending,
        builtin_type_ids::BOOL,
        None,
    );
    let tail = make_call(
        &mut builder,
        tail_target,
        FailureDisposition::Pending,
        builtin_type_ids::BOOL,
        None,
    );
    let message = make_call(
        &mut builder,
        message_target,
        FailureDisposition::Pending,
        builtin_type_ids::STRING,
        Some(message_span),
    );
    let take = |expression| {
        node(
            NodeKind::ThenValue(ProducedValues {
                expressions: vec![expression],
                span: None,
            }),
            None,
        )
    };
    let returning = |expression| node(NodeKind::Return(vec![expression]), None);
    let value_block = |builder: &mut AstExpressionBuilder, block, span| {
        let block = builder.append_value_block(block, span).unwrap();
        builder
            .append_expression(
                ExpressionOp::ValueBlock(block),
                span,
                builtin_type_ids::BOOL,
                ValueMode::ImmutableOwned,
            )
            .unwrap()
            .id()
    };
    let caught = value_block(
        &mut builder,
        ValueBlock::Catch(ValueCatchBlock {
            handled_value: protected,
            handler: FallibleHandling::Handler {
                scope: None,
                error: None,
                body: vec![take(no)],
            },
            result_type_ids: vec![builtin_type_ids::BOOL],
        }),
        Some(check_span),
    );
    let inline = |builder: &mut AstExpressionBuilder, then_value, span| {
        value_block(
            builder,
            ValueBlock::If(ValueIfBlock {
                condition: no,
                then_body: vec![take(then_value)],
                else_body: vec![take(no)],
                then_scope: outer_scope,
                else_scope: outer_scope,
                span: Some(span),
                generic_request_ranges: IfGenericRequestRanges::default(),
                result_type_ids: vec![builtin_type_ids::BOOL],
            }),
            Some(span),
        )
    };
    let first = inline(&mut builder, caught, first_span);
    let second = inline(&mut builder, sibling, second_span);
    let terminal = value_block(
        &mut builder,
        ValueBlock::If(ValueIfBlock {
            condition: yes,
            then_body: vec![
                returning(no),
                node(
                    NodeKind::WhileLoop(
                        no,
                        vec![node(
                            NodeKind::If(
                                no,
                                vec![node(
                                    NodeKind::Assert {
                                        condition: yes,
                                        message,
                                    },
                                    Some(message_span),
                                )],
                                None,
                                IfBranchMetadata::new(
                                    IfGenericRequestRanges::default(),
                                    dormant_scope,
                                    None,
                                ),
                            ),
                            None,
                        )],
                    ),
                    None,
                ),
            ],
            else_body: vec![take(no)],
            then_scope: terminal_scope,
            else_scope: producing_scope,
            span: None,
            generic_request_ranges: IfGenericRequestRanges::default(),
            result_type_ids: vec![builtin_type_ids::BOOL],
        }),
        None,
    );
    let receiver = |expression| {
        node(
            NodeKind::VariableDeclaration(make_test_variable(owner, expression, &builder)),
            None,
        )
    };
    let outer = node(
        NodeKind::If(
            no,
            vec![
                receiver(first),
                receiver(second),
                receiver(terminal),
                returning(tail),
            ],
            Some(vec![returning(no)]),
            IfBranchMetadata::new(IfGenericRequestRanges::default(), outer_scope, None),
        ),
        None,
    );
    let source = [function_node(
        owner,
        FunctionSignature::default(),
        vec![outer],
        None,
    )];
    let types = TypeEnvironment::new();
    let templates = Rc::new(RefCell::new(TemplateIrStore::new()));
    let candidate = StaticIfCandidate::prepare(
        &source,
        &mut constants,
        &mut builder,
        Rc::clone(&templates),
        &mut strings,
        &types,
        None,
    )
    .expect("static choice capture");
    let outer = StaticIfSite::Statement(outer_scope);
    let first = StaticIfSite::InlineValue {
        scope: outer_scope,
        span: first_span,
    };
    let second = StaticIfSite::InlineValue {
        scope: outer_scope,
        span: second_span,
    };
    let terminal = StaticIfSite::ValueBlock(terminal_scope);
    let dormant = StaticIfSite::Statement(dormant_scope);
    assert_eq!(candidate.selections().len(), 5);
    assert!(!candidate.selections()[&outer]);
    assert!(!candidate.selections()[&first]);
    assert!(!candidate.selections()[&second]);
    assert!(candidate.selections()[&terminal]);
    assert!(!candidate.selections()[&dormant]);

    let NodeKind::Function(_, signature, body) = &source[0].kind else {
        panic!("authored callable");
    };
    let equation = project_failure_equation(
        body,
        &signature.return_contract,
        &templates.borrow(),
        &constants,
        &builder,
        candidate.selections(),
    )
    .expect("authored equation");
    let [check] = equation.inactive_catches.as_slice() else {
        panic!("one inactive catch");
    };
    assert_eq!(check.check.catch_span, Some(check_span));
    assert!(check.check.eligibility_only);
    let choose = |site, then_branch| StaticIfArm { site, then_branch };
    assert_eq!(
        check.ancestry.as_ref(),
        &[choose(outer, true), choose(first, true)]
    );

    assert!(
        !equation.evaluate_for_test(&[], |_| true).0,
        "the actual outer selection returns cleanly"
    );
    assert_eq!(
        equation
            .evaluate_for_test(&check.ancestry, |target| target != caught_target)
            .1,
        vec![vec![false]]
    );
    assert_eq!(
        equation.evaluate_for_test(&check.ancestry, |_| true).1,
        vec![vec![true]]
    );
    assert!(!equation.evaluate_for_test(&check.ancestry, |_| true).0);
    let mut changes = check.ancestry.to_vec();
    changes.push(choose(second, true));
    assert!(
        equation
            .evaluate_for_test(&changes, |target| target == sibling_target)
            .0
    );
    changes.pop();
    changes.push(choose(terminal, false));
    assert!(
        equation
            .evaluate_for_test(&changes, |target| target == tail_target)
            .0
    );
    let [assertion] = equation.inactive_assertions.as_slice() else {
        panic!("one inactive assertion message")
    };
    assert_eq!(
        assertion.ancestry.as_ref(),
        &[
            choose(outer, true),
            choose(terminal, true),
            choose(dormant, true)
        ]
    );
    let [contributor] = assertion.contributors.as_slice() else {
        panic!("one message contributor")
    };
    assert_eq!(contributor.span, Some(message_span));
    let (escapes, _, messages) =
        equation.evaluate_for_test(&assertion.ancestry, |target| target == message_target);
    assert!(
        !escapes,
        "a validation-only message contributes no escaping failure"
    );
    assert_eq!(messages, vec![vec![true]]);
}
