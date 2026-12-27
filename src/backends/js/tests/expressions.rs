//! Expression lowering tests for JavaScript output.

use super::support::*;
use crate::backends::js::JsEmitter;
use crate::backends::structural_string::StructuralStringUrlMap;
use crate::compiler_frontend::ast::const_values::store::ConstStringPiece;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expressions::{
    HirExpressionKind, HirMapEntry, HirVariantCarrier, HirVariantField, ValueKind,
};
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, LocalId, RegionId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::hir::terminators::HirTerminator;
use std::sync::Arc;

#[test]
fn string_escape_keeps_nul_separate_from_following_digits() {
    for digit in '0'..='9' {
        let input = format!("a\0{digit}");
        let escaped = crate::backends::js::escape_js_string(&input);
        assert_eq!(escaped, format!("\"a\\u0000{digit}\""));
    }
}

#[test]
fn char_nul_lowers_to_standalone_nul_escape() {
    let (type_environment, _) = build_type_environment();
    let mut hir = HirModule::new();
    let value = expression(
        HirExpressionKind::Char('\0'),
        type_environment.builtins().char,
        RegionId(0),
        ValueKind::RValue,
        &mut hir.expressions,
    );
    let numeric_proofs = NumericProofs::default();
    let string_table = StringTable::new();
    let path_table = PathInternerFork::empty().snapshot_table();
    let mut emitter = JsEmitter::new(
        &hir,
        &numeric_proofs,
        &string_table,
        &path_table,
        default_config(),
        &type_environment,
    );

    assert_eq!(
        emitter.lower_expr(value).expect("Char should lower"),
        "\"\\0\""
    );
}

// Clone / explicit copy tests [clone]
// ---------------------------------------------------------------------------

/// Verifies that a HIR Copy expression emits __moth_clone_value(__moth_read(...)). [clone]
#[test]
fn explicit_copy_emits_clone_value_wrapped_read() {
    let mut expressions = HirExpressionStore::default();
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let (type_environment, types) = build_type_environment();

    // Assign a source local, then assign a copy of it to a target local.
    let assign_source = statement(
        1,
        HirStatementKind::Write {
            target: HirWriteTarget::DefineLocal(LocalId(0)),
            value: string_expression("hello", types.string, RegionId(0), &mut expressions),
        },
    );

    let copy_expr = expression(
        HirExpressionKind::Copy(HirPlace::local(LocalId(0))),
        types.string,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );

    let assign_copy = statement(
        2,
        HirStatementKind::Write {
            target: HirWriteTarget::DefineLocal(LocalId(1)),
            value: copy_expr,
        },
    );

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![
            local(0, types.string, RegionId(0)),
            local(1, types.string, RegionId(0)),
        ],
        statements: vec![assign_source, assign_copy],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };

    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };

    let module = build_module(
        expressions,
        &mut path_fork,
        &mut string_table,
        "main",
        vec![block],
        function,
        &[(LocalId(0), "src"), (LocalId(1), "dst")],
    );

    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed");
    let src_name = expected_dev_local_name("src", 0);

    assert!(
        output
            .source
            .contains(&format!("__moth_clone_value(__moth_read({src_name}))")),
        "Copy expression must emit __moth_clone_value(__moth_read(src))"
    );
}

// ---------------------------------------------------------------------------
// Option carrier construct tests [option]
// ---------------------------------------------------------------------------

/// Verifies that VariantConstruct with Option carrier lowers to tagged JS objects. [option]
#[test]
fn lowers_option_construct_expression() {
    let mut expressions = HirExpressionStore::default();
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let (type_environment, types) = build_type_environment();

    let value_name = string_table.intern("value");
    let option_value = expression(
        HirExpressionKind::VariantConstruct {
            carrier: HirVariantCarrier::Option,
            variant_index: 1,
            fields: append_variant_fields(
                &[HirVariantField {
                    name: Some(value_name),
                    value: i32_expression(10, types.i32, RegionId(0), &mut expressions),
                }],
                &mut expressions,
            ),
        },
        types.option_i32,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );

    let option_statement = statement(1, HirStatementKind::Expr(option_value));

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![option_statement],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };

    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };

    let module = build_module(
        expressions,
        &mut path_fork,
        &mut string_table,
        "main",
        vec![block],
        function,
        &[],
    );

    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("VariantConstruct(Option) lowering should succeed");

    assert!(
        output.source.contains("{ tag: \"some\", \"value\": 10 }"),
        "expected VariantConstruct(Option) to lower into a tagged JS object"
    );
}

