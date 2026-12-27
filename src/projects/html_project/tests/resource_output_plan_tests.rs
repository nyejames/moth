use super::*;
use crate::build_system::resource_unions::ResourceOriginUnion;
use crate::builder_surface::PackageOrigin;
use crate::compiler_frontend::builder_root_slots::ConstFragmentDestination;
#[cfg(unix)]
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::compiler_errors::{CompilationOutcome, CompilationResult};
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::{
    InvalidConfigView, decode_invalid_config,
};
use crate::compiler_frontend::compiler_messages::diagnostics::freeze::InstallMode;
use crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::render::{
    DiagnosticRenderContext, dev_server::render_compilation_result_html,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, DiagnosticSeverity, InvalidConfigReason, PreparedFailure,
};
use crate::compiler_frontend::folded_value::{OwnedFoldedString, OwnedFoldedStringPiece};
use crate::compiler_frontend::hir::ids::FunctionId;
use crate::compiler_frontend::hir::reachability::{HirReachability, ReachableResourceUse};
use crate::compiler_frontend::module_compilation::ResolvedConstFragment;
use crate::compiler_frontend::module_compilation::artefact::ResolvedConstFragmentValue;
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableProviderResourceOwnerId,
};
use crate::compiler_frontend::semantic_identity::{
    ExactPackageBuild, ModuleRootRole, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, LocalSpan, SourceDatabase, SourceDatabaseBuilder, SourceId, SourceSpan,
};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn freeze_prepared_failure(
    failure: PreparedFailure,
    string_table: &StringTable,
    project_source: Option<Arc<SourceDatabase>>,
    package_source: Option<(Arc<SourceDatabase>, StablePackageIdentity)>,
) -> CompilationResult<()> {
    let mut accumulator = BoundaryAccumulator::with_root_string_table(string_table.clone());
    match failure {
        PreparedFailure::Diagnosed(batch) => {
            accumulator.append_prepared(batch, project_source.map(|source| (source, None)));
        }
        PreparedFailure::Infrastructure(errors) => {
            accumulator.append_infrastructure(errors);
        }
    }
    if let Some((source_database, domain)) = package_source {
        let source_row = PreparedDiagnosticBatch::capture_from_bag(
            DiagnosticBag::new(),
            StringTable::new(),
            None,
            None,
        );
        accumulator.append_prepared(source_row, Some((source_database, Some(domain))));
    }
    accumulator
        .finish(InstallMode::Frozen)
        .map(CompilationOutcome::Diagnosed)
}

fn diagnostic_reports(result: &CompilationResult<()>) -> &DiagnosticReportSet {
    match result {
        Ok(CompilationOutcome::Success {
            warnings: Some(reports),
            ..
        })
        | Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        Ok(CompilationOutcome::Success { warnings: None, .. }) => {
            panic!("expected diagnostic reports")
        }
        Err(errors) => panic!("expected diagnostics, got infrastructure failure: {errors:?}"),
    }
}

fn invalid_config_reason(
    failure: PreparedFailure,
    string_table: &StringTable,
) -> InvalidConfigReason {
    let failure = freeze_prepared_failure(failure, string_table, None, None);
    let (_, diagnostic) = diagnostic_reports(&failure)
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("expected an error-severity diagnostic");
    let facts = diagnostic
        .family_view::<InvalidConfigView>()
        .expect("expected an invalid config diagnostic");
    decode_invalid_config(&facts, diagnostic.string_ids())
        .expect("invalid config view should retain its typed reason")
        .1
}

/// Freeze one invalid-artefact-output-path failure and return its path fact text.
///
/// The fact is exactly what the renderer inserts, so asserting it pins the name the diagnostic
/// shows without coupling the test to unrelated sentence wording.
#[cfg(unix)]
fn invalid_config_reason_and_output_path_fact(
    failure: PreparedFailure,
    string_table: &StringTable,
) -> (InvalidConfigReason, String) {
    let failure = freeze_prepared_failure(failure, string_table, None, None);
    let (report, diagnostic) = diagnostic_reports(&failure)
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("expected an error-severity diagnostic");
    let facts = diagnostic
        .family_view::<InvalidConfigView>()
        .expect("expected an invalid config diagnostic");
    let (_, reason) = decode_invalid_config(&facts, diagnostic.string_ids())
        .expect("invalid config view should retain its typed reason");
    let fact_text = match &reason {
        InvalidConfigReason::InvalidArtefactOutputPath { output_path, .. } => {
            DiagnosticRenderContext::for_report(report)
                .string_table
                .resolve(*output_path)
                .to_owned()
        }
        other => panic!("expected an invalid artefact output path reason, got {other:?}"),
    };
    (reason, fact_text)
}
fn module_resource_origin(
    package_name: &str,
    module_path: &str,
    resource_path: &str,
) -> StableResourceOriginId {
    module_resource_origin_with_identity(
        StablePackageIdentity::project_local(package_name),
        module_path,
        ModuleRootRole::Normal,
        resource_path,
    )
}

fn module_resource_origin_with_identity(
    package: StablePackageIdentity,
    module_path: &str,
    role: ModuleRootRole,
    resource_path: &str,
) -> StableResourceOriginId {
    let module_origin =
        StableModuleOriginIdentity::from_portable_path(package, module_path.to_owned(), role);
    StableResourceOriginId::module_owned(
        module_origin,
        PortableResourcePath::from_relative_logical_path(std::path::Path::new(resource_path))
            .unwrap(),
    )
}

