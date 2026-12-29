//! Focused unit tests for the transient AST-owned resolved public type-root handoff.
//!
//! WHAT: validates that `build_resolved_public_type_roots` admits only directly-defined
//! active-root public declarations, retains every required root category with resolved
//! `TypeId` facts, keeps deterministic sorted-header order, joins explicitly selected methods
//! to their public nominal receivers, and reports missing resolved facts as internal
//! `InfrastructureFailure` invariants.
//! WHY: the root table is a hidden side-table consumed immediately before HIR lowering;
//! integration output cannot expose its contents or ordering.

use super::environment::resolved_public_type_roots::ResolvedPublicTypeRootKind;
use super::environment::{
    BuildResolvedPublicTypeRootsInput, ResolvedPublicTypeRootTable, TopLevelDeclarationTable,
    build_resolved_public_type_roots,
};
use super::scope_context::{ReceiverMethodCatalog, ReceiverMethodEntry};
use crate::compiler_frontend::ast::ResolvedTraitSourceFact;
use crate::compiler_frontend::ast::ast_nodes::Declaration;
use crate::compiler_frontend::ast::ast_nodes::DeclarationValue;
use crate::compiler_frontend::ast::statements::functions::{FunctionParameter, FunctionSignature};
use crate::compiler_frontend::ast::type_resolution::{
    ResolvedFunctionSignature, ResolvedTypeAlias,
};
use crate::compiler_frontend::compiler_errors::{InfrastructureFailure, InfrastructureFailureKind};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::ReceiverKey;
use crate::compiler_frontend::datatypes::definitions::{
    CustomTypeDefinition, CustomVariantDefinition,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::generic_parameters::{GenericLimit, TypeParameterId};
use crate::compiler_frontend::datatypes::ids::{
    GenericParameterListId, NominalTypeId, TypeId, builtin_type_ids,
};
use crate::compiler_frontend::datatypes::parsed::ParsedTypeRef;
use crate::compiler_frontend::datatypes::{CallableReturnShape, FunctionReturnContract};
use crate::compiler_frontend::declaration_syntax::binding_mode::BindingMode;
use crate::compiler_frontend::declaration_syntax::declaration_shell::DeclarationSyntax;
use crate::compiler_frontend::headers::parse_file_headers::{
    FileRole, Header, HeaderExportMode, HeaderKind,
};
use crate::compiler_frontend::semantic_identity::ModuleRootRole;
use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::{TokenIndex, TokenRange};
use crate::compiler_frontend::traits::definitions::{ResolvedTraitDefinition, TraitVisibility};
use crate::compiler_frontend::traits::environment::{CoreTraitKind, TraitEnvironment};
use crate::compiler_frontend::traits::ids::TraitId;
use crate::compiler_frontend::value_mode::ValueMode;

use moth_lexical::numeric::fixed_scalar::FixedScalar;
use rustc_hash::{FxHashMap, FxHashSet};

fn path(name: &str, string_table: &mut StringTable, path_fork: &mut PathInternerFork) -> PathId {
    path_fork
        .try_intern_portable_path(name, string_table)
        .expect("test path fits")
}

fn header(
    kind: HeaderKind,
    src_path: PathId,
    file_role: FileRole,
    export_mode: HeaderExportMode,
    _string_table: &mut StringTable,
    _path_fork: &mut PathInternerFork,
) -> Header {
    let token_index = TokenIndex::from_raw(0);
    Header {
        kind,
        file_role,
        export_mode,
        local_ordering_hints: std::collections::HashSet::new(),
        name_span: None,
        source_directives: Vec::new(),
        synthetic_content_payload: None,
        tokens: TokenRange::new(SourceId::COMPILATION_ROOT, token_index, token_index)
            .expect("equal token indexes always form a valid range"),
        declaration_path: src_path,
        token_sequence: None,
        capacity_references: Vec::new(),
    }
}

fn function_kind() -> HeaderKind {
    HeaderKind::Function {
        generic_parameters: Default::default(),
        signature: Default::default(),
    }
}

fn struct_kind() -> HeaderKind {
    HeaderKind::Custom {
        generic_parameters: Default::default(),
        members: Default::default(),
    }
}

fn alias_kind() -> HeaderKind {
    HeaderKind::TypeAlias {
        target: ParsedTypeRef::Inferred,
    }
}

fn constant_kind() -> HeaderKind {
    HeaderKind::Constant {
        declaration: DeclarationSyntax {
            span: None,
            binding_mode: BindingMode::default(),
            type_annotation: ParsedTypeRef::Inferred,
            config_contract: None,
            initializer_range: None,
            initializer_references: Vec::new(),
        },
    }
}

fn resolved_free_signature(int_type_id: TypeId) -> ResolvedFunctionSignature {
    let parameter = FunctionParameter {
        id: PathId::ROOT,
        type_id: int_type_id,
        value_mode: ValueMode::default(),
        default: None,
        binding_span: None,
        callback: None,
    };
    ResolvedFunctionSignature {
        receiver: None,
        signature: FunctionSignature {
            parameters: vec![parameter],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [int_type_id],
                None,
            )),
        },
        evaluation: CallableEvaluation::Runtime,
    }
}

