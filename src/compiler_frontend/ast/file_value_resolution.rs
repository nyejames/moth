//! AST-owned semantics for value-position file paths.
//!
//! Stage 0 resolves the selected files and retains the facts each selection requested. This module
//! turns those facts into ordinary `String`, `[Byte]` and `File` values without touching the
//! filesystem. An ordinary module reads content through the source's synthetic `content`
//! declaration and a captured generic body through its portable folded value. Every other fact has
//! the same shape in both lanes.

use crate::compiler_frontend::ast::ast_nodes::Declaration;
use crate::compiler_frontend::ast::const_values::binding::resolve_const_expression_content;
use crate::compiler_frontend::ast::const_values::const_execution::{
    EagerOrderedPublication, standalone_template_budget,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValueCandidate, ConstValueField, ConstValueMetadata,
    ConstValuePayload, ConstValueStore, StagedValueBudget,
};
use crate::compiler_frontend::ast::const_values::{ConstValueId, ConstValueStoreError};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOp, OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::field_access::{
    StoredTemplateUse, reference_expression_from_declaration,
};
use crate::compiler_frontend::ast::module_ast::environment::builder::import_projection::values::{
    FoldedValueMaterialiser, materialize_owned_const_template, materialize_owned_folded_string,
};
use crate::compiler_frontend::ast::module_ast::scope_context::FileValueResolutionServices;
use crate::compiler_frontend::ast::module_ast::scope_context::{ScopeContext, Stage0FileReference};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::tir::ConstructionOutput;
use crate::compiler_frontend::ast::templates::tir::public_const_rebuild::rebuild_const_template_reference;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity, intern_canonical_builtin,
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
    FileSnapshot, PreparedFileReferenceClass, ResolvedFileMember, ResolvedFileReference,
    ResolvedFileReferenceFailure, ResolvedFileReferenceOutcome, ResourceSourceId,
};
use crate::compiler_frontend::paths::file_selection::{FileSelection, FileView, FileViewSet};
use crate::compiler_frontend::paths::generated_link::{GeneratedLinkSite, generated_link_target};
use crate::compiler_frontend::paths::module_resources::{ModuleResourceTable, ResourceId};
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOriginId, StableResourceOwnerId,
};
use crate::compiler_frontend::source::{SourceDatabase, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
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
) -> Option<Stage0FileReference<'_>> {
    context
        .shared
        .file_value_resolution
        .as_ref()?
        .stage0_resolution_facts
        .as_ref()?
        .lookup(context.shared.declaring_file_id, path)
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

/// The prepared content of one selected file.
#[derive(Clone, Copy)]
pub(crate) enum FileContentSource<'a> {
    Declaration(&'a Declaration),
    Frozen(&'a PublicFoldedValue),
}

/// The content a direct `::Content` path supplies to receiver prescan.
pub(crate) fn file_content_source<'a>(
    context: &'a ScopeContext,
    path: PathSyntaxId,
    paths: &PathInternerFork,
    strings: &mut StringTable,
) -> Result<Option<FileContentSource<'a>>, InfrastructureFailure> {
    let Some(reference) = file_value_reference(context, path) else {
        return Ok(None);
    };
    if reference.class()
        != PreparedFileReferenceClass::File(FileSelection::Direct(FileView::Content))
    {
        return Ok(None);
    }
    match reference {
        Stage0FileReference::Ordinary {
            reference,
            source_files,
        } => reference
            .outcome
            .content()
            .next()
            .map(|source| ordinary_content(context, *source, source_files, paths, strings))
            .transpose(),
        Stage0FileReference::Frozen(reference) => Ok(reference
            .outcome
            .content()
            .next()
            .map(FileContentSource::Frozen)),
    }
}

fn ordinary_content<'a>(
    context: &'a ScopeContext,
    source: SourceId,
    source_files: &SourceDatabase,
    paths: &PathInternerFork,
    strings: &mut StringTable,
) -> Result<FileContentSource<'a>, InfrastructureFailure> {
    let logical_path = source_files
        .get(source)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "content file reference target was absent from the source identity table",
            )
        })?
        .logical_path;
    content_declaration(context, logical_path, paths, strings).map(FileContentSource::Declaration)
}

/// One selected file with its content lane already resolved.
struct SelectedFile<'a> {
    path: &'a PortableResourcePath,
    scoped_owner: Option<&'a StableResourceOwnerId>,
    resource: Option<ResourceSourceId>,
    content: Option<FileContentSource<'a>>,
    snapshot: Option<&'a FileSnapshot>,
}

