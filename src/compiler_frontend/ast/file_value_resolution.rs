//! AST-owned semantics for value-position file paths.
//!
//! Stage 0 resolves physical targets and publishes one reader-facing view for ordinary modules
//! and frozen persistent-generic bodies. This module interprets that view without touching the
//! filesystem: ordinary content rows use the content file's logical path to reference the
//! synthetic `content` declaration. Frozen rows carry portable String or open-template values
//! and lower them through the shared owned-value inverse projection.
//! In either lane, resource and site-root rows remain structural strings.

use crate::compiler_frontend::ast::ast_nodes::Declaration;
use crate::compiler_frontend::ast::const_values::ConstValueStoreError;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValueMetadata, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOp, OwnedExpr,
};
use crate::compiler_frontend::ast::field_access::{
    StoredTemplateUse, reference_expression_from_declaration,
};
use crate::compiler_frontend::ast::module_ast::environment::builder::import_projection::values::{
    FoldedValueMaterialiser, materialize_owned_const_template, materialize_owned_folded_string,
};
use crate::compiler_frontend::ast::module_ast::scope_context::{
    ScopeContext, Stage0ResolvedFileReferenceOutcome, Stage0ResolvedFileReferenceView,
};
use crate::compiler_frontend::ast::templates::tir::ConstructionOutput;
use crate::compiler_frontend::ast::templates::tir::public_const_rebuild::rebuild_const_template_reference;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTypeIdentity, intern_canonical_builtin,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::imports::unsupported_source_file_kind;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::invalid_compile_time_path;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
    invalid_expression, invalid_path,
};
use crate::compiler_frontend::compiler_messages::{InvalidExpressionReason, PathKind};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::compiler_frontend::headers::synthetic_content_header::existing_content_constant_path;
use crate::compiler_frontend::paths::file_references::{
    PreparedFileReferenceClass, ResolvedFileReferenceFailure,
};
use crate::compiler_frontend::paths::module_resources::{ModuleResourceTable, ResourceId};
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::paths::resource_identity::StableResourceOriginId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::value_mode::ValueMode;
use std::cell::RefCell;

fn file_reference_failure_draft(failure: ResolvedFileReferenceFailure) -> DiagnosticDraft {
    match failure {
        ResolvedFileReferenceFailure::InvalidCompileTimePath { path, reason, span } => {
            invalid_compile_time_path(path, reason, Some(span))
        }
        ResolvedFileReferenceFailure::InvalidComponent { span } => {
            invalid_path(PathKind::InvalidComponent, Some(span))
        }
        ResolvedFileReferenceFailure::UnsupportedSourceFileKind {
            path,
            extension,
            span,
        } => unsupported_source_file_kind(path, extension, Some(span)),
        ResolvedFileReferenceFailure::MothTargetHasNoValue { span } => {
            invalid_expression(InvalidExpressionReason::MothFileHasNoValue, Some(span))
        }
    }
}

fn file_value_reference(
    context: &ScopeContext,
    path: PathSyntaxId,
) -> Result<Option<Stage0ResolvedFileReferenceView<'_>>, InfrastructureFailure> {
    let Some(facts) = context
        .shared
        .file_value_resolution
        .as_ref()
        .and_then(|services| services.stage0_resolution_facts.as_ref())
    else {
        return Ok(None);
    };
    facts.lookup(context.shared.declaring_file_id, path)
}

fn content_declaration<'a>(
    context: &'a ScopeContext,
    logical_path: PathId,
    paths: &PathInternerFork,
    strings: &mut StringTable,
) -> Result<&'a Declaration, InfrastructureFailure> {
    let content_path =
        existing_content_constant_path(logical_path, paths, strings).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "synthetic content path was not interned before file-value resolution",
            )
        })?;
    context.shared.top_level_declarations.get_by_path(&content_path).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!("synthetic content declaration {content_path:?} was not present before file-value resolution"),
        )
    })
}

/// Folded-value services for a frozen content file's template.
///
/// WHAT: resolves canonical types against the consumer's environment, interning structural
///       derived types on demand, and interns resource origins in this module's table.
/// WHY: a frozen generic body reads its content files during body parsing. Interface closure has
///      already materialised every nominal the retained value reaches, so only structural
///      shapes such as a fixed `Char` collection may still need a local `TypeId`.
struct FrozenContentMaterialiser<'a> {
    types: &'a mut TypeEnvironment,
    resources: &'a RefCell<ModuleResourceTable>,
    path_fork: &'a mut PathInternerFork,
}

