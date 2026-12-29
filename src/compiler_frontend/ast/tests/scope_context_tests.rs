//! Unit tests for `ScopeContext` construction invariants.
//!
//! WHAT: validates builder-pattern behaviour, context-kind transitions, and
//! visibility-gate isolation for the most commonly misused paths.
//! WHY: dropping an inherited callable contract silently changes nested exit semantics.

use super::environment::TopLevelDeclarationTable;
use super::scope_context::{
    ContextKind, EarlyConstFunctionSignatures, EnclosingCallableContract, EnclosingCallableOwner,
    PendingReceiverMethod, ScopeContext, ScopeDeclarationRef,
};
use crate::compiler_frontend::ast::ast_nodes::DeclarationValue;
use crate::compiler_frontend::ast::statements::value_production::{
    ActiveValueProductionTarget, ValueReceiverKind,
};
use std::sync::Arc;

use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

use moth_lexical::numeric::fixed_scalar::FixedScalar;
use rustc_hash::FxHashSet;
use std::rc::Rc;

fn empty_scope(path_fork: &mut PathInternerFork, string_table: &mut StringTable) -> PathId {
    path_fork
        .try_intern_portable_path("test_scope", string_table)
        .expect("test scope path should intern")
}

// ---------------------------------------------------------------------------
// new() invariants
// ---------------------------------------------------------------------------

#[test]
fn scope_context_new_leaves_no_visibility_gate() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );
    assert!(
        context.visible_declaration_ids.is_none(),
        "ScopeContext::new must not install a visibility gate by default"
    );
}

// ---------------------------------------------------------------------------
// add_var — local frame isolation from the gate
// ---------------------------------------------------------------------------

#[test]
fn add_var_keeps_the_installed_visibility_gate_unchanged() {
    use crate::compiler_frontend::ast::ast_nodes::Declaration;

    use crate::compiler_frontend::value_mode::ValueMode;

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let mut context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    // Install an empty file-level visibility gate.
    let visibility_gate = Arc::new(FxHashSet::default());
    context = context.with_visible_declarations(Arc::clone(&visibility_gate));

    let variable_name = string_table.intern("my_var");
    let variable_path = path_fork
        .try_intern_components(&[variable_name])
        .expect("test path fits");
    let declaration = Declaration {
        id: variable_path.to_owned(),
        type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
        type_syntax: None,
        value_mode: ValueMode::ImmutableOwned,
        value: DeclarationValue::Absent,
        binding_span: None,
        config_contract: None,
    };
    context.add_var(declaration, None, &path_fork);

    assert!(
        !visibility_gate.contains(&variable_path),
        "add_var must not write a body-local declaration into the shared file visibility gate"
    );
    assert!(
        !context
            .visible_declaration_ids
            .as_ref()
            .unwrap()
            .contains(&variable_path),
        "the context gate must remain the file-level set"
    );
    let reference = context
        .get_reference(&variable_name)
        .expect("a body-local declaration must resolve through its frame");
    assert_eq!(
        reference
            .ready_declaration()
            .expect("a plain local reference must be ready")
            .id,
        variable_path,
        "local lookup must not depend on the visibility gate"
    );
    assert_eq!(
        context.local_declarations().len(),
        1,
        "add_var must append the declaration to the local declaration layer"
    );
}

#[test]
fn add_compile_time_var_keeps_the_installed_visibility_gate_unchanged() {
    use crate::compiler_frontend::ast::ast_nodes::Declaration;

    use crate::compiler_frontend::value_mode::ValueMode;

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let mut context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    )
    .with_visible_declarations(Arc::new(FxHashSet::default()));

    let constant_name = string_table.intern("local_const");
    let constant_path = path_fork
        .try_intern_components(&[constant_name])
        .expect("test path fits");
    let declaration = Declaration {
        id: constant_path.to_owned(),
        type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
        type_syntax: None,
        value_mode: ValueMode::ImmutableOwned,
        value: DeclarationValue::Absent,
        binding_span: None,
        config_contract: None,
    };
    context.add_compile_time_var(declaration, None, &path_fork);

    assert!(
        !context
            .visible_declaration_ids
            .as_ref()
            .unwrap()
            .contains(&constant_path),
        "add_compile_time_var must not write a body-local declaration into the visibility gate"
    );
    let reference = context
        .get_reference(&constant_name)
        .expect("compile-time local must resolve after insertion");
    assert!(
        context.is_explicit_compile_time_constant(
            reference
                .ready_declaration()
                .expect("compile-time local reference must be a ready declaration")
        ),
        "compile-time local must retain its explicit # declaration fact"
    );
}

