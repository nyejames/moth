//! HIR module-level lowering regression tests.
//!
//! WHAT: checks how top-level declarations, doc fragments, and templates lower into HIR module
//!       structure.
//! WHY: module lowering defines the global HIR shape that backends traverse; regressions here
//!      affect code generation and symbol emission.

use crate::compiler_frontend::ast::AstDocFragment;
use crate::compiler_frontend::ast::ast_nodes::{Declaration, DeclarationValue, NodeKind};
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstTemplateValue, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::{AstExpressionBuilder, ExprId};
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::ast::templates::{
    OwnedRuntimeTemplateBody, OwnedRuntimeTemplateHandoff,
};
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::datatypes::{CallableReturnShape, FunctionReturnContract};
use crate::compiler_frontend::external_packages::{
    CallTarget, ExternalFunctionId, ExternalPackageRegistry,
};
use crate::compiler_frontend::folded_template::{
    ConstTemplatePattern, TemplateOutput, TemplatePatternKind,
};
use crate::compiler_frontend::hir::expression_store::HirProjection;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::functions::{HirFunctionOrigin, HirFunctionOriginLookup};
use crate::compiler_frontend::hir::ids::HirValueId;
use crate::compiler_frontend::hir::operators::HirBinOp;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{
    HirLocalDestination, HirStatement, HirStatementKind, HirWriteTarget,
};
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::module_metadata::DocumentationTarget;
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::semantic_identity::ModuleRootRole;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathIdRemap};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::ast_fixture_support::{
    function_node, make_test_variable, node, runtime_template_handoff_expr,
};
use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;
use std::{cell::RefCell, rc::Rc};

use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

/// One exact `I32` literal expression.
///
/// WHY: these fixtures pin the exact `I32` width explicitly at the scalar carrier.
fn i32_literal(
    builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    value: i64,
    span: Option<crate::compiler_frontend::source::SourceSpan>,
    value_mode: ValueMode,
) -> ExprId {
    builder
        .fixed_scalar(
            const_values,
            FixedScalarValue::signed(FixedScalar::I32, value).expect("test literal fits I32"),
            span,
            value_mode,
        )
        .expect("fixture literal fits store")
        .id()
}

fn structural_string_expr(
    builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    pieces: Vec<ConstStringPiece>,
    span: Option<crate::compiler_frontend::source::SourceSpan>,
) -> ExprId {
    let value = const_values
        .insert_resolved(
            crate::compiler_frontend::datatypes::ids::builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Pieces(pieces)),
            None,
        )
        .expect("fixture structural string fits store");
    builder
        .constant(
            value,
            crate::compiler_frontend::datatypes::ids::builtin_type_ids::STRING,
            span,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture structural string fits store")
        .id()
}

fn fold_test_module_constant(
    const_values: &mut ConstValueStore,
    expressions: &AstExpressionBuilder,
    declaration: &Declaration,
    type_environment: &TypeEnvironment,
) {
    let initializer = declaration
        .value
        .initializer()
        .expect("fixture module constant has an initializer");
    let view = expressions
        .view(initializer)
        .expect("fixture constant belongs to builder");
    let mut template_builder =
        |_: &crate::compiler_frontend::ast::templates::template::Template| -> Result<
            ConstTemplateValue,
            crate::compiler_frontend::ast::const_values::store::ConstValueStoreError,
        > {
            Ok(ConstTemplateValue::Portable {
                template: Box::new(ConstTemplatePattern {
                    kind: TemplatePatternKind::Wrapper,
                    output: TemplateOutput::Text,
                    receivers: Vec::new(),
                    declarations: Vec::new(),
                    checks: Default::default(),
                    pieces: Vec::new(),
                    formatted_insert: false,
                    folded_provenance: Default::default(),
                }),
                sites: Box::new(crate::compiler_frontend::folded_template::TemplateSites {
                    declaration: None,
                    declarations: Box::new([]),
                    checks: Default::default(),
                    receivers: Box::new([]),
                    owner: None,
                }),
                check_charge: None,
                kind: ConstValueKind::TemplateWrapper,
                folded: None,
                provenance:
                    crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance::empty(),
            })
        };
    let value = const_values
        .ingest_view(
            view,
            type_environment,
            &mut StringTable::default(),
            &mut template_builder,
        )
        .expect("fixture constant folds into the const store");
    const_values
        .bind_module_constant(declaration.id, value)
        .expect("fixture constant binds once");
}

