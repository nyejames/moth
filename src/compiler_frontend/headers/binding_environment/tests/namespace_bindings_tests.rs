//! Tests for namespace-record construction in the header binding environment.
//!
//! WHAT: covers recursive external package records and source receiver-method filtering.
//! WHY: AST must consume namespace visibility without rebuilding dependency surfaces, so this
//! header-stage data shape needs direct coverage.

use super::*;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceResolutions;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalCoreTraitIdentity, CanonicalEvidenceIdentity, CanonicalTraitIdentity,
    CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::{
    families::{
        generics_traits_api::{InvalidReceiverDeclarationView, TraitNameUsedAsTypeView},
        imports::{
            DuplicateImportSurfaceMemberView, ExplicitMothExtensionView, ImportNameCollisionView,
            NotExportedByPublicSurfaceView,
        },
        names_declarations::ReservedNameCollisionView,
        names_declarations::TypeUsedAsValueView,
    },
    foreign::SiteRef,
    labels::DurableLabelMessage,
    test_support::{CompactDiagnosticBagForTest, compact_bag_for_test},
    view::DiagnosticView,
};
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, ReservedNameOwner};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::external_packages::external_returns;
use crate::compiler_frontend::external_packages::{
    ExternalAbiType, ExternalConstantDef, ExternalConstantId, ExternalConstantValue,
    ExternalFunctionDef, ExternalFunctionId, ExternalFunctionLowerings, ExternalNumericContract,
    ExternalPackageRegistry, ExternalReturnAlias, ExternalSuspension, ExternalSymbolId,
    ExternalSymbolPath, ExternalTypeDef, ExternalTypeId, external_success_returns,
};
use crate::compiler_frontend::folded_value::{OwnedFoldedString, PublicFoldedValue};
use crate::compiler_frontend::headers::binding_environment::{
    BindingEnvironmentInput, ExternalPackageSymbolLookup, ExternalPackageSymbolResolutionInput,
    VisibleNameBinding, VisibleNameRegistry, prepare_binding_environment,
    resolve_external_package_symbol,
};
use crate::compiler_frontend::headers::dependency_clause_syntax::{
    DependencyAlias, RetainedDependencyPath,
};
use crate::compiler_frontend::headers::module_symbols::{
    ModuleRootBoundary, ModuleSymbols, PublicExportEntry, PublicExportTarget,
};
use crate::compiler_frontend::headers::parse_file_headers::FileRole;
use crate::compiler_frontend::headers::parse_file_headers::HeaderPreparationFailure;
use crate::compiler_frontend::headers::qualified_references::{
    HeaderExpressionDemand, QualifiedReferenceOccurrence,
};
use crate::compiler_frontend::headers::types::{
    DependencyBindingSyntax, DependencySelection, DependencySelectionRange, HeaderExportMode,
    RetainedDependencyClause,
};
use crate::compiler_frontend::public_call_summary::typed::{
    TypedCallAllocationFacts,
    lane::{Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{
    FunctionReturnAliasSummary, PublicCallSummary,
};
use crate::compiler_frontend::public_interface::{
    ConcreteCallSummaryRecord, ProviderDependencyKind, PublicAliasSemantics, PublicBindingExport,
    PublicCallableReturnContract, PublicConstantSemantics, PublicCustomSemantics,
    PublicDeclarationRecord, PublicDeclarationSemantics, PublicEvidenceOwnership,
    PublicEvidenceRecord, PublicReceiverMethodCategory, PublicReceiverMethodSemantics,
    PublicSemanticInterface, PublicTraitSemantics, SourceProviderDependency,
    SourceProviderDependencySet,
};
use crate::compiler_frontend::semantic_identity::{
    ExportBinding, ModuleRootRole, OriginConstantId, OriginDeclarationId, OriginFunctionId,
    OriginTraitId, OriginTypeCategory, OriginTypeId, PublicExportRoute, StableModuleOriginIdentity,
    StablePackageIdentity,
};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, LocalSpan, SourceDatabase, SourceId, SourceSpan,
};
use crate::compiler_frontend::symbols::identity::{DependencySelectionId, DependencyShellId};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use rustc_hash::{FxHashMap, FxHashSet};

fn intern_path(
    components: &[&str],
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PathId {
    path_fork
        .try_intern_components(
            &components
                .iter()
                .map(|component| string_table.intern(component))
                .collect::<Vec<_>>(),
        )
        .expect("test path fits")
}

fn location_for(_path_components: &[&str], _string_table: &mut StringTable) -> SourceSpan {
    SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start())
}

fn empty_void_function(name: &str) -> ExternalFunctionDef {
    ExternalFunctionDef {
        name: name.to_owned(),
        parameters: Vec::new(),
        return_contract: external_returns(
            external_success_returns(ExternalAbiType::Void, ExternalReturnAlias::Fresh),
            None,
        ),
        const_eval: None,
        numeric_contract: ExternalNumericContract::Unknown,
        suspension: ExternalSuspension::Unknown,
        lowerings: ExternalFunctionLowerings::default(),
    }
}

fn test_dependency(header_path: PathId) -> RetainedDependencyClause {
    let provider = RetainedDependencyPath {
        span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
        path: header_path,
        path_syntax: crate::compiler_frontend::paths::path_syntax::PathSyntaxId::NONE,
        target: crate::compiler_frontend::headers::dependency_target::DependencyTargetKind::Source,
        provider_target: None,
        local_source_id: None,
        dependency_shell_id: DependencyShellId::new(SourceId::COMPILATION_ROOT, 0),
    };
    RetainedDependencyClause {
        dependency: provider.clone(),
        binding: DependencyBindingSyntax::Namespace { alias: None },
        export_mode: HeaderExportMode::Private,
    }
}

fn set_namespace_alias(
    dependency: &mut RetainedDependencyClause,
    alias: &str,
    string_table: &mut StringTable,
) {
    dependency.binding = DependencyBindingSyntax::Namespace {
        alias: Some(DependencyAlias {
            span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
            name: string_table.intern(alias),
        }),
    };
}

fn add_selection(
    dependency: &mut RetainedDependencyClause,
    selection_store: &mut Vec<DependencySelection>,
    source_name: &str,
    local_alias: Option<&str>,
    string_table: &mut StringTable,
) {
    let selection_start = dependency
        .binding
        .selection_range()
        .map_or(selection_store.len(), |range| range.start as usize);
    let local_alias = local_alias.map(|alias| DependencyAlias {
        span: SourceSpan::new(
            SourceId::COMPILATION_ROOT,
            LocalSpan::exact(
                (source_name.len() + 4) as u32,
                alias.len() as u32,
                &mut ExtendedSpanBuilder::new(),
            )
            .expect("selection alias fits inline"),
        ),
        name: string_table.intern(alias),
    });
    selection_store.push(DependencySelection {
        source_span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
        source_name: string_table.intern(source_name),
        local_alias,
    });
    dependency.binding = DependencyBindingSyntax::DirectSelections {
        range: DependencySelectionRange::new(selection_start, selection_store.len()),
    };
}

fn assert_duplicate_dependency_surface_member(error: DiagnosticDraft) {
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(error), None);
    let diagnostic = diagnostics
        .first()
        .expect("expected one duplicate dependency diagnostic");
    assert!(
        diagnostic
            .family_view::<DuplicateImportSurfaceMemberView>()
            .is_some(),
        "expected duplicate dependency surface member diagnostic, got {}",
        diagnostic.descriptor().code
    );
}

fn assert_keyword_shadow_dependency_diagnostic(
    diagnostics: &CompactDiagnosticBagForTest,
    expected_name: StringId,
    expected_span: &SourceSpan,
) {
    assert_eq!(
        diagnostics.len(),
        1,
        "keyword-shadow validation should stop dependency registration before any other diagnostic"
    );
    let diagnostic = diagnostics
        .first()
        .expect("one compact diagnostic was asserted");
    let facts = diagnostic
        .family_view::<ReservedNameCollisionView>()
        .expect("expected the canonical keyword-shadow diagnostic family");
    assert_eq!(facts.name, expected_name);
    assert_eq!(facts.reserved_by, ReservedNameOwner::Keyword);
    assert_eq!(
        primary_span(diagnostic),
        Some(*expected_span),
        "keyword-shadow diagnostics must point at the dependency-created local name"
    );
}

fn primary_span(diagnostic: DiagnosticView<'_>) -> Option<SourceSpan> {
    match diagnostic.primary_site() {
        SiteRef::Absent => None,
        SiteRef::Local(span) | SiteRef::Foreign { span, .. } => Some(span),
    }
}

fn failure_diagnostics(failure: HeaderPreparationFailure) -> CompactDiagnosticBagForTest {
    let bag = match failure {
        HeaderPreparationFailure::Diagnosed(diagnostics) => diagnostics,
        HeaderPreparationFailure::Infrastructure(_) => DiagnosticBag::new(),
    };
    compact_bag_for_test(bag, None)
}

fn primary_infrastructure_error(
    failure: &HeaderPreparationFailure,
) -> Option<&InfrastructureFailure> {
    match failure {
        HeaderPreparationFailure::Infrastructure(errors) => errors.iter().next(),
        HeaderPreparationFailure::Diagnosed(_) => None,
    }
}

fn register_keyword_test_package(
    registry: &mut ExternalPackageRegistry,
    package_path: &str,
    symbol_name: &str,
) {
    let package_id = registry
        .register_package(package_path, crate::builder_surface::PackageOrigin::Builder)
        .expect("keyword-shadow test package should register");
    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_single(symbol_name),
            ExternalFunctionId::Synthetic(8_001),
            empty_void_function(symbol_name),
        )
        .expect("keyword-shadow test symbol should register");
}

#[test]
fn namespace_dependency_default_rejects_keyword_shadow_name_variants() {
    for name in ["config", "Config", "CONFIG", "_config", "_Config"] {
        let mut registry = ExternalPackageRegistry::new();
        let provider_name = format!("{name}.js");
        register_keyword_test_package(
            &mut registry,
            &format!("@builder/test/{provider_name}"),
            "member",
        );

        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
        let dependency_path = intern_path(
            &["builder", "test", &provider_name],
            &mut string_table,
            &mut path_fork,
        );
        let dependency = test_dependency(dependency_path);
        let expected_name = string_table.intern(name);
        let expected_span = dependency.dependency.span;

        let mut module_symbols = ModuleSymbols::empty();
        module_symbols.module_file_paths.insert(source_file);
        module_symbols
            .file_dependency_clauses_by_source
            .insert(source_file, vec![dependency]);

        let error = prepare_binding_environment(BindingEnvironmentInput {
            module_symbols: &module_symbols,
            external_package_registry: &registry,
            external_imports: ExternalImportSourceResolutions::default(),
            source_provider_dependencies: &Default::default(),
            source_files: &SourceDatabase::empty(),
            string_table: &mut string_table,
            path_fork: &mut path_fork,
        })
        .expect_err("namespace names that shadow config must be rejected");

        assert_keyword_shadow_dependency_diagnostic(
            &failure_diagnostics(error),
            expected_name,
            &expected_span,
        );
    }
}

#[test]
fn namespace_dependency_alias_rejects_keyword_shadow_name_variants() {
    for alias in ["config", "Config", "CONFIG", "_config", "_Config"] {
        let mut registry = ExternalPackageRegistry::new();
        register_keyword_test_package(&mut registry, "@builder/test/namespace_alias", "member");

        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
        let dependency_path = intern_path(
            &["builder", "test", "namespace_alias"],
            &mut string_table,
            &mut path_fork,
        );
        let mut dependency = test_dependency(dependency_path);
        set_namespace_alias(&mut dependency, alias, &mut string_table);
        let expected_name = string_table.intern(alias);
        let expected_span = dependency
            .namespace_binding_span()
            .copied()
            .expect("namespace alias should have a binding span");

        let mut module_symbols = ModuleSymbols::empty();
        module_symbols.module_file_paths.insert(source_file);
        module_symbols
            .file_dependency_clauses_by_source
            .insert(source_file, vec![dependency]);

        let error = prepare_binding_environment(BindingEnvironmentInput {
            module_symbols: &module_symbols,
            external_package_registry: &registry,
            external_imports: ExternalImportSourceResolutions::default(),
            source_provider_dependencies: &Default::default(),
            source_files: &SourceDatabase::empty(),
            string_table: &mut string_table,
            path_fork: &mut path_fork,
        })
        .expect_err("namespace aliases that shadow config must be rejected");

        assert_keyword_shadow_dependency_diagnostic(
            &failure_diagnostics(error),
            expected_name,
            &expected_span,
        );
    }
}

#[test]
fn binding_registry_protects_exact_compiler_owned_names() {
    let mut string_table = StringTable::new();
    let mut registry = VisibleNameRegistry::new();
    let mut spans = ExtendedSpanBuilder::new();

    for (spelling, owner) in [
        ("String", ReservedNameOwner::PredefinedTypeAlias),
        ("CASTABLE_TO_STRING", ReservedNameOwner::CoreTrait),
        ("NOT_FAIL", ReservedNameOwner::ExecutionConstraint),
        ("NOT_USE_FAST_MATH", ReservedNameOwner::ExecutionConstraint),
        ("NOT_SUSPEND", ReservedNameOwner::ExecutionConstraint),
    ] {
        let span = SourceSpan::new(
            SourceId::COMPILATION_ROOT,
            LocalSpan::exact(23, spelling.len() as u32, &mut spans).expect("test span fits"),
        );
        let name = string_table.intern(spelling);
        let error = registry
            .register(
                name,
                VisibleNameBinding::TypeAlias {
                    canonical_path: PathId::ROOT,
                },
                Some(span),
                &string_table,
            )
            .expect_err("a user binding cannot claim a compiler-owned spelling");
        let diagnostics = compact_bag_for_test(DiagnosticBag::from(error), None);
        let diagnostic = diagnostics
            .first()
            .expect("expected one collision diagnostic");
        let facts = diagnostic
            .family_view::<ReservedNameCollisionView>()
            .expect("expected the reserved-name diagnostic family");
        assert_eq!(facts.name, name);
        assert_eq!(facts.reserved_by, owner);
        assert_eq!(primary_span(diagnostic), Some(span));
    }

    for spelling in ["string", "_string", "not_fail", "NotFail", "_NOT_FAIL"] {
        let name = string_table.intern(spelling);
        registry
            .register(
                name,
                VisibleNameBinding::SameFileDeclaration {
                    declaration_path: PathId::ROOT,
                },
                None,
                &string_table,
            )
            .expect("compiler-owned names do not reserve other spellings");
    }
}

#[test]
fn namespace_dependency_alias_collision_retains_exact_alias_span() {
    let mut registry = ExternalPackageRegistry::new();
    register_keyword_test_package(
        &mut registry,
        "@builder/test/namespace_alias_collision",
        "member",
    );

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    let dependency_path = intern_path(
        &["builder", "test", "namespace_alias_collision"],
        &mut string_table,
        &mut path_fork,
    );
    let mut dependency = test_dependency(dependency_path);
    set_namespace_alias(&mut dependency, "existing", &mut string_table);
    let mut span_builder = ExtendedSpanBuilder::new();
    let alias_span = SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::exact(23, 8, &mut span_builder)
            .expect("focused namespace alias span should fit the inline representation"),
    );
    if let DependencyBindingSyntax::Namespace { alias: Some(alias) } = &mut dependency.binding {
        alias.span = alias_span;
    }
    let expected_span = dependency
        .namespace_binding_span()
        .copied()
        .expect("namespace alias should have a binding span");

    let declaration_path = intern_path(&["src", "existing"], &mut string_table, &mut path_fork);
    let mut declared_paths = FxHashSet::default();
    declared_paths.insert(declaration_path);
    let declaration_span = LocalSpan::exact(5, 8, &mut span_builder)
        .expect("focused declaration span should fit the inline representation");
    let expected_previous_span = SourceSpan::new(SourceId::COMPILATION_ROOT, declaration_span);

    let mut module_symbols = ModuleSymbols::empty();
    module_symbols.module_file_paths.insert(source_file);
    module_symbols
        .declaration_spans_by_symbol_path
        .insert(declaration_path, expected_previous_span);
    module_symbols
        .declared_paths_by_file
        .insert(source_file, declared_paths);
    module_symbols
        .file_dependency_clauses_by_source
        .insert(source_file, vec![dependency]);

    let error = prepare_binding_environment(BindingEnvironmentInput {
        module_symbols: &module_symbols,
        external_package_registry: &registry,
        external_imports: ExternalImportSourceResolutions::default(),
        source_provider_dependencies: &Default::default(),
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
    })
    .expect_err("namespace alias should collide with the same-file declaration");

    let diagnostics = failure_diagnostics(error);
    let diagnostic = diagnostics
        .first()
        .expect("expected one collision diagnostic");
    assert!(
        diagnostic
            .family_view::<ImportNameCollisionView>()
            .is_some(),
        "expected a dependency binding name collision"
    );
    assert_eq!(primary_span(diagnostic), Some(expected_span));
    let previous_span = diagnostic
        .durable_labels()
        .find(|label| matches!(label.message, DurableLabelMessage::PreviousDeclaration))
        .and_then(|label| match label.site {
            SiteRef::Absent => None,
            SiteRef::Local(span) | SiteRef::Foreign { span, .. } => Some(span),
        })
        .expect("collision should retain the previous declaration label");
    assert_eq!(previous_span, expected_previous_span);
}

