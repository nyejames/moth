//! Per-file dependency clause recording for header parsing.
//!
//! WHAT: parses top-level dependency clauses into one retained provider root and its direct
//!       selections or one exact external package declaration in project config.
//! WHY: one authored clause owns one dependency shell. Stage 0 and later header stages must
//!      consume that ownership instead of receiving one provider row per selected name.
use crate::builder_surface::package_metadata::is_reserved_package_namespace_root;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, DependencyClauseKind, InvalidDependencyClauseReason,
};

use crate::compiler_frontend::headers::dependency_clause_syntax::{
    DependencyClauseParseError, RetainedDependencyPath, ScannedDependencyBinding,
    ScannedDependencyClause, parse_dependency_clause_at_source,
};
use crate::compiler_frontend::headers::dependency_paths::validate_dependency_path;
use crate::compiler_frontend::headers::dependency_target::{
    DependencyTargetKind, checked_provider_target, classify_dependency_target,
};
use crate::compiler_frontend::headers::file_state::HeaderFileParseState;
use crate::compiler_frontend::headers::types::{
    DependencyBindingSyntax, DependencySelection, DependencySelectionRange,
    ExternalPackageDeclaration, ExternalPackageRootAlias, HeaderExportMode, HeaderParseContext,
    HeaderParseFailure, RetainedDependencyClause,
};
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::paths::path_syntax::PathSyntaxTable;
use crate::compiler_frontend::project_globals::claims_project_globals_name;
use crate::compiler_frontend::semantic_identity::ExactPackageBuild;
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::symbols::identity::DependencyShellId;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::{TokenCursor, TokenIndex};
use moth_lexical::identifier::{is_identifier, is_reserved_user_name};
use obver_parser::VersionDiagnostic;
use rustc_hash::{FxHashMap, FxHashSet};

type FileDependencyClauseResult<T> = Result<T, HeaderParseFailure>;

/// Collect config declarations in authored order without publishing requests to provider binding.
#[derive(Default)]
pub(super) struct ConfigDependencyValidation {
    declarations: Vec<ExternalPackageDeclaration>,
    package_indices: FxHashMap<StringId, usize>,
    visible_roots: FxHashSet<String>,
}

impl ConfigDependencyValidation {
    pub(super) fn unclaimed_qualifier(
        &self,
        path_syntax: &PathSyntaxTable,
        source: SourceId,
    ) -> Option<DiagnosticDraft> {
        let (_, qualifier) = path_syntax.build_qualifier_at(self.declarations.len())?;
        Some(config_clause_error(
            InvalidDependencyClauseReason::BuildQualifierNotAllowed,
            SourceSpan::new(source, qualifier.span),
        ))
    }

    pub(super) fn into_declarations(self) -> Vec<ExternalPackageDeclaration> {
        self.declarations
    }