/// One struct field declaration without a default value.
///
/// WHY: `NodeKind::StructDefinition` carries declarations; these fixtures pin only the field type.
fn struct_field_declaration(
    name: crate::compiler_frontend::symbols::path_interner::PathId,
    type_id: crate::compiler_frontend::datatypes::TypeId,
    binding_span: Option<crate::compiler_frontend::source::SourceSpan>,
) -> Declaration {
    Declaration {
        id: name,
        type_id,
        type_syntax: None,
        value_mode: ValueMode::ImmutableOwned,
        value: DeclarationValue::Absent,
        binding_span,
        config_contract: None,
    }
}

use crate::compiler_frontend::hir::hir_builder::{
    expressions_to_owned_render_node, expressions_to_owned_render_node_with_resources,
    fixture_resource, lower_module,
};
use crate::compiler_frontend::tests::ast_fixture_support::reference_expr_with_type_id;
use crate::compiler_frontend::tests::type_id_fixture_support::{
    build_ast_with_registered_types, lower_ast, lower_ast_with_metadata,
};

#[test]
fn registers_declarations_and_allocates_the_entry_function() {
    let builder = AstExpressionBuilder::new().unwrap();
    let constants = ConstValueStore::default();
    let type_environment = TypeEnvironment::new();
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let entry_path = super::symbol("main.moth", &mut path_fork, &mut string_table);

    let struct_name = super::symbol("MyStruct", &mut path_fork, &mut string_table);
    let field_name = path_fork
        .try_intern_child(struct_name, string_table.intern("field"))
        .expect("test path fits");

    let struct_node = node(
        NodeKind::StructDefinition(
            struct_name,
            vec![struct_field_declaration(
                field_name,
                builtin_type_ids::fixed_scalar(FixedScalar::I32),
                None,
            )],
        ),
        None,
    );

    let mut start_function = super::entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![],
    );
    start_function.scope = entry_path;

    let ast = build_ast_with_registered_types(
        vec![struct_node, start_function],
        builder,
        constants,
        type_environment,
    );

    let (module, _type_environment) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &super::ExternalPackageRegistry::new(),
    )
    .expect("HIR lowering should succeed");

    assert_eq!(module.structs.len(), 1);
    assert_eq!(module.structs[0].fields.len(), 1);
    assert_eq!(
        module.structs[0].fields[0].ty,
        builtin_type_ids::fixed_scalar(FixedScalar::I32),
    );
    assert_eq!(module.functions.len(), 1);
    let entry = module
        .start_function
        .expect("normal test module should have start");
    assert_eq!(
        module.side_table.function_name_path(entry),
        None,
        "the compiler-owned entry must not gain a callable name path"
    );
}

#[test]
fn authored_start_function_stays_a_normal_function_beside_the_entry() {
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(
        "start {  -> I32:\n    return 41\n}\n\nvalue = start()\n$runtime\n[:Value: [value]]\n",
    );
    let (module, _) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &super::ExternalPackageRegistry::new(),
    )
    .expect("an authored start and the compiler-owned entry should both lower");

    let entry = module
        .start_function
        .expect("a normal root always has an entry");
    assert_eq!(
        module.function_origins.get(&entry),
        Some(&HirFunctionOrigin::EntryStart)
    );
    assert_eq!(module.side_table.function_name_path(entry), None);

    let authored = module
        .functions
        .iter()
        .find(|function| {
            module
                .side_table
                .function_name_path(function.id)
                .and_then(|path| path_fork.component(path))
                .is_some_and(|component| string_table.resolve(component) == "start")
        })
        .expect("the authored start must keep an ordinary name path");
    assert_ne!(authored.id, entry);
    assert_eq!(
        module.function_origins.get(&authored.id),
        Some(&HirFunctionOrigin::Normal)
    );
    assert_eq!(
        module.functions.len(),
        2,
        "the entry and the authored start are the only functions"
    );
    assert_eq!(
        module
            .function_origins
            .values()
            .filter(|origin| matches!(origin, HirFunctionOrigin::EntryStart))
            .count(),
        1,
        "exactly one function carries the entry origin"
    );
    assert_eq!(module.function_origins.len(), module.functions.len());

    let entry_body = module
        .blocks
        .iter()
        .flat_map(|block| block.statements.iter());
    let mut saw_authored_call = false;
    let mut saw_runtime_fragment = false;
    for statement in entry_body {
        match &statement.kind {
            HirStatementKind::Call {
                target: CallTarget::Local(function_id),
                ..
            } if *function_id == authored.id => saw_authored_call = true,
            HirStatementKind::PushRuntimeFragment { .. } => saw_runtime_fragment = true,
            _ => {}
        }
    }
    assert!(
        saw_authored_call,
        "the entry body must call the authored start by its FunctionId"
    );
    assert!(
        saw_runtime_fragment,
        "the entry body must keep its authored runtime template"
    );
}

