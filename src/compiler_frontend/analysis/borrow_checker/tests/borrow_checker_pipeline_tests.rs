//! Borrow-checker frontend pipeline regression tests.
//!
//! WHAT: runs full frontend entrypoints and asserts borrow-check failures surface through them.
//! WHY: the borrow checker is only useful if orchestration preserves and reports its diagnostics.

use crate::compiler_frontend::CompilerFrontend;
use crate::compiler_frontend::ast::ast_nodes::NodeKind;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::{AstExpressionBuilder, ExprId};
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::{CallableReturnShape, FunctionReturnContract};
use crate::compiler_frontend::module_compilation::artefact::{
    ModuleCompilerMetadata, ModuleExecutable, ModuleLinkFacts,
};
use crate::compiler_frontend::module_compilation::{FrontendOptions, Module};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceDatabase, SourceSpan};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::ast_fixture_support::entry_start_node;
use crate::compiler_frontend::tests::ast_fixture_support::{
    assignment_target, immutable_reference_expr, make_test_variable, node, symbol,
    test_source_location,
};
use crate::compiler_frontend::tests::borrow_fixture_support::run_borrow_checker;
use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
use crate::compiler_frontend::tests::hir_fixture_support::lower_hir;
use crate::compiler_frontend::tests::type_id_fixture_support::build_ast_with_registered_types;
use std::sync::Arc;

use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

fn i32_expression(
    builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    value: i64,
    span: Option<SourceSpan>,
    mode: ValueMode,
) -> ExprId {
    builder
        .fixed_scalar(
            const_values,
            FixedScalarValue::signed(FixedScalar::I32, value).expect("I32 literal in range"),
            span,
            mode,
        )
        .expect("fixture scalar fits store")
        .id()
}

#[test]
fn frontend_check_borrows_propagates_failures() {
    let mut path_fork = crate::compiler_frontend::symbols::path_interner::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let mut builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let type_environment = TypeEnvironment::new();

    let x = symbol("x", &mut path_fork, &mut string_table);
    let y = symbol("y", &mut path_fork, &mut string_table);
    let z = symbol("z", &mut path_fork, &mut string_table);
    // The conflicting borrow is spanned so its frozen primary site can name its owning domain.
    let conflict_span = SourceSpan::new(
        crate::compiler_frontend::source::SourceId::from_index(1),
        crate::compiler_frontend::source::LocalSpan::source_start(),
    );

    let start_fn = entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    x,
                    i32_expression(
                        &mut builder,
                        &mut const_values,
                        1,
                        test_source_location(1),
                        ValueMode::MutableOwned,
                    ),
                    &builder,
                )),
                test_source_location(1),
            ),
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    y,
                    builder
                        .reference_with_type_id(
                            x,
                            builtin_type_ids::fixed_scalar(FixedScalar::I32),
                            test_source_location(2),
                            ValueMode::MutableReference,
                        )
                        .expect("fixture reference fits store")
                        .id(),
                    &builder,
                )),
                test_source_location(2),
            ),
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    z,
                    immutable_reference_expr(
                        &mut builder,
                        x,
                        builtin_type_ids::fixed_scalar(FixedScalar::I32),
                        Some(conflict_span),
                    ),
                    &builder,
                )),
                Some(conflict_span),
            ),
        ],
    );

    let external_package_registry =
        Arc::new(crate::compiler_frontend::external_packages::ExternalPackageRegistry::new());
    let ast =
        build_ast_with_registered_types(vec![start_fn], builder, const_values, type_environment);

    let style_directives = StyleDirectiveRegistry::built_ins();
    let source_files = Arc::new(SourceDatabase::empty());
    let mut frontend = CompilerFrontend::new(
        FrontendOptions::default(),
        string_table,
        path_fork,
        &style_directives,
        &external_package_registry,
        None,
        &source_files,
    );
    let lowered = frontend
        .generate_hir(
            ast,
            crate::compiler_frontend::hir::functions::HirFunctionOriginLookup::default(),
            None,
            Default::default(),
        )
        .expect("test HIR should lower");
    let hir = lowered.hir_module;
    let type_environment = lowered.type_environment;
    let generated_owner =
        FrozenIdentityHandle::for_domain(StablePackageIdentity::project_local("generated"));
    let mut warnings = crate::compiler_frontend::compiler_messages::DiagnosticBag::new();
    let result = crate::compiler_frontend::analysis::borrow_checker::check_borrows_cold(
        &hir,
        &type_environment,
        frontend.external_package_registry,
        &frontend.path_fork,
        &frontend.string_table,
    );
    let failure = frontend
        .prepare_borrow_check_result(
            result,
            &type_environment,
            &mut warnings,
            Some(&generated_owner),
        )
        .expect_err("borrow checking should fail");
    let failure =
        crate::compiler_frontend::tests::parse_support::freeze_ast_diagnostic_failure(failure);
    let diagnostic = crate::compiler_frontend::tests::parse_support::first_ast_error_view(&failure);
    assert_eq!(diagnostic.descriptor().code, "MOTH-BORROW-0003");
    let conflict = diagnostic
        .family_view::<
            crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::SharedMutableConflictView,
        >()
        .expect("the failure should retain the shared/mutable conflict facts");
    assert_eq!(
        conflict.existing_access,
        crate::compiler_frontend::compiler_messages::BorrowAccessKind::Mutable
    );
    assert_eq!(
        conflict.requested_access,
        crate::compiler_frontend::compiler_messages::BorrowAccessKind::Shared
    );
    assert!(
        matches!(
            diagnostic.primary_site(),
            crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Foreign {
                context,
                ..
            } if match (context, generated_owner.get()) {
                (Some(context), Some(owner)) => std::ptr::eq(context, owner),
                (None, None) => true,
                _ => false,
            }
        ),
        "generated borrow diagnostics must retain their HIR owner domain"
    );
}