    fn validate(
        &mut self,
        parsed: ScannedDependencyClause,
        path_syntax: &PathSyntaxTable,
        path_fork: &PathInternerFork,
        string_table: &mut StringTable,
    ) -> FileDependencyClauseResult<()> {
        let provider = parsed.provider;
        let source = provider.path_span.source();
        let Some((path, qualifier)) = path_syntax.build_qualifier_at(self.declarations.len())
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "config dependency validation lost its path qualifier",
            )
            .into());
        };
        if path != provider.path_syntax {
            return Err(config_clause_error(
                InvalidDependencyClauseReason::BuildQualifierNotAllowed,
                SourceSpan::new(source, qualifier.span),
            )
            .into());
        }
        let qualifier_span = SourceSpan::new(source, qualifier.span);
        let path_span = SourceSpan::new(source, qualifier.path_span);
        let build = ExactPackageBuild::parse(&qualifier.spelling)
            .map_err(|error| config_clause_error(build_qualifier_reason(error), qualifier_span))?;
        let package_name = path_fork
            .component(provider.path)
            .filter(|_| path_fork.try_depth(provider.path) == Some(1))
            .filter(|name| is_identifier(string_table.resolve(*name)))
            .ok_or_else(|| {
                config_clause_error(
                    InvalidDependencyClauseReason::ExternalPackageNameRequired,
                    path_span,
                )
            })?;
        let ScannedDependencyBinding::Namespace { alias } = parsed.binding else {
            return Err(config_clause_error(
                InvalidDependencyClauseReason::ExternalPackageSelectionsNotAllowed,
                path_span,
            )
            .into());
        };
        let package_spelling = string_table.resolve(package_name);
        let (visible_root, root_span) = match &alias {
            Some(alias) => (string_table.resolve(alias.name), alias.span),
            None => (package_spelling, path_span),
        };
        for (name, span) in [(package_spelling, path_span), (visible_root, root_span)] {
            if is_reserved_package_namespace_root(name) || claims_project_globals_name(name) {
                return Err(config_clause_error(
                    InvalidDependencyClauseReason::ReservedExternalPackageRoot,
                    span,
                )
                .into());
            }
        }
        if is_reserved_user_name(visible_root) {
            return Err(config_clause_error(
                InvalidDependencyClauseReason::ReservedExternalPackageBindingName,
                root_span,
            )
            .into());
        }
        if let Some(&previous_index) = self.package_indices.get(&package_name) {
            let previous = &self.declarations[previous_index];
            let previous_build = string_table.intern(previous.build.as_str());
            let duplicate_build = string_table.intern(build.as_str());
            return Err(project_config::duplicate_external_package_name(
                previous_build,
                duplicate_build,
                previous.qualifier_span,
                qualifier_span,
            )
            .into());
        }
        let declaration = ExternalPackageDeclaration {
            package_name: package_spelling.to_owned(),
            build,
            alias: alias.map(|alias| ExternalPackageRootAlias {
                name: string_table.resolve(alias.name).to_owned(),
                span: alias.span,
            }),
            path_span,
            qualifier_span,
        };
        let (visible_root, root_span) = declaration.effective_root();
        if !self.visible_roots.insert(visible_root.to_ascii_lowercase()) {
            return Err(config_clause_error(
                InvalidDependencyClauseReason::DuplicateExternalPackageRoot,
                root_span,
            )
            .into());
        }
        self.package_indices
            .insert(package_name, self.declarations.len());
        self.declarations.push(declaration);
        Ok(())
    }
}

fn config_clause_error(reason: InvalidDependencyClauseReason, span: SourceSpan) -> DiagnosticDraft {
    project_config::invalid_dependency_clause(DependencyClauseKind::Namespace, reason, Some(span))
}

fn build_qualifier_reason(error: VersionDiagnostic) -> InvalidDependencyClauseReason {
    use InvalidDependencyClauseReason as Reason;
    match error {
        VersionDiagnostic::InvalidYear => Reason::InvalidBuildYear,
        VersionDiagnostic::InvalidMonth => Reason::InvalidBuildMonth,
        VersionDiagnostic::InvalidDay => Reason::InvalidBuildDay,
        VersionDiagnostic::ExpectedMinorSeparator
        | VersionDiagnostic::MissingMinor
        | VersionDiagnostic::InvalidMinor => Reason::InvalidBuildMinor,
        VersionDiagnostic::MissingMicro | VersionDiagnostic::InvalidMicro => {
            Reason::InvalidBuildMicro
        }
        VersionDiagnostic::MinorLeadingZero | VersionDiagnostic::MicroLeadingZero => {
            Reason::BuildCounterLeadingZero
        }
        VersionDiagnostic::MinorOutOfRange | VersionDiagnostic::MicroOutOfRange => {
            Reason::BuildCounterOutOfRange
        }
        VersionDiagnostic::MissingLabel | VersionDiagnostic::InvalidLabelStart => {
            Reason::InvalidBuildLabelStart
        }
        VersionDiagnostic::InvalidLabelCharacter => Reason::InvalidBuildLabelCharacter,
        VersionDiagnostic::InvalidLabelUnderscore => Reason::InvalidBuildLabelUnderscore,
    }
}