#[test]
fn authored_fn_declaration_and_call_lower_normally() {
    let (ast, mut path_fork, mut string_table) =
        parse_single_file_ast("fn {  -> I32:\n    return 7\n}\n\nvalue = fn()\n");
    let (module, _) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &super::ExternalPackageRegistry::new(),
    )
    .expect("an authored fn declaration should lower");

    let authored = module
        .functions
        .iter()
        .find(|function| {
            module
                .side_table
                .function_name_path(function.id)
                .and_then(|path| path_fork.component(path))
                .is_some_and(|component| string_table.resolve(component) == "fn")
        })
        .expect("the authored fn must keep an ordinary name path");
    assert_eq!(
        module.function_origins.get(&authored.id),
        Some(&HirFunctionOrigin::Normal)
    );
    assert!(
        module
            .blocks
            .iter()
            .any(|block| block.statements.iter().any(|statement| {
                matches!(
                    &statement.kind,
                    HirStatementKind::Call {
                        target: CallTarget::Local(function_id),
                        ..
                    } if *function_id == authored.id
                )
            })),
        "the entry body must call the authored fn by its FunctionId"
    );
}

#[test]
fn linear_fixed_templates_lower_to_fixed_collections() {
    for (parameter, receiver, body, count) in [
        ("Char", "[2 Char]", "[:x[c]]", 2),
        ("Char", "[2 Char]", "[:[c][c]]", 2),
        ("I32", "[1 [I32]]", "[:[:[c]]]", 1),
    ] {
        let source = format!("build {{c {parameter} -> {receiver}:\n    return {body}\n}}\n");
        let (ast, mut paths, mut strings) = parse_single_file_ast(&source);
        let (module, types) = lower_ast(
            ast,
            &mut strings,
            &mut paths,
            &ExternalPackageRegistry::new(),
        )
        .unwrap();
        let build = module
            .functions
            .iter()
            .find(|function| function.params.len() == 1)
            .unwrap();
        let entry = module.block(build.entry).unwrap();
        let HirTerminator::Return(result) = entry.terminator else {
            panic!("linear construction must return from its entry block");
        };
        let &[value] = module.expressions.values(result) else {
            panic!("expected a single fixed collection result");
        };
        let value = module.expressions.expression(value);
        assert_eq!(types.collection_fixed_capacity(value.ty), Some(count));
        let HirExpressionKind::Collection(items) = value.kind else {
            panic!("linear fixed membership must be an ordinary collection");
        };
        assert_eq!(module.expressions.values(items).len(), count);
    }
}

