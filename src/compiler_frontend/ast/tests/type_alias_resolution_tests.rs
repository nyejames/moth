//! Local type-alias identity invariants after the identity/member split.
//!
//! WHAT: asserts that aliases targeting local nominals, options and collections type-check,
//! and that a nominal field using an earlier alias keeps the target's canonical `TypeId`.
//! WHY: integration output cannot inspect the alias table; these cases own the hidden
//! producer contract that generic materialisation later freezes.

use crate::compiler_frontend::ast::Ast;
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::ids::{BuiltinTypeConstructor, TypeConstructor, TypeId};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::parse_support::{
    assert_ast_diagnostic, parse_single_file_ast, parse_single_file_ast_diagnostic,
};
use moth_lexical::numeric::fixed_scalar::FixedScalar;

fn page_path(
    name: &str,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PathId {
    let scope = path_fork
        .try_intern_portable_path("@entry.moth", string_table)
        .expect("test path fits");
    path_fork
        .try_intern_child(scope, string_table.intern(name))
        .expect("test path fits")
}

fn nominal_type_id(
    ast: &Ast,
    string_table: &mut StringTable,
    name: &str,
    path_fork: &mut PathInternerFork,
) -> TypeId {
    let path = page_path(name, string_table, path_fork);
    ast.type_environment
        .nominal_id_for_path(&path)
        .and_then(|nominal_id| ast.type_environment.type_id_for_nominal_id(nominal_id))
        .unwrap_or_else(|| panic!("{name} should have a nominal TypeId"))
}

fn field_type_id(
    ast: &Ast,
    owner: TypeId,
    field_name: &str,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> TypeId {
    let name = string_table.intern(field_name);
    ast.type_environment
        .field_for(owner, name, path_fork)
        .map(|field| field.type_id)
        .unwrap_or_else(|| panic!("{field_name} should be a registered field"))
}

#[test]
fn builtin_alias_field_uses_i32_identity() {
    let source = r#"
TaskId as I32

Task = (
    id TaskId,
)
"#;
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let task_type_id = nominal_type_id(&ast, &mut string_table, "Task", &mut path_fork);
    assert_eq!(
        field_type_id(&ast, task_type_id, "id", &mut string_table, &path_fork),
        builtin_type_ids::fixed_scalar(FixedScalar::I32)
    );
}

#[test]
fn local_nominal_option_and_collection_aliases_keep_nominal_identity() {
    let source = r#"
TaskId as I32

Task = (
    id TaskId,
)

TaskList as [Task]
MaybeTask as Task?

Holder = (
    items TaskList,
    maybe MaybeTask,
)
"#;
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let task_type_id = nominal_type_id(&ast, &mut string_table, "Task", &mut path_fork);
    let holder_type_id = nominal_type_id(&ast, &mut string_table, "Holder", &mut path_fork);

    assert_eq!(
        field_type_id(&ast, task_type_id, "id", &mut string_table, &path_fork),
        builtin_type_ids::fixed_scalar(FixedScalar::I32)
    );

    let items_type_id = field_type_id(&ast, holder_type_id, "items", &mut string_table, &path_fork);
    assert_eq!(
        ast.type_environment
            .collection_shape(items_type_id)
            .expect("collection alias should resolve to a collection")
            .element_type,
        task_type_id,
        "collection alias element must keep the local nominal identity of Task"
    );

    let maybe_type_id = field_type_id(&ast, holder_type_id, "maybe", &mut string_table, &path_fork);
    assert_eq!(
        ast.type_environment.option_inner_type(maybe_type_id),
        Some(task_type_id),
        "option alias inner type must keep the local nominal identity of Task"
    );
}

#[test]
fn local_choice_alias_keeps_choice_identity() {
    let source = r#"
Priority = (:
    Low,
    High,
)

P as Priority

Holder = (
    level P,
)
"#;
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let priority_type_id = nominal_type_id(&ast, &mut string_table, "Priority", &mut path_fork);
    let holder_type_id = nominal_type_id(&ast, &mut string_table, "Holder", &mut path_fork);

    assert!(
        ast.type_environment
            .custom_type_for(priority_type_id)
            .is_some(),
        "Priority should be registered as a choice"
    );
    assert_eq!(
        field_type_id(&ast, holder_type_id, "level", &mut string_table, &path_fork,),
        priority_type_id,
        "choice alias must keep the local nominal identity of Priority"
    );
}

#[test]
fn alias_chain_resolves_to_the_final_local_nominal() {
    let source = r#"
Item = (
    n I32,
)

Alias as Item
Chain as Alias

Holder = (
    item Chain,
)
"#;
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let item_type_id = nominal_type_id(&ast, &mut string_table, "Item", &mut path_fork);
    let holder_type_id = nominal_type_id(&ast, &mut string_table, "Holder", &mut path_fork);

    assert_eq!(
        field_type_id(&ast, holder_type_id, "item", &mut string_table, &path_fork,),
        item_type_id,
        "alias chain must resolve to the final local nominal identity"
    );
}

#[test]
fn alias_chain_through_a_capacity_constant_resolves_to_the_folded_capacity() {
    let source = r#"
capacity #I32 = 2

Names as [capacity String]
MoreNames as Names

Holder = (
    names MoreNames,
)
"#;
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let holder_type_id = nominal_type_id(&ast, &mut string_table, "Holder", &mut path_fork);
    let names_type_id = field_type_id(&ast, holder_type_id, "names", &mut string_table, &path_fork);

    // The member uses an alias that names a constant-dependent alias, so both aliases must be
    // published from the constant walk before this shell is built. A provisional target would
    // leave an unbounded collection here.
    let Some(TypeDefinition::Constructed(collection)) = ast.type_environment.get(names_type_id)
    else {
        panic!("the aliased member should be a constructed collection type");
    };
    assert_eq!(
        collection.constructor,
        TypeConstructor::Builtin(BuiltinTypeConstructor::Collection {
            fixed_capacity: Some(2)
        })
    );
    assert_eq!(
        collection.arguments.as_ref(),
        [ast.type_environment.builtins().string]
    );
}

#[test]
fn capacity_alias_does_not_publish_a_receiver_before_nominal_limits_resolve() {
    let source = r#"capacity #I32 = 2
Names as [capacity String]
Held = INTEGER
Fresh = INTEGER
Box of Held = (value Held)
get {this Box of Fresh -> Fresh: return this.value}
"#;
    let (ast, mut paths, mut strings) = parse_single_file_ast(source);
    let id = nominal_type_id(&ast, &mut strings, "Box", &mut paths);
    assert!(ast.type_environment.get(id).is_some());
    let failure =
        parse_single_file_ast_diagnostic(&source.replace("Fresh = INTEGER", "Fresh = {}"));
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0041",
        Some("invalid_receiver_declaration.generic_parameter_alignment"),
    );
}

#[test]
fn capacity_const_body_recognises_a_pending_runtime_generic_receiver() {
    let failure = parse_single_file_ast_diagnostic(
        r#"Held = INTEGER
Box of Held = (value Held)
get {this Box of Held -> Held: return this.value}
size #{box Box of I32 -> I32: return box.get()}
sample #Box of I32 = Box(2)
capacity #I32 = size(sample)
Names as [capacity String]
"#,
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.const_function_runtime_operation"),
    );
}

#[test]
fn direct_capacity_initializer_cannot_schedule_a_provisional_generic_contract() {
    for (result, body, initializer) in [
        ("I32", "2", "sample.get()"),
        ("Bool", "true", "if sample.get() then 2 else 1"),
    ] {
        let failure = parse_single_file_ast_diagnostic(&format!(
            r#"Held = INTEGER
Box of Held = (value Held)
get {{this Box of Held -> {result}: return {body}}}
sample #Box of I32 = Box(2)
capacity #I32 = {initializer}
Names as [capacity String]
"#
        ));
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.constant_initializer_not_foldable"),
        );
    }
}

#[test]
fn unknown_alias_target_is_a_user_diagnostic() {
    let failure = parse_single_file_ast_diagnostic("Missing as Unknown\n");
    assert_ast_diagnostic(&failure, "MOTH-RULE-0035", None);
}

#[test]
fn alias_cycle_remains_circular_dependency() {
    let failure = parse_single_file_ast_diagnostic(
        r#"
A as B
B as A
"#,
    );
    assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
}