fn dependency_clause_token_index(
    cursor: &TokenCursor<'_>,
) -> FileDependencyClauseResult<TokenIndex> {
    let index = cursor.position().index().checked_sub(1).ok_or_else(|| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "dependency clause token preceded the source token index",
        ))
    })?;
    TokenIndex::try_from_index(index).ok_or_else(|| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "dependency clause token exceeded its checked index domain",
        ))
    })
}

pub(super) fn parse_and_record_dependency(
    cursor: &mut TokenCursor<'_>,
    file_id: SourceId,
    state: &mut HeaderFileParseState,
    context: &mut HeaderParseContext<'_>,
    export_mode: HeaderExportMode,
    clause_span: SourceSpan,
) -> FileDependencyClauseResult<()> {
    let clause_token_index = dependency_clause_token_index(cursor)?;
    let source_tokens = cursor.source_tokens();
    if source_tokens.source() != file_id {
        return Err(HeaderParseFailure::Infrastructure(
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "dependency clause source token owner does not match its file identity",
            ),
        ));
    }
    let path_syntax = &context.path_syntax;
    if context.is_config_file || context.config_dependencies.is_some() {
        let token = source_tokens.token(clause_token_index).map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("config dependency path token is outside its source owner: {error:?}"),
            )
        })?;
        let qualified = token
            .path_syntax_id()
            .is_some_and(|path| path_syntax.build_qualifier(path).is_some());
        if !qualified || context.config_dependencies.is_none() {
            return Err(config_clause_error(
                InvalidDependencyClauseReason::DependencyClauseNotAllowed,
                clause_span,
            )
            .into());
        }
    }
    let (parsed, next_index) = parse_dependency_clause_at_source(
        source_tokens,
        clause_token_index.index(),
        path_syntax,
        file_id,
    )
    .map_err(|scanner_error| match scanner_error {
        DependencyClauseParseError::Diagnostic(diagnostic) => {
            HeaderParseFailure::Diagnostic(diagnostic)
        }
        DependencyClauseParseError::Infrastructure(error) => {
            HeaderParseFailure::Infrastructure(error)
        }
    })?;

    if let Some(config_dependencies) = &mut context.config_dependencies {
        if export_mode.is_public() {
            return Err(generics_traits_api::invalid_export_target(Some(clause_span)).into());
        }
        config_dependencies.validate(
            parsed,
            path_syntax,
            context.path_fork,
            context.string_table,
        )?;
        return advance_dependency_cursor(cursor, next_index);
    }

    if path_syntax.selects_value(parsed.provider.path_syntax) {
        // A build belongs to a config dependency, so a key which starts like one is that mistake.
        let names_build = path_syntax
            .generated_link(parsed.provider.path_syntax)
            .and_then(|link| link.key.as_deref())
            .is_some_and(|key| key.starts_with(|character: char| character.is_ascii_digit()));
        return Err(config_clause_error(
            if names_build {
                InvalidDependencyClauseReason::BuildQualifierNotAllowed
            } else {
                InvalidDependencyClauseReason::FileSelectorNotAllowed
            },
            parsed.provider.path_span,
        )
        .into());
    }

    // Path validity is independent of the selected binding shape. Validate it first so an
    // obsolete provider spelling such as `@./drawing.js` receives the same path diagnostic.
    validate_dependency_path(
        parsed.provider.path,
        &parsed.provider.path_span,
        context.path_fork,
        context.string_table,
    )?;

    let target = classify_dependency_target(
        parsed.provider.path,
        context.path_fork,
        context.string_table,
    );

    if export_mode.is_public()
        && !matches!(
            &parsed.binding,
            ScannedDependencyBinding::DirectSelections { selections } if !selections.is_empty()
        )
    {
        return Err(generics_traits_api::invalid_export_target(Some(clause_span)).into());
    }

    if matches!(
        &parsed.binding,
        ScannedDependencyBinding::Namespace { alias: None }
    ) && matches!(target, DependencyTargetKind::ExternalProvider { .. })
    {
        return Err(project_config::invalid_dependency_clause(
            DependencyClauseKind::Namespace,
            InvalidDependencyClauseReason::ProviderRequiresBinding,
            Some(parsed.provider.path_span),
        )
        .into());
    }

    let ordinal = u32::try_from(state.dependency_clause_count).map_err(|_| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "dependency clause ordinal exceeded its checked identity domain",
        ))
    })?;
    let clause_shell_id = DependencyShellId::new(file_id, ordinal);
    state.dependency_clause_count =
        state
            .dependency_clause_count
            .checked_add(1)
            .ok_or_else(|| {
                HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "dependency clause count overflowed its source state",
                ))
            })?;
    add_frontend_counter(FrontendCounter::DependencyClauseCount, 1);
    let selection_count = match &parsed.binding {
        ScannedDependencyBinding::Namespace { .. } => 0,
        ScannedDependencyBinding::DirectSelections { selections } => selections.len(),
    };
    add_frontend_counter(FrontendCounter::DependencySelectionCount, selection_count);

    retain_scanned_clause(
        state,
        clause_shell_id,
        parsed,
        target,
        export_mode,
        context.string_table,
        &*context.path_fork,
    )?;
    advance_dependency_cursor(cursor, next_index)
}

