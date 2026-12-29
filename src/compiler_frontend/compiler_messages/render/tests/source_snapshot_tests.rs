//! Rendering retained source and diagnostic identities after their producing owners end.

use crate::build_system::create_project_modules::{
    FrontendCompilationMode, compile_project_frontend_with_inputs,
};
use crate::builder_surface::{BuilderSurface, PackageOrigin};
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_errors::{CompilationOutcome, CompilationResult};
use crate::compiler_frontend::compiler_messages::diagnostic_bag::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow::unreachable_match_arm;
use crate::compiler_frontend::compiler_messages::diagnostics::families::imports::import_name_collision;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations::{
    duplicate_declaration, unknown_value_name,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::invalid_template_structure;
use crate::compiler_frontend::compiler_messages::diagnostics::freeze::InstallMode;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::{
    DurableLabelMessage, GenericSubstitutionDiagnostic, LabelDraftMessage,
};
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::{
    CompactDiagnosticBagForTest, compact_bag_for_test,
};
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::render::dev_server::render_compilation_result_html;
use crate::compiler_frontend::compiler_messages::render::subject::DiagnosticSubject;
use crate::compiler_frontend::compiler_messages::render::terminal::{
    format_guidance_view, format_label_messages_view, format_terminal_source_frame_for_test,
};
use crate::compiler_frontend::compiler_messages::render::terse::format_terse_diagnostic_view;
use crate::compiler_frontend::compiler_messages::render::{
    DiagnosticRenderContext, compact_label_message_text, primary_caret_padding,
    primary_underline_length,
};
use crate::compiler_frontend::compiler_messages::{
    InvalidTemplateStructureReason, SlotLoopOperation,
};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, FrozenIdentityContext, FrozenIdentityHandle, LocalSpan, SourceDatabase,
    SourceId, SourceSpan,
};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::projects::settings::Config;
use std::fs;
use std::sync::Arc;

fn compact_draft_for_test(draft: DiagnosticDraft) -> CompactDiagnosticBagForTest {
    compact_bag_for_test(DiagnosticBag::from(draft), None)
}

fn frozen_failure_for_test(
    draft: DiagnosticDraft,
    string_table: StringTable,
    source_database: Option<SourceDatabase>,
) -> CompilationResult<()> {
    let prepared = PreparedDiagnosticBatch::capture_from_bag(
        DiagnosticBag::from(draft),
        string_table,
        None,
        None,
    );
    let mut accumulator = BoundaryAccumulator::new();
    accumulator.append_prepared(
        prepared,
        source_database.map(|database| (Arc::new(database), None)),
    );
    accumulator
        .finish(InstallMode::Frozen)
        .map(CompilationOutcome::Diagnosed)
}

fn diagnosed_reports<T>(
    result: &CompilationResult<T>,
) -> &crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet {
    match result {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        Err(_) => panic!("expected diagnosed result, got infrastructure errors"),
        Ok(CompilationOutcome::Success { .. }) => {
            panic!("expected diagnosed result, got successful compilation")
        }
    }
}

#[test]
fn rendered_source_frame_uses_retained_snapshot_after_disk_mutation() {
    let temporary_directory = tempfile::tempdir().expect("should create temporary directory");
    let source_path = temporary_directory.path().join("main.moth");
    fs::write(&source_path, "disk version\n").expect("should write initial source");

    let mut string_table = StringTable::new();
    let mut source_database = SourceDatabase::build(
        std::iter::once(source_path.as_path()),
        &source_path,
        None,
        &mut string_table,
    )
    .expect("source identity should build");
    let source_id = source_database
        .get_by_canonical_path(&source_path)
        .expect("source should be registered")
        .id;
    source_database
        .retain_text(source_id, "compiled snapshot\n".to_owned())
        .expect("compiled source should be retained");

    fs::write(&source_path, "newer disk version\n").expect("should mutate source on disk");

    let name = string_table.intern("undefined_thing");
    let mut span_builder = ExtendedSpanBuilder::new();
    let local_span =
        LocalSpan::exact(0, 6, &mut span_builder).expect("primary span should fit inline");
    let diagnostic = unknown_value_name(name, Some(SourceSpan::new(source_id, local_span)));
    let prepared = PreparedDiagnosticBatch::capture_from_bag(
        DiagnosticBag::from(diagnostic),
        string_table,
        None,
        None,
    );
    let mut accumulator = BoundaryAccumulator::new();
    accumulator.append_prepared(prepared, Some((Arc::new(source_database), None)));
    let failure: CompilationResult<()> = accumulator
        .finish(InstallMode::Frozen)
        .map(CompilationOutcome::Diagnosed);
    let rendered = render_compilation_result_html(&failure, temporary_directory.path());

    assert!(
        rendered.contains("compiled snapshot"),
        "the source frame should use the retained compiled snapshot: {rendered}"
    );
    assert!(
        !rendered.contains("newer disk version"),
        "the source frame must not reread the mutated source file: {rendered}"
    );
}

#[test]
fn unresolved_source_span_without_owner_has_no_frozen_position_or_frame() {
    let temporary_directory = tempfile::tempdir().expect("temporary directory should exist");
    let mut string_table = StringTable::new();
    let name = string_table.intern("undefined_thing");
    let diagnostic = unknown_value_name(name, Some(inline_span(SourceId::from_index(1), 0, 5)));
    let prepared = PreparedDiagnosticBatch::capture_from_bag(
        DiagnosticBag::from(diagnostic),
        string_table,
        None,
        None,
    );
    let mut accumulator = BoundaryAccumulator::new();
    accumulator.append_prepared(prepared, None);
    let failure: CompilationResult<()> = accumulator
        .finish(InstallMode::Frozen)
        .map(CompilationOutcome::Diagnosed);
    let (report, view) = diagnosed_reports(&failure)
        .iter()
        .next()
        .expect("the unresolved diagnostic should remain in the frozen report");
    let context = DiagnosticRenderContext::for_report(report);
    assert!(
        context.site_position(view.primary_site()).is_none(),
        "a source span without an owning database must remain position-less"
    );

    let rendered = render_compilation_result_html(&failure, temporary_directory.path());
    assert!(rendered.contains("undefined_thing"));
    assert!(
        !rendered.contains("source-frame"),
        "an unresolved source span must not fabricate a source frame: {rendered}"
    );
}

