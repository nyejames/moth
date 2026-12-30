//! Final source ownership and failure publication for private discovery traversals.

use super::discovery_identity_rebind::{
    SourceIdentityMap, build_source_identity_map, rebind_resolved_file_reference_diagnostics,
    rebind_source_discovery_failure,
};
use super::*;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use std::sync::Arc;
/// Finish only retained work on an aborted walk. Queued sources remain unloaded.
///
/// The final source owner already contains every known snapshot and original span builder. This
/// boundary only normalizes retained preparation facts and then finishes that owner so any
/// terminal rebinding failure still carries the finalized source context.
///
/// WHAT: rebinds retained warnings and the terminal diagnostic to final identities, moves the
///       live local table into a prepared batch via `mem::take`, and finishes the source
///       owner before the finalized failure escapes.
/// WHY: no intermediate vessel may carry diagnostics; the parent final boundary owns the
///      single render conversion. Infrastructure terminals stay typed and drop companion
///      warnings, matching the premerge lane contract.
pub(super) fn finalize_failed_discovery(
    mut files: Vec<ReachableSourceFile>,
    mut source_cache: FxHashMap<PathBuf, SourcePreparationDelta>,
    source_builder: SourceDatabaseBuilder,
    source_ids: &SourceIdentityMap,
    failure: Option<TraversalFailure>,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> SourceDiscoveryError {
    files.sort_by_key(|file| {
        source_builder
            .sources()
            .get_by_canonical_path(&file.path)
            .expect("known discovery source has a final registration")
            .id
    });
    let mut preparation_failure = None;

    for file in files {
        let Some(prepared) = source_cache.remove(&file.path) else {
            continue;
        };
        if source_builder
            .sources()
            .get_by_canonical_path(&file.path)
            .is_none()
        {
            let error = InfrastructureFailure::internal(
                CompilerStage::ProjectBuildAssembly,
                format!(
                    "retained discovery source {} has no final registration",
                    portable_path_text(&file.path)
                ),
            );
            return finish_discovery_source_owner(
                PreparedFailure::Infrastructure(error.into()),
                source_builder,
            );
        }
        let SourcePreparationDelta {
            file_id: _,
            span_builder: _,
            result,
        } = prepared;
        match result {
            Ok(_output) => {}

            Err(FileFrontendPrepareFailure::Diagnosed(error)) => {
                preparation_failure = Some(SourceDiscoveryError::Diagnostic(error.diagnostic));
            }

            Err(FileFrontendPrepareFailure::Infrastructure(error)) => {
                preparation_failure = Some(SourceDiscoveryError::Infrastructure(error));
            }
        }
    }

    let terminal_error = if let Some(failure) = failure {
        failure.error
    } else {
        preparation_failure.expect("an aborted discovery owns its terminal preparation failure")
    };
    let terminal_error = match rebind_source_discovery_failure(terminal_error, source_ids) {
        Ok(error) => error,
        Err(error) => {
            return finish_discovery_source_owner(
                PreparedFailure::Infrastructure(error.into()),
                source_builder,
            );
        }
    };
    let terminal_failure = match terminal_error {
        SourceDiscoveryError::Diagnostic(diagnostic) => {
            let table = string_table.take_for_handoff();
            let batch = match PreparedDiagnosticBatch::capture_with_required_paths(
                DiagnosticBag::from(diagnostic),
                table,
                None,
                || Some(Arc::new(path_fork.shared_table())),
            ) {
                Ok(batch) => batch,
                Err(error) => {
                    return finish_discovery_source_owner(
                        PreparedFailure::Infrastructure(error.into()),
                        source_builder,
                    );
                }
            };
            PreparedFailure::Diagnosed(batch)
        }
        SourceDiscoveryError::Premerge(failure) => failure,
        SourceDiscoveryError::Infrastructure(error) => {
            PreparedFailure::Infrastructure(error.into())
        }
        SourceDiscoveryError::Finalized(_) => {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "discovery failure cannot already carry a finalized source owner"
            )
        }
    };
    finish_discovery_source_owner(terminal_failure, source_builder)
}

