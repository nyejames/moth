//! Project config compilation service.
//!
//! WHAT: the compiler-owned stage sequence for one authored `@config.moth` — tokenization,
//!       declaration-shell preparation, interface binding for the single authored source, local
//!       declaration ordering, AST folding and folded-value projection — stopping at the owned
//!       supplied settings and separate exact package requests for the build system.
//! WHY:  config is written in normal Moth syntax but must bootstrap before source-package discovery
//!       exists, so it needs a shorter path than canonical module compilation. That path is a named
//!       compiler service rather than a build-owned stage sequence: the build system supplies the
//!       source and consumes the outputs without composing preparation, binding, ordering or AST.
//!
//! The service produces no HIR, borrow facts, link facts or public interface. It owns the config
//! dialect surface: which declarations, inserts, start-body statements and dependency clauses
//! `@config.moth` accepts. The setting catalogue, defaults, domain checks and the application of
//! values to project settings stay build-owned.

use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceResolutions;
use crate::compiler_frontend::ast::ast_nodes::NodeKind;
use crate::compiler_frontend::ast::const_values::store::{
    ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::templates::top_level_templates::ConstFragmentValue;
use crate::compiler_frontend::ast::{Ast, AstBuildContext, AstBuildInput};
use crate::compiler_frontend::build_config::{
    BuildConfigInputSet, BuildInputName, BuilderConfigGlobalSet, ConfigResolutionRecord,
    ConfigResolutionServices,
};
use crate::compiler_frontend::builder_root_slots::{
    BuilderRootSlotName, BuilderRootSlotSchema, ConstFragmentDestination,
};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeProjectionContext;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    names_declarations, project_config, token_lexical,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, DiagnosticDraft, InvalidConfigReason, PreparedFailure,
    SourceSpanCapacityResource,
};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::folded_value::{
    FoldedValueGenericParameterResolver, FoldedValueProjectionContext, PublicFoldedValue,
    convert_const_value_to_folded_tree, owned_folded_string_from_const_string,
};
use crate::compiler_frontend::headers::parse_file_headers::{
    DirectRootInsert, FileFrontendPrepareError, FileFrontendPrepareFailure,
    FileFrontendPrepareOutput, FileRole, Header, HeaderKind, HeaderParseOptions,
    HeaderPreparationFailure, bind_module_headers, prepare_file_from_tokens, prepare_header_syntax,
};
use crate::compiler_frontend::headers::{ExternalPackageDeclaration, SourceTokenOwner};
use crate::compiler_frontend::module_compilation::{
    AstRecoveryPolicy, ConstExecutionLimits, DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS,
};
use crate::compiler_frontend::module_dependencies::{
    ContentSourceTargets, resolve_module_dependencies,
};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::public_interface::SourceProviderDependencySet;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, SourceDatabase, SourceId, SourceSpan};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternError, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::lexer::{TokenizeFailure, tokenize};
use crate::compiler_frontend::tokenizer::tokens::TokenizerEntryMode;

use rustc_hash::FxHashMap;
use std::collections::hash_map::Entry;
use std::path::Path;

/// One authored config source and the capability surface it compiles against.
pub(crate) struct ConfigCompilationRequest<'a> {
    /// The config path exactly as the project spelled it.
    ///
    /// WHY: this is the authored identity every config diagnostic reports and every authored-scope
    ///      comparison uses, so it must not be replaced by the canonical form.
    pub(crate) authored_path: &'a Path,
    /// The registered authored source identity carried by this config's token stream.
    pub(crate) file_id: SourceId,
    pub(crate) source_code: &'a str,
    pub(crate) style_directives: &'a StyleDirectiveRegistry,
    pub(crate) binding_packages: &'a ExternalPackageRegistry,
    /// Typed explicit command/programmatic inputs for declaration-owned config contracts.
    pub(crate) build_config_inputs: &'a BuildConfigInputSet,
    /// Typed platform-neutral primitive globals supplied by the selected builder.
    pub(crate) builder_config_globals: &'a BuilderConfigGlobalSet,
    /// Every setting a direct named insert may supply, with the type each one receives.
    pub(crate) destinations: &'a BuilderRootSlotSchema,
    /// Names which held settings records. A record bound to one is diagnosed, never read.
    pub(crate) reserved_record_names: &'a [&'a str],
}