impl FrozenContentMaterialiser<'_> {
    fn intern(
        &mut self,
        identity: &CanonicalTypeIdentity,
    ) -> Result<TypeId, InfrastructureFailure> {
        if let Some(type_id) = self.types.type_id_for_canonical_identity(identity) {
            return Ok(type_id);
        }
        let missing = || {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "A frozen content-file template reached a type outside its retained closure.",
            )
        };
        Ok(match identity {
            CanonicalTypeIdentity::Builtin(builtin) => {
                intern_canonical_builtin(*builtin, self.types).ok_or_else(missing)?
            }
            CanonicalTypeIdentity::Option(inner) => {
                let inner = self.intern(inner)?;
                self.types.intern_option(inner)
            }
            CanonicalTypeIdentity::Collection {
                element,
                fixed_capacity,
            } => {
                let element = self.intern(element)?;
                self.types.intern_collection(element, *fixed_capacity)
            }
            CanonicalTypeIdentity::OrderedMap { key, value } => {
                let key = self.intern(key)?;
                let value = self.intern(value)?;
                self.types.intern_map(key, value)
            }
            _ => return Err(missing()),
        })
    }
}

impl FoldedValueMaterialiser for FrozenContentMaterialiser<'_> {
    fn intern_resource_origin(
        &mut self,
        origin: &StableResourceOriginId,
        span: Option<SourceSpan>,
    ) -> Result<ResourceId, InfrastructureFailure> {
        Ok(self
            .resources
            .borrow_mut()
            .intern_origin(origin.clone(), span))
    }

    fn intern_canonical_type(
        &mut self,
        identity: &CanonicalTypeIdentity,
        _string_table: &mut StringTable,
    ) -> Result<TypeId, ConstValueStoreError> {
        Ok(self.intern(identity)?)
    }

    fn path_fork(&mut self) -> &mut PathInternerFork {
        self.path_fork
    }

    fn type_environment(&self) -> &TypeEnvironment {
        self.types
    }
}

/// Content source evidence shared by receiver prescan and value-position file resolution.
pub(crate) enum FileContentSource<'a> {
    Declaration(&'a Declaration),
    Frozen(&'a PublicFoldedValue),
}

pub(crate) fn file_content_source<'a>(
    context: &'a ScopeContext,
    path: PathSyntaxId,
    paths: &PathInternerFork,
    strings: &mut StringTable,
) -> Result<Option<FileContentSource<'a>>, InfrastructureFailure> {
    match file_value_reference(context, path)?.map(|row| row.outcome) {
        Some(Stage0ResolvedFileReferenceOutcome::Content {
            value: Some(value), ..
        }) => Ok(Some(FileContentSource::Frozen(value))),
        Some(Stage0ResolvedFileReferenceOutcome::Content {
            logical_path: Some(path),
            ..
        }) => Ok(Some(FileContentSource::Declaration(content_declaration(
            context, path, paths, strings,
        )?))),
        _ => Ok(None),
    }
}