#[test]
fn explicit_moth_extension_diagnostic_retains_dependency_path_span() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    let dependency_path = intern_path(&["helper.moth"], &mut string_table, &mut path_fork);
    let mut dependency = test_dependency(dependency_path);
    let mut span_builder = ExtendedSpanBuilder::new();
    let dependency_span = SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::exact(17, 11, &mut span_builder)
            .expect("focused dependency span should fit the inline representation"),
    );
    dependency.dependency.span = dependency_span;
    let expected_span = dependency.dependency.span;

    let mut module_symbols = ModuleSymbols::empty();
    module_symbols.module_file_paths.insert(source_file);
    module_symbols
        .file_dependency_clauses_by_source
        .insert(source_file, vec![dependency]);

    let error = prepare_binding_environment(BindingEnvironmentInput {
        module_symbols: &module_symbols,
        external_package_registry: &ExternalPackageRegistry::new(),
        external_imports: ExternalImportSourceResolutions::default(),
        source_provider_dependencies: &Default::default(),
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
    })
    .expect_err("explicit .moth dependency should be rejected during binding");

    let diagnostics = failure_diagnostics(error);
    let diagnostic = diagnostics
        .first()
        .expect("expected one extension diagnostic");
    assert!(
        diagnostic
            .family_view::<ExplicitMothExtensionView>()
            .is_some(),
        "expected the explicit .moth extension diagnostic"
    );
    assert_eq!(primary_span(diagnostic), Some(expected_span));
}

#[test]
fn selected_dependency_unaliased_name_rejects_keyword_shadow_variants() {
    for (index, source_name) in ["config", "Config", "CONFIG", "_config", "_Config"]
        .into_iter()
        .enumerate()
    {
        let mut registry = ExternalPackageRegistry::new();
        let package_path = format!("@builder/test/selected_unaliased_{index}");
        register_keyword_test_package(&mut registry, &package_path, source_name);

        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
        let dependency_path = intern_path(
            &["builder", "test", &format!("selected_unaliased_{index}")],
            &mut string_table,
            &mut path_fork,
        );
        let mut dependency = test_dependency(dependency_path);
        let mut selection_store = Vec::new();
        add_selection(
            &mut dependency,
            &mut selection_store,
            source_name,
            None,
            &mut string_table,
        );
        let expected_name = string_table.intern(source_name);
        let expected_span = selection_store[0].source_span;

        let mut module_symbols = ModuleSymbols::empty();
        module_symbols.module_file_paths.insert(source_file);
        module_symbols
            .file_dependency_clauses_by_source
            .insert(source_file, vec![dependency]);
        module_symbols
            .dependency_selections_by_source
            .insert(source_file, selection_store);

        let error = prepare_binding_environment(BindingEnvironmentInput {
            module_symbols: &module_symbols,
            external_package_registry: &registry,
            external_imports: ExternalImportSourceResolutions::default(),
            source_provider_dependencies: &Default::default(),
            source_files: &SourceDatabase::empty(),
            string_table: &mut string_table,
            path_fork: &mut path_fork,
        })
        .expect_err("selected names that shadow config must be rejected");

        assert_keyword_shadow_dependency_diagnostic(
            &failure_diagnostics(error),
            expected_name,
            &expected_span,
        );
    }
}

#[test]
fn selected_dependency_alias_rejects_keyword_shadow_name_variants() {
    for (index, alias) in ["config", "Config", "CONFIG", "_config", "_Config"]
        .into_iter()
        .enumerate()
    {
        let mut registry = ExternalPackageRegistry::new();
        let package_path = format!("@builder/test/selected_alias_{index}");
        register_keyword_test_package(&mut registry, &package_path, "member");

        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
        let dependency_path = intern_path(
            &["builder", "test", &format!("selected_alias_{index}")],
            &mut string_table,
            &mut path_fork,
        );
        let mut dependency = test_dependency(dependency_path);
        let mut selection_store = Vec::new();
        add_selection(
            &mut dependency,
            &mut selection_store,
            "member",
            Some(alias),
            &mut string_table,
        );
        let expected_name = string_table.intern(alias);
        let expected_span = selection_store[0]
            .local_alias()
            .expect("selected alias should be retained")
            .span;

        let mut module_symbols = ModuleSymbols::empty();
        module_symbols.module_file_paths.insert(source_file);
        module_symbols
            .file_dependency_clauses_by_source
            .insert(source_file, vec![dependency]);
        module_symbols
            .dependency_selections_by_source
            .insert(source_file, selection_store);

        let error = prepare_binding_environment(BindingEnvironmentInput {
            module_symbols: &module_symbols,
            external_package_registry: &registry,
            external_imports: ExternalImportSourceResolutions::default(),
            source_provider_dependencies: &Default::default(),
            source_files: &SourceDatabase::empty(),
            string_table: &mut string_table,
            path_fork: &mut path_fork,
        })
        .expect_err("selected aliases that shadow config must be rejected");

        assert_keyword_shadow_dependency_diagnostic(
            &failure_diagnostics(error),
            expected_name,
            &expected_span,
        );
    }
}

#[test]
fn source_selection_binding_rejects_keyword_shadow_names_before_source_validation() {
    let cases = [
        ("config", None),
        ("Config", None),
        ("CONFIG", None),
        ("member", Some("config")),
        ("member", Some("Config")),
        ("member", Some("_config")),
    ];

    for (source_name, local_alias) in cases {
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
        let symbol_path = intern_path(&["helper", source_name], &mut string_table, &mut path_fork);
        let dependency_path = intern_path(&["helper"], &mut string_table, &mut path_fork);
        let mut dependency = test_dependency(dependency_path);
        let mut selection_store = Vec::new();
        add_selection(
            &mut dependency,
            &mut selection_store,
            source_name,
            local_alias,
            &mut string_table,
        );
        let expected_name = string_table.intern(local_alias.unwrap_or(source_name));
        let expected_span = selection_store[0]
            .local_alias()
            .map_or(selection_store[0].source_span, |alias| alias.span);

        let mut module_symbols = ModuleSymbols::empty();
        module_symbols.module_file_paths.insert(source_file);
        module_symbols
            .dependency_bindable_source_symbol_paths
            .insert(symbol_path);
        module_symbols
            .file_dependency_clauses_by_source
            .insert(source_file, vec![dependency]);
        module_symbols
            .dependency_selections_by_source
            .insert(source_file, selection_store);

        let error = prepare_binding_environment(BindingEnvironmentInput {
            module_symbols: &module_symbols,
            external_package_registry: &ExternalPackageRegistry::new(),
            external_imports: ExternalImportSourceResolutions::default(),
            source_provider_dependencies: &Default::default(),
            source_files: &SourceDatabase::empty(),
            path_fork: &mut path_fork,
            string_table: &mut string_table,
        })
        .expect_err("source dependency names that shadow config must be rejected");

        assert_keyword_shadow_dependency_diagnostic(
            &failure_diagnostics(error),
            expected_name,
            &expected_span,
        );
    }
}

#[test]
fn source_selection_alias_uses_resolved_category_and_alias_span() {
    for (source, alias, category, valid) in [
        ("Widget", "widget", "type", false),
        ("Widget", "Renamed", "type", true),
        ("DISPLAY", "Display", "trait", false),
        ("DISPLAY", "SHOW_TEXT", "trait", true),
        ("value", "Value", "value", false),
        ("value", "other_value", "value", true),
    ] {
        let mut strings = StringTable::new();
        let mut paths = PathInternerFork::empty();
        let source_file = intern_path(&["src", "@entry.moth"], &mut strings, &mut paths);
        let symbol_path = intern_path(&["helper", source], &mut strings, &mut paths);
        let mut clause = test_dependency(intern_path(&["helper"], &mut strings, &mut paths));
        let mut selections = Vec::new();
        add_selection(
            &mut clause,
            &mut selections,
            source,
            Some(alias),
            &mut strings,
        );
        let alias_span = selections[0].local_alias().unwrap().span;
        let mut symbols = ModuleSymbols::empty();
        symbols.module_file_paths.insert(source_file);
        symbols
            .dependency_bindable_source_symbol_paths
            .insert(symbol_path);
        match category {
            "type" => {
                symbols.nominal_type_paths.insert(symbol_path);
            }
            "trait" => {
                symbols.trait_paths.insert(symbol_path);
            }
            _ => {}
        }
        symbols
            .file_dependency_clauses_by_source
            .insert(source_file, vec![clause]);
        symbols
            .dependency_selections_by_source
            .insert(source_file, selections);
        let result = prepare_binding_environment(BindingEnvironmentInput {
            module_symbols: &symbols,
            external_package_registry: &ExternalPackageRegistry::new(),
            external_imports: ExternalImportSourceResolutions::default(),
            source_provider_dependencies: &Default::default(),
            source_files: &SourceDatabase::empty(),
            string_table: &mut strings,
            path_fork: &mut paths,
        });
        if valid {
            assert!(
                result.is_ok(),
                "{source} as {alias} should bind: {result:?}"
            );
        } else {
            let diagnostics = failure_diagnostics(result.expect_err("wrong-case alias must fail"));
            let diagnostic = diagnostics.first().expect("naming diagnostic");
            assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0021");
            assert_eq!(primary_span(diagnostic), Some(alias_span));
        }
    }
}

#[test]
fn provider_declaration_selection_rejects_keyword_shadow_names_before_provider_registration() {
    let cases = [
        ("config", None),
        ("CONFIG", None),
        ("VALUE", Some("config")),
        ("VALUE", Some("CONFIG")),
        ("VALUE", Some("_config")),
    ];

    for (source_name, local_alias) in cases {
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
        let mut dependency = test_dependency(intern_path(
            &["provider"],
            &mut string_table,
            &mut path_fork,
        ));
        let mut dependency_selections = Vec::new();
        add_selection(
            &mut dependency,
            &mut dependency_selections,
            source_name,
            local_alias,
            &mut string_table,
        );
        let expected_name = string_table.intern(local_alias.unwrap_or(source_name));
        let expected_span = dependency_selections[0]
            .local_alias()
            .map_or(dependency_selections[0].source_span, |alias| alias.span);
        let provider = constant_provider("provider", &[source_name]);
        let provider_dependencies =
            SourceProviderDependencySet::new(vec![SourceProviderDependency {
                kind: ProviderDependencyKind::Authored {
                    shell: dependency.dependency.dependency_shell_id,
                    route: PublicExportRoute::ROOT,
                },
                interface: &provider,
            }])
            .expect("provider dependency should resolve");
        let mut module_symbols = single_file_module_symbols(
            vec![dependency],
            dependency_selections,
            &mut string_table,
            &mut path_fork,
        );

        let error = bind_environment(
            &provider_dependencies,
            &mut module_symbols,
            &mut string_table,
            &mut path_fork,
        )
        .expect_err("provider declaration names that shadow config must be rejected");

        assert_keyword_shadow_dependency_diagnostic(
            &failure_diagnostics(error),
            expected_name,
            &expected_span,
        );
        assert!(
            module_symbols.module_file_paths.contains(&source_file),
            "provider fixture should retain its consumer source"
        );
    }
}
#[test]
#[cfg(all(feature = "timers", feature = "benchmark_counters"))]
fn binding_counters_separate_namespace_clauses_from_selected_names() {
    use crate::compiler_frontend::instrumentation::{
        capture_counters_for_test, log_frontend_counters, reset_frontend_counters,
    };
    use crate::timing::start_benchmark_collection;

    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _counter_capture = capture_counters_for_test();
    reset_frontend_counters();
    let timing_session = start_benchmark_collection(true).expect("timing session should start");

    let mut registry = ExternalPackageRegistry::new();
    let namespace_package = registry
        .register_package(
            "@builder/test/namespace",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("namespace package should register");
    registry
        .register_function_at_path(
            namespace_package,
            ExternalSymbolPath::from_components(vec!["first".to_owned()]),
            ExternalFunctionId::Synthetic(7_001),
            empty_void_function("first"),
        )
        .expect("namespace member should register");

    let selection_package = registry
        .register_package(
            "@builder/test/selections",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("selection package should register");
    for (name, id) in [("first", 7_002), ("second", 7_003), ("third", 7_004)] {
        registry
            .register_function_at_path(
                selection_package,
                ExternalSymbolPath::from_components(vec![name.to_owned()]),
                ExternalFunctionId::Synthetic(id),
                empty_void_function(name),
            )
            .expect("selected package member should register");
    }

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    let namespace_path = intern_path(
        &["builder", "test", "namespace"],
        &mut string_table,
        &mut path_fork,
    );
    let selection_path = intern_path(
        &["builder", "test", "selections"],
        &mut string_table,
        &mut path_fork,
    );
    let namespace_clause = test_dependency(namespace_path);
    let mut selection_clause = test_dependency(selection_path);
    let mut selection_store = Vec::new();
    for name in ["first", "second", "third"] {
        add_selection(
            &mut selection_clause,
            &mut selection_store,
            name,
            None,
            &mut string_table,
        );
    }

    let mut module_symbols = ModuleSymbols::empty();
    module_symbols.module_file_paths.insert(source_file);
    module_symbols
        .file_dependency_clauses_by_source
        .insert(source_file, vec![namespace_clause, selection_clause]);
    module_symbols
        .dependency_selections_by_source
        .insert(source_file, selection_store);

    prepare_binding_environment(BindingEnvironmentInput {
        module_symbols: &module_symbols,
        external_package_registry: &registry,
        external_imports: ExternalImportSourceResolutions::default(),
        source_provider_dependencies: &Default::default(),
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
    })
    .expect("namespace and selected-name clauses should bind");

    log_frontend_counters();
    let observations = timing_session.finish();
    let counter_value = |name: &str| {
        observations
            .counters
            .iter()
            .find(|counter| counter.name == name)
            .map(|counter| counter.value)
            .unwrap_or(-1.0)
    };

    assert_eq!(counter_value("bound_namespace_clause_count"), 1.0);
    assert_eq!(counter_value("bound_selected_name_count"), 3.0);
}

fn dependency_error_diagnostic(
    error: crate::compiler_frontend::headers::binding_environment::BindingEnvironmentError,
) -> DiagnosticDraft {
    match error {
        crate::compiler_frontend::headers::binding_environment::BindingEnvironmentError::Diagnostic(
            diagnostic,
        ) => diagnostic,
        crate::compiler_frontend::headers::binding_environment::BindingEnvironmentError::Internal(
            error,
        ) => panic!("expected dependency diagnostic, got internal error: {error:?}"),
    }
}

#[test]
fn external_nested_namespace_tree_builds_correctly() {
    let mut registry = ExternalPackageRegistry::new();
    let package_id = registry
        .register_package(
            "@builder/test/path",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package should register");

    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_components(vec!["input".to_owned(), "new".to_owned()]),
            ExternalFunctionId::Synthetic(100),
            empty_void_function("new"),
        )
        .expect("nested function should register");
    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_components(vec!["debug".to_owned(), "new".to_owned()]),
            ExternalFunctionId::Synthetic(103),
            empty_void_function("new"),
        )
        .expect("same leaf under a different child namespace should register");
    registry
        .register_type_at_path(
            package_id,
            ExternalSymbolPath::from_components(vec!["input".to_owned(), "Input".to_owned()]),
            ExternalTypeId(101),
            ExternalTypeDef {
                name: "Input".to_owned(),
                package_id,
                abi_type: ExternalAbiType::Handle,
            },
        )
        .expect("nested type should register");
    registry
        .register_constant_at_path(
            package_id,
            ExternalSymbolPath::from_components(vec!["input".to_owned(), "DEFAULT".to_owned()]),
            ExternalConstantId(102),
            ExternalConstantDef {
                name: "DEFAULT".to_owned(),
                data_type: ExternalAbiType::Fixed(FixedScalar::I32).into(),
                value: ExternalConstantValue::Fixed(
                    FixedScalarValue::signed(FixedScalar::I32, 1).expect("one fits I32"),
                ),
            },
        )
        .expect("nested constant should register");

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    let dependency_path = intern_path(
        &["builder", "test", "path"],
        &mut string_table,
        &mut path_fork,
    );
    let dependency = test_dependency(dependency_path);

    let mut module_symbols = ModuleSymbols::empty();
    module_symbols.module_file_paths.insert(source_file);
    module_symbols
        .file_dependency_clauses_by_source
        .insert(source_file, vec![dependency]);

    let external_imports = ExternalImportSourceResolutions::default();
    let environment = prepare_binding_environment(BindingEnvironmentInput {
        module_symbols: &mut module_symbols,
        external_package_registry: &registry,
        external_imports,
        source_provider_dependencies: &Default::default(),
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
    })
    .expect("external namespace dependency should prepare");

    let namespace_name = string_table.intern("path");
    let input_name = string_table.intern("input");
    let debug_name = string_table.intern("debug");
    let new_name = string_table.intern("new");
    let input_type_name = string_table.intern("Input");
    let default_name = string_table.intern("DEFAULT");

    let visibility = environment
        .visibility_for(&source_file)
        .expect("source file visibility should exist");
    let record = visibility
        .visible_namespace_records
        .get(&namespace_name)
        .expect("bare package dependency should create a namespace record");

    assert!(!record.value_members.contains_key(&input_name));
    assert!(!record.type_members.contains_key(&input_name));

    let input_record = record
        .child_namespaces
        .get(&input_name)
        .expect("input child namespace should exist");

    assert!(matches!(
        input_record.value_members.get(&new_name),
        Some(NamespaceValueMember::ExternalSymbol(
            ExternalSymbolId::Function(ExternalFunctionId::Synthetic(100))
        ))
    ));
    assert!(matches!(
        input_record.type_members.get(&input_type_name),
        Some(NamespaceTypeMember::ExternalSymbol(ExternalSymbolId::Type(
            ExternalTypeId(101)
        )))
    ));
    assert!(matches!(
        input_record.value_members.get(&default_name),
        Some(NamespaceValueMember::ExternalSymbol(
            ExternalSymbolId::Constant(ExternalConstantId(102))
        ))
    ));

    let debug_record = record
        .child_namespaces
        .get(&debug_name)
        .expect("debug child namespace should exist");
    assert!(matches!(
        debug_record.value_members.get(&new_name),
        Some(NamespaceValueMember::ExternalSymbol(
            ExternalSymbolId::Function(ExternalFunctionId::Synthetic(103))
        ))
    ));
}

#[test]
fn duplicate_external_namespace_value_and_type_slot_is_rejected() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let span = location_for(&["src", "@entry.moth"], &mut string_table);
    let surface_path = intern_path(
        &["builder", "test", "path"],
        &mut string_table,
        &mut path_fork,
    );
    let test_package = string_table.intern("@builder/test/path");
    let mut record = NamespaceRecord::empty(NamespaceRecordSource::ExternalPackage(test_package));

    let mut inserter = ExternalNamespaceRecordInserter {
        string_table: &mut string_table,
        span: Some(span),
        path_fork: &mut path_fork,
    };

    inserter
        .insert(
            &mut record,
            &ExternalSymbolPath::from_single("same"),
            ExternalSymbolId::Function(ExternalFunctionId::Synthetic(200)),
            &surface_path,
        )
        .expect("first value member should insert");

    let error = inserter
        .insert(
            &mut record,
            &ExternalSymbolPath::from_single("same"),
            ExternalSymbolId::Type(ExternalTypeId(201)),
            &surface_path,
        )
        .expect_err("value/type slot collision should fail");

    assert_duplicate_dependency_surface_member(dependency_error_diagnostic(error));
}

