//! Receiver method catalog and dispatch regression tests.
//!
//! WHAT: validates how receiver methods are indexed, resolved, and dispatched across same-file
//!       nominal types plus compiler-owned builtin scalar receivers.
//! WHY: source-authored receiver methods travel with their declaring receiver type, while builtin
//!      receiver behavior stays compiler-owned; catalog drift breaks both call paths.

use super::environment::TopLevelDeclarationTable;
use super::scope_context::{ContextKind, ScopeContext};
use super::*;
use crate::compiler_frontend::ast::ast_nodes::Declaration;
use crate::compiler_frontend::ast::ast_nodes::DeclarationValue;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::ast::type_resolution::validate_no_recursive_runtime_structs;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::{
    InvalidReceiverDeclarationCode, InvalidReceiverDeclarationView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations::{
    InvalidDeclarationCode, InvalidDeclarationView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::definitions::CustomTypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::NominalTypeId;
use crate::compiler_frontend::datatypes::{BuiltinScalarReceiver, ReceiverKey, builtin_type_ids};
use crate::compiler_frontend::datatypes::{CallableReturnShape, FunctionReturnContract};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::binding_environment::{
    FileVisibility, ReceiverMethodVisibility, SourceFunctionTarget,
};
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, OriginFunctionId, OriginTypeCategory, OriginTypeId, StableModuleOriginIdentity,
    StablePackageIdentity,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use rustc_hash::FxHashMap;
use std::rc::Rc;
use std::sync::Arc;

fn interned_path(
    parts: &[&str],
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PathId {
    let components: Vec<_> = parts.iter().map(|part| string_table.intern(part)).collect();
    path_fork
        .try_intern_components(&components)
        .expect("test path fits")
}

fn empty_receiver_entry(
    function_path: PathId,
    source_file: PathId,
    receiver: ReceiverKey,
) -> ReceiverMethodEntry {
    ReceiverMethodEntry {
        function_path,
        receiver,
        source_file,
        receiver_mutable: false,
        evaluation: CallableEvaluation::Runtime,
        imported_origin: None,
        value_carried: true,
        signature: FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
    }
}

fn context_for_source_file(
    source_file: PathId,
    receiver_methods: ReceiverMethodCatalog,
    path_fork: &PathInternerFork,
) -> ScopeContext {
    ScopeContext::new_for_tests(
        ContextKind::Function,
        PathId::ROOT,
        Rc::new(TopLevelDeclarationTable::new(vec![], path_fork)),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    )
    .with_source_file_scope(source_file)
    .with_receiver_methods(Rc::new(receiver_methods))
}

#[test]
fn lookup_receiver_method_prefers_exact_source_file_before_catalog_fallback() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let method_name = string_table.intern("reset");
    let receiver = ReceiverKey::BuiltinScalar(BuiltinScalarReceiver::Char);
    let key = (receiver.to_owned(), method_name);
    let local_source = interned_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    let package_source = interned_path(&["lib", "shared.moth"], &mut string_table, &mut path_fork);
    assert_ne!(
        local_source, package_source,
        "local and package source files must intern to distinct paths in one fork domain"
    );

    let local_entry = empty_receiver_entry(
        interned_path(&["src", "reset"], &mut string_table, &mut path_fork),
        local_source.to_owned(),
        receiver.to_owned(),
    );
    let package_entry = empty_receiver_entry(
        interned_path(&["lib", "reset"], &mut string_table, &mut path_fork),
        package_source,
        receiver.to_owned(),
    );
    assert_ne!(
        local_entry.function_path, package_entry.function_path,
        "local and package receiver methods must intern to distinct function paths"
    );

    let mut catalog = ReceiverMethodCatalog::default();
    catalog
        .by_receiver_and_name
        .insert(key, vec![package_entry, local_entry.to_owned()]);

    let exact_context = context_for_source_file(local_source, catalog, &path_fork);
    let resolved = exact_context
        .lookup_receiver_method(&receiver, method_name)
        .expect("same-file receiver method should be visible");
    assert_eq!(
        resolved.function_path, local_entry.function_path,
        "same-file receiver methods should be preferred when file visibility is omitted"
    );
}

#[test]
fn production_lookup_rejects_provider_private_entry_through_value_carried_fallback() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let method_name = string_table.intern("reset");
    let receiver = ReceiverKey::BuiltinScalar(BuiltinScalarReceiver::Char);
    let key = (receiver.to_owned(), method_name);
    let source_file = interned_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    let function_path = interned_path(&["src", "reset"], &mut string_table, &mut path_fork);

    let public_entry = empty_receiver_entry(function_path, source_file, receiver.to_owned());
    let mut private_entry = empty_receiver_entry(function_path, source_file, receiver.to_owned());
    private_entry.value_carried = false;

    // Production always attaches file visibility, so lookup takes the name-visible walk and then
    // the value-carried fallback. The name-visible set is empty here, so only the value-carried
    // filter decides whether an entry dispatches.
    let mut public_catalog = ReceiverMethodCatalog::default();
    public_catalog
        .by_receiver_and_name
        .insert(key.to_owned(), vec![public_entry]);
    let public_context = context_for_source_file(source_file, public_catalog, &path_fork)
        .with_file_visibility(Arc::new(FileVisibility::default()));
    let resolved = public_context
        .lookup_receiver_method(&receiver, method_name)
        .expect("value-carried receiver method should dispatch through the fallback");
    assert_eq!(
        resolved.function_path, function_path,
        "the value-carried entry should be the one that dispatches"
    );

    let mut private_catalog = ReceiverMethodCatalog::default();
    private_catalog
        .by_receiver_and_name
        .insert(key, vec![private_entry]);
    let private_context = context_for_source_file(source_file, private_catalog, &path_fork)
        .with_file_visibility(Arc::new(FileVisibility::default()));
    assert!(
        private_context
            .lookup_receiver_method(&receiver, method_name)
            .is_none(),
        "provider-private receiver methods must not dispatch through the value-carried fallback"
    );
}

#[test]
fn receiver_method_lookup_skips_a_visible_entry_absent_from_the_catalog() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let method_name = string_table.intern("label");
    let receiver = ReceiverKey::BuiltinScalar(BuiltinScalarReceiver::String);
    let source_file = interned_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);

    // A visible entry can lack its catalogue row. That absence cannot prove the receiver lacks
    // the method and must not end the search for a later entry.
    let absent_visible_path = interned_path(
        &["src", "pending", "label"],
        &mut string_table,
        &mut path_fork,
    );
    let matching_path = interned_path(&["src", "label"], &mut string_table, &mut path_fork);
    assert_ne!(absent_visible_path, matching_path);

    let mut matching_entry = empty_receiver_entry(matching_path, source_file, receiver.to_owned());
    // Name visibility and value carriage are independent, so the fallback must not be able to
    // resolve this entry; only the visible walk can.
    matching_entry.value_carried = false;
    let mut catalog = ReceiverMethodCatalog::default();
    catalog.by_receiver_and_name.insert(
        (receiver.to_owned(), method_name),
        vec![matching_entry.to_owned()],
    );
    catalog
        .by_method_name
        .insert(method_name, vec![matching_entry.to_owned()]);
    catalog
        .by_function_path
        .insert(matching_path, matching_entry.to_owned());

    let mut visibility = FileVisibility::default();
    visibility.visible_receiver_methods.insert(
        method_name,
        vec![
            ReceiverMethodVisibility {
                target: SourceFunctionTarget::Local(absent_visible_path),
                span: None,
            },
            ReceiverMethodVisibility {
                target: SourceFunctionTarget::Local(matching_path),
                span: None,
            },
        ],
    );

    let context = context_for_source_file(source_file, catalog, &path_fork)
        .with_file_visibility(Arc::new(visibility));
    let resolved = context
        .lookup_receiver_method(&receiver, method_name)
        .expect("a missing catalogue row must not hide a later visible method on the receiver");
    assert_eq!(
        resolved.function_path, matching_entry.function_path,
        "lookup should resolve the receiver's own visible entry after skipping the absent one"
    );
}