fn resource_root_origin(
    package: StablePackageIdentity,
    directory: &str,
    resource_path: &str,
) -> StableResourceOriginId {
    StableResourceOriginId::new(
        StableResourceOwnerId::ResourceRoot {
            package,
            directory: directory.to_owned(),
        },
        PortableResourcePath::from_relative_logical_path(Path::new(resource_path)).unwrap(),
    )
}

fn provider_resource_origin(
    provider_kind: &str,
    package_name: &str,
    resource_path: &str,
) -> StableResourceOriginId {
    provider_resource_origin_with_package_origin(
        provider_kind,
        PackageOrigin::Dependency,
        package_name,
        resource_path,
    )
}

fn provider_resource_origin_with_package_origin(
    provider_kind: &str,
    package_origin: PackageOrigin,
    package_name: &str,
    resource_path: &str,
) -> StableResourceOriginId {
    let owner = StableProviderResourceOwnerId::new(
        provider_kind,
        StablePackageIdentity::source_package(package_origin, package_name),
    );
    StableResourceOriginId::new(
        StableResourceOwnerId::Provider(owner),
        PortableResourcePath::from_relative_logical_path(std::path::Path::new(resource_path))
            .unwrap(),
    )
}

fn authored_span(start: u32) -> SourceSpan {
    let mut extended = ExtendedSpanBuilder::default();
    SourceSpan::new(
        SourceId::from_index(0),
        LocalSpan::exact(start, 1, &mut extended).expect("fixture span should fit"),
    )
}

fn authored_site(start: u32) -> ResourceDiagnosticSite {
    ResourceDiagnosticSite::project(authored_span(start))
}

fn retained_source_database(
    directory: &Path,
    relative_name: &str,
    text: &str,
    string_table: &mut StringTable,
) -> (SourceDatabase, SourceId) {
    let source_root = directory.join("src");
    fs::create_dir_all(&source_root).expect("source root should exist");
    let source_path = source_root.join(relative_name);
    fs::write(&source_path, text).expect("source should be written");
    let mut source_database = SourceDatabase::build(
        std::iter::once(source_path.as_path()),
        &source_root,
        None,
        string_table,
    )
    .expect("source database should build");
    let source_id = source_database
        .get_by_canonical_path(&source_path)
        .expect("source should be registered")
        .id;
    source_database
        .retain_text(source_id, text.to_owned())
        .expect("source snapshot should be retained");
    (source_database, source_id)
}

#[test]
fn shared_origin_across_entries_emits_one_planned_record() {
    // WHAT: one origin observed by several outputs becomes one output record.
    // WHY: output identity belongs to the semantic origin, not to a consumer entry, alias or
    //      observing artefact kind.
    let mut string_table = StringTable::new();
    let origin = module_resource_origin("app", "docs", "assets/logo.svg");
    let first_span = authored_site(0);
    let second_span = authored_site(2);
    let third_span = authored_site(4);

    let mut plan = HtmlResourceOutputPlan::new("app");

    plan.plan_origin(
        origin.clone(),
        Some(first_span),
        &mut DiagnosticStringBuilder::new(&mut string_table),
        ResourceUseKind::Executable,
    )
    .unwrap();
    plan.plan_origin(
        origin.clone(),
        Some(second_span),
        &mut DiagnosticStringBuilder::new(&mut string_table),
        ResourceUseKind::Executable,
    )
    .unwrap();
    plan.plan_origin(
        origin,
        Some(third_span),
        &mut DiagnosticStringBuilder::new(&mut string_table),
        ResourceUseKind::Executable,
    )
    .unwrap();

    assert_eq!(plan.records.len(), 1);
    assert_eq!(
        plan.records[0].output_path,
        PathBuf::from("docs/assets/logo.svg")
    );
}

#[test]
fn resource_root_and_provider_claiming_the_same_output_report_distinct_origins() {
    let mut strings = StringTable::new();
    let mut plan = HtmlResourceOutputPlan::new("app");
    let package = StablePackageIdentity::external_package(
        "examples".to_owned(),
        ExactPackageBuild::parse("2027.2-debug").unwrap(),
    );
    let output = package_output_prefix(&package).join("docs/examples/raw.moth");
    let root = resource_root_origin(package, "docs/examples", "raw.moth");
    let provider = provider_resource_origin("download", "examples", output.to_str().unwrap());

    plan.plan_origin(
        root,
        Some(authored_site(0)),
        &mut DiagnosticStringBuilder::new(&mut strings),
        ResourceUseKind::Executable,
    )
    .unwrap();
    let failure = plan
        .plan_origin(
            provider,
            Some(authored_site(2)),
            &mut DiagnosticStringBuilder::new(&mut strings),
            ResourceUseKind::Executable,
        )
        .unwrap_err();

    let InvalidConfigReason::OutputPathConflict {
        existing_producer,
        producer,
        output_path,
        ..
    } = invalid_config_reason(failure, &strings)
    else {
        panic!("different owners must conflict rather than deduplicate");
    };
    assert_eq!(strings.resolve(output_path), portable_path_text(&output));
    let root_description = strings.resolve(existing_producer);
    assert!(root_description.contains("resource root package origin 'dependency'"));
    assert!(root_description.contains("name '#examples::2027.2-debug'"));
    assert!(root_description.contains("at 'docs/examples'/raw.moth"));
    assert!(strings.resolve(producer).contains("provider 'download'"));
}