fn receiver_signature(receiver_type_id: TypeId) -> FunctionSignature {
    let parameter = FunctionParameter {
        id: PathId::ROOT,
        type_id: receiver_type_id,
        value_mode: ValueMode::default(),
        default: None,
        binding_span: None,
        callback: None,
    };
    FunctionSignature {
        parameters: vec![parameter],
        return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots([], None)),
    }
}

fn resolved_alias(target_type_id: TypeId) -> ResolvedTypeAlias {
    ResolvedTypeAlias {
        target_type_id,
        declaration_span: None,
    }
}

fn constant_declaration(type_id: TypeId, decl_path: PathId) -> Declaration {
    Declaration {
        id: decl_path,
        type_id,
        type_syntax: None,
        value_mode: ValueMode::default(),
        value: DeclarationValue::PendingConstant,
        binding_span: None,
        config_contract: None,
    }
}

fn receiver_entry(
    function_path: PathId,
    receiver: ReceiverKey,
    signature: FunctionSignature,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> ReceiverMethodEntry {
    ReceiverMethodEntry {
        function_path,
        receiver,
        source_file: path_fork
            .try_intern_portable_path("root.moth", string_table)
            .expect("test path fits"),
        declaration_span: None,
        receiver_mutable: false,
        evaluation: CallableEvaluation::Runtime,
        imported_origin: None,
        value_carried: true,
        signature,
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "the root-table fixture keeps owned headers, signatures, nominal ids, aliases, declarations, struct fields and receiver catalog separate from shared type/trait environments and string/path tables"
)]
fn build_table(
    headers: Vec<Header>,
    signatures: FxHashMap<PathId, ResolvedFunctionSignature>,
    nominal_ids: FxHashMap<PathId, TypeId>,
    aliases: FxHashMap<PathId, ResolvedTypeAlias>,
    declarations: Vec<Declaration>,
    struct_fields: FxHashMap<PathId, Vec<Declaration>>,
    receiver_surface: (ReceiverMethodCatalog, &[PathId]),
    type_environment: &TypeEnvironment,
    trait_environment: &TraitEnvironment,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Result<ResolvedPublicTypeRootTable, InfrastructureFailure> {
    let declaration_table = TopLevelDeclarationTable::new(declarations, path_fork);
    let active_root_file_id = headers
        .iter()
        .find(|header| header.file_role.is_active_module_root())
        .map(|header| header.tokens.source())
        .unwrap_or(crate::compiler_frontend::source::SourceId::COMPILATION_ROOT);
    let (receiver_methods, selected) = receiver_surface;
    let site = SourceSpan::new(active_root_file_id, LocalSpan::exact_inline(0, 0).unwrap());
    let selected_receiver_methods = selected.iter().map(|&path| (path, site)).collect();
    build_resolved_public_type_roots(BuildResolvedPublicTypeRootsInput {
        sorted_headers: &headers,
        resolved_struct_fields_by_path: &std::rc::Rc::new(struct_fields),
        choice_variant_shells_by_path: &Default::default(),
        resolved_function_signatures_by_path: &signatures,
        nominal_type_ids_by_path: &nominal_ids,
        resolved_type_aliases_by_path: &aliases,
        declaration_table: &declaration_table,
        generic_function_templates_by_path: &FxHashMap::default(),
        receiver_methods: &receiver_methods,
        trait_environment,
        type_environment,
        const_values: &Default::default(),
        trait_roots: &[],
        trait_reexported_at_owner: &|_| false,
        path_fork,
        string_table,
        reexport_target_paths: &FxHashSet::default(),
        selected_receiver_methods: &selected_receiver_methods,
        reached_methods: &FxHashSet::default(),
        active_root_file_id,
    })
}

#[track_caller]
fn internal_root_failure(
    result: Result<ResolvedPublicTypeRootTable, InfrastructureFailure>,
) -> Box<str> {
    let Err(error) = result else {
        panic!("malformed public root input should fail");
    };
    assert_eq!(error.kind, InfrastructureFailureKind::Internal);
    assert_eq!(error.stage, CompilerStage::AstConstruction);
    error.message
}

#[track_caller]
fn assert_missing_root_fact(
    result: Result<ResolvedPublicTypeRootTable, InfrastructureFailure>,
    fact: &str,
    path: PathId,
) {
    let message = internal_root_failure(result);
    assert!(
        message.contains(&format!("{fact} '{path:?}' was not published")),
        "unexpected root-table failure: {message}"
    );
}

#[test]
fn retains_every_public_root_category_in_sorted_header_order() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let trait_environment = TraitEnvironment::new();
    let int_type_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let func_path = path("free_func", &mut string_table, &mut path_fork);
    let struct_path = path("public_struct", &mut string_table, &mut path_fork);
    let choice_path = path("public_choice", &mut string_table, &mut path_fork);
    let alias_path = path("public_alias", &mut string_table, &mut path_fork);
    let const_path = path("public_const", &mut string_table, &mut path_fork);

    // Register real struct and choice definitions so bound-trait collection resolves the
    // nominal TypeIds. The function, alias and constant still use the builtin int TypeId.
    let (_, struct_type_id) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: struct_path,
        fields: Box::new([]),
        generic_parameters: None,
        variants: Box::new([]),
    });
    let (_, choice_type_id) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: choice_path,
        fields: Box::new([]),
        variants: Box::new([CustomVariantDefinition {
            name: string_table.intern("Ready"),
            tag: 0,
            payload: Box::new([]),
            span: None,
        }]),
        generic_parameters: None,
    });

    // Headers are intentionally in a non-alphabetical order to confirm the table preserves
    // sorted-header input order rather than re-sorting.
    let headers = vec![
        header(
            struct_kind(),
            struct_path.to_owned(),
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
        header(
            function_kind(),
            func_path.to_owned(),
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
        header(
            struct_kind(),
            choice_path.to_owned(),
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
        header(
            alias_kind(),
            alias_path.to_owned(),
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
        header(
            constant_kind(),
            const_path.to_owned(),
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
    ];

    let mut signatures = FxHashMap::default();
    signatures.insert(func_path.to_owned(), resolved_free_signature(int_type_id));

    let mut nominal_ids = FxHashMap::default();
    nominal_ids.insert(struct_path.to_owned(), struct_type_id);
    nominal_ids.insert(choice_path.to_owned(), choice_type_id);

    let mut aliases = FxHashMap::default();
    aliases.insert(alias_path.to_owned(), resolved_alias(int_type_id));

    let mut struct_fields = FxHashMap::default();
    struct_fields.insert(struct_path.to_owned(), Vec::new());
    struct_fields.insert(choice_path, Vec::new());

    let table = build_table(
        headers,
        signatures,
        nominal_ids,
        aliases,
        vec![constant_declaration(int_type_id, const_path.to_owned())],
        struct_fields,
        (ReceiverMethodCatalog::default(), &[]),
        &type_environment,
        &trait_environment,
        &string_table,
        &path_fork,
    )
    .expect("all root categories with resolved facts should be retained");

    assert_eq!(
        table.roots.len(),
        5,
        "all five public root categories must be retained"
    );

    // Order matches sorted-header input: struct, function, choice, alias, constant.
    assert_eq!(table.roots[0].path, struct_path);
    assert!(matches!(
        &table.roots[0].kind,
        ResolvedPublicTypeRootKind::Custom { type_id } if *type_id == struct_type_id
    ));

    assert_eq!(table.roots[1].path, func_path);
    let ResolvedPublicTypeRootKind::Function { signature, .. } = &table.roots[1].kind else {
        panic!("expected Function root");
    };
    assert_eq!(signature.parameters.len(), 1);
    assert_eq!(signature.parameters[0].type_id, int_type_id);
    assert_eq!(
        signature.return_contract.expect_ordinary().success().len(),
        1
    );
    assert_eq!(
        signature.return_contract.expect_ordinary().success()[0],
        int_type_id
    );

    assert_eq!(table.roots[2].path, choice_path);
    assert!(matches!(
        &table.roots[2].kind,
        ResolvedPublicTypeRootKind::Custom { type_id } if *type_id == choice_type_id
    ));

    assert_eq!(table.roots[3].path, alias_path);
    assert!(matches!(
        &table.roots[3].kind,
        ResolvedPublicTypeRootKind::TransparentAlias { target_type_id } if *target_type_id == int_type_id
    ));

    assert_eq!(table.roots[4].path, const_path);
    assert!(matches!(
        &table.roots[4].kind,
        ResolvedPublicTypeRootKind::Constant { type_id } if *type_id == int_type_id
    ));
}

#[test]
fn excludes_imported_root_private_and_non_declaration_headers() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let type_environment = TypeEnvironment::new();
    let trait_environment = TraitEnvironment::new();
    let int_type_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let imported_struct = path("imported_struct", &mut string_table, &mut path_fork);
    let private_func = path("private_func", &mut string_table, &mut path_fork);
    let public_func = path("public_func", &mut string_table, &mut path_fork);
    let start_path = path("start", &mut string_table, &mut path_fork);

    let headers = vec![
        header(
            struct_kind(),
            imported_struct.to_owned(),
            FileRole::Normal,
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
        header(
            function_kind(),
            private_func.to_owned(),
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Private,
            &mut string_table,
            &mut path_fork,
        ),
        header(
            function_kind(),
            public_func.to_owned(),
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
        header(
            HeaderKind::StartFunction { runs: Vec::new() },
            start_path.to_owned(),
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
    ];

    let mut signatures = FxHashMap::default();
    signatures.insert(
        private_func.to_owned(),
        resolved_free_signature(int_type_id),
    );
    signatures.insert(public_func.to_owned(), resolved_free_signature(int_type_id));

    let table = build_table(
        headers,
        signatures,
        FxHashMap::default(),
        FxHashMap::default(),
        Vec::new(),
        FxHashMap::default(),
        (ReceiverMethodCatalog::default(), &[]),
        &type_environment,
        &trait_environment,
        &string_table,
        &path_fork,
    )
    .expect("imported/private/start exclusion should not fail");

    assert_eq!(
        table.roots.len(),
        1,
        "only the directly-defined active-root public free function must be retained"
    );
    assert_eq!(table.roots[0].path, public_func);
    assert!(matches!(
        &table.roots[0].kind,
        ResolvedPublicTypeRootKind::Function { .. }
    ));
}

#[test]
fn retains_explicitly_selected_receiver_methods_even_before_the_receiver_header() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let trait_environment = TraitEnvironment::new();

    let public_struct = path("public_struct", &mut string_table, &mut path_fork);
    let private_struct = path("private_struct", &mut string_table, &mut path_fork);
    let public_method_path = path("public_struct_method", &mut string_table, &mut path_fork);
    let private_method_path = path("private_struct_method", &mut string_table, &mut path_fork);

    // Register real struct definitions so bound-trait collection resolves the nominal TypeIds.
    let (_, public_struct_type_id) =
        type_environment.register_nominal_custom(CustomTypeDefinition {
            id: NominalTypeId(0),
            path: public_struct,
            fields: Box::new([]),
            generic_parameters: None,
            variants: Box::new([]),
        });
    let (_, private_struct_type_id) =
        type_environment.register_nominal_custom(CustomTypeDefinition {
            id: NominalTypeId(0),
            path: private_struct,
            fields: Box::new([]),
            generic_parameters: None,
            variants: Box::new([]),
        });

    // Method implementations are private headers. The selected method precedes the public
    // receiver header, so the join needs the completed public nominal set.
    let headers = vec![
        header(
            function_kind(),
            public_method_path.to_owned(),
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Private,
            &mut string_table,
            &mut path_fork,
        ),
        header(
            function_kind(),
            private_method_path.to_owned(),
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Private,
            &mut string_table,
            &mut path_fork,
        ),
        header(
            struct_kind(),
            public_struct.to_owned(),
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
        header(
            struct_kind(),
            private_struct.to_owned(),
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Private,
            &mut string_table,
            &mut path_fork,
        ),
    ];

    let public_receiver = ReceiverKey::Custom(public_struct.to_owned());
    let private_receiver = ReceiverKey::Custom(private_struct.to_owned());

    let mut nominal_ids = FxHashMap::default();
    nominal_ids.insert(public_struct.to_owned(), public_struct_type_id);
    nominal_ids.insert(private_struct.to_owned(), private_struct_type_id);

    let mut receiver_catalog = ReceiverMethodCatalog::default();
    let public_entry = receiver_entry(
        public_method_path,
        public_receiver,
        receiver_signature(public_struct_type_id),
        &mut string_table,
        &mut path_fork,
    );
    let private_entry = receiver_entry(
        private_method_path,
        private_receiver,
        receiver_signature(private_struct_type_id),
        &mut string_table,
        &mut path_fork,
    );
    receiver_catalog
        .by_function_path
        .insert(public_method_path, public_entry);
    receiver_catalog
        .by_function_path
        .insert(private_method_path.to_owned(), private_entry);

    let mut struct_fields = FxHashMap::default();
    struct_fields.insert(public_struct.to_owned(), Vec::new());

    let table = build_table(
        headers,
        FxHashMap::default(),
        nominal_ids,
        FxHashMap::default(),
        Vec::new(),
        struct_fields,
        (receiver_catalog, &[public_method_path]),
        &type_environment,
        &trait_environment,
        &string_table,
        &path_fork,
    )
    .expect("receiver filtering should not fail");

    // Receiver methods are not free export bindings, and the private struct is not a public
    // root, so the only retained root is the public struct.
    assert_eq!(
        table.roots.len(),
        1,
        "only the public struct is a retained root"
    );
    assert_eq!(table.roots[0].path, public_struct);
    assert_eq!(
        table.receiver_methods.len(),
        1,
        "only the public receiver method is retained"
    );
    assert_eq!(table.receiver_methods[0].function_path, public_method_path);
    assert!(matches!(
        &table.receiver_methods[0].receiver,
        ReceiverKey::Custom(retained) if *retained == public_struct
    ));
}

#[test]
fn missing_alias_entry_is_internal_error() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let type_environment = TypeEnvironment::new();
    let trait_environment = TraitEnvironment::new();

    let alias_path = path("unretained_alias", &mut string_table, &mut path_fork);
    let alias_header = header(
        alias_kind(),
        alias_path.to_owned(),
        FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
        HeaderExportMode::Public { route: None },
        &mut string_table,
        &mut path_fork,
    );

    let result = build_table(
        vec![alias_header],
        FxHashMap::default(),
        FxHashMap::default(),
        FxHashMap::default(),
        Vec::new(),
        FxHashMap::default(),
        (ReceiverMethodCatalog::default(), &[]),
        &type_environment,
        &trait_environment,
        &string_table,
        &path_fork,
    );

    assert_missing_root_fact(result, "active-root transparent alias", alias_path);
}

#[test]
fn missing_resolved_function_signature_is_internal_error() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let type_environment = TypeEnvironment::new();
    let trait_environment = TraitEnvironment::new();

    let func_path = path("missing_sig_func", &mut string_table, &mut path_fork);
    let headers = vec![header(
        function_kind(),
        func_path.to_owned(),
        FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
        HeaderExportMode::Public { route: None },
        &mut string_table,
        &mut path_fork,
    )];

    let result = build_table(
        headers,
        FxHashMap::default(),
        FxHashMap::default(),
        FxHashMap::default(),
        Vec::new(),
        FxHashMap::default(),
        (ReceiverMethodCatalog::default(), &[]),
        &type_environment,
        &trait_environment,
        &string_table,
        &path_fork,
    );

    assert_missing_root_fact(result, "active-root function signature", func_path);
}

#[test]
fn missing_nominal_type_id_is_internal_error() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let type_environment = TypeEnvironment::new();
    let trait_environment = TraitEnvironment::new();

    let struct_path = path("missing_nominal_struct", &mut string_table, &mut path_fork);
    let headers = vec![header(
        struct_kind(),
        struct_path.to_owned(),
        FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
        HeaderExportMode::Public { route: None },
        &mut string_table,
        &mut path_fork,
    )];

    let result = build_table(
        headers,
        FxHashMap::default(),
        FxHashMap::default(),
        FxHashMap::default(),
        Vec::new(),
        FxHashMap::default(),
        (ReceiverMethodCatalog::default(), &[]),
        &type_environment,
        &trait_environment,
        &string_table,
        &path_fork,
    );

    assert_missing_root_fact(result, "active-root nominal type handle", struct_path);
}

#[test]
fn missing_resolved_constant_is_internal_error() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let type_environment = TypeEnvironment::new();
    let trait_environment = TraitEnvironment::new();

    let const_path = path("missing_const", &mut string_table, &mut path_fork);
    let headers = vec![header(
        constant_kind(),
        const_path.to_owned(),
        FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
        HeaderExportMode::Public { route: None },
        &mut string_table,
        &mut path_fork,
    )];

    let result = build_table(
        headers,
        FxHashMap::default(),
        FxHashMap::default(),
        FxHashMap::default(),
        Vec::new(),
        FxHashMap::default(),
        (ReceiverMethodCatalog::default(), &[]),
        &type_environment,
        &trait_environment,
        &string_table,
        &path_fork,
    );

    assert_missing_root_fact(result, "active-root constant declaration", const_path);
}

#[test]
fn missing_selected_receiver_catalog_entry_is_internal_error() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let trait_environment = TraitEnvironment::new();

    let public_struct = path("public_struct", &mut string_table, &mut path_fork);
    let method_path = path("orphan_method", &mut string_table, &mut path_fork);
    let (_, struct_type_id) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: public_struct,
        fields: Box::new([]),
        generic_parameters: None,
        variants: Box::new([]),
    });
    let headers = vec![
        header(
            struct_kind(),
            public_struct.to_owned(),
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
        header(
            function_kind(),
            method_path.to_owned(),
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Private,
            &mut string_table,
            &mut path_fork,
        ),
    ];

    // A resolved method signature cannot substitute for the selected method's catalogue row.
    let signatures = FxHashMap::from_iter([(
        method_path,
        ResolvedFunctionSignature {
            receiver: Some(ReceiverKey::Custom(public_struct)),
            signature: receiver_signature(struct_type_id),
            evaluation: CallableEvaluation::Runtime,
        },
    )]);
    let result = build_table(
        headers,
        signatures,
        FxHashMap::from_iter([(public_struct, struct_type_id)]),
        FxHashMap::default(),
        Vec::new(),
        FxHashMap::from_iter([(public_struct, Vec::new())]),
        (ReceiverMethodCatalog::default(), &[method_path]),
        &type_environment,
        &trait_environment,
        &string_table,
        &path_fork,
    );

    assert_missing_root_fact(result, "receiver method catalog entry", method_path);
}

