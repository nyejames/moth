//! Exact selection controls at the filesystem probe and bootstrap source-owner boundaries.

use super::*;
use crate::build_system::build::bootstrap_project_build;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_messages::DiagnosticSeverity;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::freeze::InstallMode;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::semantic_identity::ExactPackageBuild;
use crate::compiler_frontend::source::{LocalSpan, SourceId};
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;

fn declaration(name: &str, version: &str, span: SourceSpan) -> ExternalPackageDeclaration {
    ExternalPackageDeclaration {
        package_name: name.to_owned(),
        build: ExactPackageBuild::parse(version).expect("valid test version"),
        alias: None,
        path_span: span,
        qualifier_span: span,
    }
}

#[test]
fn explicit_empty_libraries_diagnose_every_declaration_without_a_probe() {
    let directory = tempfile::tempdir().expect("project directory");
    fs::create_dir_all(directory.path().join("packages/renderer/2027.2-debug"))
        .expect("default library contains matching build");
    let mut strings = StringTable::new();
    let libraries = super::super::package_libraries::validate_package_libraries(
        &directory.path().canonicalize().expect("project root"),
        Some(&[]),
        None,
        None,
        &mut strings,
    )
    .expect("empty collection is valid");
    let span = SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start());
    let mut probes = 0;
    let outcome = select_boundary(
        &mut SelectedSourcePackages::default(),
        &libraries
            .iter()
            .map(|library| library.canonical.as_path())
            .collect::<Vec<_>>(),
        &SourcePackageRegistry::new(),
        vec![
            declaration("renderer", "2027.2.0-debug", span),
            declaration("audio", "2027.1", span),
        ],
        |_, _, _| {
            probes += 1;
            Ok(Candidate::Missing)
        },
        &mut strings,
    );
    assert_eq!(probes, 0);
    let Err(PreparedFailure::Diagnosed(batch)) = outcome else {
        panic!("disabled lookup must diagnose the declarations");
    };
    let mut accumulator = BoundaryAccumulator::with_root_string_table(strings);
    accumulator.append_prepared(batch, None);
    let reports = accumulator
        .finish(InstallMode::Unfrozen)
        .expect("config report");
    let errors = reports
        .iter_severity(DiagnosticSeverity::Error)
        .collect::<Vec<_>>();
    assert_eq!(errors.len(), 2);
    for ((report, diagnostic), canonical_build) in
        errors.into_iter().zip(["2027.2-debug", "2027.1"])
    {
        assert!(matches!(diagnostic.primary_site(), SiteRef::Local(site) if site == span));
        let mut facts = diagnostic
            .string_ids()
            .iter()
            .map(|id| report.context().strings().resolve(*id));
        assert!(facts.any(|fact| fact == canonical_build));
    }
}

#[test]
fn selecting_a_package_keeps_the_application_config_source_name_and_outputs() {
    let directory = tempfile::tempdir().expect("project directory");
    let root = directory.path().canonicalize().expect("project root");
    let renderer = root.join("packages/renderer/2027.2-debug");
    fs::create_dir_all(&renderer).expect("renderer installation");
    let app_config = root.join(CONFIG_FILE_NAME);
    let package_config = renderer.join(CONFIG_FILE_NAME);
    fs::write(
        &app_config,
        "@renderer::2027.2.0-debug as graphics\nproject #= (name = \"game\")\nhtml #= (release_output = \"_game_site\")\n",
    )
    .expect("app config");
    fs::write(
        &package_config,
        "project #= (name = \"renderer\", version = \"2027.2-debug\")\n",
    )
    .expect("package config");
    fs::write(renderer.join("@package.moth"), "").expect("renderer facade");
    let bootstrap = bootstrap_project_build(
        &HtmlProjectBuilder::new(),
        root,
        &BuildConfigInputSet::new(),
        None,
    );
    let Ok(bootstrap) = bootstrap else {
        panic!("app and selected package configs should bootstrap separately");
    };
    assert_eq!(bootstrap.config.project_name, "game");
    let owner = bootstrap.project_source_builder.expect("app source owner");
    let app_id = owner.config_source_id().expect("app config source ID");
    assert_eq!(
        owner
            .sources()
            .get(app_id)
            .unwrap()
            .canonical_os_path
            .as_deref(),
        Some(app_config.as_path())
    );
    assert_eq!(
        bootstrap
            .validated_directory_output_settings
            .unwrap()
            .release
            .relative_path,
        Path::new("_game_site")
    );
    let renderer = &bootstrap.selected_packages.packages["#renderer::2027.2-debug"];
    assert_eq!(renderer.config.project_name, "renderer");
    let package_id = renderer
        .sources
        .config_source_id()
        .expect("renderer config source ID");
    assert_eq!(
        renderer
            .sources
            .sources()
            .get(package_id)
            .unwrap()
            .canonical_os_path
            .as_deref(),
        Some(package_config.as_path())
    );
}