// ---------------------------------------------------------------------------
// Fixed collection expression lowering tests [fixed-collection]
// ---------------------------------------------------------------------------

/// Verifies that a growable collection expression lowers to a plain JS array. [fixed-collection]
#[test]
fn growable_collection_expression_lowers_to_array() {
    let mut expressions = HirExpressionStore::default();
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let (mut type_environment, types) = build_type_environment();

    let growable_type = type_environment.intern_collection(types.i32, None);

    let collection_expr = expression(
        HirExpressionKind::Collection(append_values(
            &[
                i32_expression(1, types.i32, RegionId(0), &mut expressions),
                i32_expression(2, types.i32, RegionId(0), &mut expressions),
            ],
            &mut expressions,
        )),
        growable_type,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );

    let collection_statement = statement(1, HirStatementKind::Expr(collection_expr));

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![collection_statement],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };

    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };

    let module = build_module(
        expressions,
        &mut path_fork,
        &mut string_table,
        "main",
        vec![block],
        function,
        &[],
    );

    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed");

    assert!(
        output.source.contains("[1, 2]"),
        "growable collection must lower to a plain JS array literal"
    );
    // The runtime prelude includes the helper definition, so this checks only
    // for the expression-level wrapper call shape.
    assert!(
        !output.source.contains("__moth_fixed_collection([1, 2]"),
        "growable collection expression must not be wrapped in __moth_fixed_collection"
    );
}

#[test]
fn folded_collection_views_share_growable_backing_within_one_materialisation() {
    use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;

    let mut expressions = HirExpressionStore::default();
    let (mut type_environment, types) = build_type_environment();
    let fixed = type_environment.intern_collection(types.i32, Some(4));
    let region = RegionId(0);
    let items = [10, 20].map(|n| i32_expression(n, types.i32, region, &mut expressions));
    let backing = expression(
        HirExpressionKind::Collection(append_values(&items, &mut expressions)),
        fixed,
        region,
        ValueKind::RValue,
        &mut expressions,
    );
    // Folded publication gives both occurrences the same backing local.
    let source = expression(
        HirExpressionKind::Load(HirPlace::local(LocalId(0))),
        fixed,
        region,
        ValueKind::RValue,
        &mut expressions,
    );
    let views = [(); 2].map(|()| {
        expression(
            HirExpressionKind::Cast {
                source,
                policy: BuiltinCastPolicyId::FoldedCollectionCapacityErasure,
            },
            types.collection_i32,
            region,
            ValueKind::RValue,
            &mut expressions,
        )
    });
    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![local(0, fixed, region)],
        statements: vec![statement(
            1,
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(LocalId(0)),
                value: backing,
            },
        )],
        terminator: HirTerminator::Return(append_values(&views, &mut expressions)),
    };
    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![types.collection_i32; 2],
            None,
        )),
    };
    let output = lower_single_entry_module(type_environment, expressions, block, function);
    assert!(
        output
            .source
            .contains("__moth_fixed_collection([10, 20], 4)")
    );
    let make_views = &output.function_name_by_id[&FunctionId(0)];
    let script = format!(
        "{source}\nconst [writer, observer] = {make_views}();
        const [independent] = {make_views}();
        for (const item of [30, 40, 50]) __moth_collection_push_growable(writer, item);
        console.log(JSON.stringify([observer, independent]));",
        source = output.source
    );
    assert_eq!(run_javascript(&script).trim(), "[[10,20,30,40,50],[10,20]]");
}

/// Verifies that a fixed collection expression with zero elements emits the wrapper. [fixed-collection]
#[test]
fn fixed_collection_empty_expression_lowers_to_wrapper() {
    let mut expressions = HirExpressionStore::default();
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let (mut type_environment, types) = build_type_environment();

    let fixed_type = type_environment.intern_collection(types.i32, Some(2));

    let collection_expr = expression(
        HirExpressionKind::Collection(append_values(&[], &mut expressions)),
        fixed_type,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );

    let collection_statement = statement(1, HirStatementKind::Expr(collection_expr));

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![collection_statement],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };

    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };

    let module = build_module(
        expressions,
        &mut path_fork,
        &mut string_table,
        "main",
        vec![block],
        function,
        &[],
    );

    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed");

    assert!(
        output.source.contains("__moth_fixed_collection([], 2)"),
        "empty fixed collection must lower to __moth_fixed_collection([], capacity)"
    );
}