#[test]
fn materialised_diagnostic_renders_owned_requester_and_donor_snapshots_after_service_exit() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let project_directory = tempfile::tempdir().expect("the project directory should exist");
    let donor_directory = tempfile::tempdir().expect("the donor directory should exist");
    let source_root = project_directory.path().join("src");
    fs::create_dir_all(&source_root).expect("the requester source root should exist");
    let requester_path = source_root.join("@entry.moth");
    let donor_path = donor_directory.path().join("@package.moth");
    const REQUESTER: &str = "@builder/test/pkg outer\nvalue I32 = outer(1)\n";
    const DONOR: &str = "U = {}\ninner {text String, result U  -> U:\n    return result\n}\nT = {}\n$export\nouter {value T  -> I32:\n    return inner(value, 1)\n}\n";
    fs::write(&requester_path, REQUESTER).expect("the requester should be written");
    fs::write(&donor_path, DONOR).expect("the donor should be written");
    fs::write(
        project_directory.path().join("@config.moth"),
        "[in project_name:snapshots]\n[in entry_root:src]\n",
    )
    .expect("the config should be written");
    let requester_path =
        fs::canonicalize(requester_path).expect("the requester should canonicalise");
    let donor_path = fs::canonicalize(donor_path).expect("the donor should canonicalise");

    // Return only the report. The complete module transaction, provider preparation, caller
    // configuration and mutable source owners end before any source or type is rendered.
    let failure: CompilationResult<()> = {
        let mut config = Config::new(project_directory.path().to_path_buf());
        let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
        let mut surface = BuilderSurface::with_mandatory_core();
        surface
            .source_packages
            .register_filesystem_root(
                "builder/test/pkg",
                donor_directory.path().to_path_buf(),
                PackageOrigin::Builder,
            )
            .expect("test source root should register");
        let mut source_files = None;
        let mut project_source_builder = None;
        let frontend = compile_project_frontend_with_inputs(
            &mut config,
            None,
            &StyleDirectiveRegistry::built_ins(),
            &mut surface,
            &mut warning_owner,
            &mut source_files,
            &mut project_source_builder,
            Default::default(),
            &BuildConfigInputSet::new(),
            FrontendCompilationMode::Canonical,
        )
        .expect("the generated source diagnosis should return its complete transaction");
        let CompilationOutcome::Diagnosed(reports) = frontend else {
            panic!("generated source diagnosis should use the diagnosed result lane");
        };
        Ok(CompilationOutcome::Diagnosed(reports))
    };
    fs::write(&requester_path, "requester disk replacement\n")
        .expect("the requester should be replaced");
    fs::write(&donor_path, "donor disk replacement\n").expect("the donor should be replaced");

    let mut reports = diagnosed_reports(&failure).iter();
    let (report, view) = reports
        .next()
        .expect("the concrete donor call must retain one typed mismatch");
    assert!(reports.next().is_none());
    let context = DiagnosticRenderContext::for_report(report);

    let primary = context
        .site_position(view.primary_site())
        .expect("the retained requester span should resolve");
    assert_eq!(primary.host_path, Some(requester_path.as_path()));
    assert_eq!(primary.line, "value I32 = outer(1)");
    assert_eq!(primary.start.line, 1);

    let labels = view.durable_labels().collect::<Vec<_>>();
    assert_eq!(labels.len(), 3);
    let rendered_labels = labels
        .iter()
        .map(|label| {
            compact_label_message_text(label.message, view.types(), context)
                .expect("each retained label has a message")
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rendered_labels,
        vec![
            "generic body operation failed here".to_owned(),
            "generic function declared here".to_owned(),
            "generic substitution: T = I32".to_owned(),
        ]
    );
    let DurableLabelMessage::GenericInstantiationSubstitutions(substitutions) = labels[2].message
    else {
        panic!("the last label should retain generic substitutions");
    };
    assert_eq!(substitutions.iter().count(), 1);

    let terse = format_terse_diagnostic_view(view, context);
    assert!(
        terse.contains("Type mismatch in function argument: expected String, found I32"),
        "the frozen type mismatch must retain direction and context: {terse}"
    );

    for (label, expected_line) in labels
        .iter()
        .zip(["    return inner(value, 1)", "outer {value T  -> I32:"])
    {
        let donor = context
            .site_position(label.site)
            .expect("the retained donor label should resolve in its own domain");
        assert_eq!(donor.host_path, Some(donor_path.as_path()));
        assert_eq!(donor.line, expected_line);
        assert_eq!(
            primary.source, donor.source,
            "colliding source IDs still resolve through their explicit provenance"
        );
    }

    let rendered = render_compilation_result_html(&failure, project_directory.path());
    assert!(
        rendered.contains(r#"<span class="source-line">value I32 = outer(1)</span>"#),
        "the source frame should render the exact compiled requester line: {rendered}"
    );
    assert!(rendered.contains("String") && rendered.contains("I32"));
    assert!(!rendered.contains("disk replacement"));
    assert_eq!(rendered.matches("source-frame").count(), 1);
}

/// Build one database whose single source is `src/<relative_name>` with the given retained text.
fn retained_source_database(
    directory: &std::path::Path,
    relative_name: &str,
    text: &str,
    string_table: &mut StringTable,
) -> (SourceDatabase, SourceId) {
    let source_root = directory.join("src");
    fs::create_dir_all(&source_root).expect("should create source root");
    let source_path = source_root.join(relative_name);
    fs::write(&source_path, text).expect("should write source");

    let mut source_database = SourceDatabase::build(
        std::iter::once(source_path.as_path()),
        &source_root,
        None,
        string_table,
    )
    .expect("source identity should build");
    let source_id = source_database
        .get_by_canonical_path(&source_path)
        .expect("source should be registered")
        .id;
    source_database
        .retain_text(source_id, text.to_owned())
        .expect("compiled source should be retained");

    (source_database, source_id)
}
fn inline_span(source: SourceId, start: u32, length: u32) -> SourceSpan {
    let mut builder = ExtendedSpanBuilder::new();
    SourceSpan::new(
        source,
        LocalSpan::exact(start, length, &mut builder).expect("test span should fit inline"),
    )
}

#[test]
fn slot_loop_remedies_keep_pipe_examples_out_of_terse_fields() {
    let directory = tempfile::tempdir().expect("test directory");
    let mut strings = StringTable::new();
    let text = concat!(
        "a #String = [loop from [I32]:x]\n",
        "b #String = [1, loop from [I32] |n|:[n]]\n",
        "c #String = [loop from [I32] |n|:[n + 1]]\n",
    );
    let (database, source) =
        retained_source_database(directory.path(), "slots.moth", text, &mut strings);
    let identity = FrozenIdentityContext::from_parts(strings, database);
    let context = DiagnosticRenderContext::new(identity.strings()).with_frozen_identity(&identity);
    for (reason, token, location, remedy, example) in [
        (
            InvalidTemplateStructureReason::SlotLoopMissingItemBinding,
            ":x",
            "1:29",
            "item name between pipes",
            "|item|",
        ),
        (
            InvalidTemplateStructureReason::SlotLoopSharedHead,
            "loop from [I32] |n|",
            "2:17",
            "own template",
            "|item|",
        ),
        (
            InvalidTemplateStructureReason::SlotLoopUnsupportedOperation {
                operation: SlotLoopOperation::Arithmetic,
            },
            "+",
            "3:37",
            "ordinary loop",
            "|product|",
        ),
    ] {
        let start = text
            .find(token)
            .expect("fixture contains the offending token");
        let compact = compact_draft_for_test(invalid_template_structure(
            reason,
            Some(inline_span(source, start as u32, 1)),
        ));
        let view = compact.first().expect("slot loop diagnosis");
        let terse = format_terse_diagnostic_view(view, context);
        let fields: Vec<_> = terse.split('|').collect();
        assert_eq!(fields.len(), 5, "{terse}");
        assert_eq!(
            &fields[..4],
            ["E", "MOTH-SYNTAX-0022", "src/slots.moth", location]
        );
        assert!(fields[4].contains(remedy), "{terse}");
        assert!(!fields[4].contains('/'), "{terse}");
        let guidance = format_guidance_view(view, context);
        assert!(
            guidance.iter().any(|line| line.contains(example)),
            "{guidance:?}"
        );
    }
}

#[test]
fn ordinary_loop_binding_remedies_keep_pipe_examples_out_of_terse_fields() {
    use crate::compiler_frontend::compiler_messages::InvalidLoopHeaderReason;
    use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow::invalid_loop_header;

    let directory = tempfile::tempdir().expect("test directory");
    let mut strings = StringTable::new();
    let text = concat!(
        "loop 0 to 10 i {}\n",
        "loop 0 to 10 n, index {}\n",
        "loop true |item| {}\n",
        "loop count |index| {}\n",
    );
    let (database, source) =
        retained_source_database(directory.path(), "loops.moth", text, &mut strings);
    let identity = FrozenIdentityContext::from_parts(strings, database);
    let context = DiagnosticRenderContext::new(identity.strings()).with_frozen_identity(&identity);

    for (reason, marker, token, location, remedy, example) in [
        (
            InvalidLoopHeaderReason::BareSingleBinding,
            "i {}",
            "i",
            "1:14",
            "vertical bars after the collection source or range",
            "|item|",
        ),
        (
            InvalidLoopHeaderReason::BareDualBinding,
            "n, index",
            "n",
            "2:14",
            "vertical bars and separate them with a comma",
            "|item, index|",
        ),
        (
            InvalidLoopHeaderReason::BindingsOnConditionalLoop,
            "|item|",
            "|item|",
            "3:11",
            "vertical bars on a collection or range loop",
            "loop items |item|",
        ),
        (
            InvalidLoopHeaderReason::CollectionSourceNotCollection { found_type: None },
            "count",
            "count",
            "4:6",
            "use 'to' or 'through' for numeric iteration",
            "loop 0 to 10 |i|",
        ),
    ] {
        let start = text
            .find(marker)
            .expect("fixture contains the diagnostic site");
        let span = inline_span(source, start as u32, token.len() as u32);
        let compact = compact_draft_for_test(invalid_loop_header(reason, Some(span)));
        let view = compact.first().expect("ordinary loop diagnosis");
        let terse = format_terse_diagnostic_view(view, context);
        let fields: Vec<_> = terse.split('|').collect();
        assert_eq!(fields.len(), 5, "{terse}");
        assert_eq!(
            &fields[..4],
            ["E", "MOTH-SYNTAX-0029", "src/loops.moth", location]
        );
        assert!(fields[4].contains(remedy), "{terse}");
        assert!(!fields[4].contains('/'), "{terse}");

        let terminal = format_guidance_view(view, context);
        assert_eq!(terminal[0], fields[4]);
        assert!(
            terminal[1..].iter().any(|line| line.contains(example)),
            "{terminal:?}"
        );
    }
}

#[test]
fn empty_retained_file_eof_position_preserves_path_coordinates_and_excerpt() {
    let temporary_directory = tempfile::tempdir().expect("should create temporary directory");
    let mut string_table = StringTable::new();
    let (source_database, source_id) = retained_source_database(
        temporary_directory.path(),
        "main.moth",
        "",
        &mut string_table,
    );
    let name = string_table.intern("eof");

    let frozen_identity = FrozenIdentityContext::from_parts(string_table, source_database);
    let frozen_context = DiagnosticRenderContext::new(frozen_identity.strings())
        .with_frozen_identity(&frozen_identity);
    let compact =
        compact_draft_for_test(unknown_value_name(name, Some(inline_span(source_id, 0, 0))));
    let view = compact
        .first()
        .expect("the compact diagnostic should remain");
    let position = frozen_context
        .site_position(view.primary_site())
        .expect("empty-file EOF should resolve in the frozen source database");
    assert_eq!(position.source, source_id);
    assert_eq!(position.path, std::path::PathBuf::from("src/main.moth"));
    assert_eq!(position.start.line, 0);
    assert_eq!(position.start.column, 0);
    assert_eq!(position.end.line, 0);
    assert_eq!(position.end.column, 0);
    assert_eq!(position.line, "");

    let invalid_source = compact_draft_for_test(unknown_value_name(
        name,
        Some(SourceSpan::new(
            SourceId::from_index(99),
            LocalSpan::source_start(),
        )),
    ));
    let invalid_source_view = invalid_source
        .first()
        .expect("the invalid-source diagnostic should remain");
    assert!(
        frozen_context
            .site_position(invalid_source_view.primary_site())
            .is_none(),
        "an unknown source identity must remain unresolved in the frozen database"
    );
    let invalid_range =
        compact_draft_for_test(unknown_value_name(name, Some(inline_span(source_id, 1, 0))));
    let invalid_range_view = invalid_range
        .first()
        .expect("the invalid-range diagnostic should remain");
    assert!(
        frozen_context
            .site_position(invalid_range_view.primary_site())
            .is_none(),
        "an out-of-range empty-file offset must remain unresolved in the frozen database"
    );
}

#[test]
fn spanless_message_label_renders_without_a_source_position() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("value");
    let diagnostic = duplicate_declaration(name, None)
        .with_label(None, Some(LabelDraftMessage::PreviousDeclaration))
        .with_label(
            Some(SourceSpan::new(
                SourceId::from_index(99),
                LocalSpan::source_start(),
            )),
            Some(LabelDraftMessage::PreviousDeclaration),
        );
    let compact = compact_draft_for_test(diagnostic);
    let view = compact
        .first()
        .expect("the compact diagnostic should remain");
    let rendered = format_label_messages_view(view, DiagnosticRenderContext::new(&string_table));

    assert_eq!(
        rendered,
        vec!["info: - previous declaration here"],
        "spanless labels render their message while unresolved spans remain omitted"
    );
}