enum FileValueTarget<'a> {
    SiteRoot,
    GeneratedLink,
    File(FileSelection, SelectedFile<'a>),
    Collection(FileSelection, Vec<SelectedFile<'a>>),
}

/// Read one settled reference or report the failure Stage 0 retained for it.
fn file_value_target<'a, Content>(
    reference: &'a ResolvedFileReference<Content>,
    span: Option<SourceSpan>,
    mut content: impl FnMut(&'a Content) -> Result<FileContentSource<'a>, InfrastructureFailure>,
) -> Result<FileValueTarget<'a>, ExpressionParseError> {
    let mut selected = |member: &'a ResolvedFileMember<Content>| {
        Ok::<_, InfrastructureFailure>(SelectedFile {
            path: &member.owner_relative_path,
            scoped_owner: member.scoped_owner.as_deref(),
            resource: member.resource,
            content: member.content.as_ref().map(&mut content).transpose()?,
            snapshot: member.snapshot.as_ref(),
        })
    };
    match (reference.class, &reference.outcome) {
        (PreparedFileReferenceClass::Extensionless, _) => {
            Err(invalid_expression(InvalidExpressionReason::ExtensionlessFileValue, span).into())
        }
        (_, ResolvedFileReferenceOutcome::Diagnostic(failure)) => {
            Err(file_reference_failure_draft(*failure).into())
        }
        (PreparedFileReferenceClass::SiteRoot, ResolvedFileReferenceOutcome::NoPhysicalTarget) => {
            Ok(FileValueTarget::SiteRoot)
        }
        (
            PreparedFileReferenceClass::GeneratedLink,
            ResolvedFileReferenceOutcome::NoPhysicalTarget,
        ) => Ok(FileValueTarget::GeneratedLink),
        (
            PreparedFileReferenceClass::File(selection),
            ResolvedFileReferenceOutcome::Files(members),
        ) if let [member] = members.as_slice() => {
            Ok(FileValueTarget::File(selection, selected(member)?))
        }
        (
            PreparedFileReferenceClass::Files(selection),
            ResolvedFileReferenceOutcome::Files(members),
        ) => Ok(FileValueTarget::Collection(
            selection,
            members.iter().map(selected).collect::<Result<_, _>>()?,
        )),
        _ => Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "file reference class does not match its settled Stage 0 outcome",
        )
        .into()),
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
    let reference = file_value_reference(context, path_syntax).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "value-position file path had no matching Stage 0 resolved-reference row",
        )
    })?;
    let target = match reference {
        Stage0FileReference::Ordinary {
            reference,
            source_files,
        } => file_value_target(reference, span, |source| {
            ordinary_content(context, *source, source_files, path_fork, string_table)
        })?,
        Stage0FileReference::Frozen(reference) => file_value_target(reference, span, |value| {
            Ok(FileContentSource::Frozen(value))
        })?,
    };
    let (selection, files, is_collection) = match target {
        FileValueTarget::SiteRoot => {
            return structural_string(
                expression_builder,
                const_values,
                vec![ConstStringPiece::SiteRoot(0)],
                span,
                value_mode,
            );
        }
        FileValueTarget::GeneratedLink => {
            let link = authored_generated_link(path_syntax, token_stream, services)?;
            let Some(key) = link.key else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "a computed generated link reached file-value resolution",
                )
                .into());
            };
            let target = generated_link_target(&link.family, &key);
            return structural_string(
                expression_builder,
                const_values,
                vec![ConstStringPiece::GeneratedLink(
                    string_table.get_or_intern(target),
                    0,
                )],
                span,
                value_mode,
            );
        }
        FileValueTarget::File(FileSelection::Direct(FileView::Content), file)
            if let Some(source) = file.content =>
        {
            let use_site = StoredTemplateUse::at_reference(token_stream, stored_template_use);
            return file_content_expression(
                source,
                false,
                use_site,
                context,
                &services.module_resources,
                types,
                expression_builder,
                const_values,
                value_mode,
                string_table,
                path_fork,
                span,
            );
        }
        FileValueTarget::File(selection, file) => (selection, vec![file], false),
        FileValueTarget::Collection(selection, files) => (selection, files, true),
    };

    let mut facts = Vec::with_capacity(files.len());
    for file in files {
        // A record field or collection element stores content, so it takes the rules of any other
        // stored value.
        let content = match file.content {
            Some(source) => {
                let content = file_content_expression(
                    source,
                    true,
                    StoredTemplateUse::ORDINARY,
                    context,
                    &services.module_resources,
                    types,
                    expression_builder,
                    const_values,
                    value_mode,
                    string_table,
                    path_fork,
                    span,
                )?;
                Some(resolve_const_expression_content(
                    content.id(),
                    expression_builder,
                    const_values,
                    types,
                    context,
                    string_table,
                )?)
            }
            None => None,
        };
        let url = if selection.views().contains(FileView::Url) {
            let owner = match file.scoped_owner {
                Some(owner) => owner.clone(),
                None => StableResourceOwnerId::Module(services.module_origin.clone().ok_or_else(
                    || {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "resource file value reached AST without a stable module origin",
                        )
                    },
                )?),
            };
            let origin = StableResourceOriginId::new(owner, file.path.clone());
            let mut resources = services.module_resources.borrow_mut();
            Some(match file.resource {
                Some(source) => resources.intern_origin_with_source(origin, source, span),
                None => resources.intern_origin(origin, span),
            })
        } else {
            None
        };
        facts.push(FileFacts {
            path: file.path,
            url,
            content,
            snapshot: file.snapshot,
        });
    }

    let (value, type_id) = publish_files(
        &facts,
        selection,
        is_collection,
        types,
        const_values,
        string_table,
        span,
    )?;
    Ok(expression_builder.append_expression(
        ExpressionOp::Constant(value),
        span,
        type_id,
        *value_mode,
    )?)
}