#[test]
fn distinct_origins_colliding_at_provider_path_report_both_spans() {
    // WHAT: provider-declared paths collide even when provider owners differ.
    // WHY: the output path is the provider contract, so silently choosing one origin would lose
    //      a semantic owner and make diagnostics depend on traversal order.
    let mut string_table = StringTable::new();
    let first = provider_resource_origin("images", "one", "shared/logo.svg");
    let second = provider_resource_origin("images", "two", "shared/logo.svg");
    let mut plan = HtmlResourceOutputPlan::new("app");

    plan.plan_origin(
        first,
        Some(authored_site(0)),
        &mut DiagnosticStringBuilder::new(&mut string_table),
        ResourceUseKind::Executable,
    )
    .unwrap();
    let error = plan
        .plan_origin(
            second,
            Some(authored_site(2)),
            &mut DiagnosticStringBuilder::new(&mut string_table),
            ResourceUseKind::Executable,
        )
        .unwrap_err();

    let InvalidConfigReason::OutputPathConflict {
        existing_producer: existing_origin,
        producer: conflicting_origin,
        output_path,
        ..
    } = invalid_config_reason(error, &string_table)
    else {
        panic!("expected an output path conflict reason");
    };
    assert_eq!(string_table.resolve(output_path), "shared/logo.svg");
    assert!(string_table.resolve(existing_origin).contains("name 'one'"));
    assert!(
        string_table
            .resolve(conflicting_origin)
            .contains("name 'two'")
    );
}

#[test]
fn distinct_module_origins_with_same_package_name_report_roles() {
    // WHAT: module origins with one package name but different root roles remain distinguishable.
    // WHY: diagnostics must identify both semantic owners when their output paths coincide.
    let mut string_table = StringTable::new();
    let first = module_resource_origin_with_identity(
        StablePackageIdentity::source_package(PackageOrigin::ProjectLocal, "shared"),
        "module",
        ModuleRootRole::Normal,
        "assets/logo.svg",
    );
    let second = module_resource_origin_with_identity(
        StablePackageIdentity::source_package(PackageOrigin::ProjectLocal, "shared"),
        "module",
        ModuleRootRole::Support,
        "assets/logo.svg",
    );
    let mut plan = HtmlResourceOutputPlan::new("app");

    plan.plan_origin(
        first,
        Some(authored_site(0)),
        &mut DiagnosticStringBuilder::new(&mut string_table),
        ResourceUseKind::Executable,
    )
    .unwrap();
    let error = plan
        .plan_origin(
            second,
            Some(authored_site(2)),
            &mut DiagnosticStringBuilder::new(&mut string_table),
            ResourceUseKind::Executable,
        )
        .unwrap_err();

    let InvalidConfigReason::OutputPathConflict {
        existing_producer: existing_origin,
        producer: conflicting_origin,
        ..
    } = invalid_config_reason(error, &string_table)
    else {
        panic!("expected an output path conflict reason");
    };
    assert!(
        string_table
            .resolve(existing_origin)
            .contains("role 'normal'")
    );
    assert!(
        string_table
            .resolve(conflicting_origin)
            .contains("role 'support'")
    );
}

#[test]
fn distinct_provider_origins_with_same_package_name_report_package_origins() {
    // WHAT: provider origins with one package name but different package origins collide at the
    //      provider-declared path without losing either stable identity.
    // WHY: provider package origin is part of semantic ownership even when output placement is
    //      deliberately independent of package metadata.
    let mut string_table = StringTable::new();
    let first = provider_resource_origin_with_package_origin(
        "images",
        PackageOrigin::Builder,
        "shared",
        "shared/logo.svg",
    );
    let second = provider_resource_origin_with_package_origin(
        "images",
        PackageOrigin::Dependency,
        "shared",
        "shared/logo.svg",
    );
    let mut plan = HtmlResourceOutputPlan::new("app");

    plan.plan_origin(
        first,
        Some(authored_site(0)),
        &mut DiagnosticStringBuilder::new(&mut string_table),
        ResourceUseKind::Executable,
    )
    .unwrap();
    let error = plan
        .plan_origin(
            second,
            Some(authored_site(2)),
            &mut DiagnosticStringBuilder::new(&mut string_table),
            ResourceUseKind::Executable,
        )
        .unwrap_err();

    let InvalidConfigReason::OutputPathConflict {
        existing_producer: existing_origin,
        producer: conflicting_origin,
        ..
    } = invalid_config_reason(error, &string_table)
    else {
        panic!("expected an output path conflict reason");
    };
    assert!(
        string_table
            .resolve(existing_origin)
            .contains("package origin 'builder'")
    );
    assert!(
        string_table
            .resolve(conflicting_origin)
            .contains("package origin 'dependency'")
    );
    assert!(
        string_table
            .resolve(existing_origin)
            .contains("name 'shared'")
    );
    assert!(
        string_table
            .resolve(conflicting_origin)
            .contains("name 'shared'")
    );
}

#[test]
fn reserved_html_output_rejects_resource_planning() {
    // WHAT: a resource cannot be planned into an already reserved page destination.
    // WHY: builder-owned output reservations must protect later resource planning, not only
    //      reject a resource that happened to be planned first.
    let mut string_table = StringTable::new();
    let mut plan = HtmlResourceOutputPlan::new("app");
    let origin = module_resource_origin("app", "", "index.html");

    plan.claim_output(
        Path::new("index.html"),
        OutputProducer::EntryPage,
        None,
        &mut DiagnosticStringBuilder::new(&mut string_table),
    )
    .unwrap();
    let error = plan
        .plan_origin(
            origin,
            Some(authored_site(0)),
            &mut DiagnosticStringBuilder::new(&mut string_table),
            ResourceUseKind::Executable,
        )
        .unwrap_err();

    let InvalidConfigReason::OutputPathConflict {
        output_path,
        producer: origin,
        existing_producer,
        ..
    } = invalid_config_reason(error, &string_table)
    else {
        panic!("expected an output path conflict reason");
    };
    assert_eq!(string_table.resolve(output_path), "index.html");
    assert_eq!(string_table.resolve(existing_producer), "an entry page");
    assert!(string_table.resolve(origin).contains("index.html"));
}