/// Finalize every retained source at the terminal aborted-discovery outcome.
///
/// No later stage can produce spans after an aborted discovery. Loaded records without a retained
/// producer receive an empty table; each known source builder is finalized before the database
/// owner is consumed.
///
/// WHAT: finalizes the loaded source identities, checks the completed builder, and pairs the
///       resulting database with the typed failure.
/// WHY: the finalized failure must never drop the source owner, and terminal validation must not
///      perform a delayed freeze pass for span tables.
pub(super) fn finish_discovery_source_owner(
    mut failure: PreparedFailure,
    mut source_builder: SourceDatabaseBuilder,
) -> SourceDiscoveryError {
    let loaded_source_ids: Vec<_> = source_builder
        .sources()
        .iter()
        .filter_map(|slot| {
            source_builder
                .sources()
                .retained_text(slot.id)
                .map(|_| slot.id)
        })
        .collect();
    for source_id in loaded_source_ids {
        match source_builder.is_source_finalized(source_id) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) => {
                failure = failure.with_infrastructure_cause(error);
                continue;
            }
        }
        if let Err(error) = source_builder.finish_source(source_id) {
            failure = failure.with_infrastructure_cause(error);
        }
    }
    let finish_result = source_builder
        .assemble_finalized_tables()
        .and_then(|()| source_builder.finish());
    match finish_result {
        Ok(source_database) => SourceDiscoveryError::finalized(failure, source_database),
        Err(error) => SourceDiscoveryError::Premerge(failure.with_infrastructure_cause(error)),
    }
}

/// Finish the final source owner beside an infrastructure error.
///
/// WHAT: pairs a typed infrastructure error with its finished database; a builder-finish
///       failure appends another cause without replacing the original failure.
/// WHY: retention and identity-rebinding errors occur after registration, so their source
///      snapshots must still reach the final boundary.
pub(super) fn discovery_finalization_error(
    error: InfrastructureFailure,
    source_builder: SourceDatabaseBuilder,
) -> SourceDiscoveryError {
    finish_discovery_source_owner(
        PreparedFailure::Infrastructure(error.into()),
        source_builder,
    )
}

/// Move every selected snapshot and its original span builder into final source ownership.
///
/// Snapshots are retained first because the builder owner accepts a span builder only after its
/// source slot is loaded. Retention continues after the first snapshot error, preserving sibling
/// source facts before the caller publishes the terminal failure.
fn retain_discovery_sources(
    mut source_texts: SelectedSourceTextMap,
    source_cache: &mut FxHashMap<PathBuf, SourcePreparationDelta>,
    source_builder: &mut SourceDatabaseBuilder,
    path_fork: &mut PathInternerFork,
) -> Result<(), SourceDiscoveryError> {
    let retained = source_texts.retain_into(source_builder.sources_mut(), path_fork);
    for (path, prepared) in source_cache {
        let loaded = source_builder
            .sources()
            .get_by_canonical_path(path)
            .map(|source| source.id)
            .filter(|source| source_builder.sources().retained_text(*source).is_some());
        if let Some(source) = loaded {
            source_builder.retain_span_builder(source, std::mem::take(&mut prepared.span_builder));
        }
    }
    retained
}