#[test]
fn ordered_construction_uses_push_and_collection_loop_before_loading_result() {
    let (ast, mut paths, mut strings) = parse_single_file_ast(
        "build {first Bool, rest [Bool] -> [Bool]:\n    return [first:[rest]]\n}\n",
    );
    let (module, types) = lower_ast(
        ast,
        &mut strings,
        &mut paths,
        &ExternalPackageRegistry::new(),
    )
    .expect("ordered construction should lower");
    let build = module
        .functions
        .iter()
        .find(|function| function.params.len() == 2)
        .expect("the function accepting both contributions");
    let expressions = &module.expressions;
    let entry = module.block(build.entry).expect("function entry");
    let accumulator = entry
        .statements
        .iter()
        .find_map(|statement| match statement.kind {
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(local),
                value,
            } if matches!(
                expressions.expression(value).kind,
                HirExpressionKind::Collection(items)
                    if expressions.values(items).is_empty()
                        && types.collection_element_type(expressions.expression(value).ty)
                            == Some(builtin_type_ids::BOOL)
            ) =>
            {
                Some(local)
            }
            _ => None,
        })
        .expect("a fresh empty [Bool] accumulator");
    assert!(
        entry
            .locals
            .iter()
            .any(|local| local.id == accumulator && local.mutable)
    );

    let pushed_value = |statements: &[HirStatement]| {
        let mut pushes = statements
            .iter()
            .enumerate()
            .filter_map(|(index, statement)| {
                let HirStatementKind::Call {
                    target: CallTarget::External(ExternalFunctionId::CollectionPushGrowable),
                    args,
                    results,
                } = &statement.kind
                else {
                    return None;
                };
                let [receiver, member] = expressions.values(*args) else {
                    panic!("push must have two operands");
                };
                assert!(results.is_empty());
                let receiver = expressions.expression(*receiver);
                let HirExpressionKind::Load(place) = receiver.kind else {
                    panic!("push must load the mutable accumulator as its receiver");
                };
                assert_eq!(place, HirPlace::local(accumulator));
                assert_eq!(receiver.value_kind, ValueKind::Place);
                assert_eq!(expressions.expression(*member).ty, builtin_type_ids::BOOL);
                Some((index, *member))
            });
        let member = pushes.next().expect("one push in the block");
        assert!(pushes.next().is_none(), "the member must be pushed once");
        member
    };
    let (push_index, first_member) = pushed_value(&entry.statements);
    assert!(matches!(
        expressions.expression(first_member).kind,
        HirExpressionKind::Load(place) if place == HirPlace::local(build.params[0])
    ));
    let mut source_captures =
        entry
            .statements
            .iter()
            .enumerate()
            .filter_map(|(index, statement)| match statement.kind {
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(local),
                    value,
                } if matches!(expressions.expression(value).kind,
                HirExpressionKind::Load(place) if place == HirPlace::local(build.params[1])) =>
                {
                    Some((index, local))
                }
                _ => None,
            });
    let (capture_index, source) = source_captures.next().expect("capture the splice source");
    assert!(
        source_captures.next().is_none(),
        "capture the source only once"
    );
    assert!(
        push_index < capture_index,
        "push the head item before the splice"
    );

    let mut length_calls = entry
        .statements
        .iter()
        .filter_map(|statement| match &statement.kind {
            HirStatementKind::Call {
                target: CallTarget::External(ExternalFunctionId::CollectionLength),
                args,
                results,
            } => Some((expressions.values(*args), results.as_slice())),
            _ => None,
        });
    let (length_args, length_results) = length_calls.next().expect("read the splice length");
    assert!(
        length_calls.next().is_none(),
        "snapshot the length only once"
    );
    let ([length_source], [HirLocalDestination::Define(length)]) = (length_args, length_results)
    else {
        panic!("the length call must take one collection and define one result");
    };
    assert!(matches!(
        expressions.expression(*length_source).kind,
        HirExpressionKind::Load(place) if place == HirPlace::local(source)
    ));

    let HirTerminator::Jump { target: header, .. } = entry.terminator else {
        panic!("splice must enter the collection loop");
    };
    let HirTerminator::If {
        then_block,
        else_block,
        condition,
    } = module.block(header).expect("splice header").terminator
    else {
        panic!("splice iteration must be guarded by the loop bound");
    };
    assert!(matches!(
        expressions.expression(condition).kind,
        HirExpressionKind::BinOp { op: HirBinOp::Lt, right, .. }
            if matches!(expressions.expression(right).kind,
                HirExpressionKind::Load(place) if place == HirPlace::local(*length))
    ));
    let body = module.block(then_block).expect("splice body");
    let (_, spliced_member) = pushed_value(&body.statements);
    assert!(matches!(
        expressions.expression(spliced_member).kind,
        HirExpressionKind::Load(place) if place.root == source
            && matches!(expressions.projections(place.projections), [HirProjection::Index(_)])
    ));
    let HirTerminator::Return(values) = module.block(else_block).expect("splice exit").terminator
    else {
        panic!("result must be returned on the successful splice continuation");
    };
    let [result] = expressions.values(values) else {
        panic!("the collection is the only success value");
    };
    let result = expressions.expression(*result);
    assert!(matches!(
        result.kind,
        HirExpressionKind::Load(place) if place == HirPlace::local(accumulator)
    ));
    assert_eq!(result.value_kind, ValueKind::RValue);
}

#[test]
fn empty_entry_body_lowers_to_an_empty_compiler_owned_start() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let mut ast = build_ast_with_registered_types(
        vec![super::entry_start_node(
            FunctionSignature {
                parameters: vec![],
                return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                    [],
                    None,
                )),
            },
            vec![],
        )],
        AstExpressionBuilder::new().unwrap(),
        ConstValueStore::default(),
        TypeEnvironment::new(),
    );
    ast.synthesizes_entry_start = true;

    let (module, _type_environment) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &super::ExternalPackageRegistry::new(),
    )
    .expect("an empty entry body should lower");

    let start = module
        .start_function
        .expect("an entry root always owns a compiler-owned start");
    assert_eq!(
        module.function_origins.get(&start),
        Some(&HirFunctionOrigin::EntryStart),
        "the empty entry start keeps its dedicated origin"
    );
    assert_eq!(
        module.functions.len(),
        1,
        "an empty entry body adds only the compiler-owned start"
    );
    assert_eq!(
        module.functions[0].id, start,
        "the sole function is the compiler-owned start"
    );
    assert!(
        module
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .all(|statement| !matches!(
                statement.kind,
                HirStatementKind::PushRuntimeFragment { .. } | HirStatementKind::Call { .. }
            )),
        "an empty entry body emits no runtime work"
    );
}