// ---------------------------------------------------------------------------
// new_template_parsing_context
// ---------------------------------------------------------------------------

#[test]
fn new_template_parsing_context_preserves_constant_semantics() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let context = ScopeContext::new_for_tests(
        ContextKind::Constant,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );
    let template_context = context.new_template_parsing_context();
    assert_eq!(
        template_context.kind,
        ContextKind::ConstTemplate,
        "a constant template child has its own template parsing policy"
    );
    assert!(template_context.kind.is_constant_context());
}

#[test]
fn new_template_parsing_context_converts_function_kind_to_template() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );
    let template_context = context.new_template_parsing_context();
    assert_eq!(
        template_context.kind,
        ContextKind::Template,
        "non-constant contexts must become Template kind in a template child"
    );
}

#[test]
fn child_contexts_preserve_callable_identity_independently_of_scope_kind() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let string_type_id = TypeEnvironment::new().builtins().string;
    for owner in [
        EnclosingCallableOwner::Function,
        EnclosingCallableOwner::EntryStart,
    ] {
        let mut context = ScopeContext::new_for_tests(
            ContextKind::Module,
            scope,
            Rc::new(TopLevelDeclarationTable::new(vec![], &path_fork)),
            Arc::new(ExternalPackageRegistry::new()),
            0,
        );
        let contract = Rc::new(EnclosingCallableContract {
            owner,
            success_types: vec![string_type_id],
            authored_success_slot_count: 1,
            error_type: Some(string_type_id),
        });
        context.enclosing_callable = Some(Rc::clone(&contract));
        context.expected_result_type_ids = vec![builtin_type_ids::BOOL];
        let branch = context
            .new_child_control_flow(ContextKind::Branch, &mut string_table, &mut path_fork)
            .expect("test path table should intern a child scope");
        let loop_context = branch
            .new_child_control_flow(ContextKind::Loop, &mut string_table, &mut path_fork)
            .expect("test path table should intern a child scope");
        let catch = loop_context
            .new_child_control_flow(ContextKind::CatchHandler, &mut string_table, &mut path_fork)
            .expect("test path table should intern a child scope");
        let expression = catch.new_child_expression(vec![builtin_type_ids::BOOL]);
        let mut value_block = expression
            .new_child_control_flow(ContextKind::Branch, &mut string_table, &mut path_fork)
            .expect("test path table should intern a child scope");
        value_block.active_value_target = Some(ActiveValueProductionTarget::known(
            vec![builtin_type_ids::BOOL],
            ValueReceiverKind::Declaration,
        ));
        let template = value_block.new_template_parsing_context();
        for child in [
            context.clone(),
            branch,
            loop_context,
            catch,
            expression,
            value_block,
            template,
        ] {
            let inherited = child
                .enclosing_callable
                .as_ref()
                .expect("installed body contract");
            assert!(Rc::ptr_eq(inherited, &contract));
            assert_eq!(inherited.owner, owner);
            assert_eq!(inherited.success_types, vec![string_type_id]);
            assert_eq!(inherited.authored_success_slot_count, 1);
            assert_eq!(inherited.error_type, Some(string_type_id));
        }
    }
}

#[test]
fn context_kind_does_not_install_a_callable_contract() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    for kind in [
        ContextKind::Function,
        ContextKind::Module,
        ContextKind::CatchHandler,
    ] {
        let context = ScopeContext::new_for_tests(
            kind,
            scope,
            Rc::new(TopLevelDeclarationTable::new(vec![], &path_fork)),
            Arc::new(ExternalPackageRegistry::new()),
            0,
        );
        assert!(context.enclosing_callable.is_none());
        assert!(context.clone().enclosing_callable.is_none());
        assert!(
            context
                .new_child_expression(vec![])
                .enclosing_callable
                .is_none()
        );
        assert!(
            context
                .new_template_parsing_context()
                .enclosing_callable
                .is_none()
        );
    }
}

// ---------------------------------------------------------------------------
// new_child_control_flow — loop depth
// ---------------------------------------------------------------------------

#[test]
fn new_child_control_flow_increments_loop_depth_for_loop_kind() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );
    assert_eq!(context.loop_depth, 0);

    let loop_context = context
        .new_child_control_flow(ContextKind::Loop, &mut string_table, &mut path_fork)
        .expect("test path table should intern a child scope");
    assert_eq!(
        loop_context.loop_depth, 1,
        "entering a Loop scope must increment loop_depth"
    );

    let branch_context = loop_context
        .new_child_control_flow(ContextKind::Branch, &mut string_table, &mut path_fork)
        .expect("test path table should intern a child scope");
    assert_eq!(
        branch_context.loop_depth, 1,
        "entering a Branch scope must not change loop_depth"
    );
}