#[test]
fn duplicate_external_namespace_and_value_slot_is_rejected() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let span = location_for(&["src", "@entry.moth"], &mut string_table);
    let surface_path = intern_path(
        &["builder", "test", "path"],
        &mut string_table,
        &mut path_fork,
    );
    let test_package = string_table.intern("@builder/test/path");
    let mut record = NamespaceRecord::empty(NamespaceRecordSource::ExternalPackage(test_package));

    let mut inserter = ExternalNamespaceRecordInserter {
        string_table: &mut string_table,
        span: Some(span),
        path_fork: &mut path_fork,
    };

    inserter
        .insert(
            &mut record,
            &ExternalSymbolPath::from_single("input"),
            ExternalSymbolId::Function(ExternalFunctionId::Synthetic(300)),
            &surface_path,
        )
        .expect("first value member should insert");

    let error = inserter
        .insert(
            &mut record,
            &ExternalSymbolPath::from_components(vec!["input".to_owned(), "new".to_owned()]),
            ExternalSymbolId::Function(ExternalFunctionId::Synthetic(301)),
            &surface_path,
        )
        .expect_err("namespace/value slot collision should fail");

    assert_duplicate_dependency_surface_member(dependency_error_diagnostic(error));
}

#[test]
fn duplicate_external_namespace_and_type_slot_is_rejected() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let span = location_for(&["src", "@entry.moth"], &mut string_table);
    let surface_path = intern_path(
        &["builder", "test", "path"],
        &mut string_table,
        &mut path_fork,
    );
    let test_package = string_table.intern("@builder/test/path");
    let mut record = NamespaceRecord::empty(NamespaceRecordSource::ExternalPackage(test_package));

    let mut inserter = ExternalNamespaceRecordInserter {
        string_table: &mut string_table,
        span: Some(span),
        path_fork: &mut path_fork,
    };

    inserter
        .insert(
            &mut record,
            &ExternalSymbolPath::from_single("input"),
            ExternalSymbolId::Type(ExternalTypeId(400)),
            &surface_path,
        )
        .expect("first type member should insert");

    let error = inserter
        .insert(
            &mut record,
            &ExternalSymbolPath::from_components(vec!["input".to_owned(), "new".to_owned()]),
            ExternalSymbolId::Function(ExternalFunctionId::Synthetic(401)),
            &surface_path,
        )
        .expect_err("namespace/type slot collision should fail");

    assert_duplicate_dependency_surface_member(dependency_error_diagnostic(error));
}

#[test]
fn source_receiver_methods_remain_absent_from_namespace_records() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let helper_file = path_fork
        .try_intern_portable_path("src/helper.moth", &mut string_table)
        .expect("test path fits");
    let method_path = path_fork
        .try_intern_portable_path("src/helper/tick", &mut string_table)
        .expect("test path fits");
    let span = location_for(&["src", "@entry.moth"], &mut string_table);
    let method_name = path_fork
        .component(method_path)
        .expect("method path should have a leaf name");

    let mut declared_paths = FxHashSet::default();
    declared_paths.insert(method_path);

    let mut module_symbols = ModuleSymbols::empty();
    module_symbols
        .declared_paths_by_file
        .insert(helper_file, declared_paths);
    module_symbols
        .dependency_bindable_source_symbol_paths
        .insert(method_path);
    module_symbols.receiver_method_paths.insert(method_path);

    let registry = ExternalPackageRegistry::new();
    let external_imports = ExternalImportSourceResolutions::default();
    let source_provider_dependencies = Default::default();
    let builder = BindingEnvironmentBuilder {
        path_fork: &mut path_fork,
        module_symbols: &module_symbols,
        external_package_registry: &registry,
        external_imports,
        source_provider_dependencies: &source_provider_dependencies,
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        environment: Default::default(),
        provider_semantics_registered: Default::default(),
    };

    let record = builder
        .build_source_namespace_record(&helper_file, Some(span))
        .expect("source namespace record should build");

    assert!(!record.value_members.contains_key(&method_name));
    assert!(!record.type_members.contains_key(&method_name));
    assert!(record.child_namespaces.is_empty());
    assert!(
        !record
            .member_names_for_role(
                crate::compiler_frontend::compiler_messages::NamespaceMemberRole::Value
            )
            .contains(&method_name)
    );
    assert!(
        !record
            .member_names_for_role(
                crate::compiler_frontend::compiler_messages::NamespaceMemberRole::Type
            )
            .contains(&method_name)
    );
    assert!(
        !record
            .member_names_for_role(
                crate::compiler_frontend::compiler_messages::NamespaceMemberRole::ChildNamespace
            )
            .contains(&method_name)
    );
}

#[test]
fn unique_namespace_with_value_member_is_none_when_ambiguous() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let pi = string_table.intern("PI");
    let math_alias = string_table.intern("math");
    let other_alias = string_table.intern("other");
    let package = string_table.intern("@core/math");
    let other_package = string_table.intern("@other/math");
    let file_path = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);

    let mut math = NamespaceRecord::empty(NamespaceRecordSource::ExternalPackage(package));
    math.value_members.insert(
        pi,
        NamespaceValueMember::ExternalSymbol(ExternalSymbolId::Constant(ExternalConstantId(1))),
    );
    let mut visibility = FileVisibility::default();
    visibility
        .visible_namespace_records
        .insert(math_alias, math.clone());
    assert_eq!(
        visibility
            .unique_namespace_with_value_member(pi)
            .map(|(alias, _)| alias),
        Some(math_alias)
    );

    let mut other = NamespaceRecord::empty(NamespaceRecordSource::ExternalPackage(other_package));
    other.value_members.insert(
        pi,
        NamespaceValueMember::ExternalSymbol(ExternalSymbolId::Constant(ExternalConstantId(2))),
    );
    visibility
        .visible_namespace_records
        .insert(other_alias, other);
    assert!(visibility.unique_namespace_with_value_member(pi).is_none());

    let mut source = NamespaceRecord::empty(NamespaceRecordSource::SourceFile(file_path));
    source.value_members.insert(
        pi,
        NamespaceValueMember::SourceDeclaration(SourceDeclarationTarget::Local(file_path)),
    );
    let mut source_visibility = FileVisibility::default();
    source_visibility
        .visible_namespace_records
        .insert(math_alias, source);
    assert_eq!(
        source_visibility
            .unique_namespace_with_value_member(pi)
            .map(|(alias, _)| alias),
        Some(math_alias)
    );
}

#[test]
fn missing_package_symbol_candidates_exclude_nested_paths() {
    let mut registry = ExternalPackageRegistry::new();
    let package_id = registry
        .register_package(
            "@builder/test/path",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package should register");
    registry
        .register_constant_at_path(
            package_id,
            ExternalSymbolPath::from_single("PI"),
            ExternalConstantId(501),
            ExternalConstantDef {
                name: "PI".to_owned(),
                data_type: ExternalAbiType::Fixed(FixedScalar::I32).into(),
                value: ExternalConstantValue::Fixed(
                    FixedScalarValue::signed(FixedScalar::I32, 1).expect("one fits I32"),
                ),
            },
        )
        .expect("direct constant should register");
    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_components(vec!["tools".to_owned(), "helper".to_owned()]),
            ExternalFunctionId::Synthetic(502),
            empty_void_function("helper"),
        )
        .expect("nested function should register");

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let dependency_path = intern_path(
        &["builder", "test", "path", "nope"],
        &mut string_table,
        &mut path_fork,
    );
    let lookup = resolve_external_package_symbol(ExternalPackageSymbolResolutionInput {
        dependency_path: &dependency_path,
        external_package_registry: &registry,
        string_table: &mut string_table,
        path_fork: &path_fork,
    });
    let ExternalPackageSymbolLookup::PackageFoundSymbolMissing { candidates, .. } = lookup else {
        panic!("missing symbol should match the registered package");
    };
    let pi = string_table.intern("PI");
    let helper = string_table.intern("helper");
    let tools = string_table.intern("tools");
    assert!(
        candidates.contains(&pi),
        "one-component exports are candidates"
    );
    assert!(
        !candidates.contains(&helper),
        "nested package-local paths are not direct exports"
    );
    assert!(
        !candidates.contains(&tools),
        "child namespace names are not one-component exports"
    );
}

#[test]
fn missing_package_symbol_multi_component_path_has_no_candidates() {
    let mut registry = ExternalPackageRegistry::new();
    let package_id = registry
        .register_package(
            "@builder/test/path",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package should register");
    registry
        .register_constant_at_path(
            package_id,
            ExternalSymbolPath::from_single("PI"),
            ExternalConstantId(501),
            ExternalConstantDef {
                name: "PI".to_owned(),
                data_type: ExternalAbiType::Fixed(FixedScalar::I32).into(),
                value: ExternalConstantValue::Fixed(
                    FixedScalarValue::signed(FixedScalar::I32, 1).expect("one fits I32"),
                ),
            },
        )
        .expect("direct constant should register");

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let dependency_path = intern_path(
        &["builder", "test", "path", "foo", "PI"],
        &mut string_table,
        &mut path_fork,
    );
    let lookup = resolve_external_package_symbol(ExternalPackageSymbolResolutionInput {
        dependency_path: &dependency_path,
        external_package_registry: &registry,
        string_table: &mut string_table,
        path_fork: &path_fork,
    });
    let ExternalPackageSymbolLookup::PackageFoundSymbolMissing { candidates, .. } = lookup else {
        panic!("multi-component remaining path should miss inside the package");
    };
    assert!(
        candidates.is_empty(),
        "multi-component authored paths must not suggest one-component exports"
    );
}

#[test]
fn module_root_namespace_uses_prepared_root_file_identity() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    let root_file = intern_path(
        &["helper", "@entry.moth"],
        &mut string_table,
        &mut path_fork,
    );
    let dependency = test_dependency(intern_path(&["helper"], &mut string_table, &mut path_fork));
    let module_root = dependency.dependency.path;

    let mut module_symbols = ModuleSymbols::empty();
    module_symbols.module_file_paths.insert(source_file);
    module_symbols.module_file_paths.insert(root_file);
    module_symbols.file_roles_by_source.insert(
        source_file,
        FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
    );
    module_symbols.file_module_membership.insert(
        source_file,
        intern_path(&["entry-root"], &mut string_table, &mut path_fork),
    );
    module_symbols
        .file_module_membership
        .insert(root_file, module_root);
    module_symbols
        .module_root_boundaries
        .push(ModuleRootBoundary {
            dependency_prefix: intern_path(&["helper"], &mut string_table, &mut path_fork),
            module_root,
            root_file,
            surface: crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal,
        });

    let registry = ExternalPackageRegistry::new();
    let external_imports = ExternalImportSourceResolutions::default();
    let source_provider_dependencies = Default::default();
    let mut builder = BindingEnvironmentBuilder {
        module_symbols: &module_symbols,
        external_package_registry: &registry,
        external_imports,
        source_provider_dependencies: &source_provider_dependencies,
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
        environment: Default::default(),
        provider_semantics_registered: Default::default(),
    };

    let Some(ResolvedNamespaceTarget::SourceFile(path)) = builder
        .resolve_module_root_public_export(&dependency.dependency.path, &source_file)
        .expect("test path table should intern a module-root public export")
    else {
        panic!("module root namespace should use the prepared root file");
    };
    assert_eq!(path, root_file);
}