#[test]
fn rejects_an_entry_in_an_api_only_root() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let mut ast = build_ast_with_registered_types(
        vec![super::entry_start_node(
            FunctionSignature {
                parameters: vec![],
                return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                    [],
                    None,
                )),
            },
            vec![],
        )],
        AstExpressionBuilder::new().unwrap(),
        ConstValueStore::default(),
        TypeEnvironment::new(),
    );
    ast.synthesizes_entry_start = false;

    let error = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &super::ExternalPackageRegistry::new(),
    )
    .expect_err("an API-only root cannot carry an entry body");
    let PreparedFailure::Infrastructure(errors) = error else {
        panic!("a misplaced entry must be an infrastructure failure")
    };
    assert!(
        errors
            .primary
            .message
            .contains("an API-only module reached HIR lowering with an entry body")
    );
}

#[test]
fn repeated_lowering_and_path_remap_keep_the_entry_identity() {
    let source = "start {  -> I32:\n    return 41\n}\n\nvalue = start()\n";

    let lower = || {
        let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
        let (module, _) = lower_ast(
            ast,
            &mut string_table,
            &mut path_fork,
            &super::ExternalPackageRegistry::new(),
        )
        .expect("lowering should succeed");
        (module, path_fork, string_table)
    };

    let (first, mut path_fork, mut string_table) = lower();
    let (second, _, _) = lower();
    assert_eq!(first.start_function, second.start_function);
    let entry = first.start_function.expect("the entry is present");
    assert_eq!(
        second.function_origins.get(&entry),
        first.function_origins.get(&entry)
    );

    // The entry deliberately has no callable path, so remap coverage uses the authored
    // function's side-table name.
    let authored_id = first
        .functions
        .iter()
        .find(|function| function.id != entry)
        .expect("the authored start function is present")
        .id;
    let old_name = first
        .side_table
        .function_name_path(authored_id)
        .expect("the authored function keeps its callable name path");
    let new_name = super::symbol("remapped_start", &mut path_fork, &mut string_table);
    let mut mapped = Vec::with_capacity(path_fork.len());
    for index in 0..path_fork.len() {
        mapped.push(
            PathId::try_from_index(index).expect("fixture path table addresses its own nodes"),
        );
    }
    mapped[old_name.index()] = new_name;
    let remap = PathIdRemap::from_full(mapped);
    let mut first = first;
    first.remap_path_ids(&remap);

    assert_eq!(
        first.side_table.function_name_path(authored_id),
        Some(new_name)
    );
    assert_eq!(
        first.function_origins.get(&entry),
        Some(&HirFunctionOrigin::EntryStart)
    );
}

#[test]
fn rejects_more_than_one_compiler_owned_entry() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let signature = || FunctionSignature {
        parameters: vec![],
        return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots([], None)),
    };

    let ast = build_ast_with_registered_types(
        vec![
            super::entry_start_node(signature(), vec![]),
            super::entry_start_node(signature(), vec![]),
        ],
        AstExpressionBuilder::new().unwrap(),
        ConstValueStore::default(),
        TypeEnvironment::new(),
    );

    let error = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &super::ExternalPackageRegistry::new(),
    )
    .expect_err("a module cannot carry two compiler-owned entries");
    let PreparedFailure::Infrastructure(errors) = error else {
        panic!("duplicate entries must be an infrastructure failure")
    };
    assert!(
        errors
            .primary
            .message
            .contains("more than one implicit entry body")
    );
}

#[test]
fn rejects_a_normal_root_without_its_compiler_owned_entry() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let function_path = super::symbol("helper", &mut path_fork, &mut string_table);

    let ast = build_ast_with_registered_types(
        vec![function_node(
            function_path,
            FunctionSignature {
                parameters: vec![],
                return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                    [],
                    None,
                )),
            },
            vec![],
            None,
        )],
        AstExpressionBuilder::new().unwrap(),
        ConstValueStore::default(),
        TypeEnvironment::new(),
    );

    let error = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &super::ExternalPackageRegistry::new(),
    )
    .expect_err("a normal root must carry its compiler-owned entry");
    let PreparedFailure::Infrastructure(errors) = error else {
        panic!("a missing entry must be an infrastructure failure")
    };
    assert!(
        errors
            .primary
            .message
            .contains("without its implicit entry body")
    );
}