#[test]
fn reserved_javascript_glue_output_rejects_resource_planning() {
    // WHAT: a resource cannot be planned into an already reserved generated glue destination.
    // WHY: generated JavaScript paths must participate in the same reservation set as pages so a
    //      later resource cannot overwrite a glue module.
    let mut string_table = StringTable::new();
    let glue_path = Path::new("_moth/js/glue/module-0123456789abcdef.js");
    let origin = module_resource_origin("app", "_moth/js/glue", "module-0123456789abcdef.js");
    let mut plan = HtmlResourceOutputPlan::new("app");

    plan.claim_output(
        glue_path,
        OutputProducer::Companion("JavaScript"),
        None,
        &mut DiagnosticStringBuilder::new(&mut string_table),
    )
    .unwrap();
    let error = plan
        .plan_origin(
            origin,
            Some(authored_site(0)),
            &mut DiagnosticStringBuilder::new(&mut string_table),
            ResourceUseKind::Executable,
        )
        .unwrap_err();

    let InvalidConfigReason::OutputPathConflict {
        output_path,
        producer: origin,
        existing_producer,
        ..
    } = invalid_config_reason(error, &string_table)
    else {
        panic!("expected an output path conflict reason");
    };
    assert_eq!(
        string_table.resolve(output_path),
        glue_path.to_str().unwrap()
    );
    assert_eq!(
        string_table.resolve(existing_producer),
        "builder JavaScript"
    );
    assert!(
        string_table
            .resolve(origin)
            .contains("module-0123456789abcdef.js")
    );
}
#[test]
fn resource_collision_render_keeps_project_primary_and_package_secondary_domains() {
    let project_directory = tempfile::tempdir().expect("project directory should exist");
    let package_directory = tempfile::tempdir().expect("package directory should exist");
    let project_text = "project_collision_snapshot = 1\n";
    let package_text = "package_collision_snapshot = 1\n";
    let mut string_table = StringTable::new();
    let (project_database, project_source) = retained_source_database(
        project_directory.path(),
        "main.moth",
        project_text,
        &mut string_table,
    );
    let (package_database, package_source) = retained_source_database(
        package_directory.path(),
        "main.moth",
        package_text,
        &mut string_table,
    );
    assert_eq!(
        project_source, package_source,
        "independent source databases should deliberately collide by SourceId"
    );

    let package_identity =
        StablePackageIdentity::source_package(PackageOrigin::Dependency, "collision-pkg");
    let project_local_span = LocalSpan::exact(0, 7, &mut ExtendedSpanBuilder::new())
        .expect("project span should fit inline");
    let package_local_span = LocalSpan::exact(0, 7, &mut ExtendedSpanBuilder::new())
        .expect("package span should fit inline");
    let project_origin = provider_resource_origin_with_package_origin(
        "collision",
        PackageOrigin::ProjectLocal,
        "app",
        "shared/output.js",
    );
    let package_origin = provider_resource_origin_with_package_origin(
        "collision",
        PackageOrigin::Dependency,
        "collision-pkg",
        "shared/output.js",
    );
    let project_site =
        ResourceDiagnosticSite::project(SourceSpan::new(project_source, project_local_span));
    let package_site = ResourceDiagnosticSite {
        span: SourceSpan::new(package_source, package_local_span),
        source_domain: Some(package_identity.clone()),
    };

    let mut plan = HtmlResourceOutputPlan::new("app");
    plan.plan_origin(
        package_origin,
        Some(package_site),
        &mut DiagnosticStringBuilder::new(&mut string_table),
        ResourceUseKind::Executable,
    )
    .expect("the package origin should claim the output first");
    let prepared_failure = plan
        .plan_origin(
            project_origin,
            Some(project_site),
            &mut DiagnosticStringBuilder::new(&mut string_table),
            ResourceUseKind::Executable,
        )
        .expect_err("the two provider origins should collide at their declared output path");
    let failure = freeze_prepared_failure(
        prepared_failure,
        &string_table,
        Some(Arc::new(project_database)),
        Some((Arc::new(package_database), package_identity)),
    );
    let (report, diagnostic) = diagnostic_reports(&failure)
        .iter()
        .next()
        .expect("collision should retain one diagnostic");
    let context = DiagnosticRenderContext::for_report(report);
    let primary = context
        .site_position(diagnostic.primary_site())
        .expect("project primary span should resolve");
    let secondary_label = diagnostic
        .durable_labels()
        .next()
        .expect("collision should retain the package secondary label");
    let secondary = context
        .site_position(secondary_label.site)
        .expect("package secondary span should resolve through its domain handle");
    assert!(
        primary.line.contains("project_collision_snapshot")
            && !primary.line.contains("package_collision_snapshot"),
        "primary should use the project snapshot, not the colliding package snapshot: {}",
        primary.line
    );
    assert!(
        secondary.line.contains("package_collision_snapshot")
            && !secondary.line.contains("project_collision_snapshot"),
        "secondary should use the package snapshot, not the colliding project snapshot: {}",
        secondary.line
    );
    let rendered = render_compilation_result_html(&failure, project_directory.path());
    assert!(
        rendered.contains("project_collision_snapshot"),
        "HTML rendering should include the project primary excerpt: {rendered}"
    );
    assert!(
        rendered.contains("src/main.moth"),
        "HTML rendering should retain the package secondary source path: {rendered}"
    );
}