// ---------------------------------------------------------------------------
// Scope-frame parent-chain lookup
// ---------------------------------------------------------------------------

#[test]
fn parent_frame_lookup_finds_ancestor_declaration() {
    use crate::compiler_frontend::ast::ast_nodes::Declaration;

    use crate::compiler_frontend::value_mode::ValueMode;

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let mut context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    let name = string_table.intern("ancestor_var");
    let variable_path = path_fork
        .try_intern_components(&[name])
        .expect("test path fits");
    context.add_var(
        Declaration {
            id: variable_path.to_owned(),
            type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        },
        None,
        &path_fork,
    );

    let child = context
        .new_child_control_flow(ContextKind::Branch, &mut string_table, &mut path_fork)
        .expect("test path table should intern a child scope");
    assert!(
        child.get_reference(&name).is_some(),
        "child frame must resolve names declared in the parent frame"
    );
    assert_eq!(
        child.total_declaration_count(),
        1,
        "child should see one visible declaration across the frame chain"
    );
}

#[test]
fn child_frame_declaration_is_not_visible_to_parent() {
    use crate::compiler_frontend::ast::ast_nodes::Declaration;

    use crate::compiler_frontend::value_mode::ValueMode;

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    let mut child = context
        .new_child_control_flow(ContextKind::Branch, &mut string_table, &mut path_fork)
        .expect("test path table should intern a child scope");
    let name = string_table.intern("child_var");
    let variable_path = path_fork
        .try_intern_components(&[name])
        .expect("test path fits");
    child.add_var(
        Declaration {
            id: variable_path.to_owned(),
            type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        },
        None,
        &path_fork,
    );

    assert!(
        context.get_reference(&name).is_none(),
        "parent frame must not see declarations added to a child frame"
    );
    assert_eq!(
        context.total_declaration_count(),
        0,
        "parent should report zero visible declarations"
    );
    assert_eq!(
        child.local_declarations().len(),
        1,
        "child's own frame should contain exactly its declaration"
    );
}

#[test]
fn same_frame_duplicate_lookup_returns_latest_declaration() {
    use crate::compiler_frontend::ast::ast_nodes::Declaration;

    use crate::compiler_frontend::value_mode::ValueMode;

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let mut context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    let name = string_table.intern("duplicated");
    let first_path = path_fork
        .try_intern_components(&[string_table.intern("first"), name])
        .expect("test path fits");
    let second_path = path_fork
        .try_intern_components(&[string_table.intern("second"), name])
        .expect("test path fits");

    context.add_var(
        Declaration {
            id: first_path.to_owned(),
            type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        },
        None,
        &path_fork,
    );
    context.add_var(
        Declaration {
            id: second_path.to_owned(),
            type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        },
        None,
        &path_fork,
    );

    let resolved = context
        .get_reference(&name)
        .expect("same-frame name must resolve");
    assert_eq!(
        resolved
            .ready_declaration()
            .expect("same-frame name must resolve to a ready declaration")
            .id,
        second_path,
        "lookup must return the latest declaration in the same frame"
    );
}

#[test]
fn no_shadowing_across_ancestor_frames() {
    use crate::compiler_frontend::ast::ast_nodes::Declaration;

    use crate::compiler_frontend::value_mode::ValueMode;

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let mut context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    let name = string_table.intern("shadowed");
    let parent_path = path_fork
        .try_intern_components(&[string_table.intern("shadowed")])
        .expect("test path fits");
    context.add_var(
        Declaration {
            id: parent_path.to_owned(),
            type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        },
        None,
        &path_fork,
    );

    let child = context
        .new_child_control_flow(ContextKind::Branch, &mut string_table, &mut path_fork)
        .expect("test path table should intern a child scope");
    assert!(
        child.get_reference(&name).is_some(),
        "ancestor declaration must be visible to child so redeclaration can be rejected"
    );
    assert!(
        context.get_reference(&name).is_some(),
        "declaration must be visible in the frame that owns it"
    );
}

#[test]
fn new_child_control_flow_inherits_visibility_gate() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let mut context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    let mut gate = FxHashSet::default();
    let gated_path = path_fork
        .try_intern_components(&[string_table.intern("gated")])
        .expect("test path fits");
    gate.insert(gated_path.to_owned());
    context = context.with_visible_declarations(Arc::new(gate));

    let child = context
        .new_child_control_flow(ContextKind::Branch, &mut string_table, &mut path_fork)
        .expect("test path table should intern a child scope");
    assert!(
        child
            .visible_declaration_ids
            .as_ref()
            .unwrap()
            .contains(&gated_path),
        "child control-flow frame must inherit the parent's visibility gate"
    );
}