#[test]
fn api_only_root_roles_lower_without_implicit_start() {
    let mut path_fork = super::PathInternerFork::empty();
    for _ in [
        ModuleRootRole::Support,
        ModuleRootRole::SyntheticProjectContext,
    ] {
        let mut string_table = StringTable::new();
        let declaration_path = super::symbol("exported_value", &mut path_fork, &mut string_table);
        let declaration = function_node(
            declaration_path,
            FunctionSignature {
                parameters: vec![],
                return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                    [],
                    None,
                )),
            },
            vec![],
            None,
        );
        let mut ast = build_ast_with_registered_types(
            vec![declaration],
            AstExpressionBuilder::new().unwrap(),
            ConstValueStore::default(),
            TypeEnvironment::new(),
        );
        ast.synthesizes_entry_start = false;

        let (module, _type_environment) = lower_ast(
            ast,
            &mut string_table,
            &mut path_fork,
            &super::ExternalPackageRegistry::new(),
        )
        .expect("API-only HIR lowering should succeed");

        assert_eq!(module.start_function, None);
        assert_eq!(module.functions.len(), 1);
        assert!(
            module
                .function_origins
                .values()
                .all(|origin| !matches!(origin, HirFunctionOrigin::EntryStart)),
            "API-only roots must not contain an EntryStart origin"
        );
    }
}

#[test]
fn start_function_can_reference_module_constant() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let third_const = super::symbol("third_const", &mut path_fork, &mut string_table);
    let mut builder = AstExpressionBuilder::new().unwrap();
    let mut constants = ConstValueStore::default();
    let type_environment = TypeEnvironment::new();

    let reference = reference_expr_with_type_id(
        &mut builder,
        third_const,
        builtin_type_ids::fixed_scalar(FixedScalar::I32),
        None,
        ValueMode::ImmutableReference,
    );
    let start_function = super::entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![node(NodeKind::ExpressionStatement(reference), None)],
    );

    let value = i32_literal(
        &mut builder,
        &mut constants,
        3,
        None,
        ValueMode::ImmutableOwned,
    );
    let declaration = make_test_variable(third_const, value, &builder);
    fold_test_module_constant(&mut constants, &builder, &declaration, &type_environment);

    let ast =
        build_ast_with_registered_types(vec![start_function], builder, constants, type_environment);

    let (module, _type_environment) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &super::ExternalPackageRegistry::new(),
    )
    .expect("start function should lower when referencing a module constant");

    let start_fn = &module.functions[module
        .start_function
        .expect("normal test module should have start")
        .0 as usize];
    let entry_block = &module.blocks[start_fn.entry.0 as usize];

    assert!(
        entry_block.statements.iter().any(|statement| {
            matches!(
                &statement.kind,
                HirStatementKind::Expr(value)
                    if matches!(
                        &module.expressions.expression(*value).kind,
                        HirExpressionKind::FixedScalar(literal)
                            if literal.as_i64() == Some(3)
                    )
            )
        }),
        "expected constant reference to lower into a usable expression in entry body"
    );
}

#[test]
fn extracts_ast_doc_fragments_into_module_metadata() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let first_doc = string_table.intern("First doc");
    let second_doc = string_table.intern("Second doc");
    let first_target = DocumentationTarget::File(
        path_fork
            .try_intern_child(PathId::ROOT, string_table.intern("first"))
            .expect("test path fits"),
    );
    let second_target = DocumentationTarget::Declaration(
        path_fork
            .try_intern_child(PathId::ROOT, string_table.intern("second"))
            .expect("test path fits"),
    );

    let start_function = super::entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![],
    );

    let mut ast = build_ast_with_registered_types(
        vec![start_function],
        AstExpressionBuilder::new().unwrap(),
        ConstValueStore::default(),
        TypeEnvironment::new(),
    );
    ast.doc_fragments = vec![
        AstDocFragment {
            target: first_target,
            value: first_doc,
            span: None,
        },
        AstDocFragment {
            target: second_target,
            value: second_doc,
            span: None,
        },
    ];

    let lowering = lower_ast_with_metadata(
        ast,
        &mut string_table,
        &mut path_fork,
        &super::ExternalPackageRegistry::new(),
    )
    .expect("HIR lowering should succeed");
    let doc_fragments = &lowering.metadata.doc_fragments;
    assert_eq!(doc_fragments.len(), 2);
    assert_eq!(doc_fragments[0].rendered_text, "First doc");
    assert_eq!(doc_fragments[1].rendered_text, "Second doc");
    assert_eq!(doc_fragments[0].target, first_target);
    assert_eq!(doc_fragments[1].target, second_target);
    assert_eq!(doc_fragments[0].span, None);
    assert_eq!(doc_fragments[1].span, None);
}