#[test]
fn reserved_package_resource_render_uses_package_extended_span_table() {
    let project_directory = tempfile::tempdir().expect("project directory should exist");
    let package_directory = tempfile::tempdir().expect("package directory should exist");
    let extended_length = 1500u32;
    let project_text = format!(
        "project_reserved_snapshot {}\n",
        "p".repeat(extended_length as usize)
    );
    let package_text = format!(
        "package_reserved_snapshot {}\n",
        "q".repeat(extended_length as usize)
    );
    let mut string_table = StringTable::new();
    let (project_database, project_source) = retained_source_database(
        project_directory.path(),
        "main.moth",
        &project_text,
        &mut string_table,
    );
    let (package_database, package_source) = retained_source_database(
        package_directory.path(),
        "main.moth",
        &package_text,
        &mut string_table,
    );
    assert_eq!(
        project_source, package_source,
        "independent source databases should deliberately collide by SourceId"
    );

    let mut project_span_builder = ExtendedSpanBuilder::new();
    LocalSpan::exact(0, extended_length, &mut project_span_builder)
        .expect("project span should be representable");
    assert_eq!(
        project_span_builder.len(),
        1,
        "the project comparison span should use an extended row"
    );
    let mut project_source_owner = SourceDatabaseBuilder::new(project_database);
    project_source_owner.retain_span_builder(project_source, project_span_builder);
    project_source_owner
        .finish_source(project_source)
        .expect("project extended-span table should freeze");
    project_source_owner
        .assemble_finalized_tables()
        .expect("project span table should assemble");
    let project_database = project_source_owner
        .finish()
        .expect("project source owner should install its frozen table");
    let mut package_span_builder = ExtendedSpanBuilder::new();
    let package_local_span = LocalSpan::exact(0, extended_length, &mut package_span_builder)
        .expect("package span should be representable");
    assert_eq!(
        package_span_builder.len(),
        1,
        "the package diagnostic span must use an extended row"
    );
    let mut package_source_owner = SourceDatabaseBuilder::new(package_database);
    package_source_owner.retain_span_builder(package_source, package_span_builder);
    package_source_owner
        .finish_source(package_source)
        .expect("package extended-span table should freeze");
    package_source_owner
        .assemble_finalized_tables()
        .expect("package span table should assemble");
    let package_database = package_source_owner
        .finish()
        .expect("package source owner should install its frozen table");
    let package_identity =
        StablePackageIdentity::source_package(PackageOrigin::Dependency, "reserved-pkg");
    let package_origin = provider_resource_origin_with_package_origin(
        "reserved",
        PackageOrigin::Dependency,
        "reserved-pkg",
        "index.html",
    );
    let package_site = ResourceDiagnosticSite {
        span: SourceSpan::new(package_source, package_local_span),
        source_domain: Some(package_identity.clone()),
    };
    let mut plan = HtmlResourceOutputPlan::new("app");
    plan.claim_output(
        Path::new("index.html"),
        OutputProducer::EntryPage,
        None,
        &mut DiagnosticStringBuilder::new(&mut string_table),
    )
    .expect("builder output should reserve the page path");
    let prepared_failure = plan
        .plan_origin(
            package_origin,
            Some(package_site),
            &mut DiagnosticStringBuilder::new(&mut string_table),
            ResourceUseKind::Executable,
        )
        .expect_err("the package resource should collide with the reserved page path");
    let failure = freeze_prepared_failure(
        prepared_failure,
        &string_table,
        Some(Arc::new(project_database)),
        Some((Arc::new(package_database), package_identity)),
    );
    let (report, diagnostic) = diagnostic_reports(&failure)
        .iter()
        .next()
        .expect("reserved-path collision should retain one diagnostic");
    let context = DiagnosticRenderContext::for_report(report);
    let primary = context
        .site_position(diagnostic.primary_site())
        .expect("package primary span should resolve");
    assert_eq!(
        primary.end.column, extended_length,
        "the rendered package range should retain the extended span length"
    );
    assert!(
        primary.line.contains("package_reserved_snapshot")
            && !primary.line.contains("project_reserved_snapshot"),
        "reserved-path diagnostics must render the package snapshot through its domain: {}",
        primary.line
    );
    let rendered = render_compilation_result_html(&failure, project_directory.path());
    assert!(
        rendered.contains("package_reserved_snapshot")
            && !rendered.contains("project_reserved_snapshot"),
        "HTML rendering must use the package's extended source table: {rendered}"
    );
}
#[test]
fn live_resource_use_spans_override_intern_span() {
    // WHAT: the first live HIR use locates a planned resource.
    // WHY: the resource table's first span can point at a declaration or folded value rather
    //      than the HIR expression that keeps the resource live.
    let mut string_table = StringTable::new();
    let mut module = crate::projects::html_project::tests::test_support::create_test_module(
        PathBuf::from("@entry.moth"),
        &mut string_table,
    );
    let origin = module_resource_origin("app", "", "assets/logo.svg");
    let intern_span = authored_span(0);
    let resource_id = module
        .executable
        .resource_table
        .intern_origin(origin.clone(), Some(intern_span));
    let first_live_span = authored_span(2);
    let second_live_span = authored_span(4);
    let mut reachability = HirReachability::default();
    reachability
        .reachable_resource_uses
        .push(ReachableResourceUse {
            resource_id,
            owner: FunctionId(0),
            span: Some(first_live_span),
        });
    reachability
        .reachable_resource_uses
        .push(ReachableResourceUse {
            resource_id,
            owner: FunctionId(0),
            span: Some(second_live_span),
        });

    let mut union = ResourceOriginUnion::for_entry();
    crate::build_system::resource_unions::append_reachable_resource_uses(
        &mut union,
        &module,
        &reachability,
        None,
    )
    .unwrap();
    let spans = HashMap::new();
    let mut plan = HtmlResourceOutputPlan::new("app");
    plan.plan_union(
        &union,
        &spans,
        &mut DiagnosticStringBuilder::new(&mut string_table),
    )
    .unwrap();

    let record = &plan.records[0];
    assert_eq!(
        record.first_authored_span,
        Some(ResourceDiagnosticSite::project(first_live_span))
    );
    assert_eq!(record.located_by, Some(ResourceUseKind::Executable));
}