#[test]
fn child_scope_local_stays_out_of_the_shared_visibility_gate() {
    use crate::compiler_frontend::ast::ast_nodes::Declaration;

    use crate::compiler_frontend::value_mode::ValueMode;

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let mut context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    // The gate every scope starts from is the header-built set, shared by handle. Body locals
    // resolve through the scope arena, so the gate must stay untouched by local declarations.
    let shared_gate = Arc::new(FxHashSet::default());
    context = context.with_visible_declarations(Arc::clone(&shared_gate));

    let local_name = string_table.intern("branch_local");
    let local_path = path_fork
        .try_intern_components(&[local_name])
        .expect("test path fits");
    let declaration = Declaration {
        id: local_path.to_owned(),
        type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
        type_syntax: None,
        value_mode: ValueMode::ImmutableOwned,
        value: DeclarationValue::Absent,
        binding_span: None,
        config_contract: None,
    };

    let mut child = context
        .new_child_control_flow(ContextKind::Branch, &mut string_table, &mut path_fork)
        .expect("test path table should intern a child scope");
    child.add_var(declaration, None, &path_fork);

    assert!(
        child.get_reference(&local_name).is_some(),
        "the declaring child must resolve its own local through the frame"
    );
    assert!(
        !shared_gate.contains(&local_path),
        "a child local must not be written into the shared header-built gate"
    );
    assert!(
        !child
            .visible_declaration_ids
            .as_ref()
            .unwrap()
            .contains(&local_path),
        "the child gate must remain the file-level set"
    );
    assert!(
        !context
            .visible_declaration_ids
            .as_ref()
            .unwrap()
            .contains(&local_path),
        "a child local must not become visible to its parent scope"
    );
}

#[test]
fn new_child_expression_propagates_expected_result_type_ids() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let mut context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    let string_type_id = TypeEnvironment::new().builtins().string;
    context.expected_result_type_ids = vec![string_type_id];

    let child = context.new_child_expression(vec![string_type_id]);
    assert_eq!(
        child.expected_result_type_ids,
        vec![string_type_id],
        "new_child_expression must propagate expected result types"
    );
    assert_eq!(
        child.loop_depth, context.loop_depth,
        "new_child_expression must preserve loop depth"
    );
}

// ---------------------------------------------------------------------------
// typed Vec arena frame isolation
// ---------------------------------------------------------------------------

#[test]
fn cloned_context_does_not_share_current_frame() {
    use crate::compiler_frontend::ast::ast_nodes::Declaration;

    use crate::compiler_frontend::value_mode::ValueMode;

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    let name = string_table.intern("capture");
    let path = path_fork
        .try_intern_components(&[name])
        .expect("test path fits");

    let mut clone = context.clone();
    clone.add_var(
        Declaration {
            id: path.to_owned(),
            type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        },
        None,
        &path_fork,
    );

    assert!(
        context.get_reference(&name).is_none(),
        "original context must not see declarations added to a clone"
    );
    assert!(
        clone.get_reference(&name).is_some(),
        "clone must see its own frame-local declaration"
    );
}

#[test]
fn child_frame_shares_ancestors_but_not_current_frame() {
    use crate::compiler_frontend::ast::ast_nodes::Declaration;

    use crate::compiler_frontend::value_mode::ValueMode;

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let mut context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    let parent_name = string_table.intern("parent_var");
    let parent_path = path_fork
        .try_intern_components(&[parent_name])
        .expect("test path fits");
    context.add_var(
        Declaration {
            id: parent_path,
            type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        },
        None,
        &path_fork,
    );

    let mut child = context
        .new_child_control_flow(ContextKind::Branch, &mut string_table, &mut path_fork)
        .expect("test path table should intern a child scope");
    let child_name = string_table.intern("child_var");
    let child_path = path_fork
        .try_intern_components(&[child_name])
        .expect("test path fits");
    child.add_var(
        Declaration {
            id: child_path,
            type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        },
        None,
        &path_fork,
    );

    assert!(
        context.get_reference(&parent_name).is_some(),
        "parent must still see its own declaration"
    );
    assert!(
        context.get_reference(&child_name).is_none(),
        "parent must not see child frame declarations"
    );
    assert!(
        child.get_reference(&parent_name).is_some(),
        "child must inherit ancestor declarations"
    );
    assert!(
        child.get_reference(&child_name).is_some(),
        "child must see its own frame declarations"
    );
}