#[test]
fn missing_header_for_selected_receiver_catalog_entry_is_internal_error() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let trait_environment = TraitEnvironment::new();

    let public_struct = path("public_struct", &mut string_table, &mut path_fork);
    let method_path = path("orphan_method", &mut string_table, &mut path_fork);
    let (_, struct_type_id) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: public_struct,
        fields: Box::new([]),
        generic_parameters: None,
        variants: Box::new([]),
    });
    let struct_header = header(
        struct_kind(),
        public_struct,
        FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
        HeaderExportMode::Public { route: None },
        &mut string_table,
        &mut path_fork,
    );

    // The catalogue owns the selected method's resolved signature, but there is no header
    // to join the selected path to.
    let mut receiver_catalog = ReceiverMethodCatalog::default();
    let entry = receiver_entry(
        method_path,
        ReceiverKey::Custom(public_struct),
        receiver_signature(struct_type_id),
        &mut string_table,
        &mut path_fork,
    );
    receiver_catalog.by_function_path.insert(method_path, entry);
    let result = build_table(
        vec![struct_header],
        FxHashMap::default(),
        FxHashMap::from_iter([(public_struct, struct_type_id)]),
        FxHashMap::default(),
        Vec::new(),
        FxHashMap::from_iter([(public_struct, Vec::new())]),
        (receiver_catalog, &[method_path]),
        &type_environment,
        &trait_environment,
        &string_table,
        &path_fork,
    );

    assert_eq!(
        internal_root_failure(result).as_ref(),
        "A selected receiver method did not join exactly one module header."
    );
}