#[test]
fn later_live_use_replaces_intern_fallback_span() {
    // WHAT: a later live HIR use promotes first_authored_span over an earlier intern fallback.
    // WHY: sequential entry planning can intern metadata first; collision diagnostics must still
    //      point at the live executable use.
    let mut string_table = StringTable::new();
    let origin = module_resource_origin("app", "", "assets/logo.svg");
    let intern_span = authored_span(0);
    let live_span = authored_span(2);
    let mut union = ResourceOriginUnion::new();
    union.insert(origin.clone());
    let mut plan = HtmlResourceOutputPlan::new("app");

    let mut fallback_spans = HashMap::new();
    fallback_spans.insert(
        origin.clone(),
        Some(ResourceDiagnosticSite::project(intern_span)),
    );
    plan.plan_union(
        &union,
        &fallback_spans,
        &mut DiagnosticStringBuilder::new(&mut string_table),
    )
    .unwrap();
    assert_eq!(
        plan.records[0].first_authored_span,
        Some(ResourceDiagnosticSite::project(intern_span))
    );

    plan.plan_origin(
        origin,
        Some(ResourceDiagnosticSite::project(live_span)),
        &mut DiagnosticStringBuilder::new(&mut string_table),
        ResourceUseKind::Executable,
    )
    .unwrap();

    let record = &plan.records[0];
    assert_eq!(
        record.first_authored_span,
        Some(ResourceDiagnosticSite::project(live_span))
    );
}
#[test]
fn fragment_and_metadata_uses_keep_authored_spans_with_hir_use() {
    let mut string_table = StringTable::new();
    let mut module = crate::projects::html_project::tests::test_support::create_test_module(
        PathBuf::from("@entry.moth"),
        &mut string_table,
    );
    let origin = module_resource_origin("app", "", "assets/logo.svg");
    let intern_span = authored_span(0);
    let fragment_span = authored_span(2);
    let metadata_span = authored_span(4);
    let resource_id = module
        .executable
        .resource_table
        .intern_origin(origin.clone(), Some(intern_span));
    module
        .metadata
        .entry
        .as_mut()
        .expect("fixture module represents an entry root")
        .const_top_level_fragments = vec![ResolvedConstFragment {
        runtime_insertion_index: 0,
        destination: ConstFragmentDestination::Body,
        span: Some(fragment_span),
        value: ResolvedConstFragmentValue::Text(OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Resource(origin.clone(), 0),
        ])),
    }];

    let live_span = authored_span(6);
    let mut reachability = HirReachability::default();
    reachability
        .reachable_resource_uses
        .push(ReachableResourceUse {
            resource_id,
            owner: FunctionId(0),
            span: Some(live_span),
        });
    let mut union = ResourceOriginUnion::for_entry();
    crate::build_system::resource_unions::append_entry_module_resources(
        &mut union,
        &module,
        &reachability,
        None,
    )
    .unwrap();
    let package_domain = StablePackageIdentity::source_package(PackageOrigin::Dependency, "linked");
    let mut linked = crate::projects::html_project::tests::test_support::create_test_module(
        PathBuf::from("linked/@mod.moth"),
        &mut string_table,
    );
    let linked_id = linked
        .executable
        .resource_table
        .intern_origin(origin.clone(), None);
    let linked_span = authored_span(8);
    let mut linked_reachability = HirReachability::default();
    for span in [Some(linked_span), None] {
        linked_reachability
            .reachable_resource_uses
            .push(ReachableResourceUse {
                resource_id: linked_id,
                owner: FunctionId(0),
                span,
            });
    }
    crate::build_system::resource_unions::append_reachable_resource_uses(
        &mut union,
        &linked,
        &linked_reachability,
        Some(&package_domain),
    )
    .unwrap();
    let uses = &union.occurrences().unwrap()[&origin];
    assert_eq!(
        uses.executable
            .iter()
            .map(|site| (site.span, site.source_domain.clone()))
            .collect::<Vec<_>>(),
        vec![
            (Some(live_span), None),
            (Some(linked_span), Some(package_domain)),
            (
                None,
                Some(StablePackageIdentity::source_package(
                    PackageOrigin::Dependency,
                    "linked"
                ))
            ),
        ]
    );
    assert_eq!(uses.metadata[0].span, Some(fragment_span));
    let spans = HashMap::new();
    let mut plan = HtmlResourceOutputPlan::new("app");
    plan.plan_origin(
        origin.clone(),
        Some(ResourceDiagnosticSite::project(metadata_span)),
        &mut DiagnosticStringBuilder::new(&mut string_table),
        ResourceUseKind::Metadata,
    )
    .unwrap();
    plan.plan_origin(
        origin.clone(),
        Some(ResourceDiagnosticSite::project(fragment_span)),
        &mut DiagnosticStringBuilder::new(&mut string_table),
        ResourceUseKind::Metadata,
    )
    .unwrap();
    plan.plan_union(
        &union,
        &spans,
        &mut DiagnosticStringBuilder::new(&mut string_table),
    )
    .unwrap();

    let record = &plan.records[0];
    assert_eq!(
        record.first_authored_span,
        Some(ResourceDiagnosticSite::project(live_span))
    );
    assert_eq!(record.located_by, Some(ResourceUseKind::Executable));
}