#[test]
fn prelude_symbol_visibility_has_no_authored_span() {
    let mut registry = ExternalPackageRegistry::new();
    let package_id = registry
        .register_package(
            "@builder/test/prelude_symbols",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package registration should not collide");
    let function_id = ExternalFunctionId::Synthetic(4_900);
    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_single("prelude_fn"),
            function_id,
            empty_void_function("prelude_fn"),
        )
        .expect("test function registration should not collide");
    registry
        .register_prelude_symbol("prelude_fn", ExternalSymbolId::Function(function_id))
        .expect("prelude symbol registration should not collide");

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    let mut module_symbols = ModuleSymbols::empty();
    module_symbols.module_file_paths.insert(source_file);

    let environment = prepare_binding_environment(BindingEnvironmentInput {
        module_symbols: &mut module_symbols,
        external_package_registry: &registry,
        external_imports: ExternalImportSourceResolutions::default(),
        source_provider_dependencies: &Default::default(),
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
    })
    .expect("prelude symbol visibility should prepare");

    let prelude_name = string_table.intern("prelude_fn");
    let visibility = environment
        .visibility_for(&source_file)
        .expect("source file visibility should exist");
    assert_eq!(
        visibility.visible_external_symbols.get(&prelude_name),
        Some(&ExternalSymbolId::Function(function_id))
    );
    assert!(
        !visibility
            .dependency_binding_spans
            .contains_key(&prelude_name),
        "compiler-injected prelude symbols must not manufacture authored spans"
    );
}

#[test]
fn explicit_external_symbol_binding_retains_authored_span() {
    let mut registry = ExternalPackageRegistry::new();
    let package_id = registry
        .register_package(
            "@builder/test/explicit_symbols",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package registration should not collide");
    let function_id = ExternalFunctionId::Synthetic(4_901);
    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_single("run"),
            function_id,
            empty_void_function("run"),
        )
        .expect("test function registration should not collide");

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    let dependency_span = location_for(&["src", "@entry.moth"], &mut string_table);
    let provider = RetainedDependencyPath {
        span: dependency_span,
        path: intern_path(
            &["builder", "test", "explicit_symbols"],
            &mut string_table,
            &mut path_fork,
        ),
        path_syntax: crate::compiler_frontend::paths::path_syntax::PathSyntaxId::NONE,
        target: crate::compiler_frontend::headers::dependency_target::DependencyTargetKind::Source,
        provider_target: None,
        local_source_id: None,
        dependency_shell_id: DependencyShellId::new(SourceId::COMPILATION_ROOT, 1),
    };
    let dependency_selections = vec![
        crate::compiler_frontend::headers::types::DependencySelection {
            source_span: dependency_span,
            source_name: string_table.intern("run"),
            local_alias: None,
        },
    ];
    let dependency = RetainedDependencyClause {
        dependency: provider.clone(),
        binding: DependencyBindingSyntax::DirectSelections {
            range: DependencySelectionRange::new(0, 1),
        },
        export_mode: HeaderExportMode::Private,
    };

    let mut module_symbols = ModuleSymbols::empty();
    module_symbols.module_file_paths.insert(source_file);
    module_symbols
        .file_dependency_clauses_by_source
        .insert(source_file, vec![dependency]);
    module_symbols
        .dependency_selections_by_source
        .insert(source_file, dependency_selections);

    let environment = prepare_binding_environment(BindingEnvironmentInput {
        module_symbols: &mut module_symbols,
        external_package_registry: &registry,
        external_imports: ExternalImportSourceResolutions::default(),
        source_provider_dependencies: &Default::default(),
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
    })
    .expect("explicit external symbol visibility should prepare");

    let run_name = string_table.intern("run");
    let visibility = environment
        .visibility_for(&source_file)
        .expect("source file visibility should exist");
    assert_eq!(
        visibility.dependency_binding_spans.get(&run_name),
        Some(&dependency_span)
    );
}

// ------------------------------------------------------------------
// Prelude namespace alias tests
// ------------------------------------------------------------------

fn register_prelude_namespace_test_package(registry: &mut ExternalPackageRegistry) {
    let package_id = registry
        .register_package(
            "@builder/test/prelude_ns",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("test package registration should not collide");

    registry
        .register_function_at_path(
            package_id,
            ExternalSymbolPath::from_components(vec!["tools".to_owned(), "greet".to_owned()]),
            ExternalFunctionId::Synthetic(5000),
            empty_void_function("greet"),
        )
        .expect("test function registration should not collide");
}

#[test]
fn prelude_namespace_alias_injects_unshadowed_record() {
    let mut registry = ExternalPackageRegistry::new();
    register_prelude_namespace_test_package(&mut registry);
    registry
        .register_prelude_namespace_alias("prelude_ns", "@builder/test/prelude_ns")
        .expect("prelude alias registration should not collide");

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);

    let mut module_symbols = ModuleSymbols::empty();
    module_symbols.module_file_paths.insert(source_file);

    let environment = prepare_binding_environment(BindingEnvironmentInput {
        module_symbols: &mut module_symbols,
        external_package_registry: &registry,
        external_imports: ExternalImportSourceResolutions::default(),
        source_provider_dependencies: &Default::default(),
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
    })
    .expect("header binding environment should build");

    let visibility = environment.visibility_for(&source_file).unwrap();
    let prelude_ns_name = string_table.intern("prelude_ns");
    let record = visibility
        .visible_namespace_records
        .get(&prelude_ns_name)
        .expect("prelude namespace alias should be visible");

    let tools_name = string_table.intern("tools");
    let greet_name = string_table.intern("greet");
    let child = record
        .child_namespaces
        .get(&tools_name)
        .expect("tools child namespace should exist");

    assert!(
        matches!(
            child.value_members.get(&greet_name),
            Some(NamespaceValueMember::ExternalSymbol(
                ExternalSymbolId::Function(ExternalFunctionId::Synthetic(5000))
            ))
        ),
        "prelude alias record should resolve nested namespace function"
    );
}

#[test]
fn prelude_namespace_alias_collides_with_same_file_declaration() {
    let mut registry = ExternalPackageRegistry::new();
    register_prelude_namespace_test_package(&mut registry);
    registry
        .register_prelude_namespace_alias("prelude_ns", "@builder/test/prelude_ns")
        .expect("prelude alias registration should not collide");

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    let declaration_path = intern_path(&["src", "prelude_ns"], &mut string_table, &mut path_fork);

    let mut declared_paths = FxHashSet::default();
    declared_paths.insert(declaration_path);

    let mut module_symbols = ModuleSymbols::empty();
    module_symbols.module_file_paths.insert(source_file);
    let mut span_builder = ExtendedSpanBuilder::new();
    let declaration_span = LocalSpan::exact(12, 10, &mut span_builder)
        .expect("focused declaration span should fit the inline representation");
    module_symbols.declaration_spans_by_symbol_path.insert(
        declaration_path,
        SourceSpan::new(SourceId::COMPILATION_ROOT, declaration_span),
    );
    module_symbols
        .declared_paths_by_file
        .insert(source_file, declared_paths);

    let result = prepare_binding_environment(BindingEnvironmentInput {
        module_symbols: &mut module_symbols,
        external_package_registry: &registry,
        external_imports: ExternalImportSourceResolutions::default(),
        source_provider_dependencies: &Default::default(),
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
    });

    let error =
        result.expect_err("same-file declaration should collide with prelude namespace alias");
    let diagnostics = failure_diagnostics(error);
    let diagnostic = diagnostics
        .first()
        .expect("expected one collision diagnostic");
    assert!(
        diagnostic
            .family_view::<ImportNameCollisionView>()
            .is_some(),
        "expected a dependency binding name collision"
    );
    assert_eq!(
        primary_span(diagnostic),
        Some(SourceSpan::new(
            SourceId::COMPILATION_ROOT,
            declaration_span
        )),
        "same-file declaration collision should retain its exact header span"
    );
}

#[test]
fn prelude_namespace_alias_coexists_with_explicit_dependency_of_same_target() {
    let mut registry = ExternalPackageRegistry::new();
    register_prelude_namespace_test_package(&mut registry);
    registry
        .register_prelude_namespace_alias("prelude_ns", "@builder/test/prelude_ns")
        .expect("prelude alias registration should not collide");

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    let dependency_path = intern_path(
        &["builder", "test", "prelude_ns"],
        &mut string_table,
        &mut path_fork,
    );
    let provider = RetainedDependencyPath {
        span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
        path: dependency_path,
        path_syntax: crate::compiler_frontend::paths::path_syntax::PathSyntaxId::NONE,
        target: crate::compiler_frontend::headers::dependency_target::DependencyTargetKind::Source,
        provider_target: None,
        local_source_id: None,
        dependency_shell_id: DependencyShellId::new(SourceId::COMPILATION_ROOT, 2),
    };
    let dependency = RetainedDependencyClause {
        dependency: provider,
        binding: DependencyBindingSyntax::Namespace { alias: None },
        export_mode: HeaderExportMode::Private,
    };

    let mut module_symbols = ModuleSymbols::empty();
    module_symbols.module_file_paths.insert(source_file);
    module_symbols
        .file_dependency_clauses_by_source
        .insert(source_file, vec![dependency]);

    let environment = prepare_binding_environment(BindingEnvironmentInput {
        module_symbols: &mut module_symbols,
        external_package_registry: &registry,
        external_imports: ExternalImportSourceResolutions::default(),
        source_provider_dependencies: &Default::default(),
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
    })
    .expect("explicit dependency of same package should coexist with prelude alias");

    let visibility = environment.visibility_for(&source_file).unwrap();
    let prelude_ns_name = string_table.intern("prelude_ns");
    assert!(
        visibility
            .visible_namespace_records
            .contains_key(&prelude_ns_name),
        "prelude namespace record should be present"
    );
}

/// A nested module root that namespace-dependencies a deeper child module facade must resolve
/// to that child's prepared root file. The effective path becomes `<consumer-prefix>/child`,
/// matching the child module root's dependency prefix.
#[test]
fn nested_module_root_depends_on_child_facade_resolves_child_root() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let helper_root = intern_path(&["helper-root"], &mut string_table, &mut path_fork);
    let helper_mod_file = intern_path(&["helper", "@mod.moth"], &mut string_table, &mut path_fork);
    let grandchild_root = intern_path(&["helper", "child-root"], &mut string_table, &mut path_fork);
    let grandchild_mod_file = intern_path(
        &["helper", "child", "@mod.moth"],
        &mut string_table,
        &mut path_fork,
    );

    // The helper module root namespace-dependencies its grandchild module by bare name `child`.
    let dependency = test_dependency(intern_path(&["child"], &mut string_table, &mut path_fork));

    let mut module_symbols = ModuleSymbols::empty();
    module_symbols.module_file_paths.insert(helper_mod_file);
    module_symbols.module_file_paths.insert(grandchild_mod_file);
    module_symbols.file_roles_by_source.insert(
        helper_mod_file,
        FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Normal),
    );
    module_symbols
        .file_module_membership
        .insert(helper_mod_file, helper_root);
    module_symbols
        .file_module_membership
        .insert(grandchild_mod_file, grandchild_root);
    module_symbols
        .module_root_boundaries
        .push(ModuleRootBoundary {
            dependency_prefix: intern_path(&["helper"], &mut string_table, &mut path_fork),
            module_root: helper_root,
            root_file: helper_mod_file,
            surface: crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal,
        });
    module_symbols
        .module_root_boundaries
        .push(ModuleRootBoundary {
            dependency_prefix: intern_path(&["helper", "child"], &mut string_table, &mut path_fork),
            module_root: grandchild_root,
            root_file: grandchild_mod_file,
            surface: crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal,
        });

    let registry = ExternalPackageRegistry::new();
    let external_imports = ExternalImportSourceResolutions::default();
    let source_provider_dependencies = Default::default();
    let mut builder = BindingEnvironmentBuilder {
        module_symbols: &module_symbols,
        external_package_registry: &registry,
        external_imports,
        source_provider_dependencies: &source_provider_dependencies,
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
        environment: Default::default(),
        provider_semantics_registered: Default::default(),
    };

    let Some(ResolvedNamespaceTarget::SourceFile(path)) = builder
        .resolve_module_root_public_export(&dependency.dependency.path, &helper_mod_file)
        .expect("test path table should intern a nested module-root public export")
    else {
        panic!(
            "nested module root depending on a child facade should resolve to the child root file"
        );
    };
    assert_eq!(
        path, grandchild_mod_file,
        "nested child namespace dependency should resolve to the grandchild module's root file"
    );
}

#[test]
fn retained_traits_from_one_module_keep_separate_facade_witnesses() {
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let mut spans = ExtendedSpanBuilder::new();
    let mut selections = Vec::new();
    let mut clauses = Vec::new();
    let mut providers = Vec::new();
    for (index, (facade, marker, name)) in [
        ("small", "first", "READ_SMALL"),
        ("large", "second", "READ_HEAVY"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut provider = constant_provider(facade, &[marker]);
        // The two facades re-export different traits declared in the same module.
        let record = trait_provider("common", name).declarations.pop().unwrap();
        provider.export_bindings.push(ExportBinding::new(
            provider.module_origin.clone(),
            PublicExportRoute::ROOT,
            name.to_owned(),
            record.origin.clone(),
        ));
        provider.declarations.push(record);
        let mut clause = test_dependency(intern_path(&[facade], &mut strings, &mut paths));
        clause.dependency.dependency_shell_id =
            DependencyShellId::new(SourceId::from_index(0), index as u32);
        let span = SourceSpan::new(
            SourceId::COMPILATION_ROOT,
            LocalSpan::exact(20 * index as u32, 5, &mut spans).unwrap(),
        );
        clause.dependency.span = span;
        add_selection(&mut clause, &mut selections, marker, None, &mut strings);
        selections.last_mut().unwrap().source_span = span;
        clauses.push(clause);
        providers.push((provider, span));
    }
    let dependencies = SourceProviderDependencySet::new(
        providers
            .iter()
            .zip(&clauses)
            .map(|((interface, _), clause)| SourceProviderDependency {
                kind: ProviderDependencyKind::Authored {
                    shell: clause.dependency.dependency_shell_id,
                    route: PublicExportRoute::ROOT,
                },
                interface,
            })
            .collect(),
    )
    .unwrap();
    let mut symbols = single_file_module_symbols(clauses, selections, &mut strings, &mut paths);
    let env = bind_environment(&dependencies, &mut symbols, &mut strings, &mut paths).unwrap();
    for (provider, span) in &providers {
        let origin = &provider.declarations.last().unwrap().origin;
        assert_eq!(env.imported_trait_spans.get(origin), Some(span));
    }
}

#[test]
fn provider_selection_names_follow_resolved_declaration_categories() {
    for (provider, source, alias, valid) in [
        (
            constant_provider("provider", &["value"]),
            "value",
            "Value",
            false,
        ),
        (
            constant_provider("provider", &["value"]),
            "value",
            "other_value",
            true,
        ),
        (alias_provider("provider", "Thing"), "Thing", "thing", false),
        (
            alias_provider("provider", "Thing"),
            "Thing",
            "OtherThing",
            true,
        ),
        (
            trait_provider("provider", "DISPLAY"),
            "DISPLAY",
            "Display",
            false,
        ),
        (
            trait_provider("provider", "DISPLAY"),
            "DISPLAY",
            "OTHER_DISPLAY",
            true,
        ),
    ] {
        let mut strings = StringTable::new();
        let mut paths = PathInternerFork::empty();
        let mut clause = test_dependency(intern_path(&["provider"], &mut strings, &mut paths));
        let mut selections = Vec::new();
        add_selection(
            &mut clause,
            &mut selections,
            source,
            Some(alias),
            &mut strings,
        );
        let span = selections[0].local_alias().unwrap().span;
        let dependencies = SourceProviderDependencySet::new(vec![SourceProviderDependency {
            kind: ProviderDependencyKind::Authored {
                shell: clause.dependency.dependency_shell_id,
                route: PublicExportRoute::ROOT,
            },
            interface: &provider,
        }])
        .expect("provider dependency should resolve");
        let mut symbols =
            single_file_module_symbols(vec![clause], selections, &mut strings, &mut paths);
        let result = bind_environment(&dependencies, &mut symbols, &mut strings, &mut paths);
        if valid {
            assert!(
                result.is_ok(),
                "{source} as {alias} should bind: {result:?}"
            );
        } else {
            let diagnostics = failure_diagnostics(result.expect_err("wrong-case alias must fail"));
            let diagnostic = diagnostics.first().expect("naming diagnostic");
            assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0021");
            assert_eq!(primary_span(diagnostic), Some(span));
        }
    }
}

#[test]
fn provider_semantics_bind_once_across_many_shells() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let names = (0..10)
        .map(|index| format!("const_{index}"))
        .collect::<Vec<_>>();
    let name_refs = names.iter().map(String::as_str).collect::<Vec<_>>();
    let provider = constant_provider("provider", &name_refs);

    // Ten authored shells reference the same provider, one direct constant selection each.
    let mut module_symbols = ModuleSymbols::empty();
    let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    module_symbols.module_file_paths.insert(source_file);
    let mut dependency_selections = Vec::new();
    let dependencies = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let mut dependency = test_dependency(intern_path(
                &["provider"],
                &mut string_table,
                &mut path_fork,
            ));
            dependency.dependency.dependency_shell_id =
                DependencyShellId::new(SourceId::from_index(0), index as u32);
            add_selection(
                &mut dependency,
                &mut dependency_selections,
                name,
                None,
                &mut string_table,
            );
            dependency
        })
        .collect();
    module_symbols
        .file_dependency_clauses_by_source
        .insert(source_file, dependencies);
    module_symbols
        .dependency_selections_by_source
        .insert(source_file, dependency_selections);

    let provider_dependencies = SourceProviderDependencySet::new(
        names
            .iter()
            .enumerate()
            .map(|(index, _)| SourceProviderDependency {
                kind: ProviderDependencyKind::Authored {
                    shell: DependencyShellId::new(SourceId::from_index(0), index as u32),
                    route: PublicExportRoute::ROOT,
                },
                interface: &provider,
            })
            .collect(),
    )
    .expect("ten distinct shells should register");

    let environment = prepare_binding_environment(BindingEnvironmentInput {
        module_symbols: &mut module_symbols,
        external_package_registry: &ExternalPackageRegistry::new(),
        external_imports: ExternalImportSourceResolutions::default(),
        source_provider_dependencies: &provider_dependencies,
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
    })
    .expect("provider dependencies should bind");

    assert_eq!(
        environment.imported_declarations_by_origin.len(),
        10,
        "one semantic record per origin"
    );
    assert_eq!(
        environment.imported_declarations_by_local_path.len(),
        10,
        "each alias stores its stable origin, never a cloned declaration"
    );
    assert_eq!(
        environment.imported_evidence_by_identity.len(),
        1,
        "ten shells from one provider must not duplicate evidence"
    );
    assert!(
        environment.imported_call_summaries_by_origin.is_empty(),
        "constant-only provider contributes no summaries"
    );
}

