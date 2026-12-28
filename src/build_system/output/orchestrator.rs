//! Output-plan orchestration for prepared artifact emission and manifest cleanup.
//!
//! WHAT: owns the public write entrypoint that sequences preflight, ownership preparation, file
//! emission, stale cleanup, and manifest persistence.
//! WHY: callers should choose a validated output plan and write mode while the output subsystem
//! keeps the mutation order and safety boundaries in one current path.
use crate::timing_scope;
use std::collections::HashSet;
use std::path::Path;

use super::manifest::{
    prepare_output_cleanup, prune_empty_parents, retained_conflict, serialize_build_manifest,
};
use super::output_path::output_path_identity;
use super::policy::OutputPlan;
use super::publication::Publication;
use super::writer::{OutputWriteSummary, PreparedOutputWrite, prepare_output_write};
use crate::build_system::build::Project;
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::compiler_messages::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;

/// Write-mode selection for prepared output destinations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WriteMode {
    AlwaysWrite,
    SkipUnchanged,
}

/// Options for writing a compiled project to disk.
pub(crate) struct WriteOptions {
    pub(crate) output_plan: OutputPlan,
    pub(crate) write_mode: WriteMode,
}

/// Write built project artifacts to the provided output plan.
///
/// Artifact paths are explicit and must already include any desired extension. The complete
/// output plan carries the output root, cleanup safety boundary and manifest owner; callers do
/// not reconstruct those facts from config after compilation.
///
/// Returns what each prepared destination did on disk, so callers report emitted artifacts
/// instead of planned ones and never infer a skipped write from a filesystem timestamp.
pub(crate) fn write_project_outputs(
    project: &mut Project,
    options: &WriteOptions,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Result<OutputWriteSummary, PreparedFailure> {
    timing_scope!(
        timing_guard_output_write_total,
        crate::timing::TimingMetric::OutputWriteTotal
    );

    // Keep the aggregate output timing visible even when filesystem validation or writes fail.
    write_project_outputs_inner(project, options, diagnostic_strings)
}

fn write_project_outputs_inner(
    project: &mut Project,
    options: &WriteOptions,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Result<OutputWriteSummary, PreparedFailure> {
    let plan = &options.output_plan;
    let mut prepared = prepare_output_write(project, plan)?;
    let root = prepared.canonical_output_root.clone();
    let mut publication = Publication::new(&root)?;
    let cleanup = prepare_output_cleanup(
        plan.output_root(),
        plan.project_root(),
        matches!(plan, OutputPlan::Directory(_)),
        plan.owner(),
        plan.setting_span(),
        &project.cleanup_policy,
        diagnostic_strings,
    )?;
    let mut stale = cleanup.plan(&root, &prepared.current_files, prepared.blockers())?;
    for path in stale.retained {
        prepared.retain_path(path);
    }
    let mut skipped = HashSet::new();

    // Keep every fallible operation through manifest installation under one
    // error boundary, including a revised manifest after a failed retirement.
    let result = (|| -> Result<_, InfrastructureFailure> {
        let retain_stale = |prepared: &mut PreparedOutputWrite,
                            warnings: &mut Vec<String>,
                            path: &Path,
                            error: &str| {
            let identity = output_path_identity(path);
            if prepared
                .current_files
                .iter()
                .any(|current| output_path_identity(current) == identity)
            {
                return Err(retained_conflict(&root, path));
            }
            warnings.push(format!(
                "Warning: failed to remove stale artifact '{}': {error}",
                portable_path_text(root.join(path))
            ));
            prepared.retain_path(path.to_path_buf());
            Ok(())
        };
        for path in &stale.directories {
            publication.check_retirement(&root.join(path))?;
        }
        for path in &stale.removable {
            if let Err(error) = publication.check_retirement(&root.join(path)) {
                if stale.required.contains(path) {
                    return Err(error);
                }
                retain_stale(&mut prepared, &mut stale.warnings, path, &error.message)?;
                skipped.insert(path);
            }
        }
        let summary = prepared.stage(project, &mut publication, options.write_mode)?;
        let stage_manifest = |publication: &mut Publication<'_>, prepared: &PreparedOutputWrite| {
            let contents = serialize_build_manifest(
                &prepared.manifest_destination,
                &prepared.managed_artifact_paths,
                plan.owner(),
                &project.cleanup_policy,
            )?;
            publication.stage(
                &prepared.manifest_destination,
                contents.as_bytes(),
                options.write_mode,
            )
        };
        let mut manifest = if plan.project_root().is_some() {
            stage_manifest(&mut publication, &prepared)?
        } else {
            None
        };

        let mut retained = false;
        for path in &stale.removable {
            if skipped.contains(path) {
                continue;
            }
            if let Err(error) = publication.hold(&root.join(path)) {
                if stale.required.contains(path) {
                    return Err(crate::build_system::utils::file_error(
                        &root.join(path),
                        format!(
                            "Cannot hold blocking output '{}': {error}",
                            portable_path_text(path)
                        ),
                    ));
                }
                retain_stale(&mut prepared, &mut stale.warnings, path, &error.to_string())?;
                skipped.insert(path);
                retained = true;
            }
        }
        if retained {
            manifest = stage_manifest(&mut publication, &prepared)?;
        }
        for path in &stale.directories {
            publication.hold_empty_directory(&root.join(path))?;
        }
        prepared.apply(&mut publication)?;
        if let Some(file) = manifest {
            publication.install(&prepared.manifest_destination, file)?;
        }
        Ok(summary)
    })();

    let mut summary = match result {
        Ok(summary) => summary,
        Err(error) => return Err(publication.abort(error).into()),
    };

    // Committed. Never undo a successful publication because cleanup failed.
    stale.warnings.extend(publication.discard());
    for path in &stale.removable {
        if !stale.required.contains(path) && !skipped.contains(path) {
            prune_empty_parents(
                &root,
                path,
                &prepared.explicit_directory_paths,
                &mut stale.warnings,
            );
        }
    }
    summary.append_warning_messages(stale.warnings);
    Ok(summary)
}