#[test]
fn duplicate_declaration_label_wording_follows_same_source_order() {
    let temporary_directory = tempfile::tempdir().expect("should create temporary directory");
    let mut string_table = StringTable::new();
    let name = string_table.intern("value");
    let (source_database, source_id) = retained_source_database(
        temporary_directory.path(),
        "main.moth",
        "value value\n",
        &mut string_table,
    );
    let identity = FrozenIdentityContext::from_parts(string_table, source_database);
    let context = DiagnosticRenderContext::new(identity.strings()).with_frozen_identity(&identity);
    let earlier = inline_span(source_id, 0, 5);
    let later = inline_span(source_id, 6, 5);

    for (primary, related, expected_label) in [
        (earlier, later, "info: 1:7 - conflicting declaration here"),
        (later, earlier, "info: 1:1 - previous declaration here"),
    ] {
        let diagnostic = duplicate_declaration(name, Some(primary))
            .with_label(Some(related), Some(LabelDraftMessage::PreviousDeclaration));
        let compact = compact_draft_for_test(diagnostic);
        let view = compact
            .first()
            .expect("the duplicate declaration should remain");

        assert_eq!(
            format_label_messages_view(view, context),
            vec![expected_label]
        );
    }
}

#[test]
fn message_less_label_on_a_compact_family_renders_only_its_location() {
    let temporary_directory = tempfile::tempdir().expect("should create temporary directory");
    let mut string_table = StringTable::new();
    let name = string_table.intern("value");
    let (source_database, source_id) = retained_source_database(
        temporary_directory.path(),
        "main.moth",
        "alpha\nbeta\n",
        &mut string_table,
    );
    let identity = Arc::new(FrozenIdentityContext::from_parts(
        string_table,
        source_database,
    ));
    let diagnostic = duplicate_declaration(name, Some(inline_span(source_id, 6, 4)))
        .with_label(Some(inline_span(source_id, 0, 5)), None);
    let compact = compact_draft_for_test(diagnostic);
    let view = compact
        .first()
        .expect("the compact diagnostic should remain");
    let context = DiagnosticRenderContext::new(identity.strings()).with_frozen_identity(&identity);

    let rendered = format_label_messages_view(view, context);

    assert_eq!(
        rendered,
        vec!["info: 1:1"],
        "a message-less label renders only its location"
    );
}