// ---------------------------------------------------------------------------
// pending numeric bindings
// ---------------------------------------------------------------------------

/// Insert one pending numeric binding into the context's current frame.
///
/// WHAT: declares a real binding through the context's body-owned construction domain and
///       installs the pending slot in the frame name index, exactly as body parsing does before
///       the binding's type is selected.
/// WHY: `ScopeDeclarationRef::PendingNumeric` must be reachable from lookup without a fabricated
///      `Declaration`, and the slot's domain must be the live context domain so the dense row the
///      ID indexes actually exists.
fn insert_pending_binding(
    context: &ScopeContext,
    name: StringId,
    path_fork: &mut PathInternerFork,
) -> crate::compiler_frontend::ast::numeric_construction::NumericBindingId {
    use crate::compiler_frontend::ast::module_ast::scope_context::AuthoredBindingFacts;
    use crate::compiler_frontend::ast::numeric_construction::{NumericFamily, NumericRecipe};
    use crate::compiler_frontend::value_mode::ValueMode;

    let binding_path = path_fork
        .try_intern_components(&[name])
        .expect("test path fits")
        .to_owned();
    context
        .declare_pending_numeric_binding(
            AuthoredBindingFacts {
                name,
                path: binding_path,
                span: None,
                binding_span: None,
                value_mode: ValueMode::ImmutableOwned,
                mutable: false,
            },
            NumericRecipe::Raw {
                items: Vec::new(),
                family: NumericFamily::Whole,
            },
        )
        .expect("test pending binding allocation fits")
}

#[test]
fn numeric_expression_policy_scopes_do_not_copy_body_declarations() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );
    let names: Vec<_> = (0..128)
        .map(|index| {
            let name = string_table.intern(&format!("pending_{index}"));
            insert_pending_binding(&context, name, &mut path_fork);
            name
        })
        .collect();

    let deferred = context.new_pending_typed_error_expression_context();
    let mutation = context.with_pending_catch_assignment_targets(&names[..1]);
    let handler = mutation.activate_pending_catch_assignment_targets();
    for policy in [&deferred, &mutation, &handler] {
        assert!(policy.local_declarations().is_empty());
        assert_eq!(policy.kind, context.kind);
        assert!(!policy.numeric_body_root);
        for name in &names {
            assert!(policy.get_reference(name).is_some());
        }
    }
    assert!(deferred.defer_typed_error_validation);
    assert!(!context.defer_typed_error_validation);
    assert!(handler.is_assignment_target_unavailable(names[0]));
    assert!(!context.is_assignment_target_unavailable(names[0]));
    assert!(!mutation.is_assignment_target_unavailable(names[0]));
}

#[test]
fn pending_numeric_binding_is_visible_without_a_ready_declaration() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    let name = string_table.intern("pending_value");
    let binding = insert_pending_binding(&context, name, &mut path_fork);

    let reference = context
        .get_reference(&name)
        .expect("a pending numeric binding must stay visible to lookup, never read as unknown");
    assert!(
        matches!(
            &reference,
            ScopeDeclarationRef::PendingNumeric {
                binding: found,
                ..
            } if *found == binding
        ),
        "lookup must expose the pending binding arm, not a placeholder declaration"
    );
    assert!(
        reference.ready_declaration().is_none(),
        "a pending numeric binding has no ready declaration and must not fake one"
    );
    assert_eq!(reference.pending_binding(), Some(binding));
    assert!(reference.binding_span().is_none());
}

#[test]
fn pending_numeric_binding_upgrades_in_place_and_keeps_its_name() {
    use crate::compiler_frontend::ast::ast_nodes::Declaration;
    use crate::compiler_frontend::value_mode::ValueMode;

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    let name = string_table.intern("pending_value");
    let binding = insert_pending_binding(&context, name, &mut path_fork);
    let binding_path = path_fork
        .try_intern_components(&[name])
        .expect("test path fits")
        .to_owned();
    let declaration = Declaration {
        id: binding_path.to_owned(),
        type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
        type_syntax: None,
        value_mode: ValueMode::ImmutableOwned,
        value: DeclarationValue::Absent,
        binding_span: None,
        config_contract: None,
    };

    let upgraded = context
        .arena
        .borrow_mut()
        .frame_mut(context.current_frame_id)
        .upgrade_pending_numeric_var(
            name,
            context.numeric_domain_id(),
            binding,
            std::rc::Rc::new(declaration),
        );
    assert!(upgraded, "the pending slot must upgrade in place");

    let reference = context
        .get_reference(&name)
        .expect("the upgraded name must keep resolving");
    assert_eq!(
        reference
            .ready_declaration()
            .expect("upgraded slot must be ready")
            .id,
        binding_path,
        "in-place upgrade must preserve the authored binding identity"
    );
    assert_eq!(reference.pending_binding(), None);
    assert_eq!(
        context.local_declarations().len(),
        1,
        "upgrade must replace the slot without adding a second name entry"
    );
}