#[test]
fn reversed_selection_order_keeps_one_provider_surface_identity() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let provider = constant_provider("provider", &["first", "second"]);
    let mut dependency_selections = Vec::new();

    let mut forward = test_dependency(intern_path(
        &["provider"],
        &mut string_table,
        &mut path_fork,
    ));
    forward.dependency.dependency_shell_id = DependencyShellId::new(SourceId::from_index(0), 0);
    add_selection(
        &mut forward,
        &mut dependency_selections,
        "first",
        None,
        &mut string_table,
    );
    add_selection(
        &mut forward,
        &mut dependency_selections,
        "second",
        None,
        &mut string_table,
    );

    let mut reverse = test_dependency(intern_path(
        &["provider"],
        &mut string_table,
        &mut path_fork,
    ));
    reverse.dependency.dependency_shell_id = DependencyShellId::new(SourceId::from_index(0), 1);
    add_selection(
        &mut reverse,
        &mut dependency_selections,
        "second",
        None,
        &mut string_table,
    );
    add_selection(
        &mut reverse,
        &mut dependency_selections,
        "first",
        None,
        &mut string_table,
    );

    let mut module_symbols = single_file_module_symbols(
        vec![forward, reverse],
        dependency_selections,
        &mut string_table,
        &mut path_fork,
    );
    let provider_dependencies = SourceProviderDependencySet::new(vec![
        SourceProviderDependency {
            kind: ProviderDependencyKind::Authored {
                shell: DependencyShellId::new(SourceId::from_index(0), 0),
                route: PublicExportRoute::ROOT,
            },
            interface: &provider,
        },
        SourceProviderDependency {
            kind: ProviderDependencyKind::Authored {
                shell: DependencyShellId::new(SourceId::from_index(0), 1),
                route: PublicExportRoute::ROOT,
            },
            interface: &provider,
        },
    ])
    .expect("repeated provider surfaces should register");

    let forward_provider = provider_dependencies
        .resolve_clause(DependencyShellId::new(SourceId::from_index(0), 0))
        .expect("forward clause should resolve");
    let reverse_provider = provider_dependencies
        .resolve_clause(DependencyShellId::new(SourceId::from_index(0), 1))
        .expect("reverse clause should resolve");
    assert_eq!(forward_provider.provider, reverse_provider.provider);
    assert_ne!(forward_provider.shell, reverse_provider.shell);

    let environment = bind_environment(
        &provider_dependencies,
        &mut module_symbols,
        &mut string_table,
        &mut path_fork,
    )
    .expect("both selection orders should bind through one provider surface");
    assert_eq!(environment.imported_declarations_by_origin.len(), 2);
    assert_eq!(environment.imported_evidence_by_identity.len(), 1);
}

#[test]
fn differing_evidence_records_with_one_identity_fail_before_projection() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let identity = CanonicalEvidenceIdentity::new(
        CanonicalTypeIdentity::string(),
        CanonicalTraitIdentity::Core(CanonicalCoreTraitIdentity::Displayable),
    );
    let alpha_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("alpha"),
        "alpha/@mod.moth".to_string(),
        ModuleRootRole::Normal,
    );
    let alpha_value = OriginDeclarationId::Constant(OriginConstantId::new(
        alpha_origin.clone(),
        "value".to_owned(),
    ));
    let first_provider = PublicSemanticInterface {
        module_origin: alpha_origin.clone(),
        export_bindings: vec![ExportBinding::new(
            alpha_origin.clone(),
            PublicExportRoute::ROOT,
            "value".to_owned(),
            alpha_value.clone(),
        )],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![PublicDeclarationRecord {
            origin: alpha_value,
            synthetic_interface_provenance: Default::default(),
            semantics: PublicDeclarationSemantics::Constant(PublicConstantSemantics {
                sites: Default::default(),
                type_identity: CanonicalTypeIdentity::string(),
                folded_value: PublicFoldedValue::String(OwnedFoldedString::Text(
                    "alpha".to_owned(),
                )),
                template_sites: Vec::new(),
            }),
        }],
        reusable_evidence: vec![PublicEvidenceRecord {
            identity: identity.clone(),
            ownership: PublicEvidenceOwnership::SourceCanonical,
            requirement_mappings: Vec::new(),
        }],
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };
    let beta_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("beta"),
        "beta/@mod.moth".to_string(),
        ModuleRootRole::Normal,
    );
    let beta_value = OriginDeclarationId::Constant(OriginConstantId::new(
        beta_origin.clone(),
        "value".to_owned(),
    ));
    let mut second_provider = PublicSemanticInterface {
        module_origin: beta_origin.clone(),
        export_bindings: vec![ExportBinding::new(
            beta_origin.clone(),
            PublicExportRoute::ROOT,
            "value".to_owned(),
            beta_value.clone(),
        )],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![PublicDeclarationRecord {
            origin: beta_value,
            synthetic_interface_provenance: Default::default(),
            semantics: PublicDeclarationSemantics::Constant(PublicConstantSemantics {
                sites: Default::default(),
                type_identity: CanonicalTypeIdentity::string(),
                folded_value: PublicFoldedValue::String(OwnedFoldedString::Text("beta".to_owned())),
                template_sites: Vec::new(),
            }),
        }],
        reusable_evidence: vec![PublicEvidenceRecord {
            identity: identity.clone(),
            ownership: PublicEvidenceOwnership::SourceCanonical,
            requirement_mappings: Vec::new(),
        }],
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };
    // Different requirement mappings claim the same canonical evidence identity.
    second_provider.reusable_evidence[0]
        .requirement_mappings
        .push(crate::compiler_frontend::public_interface::PublicEvidenceRequirementMapping {
            requirement_identity:
                crate::compiler_frontend::canonical_type_identity::StableTraitRequirementIdentity::new(
                    CanonicalTraitIdentity::Core(CanonicalCoreTraitIdentity::Displayable),
                    "show".to_owned(),
                ),
            method_origin: crate::compiler_frontend::semantic_identity::OriginFunctionId::new_free(
                alpha_origin.clone(),
                "show".to_owned(),
            ),
        });

    let mut module_symbols = ModuleSymbols::empty();
    let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    module_symbols.module_file_paths.insert(source_file);
    let mut dependency_selections = Vec::new();
    let mut alpha_dependency =
        test_dependency(intern_path(&["alpha"], &mut string_table, &mut path_fork));
    alpha_dependency.dependency.dependency_shell_id =
        DependencyShellId::new(SourceId::from_index(0), 0);
    add_selection(
        &mut alpha_dependency,
        &mut dependency_selections,
        "value",
        None,
        &mut string_table,
    );
    let mut beta_dependency =
        test_dependency(intern_path(&["beta"], &mut string_table, &mut path_fork));
    beta_dependency.dependency.dependency_shell_id =
        DependencyShellId::new(SourceId::from_index(0), 1);
    add_selection(
        &mut beta_dependency,
        &mut dependency_selections,
        "value",
        None,
        &mut string_table,
    );
    let dependencies = vec![alpha_dependency, beta_dependency];
    module_symbols
        .file_dependency_clauses_by_source
        .insert(source_file, dependencies);
    module_symbols
        .dependency_selections_by_source
        .insert(source_file, dependency_selections);

    let provider_dependencies = SourceProviderDependencySet::new(vec![
        SourceProviderDependency {
            kind: ProviderDependencyKind::Authored {
                shell: DependencyShellId::new(SourceId::from_index(0), 0),
                route: PublicExportRoute::ROOT,
            },
            interface: &first_provider,
        },
        SourceProviderDependency {
            kind: ProviderDependencyKind::Authored {
                shell: DependencyShellId::new(SourceId::from_index(0), 1),
                route: PublicExportRoute::ROOT,
            },
            interface: &second_provider,
        },
    ])
    .expect("two distinct providers should register");

    let failure = prepare_binding_environment(BindingEnvironmentInput {
        module_symbols: &mut module_symbols,
        external_package_registry: &ExternalPackageRegistry::new(),
        external_imports: ExternalImportSourceResolutions::default(),
        source_provider_dependencies: &provider_dependencies,
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
    })
    .expect_err("differing evidence records with one identity must fail before AST projection");

    let error = primary_infrastructure_error(&failure).expect(
        "differing evidence records with one identity must fail with an infrastructure error",
    );
    assert!(
        error.message.contains("evidence identity"),
        "unexpected infrastructure error: {error:?}"
    );
}

fn constant_provider(prefix: &str, names: &[&str]) -> PublicSemanticInterface {
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local(prefix),
        format!("{prefix}/@mod.moth"),
        ModuleRootRole::Normal,
    );
    let mut export_bindings = Vec::new();
    let mut declarations = Vec::new();
    for name in names {
        let origin = OriginDeclarationId::Constant(OriginConstantId::new(
            module_origin.clone(),
            (*name).to_owned(),
        ));
        export_bindings.push(ExportBinding::new(
            module_origin.clone(),
            PublicExportRoute::ROOT,
            (*name).to_owned(),
            origin.clone(),
        ));
        declarations.push(PublicDeclarationRecord {
            origin,
            synthetic_interface_provenance: Default::default(),
            semantics: PublicDeclarationSemantics::Constant(PublicConstantSemantics {
                sites: Default::default(),
                type_identity: CanonicalTypeIdentity::string(),
                folded_value: PublicFoldedValue::String(OwnedFoldedString::Text(
                    (*name).to_owned(),
                )),
                template_sites: Vec::new(),
            }),
        });
    }
    PublicSemanticInterface {
        module_origin,
        export_bindings,
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations,
        reusable_evidence: vec![PublicEvidenceRecord {
            identity: CanonicalEvidenceIdentity::new(
                CanonicalTypeIdentity::string(),
                CanonicalTraitIdentity::Core(CanonicalCoreTraitIdentity::Displayable),
            ),
            ownership: PublicEvidenceOwnership::SourceCanonical,
            requirement_mappings: Vec::new(),
        }],
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    }
}

fn alias_provider(prefix: &str, name: &str) -> PublicSemanticInterface {
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local(prefix),
        format!("{prefix}/@mod.moth"),
        ModuleRootRole::Normal,
    );
    let origin = OriginDeclarationId::Type(OriginTypeId::new(
        module_origin.clone(),
        name.to_owned(),
        OriginTypeCategory::TransparentAlias,
    ));
    PublicSemanticInterface {
        module_origin: module_origin.clone(),
        export_bindings: vec![ExportBinding::new(
            module_origin,
            PublicExportRoute::ROOT,
            name.to_owned(),
            origin.clone(),
        )],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![PublicDeclarationRecord {
            origin,
            synthetic_interface_provenance: Default::default(),
            semantics: PublicDeclarationSemantics::TransparentAlias(PublicAliasSemantics {
                target_type_identity: CanonicalTypeIdentity::string(),
            }),
        }],
        reusable_evidence: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    }
}

fn trait_provider(prefix: &str, name: &str) -> PublicSemanticInterface {
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local(prefix),
        format!("{prefix}/@mod.moth"),
        ModuleRootRole::Normal,
    );
    let origin =
        OriginDeclarationId::Trait(OriginTraitId::new(module_origin.clone(), name.to_owned()));
    PublicSemanticInterface {
        module_origin: module_origin.clone(),
        export_bindings: vec![ExportBinding::new(
            module_origin,
            PublicExportRoute::ROOT,
            name.to_owned(),
            origin.clone(),
        )],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![PublicDeclarationRecord {
            origin,
            synthetic_interface_provenance: Default::default(),
            semantics: PublicDeclarationSemantics::Trait(PublicTraitSemantics {
                requirements: Vec::new(),
                incompatibilities: Vec::new(),
            }),
        }],
        reusable_evidence: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    }
}

fn struct_provider_with_receiver_method() -> PublicSemanticInterface {
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("shapes"),
        "shapes/@mod.moth".to_string(),
        ModuleRootRole::Normal,
    );
    let box_origin = OriginTypeId::new(
        module_origin.clone(),
        "Box".to_owned(),
        OriginTypeCategory::Custom,
    );
    let method_origin = OriginFunctionId::new_receiver(
        module_origin.clone(),
        "size".to_owned(),
        box_origin.clone(),
    );
    PublicSemanticInterface {
        module_origin: module_origin.clone(),
        export_bindings: vec![ExportBinding::new(
            module_origin.clone(),
            PublicExportRoute::ROOT,
            "Box".to_owned(),
            OriginDeclarationId::Type(box_origin.clone()),
        )],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![PublicDeclarationRecord {
            origin: OriginDeclarationId::Type(box_origin),
            synthetic_interface_provenance: Default::default(),
            semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
                generic_parameters: Vec::new(),
                fields: Vec::new(),
                variants: Vec::new(),
                receiver_methods: vec![PublicReceiverMethodSemantics {
                    constraints: Default::default(),
                    evaluation: CallableEvaluation::Runtime,
                    method_origin: method_origin.clone(),
                    category: PublicReceiverMethodCategory::ConcreteLocal,
                    parameters: Vec::new(),
                    return_contract: PublicCallableReturnContract::Returns {
                        success: Vec::new(),
                        error: None,
                    },
                }],
            }),
        }],
        reusable_evidence: Vec::new(),
        ordered_call_descriptors: Vec::new(),
        concrete_call_summaries: vec![ConcreteCallSummaryRecord {
            origin: method_origin,
            summary: PublicCallSummary {
                parameters: Vec::new(),
                return_alias: FunctionReturnAliasSummary::Known(Box::new(
                    TypedCallAllocationFacts {
                        success: Lane::Returning(Product::default()),
                        ..Default::default()
                    },
                )),
                escapes_builtin_failure: false,
                uses_fast_semantics: false,
                may_trap: false,
                may_fail: false,
                may_suspend: false,
            },
        }],
    }
}