#[test]
fn aggregated_diagnostics_keep_their_own_snapshot_across_prepared_appends() {
    let alpha_directory = tempfile::tempdir().expect("should create alpha directory");
    let beta_directory = tempfile::tempdir().expect("should create beta directory");
    let mut string_table = StringTable::new();

    // Two independently rooted sources share a display path, so source identities—not paths—
    // distinguish their retained snapshots.
    let (alpha_database, alpha_source) = retained_source_database(
        alpha_directory.path(),
        "main.moth",
        "alpha_snapshot\n",
        &mut string_table,
    );
    let (beta_database, beta_source) = retained_source_database(
        beta_directory.path(),
        "main.moth",
        "beta_snapshot\n",
        &mut string_table,
    );

    let alpha_name = string_table.intern("alpha_value");
    let beta_name = string_table.intern("beta_value");
    let mut alpha_builder = ExtendedSpanBuilder::new();
    let alpha_span = LocalSpan::exact(0, 5, &mut alpha_builder).unwrap();
    let mut beta_builder = ExtendedSpanBuilder::new();
    let beta_span = LocalSpan::exact(0, 4, &mut beta_builder).unwrap();
    let alpha_batch = PreparedDiagnosticBatch::capture_from_bag(
        DiagnosticBag::from_diagnostics(vec![
            unreachable_match_arm(None),
            unknown_value_name(alpha_name, Some(SourceSpan::new(alpha_source, alpha_span))),
        ]),
        string_table.clone(),
        None,
        None,
    );
    let beta_batch = PreparedDiagnosticBatch::capture_from_bag(
        DiagnosticBag::from(unknown_value_name(
            beta_name,
            Some(SourceSpan::new(beta_source, beta_span)),
        )),
        string_table,
        None,
        None,
    );

    // Direct prepared appends preserve push order and each batch's source snapshot.
    let mut accumulator = BoundaryAccumulator::new();
    accumulator.append_prepared(alpha_batch, Some((Arc::new(alpha_database), None)));
    accumulator.append_prepared(beta_batch, Some((Arc::new(beta_database), None)));
    let failure: CompilationResult<()> = accumulator
        .finish(InstallMode::Frozen)
        .map(CompilationOutcome::Diagnosed);
    let rendered = render_compilation_result_html(&failure, alpha_directory.path());
    let alpha_frame = rendered
        .split("<article")
        .find(|article| article.contains("alpha_value"))
        .expect("the alpha diagnostic should render");
    let beta_frame = rendered
        .split("<article")
        .find(|article| article.contains("beta_value"))
        .expect("the beta diagnostic should render");

    assert!(
        alpha_frame.contains("alpha_snapshot") && !alpha_frame.contains("beta_snapshot"),
        "the alpha diagnostic must render its own snapshot: {alpha_frame}"
    );
    assert!(
        beta_frame.contains("beta_snapshot") && !beta_frame.contains("alpha_snapshot"),
        "the beta diagnostic must render its own snapshot: {beta_frame}"
    );
}

