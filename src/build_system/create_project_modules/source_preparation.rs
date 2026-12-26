//! Single-pass source loading, tokenisation and retained dependency-clause preparation.
//!
//! Tokenizes a single source file once and returns the complete prepared file result produced from
//! the same lexical pass. Stage 0 reads its dependency clauses from a successful output without
//! rescanning tokens, while final module preparation consumes successful outputs' headers and
//! selection tables. A diagnosed tokenizer or header rejection keeps the original source snapshot,
//! span builder and local preparation result on the same owner. Loading and registration failures
//! precede that owner; later preparation failures retain the loaded snapshot.

use crate::builder_surface::SourceFileKind;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::headers::SourceTokenOwner;
use crate::compiler_frontend::headers::parse_file_headers::{
    FileFrontendPrepareFailure, FileRole, HeaderParseOptions, SourcePreparationDelta,
};
use crate::compiler_frontend::paths::path_resolution::ProjectPathResolver;
use crate::compiler_frontend::semantic_identity::ModuleRootRole;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, SourceDatabase, SourceId};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::lexer::tokenize;
use crate::compiler_frontend::tokenizer::tokens::TokenizerEntryMode;
use crate::compiler_frontend::{
    CompilerFrontend, FrontendFilePrepareContext, FrontendFilePrepareInput,
    FrontendFilePrepareSource,
};

use std::path::Path;

use super::source_discovery_error::SourceDiscoveryError;