/// Resolve one path token through the value-position Stage 0 view.
///
/// Resolution is driven by the immutable view supplied by semantic orchestration. It covers
/// ordinary module rows and frozen persistent-generic rows, so this function never reopens source
/// tables or calls a filesystem path resolver.
#[allow(
    clippy::too_many_arguments,
    reason = "file-value resolution takes the path syntax, token stream, scope, types, builders, value mode, string table, and path fork from the parser call site"
)]
pub(crate) fn resolve_file_value(
    path_syntax: PathSyntaxId,
    token_stream: &AstCursor,
    context: &ScopeContext,
    types: &mut TypeEnvironment,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    value_mode: &ValueMode,
    stored_template_use: StoredTemplateUse,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<OwnedExpr, ExpressionParseError> {
    let token_span = token_stream.current_span();
    let span = Some(token_span);
    token_stream
        .path_syntax_table()?
        .try_path_for_token(path_syntax, token_span)?;
    let services = context
        .shared
        .file_value_resolution
        .as_ref()
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "value-position file path reached AST without Stage 0 resolution services",
            )
        })?;
    let resolved = file_value_reference(context, path_syntax)?.ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "value-position file path had no matching Stage 0 resolved-reference row",
        )
    })?;

    match resolved.class {
        PreparedFileReferenceClass::Extensionless => {
            Err(invalid_expression(InvalidExpressionReason::ExtensionlessFileValue, span).into())
        }
        PreparedFileReferenceClass::SourceKindNoFileValue => {
            Err(invalid_expression(InvalidExpressionReason::MothFileHasNoValue, span).into())
        }
        PreparedFileReferenceClass::SiteRoot => match resolved.outcome {
            Stage0ResolvedFileReferenceOutcome::NoPhysicalTarget => structural_string(
                expression_builder,
                const_values,
                vec![ConstStringPiece::SiteRoot],
                span,
                value_mode,
            ),
            Stage0ResolvedFileReferenceOutcome::Diagnostic(diagnostic) => {
                Err(file_reference_failure_draft(diagnostic).into())
            }
            _ => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "site-root file reference unexpectedly resolved to a physical target",
            )
            .into()),
        },
        PreparedFileReferenceClass::ContentSource => match resolved.outcome {
            Stage0ResolvedFileReferenceOutcome::Diagnostic(diagnostic) => {
                Err(file_reference_failure_draft(diagnostic).into())
            }
            Stage0ResolvedFileReferenceOutcome::Content {
                logical_path,
                value,
            } => {
                let use_site = StoredTemplateUse::at_reference(token_stream, stored_template_use);
                let intern_origin = |origin: &StableResourceOriginId| {
                    Ok(services
                        .module_resources
                        .borrow_mut()
                        .intern_origin(origin.clone(), span))
                };
                match value {
                    Some(PublicFoldedValue::String(value)) => {
                        let value =
                            materialize_owned_folded_string(value, string_table, intern_origin)?;
                        let value = const_values.insert_resolved(
                            builtin_type_ids::STRING,
                            ConstValuePayload::String(value),
                            span,
                        )?;
                        return Ok(expression_builder.append_expression(
                            ExpressionOp::Constant(value),
                            span,
                            builtin_type_ids::STRING,
                            *value_mode,
                        )?);
                    }
                    Some(PublicFoldedValue::ConstTemplate { template, folded }) => {
                        let mut materialiser = FrozenContentMaterialiser {
                            types,
                            resources: &services.module_resources,
                            path_fork,
                        };
                        let type_id = ConstructionOutput::from_pattern_output(
                            &template
                                .output
                                .try_map(|identity| materialiser.intern(identity))?,
                        )
                        .result_type();
                        // A frozen capture keeps no declaration sites.
                        let (value_kind, payload) = materialize_owned_const_template(
                            &mut materialiser,
                            template,
                            None,
                            folded.as_ref(),
                            const_values,
                            string_table,
                            span,
                        )?;
                        let metadata = ConstValueMetadata {
                            value_kind,
                            ..ConstValueMetadata::resolved(type_id, span, *value_mode)
                        };
                        let value = const_values.insert_value(metadata, payload)?;
                        let escape = const_values.stored_template_escape(value, false);
                        use_site.validate(escape, span, || Ok(escape))?;
                        let template = rebuild_const_template_reference(
                            value,
                            &mut context.template_ir_store.borrow_mut(),
                            expression_builder,
                            const_values,
                            string_table,
                            path_fork,
                            types,
                            span,
                        )?
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::AstConstruction,
                                "portable file template projection did not rebuild as a template",
                            )
                        })?;
                        return Ok(expression_builder.template(template, *value_mode)?);
                    }
                    Some(_) => {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "frozen content row carried a non-String value",
                        )
                        .into());
                    }
                    None => {}
                }

                let logical_path = logical_path.as_ref().ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "ordinary content file reference had no logical source path",
                    )
                })?;
                let declaration =
                    content_declaration(context, *logical_path, path_fork, string_table)?;
                reference_expression_from_declaration(
                    declaration,
                    None,
                    context,
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                    types,
                    span,
                    use_site,
                )
            }
            _ => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "content file reference did not resolve to a content target",
            )
            .into()),
        },
        PreparedFileReferenceClass::ResourceFile => match resolved.outcome {
            Stage0ResolvedFileReferenceOutcome::Diagnostic(diagnostic) => {
                Err(file_reference_failure_draft(diagnostic).into())
            }
            Stage0ResolvedFileReferenceOutcome::Resource {
                source,
                owner_relative_path,
            } => {
                let module_origin = services.module_origin.clone().ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "resource file value reached AST without a stable module origin",
                    )
                })?;
                let origin = StableResourceOriginId::module_owned(
                    module_origin,
                    owner_relative_path.clone(),
                );
                let mut resources = services.module_resources.borrow_mut();
                let resource = match source {
                    Some(source) => resources.intern_origin_with_source(origin, *source, span),
                    None => resources.intern_origin(origin, span),
                };
                structural_string(
                    expression_builder,
                    const_values,
                    vec![ConstStringPiece::Resource(resource)],
                    span,
                    value_mode,
                )
            }
            _ => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "resource file reference did not resolve to a resource target",
            )
            .into()),
        },
    }
}

pub(crate) fn structural_string(
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    pieces: Vec<ConstStringPiece>,
    span: Option<SourceSpan>,
    value_mode: &ValueMode,
) -> Result<OwnedExpr, ExpressionParseError> {
    let value = const_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Pieces(pieces)),
            span,
        )
        .map_err(ExpressionParseError::from)?;
    Ok(expression_builder.append_expression(
        ExpressionOp::Constant(value),
        span,
        builtin_type_ids::STRING,
        *value_mode,
    )?)
}