#[test]
fn explicit_constant_lookup_uses_content_owner_and_authored_binding_role() {
    use crate::compiler_frontend::ast::ast_nodes::Declaration;
    use crate::compiler_frontend::ast::const_values::store::{ConstValuePayload, ConstValueStore};
    use crate::compiler_frontend::value_mode::ValueMode;

    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let scope = empty_scope(&mut paths, &mut strings);
    let mut context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(vec![], &paths)),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );
    let mut constants = ConstValueStore::default();
    let content = constants
        .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
        .expect("fixture constant belongs to this content owner");
    let constant_path = paths
        .try_intern_child(scope, strings.intern("constant"))
        .expect("fixture path fits");
    let runtime_path = paths
        .try_intern_child(scope, strings.intern("runtime"))
        .expect("fixture path fits");

    for (path, is_constant) in [(constant_path, true), (runtime_path, false)] {
        constants
            .bind_body_local(path, content, content.index())
            .expect("fixture binding fits");
        let declaration = Declaration {
            id: path,
            type_id: builtin_type_ids::BOOL,
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        };
        if is_constant {
            context.add_compile_time_var(declaration, None, &paths);
        } else {
            context.add_var(declaration, None, &paths);
        }
    }

    assert_eq!(
        context.explicit_constant_value(&constant_path, &paths, &constants),
        Some(content)
    );
    assert_eq!(
        context.explicit_constant_value(&runtime_path, &paths, &constants),
        None
    );
}