fn provider_selection_entry(
    export_name: StringId,
    source_name: StringId,
    shell: DependencyShellId,
    diagnostic_path: PathId,
) -> PublicExportEntry {
    PublicExportEntry {
        route: None,
        export_name,
        target: PublicExportTarget::ProviderSelection {
            selection: DependencySelectionId::new(shell, 0),
            source_name,
            diagnostic_path,
        },
    }
}

fn binding_provider(registry: &mut ExternalPackageRegistry) -> PublicSemanticInterface {
    binding_provider_with_members(registry, &[("BOUND", 5_100)])
}

fn binding_provider_with_members(
    registry: &mut ExternalPackageRegistry,
    members: &[(&str, u32)],
) -> PublicSemanticInterface {
    let package_id = registry
        .register_package(
            "@builder/test/provider_binding",
            crate::builder_surface::PackageOrigin::Builder,
        )
        .expect("binding provider package should register");
    let mut binding_exports = Vec::new();
    for &(name, id) in members {
        let symbol_id = ExternalConstantId(id);
        registry
            .register_constant_at_path(
                package_id,
                ExternalSymbolPath::from_single(name),
                symbol_id,
                ExternalConstantDef {
                    name: name.to_owned(),
                    data_type: ExternalAbiType::Fixed(FixedScalar::I32).into(),
                    value: ExternalConstantValue::Fixed(
                        FixedScalarValue::signed(FixedScalar::I32, 1).expect("one fits I32"),
                    ),
                },
            )
            .expect("binding provider constant should register");
        binding_exports.push((name, symbol_id));
    }

    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("binding-provider"),
        "binding-provider/@mod.moth".to_owned(),
        ModuleRootRole::Normal,
    );
    PublicSemanticInterface {
        module_origin: module_origin.clone(),
        export_bindings: Vec::new(),
        export_diagnostic_provenance: Vec::new(),
        binding_exports: binding_exports
            .into_iter()
            .map(|(name, symbol_id)| PublicBindingExport {
                exporting_module: module_origin.clone(),
                route: PublicExportRoute::ROOT,
                public_name: name.to_owned(),
                target: registry
                    .canonical_symbol_identity(ExternalSymbolId::Constant(symbol_id))
                    .expect("registered binding should have a canonical identity"),
            })
            .collect(),
        declarations: Vec::new(),
        reusable_evidence: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    }
}

fn single_file_module_symbols(
    dependencies: Vec<RetainedDependencyClause>,
    dependency_selections: Vec<DependencySelection>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> ModuleSymbols {
    let mut module_symbols = ModuleSymbols::empty();
    let source_file = intern_path(&["src", "@entry.moth"], string_table, path_fork);
    module_symbols.module_file_paths.insert(source_file);
    module_symbols
        .file_dependency_clauses_by_source
        .insert(source_file, dependencies);
    module_symbols
        .dependency_selections_by_source
        .insert(source_file, dependency_selections);
    module_symbols
}

fn bind_environment(
    provider_dependencies: &SourceProviderDependencySet<'_>,
    module_symbols: &mut ModuleSymbols,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<
    crate::compiler_frontend::headers::binding_environment::HeaderBindingEnvironment,
    HeaderPreparationFailure,
> {
    prepare_binding_environment(BindingEnvironmentInput {
        module_symbols,
        external_package_registry: &ExternalPackageRegistry::new(),
        external_imports: ExternalImportSourceResolutions::default(),
        source_provider_dependencies: provider_dependencies,
        source_files: &SourceDatabase::empty(),
        string_table,
        path_fork,
    })
}

#[test]
fn provider_selection_public_namespace_member_joins_declaration_surface() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let root_file = intern_path(
        &["facade", "@entry.moth"],
        &mut string_table,
        &mut path_fork,
    );
    let diagnostic_path = intern_path(&["provider", "CONST_0"], &mut string_table, &mut path_fork);
    let location = location_for(&["facade", "@entry.moth"], &mut string_table);
    let export_name = string_table.intern("PUBLIC_CONST");
    let source_name = string_table.intern("CONST_0");
    let shell = DependencyShellId::new(SourceId::from_index(0), 0);
    let provider = constant_provider("provider", &["CONST_0"]);
    let provider_dependencies = SourceProviderDependencySet::new(vec![SourceProviderDependency {
        kind: ProviderDependencyKind::Authored {
            shell,
            route: PublicExportRoute::ROOT,
        },
        interface: &provider,
    }])
    .expect("provider shell should resolve");
    let registry = ExternalPackageRegistry::new();
    let external_imports = ExternalImportSourceResolutions::default();
    let module_symbols = ModuleSymbols::empty();
    let expected_local_path = path_fork
        .try_intern_child(root_file, export_name)
        .expect("test path fits");
    let mut builder = BindingEnvironmentBuilder {
        module_symbols: &module_symbols,
        external_package_registry: &registry,
        external_imports,
        source_provider_dependencies: &provider_dependencies,
        source_files: &SourceDatabase::empty(),
        path_fork: &mut path_fork,
        string_table: &mut string_table,
        environment: Default::default(),
        provider_semantics_registered: Default::default(),
    };
    let mut file_visibility = FileVisibility::default();
    let mut exported_entries = FxHashSet::default();
    exported_entries.insert(provider_selection_entry(
        export_name,
        source_name,
        shell,
        diagnostic_path,
    ));

    let record = builder
        .build_public_export_namespace_record(
            &mut file_visibility,
            &root_file,
            &exported_entries,
            Some(location),
        )
        .expect("provider-backed public export should build a namespace member");

    let Some(NamespaceValueMember::SourceDeclaration(SourceDeclarationTarget::Imported {
        origin,
        local_path,
    })) = record.value_members.get(&export_name)
    else {
        panic!("provider declaration should be a source declaration namespace member");
    };
    assert_eq!(local_path, &expected_local_path);
    assert_eq!(
        builder
            .environment
            .imported_declarations_by_local_path
            .get(local_path),
        Some(origin)
    );
}

#[test]
fn provider_selection_namespace_prefers_source_name_over_facade_alias() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let root_file = intern_path(
        &["facade", "@entry.moth"],
        &mut string_table,
        &mut path_fork,
    );
    let diagnostic_path = intern_path(&["provider", "SOURCE"], &mut string_table, &mut path_fork);
    let location = location_for(&["facade", "@entry.moth"], &mut string_table);
    let export_name = string_table.intern("ALIAS");
    let source_name = string_table.intern("SOURCE");
    let shell = DependencyShellId::new(SourceId::from_index(0), 0);
    let provider = constant_provider("provider", &["SOURCE", "ALIAS"]);
    let provider_dependencies = SourceProviderDependencySet::new(vec![SourceProviderDependency {
        kind: ProviderDependencyKind::Authored {
            shell,
            route: PublicExportRoute::ROOT,
        },
        interface: &provider,
    }])
    .expect("provider shell should resolve");
    let registry = ExternalPackageRegistry::new();
    let external_imports = ExternalImportSourceResolutions::default();
    let module_symbols = ModuleSymbols::empty();
    let mut builder = BindingEnvironmentBuilder {
        module_symbols: &module_symbols,
        external_package_registry: &registry,
        external_imports,
        source_provider_dependencies: &provider_dependencies,
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        environment: Default::default(),
        path_fork: &mut path_fork,
        provider_semantics_registered: Default::default(),
    };
    let mut file_visibility = FileVisibility::default();
    let mut exported_entries = FxHashSet::default();
    exported_entries.insert(provider_selection_entry(
        export_name,
        source_name,
        shell,
        diagnostic_path,
    ));

    let record = builder
        .build_public_export_namespace_record(
            &mut file_visibility,
            &root_file,
            &exported_entries,
            Some(location),
        )
        .expect("ambiguous provider namespace export should build");
    let Some(NamespaceValueMember::SourceDeclaration(SourceDeclarationTarget::Imported {
        origin,
        ..
    })) = record.value_members.get(&export_name)
    else {
        panic!("ambiguous declaration export should resolve to a provider declaration");
    };
    let OriginDeclarationId::Constant(origin) = origin else {
        panic!("test provider exports should resolve to a constant declaration");
    };
    assert_eq!(origin.defining_name(), "SOURCE");
}

#[test]
fn provider_selection_public_namespace_member_joins_binding_surface() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let root_file = intern_path(
        &["facade", "@entry.moth"],
        &mut string_table,
        &mut path_fork,
    );
    let diagnostic_path = intern_path(&["provider", "BOUND"], &mut string_table, &mut path_fork);
    let location = location_for(&["facade", "@entry.moth"], &mut string_table);
    let export_name = string_table.intern("PUBLIC_BOUND");
    let source_name = string_table.intern("BOUND");
    let shell = DependencyShellId::new(SourceId::from_index(0), 0);
    let mut registry = ExternalPackageRegistry::new();
    let provider = binding_provider(&mut registry);
    let provider_dependencies = SourceProviderDependencySet::new(vec![SourceProviderDependency {
        kind: ProviderDependencyKind::Authored {
            shell,
            route: PublicExportRoute::ROOT,
        },
        interface: &provider,
    }])
    .expect("provider shell should resolve");
    let external_imports = ExternalImportSourceResolutions::default();
    let module_symbols = ModuleSymbols::empty();
    let mut builder = BindingEnvironmentBuilder {
        module_symbols: &module_symbols,
        external_package_registry: &registry,
        external_imports,
        source_provider_dependencies: &provider_dependencies,
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
        environment: Default::default(),
        provider_semantics_registered: Default::default(),
    };
    let mut file_visibility = FileVisibility::default();
    let mut exported_entries = FxHashSet::default();
    exported_entries.insert(provider_selection_entry(
        export_name,
        source_name,
        shell,
        diagnostic_path,
    ));

    let record = builder
        .build_public_export_namespace_record(
            &mut file_visibility,
            &root_file,
            &exported_entries,
            Some(location),
        )
        .expect("provider-backed binding export should build a namespace member");

    assert!(matches!(
        record.value_members.get(&export_name),
        Some(NamespaceValueMember::ExternalSymbol(
            ExternalSymbolId::Constant(_)
        ))
    ));
}

#[test]
fn provider_selection_namespace_binding_prefers_source_name_over_facade_alias() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let root_file = intern_path(
        &["facade", "@entry.moth"],
        &mut string_table,
        &mut path_fork,
    );
    let diagnostic_path = intern_path(&["provider", "SOURCE"], &mut string_table, &mut path_fork);
    let location = location_for(&["facade", "@entry.moth"], &mut string_table);
    let export_name = string_table.intern("ALIAS");
    let source_name = string_table.intern("SOURCE");
    let shell = DependencyShellId::new(SourceId::from_index(0), 0);
    let mut registry = ExternalPackageRegistry::new();
    let provider =
        binding_provider_with_members(&mut registry, &[("SOURCE", 5_101), ("ALIAS", 5_102)]);
    let provider_dependencies = SourceProviderDependencySet::new(vec![SourceProviderDependency {
        kind: ProviderDependencyKind::Authored {
            shell,
            route: PublicExportRoute::ROOT,
        },
        interface: &provider,
    }])
    .expect("provider shell should resolve");
    let external_imports = ExternalImportSourceResolutions::default();
    let module_symbols = ModuleSymbols::empty();
    let mut builder = BindingEnvironmentBuilder {
        module_symbols: &module_symbols,
        external_package_registry: &registry,
        external_imports,
        source_provider_dependencies: &provider_dependencies,
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
        environment: Default::default(),
        provider_semantics_registered: Default::default(),
    };
    let mut file_visibility = FileVisibility::default();
    let mut exported_entries = FxHashSet::default();
    exported_entries.insert(provider_selection_entry(
        export_name,
        source_name,
        shell,
        diagnostic_path,
    ));

    let record = builder
        .build_public_export_namespace_record(
            &mut file_visibility,
            &root_file,
            &exported_entries,
            Some(location),
        )
        .expect("ambiguous provider binding export should build");
    let expected = registry
        .resolve_package_symbol("@builder/test/provider_binding", "SOURCE")
        .expect("source binding should be registered");
    assert!(matches!(
        record.value_members.get(&export_name),
        Some(NamespaceValueMember::ExternalSymbol(symbol_id)) if *symbol_id == expected
    ));
}

#[test]
fn provider_selection_public_namespace_member_rejects_missing_shell() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let root_file = intern_path(
        &["facade", "@entry.moth"],
        &mut string_table,
        &mut path_fork,
    );
    let diagnostic_path = intern_path(&["provider", "CONST_0"], &mut string_table, &mut path_fork);
    let location = location_for(&["facade", "@entry.moth"], &mut string_table);
    let export_name = string_table.intern("PUBLIC_CONST");
    let source_name = string_table.intern("CONST_0");
    let shell = DependencyShellId::new(SourceId::from_index(0), 7);
    let provider_dependencies = SourceProviderDependencySet::default();
    let registry = ExternalPackageRegistry::new();
    let external_imports = ExternalImportSourceResolutions::default();
    let module_symbols = ModuleSymbols::empty();
    let mut builder = BindingEnvironmentBuilder {
        module_symbols: &module_symbols,
        external_package_registry: &registry,
        external_imports,
        source_provider_dependencies: &provider_dependencies,
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
        environment: Default::default(),
        provider_semantics_registered: Default::default(),
    };
    let mut file_visibility = FileVisibility::default();
    let mut exported_entries = FxHashSet::default();
    exported_entries.insert(provider_selection_entry(
        export_name,
        source_name,
        shell,
        diagnostic_path,
    ));

    let error = builder
        .build_public_export_namespace_record(
            &mut file_visibility,
            &root_file,
            &exported_entries,
            Some(location),
        )
        .expect_err("missing provider shell should remain an internal error");
    match error {
        BindingEnvironmentError::Internal(error) => {
            assert!(error.message.contains("has no resolved provider"));
        }
        BindingEnvironmentError::Diagnostic(diagnostic) => {
            panic!("missing provider shell became a source diagnostic: {diagnostic:?}");
        }
    }
}

#[test]
fn provider_selection_public_namespace_member_rejects_missing_member() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let root_file = intern_path(
        &["facade", "@entry.moth"],
        &mut string_table,
        &mut path_fork,
    );
    let diagnostic_path = intern_path(&["provider", "MISSING"], &mut string_table, &mut path_fork);
    let location = location_for(&["facade", "@entry.moth"], &mut string_table);
    let export_name = string_table.intern("PUBLIC_CONST");
    let source_name = string_table.intern("MISSING");
    let shell = DependencyShellId::new(SourceId::from_index(0), 0);
    let provider = constant_provider("provider", &["CONST_0"]);
    let provider_dependencies = SourceProviderDependencySet::new(vec![SourceProviderDependency {
        kind: ProviderDependencyKind::Authored {
            shell,
            route: PublicExportRoute::ROOT,
        },
        interface: &provider,
    }])
    .expect("provider shell should resolve");
    let registry = ExternalPackageRegistry::new();
    let external_imports = ExternalImportSourceResolutions::default();
    let module_symbols = ModuleSymbols::empty();
    let mut builder = BindingEnvironmentBuilder {
        module_symbols: &module_symbols,
        external_package_registry: &registry,
        external_imports,
        source_provider_dependencies: &provider_dependencies,
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
        environment: Default::default(),
        provider_semantics_registered: Default::default(),
    };
    let mut file_visibility = FileVisibility::default();
    let mut exported_entries = FxHashSet::default();
    exported_entries.insert(provider_selection_entry(
        export_name,
        source_name,
        shell,
        diagnostic_path,
    ));

    let error = builder
        .build_public_export_namespace_record(
            &mut file_visibility,
            &root_file,
            &exported_entries,
            Some(location),
        )
        .expect_err("missing provider member should remain an internal error");
    match error {
        BindingEnvironmentError::Internal(error) => {
            assert!(error.message.contains("has no exported provider member"));
        }
        BindingEnvironmentError::Diagnostic(diagnostic) => {
            panic!("missing provider member became a source diagnostic: {diagnostic:?}");
        }
    }
}