/// Supplied settings and independent build inputs a caller validates and applies.
pub(crate) struct CompiledConfigSource {
    /// The settings the file supplies, in source order.
    pub(crate) settings: Vec<SuppliedConfigSetting>,
    /// Authored exact package requests, in source order. These never enter config binding.
    pub(crate) external_package_declarations: Vec<ExternalPackageDeclaration>,
    /// Declaration-owned bootstrap resolution facts for the build config handoff.
    ///
    /// WHY: `build_system::project_config::compile_project_config_file` moves these records into
    ///      `Config::config_resolution_records`, whose sole consumer is
    ///      `create_project_modules::config_boundary::effective_project_fields` projecting private
    ///      input-contract fields.
    pub(crate) resolution_records: Vec<ConfigResolutionRecord>,
}

/// One direct named insert. The receiving slot has already typed its value.
pub(crate) struct SuppliedConfigSetting {
    pub(crate) name: BuilderRootSlotName,
    pub(crate) key_span: SourceSpan,
    pub(crate) value_span: Option<SourceSpan>,
    pub(crate) value: PublicFoldedValue,
    /// The `$config` inputs the value depends on.
    pub(crate) input_names: Vec<BuildInputName>,
}

/// The semantic config result plus the source-local span owner produced while compiling it.
///
/// The build caller retains the original builder through config validation and installs its
/// frozen table only after the last producer, including diagnosed and infrastructure outcomes.
pub(crate) struct ConfigCompilationOutcome {
    pub(crate) result: Result<CompiledConfigSource, PreparedFailure>,
    pub(crate) file_id: SourceId,
    pub(crate) span_builder: ExtendedSpanBuilder,
}

/// Compile one authored `@config.moth` to owned values and package requests with source spans.
///
/// The service returns its live source builder on every outcome; the build caller owns finalization.
pub(crate) fn compile_config_source(
    request: ConfigCompilationRequest<'_>,
    string_table: &mut StringTable,
) -> ConfigCompilationOutcome {
    let file_id = request.file_id;
    let mut path_fork = PathInternerFork::empty();

    // Construct the authored logical identity in the config service's path domain before
    // tokenization and header preparation. The service is self-contained, so its fork owns the
    // complete config path table.
    let authored_scope = match path_fork
        .try_intern_filesystem_path(request.authored_path, string_table)
    {
        Ok(scope) => scope,
        Err(PathInternError::NonUtf8(non_utf8)) => {
            return ConfigCompilationOutcome {
                result: Err(PreparedFailure::from(InfrastructureFailure::filesystem(
                    CompilerStage::SourceLoading,
                    &non_utf8.path,
                    format!(
                        "Config path {:?} contains a non-UTF-8 component; Moth identity requires UTF-8 paths.",
                        non_utf8.path
                    ),
                ))),
                file_id,
                span_builder: ExtendedSpanBuilder::new(),
            };
        }
        Err(PathInternError::TableFull) => {
            return ConfigCompilationOutcome {
                result: Err(PreparedFailure::capture_diagnosed(
                    DiagnosticBag::from(token_lexical::source_span_capacity(
                        0,
                        u32::MAX,
                        SourceSpanCapacityResource::LogicalPath,
                        None,
                    )),
                    string_table.take_for_handoff(),
                    None,
                    None,
                )),
                file_id,
                span_builder: ExtendedSpanBuilder::new(),
            };
        }
        Err(PathInternError::BaseMismatch { .. }) => {
            return ConfigCompilationOutcome {
                result: Err(PreparedFailure::from(InfrastructureFailure::internal(
                    CompilerStage::SourceLoading,
                    "logical path merge base is not a structural prefix of the destination table",
                ))),
                file_id,
                span_builder: ExtendedSpanBuilder::new(),
            };
        }
    };

    let mut span_builder = ExtendedSpanBuilder::new();
    match prepare_config_file(
        &request,
        authored_scope,
        string_table,
        &mut path_fork,
        &mut span_builder,
    ) {
        Ok(mut file) => {
            let result = compile_prepared_config_source(
                &request,
                authored_scope,
                &mut file,
                string_table,
                &mut path_fork,
            );
            ConfigCompilationOutcome {
                result,
                file_id,
                span_builder,
            }
        }
        Err(failure) => ConfigCompilationOutcome {
            result: Err(failure),
            file_id,
            span_builder,
        },
    }
}