// ---------------------------------------------------------------------------
//  Transient trait source fact retention
// ---------------------------------------------------------------------------

fn register_trait_limited_parameter(
    env: &mut TypeEnvironment,
    string_table: &mut StringTable,
    param_name: &str,
    trait_id: TraitId,
) -> GenericParameterListId {
    let parameter = TypeParameterId(0);
    env.register_generic_parameter_list(
        [(parameter, string_table.intern(param_name))].into_iter(),
        &FxHashMap::from_iter([(
            parameter,
            GenericLimit::Trait {
                identity: trait_id,
                direct: false,
            },
        )]),
    )
    .list_id
}

/// Register a source trait definition with the given canonical path so bound projection can
/// resolve its `TraitId` through the `TraitEnvironment`.
fn register_source_trait(
    trait_environment: &mut TraitEnvironment,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    trait_name: &str,
    this_type: TypeId,
) -> TraitId {
    let trait_id = trait_environment.next_trait_id();
    let definition = ResolvedTraitDefinition {
        id: trait_id,
        name: string_table.intern(trait_name),
        canonical_path: path_fork
            .try_intern_portable_path(trait_name, string_table)
            .expect("test path fits"),
        source_file: PathId::ROOT,
        this_type,
        requirements: Vec::new(),
        declaration_span: None,
        visibility: TraitVisibility::Source { exported: true },
    };
    trait_environment.insert(definition);
    trait_id
}