#[test]
fn structural_module_constant_reference_lowers_into_structural_expression() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let logo_const = super::symbol("LOGO", &mut path_fork, &mut string_table);
    let mut builder = AstExpressionBuilder::new().unwrap();
    let mut constants = ConstValueStore::default();
    let type_environment = TypeEnvironment::new();
    let reference = reference_expr_with_type_id(
        &mut builder,
        logo_const,
        builtin_type_ids::STRING,
        None,
        ValueMode::ImmutableReference,
    );
    let start_function = super::entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![node(NodeKind::ExpressionStatement(reference), None)],
    );
    let mut resources = ModuleResourceTable::new();
    let (logo, _) = fixture_resource(&mut resources, "assets/logo.svg");
    let suffix = string_table.intern("docs/");
    let value = structural_string_expr(
        &mut builder,
        &mut constants,
        vec![
            ConstStringPiece::Resource(logo, 0),
            ConstStringPiece::Text(suffix),
        ],
        None,
    );
    let declaration = make_test_variable(logo_const, value, &builder);
    fold_test_module_constant(&mut constants, &builder, &declaration, &type_environment);
    let ast =
        build_ast_with_registered_types(vec![start_function], builder, constants, type_environment);
    let (module, _) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &super::ExternalPackageRegistry::new(),
    )
    .expect("a structural constant reference should lower");
    let start = module.start_function.expect("entry should exist");
    let entry = &module.blocks[module.functions[start.0 as usize].entry.0 as usize];
    assert!(entry.statements.iter().any(|statement| matches!(
        &statement.kind,
        HirStatementKind::Expr(value)
            if matches!(
                &module.expressions.expression(*value).kind,
                HirExpressionKind::StructuralString { pieces }
                    if module.expressions.string_pieces(*pieces)
                        == [ConstStringPiece::Resource(logo, 0), ConstStringPiece::Text(suffix)]
            )
    )));
}

/// Finds the first structural-string piece list inside one lowered statement.
///
/// WHAT: walks the only value shapes the runtime-template accumulator append emits, so the
///       handoff lane can assert on the structural chunk without pinning the accumulator
///       plumbing around it.
/// WHY: the linear template path appends the owned piece payload as the chunk operand of the
///       accumulator update, and handoff regressions (fusing, wrong table) must be reported
///       against that piece list, not against the surrounding `StringAppend` shape.
fn structural_pieces_in_statement<'a>(
    module: &'a crate::compiler_frontend::hir::module::HirModule,
    statement: &HirStatement,
) -> Option<&'a [ConstStringPiece]> {
    let value = match &statement.kind {
        HirStatementKind::Write { value, .. } | HirStatementKind::Expr(value) => *value,
        _ => return None,
    };

    fn pieces_in(
        module: &crate::compiler_frontend::hir::module::HirModule,
        value: HirValueId,
    ) -> Option<&[ConstStringPiece]> {
        match &module.expressions.expression(value).kind {
            HirExpressionKind::StructuralString { pieces } => {
                Some(module.expressions.string_pieces(*pieces))
            }
            HirExpressionKind::BinOp { left, right, .. } => {
                pieces_in(module, *left).or_else(|| pieces_in(module, *right))
            }
            _ => None,
        }
    }

    pieces_in(module, value)
}