/// Run config-specific aggregation, binding, ordering, AST folding and folded-value projection.
///
/// Header aggregation consumes the retained shells while the outer service owns their span builder.
fn compile_prepared_config_source(
    request: &ConfigCompilationRequest<'_>,
    authored_scope: PathId,
    prepared_file: &mut FileFrontendPrepareOutput,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<CompiledConfigSource, PreparedFailure> {
    let prepared = prepare_header_syntax(
        std::slice::from_mut(prepared_file),
        string_table,
        &mut |source, diagnostic| {
            if source != request.file_id {
                crate::compiler_bug!(
                    CompilerStage::HeaderParsing,
                    "config aggregation used a different source owner"
                );
            }
            validate_preparation_draft_spans(diagnostic, source)
        },
        path_fork,
    )
    .map_err(|failure| match failure {
        HeaderPreparationFailure::Diagnosed(bag) => capture_header_diagnostics(
            classify_header_diagnostics(bag, request.file_id),
            string_table,
            path_fork,
        ),
        HeaderPreparationFailure::Infrastructure(errors) => PreparedFailure::Infrastructure(errors),
    })?;
    let bound_headers = bind_module_headers(
        prepared,
        request.binding_packages,
        ExternalImportSourceResolutions::default(),
        &SourceProviderDependencySet::default(),
        None,
        &SourceDatabase::empty(),
        string_table,
        path_fork,
    )
    .map_err(|failure| match failure {
        HeaderPreparationFailure::Diagnosed(bag) => capture_header_diagnostics(
            classify_header_diagnostics(bag, request.file_id),
            string_table,
            path_fork,
        ),
        HeaderPreparationFailure::Infrastructure(errors) => PreparedFailure::Infrastructure(errors),
    })?;

    // Order local declarations.
    let sorted = resolve_module_dependencies(
        bound_headers,
        &ContentSourceTargets::empty(),
        string_table,
        path_fork,
    )?;

    // Keep the authored spans AST consumes: the names of records under reserved names and the
    // key of each insert, which match the folded fragments one to one.
    let reserved_name_spans = collect_reserved_name_spans(
        &sorted.headers,
        request.reserved_record_names,
        string_table,
        path_fork,
    );
    let insert_keys = sorted
        .top_level_const_fragments
        .iter()
        .filter_map(|fragment| fragment.root_insert)
        .collect::<Vec<_>>();

    // Fold the ordered declarations. Config stops here: no HIR, borrow facts or interface.
    let config_resolution =
        ConfigResolutionServices::new(request.build_config_inputs, request.builder_config_globals);
    let ast = Ast::new(
        AstBuildInput {
            headers: sorted.headers,
            source_token_owners: sorted.source_token_owners,
            module_symbols: sorted.module_symbols,
            binding_environment: sorted.binding_environment,
            top_level_const_fragments: sorted.top_level_const_fragments,
            documents: sorted.documents,
            recovery_policy: AstRecoveryPolicy::configured_defaults(),
            source_build_config_contract_names: std::sync::Arc::new(Default::default()),
        },
        AstBuildContext {
            synthesizes_entry_start: false,
            external_package_registry: std::sync::Arc::new(request.binding_packages.clone()),
            style_directives: request.style_directives,
            string_table,
            path_fork,
            entry_dir: authored_scope,
            file_value_resolution: None,
            config_resolution: Some(std::rc::Rc::clone(&config_resolution)),
            build_config_values: std::sync::Arc::new(Default::default()),
            builder_root_slots: Some(request.destinations),
            provider_materialisations: None,
            template_const_loop_iteration_limit: DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS,
            const_execution_limits: ConstExecutionLimits::default(),
            capacity_estimate: Default::default(),
            #[cfg(feature = "timers")]
            timing_context: None,
            #[cfg(feature = "timers")]
            timing_metric_family: crate::compiler_frontend::ast::AstTimingMetricFamily::Config,
        },
    )?
    .ast;

    // Reject the authored surfaces which fold but supply nothing. These rejections are owned by
    // this service and never reach build-side validation.
    let mut rejections = reject_authored_config_start_body(
        &ast,
        authored_scope,
        request.destinations,
        string_table,
        path_fork,
    );
    rejections.append(reject_config_bindings(
        &ast,
        authored_scope,
        &reserved_name_spans,
        path_fork,
    ));
    if rejections.has_errors() {
        return Err(capture_config_diagnostics(rejections, string_table));
    }

    let settings = collect_supplied_settings(
        &ast,
        &insert_keys,
        request,
        &config_resolution,
        string_table,
        path_fork,
    )?;

    Ok(CompiledConfigSource {
        settings,
        external_package_declarations: std::mem::take(
            &mut prepared_file.external_package_declarations,
        ),
        resolution_records: config_resolution.take_records(),
    })
}

// -------------------------
//  Config Dialect Rejections After Folding
// -------------------------

/// Reject authored statements inside the config's entry body.
///
/// The compiler-owned entry body is the only place runtime statements can reach the folded AST,
/// so the walk is scoped to that typed node and to statements authored in the config file itself.
fn reject_authored_config_start_body(
    ast: &Ast,
    authored_scope: PathId,
    destinations: &BuilderRootSlotSchema,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> DiagnosticBag {
    let mut rejections = DiagnosticBag::new();

    for node in &ast.nodes {
        let NodeKind::EntryStart(_, body) = &node.kind else {
            continue;
        };

        for body_node in body {
            // Only consider statements authored in the config file itself.
            if body_node.scope != authored_scope {
                continue;
            }

            match &body_node.kind {
                NodeKind::VariableDeclaration(declaration) => {
                    let key = path_fork.component(declaration.id);
                    // A helper constant supplies nothing, so a setting's name needs the insert.
                    let names_setting = key.is_some_and(|key| {
                        destinations.resolve(string_table.resolve(key)).is_some()
                    });
                    rejections.push(config_diagnostic(
                        key,
                        if names_setting {
                            InvalidConfigReason::SettingBindingUnsupported
                        } else {
                            InvalidConfigReason::PlainBindingUnsupported
                        },
                        declaration
                            .value
                            .initializer()
                            .and_then(|value| {
                                ast.expressions
                                    .view(value)
                                    .ok()
                                    .and_then(|value| value.span())
                            })
                            .or(declaration.binding_span),
                    ));
                }
                NodeKind::PushStartRuntimeFragment(_) => rejections.push(config_diagnostic(
                    None,
                    InvalidConfigReason::StandaloneTemplateUnsupported,
                    body_node.span,
                )),
                _ => rejections.push(config_diagnostic(
                    None,
                    InvalidConfigReason::UnsupportedStatement,
                    body_node.span,
                )),
            }
        }
    }

    rejections
}

/// Reject mutable top-level bindings and records bound to a reserved legacy name.
///
/// A record under a reserved name once held settings. It is diagnosed at its declaration, directly
/// or through an alias, so upgrading can't silently select defaults. Its fields are never read.
fn reject_config_bindings(
    ast: &Ast,
    authored_scope: PathId,
    reserved_name_spans: &FxHashMap<PathId, ReservedName>,
    path_fork: &PathInternerFork,
) -> DiagnosticBag {
    let mut rejections = DiagnosticBag::new();

    for row in ast.const_values.iter_module_constant_views() {
        let (path, metadata) = (row.path, row.metadata);
        if path_fork.try_parent(*path) != Some(authored_scope) {
            continue;
        }

        if metadata.value_mode.is_mutable() {
            rejections.push(config_diagnostic(
                path_fork.component(*path),
                InvalidConfigReason::MutableBindingUnsupported,
                metadata.span,
            ));
        }

        if let Some(reserved) = reserved_name_spans.get(path)
            && is_record(&ast.const_values, row.id)
        {
            rejections.push(config_diagnostic(
                None,
                InvalidConfigReason::LegacyConfigRecord {
                    record: reserved.name,
                },
                reserved.span,
            ));
        }
    }

    rejections
}

fn is_record(const_values: &ConstValueStore, mut value: ConstValueId) -> bool {
    while let Some(ConstValuePayload::Coerced(inner) | ConstValuePayload::OptionSome(inner)) =
        const_values.payload(value)
    {
        value = *inner;
    }
    matches!(
        const_values.payload(value),
        Some(ConstValuePayload::Record(_))
    )
}

// -------------------------
//  Supplied Settings
// -------------------------

/// Detach each insert's typed value while its module-local owners still exist.
fn collect_supplied_settings(
    ast: &Ast,
    insert_keys: &[DirectRootInsert],
    request: &ConfigCompilationRequest<'_>,
    config_resolution: &ConfigResolutionServices,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Result<Vec<SuppliedConfigSetting>, InfrastructureFailure> {
    let projection_context = CanonicalTypeProjectionContext::new(
        &ast.type_environment,
        &FoldedValueGenericParameterResolver,
        request.binding_packages,
    );
    // Config rejects authored file-value paths, so no text refers to a resource.
    let resources = ModuleResourceTable::new();
    let context = FoldedValueProjectionContext {
        type_environment: &ast.type_environment,
        string_table,
        projection_context: &projection_context,
        resources: Some(&resources),
        path_fork,
    };

    // Each admitted template is one insert, so the two lists pair up in source order.
    if ast.const_top_level_fragments.len() != insert_keys.len() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "Config inserts and folded fragments do not pair up.",
        ));
    }

    ast.const_top_level_fragments
        .iter()
        .zip(insert_keys)
        .map(|(fragment, key)| {
            let ConstFragmentDestination::Named(name) = &fragment.destination else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "A config insert did not fold into its named setting.",
                ));
            };
            // A setting has no allocation identity, so a repeated value is published in place.
            let value = match &fragment.value {
                ConstFragmentValue::Text(text) => PublicFoldedValue::String(
                    owned_folded_string_from_const_string(text, &resources, string_table)?,
                ),
                ConstFragmentValue::Typed { value, .. } => {
                    convert_const_value_to_folded_tree(&ast.const_values, *value, &context)?
                }
            };
            Ok(SuppliedConfigSetting {
                name: name.clone(),
                key_span: key.span,
                // An empty body authors no value, so its diagnostics point at the key.
                value_span: fragment.value_span.or(Some(key.span)),
                value,
                input_names: config_resolution.input_names_for_provenance(&fragment.provenance),
            })
        })
        .collect()
}