#[test]
fn retains_source_trait_fact_for_generic_struct_bound() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let mut trait_environment = TraitEnvironment::new();
    let int_type_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let source_trait_id = register_source_trait(
        &mut trait_environment,
        &mut string_table,
        &mut path_fork,
        "RENDERABLE",
        int_type_id,
    );

    let list_id = register_trait_limited_parameter(
        &mut type_environment,
        &mut string_table,
        "T",
        source_trait_id,
    );

    let struct_path = path("public_struct", &mut string_table, &mut path_fork);
    let (_, struct_type_id) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: struct_path,
        fields: Box::new([]),
        generic_parameters: Some(list_id),
        variants: Box::new([]),
    });

    let headers = vec![header(
        struct_kind(),
        struct_path.to_owned(),
        FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
        HeaderExportMode::Public { route: None },
        &mut string_table,
        &mut path_fork,
    )];

    let mut nominal_ids = FxHashMap::default();
    nominal_ids.insert(struct_path.to_owned(), struct_type_id);

    let mut struct_fields = FxHashMap::default();
    struct_fields.insert(struct_path.to_owned(), Vec::new());

    let table = build_table(
        headers,
        FxHashMap::default(),
        nominal_ids,
        FxHashMap::default(),
        Vec::new(),
        struct_fields,
        (ReceiverMethodCatalog::default(), &[]),
        &type_environment,
        &trait_environment,
        &string_table,
        &path_fork,
    )
    .expect("a generic struct with a source trait bound should retain its root and facts");

    let source_path = path_fork
        .try_intern_portable_path("RENDERABLE", &mut string_table)
        .expect("test path fits");
    assert_eq!(
        table.trait_source_facts.get(&source_trait_id),
        Some(&ResolvedTraitSourceFact::Source(source_path)),
        "a referenced source trait bound must be retained as a Source fact with its canonical path"
    );
}