#[test]
fn receiver_method_lookup_keeps_value_carried_fallback_past_an_absent_visible_entry() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let method_name = string_table.intern("label");
    let receiver = ReceiverKey::BuiltinScalar(BuiltinScalarReceiver::String);
    let source_file = interned_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);

    let absent_visible_path = interned_path(
        &["src", "pending", "label"],
        &mut string_table,
        &mut path_fork,
    );
    let value_carried_path = interned_path(
        &["src", "carried", "label"],
        &mut string_table,
        &mut path_fork,
    );
    assert_ne!(absent_visible_path, value_carried_path);

    // The value-carried entry is not the absent visible path, so only a continued visible
    // walk reaches the fallback.
    let value_carried_entry =
        empty_receiver_entry(value_carried_path, source_file, receiver.to_owned());
    let mut catalog = ReceiverMethodCatalog::default();
    catalog.by_receiver_and_name.insert(
        (receiver.to_owned(), method_name),
        vec![value_carried_entry.to_owned()],
    );
    catalog
        .by_method_name
        .insert(method_name, vec![value_carried_entry.to_owned()]);
    catalog
        .by_function_path
        .insert(value_carried_path, value_carried_entry);

    let mut visibility = FileVisibility::default();
    visibility.visible_receiver_methods.insert(
        method_name,
        vec![ReceiverMethodVisibility {
            target: SourceFunctionTarget::Local(absent_visible_path),
            span: None,
        }],
    );

    let context = context_for_source_file(source_file, catalog, &path_fork)
        .with_file_visibility(Arc::new(visibility));
    let resolved = context
        .lookup_receiver_method(&receiver, method_name)
        .expect("a missing catalogue row must not discard the value-carried fallback");
    assert_eq!(
        resolved.function_path, value_carried_path,
        "the value-carried method should dispatch when the visible entry has no catalogue row"
    );
}