/// Capture config-stage diagnostics that never attached a path or type snapshot.
///
/// WHY: the config preparation and dialect-rejection failures have no snapshot to attach.
fn capture_config_diagnostics(
    diagnostics: DiagnosticBag,
    string_table: &mut StringTable,
) -> PreparedFailure {
    PreparedFailure::capture_diagnosed(diagnostics, string_table.take_for_handoff(), None, None)
}

/// Capture header-stage diagnostics, sharing the path table only when a payload renders a path.
///
/// WHY: the path snapshot is created lazily, so diagnostics whose payloads name no path never pay
///      for additional path-table storage.
fn capture_header_diagnostics(
    diagnostics: DiagnosticBag,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> PreparedFailure {
    match PreparedDiagnosticBatch::capture_with_required_paths(
        diagnostics,
        string_table.take_for_handoff(),
        None,
        || Some(std::sync::Arc::new(path_fork.shared_table())),
    ) {
        Ok(batch) => PreparedFailure::from(batch),
        Err(error) => PreparedFailure::from(error),
    }
}

// -------------------------
//  Per-File Preparation
// -------------------------

/// Tokenize and header-parse the single authored config file, then apply the config dialect surface.
///
/// Header preparation validates exact package declarations without resolving or binding their
/// targets. Every span tokenization encodes lands in the caller's builder, which survives all
/// outcomes.
fn prepare_config_file(
    request: &ConfigCompilationRequest<'_>,
    authored_scope: PathId,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    span_builder: &mut ExtendedSpanBuilder,
) -> Result<FileFrontendPrepareOutput, PreparedFailure> {
    let lexed = match tokenize(
        request.source_code,
        authored_scope,
        TokenizerEntryMode::ProjectConfig,
        request.style_directives,
        string_table,
        path_fork,
        request.file_id,
        span_builder,
    ) {
        Ok(output) => output,
        Err(TokenizeFailure::Diagnosed(diagnostic)) => {
            return Err(capture_config_diagnostics(
                DiagnosticBag::from(diagnostic),
                string_table,
            ));
        }
        Err(TokenizeFailure::Infrastructure(error)) => {
            return Err(PreparedFailure::from(error));
        }
    };
    if lexed.logical_path != authored_scope || lexed.file_id != request.file_id {
        crate::compiler_bug!(
            CompilerStage::Tokenization,
            "lexer source identity does not match its config preparation identity"
        );
    }
    let owner = SourceTokenOwner::new(lexed.tokens);
    let path_syntax = lexed.path_syntax;

    let output = match prepare_file_from_tokens(
        owner,
        authored_scope,
        path_syntax,
        &HeaderParseOptions {
            root_file_ids: Default::default(),
            // `@config.moth` is a self-contained build input, not a module root. Select it
            // explicitly so its authored top-level statements reach the config dialect
            // validator instead of an ordinary-file runtime rejection.
            selected_file: Some((request.file_id, FileRole::ConfigBootstrap)),
            reached_root_roles: &[],
        },
        string_table,
        0,
        0,
        span_builder,
        path_fork,
    ) {
        Ok(output) => output,
        Err(FileFrontendPrepareFailure::Diagnosed(error)) => {
            let FileFrontendPrepareError { diagnostic } = error;
            let mut diagnostics = DiagnosticBag::new();
            if is_duplicate_declaration_diagnostic(&diagnostic) {
                diagnostics.push(config_duplicate_diagnostic(diagnostic.primary_span()));
            } else {
                diagnostics.push(diagnostic);
            }
            return Err(capture_config_diagnostics(diagnostics, string_table));
        }
        Err(FileFrontendPrepareFailure::Infrastructure(error)) => {
            return Err(PreparedFailure::from(error));
        }
    };

    let mut diagnosed = DiagnosticBag::new();
    for file_reference in output.structural_file_references.iter() {
        let diagnostic = config_diagnostic(
            None,
            InvalidConfigReason::FileValuePathUnsupported,
            Some(file_reference.span),
        );
        validate_preparation_draft_spans(&diagnostic, request.file_id)
            .map_err(PreparedFailure::from)?;
        diagnosed.push(diagnostic);
    }
    diagnosed.append(validate_authored_config_surface(
        &output,
        request,
        string_table,
        path_fork,
    )?);
    if diagnosed.has_errors() {
        Err(capture_config_diagnostics(diagnosed, string_table))
    } else {
        Ok(output)
    }
}

// -------------------------
//  Reserved Name Spans
// -------------------------

struct ReservedName {
    name: StringId,
    span: Option<SourceSpan>,
}

/// Collect the constants declared under a reserved legacy name.
fn collect_reserved_name_spans(
    headers: &[Header],
    reserved_record_names: &[&str],
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> FxHashMap<PathId, ReservedName> {
    headers
        .iter()
        .filter(|header| matches!(header.kind, HeaderKind::Constant { .. }))
        .filter_map(|header| {
            let name = path_fork.component(header.declaration_path)?;
            reserved_record_names
                .contains(&string_table.resolve(name))
                .then_some((
                    header.declaration_path,
                    ReservedName {
                        name,
                        span: header.name_span,
                    },
                ))
        })
        .collect()
}

// -------------------------
//  Config Dialect Surface
// -------------------------

/// Reject unsupported surfaces in the authored `@config.moth` file after header parsing has
/// normalized declaration shapes.
///
/// WHY: config uses frontend parsing for expression semantics, but config is not a normal module.
/// It is compile-time-only, so runtime declarations such as functions are rejected before AST. The
/// only template it admits is a direct insert which names a registered setting, once each. Named
/// support types (structs, choices and type aliases) are rejected: helpers are constants and
/// anonymous const records. Trait surfaces are source-module metadata and are deliberately kept
/// out of config.
fn validate_authored_config_surface(
    file: &FileFrontendPrepareOutput,
    request: &ConfigCompilationRequest<'_>,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Result<DiagnosticBag, PreparedFailure> {
    let mut errors = DiagnosticBag::new();
    let mut supplied: FxHashMap<StringId, SourceSpan> = FxHashMap::default();

    for header in &file.headers {
        let reason = match &header.kind {
            HeaderKind::Function { .. } => InvalidConfigReason::FunctionUnsupported,
            HeaderKind::ConstTemplate { .. } => {
                let insert = file
                    .top_level_const_fragments
                    .iter()
                    .find(|fragment| fragment.header_path == header.declaration_path)
                    .and_then(|fragment| fragment.root_insert);
                let diagnostic = match insert {
                    None => config_diagnostic(
                        None,
                        InvalidConfigReason::StandaloneTemplateUnsupported,
                        header.name_span,
                    ),
                    Some(insert)
                        if request
                            .destinations
                            .resolve(string_table.resolve(insert.name))
                            .is_none() =>
                    {
                        config_diagnostic(
                            None,
                            InvalidConfigReason::UnknownKey { key: insert.name },
                            Some(insert.span),
                        )
                    }
                    Some(insert) => match supplied.entry(insert.name) {
                        Entry::Vacant(entry) => {
                            entry.insert(insert.span);
                            continue;
                        }
                        Entry::Occupied(first) => config_diagnostic(
                            Some(insert.name),
                            InvalidConfigReason::DuplicateKey,
                            Some(insert.span),
                        )
                        .with_label(
                            Some(*first.get()),
                            Some(LabelDraftMessage::PreviousDeclaration),
                        ),
                    },
                };
                validate_preparation_draft_spans(&diagnostic, request.file_id)
                    .map_err(PreparedFailure::from)?;
                errors.push(diagnostic);
                continue;
            }
            HeaderKind::Trait { .. } => InvalidConfigReason::TraitDeclarationUnsupported,
            HeaderKind::TraitConformance { .. } => InvalidConfigReason::TraitConformanceUnsupported,
            HeaderKind::TraitIncompatibility { .. } => {
                InvalidConfigReason::TraitIncompatibilityUnsupported
            }
            HeaderKind::Constant { .. } | HeaderKind::StartFunction { .. } => continue,
            HeaderKind::Custom { .. } | HeaderKind::TypeAlias { .. } => {
                InvalidConfigReason::NamedTypeUnsupported
            }
        };

        let diagnostic = config_diagnostic(
            path_fork.component(header.declaration_path),
            reason,
            header.name_span,
        );
        validate_preparation_draft_spans(&diagnostic, request.file_id)
            .map_err(PreparedFailure::from)?;
        errors.push(diagnostic);
    }

    Ok(errors)
}

// -------------------------
//  Duplicate Classification
// -------------------------

/// Re-route an authored duplicate declaration to the config key vocabulary.
fn classify_header_diagnostics(bag: DiagnosticBag, authored_file_id: SourceId) -> DiagnosticBag {
    let mut classified = DiagnosticBag::new();
    for diagnostic in bag.into_diagnostics() {
        if is_authored_config_duplicate(&diagnostic, authored_file_id) {
            classified.push(config_duplicate_diagnostic(diagnostic.primary_span()));
        } else {
            classified.push(diagnostic);
        }
    }
    classified
}

/// Config displays one key label for duplicates, retaining its captured authored span.
fn config_duplicate_diagnostic(span: Option<SourceSpan>) -> DiagnosticDraft {
    config_diagnostic(None, InvalidConfigReason::DuplicateKey, span)
}
/// Checks whether a diagnostic uses the duplicate-declaration code.
fn is_duplicate_declaration_diagnostic(diagnostic: &DiagnosticDraft) -> bool {
    diagnostic.code() == names_declarations::DUPLICATE_DECLARATION.descriptor().code
}

fn is_authored_config_duplicate(diagnostic: &DiagnosticDraft, authored_file_id: SourceId) -> bool {
    is_duplicate_declaration_diagnostic(diagnostic)
        && diagnostic
            .primary_span()
            .is_some_and(|span| span.source() == authored_file_id)
}

fn config_diagnostic(
    key: Option<StringId>,
    reason: InvalidConfigReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    project_config::invalid_config_reason(key, reason, span)
}

#[cfg(test)]
#[path = "tests/config_tests.rs"]
mod tests;