fn advance_dependency_cursor(
    cursor: &mut TokenCursor<'_>,
    next_index: usize,
) -> FileDependencyClauseResult<()> {
    let next_position = TokenIndex::try_from_index(next_index).ok_or_else(|| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "dependency clause follower exceeded its checked index domain",
        ))
    })?;
    cursor.set_position(next_position).map_err(|error| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("dependency clause follower exceeded its source token cursor: {error:?}",),
        ))
    })?;
    Ok(())
}

/// Convert one scanned clause into the file-owned retained tables, including its checked provider
/// structure while the worker-local symbol stores are still available.
fn retain_scanned_clause(
    state: &mut HeaderFileParseState,
    clause_shell_id: DependencyShellId,
    scanned: ScannedDependencyClause,
    target: DependencyTargetKind,
    export_mode: HeaderExportMode,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> Result<(), HeaderParseFailure> {
    let binding = match scanned.binding {
        ScannedDependencyBinding::Namespace { alias } => {
            DependencyBindingSyntax::Namespace { alias }
        }
        ScannedDependencyBinding::DirectSelections { selections } => {
            let start = state.dependency_selections.len();
            for selection in selections {
                let local_name = selection
                    .local_alias
                    .as_ref()
                    .map_or(selection.source_name, |alias| alias.name);
                let span = selection
                    .local_alias
                    .as_ref()
                    .map_or(selection.source_span, |alias| alias.span);
                state.encountered_symbols.entry(local_name).or_insert(span);
                state.dependency_selections.push(DependencySelection {
                    source_name: selection.source_name,
                    source_span: selection.source_span,
                    local_alias: selection.local_alias,
                });
            }
            DependencyBindingSyntax::DirectSelections {
                range: DependencySelectionRange::new(start, state.dependency_selections.len()),
            }
        }
    };

    let provider_target =
        checked_provider_target(scanned.provider.path, &target, path_fork, string_table)?;
    let dependency = RetainedDependencyPath {
        dependency_shell_id: clause_shell_id,
        path: scanned.provider.path,
        path_syntax: scanned.provider.path_syntax,
        target,
        provider_target,
        local_source_id: None,
        span: scanned.provider.path_span,
    };

    let retained_clause = RetainedDependencyClause {
        dependency,
        binding,
        export_mode,
    };
    if let Some(name) = retained_clause.effective_namespace_local_name(string_table, path_fork)
        && let Some(span) = retained_clause.namespace_binding_span()
    {
        state.encountered_symbols.entry(name).or_insert(*span);
    }

    state.file_dependency_clauses.push(retained_clause);
    Ok(())
}