#[test]
fn visible_method_lookup_prefers_same_file_before_catalog_fallback() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let method_name = string_table.intern("render");

    let local_source = interned_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    let exported_source = interned_path(&["lib", "shared.moth"], &mut string_table, &mut path_fork);
    assert_ne!(
        local_source, exported_source,
        "local and exported source files must intern to distinct paths in one fork domain"
    );

    let local_entry = empty_receiver_entry(
        interned_path(&["src", "render_local"], &mut string_table, &mut path_fork),
        local_source.to_owned(),
        ReceiverKey::BuiltinScalar(BuiltinScalarReceiver::String),
    );
    let package_entry = empty_receiver_entry(
        interned_path(&["lib", "render"], &mut string_table, &mut path_fork),
        exported_source,
        ReceiverKey::BuiltinScalar(BuiltinScalarReceiver::String),
    );
    assert_ne!(
        local_entry.function_path, package_entry.function_path,
        "local and exported receiver methods must intern to distinct function paths"
    );

    let mut catalog = ReceiverMethodCatalog::default();
    catalog
        .by_method_name
        .insert(method_name, vec![package_entry, local_entry.to_owned()]);

    let context = context_for_source_file(local_source, catalog, &path_fork);
    let resolved = context
        .lookup_visible_receiver_method_by_name(method_name)
        .expect("same-file receiver method should be visible");
    assert_eq!(
        resolved.function_path, local_entry.function_path,
        "same-file methods must be preferred over exported fallback entries"
    );
}

#[test]
fn visible_method_lookup_uses_stable_catalog_fallback_order() {
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let method_name = string_table.intern("render");
    let context_source = interned_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);

    let first_entry = empty_receiver_entry(
        interned_path(&["lib", "a_render"], &mut string_table, &mut path_fork),
        interned_path(&["lib", "a.moth"], &mut string_table, &mut path_fork),
        ReceiverKey::BuiltinScalar(BuiltinScalarReceiver::String),
    );
    let second_entry = empty_receiver_entry(
        interned_path(&["lib", "z_render"], &mut string_table, &mut path_fork),
        interned_path(&["lib", "z.moth"], &mut string_table, &mut path_fork),
        ReceiverKey::BuiltinScalar(BuiltinScalarReceiver::String),
    );
    assert_ne!(
        first_entry.function_path, second_entry.function_path,
        "stable-order entries must intern to distinct function paths in one fork domain"
    );
    assert!(
        path_fork.contains(first_entry.function_path)
            && path_fork.contains(second_entry.function_path)
            && path_fork.contains(context_source),
        "all catalog and context paths must belong to the caller-owned fork"
    );

    let mut catalog = ReceiverMethodCatalog::default();
    catalog
        .by_method_name
        .insert(method_name, vec![first_entry.to_owned(), second_entry]);

    let context = context_for_source_file(context_source, catalog, &path_fork);
    let resolved = context
        .lookup_visible_receiver_method_by_name(method_name)
        .expect("catalog fallback receiver method should be visible");
    assert_eq!(
        resolved.function_path, first_entry.function_path,
        "catalog fallback lookup should resolve using stable catalog order"
    );
}

