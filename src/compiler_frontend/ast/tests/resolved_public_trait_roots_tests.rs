//! Focused unit tests for the transient AST-owned resolved public trait-root producer.
//!
//! WHAT: validates that `build_resolved_public_trait_roots` admits only directly-defined
//! active-root public source traits in deterministic sorted-header order, retains their
//! owning `this_type` and ordered requirement facts, and excludes private traits,
//! non-active-root/imported traits and compiler-owned core traits.
//! WHY: the trait-root vector is a hidden side-table consumed immediately before HIR lowering
//! by the public-interface draft projection; integration output cannot expose its contents
//! or ordering.

use super::environment::resolved_public_trait_roots::build_resolved_public_trait_roots;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::headers::parse_file_headers::{
    FileRole, Header, HeaderExportMode, HeaderKind,
};
use crate::compiler_frontend::semantic_identity::ModuleRootRole;
use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::{TokenIndex, TokenRange};
use crate::compiler_frontend::traits::definitions::{ResolvedTraitDefinition, TraitVisibility};
use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::traits::syntax::TraitDeclarationSyntax;

fn active_root_file_id(headers: &[Header]) -> SourceId {
    headers
        .iter()
        .find(|header| header.file_role.is_active_module_root())
        .map(|header| header.tokens.source())
        .unwrap_or(SourceId::COMPILATION_ROOT)
}

fn root_span() -> SourceSpan {
    SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start())
}