/// Build the final source database and remap every synthetic prepared output before returning it.
///
/// WHAT: registers the complete reachable closure in canonical logical order, moves every known
///       snapshot and original span builder into final ownership, then rebinds traversal-prepared
///       outputs to final IDs.
/// WHY: header preparation needs traversal identities before the closure is complete, but no
///      traversal-domain identity may cross this discovery boundary. Ownership is established
///      before any fallible output transformation so terminal failures retain source context.
#[allow(
    clippy::too_many_arguments,
    reason = "finalization keeps reachable files, the source cache, selected texts, entry and resolver state, mutable string/path forks, the deferred failure, and resolved references as separate borrows"
)]
pub(super) fn finalize_reachable_files(
    files: Vec<ReachableSourceFile>,
    mut source_cache: FxHashMap<PathBuf, SourcePreparationDelta>,
    source_texts: SelectedSourceTextMap,
    entry_file_path: &Path,
    project_path_resolver: &ProjectPathResolver,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    provider_sources: &mut ProviderOwnedSourceStaging,
    resolutions: &mut ExternalImportResolutionTable,
    failure: Option<TraversalFailure>,
    resolved_file_references: &mut [SingleFileResolvedReference],
    source_package_dependencies: &mut [ResolvedSourcePackageDependency],
) -> Result<(SourceDatabaseBuilder, Vec<PreparedSourceInput>), SourceDiscoveryError> {
    let mut registration_rows = files
        .iter()
        .map(|source_file| {
            (
                source_file.path.as_path(),
                SourceKind::Compiler(source_file.kind),
            )
        })
        .collect::<Vec<_>>();
    registration_rows.extend(provider_sources.registration_rows());
    let registration_index = SourceRegistrationIndex::from_rows(registration_rows);
    let source_files =
        SourceDatabase::from_registration_index_sorted_by_logical_path_with_path_builder(
            &registration_index,
            entry_file_path,
            Some(project_path_resolver),
            string_table,
            path_fork.fork_path_builder(),
        )?;
    let mut source_files = SourceDatabaseBuilder::new(source_files);

    if let Err(error) = provider_sources.retain_into(&mut source_files) {
        return Err(discovery_finalization_error(error, source_files));
    }

    if let Err(error) = retain_discovery_sources(
        source_texts,
        &mut source_cache,
        &mut source_files,
        path_fork,
    ) {
        let failure = error.into_failure(string_table, Arc::new(path_fork.shared_table()));
        return Err(finish_discovery_source_owner(failure, source_files));
    }
    let source_ids =
        match build_source_identity_map(&source_cache, source_files.sources(), provider_sources) {
            Ok(source_ids) => source_ids,
            Err(error) => return Err(discovery_finalization_error(error, source_files)),
        };

    // Every cached preparation delta has a final source identity, including the root sentinel.
    if failure.is_some() || source_cache.values().any(|source| source.result.is_err()) {
        return Err(finalize_failed_discovery(
            files,
            source_cache,
            source_files,
            &source_ids,
            failure,
            string_table,
            path_fork,
        ));
    }

    add_frontend_counter(
        FrontendCounter::Stage0SourceCacheHitCount,
        source_cache.len(),
    );
    if let Err(error) =
        rebind_resolved_file_reference_diagnostics(resolved_file_references, &source_ids)
    {
        return Err(discovery_finalization_error(error, source_files));
    }

    for span in resolutions.project_asset_spans_mut() {
        if let Err(error) =
            super::discovery_identity_rebind::rebind_discovery_source_span(span, &source_ids)
        {
            return Err(discovery_finalization_error(error, source_files));
        }
    }

    for dependency in source_package_dependencies {
        let shell = &mut dependency.dependency_shell_id;
        shell.source =
            match super::discovery_identity_rebind::final_source_id(shell.source, &source_ids) {
                Ok(source) => source,
                Err(error) => return Err(discovery_finalization_error(error, source_files)),
            };
    }

    // All original tables are owned before the final source-kind/input assembly.
    // Cached prepared outputs are rebound to their final source identity immediately before freeze.
    let normalized: Result<_, InfrastructureFailure> = (|| {
        let mut input_files = Vec::with_capacity(files.len());
        for source_file in files {
            let final_record = source_files
                .sources()
                .get_by_canonical_path(&source_file.path)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::ProjectBuildAssembly,
                        format!(
                            "final source database is missing reachable source {}",
                            portable_path_text(&source_file.path)
                        ),
                    )
                })?;
            let final_source_id = final_record.id;
            let Some(scanned_source) = source_cache.remove(&source_file.path) else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    format!(
                        "reachable source {} has no prepared traversal output",
                        portable_path_text(&source_file.path)
                    ),
                ));
            };
            let mapped_source_id = super::discovery_identity_rebind::final_source_id(
                scanned_source.file_id,
                &source_ids,
            )?;
            if mapped_source_id != final_source_id {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    format!(
                        "cached discovery source identity {} maps to final identity {}, expected {}",
                        scanned_source.file_id.index(),
                        mapped_source_id.index(),
                        final_source_id.index()
                    ),
                ));
            }
            let mut output = scanned_source
                .result
                .expect("diagnosed preparation exits through failed discovery finalization");
            output.rebind_source_identity(final_source_id, final_record.logical_path, path_fork)?;
            output.freeze_path_syntax(string_table, path_fork)?;
            let source = PreparedSourceKind::MothPrepared {
                output: Box::new(output),
            };
            input_files.push(PreparedSourceInput {
                source_id: final_source_id,
                source,
            });
        }
        if !source_cache.is_empty() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ProjectBuildAssembly,
                "synthetic source cache contains an unreachable prepared source",
            ));
        }
        Ok(input_files)
    })();

    match normalized {
        Ok(input_files) => Ok((source_files, input_files)),
        Err(error) => Err(discovery_finalization_error(error, source_files)),
    }
}