#[test]
fn missing_and_spanless_fallbacks_are_infrastructure_failures() {
    let mut strings = StringTable::new();
    let origin = module_resource_origin("app", "", "assets/missing.svg");
    let mut union = ResourceOriginUnion::new();
    union.insert(origin.clone());
    for fallback in [HashMap::new(), HashMap::from([(origin.clone(), None)])] {
        let result = HtmlResourceOutputPlan::new("app").plan_union(
            &union,
            &fallback,
            &mut DiagnosticStringBuilder::new(&mut strings),
        );
        assert!(matches!(result, Err(PreparedFailure::Infrastructure(_))));
    }
}

#[test]
fn metadata_only_use_plans_output_without_an_executable_use() {
    // WHAT: a metadata-only origin still plans a byte-free output record.
    // WHY: compile-time root-fragment uses keep a resource output-planned without any
    //      HIR-reachable reference, and they own the first span until an executable use
    //      overrides it.
    let mut string_table = StringTable::new();
    let origin = module_resource_origin("app", "", "assets/logo.svg");
    let metadata_span = authored_span(0);
    let mut plan = HtmlResourceOutputPlan::new("app");

    plan.plan_origin(
        origin.clone(),
        Some(ResourceDiagnosticSite::project(metadata_span)),
        &mut DiagnosticStringBuilder::new(&mut string_table),
        ResourceUseKind::Metadata,
    )
    .unwrap();

    let record = plan
        .record_for_origin(&origin)
        .expect("a planned origin should be indexed");
    assert_eq!(record.output_path, PathBuf::from("assets/logo.svg"));
    assert_eq!(
        record.first_authored_span,
        Some(ResourceDiagnosticSite::project(metadata_span))
    );
    assert_eq!(record.located_by, Some(ResourceUseKind::Metadata));
}

#[test]
fn record_for_origin_resolves_planned_records_directly() {
    // WHAT: the origin index resolves one planned record per origin without scanning.
    // WHY: the structural URL renderer looks up one origin per rendered resource piece.
    let mut string_table = StringTable::new();
    let first = module_resource_origin("app", "", "assets/logo.svg");
    let second = module_resource_origin("app", "docs", "assets/banner.svg");
    let unrecorded = module_resource_origin("app", "", "assets/absent.svg");
    let mut plan = HtmlResourceOutputPlan::new("app");

    plan.plan_origin(
        first.clone(),
        None,
        &mut DiagnosticStringBuilder::new(&mut string_table),
        ResourceUseKind::Executable,
    )
    .unwrap();
    plan.plan_origin(
        second.clone(),
        None,
        &mut DiagnosticStringBuilder::new(&mut string_table),
        ResourceUseKind::Executable,
    )
    .unwrap();

    assert_eq!(
        plan.record_for_origin(&first)
            .expect("first origin should be indexed")
            .output_path,
        PathBuf::from("assets/logo.svg")
    );
    assert_eq!(
        plan.record_for_origin(&second)
            .expect("second origin should be indexed")
            .output_path,
        PathBuf::from("docs/assets/banner.svg")
    );
    assert!(plan.record_for_origin(&unrecorded).is_none());
}

#[test]
fn project_module_and_resource_root_preserve_project_relative_paths() {
    let mut strings = StringTable::new();
    let mut plan = HtmlResourceOutputPlan::new("app");
    for (origin, expected_path) in [
        (
            module_resource_origin("app", "docs/getting-started", "assets/logo.svg"),
            "docs/getting-started/assets/logo.svg",
        ),
        (
            resource_root_origin(
                StablePackageIdentity::project_local("app"),
                "docs/examples",
                "views/card.mtf",
            ),
            "docs/examples/views/card.mtf",
        ),
        (
            resource_root_origin(StablePackageIdentity::project_local("app"), "", "raw.moth"),
            "raw.moth",
        ),
    ] {
        plan.plan_origin(
            origin.clone(),
            None,
            &mut DiagnosticStringBuilder::new(&mut strings),
            ResourceUseKind::Executable,
        )
        .unwrap();

        assert_eq!(
            plan.record_for_origin(&origin).unwrap().output_path,
            Path::new(expected_path)
        );
    }
}