#[test]
fn retains_core_trait_fact_for_generic_struct_bound() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let mut trait_environment = TraitEnvironment::new();

    let displayable_trait_id =
        trait_environment.register_core_displayable(&mut type_environment, &mut string_table);

    let list_id = register_trait_limited_parameter(
        &mut type_environment,
        &mut string_table,
        "T",
        displayable_trait_id,
    );

    let struct_path = path("public_struct", &mut string_table, &mut path_fork);
    let (_, struct_type_id) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: struct_path,
        fields: Box::new([]),
        generic_parameters: Some(list_id),
        variants: Box::new([]),
    });

    let headers = vec![header(
        struct_kind(),
        struct_path.to_owned(),
        FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
        HeaderExportMode::Public { route: None },
        &mut string_table,
        &mut path_fork,
    )];

    let mut nominal_ids = FxHashMap::default();
    nominal_ids.insert(struct_path.to_owned(), struct_type_id);

    let mut struct_fields = FxHashMap::default();
    struct_fields.insert(struct_path.to_owned(), Vec::new());

    let table = build_table(
        headers,
        FxHashMap::default(),
        nominal_ids,
        FxHashMap::default(),
        Vec::new(),
        struct_fields,
        (ReceiverMethodCatalog::default(), &[]),
        &type_environment,
        &trait_environment,
        &string_table,
        &path_fork,
    )
    .expect("a generic struct with a core trait bound should retain its root and facts");

    assert_eq!(
        table.trait_source_facts.get(&displayable_trait_id),
        Some(&ResolvedTraitSourceFact::Core(CoreTraitKind::Displayable)),
        "a referenced core trait bound must be retained as a Core fact with its kind"
    );
}