fn trait_header(
    name: &str,
    file_role: FileRole,
    export_mode: HeaderExportMode,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Header {
    let declaration_path = path_fork
        .try_intern_portable_path(name, string_table)
        .expect("test path fits");
    let token_index = TokenIndex::from_raw(0);
    Header {
        kind: HeaderKind::Trait {
            declaration: TraitDeclarationSyntax {
                constraints: Default::default(),
                name: string_table.intern(name),
                name_span: root_span(),
                source_order: 0,
                requirements: Vec::new(),
                span: root_span(),
            },
        },
        file_role,
        export_mode,
        local_ordering_hints: std::collections::HashSet::new(),
        name_span: Some(root_span()),
        source_directives: Vec::new(),
        synthetic_content_payload: None,
        tokens: TokenRange::new(SourceId::COMPILATION_ROOT, token_index, token_index)
            .expect("equal token indexes always form a valid range"),
        declaration_path,
        token_sequence: None,
        capacity_references: Vec::new(),
    }
}

fn function_header(
    name: &str,
    file_role: FileRole,
    export_mode: HeaderExportMode,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Header {
    let declaration_path = path_fork
        .try_intern_portable_path(name, string_table)
        .expect("test path fits");
    let token_index = TokenIndex::from_raw(0);
    Header {
        kind: HeaderKind::Function {
            generic_parameters: Default::default(),
            signature: Default::default(),
        },
        file_role,
        export_mode,
        local_ordering_hints: std::collections::HashSet::new(),
        name_span: Some(root_span()),
        source_directives: Vec::new(),
        synthetic_content_payload: None,
        tokens: TokenRange::new(SourceId::COMPILATION_ROOT, token_index, token_index)
            .expect("equal token indexes always form a valid range"),
        declaration_path,
        token_sequence: None,
        capacity_references: Vec::new(),
    }
}

fn this_type(env: &mut TypeEnvironment, string_table: &mut StringTable) -> TypeId {
    env.register_synthetic_generic_parameter(string_table.intern("This"))
}

fn register_source_trait(
    trait_environment: &mut TraitEnvironment,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    trait_name: &str,
    this_type: TypeId,
) -> crate::compiler_frontend::traits::ids::TraitId {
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
fn retains_directly_authored_active_root_public_source_traits_in_order() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let mut trait_environment = TraitEnvironment::new();

    let this_id = this_type(&mut type_environment, &mut string_table);
    register_source_trait(
        &mut trait_environment,
        &mut string_table,
        &mut path_fork,
        "Alpha",
        this_id,
    );
    register_source_trait(
        &mut trait_environment,
        &mut string_table,
        &mut path_fork,
        "Beta",
        this_id,
    );

    let headers = vec![
        trait_header(
            "Alpha",
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
        trait_header(
            "Beta",
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
    ];

    let trait_roots = build_resolved_public_trait_roots(
        &headers,
        &Default::default(),
        active_root_file_id(&headers),
        &trait_environment,
        &string_table,
    )
    .expect("two public active-root traits should produce two roots");

    assert_eq!(trait_roots.len(), 2);
    assert_eq!(
        path_fork
            .component(trait_roots[0].canonical_path)
            .map(|id| string_table.resolve(id)),
        Some("Alpha")
    );
    assert_eq!(
        path_fork
            .component(trait_roots[1].canonical_path)
            .map(|id| string_table.resolve(id)),
        Some("Beta")
    );
    assert_eq!(trait_roots[0].this_type, this_id);
    assert_eq!(trait_roots[1].this_type, this_id);
}

#[test]
fn excludes_private_traits() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let mut trait_environment = TraitEnvironment::new();

    let this_id = this_type(&mut type_environment, &mut string_table);
    register_source_trait(
        &mut trait_environment,
        &mut string_table,
        &mut path_fork,
        "Public",
        this_id,
    );
    register_source_trait(
        &mut trait_environment,
        &mut string_table,
        &mut path_fork,
        "Private",
        this_id,
    );

    let headers = vec![
        trait_header(
            "Public",
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
        trait_header(
            "Private",
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Private,
            &mut string_table,
            &mut path_fork,
        ),
    ];

    let trait_roots = build_resolved_public_trait_roots(
        &headers,
        &Default::default(),
        active_root_file_id(&headers),
        &trait_environment,
        &string_table,
    )
    .expect("private traits are excluded, not errors");

    assert_eq!(trait_roots.len(), 1);
    assert_eq!(
        path_fork
            .component(trait_roots[0].canonical_path)
            .map(|id| string_table.resolve(id)),
        Some("Public")
    );
}

#[test]
fn excludes_imported_and_non_active_root_traits() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let mut trait_environment = TraitEnvironment::new();

    let this_id = this_type(&mut type_environment, &mut string_table);
    register_source_trait(
        &mut trait_environment,
        &mut string_table,
        &mut path_fork,
        "Local",
        this_id,
    );
    register_source_trait(
        &mut trait_environment,
        &mut string_table,
        &mut path_fork,
        "Imported",
        this_id,
    );

    let headers = vec![
        trait_header(
            "Local",
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
        trait_header(
            "Imported",
            FileRole::Normal,
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
    ];

    let trait_roots = build_resolved_public_trait_roots(
        &headers,
        &Default::default(),
        active_root_file_id(&headers),
        &trait_environment,
        &string_table,
    )
    .expect("imported traits are excluded, not errors");

    assert_eq!(trait_roots.len(), 1);
    assert_eq!(
        path_fork
            .component(trait_roots[0].canonical_path)
            .map(|id| string_table.resolve(id)),
        Some("Local")
    );
}

#[test]
fn rejects_source_trait_header_resolving_to_compiler_owned_core_trait() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let mut trait_environment = TraitEnvironment::new();

    // Register a core trait (Displayable) so it exists in the environment.
    let _displayable_id =
        trait_environment.register_core_displayable(&mut type_environment, &mut string_table);

    // Core traits cannot be authored as source declarations. This synthetic source header
    // deliberately resolves to the registered core definition to exercise that invariant.
    let mut headers = vec![trait_header(
        "DISPLAYABLE",
        FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
        HeaderExportMode::Public { route: None },
        &mut string_table,
        &mut path_fork,
    )];
    // Core definitions use the root path as their canonical path, so point this synthetic
    // header at the same production-owned declaration path after constructing its source
    // metadata through the caller-owned fork.
    headers[0].declaration_path = PathId::ROOT;

    let result = build_resolved_public_trait_roots(
        &headers,
        &Default::default(),
        active_root_file_id(&headers),
        &trait_environment,
        &string_table,
    );

    let error = result.expect_err("a source header must not project a compiler-owned core trait");
    assert!(
        error
            .message
            .contains("resolved to a compiler-owned core trait")
    );
}

#[test]
fn excludes_non_trait_declarations() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let mut trait_environment = TraitEnvironment::new();

    let this_id = this_type(&mut type_environment, &mut string_table);
    register_source_trait(
        &mut trait_environment,
        &mut string_table,
        &mut path_fork,
        "Shape",
        this_id,
    );

    let headers = vec![
        function_header(
            "render",
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
        trait_header(
            "Shape",
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
    ];

    let trait_roots = build_resolved_public_trait_roots(
        &headers,
        &Default::default(),
        active_root_file_id(&headers),
        &trait_environment,
        &string_table,
    )
    .expect("non-trait headers are skipped");

    assert_eq!(trait_roots.len(), 1);
    assert_eq!(
        path_fork
            .component(trait_roots[0].canonical_path)
            .map(|id| string_table.resolve(id)),
        Some("Shape")
    );
}

#[test]
fn missing_trait_definition_is_infrastructure_failure() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let trait_environment = TraitEnvironment::new();

    let headers = vec![trait_header(
        "Orphan",
        FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
        HeaderExportMode::Public { route: None },
        &mut string_table,
        &mut path_fork,
    )];

    let result = build_resolved_public_trait_roots(
        &headers,
        &Default::default(),
        active_root_file_id(&headers),
        &trait_environment,
        &string_table,
    );

    assert!(
        matches!(result, Err(InfrastructureFailure { .. })),
        "a public trait header with no registered definition must be an InfrastructureFailure"
    );
}

/// Register two public source traits and record a public incompatibility relation between
/// them, returning the two trait ids.
fn register_two_public_traits(
    trait_environment: &mut TraitEnvironment,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    this_type: TypeId,
) -> (
    crate::compiler_frontend::traits::ids::TraitId,
    crate::compiler_frontend::traits::ids::TraitId,
) {
    let alpha_id = register_source_trait(
        trait_environment,
        string_table,
        path_fork,
        "Alpha",
        this_type,
    );
    let beta_id = register_source_trait(
        trait_environment,
        string_table,
        path_fork,
        "Beta",
        this_type,
    );
    trait_environment.record_public_incompatible_traits(alpha_id, beta_id);
    (alpha_id, beta_id)
}

#[test]
fn retains_public_incompatibilities_symmetrically_for_direct_public_traits() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let mut trait_environment = TraitEnvironment::new();

    let this_id = this_type(&mut type_environment, &mut string_table);
    let (alpha_id, beta_id) = register_two_public_traits(
        &mut trait_environment,
        &mut string_table,
        &mut path_fork,
        this_id,
    );

    let headers = vec![
        trait_header(
            "Alpha",
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
        trait_header(
            "Beta",
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
    ];

    let trait_roots = build_resolved_public_trait_roots(
        &headers,
        &Default::default(),
        active_root_file_id(&headers),
        &trait_environment,
        &string_table,
    )
    .expect("two public traits with a public incompatibility produce two roots");

    assert_eq!(trait_roots.len(), 2);

    // The relation is symmetric: each direct public trait carries the other side, regardless
    // of which side authored the public relation. The order is the deterministic authored
    // source order recorded by the trait environment.
    assert_eq!(
        path_fork
            .component(trait_roots[0].canonical_path)
            .map(|id| string_table.resolve(id)),
        Some("Alpha")
    );
    assert_eq!(trait_roots[0].incompatible_trait_ids, vec![beta_id]);

    assert_eq!(
        path_fork
            .component(trait_roots[1].canonical_path)
            .map(|id| string_table.resolve(id)),
        Some("Beta")
    );
    assert_eq!(trait_roots[1].incompatible_trait_ids, vec![alpha_id]);
}

#[test]
fn private_incompatibility_relation_is_absent_from_trait_roots() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let mut trait_environment = TraitEnvironment::new();

    let this_id = this_type(&mut type_environment, &mut string_table);
    let alpha_id = register_source_trait(
        &mut trait_environment,
        &mut string_table,
        &mut path_fork,
        "Alpha",
        this_id,
    );
    let beta_id = register_source_trait(
        &mut trait_environment,
        &mut string_table,
        &mut path_fork,
        "Beta",
        this_id,
    );

    // A private relation is recorded in the conformance-validation store only, never in the
    // public store, so it must not enter the direct public trait records.
    trait_environment.record_incompatible_traits(alpha_id, beta_id);

    let headers = vec![
        trait_header(
            "Alpha",
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
        trait_header(
            "Beta",
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
            HeaderExportMode::Public { route: None },
            &mut string_table,
            &mut path_fork,
        ),
    ];

    let trait_roots = build_resolved_public_trait_roots(
        &headers,
        &Default::default(),
        active_root_file_id(&headers),
        &trait_environment,
        &string_table,
    )
    .expect("private relations are excluded from trait roots, not errors");

    assert_eq!(trait_roots.len(), 2);
    assert!(
        trait_roots[0].incompatible_trait_ids.is_empty(),
        "Alpha must not carry a private incompatibility"
    );
    assert!(
        trait_roots[1].incompatible_trait_ids.is_empty(),
        "Beta must not carry a private incompatibility"
    );

    // The private relation is still present for conformance validation.
    assert!(
        trait_environment.traits_are_incompatible(alpha_id, beta_id),
        "the private relation must remain in the conformance-validation store"
    );
}