#[test]
fn rendered_source_lines_match_tokenizer_line_breaks() {
    let cases: &[(&str, &[&str])] = &[
        ("hello\r\nworld\r\n", &["hello", "world"]),
        ("a\rb", &["a", "b"]),
        ("trailing\r", &["trailing"]),
        ("mixed\r\n\rlone\n", &["mixed", "", "lone"]),
    ];

    for (text, expected_lines) in cases {
        let temporary_directory = tempfile::tempdir().expect("should create temporary directory");
        let mut string_table = StringTable::new();
        let (source_database, source_id) = retained_source_database(
            temporary_directory.path(),
            "main.moth",
            text,
            &mut string_table,
        );
        let line_name = string_table.intern("line");
        let eof_name = string_table.intern("eof");
        let frozen_identity = FrozenIdentityContext::from_parts(string_table, source_database);
        let context = DiagnosticRenderContext::new(frozen_identity.strings())
            .with_frozen_identity(&frozen_identity);

        let mut offset = 0u32;
        for (line_number, expected_line) in expected_lines.iter().enumerate() {
            let compact = compact_draft_for_test(unknown_value_name(
                line_name,
                Some(inline_span(source_id, offset, expected_line.len() as u32)),
            ));
            let view = compact
                .first()
                .expect("the compact diagnostic should remain");
            let position = context
                .site_position(view.primary_site())
                .expect("an exact source span should resolve to a position");
            assert_eq!(position.start.line, line_number as u32);
            assert_eq!(position.line, *expected_line);

            offset += expected_line.len() as u32;
            if let Some(next) = text.as_bytes().get(offset as usize) {
                if *next == b'\r' {
                    offset += 1;
                    if text.as_bytes().get(offset as usize) == Some(&b'\n') {
                        offset += 1;
                    }
                } else if *next == b'\n' {
                    offset += 1;
                }
            }
        }

        if text.ends_with('\r') || text.ends_with('\n') {
            let compact = compact_draft_for_test(unknown_value_name(
                eof_name,
                Some(inline_span(source_id, text.len() as u32, 0)),
            ));
            let view = compact
                .first()
                .expect("the compact EOF diagnostic should remain");
            let position = context
                .site_position(view.primary_site())
                .expect("EOF after a terminator should resolve to the final authored line");
            assert_eq!(
                position.start.line,
                expected_lines.len() as u32 - 1,
                "{text:?}: EOF should stay on the final authored line"
            );
            assert_eq!(
                position.start.column,
                expected_lines
                    .last()
                    .map(|line| line.chars().count() as u32)
                    .unwrap_or(0),
                "{text:?}: EOF should resolve to the visible line end"
            );
            assert_eq!(
                position.line,
                expected_lines.last().copied().unwrap_or(""),
                "{text:?}: EOF should use the final authored line"
            );
        }
    }
}