#[test]
fn missing_trait_definition_for_bound_is_infrastructure_failure() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let trait_environment = TraitEnvironment::new();

    // A TraitId that is neither core nor source: no definition and no classification.
    let unknown_trait_id = TraitId(99);

    let list_id = register_trait_limited_parameter(
        &mut type_environment,
        &mut string_table,
        "T",
        unknown_trait_id,
    );

    let struct_path = path("public_struct", &mut string_table, &mut path_fork);
    let (_, struct_type_id) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: struct_path,
        fields: Box::new([]),
        generic_parameters: Some(list_id),
        variants: Box::new([]),
    });

    let headers = vec![header(
        struct_kind(),
        struct_path.to_owned(),
        FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
        HeaderExportMode::Public { route: None },
        &mut string_table,
        &mut path_fork,
    )];

    let mut nominal_ids = FxHashMap::default();
    nominal_ids.insert(struct_path.to_owned(), struct_type_id);

    let result = build_table(
        headers,
        FxHashMap::default(),
        nominal_ids,
        FxHashMap::default(),
        Vec::new(),
        FxHashMap::from_iter([(struct_path, Vec::new())]),
        (ReceiverMethodCatalog::default(), &[]),
        &type_environment,
        &trait_environment,
        &string_table,
        &path_fork,
    );

    let message = internal_root_failure(result);
    assert!(
        message.contains(&format!(
            "TraitId({}) has no resolved trait definition and is not a core trait",
            unknown_trait_id.0,
        )),
        "unexpected root-table failure: {message}"
    );
}

#[test]
fn missing_resolved_struct_fields_is_internal_error() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let trait_environment = TraitEnvironment::new();

    let struct_path = path("public_struct", &mut string_table, &mut path_fork);

    let (_, struct_type_id) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: struct_path,
        fields: Box::new([]),
        generic_parameters: None,
        variants: Box::new([]),
    });

    let headers = vec![header(
        struct_kind(),
        struct_path.to_owned(),
        FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
        HeaderExportMode::Public { route: None },
        &mut string_table,
        &mut path_fork,
    )];

    let mut nominal_ids = FxHashMap::default();
    nominal_ids.insert(struct_path.to_owned(), struct_type_id);

    // Omit the struct from resolved_struct_fields_by_path so the root-table builder
    // rejects it instead of silently producing a root with no retained declarations.
    let result = build_table(
        headers,
        FxHashMap::default(),
        nominal_ids,
        FxHashMap::default(),
        Vec::new(),
        FxHashMap::default(),
        (ReceiverMethodCatalog::default(), &[]),
        &type_environment,
        &trait_environment,
        &string_table,
        &path_fork,
    );

    assert_missing_root_fact(result, "struct field declarations", struct_path);
}