/// Whether a parenthesised key follows this path token.
pub(crate) fn generated_link_has_computed_key(
    token_stream: &AstCursor,
    path_syntax: PathSyntaxId,
) -> Result<bool, InfrastructureFailure> {
    Ok(token_stream
        .path_syntax_table()?
        .generated_link(path_syntax)
        .is_some_and(|link| link.key.is_none()))
}

/// Read the link at the cursor's path token with its family bound to the site root.
pub(crate) fn authored_generated_link(
    path_syntax: PathSyntaxId,
    token_stream: &AstCursor,
    services: &FileValueResolutionServices,
) -> Result<GeneratedLinkSite, ExpressionParseError> {
    let table = token_stream.path_syntax_table()?;
    let syntax = table.generated_link(path_syntax).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "a generated link reached AST without its authored key",
        )
    })?;
    Ok(services.generated_link(
        syntax.from_site_root,
        &syntax.family,
        syntax.key.as_deref().map(str::to_owned),
        Some(token_stream.current_span()),
    )?)
}

/// Lower prepared content to the expression an ordinary reference to it would produce.
#[allow(
    clippy::too_many_arguments,
    reason = "content lowering borrows the parser's semantic stores"
)]
fn file_content_expression(
    source: FileContentSource<'_>,
    is_stored: bool,
    use_site: StoredTemplateUse,
    context: &ScopeContext,
    resources: &RefCell<ModuleResourceTable>,
    types: &mut TypeEnvironment,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    value_mode: &ValueMode,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    span: Option<SourceSpan>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let (template, folded) = match source {
        FileContentSource::Declaration(declaration) => {
            let use_site = if is_stored {
                // The owner needs the settled value, so only the storage rule depends on the
                // receiving context.
                let escape = const_values
                    .value_for_path(&declaration.id)
                    .and_then(|value| const_values.stored_template_escape(value, false));
                use_site.validate(escape, span, || Ok(escape))?;
                StoredTemplateUse::CONSTANT_COMPOSITION
            } else {
                use_site
            };
            return reference_expression_from_declaration(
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
            );
        }
        FileContentSource::Frozen(PublicFoldedValue::String(value)) => {
            let value = materialize_owned_folded_string(value, string_table, |origin| {
                Ok(resources.borrow_mut().intern_origin(origin.clone(), span))
            })?;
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
        FileContentSource::Frozen(PublicFoldedValue::ConstTemplate { template, folded }) => {
            (template, folded)
        }
        FileContentSource::Frozen(_) => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "frozen content row carried a non-String value",
            )
            .into());
        }
    };
    let mut materialiser = FrozenContentMaterialiser {
        types,
        resources,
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
    Ok(expression_builder.template(template, *value_mode)?)
}