#[test]
fn pending_receiver_reports_exact_contract_fact() {
    use crate::compiler_frontend::datatypes::ReceiverKey;

    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let scope = empty_scope(&mut paths, &mut strings);
    let method = paths
        .try_intern_portable_path("method", &mut strings)
        .expect("method path fits");
    let method_name = strings.intern("method");
    let receiver = ReceiverKey::Custom(scope);
    let signatures = EarlyConstFunctionSignatures::default();
    let pending = PendingReceiverMethod {
        generic: false,
        evaluation: crate::compiler_frontend::datatypes::CallableEvaluation::Const,
        path: method,
        source_file: scope,
        declaration_span: None,
    };
    signatures
        .borrow_mut()
        .pending_receivers
        .insert((receiver.clone(), method_name), pending.into());
    let context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(vec![], &paths)),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    )
    .with_source_file_scope(scope)
    .with_early_const_function_signatures(signatures);

    assert_eq!(
        context
            .pending_receiver_methods(&receiver, method_name)
            .and_then(|methods| methods.iter().next().copied()),
        Some(pending)
    );

    use crate::compiler_frontend::tests::parse_support::{
        assert_ast_diagnostic, ast_error_count, ast_error_label_spans, ast_error_primary_span,
        parse_single_file_ast_diagnostic,
    };
    let mut source = String::from("make_default #{-> I32: return helper_0()}\n");
    for index in 0..15 {
        source.push_str(&format!(
            "helper_{index} #{{-> I32: return helper_{}()}}\n",
            index + 1
        ));
    }
    source.push_str(
        "helper_15 #{-> I32: return select_value()}\n\
         select_value #{value I32 = make_default() -> I32: return value}\n\
         observed #I32 = select_value()\n",
    );
    let failure = parse_single_file_ast_diagnostic(&source);
    let cycle = assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
    assert_eq!(ast_error_count(&failure), 1);
    let labels = ast_error_label_spans(cycle);
    assert_eq!(
        labels.len(),
        crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::MAX_CYCLE_PARTICIPANTS
    );
    let label_start = |index: usize| {
        labels[index]
            .expect("authored cycle site")
            .local()
            .inline_range()
            .expect("short cycle site")
            .start() as usize
    };
    assert_eq!(label_start(0), source.find("value I32").unwrap());
    assert_eq!(label_start(1), source.find("select_value()").unwrap());
    assert_eq!(label_start(2), source.find("helper_0()").unwrap());
    assert_eq!(label_start(15), source.find("helper_13()").unwrap());

    let fields = "Box = (left I32 = make_left(), right I32 = make_right())\n\
        make_left #{-> I32: return Box(left = 1).right}\n\
        make_right #{-> I32: return Box(right = 2).left}\n";
    let mut deep_fields = String::from(
        "Box = (left I32 = make_left(), right I32 = make_right())\n\
         make_left #{-> I32: return field_helper_0()}\n",
    );
    for index in 0..15 {
        deep_fields.push_str(&format!(
            "field_helper_{index} #{{-> I32: return field_helper_{}()}}\n",
            index + 1
        ));
    }
    deep_fields.push_str(
        "field_helper_15 #{-> I32: return Box(left = 1).right}\n\
         make_right #{-> I32: return Box(right = 2).left}\n",
    );
    let receiver = "Point = (value I32)\n\
        Box = (score I32 = make_default())\n\
        extract #{box Box -> I32: return box.score}\n\
        capacity #I32 = extract(Box())\n\
        make_default #{-> I32: return Point(1).size([1])}\n\
        size #{this Point, items [capacity I32] -> I32: return items.length()}\n";
    let mut deep_receiver = String::from(
        "Point = (value I32)\n\
         Box = (score I32 = make_default())\n\
         extract #{box Box -> I32: return box.score}\n\
         capacity #I32 = extract(Box())\n\
         make_default #{-> I32: return receiver_helper_0()}\n",
    );
    for index in 0..15 {
        deep_receiver.push_str(&format!(
            "receiver_helper_{index} #{{-> I32: return receiver_helper_{}()}}\n",
            index + 1
        ));
    }
    deep_receiver.push_str(
        "receiver_helper_15 #{-> I32: return Point(1).size([1])}\n\
         size #{this Point, items [capacity I32] -> I32: return items.length()}\n",
    );
    // Eight omitted parameter defaults alone would fill the participant budget.
    let mut omitting_receiver = String::from(
        "Point = (value I32)\n\
         Box = (score I32 = make_default())\n\
         extract #{box Box -> I32: return box.score}\n\
         capacity #I32 = extract(Box())\n\
         make_default #{-> I32: return omit_0()}\n",
    );
    for index in 0..7 {
        omitting_receiver.push_str(&format!(
            "omit_{index} #{{x I32 = omit_{}() -> I32: return x}}\n",
            index + 1
        ));
    }
    omitting_receiver.push_str(
        "omit_7 #{x I32 = Point(1).size([1]) -> I32: return x}\n\
         size #{this Point, items [capacity I32] -> I32: return items.length()}\n",
    );
    for (source, expected) in [
        (fields, &["left I32", "right I32", "Box(left = 1)"][..]),
        (
            deep_fields.as_str(),
            &["left I32", "right I32", "Box(left = 1)"][..],
        ),
        (receiver, &["score I32", "Box()", "size #{"][..]),
        (
            deep_receiver.as_str(),
            &["score I32", "Box()", "size #{"][..],
        ),
        (
            omitting_receiver.as_str(),
            &["score I32", "Box()", "size #{"][..],
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let cycle = assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
        assert_eq!(ast_error_count(&failure), 1);
        let labels = ast_error_label_spans(cycle);
        // The budget bounds cycle participants. A signature member being typed may add one
        // unmessaged location anchor of its own.
        let participants = cycle
            .durable_labels()
            .filter(|label| {
                matches!(
                    label.message,
                    crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage::DependencyCycleParticipant
                )
            })
            .count();
        assert!(
            participants
                <= crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::MAX_CYCLE_PARTICIPANTS
        );
        assert!(labels.len() <= participants + 1);
        let unique: FxHashSet<_> = labels.iter().copied().collect();
        assert_eq!(unique.len(), labels.len(), "cycle labels must not repeat");
        assert!(!labels.contains(&ast_error_primary_span(cycle)));
        let starts: FxHashSet<_> = labels
            .iter()
            .flatten()
            .map(|span| span.local().inline_range().unwrap().start() as usize)
            .collect();
        for marker in expected {
            assert!(
                starts.contains(&source.find(marker).unwrap()),
                "missing {marker} in cycle evidence"
            );
        }
    }
}