#[test]
fn successful_borrow_report_can_be_stored_on_module() {
    let mut path_fork = crate::compiler_frontend::symbols::path_interner::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let external_package_registry = default_external_package_registry(&mut string_table);
    let mut builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let type_environment = TypeEnvironment::new();

    let counter = symbol("counter", &mut path_fork, &mut string_table);

    let start_fn = entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    counter,
                    i32_expression(
                        &mut builder,
                        &mut const_values,
                        0,
                        test_source_location(1),
                        ValueMode::MutableOwned,
                    ),
                    &builder,
                )),
                test_source_location(1),
            ),
            node(
                NodeKind::Assignment {
                    target: assignment_target(
                        &mut builder,
                        counter,
                        builtin_type_ids::fixed_scalar(FixedScalar::I32),
                        test_source_location(2),
                    ),
                    value: i32_expression(
                        &mut builder,
                        &mut const_values,
                        1,
                        test_source_location(2),
                        ValueMode::ImmutableOwned,
                    ),
                },
                test_source_location(2),
            ),
        ],
    );

    let hir = lower_hir(
        build_ast_with_registered_types(vec![start_fn], builder, const_values, type_environment),
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let executable_type_environment = hir.type_environment.clone();
    let borrow_analysis =
        run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
            .expect("borrow checking should pass");
    let function_link_facts =
        crate::compiler_frontend::hir::reachability::collect_module_function_link_facts(&hir)
            .expect("validated test HIR should produce function link facts");

    let module = Module {
        executable: ModuleExecutable {
            hir: hir.hir_module,
            resource_table: ModuleResourceTable::new(),
            type_environment: executable_type_environment,
            borrow_analysis,
            numeric_proofs:
                crate::compiler_frontend::analysis::numeric_proofs::NumericProofs::default(),
            path_table: Arc::new(path_fork.snapshot_table()),
        },
        link_facts: ModuleLinkFacts {
            external_package_registry: Arc::clone(&external_package_registry),
            external_import_candidates: Vec::new(),
            functions: function_link_facts,
        },
        metadata: ModuleCompilerMetadata {
            entry: None,
            doc_fragments: Vec::new(),
            materialisation_context: None,
        },
    };

    // This module is authored above with exactly one function and two statements, so the
    // borrow facts have an exact expected shape. `>= 1` and `!is_empty()` would also pass for
    // a run that analyzed one statement and silently skipped the other.
    let hir = &module.executable.hir;
    let analysis = &module.executable.borrow_analysis.analysis;

    assert_eq!(
        module.executable.borrow_analysis.stats.functions_analyzed,
        hir.functions.len(),
        "every lowered function must be analyzed"
    );
    assert_eq!(hir.functions.len(), 1, "the fixture declares one function");

    let mut statement_ids = hir
        .blocks
        .iter()
        .flat_map(|block| block.statements.iter().map(|statement| statement.id))
        .collect::<Vec<_>>();
    statement_ids.sort_by_key(|id| format!("{id:?}"));
    let mut statement_fact_ids = analysis.statement_facts.keys().copied().collect::<Vec<_>>();
    statement_fact_ids.sort_by_key(|id| format!("{id:?}"));
    assert_eq!(
        statement_fact_ids, statement_ids,
        "statement facts must cover exactly the lowered statements"
    );

    let mut block_ids = hir.blocks.iter().map(|block| block.id).collect::<Vec<_>>();
    block_ids.sort_by_key(|id| format!("{id:?}"));
    let mut terminator_fact_ids = analysis
        .terminator_facts
        .keys()
        .copied()
        .collect::<Vec<_>>();
    terminator_fact_ids.sort_by_key(|id| format!("{id:?}"));
    assert_eq!(
        terminator_fact_ids, block_ids,
        "terminator facts must cover exactly the lowered blocks"
    );

    // Every block contributes an entry and an exit snapshot, plus one snapshot per statement.
    assert_eq!(
        analysis.total_state_snapshots(),
        block_ids.len() * 2 + statement_ids.len(),
        "state snapshots must cover every block boundary and statement"
    );

    // Value identities are assigned inside expressions and are not enumerable from the block
    // list, so this owner asserts only that the declaration and assignment produced facts.
    // Exact value-fact identity is owned by the borrow-checker unit tests that construct
    // values directly.
    assert!(
        analysis.value_facts().next().is_some(),
        "a declaration and an assignment should both produce value facts"
    );
}