/// The complete facts of one selected file, ready to become constant rows.
struct FileFacts<'a> {
    path: &'a PortableResourcePath,
    url: Option<ResourceId>,
    content: Option<ConstValueId>,
    snapshot: Option<&'a FileSnapshot>,
}

/// The structural types one file value is built from.
struct FileValueTypes {
    bytes: TypeId,
    optional_string: TypeId,
    optional_bytes: TypeId,
}

/// Insert one file value, or a collection of them, as one budgeted publication.
///
/// Staging charges each row before it is allocated and leaves the store unchanged when a limit
/// refuses the value.
fn publish_files(
    files: &[FileFacts<'_>],
    selection: FileSelection,
    is_collection: bool,
    types: &mut TypeEnvironment,
    const_values: &mut ConstValueStore,
    strings: &mut StringTable,
    span: Option<SourceSpan>,
) -> Result<(ConstValueId, TypeId), ExpressionParseError> {
    let bytes = types.intern_collection(builtin_type_ids::fixed_scalar(FixedScalar::Byte), None);
    let value_types = FileValueTypes {
        bytes,
        optional_string: types.intern_option(builtin_type_ids::STRING),
        optional_bytes: types.intern_option(bytes),
    };
    let file_type = match selection {
        FileSelection::Direct(FileView::Bytes) => value_types.bytes,
        FileSelection::Direct(_) => builtin_type_ids::STRING,
        FileSelection::Record(_) => builtin_record_type(CanonicalBuiltinType::File, types)?,
    };
    let type_id = if is_collection {
        types.intern_collection(file_type, None)
    } else {
        file_type
    };
    let (_, work) = standalone_template_budget(const_values, span);
    let mut budget = EagerOrderedPublication::new(&work, span);
    let value = const_values
        .stage_values_with_budget(&mut budget, |candidate, budget| {
            let mut rows = FileRows {
                candidate,
                budget,
                strings,
                types,
                value_types: &value_types,
                span,
            };
            if !is_collection && let [file] = files {
                return rows.file(file, selection).map(Some);
            }
            rows.budget.reserve_default_slots(files.len())?;
            let mut items = Vec::with_capacity(files.len());
            for file in files {
                items.push(rows.file(file, selection)?);
            }
            rows.insert(
                type_id,
                ConstValueKind::Composite,
                ConstValuePayload::Collection(items),
            )
            .map(Some)
        })
        .map_err(ConstValueStoreError::from)?
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "file value has no staged root",
            )
        })?;
    budget.commit();
    Ok((value, type_id))
}

fn builtin_record_type(
    builtin: CanonicalBuiltinType,
    types: &TypeEnvironment,
) -> Result<TypeId, InfrastructureFailure> {
    types
        .type_id_for_canonical_identity(&CanonicalTypeIdentity::Builtin(builtin))
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "the predefined File type was not registered before file-value resolution",
            )
        })
}

struct FileRows<'a, 'store> {
    candidate: &'a mut ConstValueCandidate<'store>,
    budget: &'a mut EagerOrderedPublication,
    strings: &'a mut StringTable,
    types: &'a TypeEnvironment,
    value_types: &'a FileValueTypes,
    span: Option<SourceSpan>,
}

impl FileRows<'_, '_> {
    fn insert(
        &mut self,
        type_id: TypeId,
        value_kind: ConstValueKind,
        payload: ConstValuePayload,
    ) -> Result<ConstValueId, TemplateError> {
        // A collection charges its row and edges before it allocates its members.
        match &payload {
            ConstValuePayload::Collection(_) => {}
            ConstValuePayload::Record(fields) => self.budget.reserve_default_slots(fields.len())?,
            ConstValuePayload::OptionSome(_) => self.budget.reserve_default_slots(1)?,
            _ => self.budget.reserve_default_slots(0)?,
        }
        self.candidate.reserve_staged_row(self.budget)?;
        let metadata = ConstValueMetadata {
            value_kind,
            ..ConstValueMetadata::resolved(type_id, self.span, ValueMode::ImmutableOwned)
        };
        Ok(self.candidate.insert_value(metadata, payload)?)
    }

    fn text(&mut self, text: &str) -> Result<ConstValueId, TemplateError> {
        // Charge first, so text over the budget never enters the string table.
        self.budget.charge_scratch(text.len())?;
        let text = ConstStringValue::Text(self.strings.intern(text));
        self.insert(
            builtin_type_ids::STRING,
            ConstValueKind::Literal,
            ConstValuePayload::String(text),
        )
    }