// Map literal expression lowering tests [map]
// ---------------------------------------------------------------------------

/// Verifies that a map literal with entries lowers to `__moth_map_new([[key, value], ...])`. [map]
#[test]
fn map_literal_with_entries_lowers_to_map_new() {
    let mut expressions = HirExpressionStore::default();
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let (type_environment, types) = build_type_environment();

    let entry1 = HirMapEntry {
        key: string_expression("Priya", types.string, RegionId(0), &mut expressions),
        value: i32_expression(10, types.i32, RegionId(0), &mut expressions),
    };
    let entry2 = HirMapEntry {
        key: string_expression("Grace", types.string, RegionId(0), &mut expressions),
        value: i32_expression(12, types.i32, RegionId(0), &mut expressions),
    };

    let map_expr = expression(
        HirExpressionKind::MapLiteral(append_map_entries(&[entry1, entry2], &mut expressions)),
        types.map_string_i32,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );

    let map_statement = statement(1, HirStatementKind::Expr(map_expr));

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![map_statement],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };

    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };

    let module = build_module(
        expressions,
        &mut path_fork,
        &mut string_table,
        "main",
        vec![block],
        function,
        &[],
    );

    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed");

    assert!(
        output
            .source
            .contains("__moth_map_new([[\"Priya\", 10], [\"Grace\", 12]])"),
        "map literal must lower to __moth_map_new with ordered key-value pairs"
    );
}

/// Verifies that an empty map literal lowers to `__moth_map_new([])`. [map]
#[test]
fn empty_map_literal_lowers_to_map_new_with_empty_array() {
    let mut expressions = HirExpressionStore::default();
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let (type_environment, types) = build_type_environment();

    let map_expr = expression(
        HirExpressionKind::MapLiteral(append_map_entries(&[], &mut expressions)),
        types.map_string_i32,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );

    let map_statement = statement(1, HirStatementKind::Expr(map_expr));

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![map_statement],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };

    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };

    let module = build_module(
        expressions,
        &mut path_fork,
        &mut string_table,
        "main",
        vec![block],
        function,
        &[],
    );

    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed");

    assert!(
        output.source.contains("__moth_map_new([])"),
        "empty map literal must lower to __moth_map_new([])"
    );
}

/// JS literal quoting must preserve raw URLs and never replace authored HTML escape depth.
#[test]
fn lowers_structural_string_with_url_map_as_escaped_literal() {
    let mut expressions = HirExpressionStore::default();
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);
    let separator = string_table.intern("|");
    let target = string_table.intern("/posts::guide");
    let structural_expression = expression(
        HirExpressionKind::StructuralString {
            pieces: append_string_pieces(
                &[
                    ConstStringPiece::SiteRoot(0),
                    ConstStringPiece::Text(separator),
                    ConstStringPiece::SiteRoot(1),
                    ConstStringPiece::Text(separator),
                    ConstStringPiece::GeneratedLink(target, 2),
                ],
                &mut expressions,
            ),
        },
        types.string,
        region,
        ValueKind::RValue,
        &mut expressions,
    );

    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return(append_values(
            &[structural_expression],
            &mut expressions,
        )),
    };
    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![types.string],
            None,
        )),
    };
    let module = build_module(
        expressions,
        &mut path_fork,
        &mut string_table,
        "main",
        vec![block],
        function,
        &[],
    );

    let url_map = StructuralStringUrlMap {
        site_root_url: Some("/web&docs/\"line\n".to_owned()),
        generated_urls: [(target, "/posts/guide?q=1&v=2".to_owned())].into(),
        ..Default::default()
    };
    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config().with_structural_string_urls(Arc::new(url_map)),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should render structural strings");

    assert!(
        output.source.contains(concat!(
            "return \"/web&docs/\\\"line\\n|",
            "/web&amp;docs/&quot;line\\n|",
            "/posts/guide?q=1&amp;amp;v=2\";"
        )),
        "structural string should be rendered and escaped as one JS literal:\n{}",
        output.source
    );
}