#[test]
fn cycle_budget_reserves_closing_selected_receiver_call() {
    use crate::compiler_frontend::tests::parse_support::{
        assert_ast_diagnostic, ast_error_count, ast_error_label_spans,
        parse_single_file_ast_diagnostic,
    };
    let source = "Point = (value I32)\n\
        start #I32 = Point(1).method_0([])\n\
        cap_0 #I32 = Point(1).method_1([])\n\
        cap_1 #I32 = Point(1).method_2([])\n\
        cap_2 #I32 = Point(1).method_3([])\n\
        cap_3 #I32 = Point(1).method_4([])\n\
        cap_4 #I32 = Point(1).method_5([])\n\
        cap_5 #I32 = Point(1).method_6([])\n\
        cap_6 #I32 = Point(1).method_7([])\n\
        cap_7 #I32 = Point(1).method_8([])\n\
        cap_8 #I32 = Point(1).method_0([])\n\
        method_0 #{this Point, items [cap_0 I32] -> I32: return items.length()}\n\
        method_1 #{this Point, items [cap_1 I32] -> I32: return items.length()}\n\
        method_2 #{this Point, items [cap_2 I32] -> I32: return items.length()}\n\
        method_3 #{this Point, items [cap_3 I32] -> I32: return items.length()}\n\
        method_4 #{this Point, items [cap_4 I32] -> I32: return items.length()}\n\
        method_5 #{this Point, items [cap_5 I32] -> I32: return items.length()}\n\
        method_6 #{this Point, items [cap_6 I32] -> I32: return items.length()}\n\
        method_7 #{this Point, items [cap_7 I32] -> I32: return items.length()}\n\
        method_8 #{this Point, items [cap_8 I32] -> I32: return items.length()}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let cycle = assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
    assert_eq!(ast_error_count(&failure), 1);
    let labels = ast_error_label_spans(cycle);
    let participants = cycle
        .durable_labels()
        .filter(|label| {
            matches!(
                label.message,
                crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage::DependencyCycleParticipant
            )
        })
        .count();
    assert!(
        participants
            <= crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::MAX_CYCLE_PARTICIPANTS
    );
    assert!(labels.len() <= participants + 1);
    let unique: FxHashSet<_> = labels.iter().copied().collect();
    assert_eq!(unique.len(), labels.len(), "cycle labels must not repeat");
    let starts: FxHashSet<_> = labels
        .iter()
        .flatten()
        .map(|span| span.local().inline_range().unwrap().start() as usize)
        .collect();
    let closing = source.find("cap_8 #I32").unwrap();
    let closing_call = closing + source[closing..].find("method_0([])").unwrap();
    assert!(
        starts.contains(&closing_call),
        "closure through cap_8 must stay in cycle evidence"
    );
}

/// A scope's early const signature table is one live shared map, not a per-scope snapshot.
///
/// WHAT: builds many child scopes from one context before inserting a callable row, then reads
///       that late row through every child.
/// WHY:  Stage 3 publishes each const signature while earlier scopes already exist. A snapshot
///       would miss the row and copy the whole growing table per declaration; sharing the live
///       `Rc<RefCell<...>>` keeps lookup current and scope construction O(1).
#[test]
fn early_const_signature_lookup_reads_the_live_shared_map() {
    use crate::compiler_frontend::ast::ast_nodes::Declaration;
    use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
    use crate::compiler_frontend::ast::type_resolution::ResolvedFunctionSignature;
    use crate::compiler_frontend::datatypes::{
        CallableEvaluation, CallableReturnShape, FunctionReturnContract,
    };
    use crate::compiler_frontend::value_mode::ValueMode;

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = empty_scope(&mut path_fork, &mut string_table);
    let callable_path = path_fork
        .try_intern_portable_path("callable", &mut string_table)
        .expect("test callable path should intern");

    let signatures = EarlyConstFunctionSignatures::default();
    let context = ScopeContext::new_for_tests(
        ContextKind::Function,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    )
    .with_early_const_function_signatures(Rc::clone(&signatures));

    let declaration = Declaration {
        id: callable_path,
        type_id: builtin_type_ids::BOOL,
        type_syntax: None,
        value_mode: ValueMode::ImmutableOwned,
        value: DeclarationValue::Absent,
        binding_span: None,
        config_contract: None,
    };

    assert!(context.source_callable_contract(&declaration).is_none());
    let children: Vec<ScopeContext> = (0..128).map(|_| context.clone()).collect();

    signatures.borrow_mut().signatures.insert(
        callable_path,
        ResolvedFunctionSignature {
            receiver: None,
            signature: FunctionSignature {
                parameters: vec![],
                return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                    [],
                    None,
                )),
            },
            evaluation: CallableEvaluation::Const,
        },
    );

    for child in &children {
        let (signature, evaluation) = child
            .source_callable_contract(&declaration)
            .expect("a late const signature must stay visible through the shared map");
        assert!(signature.parameters.is_empty());
        assert_eq!(evaluation, CallableEvaluation::Const);
    }
}