    fn bytes(&mut self, bytes: &[u8]) -> Result<ConstValueId, TemplateError> {
        self.budget.reserve_default_slots(bytes.len())?;
        self.budget
            .charge_scratch(std::mem::size_of_val(bytes) * std::mem::size_of::<ConstValueId>())?;
        // A scalar has no allocation identity, so equal bytes can share one row.
        let mut rows = [None; 256];
        let mut items = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            let row = match rows[usize::from(byte)] {
                Some(row) => row,
                None => {
                    let value = FixedScalarValue::unsigned(FixedScalar::Byte, u64::from(byte))
                        .expect("every octet is a Byte value");
                    let row = self.insert(
                        builtin_type_ids::fixed_scalar(FixedScalar::Byte),
                        ConstValueKind::Literal,
                        ConstValuePayload::FixedScalar(value),
                    )?;
                    rows[usize::from(byte)] = Some(row);
                    row
                }
            };
            items.push(row);
        }
        self.insert(
            self.value_types.bytes,
            ConstValueKind::Composite,
            ConstValuePayload::Collection(items),
        )
    }

    fn file(
        &mut self,
        facts: &FileFacts<'_>,
        selection: FileSelection,
    ) -> Result<ConstValueId, TemplateError> {
        match selection {
            FileSelection::Direct(view) => self.view(facts, view),
            FileSelection::Record(views) => self.record(facts, views),
        }
    }

    fn view(
        &mut self,
        facts: &FileFacts<'_>,
        view: FileView,
    ) -> Result<ConstValueId, TemplateError> {
        let missing = || {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "file reference retained no facts for {}",
                    view.selector_name()
                ),
            )
        };
        match view {
            FileView::Url => {
                let resource = facts.url.ok_or_else(missing)?;
                let value = ConstStringValue::Pieces(vec![ConstStringPiece::Resource(resource, 0)]);
                self.budget.retain_text_value(
                    &value,
                    self.strings,
                    &SyntheticInterfaceProvenance::empty(),
                )?;
                self.insert(
                    builtin_type_ids::STRING,
                    ConstValueKind::Literal,
                    ConstValuePayload::String(value),
                )
            }
            FileView::Content => Ok(facts.content.ok_or_else(missing)?),
            FileView::Utf8 => {
                let text = facts
                    .snapshot
                    .and_then(FileSnapshot::text)
                    .ok_or_else(missing)?;
                self.text(text)
            }
            FileView::Bytes => self.bytes(facts.snapshot.ok_or_else(missing)?.as_bytes()),
        }
    }

    fn record(
        &mut self,
        facts: &FileFacts<'_>,
        views: FileViewSet,
    ) -> Result<ConstValueId, TemplateError> {
        let (stem, extension) = facts.path.stem_and_extension();
        let metadata = [facts.path.file_name(), stem, extension, facts.path.as_str()];
        let mut metadata_values = Vec::with_capacity(metadata.len());
        for text in metadata {
            metadata_values.push(self.text(text)?);
        }
        let mut values = vec![self.fields(CanonicalBuiltinType::FileMetadata, metadata_values)?];
        for view in FileView::ALL {
            let option = if view == FileView::Bytes {
                self.value_types.optional_bytes
            } else {
                self.value_types.optional_string
            };
            let (kind, payload) = if views.contains(view) {
                let value = self.view(facts, view)?;
                (
                    ConstValueKind::Composite,
                    ConstValuePayload::OptionSome(value),
                )
            } else {
                (ConstValueKind::Literal, ConstValuePayload::OptionNone)
            };
            values.push(self.insert(option, kind, payload)?);
        }
        self.fields(CanonicalBuiltinType::File, values)
    }

    /// Pair values with a predefined type's fields in declaration order.
    fn fields(
        &mut self,
        builtin: CanonicalBuiltinType,
        values: Vec<ConstValueId>,
    ) -> Result<ConstValueId, TemplateError> {
        let type_id = builtin_record_type(builtin, self.types)?;
        let fields = self
            .types
            .fields_for(type_id)
            .filter(|fields| fields.len() == values.len())
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "the predefined File type disagrees with its value layout",
                )
            })?
            .iter()
            .zip(values)
            .map(|(field, value)| ConstValueField {
                name: field.name,
                value,
            })
            .collect();
        self.insert(
            type_id,
            ConstValueKind::Composite,
            ConstValuePayload::Record(fields),
        )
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