#[test]
fn visible_receiver_methods_compare_declaration_origins_not_alias_paths() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let method_name = string_table.intern("reset");
    let source_file = interned_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    let receiver = ReceiverKey::BuiltinScalar(BuiltinScalarReceiver::Char);
    let first_path = interned_path(
        &["src", "first", "reset"],
        &mut string_table,
        &mut path_fork,
    );
    let second_path = interned_path(
        &["src", "second", "reset"],
        &mut string_table,
        &mut path_fork,
    );

    let mut catalog = ReceiverMethodCatalog::default();
    for function_path in [first_path, second_path] {
        catalog.by_function_path.insert(
            function_path,
            empty_receiver_entry(function_path, source_file, receiver.to_owned()),
        );
    }

    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("shapes"),
        "shapes/@mod.moth".to_owned(),
        ModuleRootRole::Normal,
    );
    let receiver_origin = OriginTypeId::new(
        module_origin.clone(),
        "Shape".to_owned(),
        OriginTypeCategory::Struct,
    );
    let first_origin = OriginFunctionId::new_receiver(
        module_origin.clone(),
        "reset".to_owned(),
        receiver_origin.clone(),
    );
    let second_module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("other_shapes"),
        "other_shapes/@mod.moth".to_owned(),
        ModuleRootRole::Normal,
    );
    let second_origin =
        OriginFunctionId::new_receiver(second_module_origin, "reset".to_owned(), receiver_origin);
    let aliased = |origin, local_path| ReceiverMethodVisibility {
        target: SourceFunctionTarget::Imported { origin, local_path },
        span: None,
    };

    let mut same_origin_visibility = FxHashMap::default();
    same_origin_visibility.insert(
        method_name,
        vec![
            aliased(first_origin.clone(), first_path),
            aliased(first_origin.clone(), second_path),
        ],
    );
    super::environment::validate_visible_receiver_methods(&same_origin_visibility, &catalog)
        .expect("one method imported through two aliases is not a collision");

    let mut distinct_origin_visibility = FxHashMap::default();
    distinct_origin_visibility.insert(
        method_name,
        vec![
            aliased(first_origin.clone(), first_path),
            aliased(second_origin, second_path),
        ],
    );
    let error = super::environment::validate_visible_receiver_methods(
        &distinct_origin_visibility,
        &catalog,
    )
    .expect_err("different methods visible for one receiver and name must still be rejected");
    let ExpressionParseError::Diagnostic(diagnostic) = error else {
        panic!("expected a source diagnostic, got {error:?}");
    };
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let diagnostic = diagnostics
        .first()
        .expect("the duplicate visible method guard emits one diagnostic");
    let facts = diagnostic
        .family_view::<InvalidReceiverDeclarationView>()
        .expect("the duplicate visible method guard should retain typed declaration facts");
    assert_eq!(
        facts.code,
        InvalidReceiverDeclarationCode::DuplicateVisibleMethod,
        "genuinely different receiver methods must keep their diagnostic"
    );
}

#[test]
fn recursive_runtime_struct_cycles_are_rejected() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let struct_a = interned_path(&["A"], &mut string_table, &mut path_fork);
    let struct_b = interned_path(&["B"], &mut string_table, &mut path_fork);
    let struct_a_field_b = interned_path(&["A", "b"], &mut string_table, &mut path_fork);
    let struct_b_field_a = interned_path(&["B", "a"], &mut string_table, &mut path_fork);
    assert_ne!(
        struct_a, struct_b,
        "the two cycle structs must intern to distinct paths in one fork domain"
    );
    assert_ne!(
        struct_a_field_b, struct_b_field_a,
        "the two cycle fields must intern to distinct paths in one fork domain"
    );
    for path in [struct_a, struct_b, struct_a_field_b, struct_b_field_a] {
        assert!(
            path_fork.contains(path),
            "every struct path must belong to the caller-owned fork"
        );
    }
    let mut type_environment = TypeEnvironment::new();
    let (_, struct_a_type) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: struct_a,
        fields: Box::new([]),
        generic_parameters: None,
        variants: Box::new([]),
    });
    let (_, struct_b_type) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: struct_b,
        fields: Box::new([]),
        generic_parameters: None,
        variants: Box::new([]),
    });

    let mut struct_fields = FxHashMap::default();
    struct_fields.insert(
        struct_a,
        vec![Declaration {
            id: struct_a_field_b,
            type_id: struct_b_type,
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        }],
    );
    struct_fields.insert(
        struct_b,
        vec![Declaration {
            id: struct_b_field_a,
            type_id: struct_a_type,
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        }],
    );

    let diagnostic =
        validate_no_recursive_runtime_structs(&struct_fields, &type_environment, &path_fork)
            .expect_err("recursive runtime struct cycles should be rejected");

    let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), Some(&type_environment));
    let diagnostic = compact
        .first()
        .expect("recursive cycle emits one diagnostic");
    let facts = diagnostic
        .family_view::<InvalidDeclarationView>()
        .expect("recursive cycle should retain typed declaration facts");
    assert_eq!(facts.code, InvalidDeclarationCode::RecursiveRuntimeStruct);
}

#[test]
fn non_recursive_runtime_structs_are_allowed() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let struct_a = interned_path(&["A"], &mut string_table, &mut path_fork);
    let field_ax = interned_path(&["A", "x"], &mut string_table, &mut path_fork);
    assert_ne!(
        struct_a, field_ax,
        "struct and its field must intern to distinct paths in one fork domain"
    );
    assert!(
        path_fork.contains(struct_a) && path_fork.contains(field_ax),
        "struct and field paths must belong to the caller-owned fork"
    );

    let mut type_environment = TypeEnvironment::new();
    type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: struct_a,
        fields: Box::new([]),
        generic_parameters: None,
        variants: Box::new([]),
    });

    let mut struct_fields = FxHashMap::default();
    struct_fields.insert(
        struct_a,
        vec![Declaration {
            id: field_ax,
            type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        }],
    );

    validate_no_recursive_runtime_structs(&struct_fields, &type_environment, &path_fork)
        .expect("non-recursive runtime structs should pass validation");
}
