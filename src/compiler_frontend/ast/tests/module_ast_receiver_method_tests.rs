//! Receiver method catalog and dispatch regression tests.
//!
//! Receiver dispatch follows the nominal's surface. Bare call diagnostics use the author's
//! scope and type bindings without publishing an ordinary method name.

use super::environment::TopLevelDeclarationTable;
use super::scope_context::{ContextKind, ScopeContext};
use super::*;
use crate::compiler_frontend::ast::receiver_methods::{
    AuthoredReceiverAccess, AuthoredReceiverSelection,
};
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::ast::type_resolution::validate_no_recursive_custom_types;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations::{
    InvalidDeclarationCode, InvalidDeclarationView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::definitions::{
    CustomTypeDefinition, CustomVariantDefinition, FieldDefinition,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::NominalTypeId;
use crate::compiler_frontend::datatypes::{CallableReturnShape, FunctionReturnContract};
use crate::compiler_frontend::datatypes::{ReceiverKey, builtin_type_ids};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::binding_environment::{
    FileVisibility, NamespaceRecord, NamespaceRecordSource, NamespaceTypeMember,
    SourceDeclarationTarget,
};
use crate::compiler_frontend::headers::module_symbols::ModuleSymbols;
use crate::compiler_frontend::headers::parse_file_headers::FileRole;
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, OriginDeclarationId, OriginFunctionId, OriginTypeCategory, OriginTypeId,
    StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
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
        declaration_span: None,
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
fn source_receiver_dispatch_checks_authored_scope_and_facade_selection() {
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let mut path = |text| paths.try_intern_portable_path(text, &mut strings).unwrap();
    let owner = path("library/methods.moth");
    let sibling = path("library/factory.moth");
    let facade = path("library/@mod.moth");
    let consumer = path("@entry.moth");
    let nominal_path = path("library/model.moth/Box");
    let public_path = path("library/methods.moth/read");
    let private_path = path("library/methods.moth/internal");
    let public_name = strings.intern("read");
    let private_name = strings.intern("internal");
    let receiver = ReceiverKey::Custom(nominal_path);

    let mut symbols = ModuleSymbols::empty();
    symbols
        .receiver_method_paths
        .extend([public_path, private_path]);
    for source in [owner, sibling] {
        symbols
            .file_roles_by_source
            .insert(source, FileRole::Normal);
        symbols.file_module_membership.insert(source, facade);
    }
    symbols.file_roles_by_source.insert(
        facade,
        FileRole::ReachedApiFacadeRoot(ModuleRootRole::Normal),
    );
    symbols.file_module_membership.insert(facade, facade);
    symbols
        .file_roles_by_source
        .insert(consumer, FileRole::ActiveEntryRoot);
    let mut access = AuthoredReceiverAccess::from_symbols(&symbols);
    access.selections.insert(
        (nominal_path, public_name),
        vec![AuthoredReceiverSelection {
            facade,
            span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
        }],
    );
    let mut catalog = ReceiverMethodCatalog {
        authored_access: Rc::new(access),
        ..ReceiverMethodCatalog::default()
    };
    catalog.insert_unique(
        public_name,
        empty_receiver_entry(public_path, owner, receiver.clone()),
    );
    catalog.insert_unique(
        private_name,
        empty_receiver_entry(private_path, owner, receiver.clone()),
    );

    let sibling = context_for_source_file(sibling, catalog.clone(), &paths)
        .with_file_visibility(Arc::new(FileVisibility::default()));
    assert_eq!(
        sibling
            .lookup_receiver_method(&receiver, private_name)
            .map(|method| method.function_path),
        Some(private_path),
        "the module's factory need not bind the receiver name to use its own method"
    );
    assert_eq!(
        sibling
            .lookup_visible_receiver_method_by_name(private_name)
            .map(|method| method.function_path),
        Some(private_path)
    );

    let factory_consumer = context_for_source_file(consumer, catalog.clone(), &paths)
        .with_file_visibility(Arc::new(FileVisibility::default()));
    assert_eq!(
        factory_consumer
            .lookup_receiver_method(&receiver, public_name)
            .map(|method| method.function_path),
        Some(public_path)
    );
    assert!(
        factory_consumer
            .lookup_visible_receiver_method_by_name(public_name)
            .is_none()
    );

    let mut visibility = FileVisibility::default();
    visibility.visible_source_names.insert(
        strings.intern("Renamed"),
        SourceDeclarationTarget::Local(nominal_path),
    );
    let type_consumer = context_for_source_file(consumer, catalog, &paths)
        .with_file_visibility(Arc::new(visibility));
    assert_eq!(
        type_consumer
            .lookup_visible_receiver_method_by_name(public_name)
            .map(|method| method.function_path),
        Some(public_path)
    );
    assert!(
        type_consumer
            .lookup_receiver_method(&receiver, private_name)
            .is_none()
    );
    assert!(
        type_consumer
            .lookup_visible_receiver_method_by_name(private_name)
            .is_none()
    );
}

#[test]
fn projected_receiver_methods_need_a_bound_alias_for_bare_diagnostics_and_never_expose_dispatch_paths()
 {
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let mut path = |text| paths.try_intern_portable_path(text, &mut strings).unwrap();
    let consumer = path("@entry.moth");
    let nominal = path("projected/Box");
    let first_binding = path("shapes/Box");
    let second_binding = path("reexport/Box");
    let first_method = path("shapes/Box/size");
    let second_method = path("reexport/Box/size");
    let private_nominal = path("generated/Private");
    let private_method = path("generated/internal");
    let name = strings.intern("size");
    let private_name = strings.intern("internal");
    let nominal_name = strings.intern("Box");
    let private_nominal_name = strings.intern("Private");
    let namespace_name = strings.intern("reexport");
    let receiver = ReceiverKey::Custom(nominal);
    let module = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("shapes"),
        "shapes/@mod.moth".to_owned(),
        ModuleRootRole::Normal,
    );
    let nominal_origin =
        OriginTypeId::new(module.clone(), "Box".to_owned(), OriginTypeCategory::Custom);
    let method_origin =
        OriginFunctionId::new_receiver(module, "size".to_owned(), nominal_origin.clone());
    let mut catalog = ReceiverMethodCatalog::default();
    for (function_path, binding) in [
        (first_method, first_binding),
        (second_method, second_binding),
    ] {
        let mut entry = empty_receiver_entry(function_path, binding, receiver.clone());
        entry.imported_origin = Some(method_origin.clone());
        catalog.insert_unique(name, entry);
    }
    let private_receiver = ReceiverKey::Custom(private_nominal);
    let mut entry = empty_receiver_entry(private_method, consumer, private_receiver.clone());
    entry.value_carried = false;
    catalog.insert_unique(private_name, entry);

    let context = context_for_source_file(consumer, catalog, &paths);
    let factory_only = context
        .clone()
        .with_file_visibility(Arc::new(FileVisibility::default()));
    assert_eq!(
        factory_only
            .lookup_receiver_method(&receiver, name)
            .and_then(|method| method.imported_origin.as_ref()),
        Some(&method_origin)
    );
    assert!(
        factory_only
            .lookup_visible_receiver_method_by_name(name)
            .is_none()
    );

    let mut namespace = NamespaceRecord::empty(NamespaceRecordSource::SourceFile(second_binding));
    namespace.type_members.insert(
        nominal_name,
        NamespaceTypeMember::SourceDeclaration(SourceDeclarationTarget::Imported {
            origin: OriginDeclarationId::Type(nominal_origin),
            local_path: second_binding,
        }),
    );
    let mut visibility = FileVisibility::default();
    visibility
        .visible_namespace_records
        .insert(namespace_name, namespace);
    visibility.visible_source_names.insert(
        private_nominal_name,
        SourceDeclarationTarget::Local(private_nominal),
    );
    let with_namespace = context.with_file_visibility(Arc::new(visibility));
    assert_eq!(
        with_namespace
            .lookup_visible_receiver_method_by_name(name)
            .map(|method| method.function_path),
        Some(second_method),
        "diagnostics use the alias this file actually bound"
    );
    assert!(
        with_namespace
            .lookup_receiver_method(&private_receiver, private_name)
            .is_none()
    );
    assert!(
        with_namespace
            .lookup_visible_receiver_method_by_name(private_name)
            .is_none()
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

    type_environment.update_nominal_members(
        struct_a_type,
        Box::new([FieldDefinition {
            name: struct_a_field_b,
            type_id: struct_b_type,
            span: None,
        }]),
        Box::new([]),
    );
    type_environment.update_nominal_members(
        struct_b_type,
        Box::new([]),
        Box::new([CustomVariantDefinition {
            tag: 0,
            name: string_table.intern("Back"),
            span: None,
            payload: Box::new([FieldDefinition {
                name: struct_b_field_a,
                type_id: struct_a_type,
                span: None,
            }]),
        }]),
    );

    let diagnostic = validate_no_recursive_custom_types(&type_environment, &path_fork)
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
        fields: Box::new([FieldDefinition {
            name: field_ax,
            type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            span: None,
        }]),
        generic_parameters: None,
        variants: Box::new([]),
    });

    validate_no_recursive_custom_types(&type_environment, &path_fork)
        .expect("non-recursive runtime structs should pass validation");
}