#[test]
fn runtime_template_handoff_resource_piece_lowers_through_the_module_resource_table() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();

    // The decoy occupies row 0 of the table, so a handoff origin minted against the wrong table
    // returns an index that resolves to the decoy instead of silently aliasing the real origin.
    let mut resources = ModuleResourceTable::new();
    let _decoy = fixture_resource(&mut resources, "assets/decoy.png");
    let (logo, logo_origin) = fixture_resource(&mut resources, "assets/logo.svg");

    let mut builder = AstExpressionBuilder::new().unwrap();
    let mut constants = ConstValueStore::default();
    let prefix = string_table.intern("docs/");
    let suffix = string_table.intern(".svg");
    let structural = structural_string_expr(
        &mut builder,
        &mut constants,
        vec![
            ConstStringPiece::Text(prefix),
            ConstStringPiece::Resource(logo, 0),
            ConstStringPiece::Text(suffix),
        ],
        None,
    );
    // WHAT: the fixture mapper is the production handoff materialization mirrored, so the node
    //       crossing into HIR is the exact piece-bearing `Text` payload the handoff carries.
    let text_node = expressions_to_owned_render_node_with_resources(
        &builder,
        &constants,
        &[structural],
        &string_table,
        &resources,
    );

    let handoff = OwnedRuntimeTemplateHandoff {
        body: OwnedRuntimeTemplateBody::Render(text_node),
    };
    let handoff_expr =
        runtime_template_handoff_expr(&mut builder, handoff, None, ValueMode::ImmutableOwned);

    let start_function = super::entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![node(NodeKind::ExpressionStatement(handoff_expr), None)],
    );

    let ast = build_ast_with_registered_types(
        vec![start_function],
        builder,
        constants,
        TypeEnvironment::new(),
    );
    let table = Rc::new(RefCell::new(resources));

    // Lower through the real module entry point with the issuing table installed, exactly as
    // module compilation does, so `intern_handoff_resource_origin` runs against this table.
    let module = lower_module(
        ast,
        &mut string_table,
        &mut path_fork,
        HirFunctionOriginLookup::default(),
        Some(Rc::clone(&table)),
        Default::default(),
        &ExternalPackageRegistry::new(),
    )
    .expect("piece-bearing template handoff should lower through the module resource table")
    .hir_module;

    let start_function_id = module
        .start_function
        .expect("normal test module should have start");
    let entry_block =
        &module.blocks[module.functions[start_function_id.0 as usize].entry.0 as usize];

    let pieces = entry_block
        .statements
        .iter()
        .find_map(|statement| structural_pieces_in_statement(&module, statement))
        .expect("template handoff should append one structural string chunk");

    match pieces {
        [
            ConstStringPiece::Text(before),
            ConstStringPiece::Resource(resource_piece, 0),
            ConstStringPiece::Text(after),
        ] => {
            // Authored order survived: three pieces, with the runs beside the anchor separate
            // and the text re-bound through the module's own string table.
            assert_eq!(string_table.resolve(*before), "docs/");
            assert_eq!(string_table.resolve(*after), ".svg");

            // The piece handle must resolve through the installed table back to the very origin
            // the fixture minted: a wrong-table or wrong-asset regression fails exactly here.
            let stored_origin = table
                .borrow()
                .try_origin(*resource_piece)
                .expect("handoff resource piece must resolve through the module resource table")
                .origin
                .clone();
            assert_eq!(stored_origin, logo_origin);
        }
        other => panic!("expected [Text, Resource, Text] pieces in authored order, got {other:?}"),
    }
}

#[test]
fn runtime_template_handoff_site_root_piece_lowers_through_the_module_resource_table() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();

    let mut builder = AstExpressionBuilder::new().unwrap();
    let mut constants = ConstValueStore::default();
    let prefix = string_table.intern("docs_url = ");
    let suffix = string_table.intern("docs/");
    let structural = structural_string_expr(
        &mut builder,
        &mut constants,
        vec![
            ConstStringPiece::Text(prefix),
            ConstStringPiece::SiteRoot(0),
            ConstStringPiece::Text(suffix),
        ],
        None,
    );
    let text_node =
        expressions_to_owned_render_node(&builder, &constants, &[structural], &string_table);

    let handoff = OwnedRuntimeTemplateHandoff {
        body: OwnedRuntimeTemplateBody::Render(text_node),
    };
    let handoff_expr =
        runtime_template_handoff_expr(&mut builder, handoff, None, ValueMode::ImmutableOwned);

    let start_function = super::entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![node(NodeKind::ExpressionStatement(handoff_expr), None)],
    );
    let ast = build_ast_with_registered_types(
        vec![start_function],
        builder,
        constants,
        TypeEnvironment::new(),
    );
    let table = Rc::new(RefCell::new(ModuleResourceTable::new()));
    let module = lower_module(
        ast,
        &mut string_table,
        &mut path_fork,
        HirFunctionOriginLookup::default(),
        Some(Rc::clone(&table)),
        Default::default(),
        &ExternalPackageRegistry::new(),
    )
    .expect("site-root template handoff should lower through the module resource table")
    .hir_module;

    let start_function_id = module
        .start_function
        .expect("normal test module should have start");
    let entry_block =
        &module.blocks[module.functions[start_function_id.0 as usize].entry.0 as usize];

    let pieces = entry_block
        .statements
        .iter()
        .find_map(|statement| structural_pieces_in_statement(&module, statement))
        .expect("template handoff should append one structural string chunk");

    match pieces {
        [
            ConstStringPiece::Text(before),
            ConstStringPiece::SiteRoot(0),
            ConstStringPiece::Text(after),
        ] => {
            assert_eq!(string_table.resolve(*before), "docs_url = ");
            assert_eq!(string_table.resolve(*after), "docs/");
        }
        other => panic!("expected [Text, SiteRoot, Text] pieces in authored order, got {other:?}"),
    }
}