#[test]
fn namespace_and_direct_selection_share_provider_semantics() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let provider = constant_provider("provider", &["const_0", "const_1"]);

    let mut dependency_selections = Vec::new();
    let mut direct_selection = test_dependency(intern_path(
        &["provider"],
        &mut string_table,
        &mut path_fork,
    ));
    direct_selection.dependency.dependency_shell_id =
        DependencyShellId::new(SourceId::from_index(0), 0);
    add_selection(
        &mut direct_selection,
        &mut dependency_selections,
        "const_0",
        None,
        &mut string_table,
    );
    let mut namespace = test_dependency(intern_path(
        &["provider"],
        &mut string_table,
        &mut path_fork,
    ));
    namespace.dependency.dependency_shell_id = DependencyShellId::new(SourceId::from_index(0), 1);

    let mut module_symbols = single_file_module_symbols(
        vec![direct_selection, namespace],
        dependency_selections,
        &mut string_table,
        &mut path_fork,
    );
    let provider_dependencies = SourceProviderDependencySet::new(vec![
        SourceProviderDependency {
            kind: ProviderDependencyKind::Authored {
                shell: DependencyShellId::new(SourceId::from_index(0), 0),
                route: PublicExportRoute::ROOT,
            },
            interface: &provider,
        },
        SourceProviderDependency {
            kind: ProviderDependencyKind::Authored {
                shell: DependencyShellId::new(SourceId::from_index(0), 1),
                route: PublicExportRoute::ROOT,
            },
            interface: &provider,
        },
    ])
    .expect("two shells should collapse to one provider");

    let environment = bind_environment(
        &provider_dependencies,
        &mut module_symbols,
        &mut string_table,
        &mut path_fork,
    )
    .expect("direct-selection and namespace dependencies should bind");

    assert_eq!(environment.imported_declarations_by_origin.len(), 2);
    assert_eq!(
        environment.imported_evidence_by_identity.len(),
        1,
        "direct-selection and namespace dependencies must share one evidence record"
    );
    assert!(environment.imported_call_summaries_by_origin.is_empty());
}

#[test]
fn two_aliases_of_one_declaration_retain_one_record() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let provider = constant_provider("provider", &["CONST_0"]);

    let mut dependency_selections = Vec::new();
    let mut first = test_dependency(intern_path(
        &["provider"],
        &mut string_table,
        &mut path_fork,
    ));
    first.dependency.dependency_shell_id = DependencyShellId::new(SourceId::from_index(0), 0);
    add_selection(
        &mut first,
        &mut dependency_selections,
        "CONST_0",
        Some("first_alias"),
        &mut string_table,
    );
    let mut second = test_dependency(intern_path(
        &["provider"],
        &mut string_table,
        &mut path_fork,
    ));
    second.dependency.dependency_shell_id = DependencyShellId::new(SourceId::from_index(0), 1);
    add_selection(
        &mut second,
        &mut dependency_selections,
        "CONST_0",
        Some("second_alias"),
        &mut string_table,
    );

    let mut module_symbols = single_file_module_symbols(
        vec![first, second],
        dependency_selections,
        &mut string_table,
        &mut path_fork,
    );
    let provider_dependencies = SourceProviderDependencySet::new(vec![
        SourceProviderDependency {
            kind: ProviderDependencyKind::Authored {
                shell: DependencyShellId::new(SourceId::from_index(0), 0),
                route: PublicExportRoute::ROOT,
            },
            interface: &provider,
        },
        SourceProviderDependency {
            kind: ProviderDependencyKind::Authored {
                shell: DependencyShellId::new(SourceId::from_index(0), 1),
                route: PublicExportRoute::ROOT,
            },
            interface: &provider,
        },
    ])
    .expect("two shells should collapse to one provider");

    let environment = bind_environment(
        &provider_dependencies,
        &mut module_symbols,
        &mut string_table,
        &mut path_fork,
    )
    .expect("two aliases of one declaration should bind");

    assert_eq!(
        environment.imported_declarations_by_origin.len(),
        1,
        "two aliases must retain one semantic record"
    );
    assert_eq!(environment.imported_declarations_by_local_path.len(), 1);
    let local_origin = environment
        .imported_declarations_by_local_path
        .values()
        .next()
        .expect("one local alias path");
    assert!(
        environment
            .imported_declarations_by_origin
            .contains_key(local_origin)
    );
}

#[test]
fn missing_provider_record_fails_deterministically() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let provider = constant_provider("provider", &["CONST_0"]);

    let mut missing = test_dependency(intern_path(
        &["provider"],
        &mut string_table,
        &mut path_fork,
    ));
    missing.dependency.dependency_shell_id = DependencyShellId::new(SourceId::from_index(0), 0);
    let mut dependency_selections = Vec::new();
    add_selection(
        &mut missing,
        &mut dependency_selections,
        "MISSING",
        None,
        &mut string_table,
    );
    let expected_source_span = dependency_selections[0].source_span;
    let expected_requested_path = path_fork
        .try_intern_child(missing.dependency.path, string_table.intern("MISSING"))
        .expect("test path fits");

    let mut module_symbols = single_file_module_symbols(
        vec![missing],
        dependency_selections,
        &mut string_table,
        &mut path_fork,
    );
    let provider_dependencies = SourceProviderDependencySet::new(vec![SourceProviderDependency {
        kind: ProviderDependencyKind::Authored {
            shell: DependencyShellId::new(SourceId::from_index(0), 0),
            route: PublicExportRoute::ROOT,
        },
        interface: &provider,
    }])
    .expect("one shell should register");

    let failure = bind_environment(
        &provider_dependencies,
        &mut module_symbols,
        &mut string_table,
        &mut path_fork,
    )
    .expect_err("a missing provider record must fail binding deterministically");
    let diagnostics = failure_diagnostics(failure);
    let diagnostic = diagnostics
        .first()
        .expect("expected one missing provider record diagnostic");
    let facts = diagnostic
        .family_view::<NotExportedByPublicSurfaceView>()
        .expect("expected a public-surface export diagnostic");
    assert_eq!(
        facts.requested_path, expected_requested_path,
        "diagnostic should retain the logical selected dependency path",
    );
    assert_eq!(primary_span(diagnostic), Some(expected_source_span));
}

fn qualified_occurrence(
    clause_dependency: RetainedDependencyPath,
    selected: &str,
    string_table: &mut StringTable,
) -> QualifiedReferenceOccurrence {
    QualifiedReferenceOccurrence {
        owning_header_index: Some(0),
        dependency: clause_dependency,
        selected: string_table.intern(selected),
        selected_span: SourceSpan::new(SourceId::from_index(0), LocalSpan::source_start()),
        demand: HeaderExpressionDemand::Required,
    }
}

fn single_file_occurrences(
    occurrences: Vec<QualifiedReferenceOccurrence>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> (ModuleSymbols, PathId) {
    let mut module_symbols = ModuleSymbols::empty();
    let source_file = intern_path(&["src", "@entry.moth"], string_table, path_fork);
    module_symbols.module_file_paths.insert(source_file);
    module_symbols
        .qualified_references_by_source
        .insert(source_file, occurrences);
    (module_symbols, source_file)
}

#[test]
fn qualified_occurrence_binds_provider_target_without_publishing_a_name() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let provider = constant_provider("provider", &["CONST_0"]);
    let provider_path = intern_path(&["provider"], &mut string_table, &mut path_fork);
    let mut dependency = test_dependency(provider_path).dependency;
    dependency.dependency_shell_id = DependencyShellId::new(SourceId::from_index(0), 0);
    let occurrence = qualified_occurrence(dependency, "CONST_0", &mut string_table);
    let selected_name = occurrence.selected;
    let (mut module_symbols, source_file) =
        single_file_occurrences(vec![occurrence], &mut string_table, &mut path_fork);
    let expected_local_path = path_fork
        .try_intern_child(provider_path, selected_name)
        .expect("test path fits");
    let provider_dependencies = SourceProviderDependencySet::new(vec![SourceProviderDependency {
        kind: ProviderDependencyKind::Authored {
            shell: DependencyShellId::new(SourceId::from_index(0), 0),
            route: PublicExportRoute::ROOT,
        },
        interface: &provider,
    }])
    .expect("one shell should register");

    let environment = bind_environment(
        &provider_dependencies,
        &mut module_symbols,
        &mut string_table,
        &mut path_fork,
    )
    .expect("a provider occurrence must bind");

    let resolved = environment
        .qualified_reference_target(SourceId::from_index(0), occurrence_path_syntax())
        .expect("the occurrence must be retained in the per-occurrence lookup");
    assert_eq!(
        resolved.target,
        crate::compiler_frontend::headers::binding_environment::ResolvedQualifiedTarget::Imported {
            origin: provider.declarations[0].origin.clone(),
            local_path: expected_local_path,
        },
        "the occurrence retains the provider origin and imported declaration path"
    );
    assert!(
        environment
            .imported_declarations_by_local_path
            .contains_key(&expected_local_path),
        "AST projection needs the imported path provenance"
    );

    let visibility = environment
        .visibility_for(&source_file)
        .expect("the occurrence's file has visibility");
    assert!(
        !visibility.visible_source_names.contains_key(&selected_name),
        "a qualified occurrence must not install a visible local name"
    );
    assert!(
        visibility.visible_source_names.is_empty(),
        "the occurrence file declares no other name"
    );
}

#[test]
fn missing_qualified_provider_member_reports_the_clause_diagnostic() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let provider = constant_provider("provider", &["CONST_0"]);
    let provider_path = intern_path(&["provider"], &mut string_table, &mut path_fork);
    let mut dependency = test_dependency(provider_path).dependency;
    dependency.dependency_shell_id = DependencyShellId::new(SourceId::from_index(0), 0);
    let occurrence = qualified_occurrence(dependency, "MISSING", &mut string_table);
    let expected_selected_span = occurrence.selected_span;
    let expected_requested_path = path_fork
        .try_intern_child(provider_path, string_table.intern("MISSING"))
        .expect("test path fits");
    let (mut module_symbols, _source_file) =
        single_file_occurrences(vec![occurrence], &mut string_table, &mut path_fork);
    let provider_dependencies = SourceProviderDependencySet::new(vec![SourceProviderDependency {
        kind: ProviderDependencyKind::Authored {
            shell: DependencyShellId::new(SourceId::from_index(0), 0),
            route: PublicExportRoute::ROOT,
        },
        interface: &provider,
    }])
    .expect("one shell should register");

    let failure = bind_environment(
        &provider_dependencies,
        &mut module_symbols,
        &mut string_table,
        &mut path_fork,
    )
    .expect_err("a missing provider member must fail occurrence binding");
    let diagnostics = failure_diagnostics(failure);
    let diagnostic = diagnostics
        .first()
        .expect("expected one missing provider member diagnostic");
    let facts = diagnostic
        .family_view::<NotExportedByPublicSurfaceView>()
        .expect("expected the clause-form public-surface diagnostic");
    assert_eq!(
        facts.requested_path, expected_requested_path,
        "the occurrence uses the same selected path identity as the clause form"
    );
    assert_eq!(primary_span(diagnostic), Some(expected_selected_span));
}

fn occurrence_path_syntax() -> crate::compiler_frontend::paths::path_syntax::PathSyntaxId {
    crate::compiler_frontend::paths::path_syntax::PathSyntaxId::NONE
}

#[derive(Clone, Copy)]
enum LocalOccurrenceKind {
    ReceiverMethod,
    TypeAlias,
    Trait,
    Struct,
    Choice,
}

fn bind_local_source_occurrence(
    selected: &str,
    kind: LocalOccurrenceKind,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> (
    Result<
        crate::compiler_frontend::headers::binding_environment::HeaderBindingEnvironment,
        HeaderPreparationFailure,
    >,
    SourceSpan,
    PathId,
) {
    let helper = intern_path(&["src", "helper.moth"], string_table, path_fork);
    let selected_name = string_table.intern(selected);
    let selected_path = path_fork
        .try_intern_child(helper, selected_name)
        .expect("test path fits");
    let occurrence =
        qualified_occurrence(test_dependency(helper).dependency, selected, string_table);
    let expected_span = occurrence.selected_span;
    let (mut module_symbols, _source_file) =
        single_file_occurrences(vec![occurrence], string_table, path_fork);
    module_symbols
        .dependency_bindable_source_symbol_paths
        .insert(selected_path);
    match kind {
        LocalOccurrenceKind::ReceiverMethod => {
            module_symbols.receiver_method_paths.insert(selected_path);
        }
        LocalOccurrenceKind::TypeAlias => {
            module_symbols.type_alias_paths.insert(selected_path);
        }
        LocalOccurrenceKind::Trait => {
            module_symbols.trait_paths.insert(selected_path);
        }
        LocalOccurrenceKind::Struct | LocalOccurrenceKind::Choice => {}
    }

    let provider_dependencies = SourceProviderDependencySet::default();
    let result = bind_environment(
        &provider_dependencies,
        &mut module_symbols,
        string_table,
        path_fork,
    );
    (result, expected_span, selected_path)
}

#[test]
fn qualified_occurrence_rejects_source_receiver_method_like_a_clause() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (result, expected_span, _) = bind_local_source_occurrence(
        "tick",
        LocalOccurrenceKind::ReceiverMethod,
        &mut string_table,
        &mut path_fork,
    );
    let failure = result.expect_err("a receiver method is not independently bindable");
    let diagnostics = failure_diagnostics(failure);
    let diagnostic = diagnostics
        .first()
        .expect("expected one receiver-method diagnostic");
    assert!(
        diagnostic
            .family_view::<InvalidReceiverDeclarationView>()
            .is_some(),
        "expected the clause-form receiver-method diagnostic, got {}",
        diagnostic.descriptor().code
    );
    assert_eq!(primary_span(diagnostic), Some(expected_span));
}

#[test]
fn qualified_occurrence_rejects_source_type_alias_as_a_value() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (result, expected_span, _) = bind_local_source_occurrence(
        "Names",
        LocalOccurrenceKind::TypeAlias,
        &mut string_table,
        &mut path_fork,
    );
    let failure = result.expect_err("a type alias is not a value");
    let diagnostics = failure_diagnostics(failure);
    let diagnostic = diagnostics
        .first()
        .expect("expected one type-alias namespace diagnostic");
    assert!(
        diagnostic.family_view::<TypeUsedAsValueView>().is_some(),
        "expected type-used-as-value, got {}",
        diagnostic.descriptor().code
    );
    assert_eq!(primary_span(diagnostic), Some(expected_span));
}

#[test]
fn qualified_occurrence_rejects_source_trait_as_a_value() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (result, expected_span, _) = bind_local_source_occurrence(
        "Drawable",
        LocalOccurrenceKind::Trait,
        &mut string_table,
        &mut path_fork,
    );
    let failure = result.expect_err("a trait is not a value");
    let diagnostics = failure_diagnostics(failure);
    let diagnostic = diagnostics
        .first()
        .expect("expected one trait-name diagnostic");
    assert!(
        diagnostic
            .family_view::<TraitNameUsedAsTypeView>()
            .is_some(),
        "expected trait-name-used-as-type, got {}",
        diagnostic.descriptor().code
    );
    assert_eq!(primary_span(diagnostic), Some(expected_span));
}

#[test]
fn qualified_occurrence_keeps_nominal_constructor_targets() {
    for kind in [LocalOccurrenceKind::Struct, LocalOccurrenceKind::Choice] {
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let (result, _, selected_path) =
            bind_local_source_occurrence("Point", kind, &mut string_table, &mut path_fork);
        let environment = result.expect("a nominal type constructor target must bind");
        let resolved = environment
            .qualified_reference_target(SourceId::from_index(0), occurrence_path_syntax())
            .expect("the nominal occurrence must retain its target");
        assert_eq!(
            resolved.target,
            crate::compiler_frontend::headers::binding_environment::ResolvedQualifiedTarget::Source {
                declaration_path: selected_path,
            },
            "the constructor keeps the ordinary source declaration target"
        );
    }
}