#[test]
fn rendered_crlf_source_line_matches_str_lines() {
    let temporary_directory = tempfile::tempdir().expect("should create temporary directory");
    let mut string_table = StringTable::new();
    let text = "hello\r\nworld\r\n";
    let (source_database, source_id) = retained_source_database(
        temporary_directory.path(),
        "main.moth",
        text,
        &mut string_table,
    );

    let name = string_table.intern("undefined_thing");
    let diagnostic = unknown_value_name(name, Some(inline_span(source_id, 0, 5)));
    let prepared = PreparedDiagnosticBatch::capture_from_bag(
        DiagnosticBag::from(diagnostic),
        string_table,
        None,
        None,
    );
    let mut accumulator = BoundaryAccumulator::new();
    accumulator.append_prepared(prepared, Some((Arc::new(source_database), None)));
    let failure: CompilationResult<()> = accumulator
        .finish(InstallMode::Frozen)
        .map(CompilationOutcome::Diagnosed);
    let rendered = render_compilation_result_html(&failure, temporary_directory.path());
    assert!(
        rendered.contains(r#"<span class="source-line">hello</span>"#),
        "the source frame must render the CRLF line without a trailing CR: {rendered}"
    );
    assert!(
        !rendered.contains('\r'),
        "rendered HTML must not keep a CR from the line terminator: {rendered}"
    );
}

#[test]
fn renderers_resolve_multibyte_primary_span_to_scalar_columns() {
    let temporary_directory = tempfile::tempdir().expect("should create temporary directory");
    let mut string_table = StringTable::new();
    let (source_database, source_id) = retained_source_database(
        temporary_directory.path(),
        "main.moth",
        "éébad\n",
        &mut string_table,
    );

    let name = string_table.intern("bad");
    let failure = frozen_failure_for_test(
        unknown_value_name(name, Some(inline_span(source_id, 4, 3))),
        string_table,
        Some(source_database),
    );
    let (report, view) = diagnosed_reports(&failure)
        .iter()
        .next()
        .expect("the compact diagnostic should remain");
    let context = DiagnosticRenderContext::for_report(report);
    let position = context
        .site_position(view.primary_site())
        .expect("the primary span should resolve against the retained source");
    assert_eq!(position.start.line, 0);
    assert_eq!(position.start.column, 2);
    assert_eq!(position.end.line, 0);
    assert_eq!(position.end.column, 5);
    assert_eq!(primary_underline_length(&position, "éébad"), 3);

    let terse = format_terse_diagnostic_view(view, context);
    assert!(
        terse.contains("|1:3|"),
        "terse output used stale columns: {terse}"
    );

    let rendered = render_compilation_result_html(&failure, temporary_directory.path());
    assert!(
        rendered.contains(":1:3</a>"),
        "HTML output used stale columns: {rendered}"
    );
    assert!(
        rendered.contains(r#"class="source-caret">  ^^^</span>"#),
        "HTML caret must start at scalar column 2: {rendered}"
    );
}

#[test]
fn renderers_underline_half_open_reanchored_span_exactly() {
    let temporary_directory = tempfile::tempdir().expect("should create temporary directory");
    let mut string_table = StringTable::new();
    let (source_database, source_id) = retained_source_database(
        temporary_directory.path(),
        "main.moth",
        "xx café!\n",
        &mut string_table,
    );

    let name = string_table.intern("café");
    let failure = frozen_failure_for_test(
        unknown_value_name(name, Some(inline_span(source_id, 3, 5))),
        string_table,
        Some(source_database),
    );
    let (report, view) = diagnosed_reports(&failure)
        .iter()
        .next()
        .expect("the compact diagnostic should remain");
    let context = DiagnosticRenderContext::for_report(report);
    let position = context
        .site_position(view.primary_site())
        .expect("the primary span should resolve against the retained source");
    assert_eq!(position.start.column, 3);
    assert_eq!(position.end.column, 7);
    assert_eq!(primary_underline_length(&position, "xx café!"), 4);

    let rendered = render_compilation_result_html(&failure, temporary_directory.path());
    assert!(
        rendered.contains(r#"class="source-caret">   ^^^^</span>"#),
        "half-open span must underline exactly four authored scalars: {rendered}"
    );
    assert!(
        !rendered.contains(r#"class="source-caret">   ^^^^^</span>"#),
        "the multibyte final scalar must not add an extra caret: {rendered}"
    );
}
#[test]
fn renderers_expand_a_preceding_tab_to_the_configured_stop_for_carets() {
    let temporary_directory = tempfile::tempdir().expect("should create temporary directory");
    let mut string_table = StringTable::new();
    let (source_database, source_id) = retained_source_database(
        temporary_directory.path(),
        "main.moth",
        "a\tb\n",
        &mut string_table,
    );

    let name = string_table.intern("b");
    let failure = frozen_failure_for_test(
        unknown_value_name(name, Some(inline_span(source_id, 2, 1))),
        string_table,
        Some(source_database),
    );
    let (report, view) = diagnosed_reports(&failure)
        .iter()
        .next()
        .expect("the compact diagnostic should remain");
    let context = DiagnosticRenderContext::for_report(report);
    let position = context
        .site_position(view.primary_site())
        .expect("the primary span should resolve against the retained source");
    assert_eq!(position.start.column, 2);
    assert_eq!(primary_underline_length(&position, "a\tb"), 1);

    let rendered = render_compilation_result_html(&failure, temporary_directory.path());
    assert!(
        rendered.contains(r#"class="source-caret">        ^</span>"#),
        "caret must start after eight display cells: {rendered}"
    );
}

#[test]
fn terminal_source_and_caret_rows_share_gutter_and_tab_geometry() {
    let temporary_directory = tempfile::tempdir().expect("should create temporary directory");
    let mut string_table = StringTable::new();
    let target_lines = [0usize, 9, 99, 999];
    let mut source = String::new();
    let mut target_offsets = Vec::new();
    for line in 0..1000 {
        if target_lines.contains(&line) {
            target_offsets.push(source.len());
            source.push_str("\tb\n");
        } else {
            source.push_str("noop\n");
        }
    }

    let (source_database, source_id) = retained_source_database(
        temporary_directory.path(),
        "main.moth",
        &source,
        &mut string_table,
    );
    let name = string_table.intern("b");
    let frozen_identity = FrozenIdentityContext::from_parts(string_table, source_database);
    let context = DiagnosticRenderContext::new(frozen_identity.strings())
        .with_frozen_identity(&frozen_identity);

    for (line, offset) in target_lines.into_iter().zip(target_offsets) {
        let compact = compact_draft_for_test(unknown_value_name(
            name,
            Some(inline_span(source_id, (offset + 1) as u32, 1)),
        ));
        let view = compact
            .first()
            .expect("the compact diagnostic should remain");
        let position = context
            .site_position(view.primary_site())
            .expect("the terminal source position should resolve");
        assert_eq!(position.start.line, line as u32);

        let frame = format_terminal_source_frame_for_test(view, context)
            .expect("the production terminal source frame should be available");
        let rows = frame.lines().collect::<Vec<_>>();
        let gutter_width = (line + 1).to_string().len().max(3);
        let expected_source_label = format!("{:>width$} | ", line + 1, width = gutter_width);
        assert_eq!(
            rows.len(),
            3,
            "line {line} should emit marker, source and caret rows"
        );
        assert!(
            rows[1].starts_with(&expected_source_label),
            "line {} should use the expected source gutter width",
            line + 1
        );
        let source_b = rows[1]
            .find('b')
            .expect("the expanded source row should retain the diagnosed scalar");
        let caret = rows[2]
            .find('^')
            .expect("the caret row should retain the diagnosed underline");
        assert_eq!(
            source_b,
            caret,
            "line {} should align the caret with the expanded leading tab",
            line + 1
        );
        assert_eq!(
            rows[2].find('^').expect("caret should be present"),
            rows[1]
                .find(" | ")
                .expect("source row should have a gutter")
                + 3
                + 8,
            "line {} should expand a leading tab from the source-column origin",
            line + 1
        );
    }
}

#[test]
fn renderers_count_a_wide_cjk_scalar_as_two_cells_for_carets() {
    let temporary_directory = tempfile::tempdir().expect("should create temporary directory");
    let mut string_table = StringTable::new();
    let (source_database, source_id) = retained_source_database(
        temporary_directory.path(),
        "main.moth",
        "あx\n",
        &mut string_table,
    );

    let name = string_table.intern("x");
    let failure = frozen_failure_for_test(
        unknown_value_name(name, Some(inline_span(source_id, 3, 1))),
        string_table,
        Some(source_database),
    );
    let (report, view) = diagnosed_reports(&failure)
        .iter()
        .next()
        .expect("the compact diagnostic should remain");
    let context = DiagnosticRenderContext::for_report(report);
    let position = context
        .site_position(view.primary_site())
        .expect("the primary span should resolve against the retained source");
    assert_eq!(position.start.column, 1);
    assert_eq!(primary_underline_length(&position, "あx"), 1);

    let rendered = render_compilation_result_html(&failure, temporary_directory.path());
    assert!(
        rendered.contains(r#"class="source-caret">  ^</span>"#),
        "caret must start after two display cells: {rendered}"
    );
}
#[test]
fn renderers_count_a_combining_mark_as_zero_cells_for_carets() {
    let temporary_directory = tempfile::tempdir().expect("temporary directory should exist");
    let mut string_table = StringTable::new();
    let (source_database, source_id) = retained_source_database(
        temporary_directory.path(),
        "main.moth",
        "éx\n",
        &mut string_table,
    );

    let name = string_table.intern("x");
    let failure = frozen_failure_for_test(
        unknown_value_name(name, Some(inline_span(source_id, 3, 1))),
        string_table,
        Some(source_database),
    );
    let (report, view) = diagnosed_reports(&failure)
        .iter()
        .next()
        .expect("the compact diagnostic should remain");
    let context = DiagnosticRenderContext::for_report(report);
    let position = context
        .site_position(view.primary_site())
        .expect("the primary span should resolve against the retained source");
    assert_eq!(position.start.column, 2);
    assert_eq!(primary_underline_length(&position, "éx"), 1);

    let rendered = render_compilation_result_html(&failure, temporary_directory.path());
    assert!(
        rendered.contains(r#"class="source-caret"> ^</span>"#),
        "caret must start after one display cell: {rendered}"
    );
}

#[test]
fn renderers_measure_a_zwj_emoji_sequence_as_two_display_cells_for_carets() {
    let temporary_directory = tempfile::tempdir().expect("temporary directory should exist");
    let mut string_table = StringTable::new();
    let (source_database, source_id) = retained_source_database(
        temporary_directory.path(),
        "main.moth",
        "👩‍💻x\n",
        &mut string_table,
    );

    let name = string_table.intern("x");
    let compact = compact_draft_for_test(unknown_value_name(
        name,
        Some(inline_span(source_id, 11, 1)),
    ));
    let view = compact
        .first()
        .expect("the compact diagnostic should remain");
    let frozen_identity = FrozenIdentityContext::from_parts(string_table, source_database);
    let context = DiagnosticRenderContext::new(frozen_identity.strings())
        .with_frozen_identity(&frozen_identity);
    let position = context
        .site_position(view.primary_site())
        .expect("the primary span should resolve against the retained source");

    assert_eq!(position.start.column, 3);
    assert_eq!(primary_caret_padding(&position, "👩‍💻x"), 2);
    assert_eq!(primary_underline_length(&position, "👩‍💻x"), 1);
}
#[test]
fn renderers_measure_a_variation_selector_sequence_as_two_display_cells_for_carets() {
    let temporary_directory = tempfile::tempdir().expect("temporary directory should exist");
    let mut string_table = StringTable::new();
    let (source_database, source_id) = retained_source_database(
        temporary_directory.path(),
        "main.moth",
        "❤️x\n",
        &mut string_table,
    );

    let name = string_table.intern("x");
    let compact =
        compact_draft_for_test(unknown_value_name(name, Some(inline_span(source_id, 6, 1))));
    let view = compact
        .first()
        .expect("the compact diagnostic should remain");
    let frozen_identity = FrozenIdentityContext::from_parts(string_table, source_database);
    let context = DiagnosticRenderContext::new(frozen_identity.strings())
        .with_frozen_identity(&frozen_identity);
    let position = context
        .site_position(view.primary_site())
        .expect("the primary span should resolve against the retained source");

    assert_eq!(position.start.column, 2);
    assert_eq!(primary_caret_padding(&position, "❤️x"), 2);
    assert_eq!(primary_underline_length(&position, "❤️x"), 1);
}

#[test]
fn renderers_include_related_donor_path_and_message_in_terminal_and_html() {
    let primary_directory = tempfile::tempdir().expect("primary directory should exist");
    let donor_directory = tempfile::tempdir().expect("donor directory should exist");
    let mut primary_strings = StringTable::new();
    let (primary_database, primary_source) = retained_source_database(
        primary_directory.path(),
        "caller.moth",
        "missing\n",
        &mut primary_strings,
    );
    let missing_name = primary_strings.intern("missing");
    let primary_report_strings = primary_strings.clone();
    let primary_identity = Arc::new(FrozenIdentityContext::from_parts(
        primary_strings,
        primary_database,
    ));
    let primary_handle = FrozenIdentityHandle::new();
    primary_handle
        .install(Arc::clone(&primary_identity))
        .expect("primary identity should install exactly once");

    let mut donor_strings = StringTable::new();
    let (donor_database, donor_source) = retained_source_database(
        donor_directory.path(),
        "donor.moth",
        "generic body\n",
        &mut donor_strings,
    );
    let donor_identity = Arc::new(FrozenIdentityContext::from_parts(
        donor_strings,
        donor_database,
    ));
    let donor_handle = FrozenIdentityHandle::new();
    donor_handle
        .install(Arc::clone(&donor_identity))
        .expect("donor identity should install exactly once");

    let diagnostic = unknown_value_name(missing_name, Some(inline_span(primary_source, 0, 7)))
        .with_label(
            Some(inline_span(donor_source, 0, 7)),
            Some(LabelDraftMessage::GenericInstantiationBodySite),
        )
        .with_label_frozen_identity_handle(0, donor_handle)
        .with_primary_frozen_identity_handle(primary_handle);
    let failure = frozen_failure_for_test(diagnostic, primary_report_strings, None);
    let (report, view) = diagnosed_reports(&failure)
        .iter()
        .next()
        .expect("the compact diagnostic should remain");
    let context = DiagnosticRenderContext::for_report(report);
    let subject = DiagnosticSubject::new(view);
    let label_facts = subject.resolved_labels(
        context,
        primary_directory.path(),
        subject.primary_position(context).as_ref(),
    );
    assert_eq!(label_facts.len(), 1);
    let label = &label_facts[0];
    assert_eq!(label.path.as_deref(), Some("src/donor.moth"));
    assert_eq!(label.line, Some(1));
    assert_eq!(label.column, Some(1));
    assert_eq!(label.message, "generic body operation failed here");

    let terminal_labels = format_label_messages_view(view, context);
    assert_eq!(
        terminal_labels,
        vec!["info: src/donor.moth:1:1 - generic body operation failed here"],
        "terminal related-site output should retain the resolved donor path and label message",
    );

    let html = render_compilation_result_html(&failure, primary_directory.path());
    assert!(
        html.contains(
            r#"class="diagnostic-label">info: src/donor.moth:1:1 - generic body operation failed here</p>"#,
        ),
        "HTML should render the related-site path and message without dropping the label: {html}",
    );
    assert_eq!(
        html.matches("source-frame").count(),
        1,
        "secondary labels should not duplicate the primary source geometry: {html}",
    );
}

/// A span-only secondary label is a valid structured fact (label message code 0). The shared
/// resolver and both renderers must surface its own resolved location, and neither may append an
/// empty message separator.
#[test]
fn span_only_secondary_label_surfaces_its_own_location() {
    let temporary_directory = tempfile::tempdir().expect("should create temporary directory");
    let mut string_table = StringTable::new();
    let (source_database, source_id) = retained_source_database(
        temporary_directory.path(),
        "main.moth",
        "base\nvalue\n",
        &mut string_table,
    );

    let name = string_table.intern("value");
    let failure = frozen_failure_for_test(
        unknown_value_name(name, Some(inline_span(source_id, 5, 5)))
            .with_label(Some(inline_span(source_id, 0, 4)), None),
        string_table,
        Some(source_database),
    );
    let (report, view) = diagnosed_reports(&failure)
        .iter()
        .next()
        .expect("the compact diagnostic should remain");
    let context = DiagnosticRenderContext::for_report(report);

    let subject = DiagnosticSubject::new(view);
    let label_facts = subject.resolved_labels(
        context,
        temporary_directory.path(),
        subject.primary_position(context).as_ref(),
    );
    assert_eq!(label_facts.len(), 1);
    let label = &label_facts[0];
    assert_eq!(label.path.as_deref(), Some("src/main.moth"));
    assert_eq!(label.line, Some(1));
    assert_eq!(label.column, Some(1));
    assert_eq!(label.message, "");

    let terminal_labels = format_label_messages_view(view, context);
    assert_eq!(
        terminal_labels,
        vec!["info: 1:1"],
        "the terminal label line must show the distinct location without an empty message suffix",
    );

    let html = render_compilation_result_html(&failure, temporary_directory.path());
    assert!(
        html.contains("src/main.moth:2:1"),
        "the primary location must still render: {html}",
    );
    assert_eq!(
        html.matches(r#"class="diagnostic-label""#).count(),
        1,
        "the span-only label must render exactly once: {html}",
    );
    assert!(
        html.contains(r#"class="diagnostic-label">info: 1:1</p>"#),
        "HTML must show the span-only label location without an empty message suffix: {html}",
    );
}

#[test]
fn html_escapes_dynamic_relative_source_paths() {
    let temporary_directory = tempfile::tempdir().expect("temporary directory should exist");
    let mut string_table = StringTable::new();
    let (source_database, source_id) = retained_source_database(
        temporary_directory.path(),
        "bad&.moth",
        "value\n",
        &mut string_table,
    );
    let name = string_table.intern("value");
    let failure = frozen_failure_for_test(
        unknown_value_name(name, Some(inline_span(source_id, 0, 5))),
        string_table,
        Some(source_database),
    );

    let html = render_compilation_result_html(&failure, temporary_directory.path());
    assert!(
        html.contains("src/bad&amp;.moth:1:1"),
        "relative source paths must be HTML escaped in location text: {html}",
    );
    assert!(
        !html.contains("src/bad&.moth:1:1"),
        "raw relative source path markup must never be emitted: {html}",
    );
}

#[test]
fn html_escapes_related_label_messages_without_terminal_presentation_text() {
    let temporary_directory = tempfile::tempdir().expect("temporary directory should exist");
    let mut string_table = StringTable::new();
    let (source_database, source_id) = retained_source_database(
        temporary_directory.path(),
        "main.moth",
        "value\n",
        &mut string_table,
    );
    let name = string_table.intern("value");
    let substitution_name = string_table.intern("<label> &");
    let previous_declaration = inline_span(source_id, 0, 5);
    let diagnostic =
        import_name_collision(name, Some(previous_declaration), Some(previous_declaration))
            .with_label(
                None,
                Some(LabelDraftMessage::GenericInstantiationSubstitutions {
                    substitutions: vec![GenericSubstitutionDiagnostic {
                        parameter_name: substitution_name,
                        concrete_type_id: crate::compiler_frontend::datatypes::ids::TypeId(1),
                    }],
                }),
            );
    let failure = frozen_failure_for_test(diagnostic, string_table, Some(source_database));

    let html = render_compilation_result_html(&failure, temporary_directory.path());

    assert!(
        html.contains("generic substitution: &lt;label&gt; &amp; = TypeId(1)"),
        "related label message must be escaped independently in HTML: {html}",
    );
    assert!(
        !html.contains("generic substitution: <label> & = TypeId(1)"),
        "raw related label markup must never be emitted: {html}",
    );
}
/// A compilation-root span names no physical source, so renderers omit a source frame even when
/// another retained snapshot is attached.
#[test]
fn compilation_root_primary_spans_render_without_a_physical_source_frame() {
    let temporary_directory = tempfile::tempdir().expect("temporary directory should exist");
    let mut string_table = StringTable::new();
    let (source_database, _) = retained_source_database(
        temporary_directory.path(),
        "main.moth",
        "snapshot text\n",
        &mut string_table,
    );

    let name = string_table.intern("project_wide");
    let failure = frozen_failure_for_test(
        unknown_value_name(
            name,
            Some(SourceSpan::new(
                SourceId::COMPILATION_ROOT,
                LocalSpan::source_start(),
            )),
        ),
        string_table,
        Some(source_database),
    );
    let (report, view) = diagnosed_reports(&failure)
        .iter()
        .next()
        .expect("the compact diagnostic should remain");
    let context = DiagnosticRenderContext::for_report(report);

    assert!(
        context.site_position(view.primary_site()).is_none(),
        "the compilation root has no physical source position"
    );

    let terse = format_terse_diagnostic_view(view, context);
    assert!(
        !terse.contains("main.moth"),
        "the root span must not resolve through the attached snapshot's path: {terse}"
    );

    let rendered = render_compilation_result_html(&failure, temporary_directory.path());
    assert!(
        !rendered.contains("snapshot text"),
        "the compilation root must not render a physical source frame: {rendered}"
    );
    assert!(
        !rendered.contains("source-caret"),
        "the compilation root must not emit a caret row: {rendered}"
    );
}

#[test]
fn retired_field_delimiters_and_terse_pipe_messages_use_current_syntax() {
    use crate::compiler_frontend::tests::parse_support::parse_single_file_ast_diagnostic;

    for (source, expected_code, forbidden_in_all, forbidden_in_terse, expected_in_guidance) in [
        (
            "Point = (x I32, (y I32))\n",
            "MOTH-SYNTAX-0002",
            "delimited with `|`",
            "Replace `(` with `|`",
            "",
        ),
        (
            "f {: |x| }\n",
            "MOTH-SYNTAX-0030",
            "struct fields and choice payload fields",
            "Unexpected '/'",
            "case |name|:",
        ),
        (
            "f {o I32? -> I32:\n if o {\n  case none: return 0\n }\n}\n",
            "MOTH-RULE-0050",
            "delimited with `|`",
            "case /name/:",
            "case |name|:",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let (report, view) = diagnosed_reports(&failure)
            .iter_severity(crate::compiler_frontend::compiler_messages::DiagnosticSeverity::Error)
            .next()
            .expect("expected one error diagnostic");
        assert_eq!(view.descriptor().code, expected_code, "{source}");
        let context = DiagnosticRenderContext::for_report(report);

        let terse = format_terse_diagnostic_view(view, context);
        assert_eq!(terse.split('|').count(), 5, "{terse}");
        assert!(!terse.contains(forbidden_in_all), "{terse}");
        assert!(!terse.contains(forbidden_in_terse), "{terse}");

        let guidance = format_guidance_view(view, context).join("\n");
        assert!(!guidance.contains(forbidden_in_all), "{guidance}");

        let labels = format_label_messages_view(view, context).join("\n");
        assert!(!labels.contains(forbidden_in_all), "{labels}");

        let html = render_compilation_result_html(&failure, std::path::Path::new("."));
        assert!(html.contains(expected_code), "{html}");
        assert!(!html.contains(forbidden_in_all), "{html}");

        if !expected_in_guidance.is_empty() {
            assert!(guidance.contains(expected_in_guidance), "{guidance}");
            assert!(html.contains(expected_in_guidance), "{html}");
        }
    }
}