/// Prepare one Moth source or template during synthetic discovery.
///
/// `source_id` belongs to the traversal. Discovery rebinds every prepared result to the final
/// sorted database once the closure is complete. A successful output is the source's only
/// tokenization and header parse, and a diagnosed rejection keeps its producer-local span builder.
#[allow(
    clippy::too_many_arguments,
    reason = "preparation keeps source identity, kind and text apart from the resolver, database and mutable string/path state"
)]
pub(super) fn prepare_discovery_source(
    source_id: SourceId,
    kind: SourceFileKind,
    source: &str,
    style_directives: &StyleDirectiveRegistry,
    project_path_resolver: &ProjectPathResolver,
    entry_file_path: &Path,
    source_files: &mut SourceDatabase,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> Result<SourcePreparationDelta, SourceDiscoveryError> {
    let mut span_builder = ExtendedSpanBuilder::new();
    let prepare_source = match kind {
        SourceFileKind::Moth => {
            let logical_path = source_files.logical_path_in_fork(source_id, path_fork)?;
            let tokenized = match tokenize(
                source,
                logical_path,
                TokenizerEntryMode::SourceFile,
                style_directives,
                string_table,
                path_fork,
                source_id,
                &mut span_builder,
            ) {
                Ok(output) => output,
                Err(failure) => {
                    return Ok(SourcePreparationDelta {
                        file_id: source_id,
                        span_builder,
                        result: Err(FileFrontendPrepareFailure::from_tokenization(failure)),
                    });
                }
            };
            if tokenized.logical_path != logical_path || tokenized.file_id != source_id {
                return Err(SourceDiscoveryError::from(InfrastructureFailure::internal(
                    CompilerStage::Tokenization,
                    "lexer source identity does not match its registered discovery identity",
                )));
            }
            FrontendFilePrepareSource::Moth {
                owner: SourceTokenOwner::new(tokenized.tokens),
                path_syntax: tokenized.path_syntax,
            }
        }
        SourceFileKind::MothTemplate => FrontendFilePrepareSource::MothTemplate {
            source_code: source,
        },
        SourceFileKind::PlainMarkdown => FrontendFilePrepareSource::PlainMarkdown {
            source_code: source,
        },
    };
    Ok(prepare_discovery_output(
        FrontendFilePrepareInput {
            source: prepare_source,
            source_id,
            span_builder,
            const_template_offset: 0,
            runtime_fragment_offset: 0,
        },
        style_directives,
        project_path_resolver,
        entry_file_path,
        source_files,
        path_fork,
        string_table,
    ))
}

fn prepare_discovery_output(
    input: FrontendFilePrepareInput<'_>,
    style_directives: &StyleDirectiveRegistry,
    project_path_resolver: &ProjectPathResolver,
    entry_file_path: &Path,
    source_files: &mut SourceDatabase,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> SourcePreparationDelta {
    let source_id = input.source_id;
    // Keep path nodes in the same local identity domain as the forked strings. The destination
    // module fork already contains tokenizer/source-prefix paths, so this delta can merge after
    // the string remap without exposing local component IDs to the caller.
    let path_fork_source = path_fork.fork_source();
    let mut local_path_fork = path_fork_source.fork_for_module();
    // Fork the local string table so preparation never mutates the shared table while merging.
    let fork_source = string_table.fork_source();
    let base_len = fork_source.base_len();
    let (mut local_table, _) = fork_source.fork_for_module().into_parts();
    let selected_file = source_files
        .get_by_canonical_path(entry_file_path)
        .map(|identity| {
            // An ordinary selected file is the synthetic unit's entry root. A selected canonical
            // root keeps its authored facade role, exactly as final module preparation classifies it.
            let role = project_path_resolver
                .module_root_role_for_file(entry_file_path)
                .unwrap_or(ModuleRootRole::Entry);
            let file_role = FileRole::for_standalone_root(role)
                .expect("bounded module roots never carry a shared helper role");
            (identity.id, file_role)
        });
    // Synthetic discovery prepares a reached Moth file before final module preparation exists.
    // Stage 0's bounded root inventory therefore supplies this file's foreign-root facade role
    // here as a one-entry lookup; the selected entry keeps its explicit standalone role.
    let reached_role = if selected_file.is_some_and(|(selected_id, _)| selected_id == source_id) {
        None
    } else {
        source_files
            .get(source_id)
            .and_then(|record| record.canonical_os_path.as_deref())
            .and_then(|path| project_path_resolver.module_root_role_for_file(path))
            .and_then(super::module_preparation::reached_root_file_role)
    };
    let reached_root_roles = reached_role.map(|role| [(source_id, role)]);
    let options = HeaderParseOptions {
        root_file_ids: Default::default(),
        selected_file,
        reached_root_roles: reached_root_roles
            .as_ref()
            .map_or(&[][..], |roles| roles.as_slice()),
    };
    let prepare_context = FrontendFilePrepareContext {
        source_files,
        style_directives,
        options: &options,
    };

    let mut outcome = CompilerFrontend::prepare_file_frontend_local(
        &prepare_context,
        input,
        &mut local_table,
        &mut local_path_fork,
    );
    let remap = string_table.merge_delta_from(&local_table, base_len);
    let path_remap = match path_fork.merge_delta_from(&local_path_fork, &remap) {
        Ok(remap) => remap,
        Err(error) => {
            outcome.result = Err(FileFrontendPrepareFailure::Infrastructure(
                InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    format!("discovery file path merge failed: {error:?}"),
                ),
            ));
            return outcome;
        }
    };
    outcome.result = match outcome.result {
        Ok(mut output) => {
            let remap_result = output
                .remap_string_ids(&remap)
                .and_then(|()| output.remap_path_ids(&path_remap));
            match remap_result {
                Ok(()) => Ok(output),
                Err(error) => Err(FileFrontendPrepareFailure::Infrastructure(error)),
            }
        }

        Err(FileFrontendPrepareFailure::Diagnosed(mut error)) => {
            error.remap_string_ids(&remap);
            error.remap_path_ids(&path_remap);
            Err(FileFrontendPrepareFailure::Diagnosed(error))
        }

        Err(FileFrontendPrepareFailure::Infrastructure(error)) => {
            Err(FileFrontendPrepareFailure::Infrastructure(error))
        }
    };
    outcome
}