fn bind_provider_occurrence(
    provider: &PublicSemanticInterface,
    selected: &str,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> (
    Result<
        crate::compiler_frontend::headers::binding_environment::HeaderBindingEnvironment,
        HeaderPreparationFailure,
    >,
    SourceSpan,
) {
    let provider_path = intern_path(&["provider"], string_table, path_fork);
    let mut dependency = test_dependency(provider_path).dependency;
    dependency.dependency_shell_id = DependencyShellId::new(SourceId::from_index(0), 0);
    let occurrence = qualified_occurrence(dependency, selected, string_table);
    let expected_span = occurrence.selected_span;
    let (mut module_symbols, _source_file) =
        single_file_occurrences(vec![occurrence], string_table, path_fork);
    let provider_dependencies = SourceProviderDependencySet::new(vec![SourceProviderDependency {
        kind: ProviderDependencyKind::Authored {
            shell: DependencyShellId::new(SourceId::from_index(0), 0),
            route: PublicExportRoute::ROOT,
        },
        interface: provider,
    }])
    .expect("one provider shell should register");
    let result = bind_environment(
        &provider_dependencies,
        &mut module_symbols,
        string_table,
        path_fork,
    );
    (result, expected_span)
}

#[test]
fn qualified_occurrence_rejects_provider_type_alias_as_a_value() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let provider = alias_provider("provider", "Names");
    let (result, expected_span) =
        bind_provider_occurrence(&provider, "Names", &mut string_table, &mut path_fork);
    let failure = result.expect_err("a provider type alias is not a value");
    let diagnostics = failure_diagnostics(failure);
    let diagnostic = diagnostics
        .first()
        .expect("expected one type-alias namespace diagnostic");
    assert!(
        diagnostic.family_view::<TypeUsedAsValueView>().is_some(),
        "expected type-used-as-value, got {}",
        diagnostic.descriptor().code
    );
    assert_eq!(primary_span(diagnostic), Some(expected_span));
}

#[test]
fn qualified_occurrence_rejects_provider_trait_as_a_value() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let provider = trait_provider("provider", "Drawable");
    let (result, expected_span) =
        bind_provider_occurrence(&provider, "Drawable", &mut string_table, &mut path_fork);
    let failure = result.expect_err("a provider trait is not a value");
    let diagnostics = failure_diagnostics(failure);
    let diagnostic = diagnostics
        .first()
        .expect("expected one trait-name diagnostic");
    assert!(
        diagnostic
            .family_view::<TraitNameUsedAsTypeView>()
            .is_some(),
        "expected trait-name-used-as-type, got {}",
        diagnostic.descriptor().code
    );
    assert_eq!(primary_span(diagnostic), Some(expected_span));
}

#[test]
fn receiver_methods_reuse_summary_by_origin_storage() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let provider = struct_provider_with_receiver_method();

    let mut dependency_selections = Vec::new();
    let dependencies = (0..2)
        .map(|index| {
            let mut dependency =
                test_dependency(intern_path(&["shapes"], &mut string_table, &mut path_fork));
            dependency.dependency.dependency_shell_id =
                DependencyShellId::new(SourceId::from_index(0), index);
            add_selection(
                &mut dependency,
                &mut dependency_selections,
                "Box",
                None,
                &mut string_table,
            );
            dependency
        })
        .collect();
    let mut module_symbols = single_file_module_symbols(
        dependencies,
        dependency_selections,
        &mut string_table,
        &mut path_fork,
    );
    let provider_dependencies = SourceProviderDependencySet::new(
        (0..2)
            .map(|index| SourceProviderDependency {
                kind: ProviderDependencyKind::Authored {
                    shell: DependencyShellId::new(SourceId::from_index(0), index),
                    route: PublicExportRoute::ROOT,
                },
                interface: &provider,
            })
            .collect(),
    )
    .expect("two shells should collapse to one provider");

    let environment = bind_environment(
        &provider_dependencies,
        &mut module_symbols,
        &mut string_table,
        &mut path_fork,
    )
    .expect("receiver method dependencies should bind");

    assert_eq!(
        environment.imported_call_summaries_by_origin.len(),
        1,
        "receiver methods must reuse one summary by origin"
    );
    assert_eq!(
        environment.imported_functions_by_local_path.len(),
        1,
        "the repeated receiver contract must not duplicate the local function entry"
    );
}

#[test]
fn one_receiver_method_imported_through_two_aliases_has_one_visible_entry() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let provider = struct_provider_with_receiver_method();
    let entry_source = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);

    let mut dependency_selections = Vec::new();
    let dependencies = [("FirstBox", 0_u32), ("SecondBox", 1_u32)]
        .into_iter()
        .map(|(alias, shell_ordinal)| {
            // Distinct dependency paths mimic two bindings of one provider type; a shared path
            // would project both aliases onto one consumer-local path.
            let mut dependency = test_dependency(intern_path(
                &["shapes", alias],
                &mut string_table,
                &mut path_fork,
            ));
            dependency.dependency.dependency_shell_id =
                DependencyShellId::new(SourceId::from_index(0), shell_ordinal);
            add_selection(
                &mut dependency,
                &mut dependency_selections,
                "Box",
                Some(alias),
                &mut string_table,
            );
            dependency
        })
        .collect();
    let mut module_symbols = single_file_module_symbols(
        dependencies,
        dependency_selections,
        &mut string_table,
        &mut path_fork,
    );
    let provider_dependencies = SourceProviderDependencySet::new(
        (0..2)
            .map(|index| SourceProviderDependency {
                kind: ProviderDependencyKind::Authored {
                    shell: DependencyShellId::new(SourceId::from_index(0), index),
                    route: PublicExportRoute::ROOT,
                },
                interface: &provider,
            })
            .collect(),
    )
    .expect("two aliases of one provider should collapse to one provider");

    let environment = bind_environment(
        &provider_dependencies,
        &mut module_symbols,
        &mut string_table,
        &mut path_fork,
    )
    .expect("two aliases of one receiver type should bind");

    let visibility = environment
        .file_visibility_by_source
        .get(&entry_source)
        .expect("the entry file should have visibility");
    let method_name = string_table.intern("size");
    let methods = visibility
        .visible_receiver_methods
        .get(&method_name)
        .expect("the imported receiver method should be visible");
    assert_eq!(
        methods.len(),
        1,
        "one method origin imported through two aliases must produce one visible entry"
    );
    let mut method_path_for = |alias: &str| {
        let route_path = intern_path(&["shapes", alias], &mut string_table, &mut path_fork);
        let selected_path = path_fork
            .try_intern_child(route_path, string_table.intern("Box"))
            .expect("test path fits");
        path_fork
            .try_intern_child(selected_path, method_name)
            .expect("test path fits")
    };
    let first_alias_method = method_path_for("FirstBox");
    let second_alias_method = method_path_for("SecondBox");
    assert_eq!(
        *methods[0].target.local_path(),
        first_alias_method,
        "the visible entry should keep the first deterministic alias binding"
    );
    assert!(
        environment
            .imported_functions_by_local_path
            .contains_key(&first_alias_method)
            && environment
                .imported_functions_by_local_path
                .contains_key(&second_alias_method),
        "both alias method paths must keep their own callable contracts"
    );
}

#[test]
fn differing_provider_declarations_with_one_origin_fail_as_infrastructure_failure() {
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("shared"),
        "shared/@mod.moth".to_owned(),
        ModuleRootRole::Normal,
    );
    let origin =
        OriginDeclarationId::Constant(OriginConstantId::new(module_origin, "VALUE".to_owned()));
    let first = PublicDeclarationRecord {
        origin: origin.clone(),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Constant(PublicConstantSemantics {
            sites: Default::default(),
            type_identity: CanonicalTypeIdentity::string(),
            folded_value: PublicFoldedValue::String(OwnedFoldedString::Text("first".to_owned())),
            template_sites: Vec::new(),
        }),
    };
    let mut second = first.clone();
    let PublicDeclarationSemantics::Constant(second_constant) = &mut second.semantics else {
        unreachable!("declaration semantics is constant");
    };
    second_constant.folded_value =
        PublicFoldedValue::String(OwnedFoldedString::Text("second".to_owned()));

    let mut table = FxHashMap::default();
    super::super::builder::insert_agreed(&mut table, origin.clone(), &first, "declaration origin")
        .expect("first publisher should insert");
    let error =
        super::super::builder::insert_agreed(&mut table, origin, &second, "declaration origin")
            .expect_err("second publisher must disagree");
    assert!(error.message.contains("declaration origin"));
}

#[test]
fn differing_provider_summaries_with_one_origin_fail_as_infrastructure_failure() {
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("shared"),
        "shared/@mod.moth".to_owned(),
        ModuleRootRole::Normal,
    );
    let origin = OriginFunctionId::new_free(module_origin, "make".to_owned());
    let first = PublicCallSummary {
        parameters: Vec::new(),
        return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            success: Lane::Returning(Product::default()),
            ..Default::default()
        })),
        escapes_builtin_failure: false,
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: false,
        may_suspend: false,
    };
    let second = PublicCallSummary {
        parameters: Vec::new(),
        return_alias: FunctionReturnAliasSummary::Known(Box::default()),
        escapes_builtin_failure: false,
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: false,
        may_suspend: false,
    };

    let mut table = FxHashMap::default();
    super::super::builder::insert_agreed(&mut table, origin.clone(), &first, "summary origin")
        .expect("first publisher should insert");
    let error = super::super::builder::insert_agreed(&mut table, origin, &second, "summary origin")
        .expect_err("second publisher must disagree");
    assert!(error.message.contains("summary origin"));
}

#[test]
fn differing_evidence_records_with_one_identity_fail_as_infrastructure_failure() {
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("shared"),
        "shared/@mod.moth".to_owned(),
        ModuleRootRole::Normal,
    );
    let identity = CanonicalEvidenceIdentity::new(
        CanonicalTypeIdentity::string(),
        CanonicalTraitIdentity::Core(CanonicalCoreTraitIdentity::Displayable),
    );
    let first = PublicEvidenceRecord {
        identity: identity.clone(),
        ownership: PublicEvidenceOwnership::SourceCanonical,
        requirement_mappings: Vec::new(),
    };
    let mut second = first.clone();
    second.requirement_mappings.push(
        crate::compiler_frontend::public_interface::PublicEvidenceRequirementMapping {
            requirement_identity:
                crate::compiler_frontend::canonical_type_identity::StableTraitRequirementIdentity::new(
                    CanonicalTraitIdentity::Core(CanonicalCoreTraitIdentity::Displayable),
                    "show".to_owned(),
                ),
            method_origin: OriginFunctionId::new_free(module_origin, "show".to_owned()),
        },
    );

    let mut table = FxHashMap::default();
    super::super::builder::insert_agreed(&mut table, identity.clone(), &first, "evidence identity")
        .expect("first publisher should insert");
    let error =
        super::super::builder::insert_agreed(&mut table, identity, &second, "evidence identity")
            .expect_err("second publisher must disagree");
    assert!(error.message.contains("evidence identity"));
}

#[test]
fn occupied_agreement_insertion_borrows_without_cloning() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug)]
    struct CloneCounting(String, Arc<AtomicUsize>);

    impl PartialEq for CloneCounting {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    impl Eq for CloneCounting {}

    impl Clone for CloneCounting {
        fn clone(&self) -> Self {
            self.1.fetch_add(1, Ordering::Relaxed);
            Self(self.0.clone(), Arc::clone(&self.1))
        }
    }

    let clones = Arc::new(AtomicUsize::new(0));
    let first = CloneCounting("shared".to_owned(), Arc::clone(&clones));
    let equal = CloneCounting("shared".to_owned(), Arc::clone(&clones));
    let differing = CloneCounting("other".to_owned(), Arc::clone(&clones));

    let mut table = FxHashMap::default();
    super::super::builder::insert_agreed(&mut table, "key".to_owned(), &first, "clone counting")
        .expect("vacant insertion should clone once");
    assert_eq!(clones.load(Ordering::Relaxed), 1);

    super::super::builder::insert_agreed(&mut table, "key".to_owned(), &equal, "clone counting")
        .expect("occupied equal agreement should borrow");
    assert_eq!(
        clones.load(Ordering::Relaxed),
        1,
        "occupied agreement must not clone the candidate"
    );

    let error = super::super::builder::insert_agreed(
        &mut table,
        "key".to_owned(),
        &differing,
        "clone counting",
    )
    .expect_err("occupied disagreement must fail");
    assert!(error.message.contains("clone counting"));
    assert_eq!(
        clones.load(Ordering::Relaxed),
        1,
        "disagreement must not clone the candidate either"
    );
}

#[test]
fn retained_local_source_edge_must_reference_prepared_compiler_slot() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_file = intern_path(&["src", "@entry.moth"], &mut string_table, &mut path_fork);
    let dependency_path = intern_path(&["helper"], &mut string_table, &mut path_fork);
    let mut dependency = test_dependency(dependency_path);
    dependency.dependency.local_source_id = Some(SourceId::from_index(1));

    let mut module_symbols = ModuleSymbols::empty();
    module_symbols.module_file_paths.insert(source_file);
    module_symbols
        .file_dependency_clauses_by_source
        .insert(source_file, vec![dependency]);

    let failure = prepare_binding_environment(BindingEnvironmentInput {
        module_symbols: &mut module_symbols,
        external_package_registry: &ExternalPackageRegistry::new(),
        external_imports: ExternalImportSourceResolutions::default(),
        source_provider_dependencies: &Default::default(),
        source_files: &SourceDatabase::empty(),
        string_table: &mut string_table,
        path_fork: &mut path_fork,
    })
    .expect_err("a retained local edge with no source slot must fail closed");

    let error = primary_infrastructure_error(&failure)
        .expect("missing retained source identity should be an infrastructure error");
    assert!(
        error.message.contains("missing source identity"),
        "unexpected retained-edge validation error: {error:?}"
    );
}

#[test]
fn retained_local_source_edge_rejects_wrong_valid_in_module_identity() {
    let page_path = std::path::PathBuf::from("/project/src/@entry.moth");
    let helper_path = std::path::PathBuf::from("/project/src/helper.moth");
    let other_path = std::path::PathBuf::from("/project/src/other.moth");
    let mut string_table = StringTable::new();
    let source_files = SourceDatabase::build(
        [&page_path, &helper_path, &other_path],
        &page_path,
        None,
        &mut string_table,
    )
    .expect("test compiler sources should register");
    let page_id = source_files
        .get_by_canonical_path(&page_path)
        .expect("page source should register")
        .id;
    let helper_id = source_files
        .get_by_canonical_path(&helper_path)
        .expect("helper source should register")
        .id;
    let other_id = source_files
        .get_by_canonical_path(&other_path)
        .expect("other source should register")
        .id;

    let mut path_fork = PathInternerFork::empty();
    let page_source = source_files
        .logical_path_in_fork(page_id, &mut path_fork)
        .expect("page source path should re-intern");
    let helper_source = source_files
        .logical_path_in_fork(helper_id, &mut path_fork)
        .expect("helper source path should re-intern");
    let other_source = source_files
        .logical_path_in_fork(other_id, &mut path_fork)
        .expect("other source path should re-intern");
    let dependency_path = intern_path(&["helper"], &mut string_table, &mut path_fork);
    let mut dependency = test_dependency(dependency_path);
    dependency.dependency.local_source_id = Some(other_id);

    let mut module_symbols = ModuleSymbols::empty();
    for (source_path, source_id) in [
        (page_source, page_id),
        (helper_source, helper_id),
        (other_source, other_id),
    ] {
        module_symbols.module_file_paths.insert(source_path);
        module_symbols
            .source_ids_by_source
            .insert(source_path, source_id);
    }
    module_symbols
        .file_dependency_clauses_by_source
        .insert(page_source, vec![dependency]);

    let failure = prepare_binding_environment(BindingEnvironmentInput {
        module_symbols: &mut module_symbols,
        external_package_registry: &ExternalPackageRegistry::new(),
        external_imports: ExternalImportSourceResolutions::default(),
        source_provider_dependencies: &Default::default(),
        source_files: &source_files,
        string_table: &mut string_table,
        path_fork: &mut path_fork,
    })
    .expect_err("a wrong but valid in-module local edge must fail closed");

    let error = primary_infrastructure_error(&failure)
        .expect("contradictory local source identity should be an infrastructure error");
    assert!(
        error
            .message
            .contains("disagrees with its resolved source path"),
        "unexpected wrong-edge validation error: {error:?}"
    );
}