#[test]
fn package_module_and_resource_root_outputs_preserve_exact_package_mounts() {
    let mut strings = StringTable::new();
    let mut plan = HtmlResourceOutputPlan::new("app");
    let mut outputs = HashSet::new();

    let long_label = format!("2027.2-{}", "a".repeat(120));
    for (name, build) in [
        ("app", "2027.2"),
        ("app", "2027.2-debug"),
        ("app", "2027.3"),
        ("app", &long_label),
        ("another_package", "2027.2"),
    ] {
        let package = StablePackageIdentity::external_package(
            name.to_owned(),
            ExactPackageBuild::parse(build).unwrap(),
        );
        let prefix = package_output_prefix(&package);
        for (origin, relative) in [
            (
                module_resource_origin_with_identity(
                    package.clone(),
                    "widgets",
                    ModuleRootRole::Support,
                    "assets/logo.svg",
                ),
                "widgets/assets/logo.svg",
            ),
            (
                resource_root_origin(package, "docs/examples", "views/card.mtf"),
                "docs/examples/views/card.mtf",
            ),
        ] {
            plan.plan_origin(
                origin.clone(),
                None,
                &mut DiagnosticStringBuilder::new(&mut strings),
                ResourceUseKind::Executable,
            )
            .expect("same-path resources from independent builds must not collide");
            let output = &plan.record_for_origin(&origin).unwrap().output_path;
            assert!(output.starts_with("_moth/packages"));
            assert!(
                output
                    .components()
                    .all(|component| component.as_os_str().len() <= 255)
            );
            assert_eq!(*output, prefix.join(relative));
            assert!(
                outputs.insert(output.clone()),
                "{name} {build} reused {output:?}"
            );
        }
    }
}

#[test]
fn toolchain_paths_and_their_directories_belong_to_no_site() {
    // Source discovery skips `__moth`, so no page project reaches the endpoints today.
    for reserved in [
        ".moth_manifest",
        "__moth/events",
        "__moth/ping",
        "__moth/runtime-report",
        "__moth",
        "__MOTH/ping/index.html",
    ] {
        let mut string_table = StringTable::new();
        let mut strings = DiagnosticStringBuilder::new(&mut string_table);
        let mut plan = HtmlResourceOutputPlan::new("app");
        plan.reserve_toolchain_paths(&mut strings)
            .expect("an empty plan should reserve every toolchain path");
        plan.claim_output(
            Path::new("__moth/index.html"),
            OutputProducer::EntryPage,
            None,
            &mut strings,
        )
        .expect("an unrelated neighbour should stay available");
        let failure = plan
            .claim_output(
                Path::new(reserved),
                OutputProducer::EntryPage,
                None,
                &mut strings,
            )
            .expect_err(reserved);
        assert!(matches!(
            invalid_config_reason(failure, &string_table),
            InvalidConfigReason::OutputPathConflict { .. }
        ));
    }
}

#[test]
fn site_root_is_not_planned_as_a_resource_output() {
    // WHAT: an empty resource plan has no synthetic root output.
    // WHY: SiteRoot is a semantic reachability fact, not a resource and has no output path.
    let plan = HtmlResourceOutputPlan::new("app");
    assert!(plan.records.is_empty());
}

#[cfg(unix)]
#[test]
fn literal_backslash_resource_component_is_rejected_before_collision() {
    // WHAT: a native resource filename containing `\` is rejected as an authored invalid output
    //       path instead of being re-split onto the `a/b.png` identity already claimed.
    // WHY: `\` is an ordinary character in a Unix filename, so reinterpreting it as a separator
    //       would either collide with a distinct resource or emit it somewhere else. The
    //       diagnostic must name that exact filename rather than show the portable `a/b.png`
    //       alias beside the invalid-component reason.
    let mut strings = StringTable::new();
    let mut plan = HtmlResourceOutputPlan::new("app");
    let nested = module_resource_origin("app", "", "a/b.png");
    plan.plan_origin(
        nested,
        Some(authored_site(0)),
        &mut DiagnosticStringBuilder::new(&mut strings),
        ResourceUseKind::Executable,
    )
    .unwrap();

    for (literal, native_path) in [
        (
            module_resource_origin("app", "", "a\\b.png"),
            Path::new("a\\b.png"),
        ),
        (
            resource_root_origin(
                StablePackageIdentity::project_local("app"),
                "examples\\raw",
                "sample.moth",
            ),
            Path::new("examples\\raw/sample.moth"),
        ),
    ] {
        let error = plan
            .plan_origin(
                literal,
                Some(authored_site(2)),
                &mut DiagnosticStringBuilder::new(&mut strings),
                ResourceUseKind::Executable,
            )
            .unwrap_err();

        let (reason, path_fact) = invalid_config_reason_and_output_path_fact(error, &strings);
        assert!(matches!(
            reason,
            InvalidConfigReason::InvalidArtefactOutputPath {
                reason: InvalidOutputFolderReason::InvalidPathComponent,
                ..
            }
        ));
        assert_eq!(
            path_fact,
            format!("{native_path:?}"),
            "the diagnostic must name the rejected native component unambiguously"
        );
    }
}

#[cfg(unix)]
#[test]
fn provider_runtime_asset_with_literal_backslash_reaches_internal_failure() {
    // WHAT: provider-declared output paths stay a contract boundary, not an authored diagnostic.
    // WHY: a provider asset whose logical spelling contains a native `\` cannot be represented
    //       portably. Authored imports cannot create one, so this is an internal invariant
    //       breach pinned at the predicate that owns it.
    let mut string_table = StringTable::new();
    let origin = provider_resource_origin("html-js", "app", "_moth/js/a\\b.js");
    let mut plan = HtmlResourceOutputPlan::new("app");

    let error = plan
        .plan_provider_runtime_asset(
            origin,
            Some(authored_site(0)),
            &mut DiagnosticStringBuilder::new(&mut string_table),
        )
        .unwrap_err();

    let PreparedFailure::Infrastructure(errors) = error else {
        panic!("provider-declared output paths are not authored paths");
    };
    let primary = errors
        .iter()
        .next()
        .expect("an infrastructure failure always carries its primary cause");
    assert_eq!(primary.kind, InfrastructureFailureKind::Internal);
    assert!(
        primary.message().contains("InvalidPathComponent"),
        "the internal failure should retain the rejection reason: {}",
        primary.message()
    );
}