#[test]
fn installed_package_and_build_names_must_match_the_stored_spelling() {
    for spelling in ["Renderer/2027.2-debug", "renderer/2027.2-DEBUG"] {
        let directory = tempfile::tempdir().expect("package library");
        let library = directory.path().canonicalize().expect("library root");
        fs::create_dir_all(library.join(spelling)).expect("case-variant installation");
        // Casefolding metadata can find these paths even when realpath echoes the supplied spelling.
        let candidate =
            probe_candidate(&library, "renderer", "2027.2-debug").expect("exact lookup");
        assert!(
            matches!(candidate, Candidate::Missing | Candidate::Invalid { .. }),
            "lookup selected a differently spelled installation: {spelling}"
        );
    }
}

#[test]
fn invalid_and_ambiguous_installations_are_diagnosed_independently_of_library_order() {
    let directory = tempfile::tempdir().expect("project directory");
    let root = directory.path().canonicalize().expect("project root");
    let first = install_renderer(&root, "first");
    let second = install_renderer(&root, "second");
    let malformed = root.join("malformed/renderer/2027.2-debug");
    fs::create_dir_all(malformed.parent().expect("package directory")).expect("package directory");
    fs::write(&malformed, "").expect("non-directory installation");

    let select = |roots| {
        write_renderer_request(&root, roots);
        selection_error_facts(&root, "invalid_config.invalid_project_setting_value")
    };
    let invalid = select(r#"package_libraries = ["first", "second", "malformed"]"#);
    assert!(invalid.contains(&portable_path_text(&malformed)));
    assert_eq!(
        invalid,
        select(r#"package_libraries = ["malformed", "second", "first"]"#)
    );

    let ambiguous = select(r#"package_libraries = ["first", "second"]"#);
    assert!(ambiguous.contains(&portable_path_text(&first)));
    let second = portable_path_text(&second);
    assert!(ambiguous.iter().any(|fact| fact.contains(&second)));
    assert_eq!(
        ambiguous,
        select(r#"package_libraries = ["second", "first"]"#)
    );
}

#[cfg(unix)]
#[test]
fn escaping_package_directory_is_invalid_even_when_the_build_exists_only_in_another_library() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().expect("project directory");
    let root = directory.path().canonicalize().expect("project root");
    install_renderer(&root, "available");
    let unrelated = root.join("unrelated/renderer");
    fs::create_dir_all(&unrelated).expect("target without the exact build");
    fs::create_dir(root.join("escaped")).expect("second library");
    let escaping = root.join("escaped/renderer");
    symlink(&unrelated, &escaping).expect("escaping package directory alias");
    write_renderer_request(&root, r#"package_libraries = ["available", "escaped"]"#);

    let facts = selection_error_facts(&root, "invalid_config.invalid_project_setting_value");
    assert!(facts.contains(&portable_path_text(&escaping)));
    assert!(
        facts
            .iter()
            .any(|fact| fact.contains("inside its package library"))
    );
}

#[cfg(unix)]
#[test]
fn overlapping_selected_alias_roots_are_diagnosed_in_both_authored_orders() {
    let directory = tempfile::tempdir().expect("project directory");
    let root = directory.path().canonicalize().expect("project root");
    let renderer = install_renderer(&root, "packages");
    let audio = install_audio_alias(&root, &renderer);
    let config = root.join(CONFIG_FILE_NAME);
    for ((first_line, first_root), (second_line, second_root)) in [
        (
            ("@renderer::2027.2-debug", renderer.as_path()),
            ("@audio::2027.1", audio.as_path()),
        ),
        (
            ("@audio::2027.1", audio.as_path()),
            ("@renderer::2027.2-debug", renderer.as_path()),
        ),
    ] {
        fs::write(
            &config,
            format!("{first_line}\n{second_line}\nproject #= (name = \"game\")\n"),
        )
        .expect("project config with overlapping dependencies");
        assert_selected_root_overlap(&root, &config, second_line, second_root, first_root);
    }
}

#[cfg(unix)]
#[test]
fn transitive_alias_root_cannot_overlap_an_already_selected_build() {
    let directory = tempfile::tempdir().expect("project directory");
    let root = directory.path().canonicalize().expect("project root");
    let renderer = install_renderer_with_missing_dependency(&root);
    let audio = install_audio_alias(&root, &renderer);
    let config = renderer.join(CONFIG_FILE_NAME);
    let declaration = "@audio::2027.1";
    fs::write(
        &config,
        format!(
            "-- Private dependencies\n{declaration}\nproject #= (name = \"renderer\", version = \"2027.2-debug\")\n"
        ),
    )
    .expect("package config with an overlapping dependency");
    assert_selected_root_overlap(&root, &config, declaration, &audio, &renderer);
}

#[cfg(unix)]
#[test]
fn non_overlapping_build_directory_alias_is_selected_at_its_canonical_root() {
    let directory = tempfile::tempdir().expect("project directory");
    let root = directory.path().canonicalize().expect("project root");
    install_renderer(&root, "packages");
    let audio = install_audio_alias(&root, &root.join("packages/relocated"));
    fs::write(
        root.join(CONFIG_FILE_NAME),
        "@renderer::2027.2-debug\n@audio::2027.1\nproject #= (name = \"game\")\n",
    )
    .expect("project config with non-overlapping dependencies");
    let Ok(bootstrap) = bootstrap_project_build(
        &HtmlProjectBuilder::new(),
        root,
        &BuildConfigInputSet::new(),
        None,
    ) else {
        panic!("an installation alias to a disjoint build should be selected");
    };
    let selected = &bootstrap.selected_packages;
    let key = &selected.project_bindings["audio"].boundary_key;
    assert_eq!(key, "#audio::2027.1");
    assert_eq!(selected.packages[key].root, audio);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn filesystem_rejected_obver_label_is_diagnosed_at_the_authored_request() {
    let directory = tempfile::tempdir().expect("project directory");
    let root = directory.path().canonicalize().expect("project root");
    let package = root.join("packages/renderer");
    fs::create_dir_all(&package).expect("existing package name directory");
    let label = "a".repeat(300);
    let declaration = format!("@renderer::2027.2.0-{label}");
    let config = root.join(CONFIG_FILE_NAME);
    fs::write(
        &config,
        format!("-- Exact dependency\n{declaration}\nproject #= (name = \"game\")\n"),
    )
    .expect("project config with an oversized installation component");

    let facts = selection_error_facts_at(
        &root,
        "invalid_config.invalid_project_setting_value",
        &config,
        1,
        &declaration,
    );
    assert!(facts.contains(&portable_path_text(package.join(format!("2027.2-{label}")))));
    assert!(
        facts
            .iter()
            .any(|fact| fact.contains("names supported by the filesystem"))
    );
}

#[test]
fn selected_facade_must_be_an_exact_regular_file_before_following_config_dependencies() {
    let directory = tempfile::tempdir().expect("project directory");
    let root = directory.path().canonicalize().expect("project root");
    let renderer = install_renderer_with_missing_dependency(&root);
    let facade = renderer.join(SUPPORT_ROOT_FILE_NAME);

    fs::remove_file(&facade).expect("missing facade");
    let facts = selection_error_facts(&root, "invalid_config.source_package_missing_root");
    assert!(facts.contains(&portable_path_text(&renderer)));

    let wrong_case = renderer.join("@Package.moth");
    fs::write(&wrong_case, "").expect("case-variant facade");
    let facts = selection_error_facts(&root, "invalid_config.source_package_missing_root");
    assert!(facts.contains(&portable_path_text(&renderer)));
    fs::remove_file(wrong_case).expect("remove the case variant");

    fs::create_dir(&facade).expect("non-regular facade");
    fs::write(renderer.join(CONFIG_FILE_NAME), "project #= (name = 1)\n")
        .expect("invalid config must not mask the invalid facade");
    let facts = selection_error_facts(&root, "invalid_config.module_root_file_not_regular_file");
    assert!(facts.contains(&portable_path_text(&facade)));
}

#[cfg(unix)]
#[test]
fn selected_facade_must_not_escape_its_build_before_following_config_dependencies() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().expect("project directory");
    let root = directory.path().canonicalize().expect("project root");
    let renderer = install_renderer_with_missing_dependency(&root);
    let facade = renderer.join(SUPPORT_ROOT_FILE_NAME);
    let target = root.join("unrelated.moth");
    fs::write(&target, "").expect("outside facade target");
    fs::remove_file(&facade).expect("remove original facade");
    symlink(&target, &facade).expect("escaping facade alias");

    let facts = selection_error_facts(
        &root,
        "invalid_config.module_root_file_outside_claiming_module",
    );
    assert!(facts.contains(&portable_path_text(&facade)));
    assert!(facts.contains(&portable_path_text(&target)));
}

#[cfg(unix)]
#[test]
fn escaping_config_alias_is_diagnosed_at_the_request_without_loading_other_builds() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().expect("project directory");
    let root = directory.path().canonicalize().expect("project root");
    let selected = install_renderer_with_missing_dependency(&root);
    let config = selected.join(CONFIG_FILE_NAME);
    let unselected = selected.with_file_name("2027.2");
    fs::create_dir(&unselected).expect("unselected build");
    let target = unselected.join(CONFIG_FILE_NAME);
    fs::write(&target, "@not-a-valid-config:\n").expect("defective unselected config");
    fs::remove_file(&config).expect("replace the selected config with an alias");
    symlink(&target, &config).expect("escaping config alias");

    let facts = selection_error_facts(&root, "invalid_config.invalid_project_setting_value");
    assert!(facts.contains(&portable_path_text(&config)));
    assert!(
        facts
            .iter()
            .any(|fact| fact.contains("contained in the selected package build"))
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn invalid_required_file_alias_paths_are_diagnosed_at_the_authored_request() {
    use std::os::unix::fs::symlink;

    for name in [CONFIG_FILE_NAME, SUPPORT_ROOT_FILE_NAME] {
        let directory = tempfile::tempdir().expect("project directory");
        let root = directory.path().canonicalize().expect("project root");
        let selected = install_renderer_with_missing_dependency(&root);
        let path = selected.join(name);
        fs::remove_file(&path).expect("replace the required file with an alias");
        symlink("a".repeat(300), &path).expect("alias to an oversized path component");

        let facts = selection_error_facts(&root, "invalid_config.invalid_project_setting_value");
        assert!(facts.contains(&portable_path_text(&path)));
        assert!(
            facts
                .iter()
                .any(|fact| fact.contains("path names supported by the filesystem")),
            "expected the invalid filesystem path for {name}: {facts:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn selected_config_cannot_double_as_the_facade_before_dependency_resolution() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().expect("project directory");
    let root = directory.path().canonicalize().expect("project root");
    let selected = install_renderer_with_missing_dependency(&root);
    let config = selected.join(CONFIG_FILE_NAME);
    let facade = selected.join(SUPPORT_ROOT_FILE_NAME);
    fs::remove_file(&facade).expect("replace original facade");
    symlink(&config, &facade).expect("facade alias to the config");

    let facts = selection_error_facts(
        &root,
        "invalid_config.module_root_file_outside_claiming_module",
    );
    assert!(facts.contains(&portable_path_text(&facade)));
    assert!(facts.contains(&portable_path_text(&config)));
}

fn write_renderer_request(root: &Path, project_fields: &str) {
    fs::write(
        root.join(CONFIG_FILE_NAME),
        format!("@renderer::2027.2-debug\nproject #= (name = \"game\", {project_fields})\n"),
    )
    .expect("project config");
}

fn install_renderer(root: &Path, library: &str) -> PathBuf {
    let renderer = root.join(library).join("renderer/2027.2-debug");
    fs::create_dir_all(&renderer).expect("renderer installation");
    fs::write(
        renderer.join(CONFIG_FILE_NAME),
        "project #= (name = \"renderer\", version = \"2027.2-debug\")\n",
    )
    .expect("renderer config");
    fs::write(renderer.join(SUPPORT_ROOT_FILE_NAME), "").expect("renderer facade");
    renderer
}

fn install_renderer_with_missing_dependency(root: &Path) -> PathBuf {
    write_renderer_request(root, r#"package_libraries = ["packages"]"#);
    let renderer = install_renderer(root, "packages");
    fs::write(
        renderer.join(CONFIG_FILE_NAME),
        "@audio::2027.1\nproject #= (name = \"renderer\", version = \"2027.2-debug\")\n",
    )
    .expect("renderer config declaring a missing dependency");
    renderer
}

#[cfg(unix)]
fn install_audio_alias(root: &Path, installation_parent: &Path) -> PathBuf {
    use std::os::unix::fs::symlink;

    let target = installation_parent.join("audio/2027.1");
    fs::create_dir_all(&target).expect("audio installation");
    fs::write(
        target.join(CONFIG_FILE_NAME),
        "project #= (name = \"audio\", version = \"2027.1\")\n",
    )
    .expect("audio config");
    fs::write(target.join(SUPPORT_ROOT_FILE_NAME), "").expect("audio facade");
    let lookup_parent = root.join("packages/audio");
    fs::create_dir(&lookup_parent).expect("audio lookup parent");
    symlink(&target, lookup_parent.join("2027.1")).expect("audio build directory alias");
    target
}

#[cfg(unix)]
fn assert_selected_root_overlap(
    root: &Path,
    config: &Path,
    line: &str,
    requested_root: &Path,
    selected_root: &Path,
) {
    let facts = selection_error_facts_at(
        root,
        "invalid_config.invalid_project_setting_value",
        config,
        1,
        line,
    );
    assert!(facts.contains(&portable_path_text(requested_root)));
    let conflicting_path = format!("'{}'", portable_path_text(selected_root));
    assert!(
        facts
            .iter()
            .any(|fact| { fact.contains("does not overlap") && fact.contains(&conflicting_path) }),
        "missing the already selected root in {facts:?}"
    );
}

fn selection_error_facts(root: &Path, reason: &str) -> Vec<String> {
    selection_error_facts_at(
        root,
        reason,
        &root.join(CONFIG_FILE_NAME),
        0,
        "@renderer::2027.2-debug",
    )
}

fn selection_error_facts_at(
    root: &Path,
    reason: &str,
    config: &Path,
    line_index: u32,
    line: &str,
) -> Vec<String> {
    let Err(failure) = bootstrap_project_build(
        &HtmlProjectBuilder::new(),
        root.to_path_buf(),
        &BuildConfigInputSet::new(),
        None,
    ) else {
        panic!("expected package selection to fail: {reason}");
    };
    let reports = failure
        .into_diagnostic_reports()
        .expect("authored diagnostic");
    let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
    let (report, diagnostic) = errors.next().expect("selection diagnostic");
    assert!(errors.next().is_none(), "expected one selection error");
    assert_eq!(diagnostic.descriptor().code, "MOTH-CONFIG-0001");
    assert_eq!(diagnostic.reason_key(), Some(reason));
    let position = DiagnosticRenderContext::for_report(report)
        .site_position(diagnostic.primary_site())
        .expect("authored request site");
    assert_eq!(position.host_path, Some(config));
    assert_eq!(position.start.line, line_index);
    assert_eq!(position.line, line);
    diagnostic
        .string_ids()
        .iter()
        .map(|id| report.context().strings().resolve(*id).to_owned())
        .collect()
}
