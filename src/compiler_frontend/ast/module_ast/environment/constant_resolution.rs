//! AST constant semantic resolution.
//!
//! WHAT: owns [`ConstantResolutionSession`], the session that parses and folds top-level
//! constant initializers for one Stage 3 declaration walk in header dependency order.
//! WHY: headers are already sorted by the dependency stage, so a walk reads one unchanging view
//! of the module. Building that view once means a module with many constants prepares its side
//! tables, source-file scopes and compatibility cache a fixed number of times instead of once
//! per constant. A module with constant-dependent aliases runs a bounded prefix walk before user
//! traits resolve and then the full walk, so it owns one session per walk rather than one per
//! module.
//! MUST NOT: rebuild dependency visibility, or hold the declaration table across a constant. The
//! environment builder commits each resolved constant into the table in place, which requires
//! sole ownership between calls.
//!
//! Body-local `#` constants are unrelated to this session. They stay on the normal lexical
//! `ScopeContext` built during body emission.

use super::config_resolution::resolve_config_declaration;
use crate::compiler_frontend::ast::ast_nodes::ChoiceVariant;
use crate::compiler_frontend::ast::ast_nodes::{Declaration, DeclarationValue};
use crate::compiler_frontend::ast::const_eval::{
    ConstantFoldError, ConstantFoldOutcome, FoldServices, constant_fold_initializer,
};
use crate::compiler_frontend::ast::const_values::binding::{
    bound_constant_initializer, resolve_const_expression_content,
};
use crate::compiler_frontend::ast::const_values::const_execution::{
    ConstBodyPreparationError, ConstBodyReferenceScope, ConstExecutionServices,
    ConstFunctionExecutable, execute_const_value_block, is_const_value_block,
    prepare_const_value_block,
};
use crate::compiler_frontend::ast::const_values::required_calls::{
    has_deferred_required_call, required_const_dependencies,
};
use crate::compiler_frontend::ast::const_values::resolver::classify_template_from_effective_tir;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringValue, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::eval_expression::{
    ExpressionTypingError, complete_required_const_calls,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, OccurrenceFacts,
};
use crate::compiler_frontend::ast::module_ast::environment::{
    ResolvedConstantSet, TopLevelDeclarationTable,
};
use crate::compiler_frontend::ast::module_ast::scope_context::{
    ConstFunctionExecutables, ContextKind, EarlyConstFunctionSignatures,
    FileValueResolutionServices, ReceiverMethodCatalog, ScopeContext,
};
use crate::compiler_frontend::ast::statements::declarations::{
    DeclarationLowering, DeclarationLoweringTables, resolve_declaration_syntax,
};
use crate::compiler_frontend::ast::templates::template::{TemplateConstValueKind, TemplateType};
use crate::compiler_frontend::ast::templates::template_folding::TemplateEmission;
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrStore, TemplatePreparationOutcome, TemplateTirPhase, TirView, fold_prepared_template,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::type_resolution::ResolvedTypeAlias;
use crate::compiler_frontend::build_config::{
    BuildInputName, ConfigResolutionServices, ResolvedBuildConfigMap,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, templates,
};
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, DiagnosticBag,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::RequiredDependency;
use crate::compiler_frontend::headers::binding_environment::FileVisibility;
use crate::compiler_frontend::headers::module_symbols::GenericDeclarationKind;
use crate::compiler_frontend::headers::parse_file_headers::{Header, HeaderKind};
use crate::compiler_frontend::headers::{SourceTokenOwners, SyntheticContentPayload};
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::type_coercion::compatibility::TypeCompatibilityCache;
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// The module view every constant in the pass reads.
///
/// WHY: separating this from the per-constant call keeps the session constructor honest about
/// what is genuinely module-wide, and keeps `resolve_constant_header` down to the state that
/// really does change between constants.
pub(crate) struct ConstantResolutionSessionInput {
    pub generic_declarations_by_path: Rc<FxHashMap<PathId, GenericDeclarationKind>>,
    pub nominal_type_ids_by_path: Rc<FxHashMap<PathId, TypeId>>,
    pub trait_environment: Rc<TraitEnvironment>,
    pub external_package_registry: Arc<ExternalPackageRegistry>,
    pub style_directives: StyleDirectiveRegistry,
    /// Compiler-owned config resolution services for grouped-project fields.
    pub config_resolution: Option<Rc<ConfigResolutionServices>>,
    /// Immutable project/package source `$config` values for source-header materialization.
    pub build_config_values: Arc<ResolvedBuildConfigMap>,
    /// Names of source `$config` contracts declared by this module.
    pub source_build_config_contract_names: Arc<FxHashSet<BuildInputName>>,
    pub template_ir_store: Rc<RefCell<TemplateIrStore>>,
    /// Stage 0 file-reference outcomes and module-local structural resource identity.
    pub file_value_resolution: Option<Rc<FileValueResolutionServices>>,
    /// One canonical token owner per source, used for bounded adapters.
    pub source_token_owners: SourceTokenOwners,
    pub template_const_loop_iteration_limit: usize,
    /// Whether any const function was declared in this module.
    pub has_const_functions: bool,
    /// Prepared const executables available to this constant's initializer parse.
    pub const_function_executables: ConstFunctionExecutables,
    /// Const callable rows prepared before this constant's initializer parses.
    pub early_const_function_signatures: EarlyConstFunctionSignatures,
}

/// State that changes between constants, supplied by the environment builder per call.
///
/// WHY: the Stage 3 walk publishes aliases and constructor scaffolds between constants, so the
/// session must not retain handles to those tables. Holding one would both go stale and force
/// the builder's next `Rc::make_mut` to clone the whole table.
pub(crate) struct ConstantHeaderInput<'a> {
    pub schedule_const_calls: bool,
    pub directive_resume: Option<Box<crate::compiler_frontend::ast::directive_wait::DirectiveWait>>,
    /// Current declaration table. The builder commits each resolved constant to it, so the
    /// session takes a fresh handle per constant rather than retaining one.
    pub top_level_declarations: Rc<TopLevelDeclarationTable>,
    /// Paths of the constants resolved so far, shared rather than copied into the scope frame.
    pub resolved_constants: Rc<ResolvedConstantSet>,
    pub resolved_type_aliases: Rc<FxHashMap<PathId, ResolvedTypeAlias>>,
    pub resolved_struct_fields_by_path: Rc<FxHashMap<PathId, Vec<Declaration>>>,
    pub choice_variant_shells_by_path: Rc<FxHashMap<PathId, Vec<ChoiceVariant>>>,
    pub receiver_methods: Option<Rc<ReceiverMethodCatalog>>,
    pub file_visibility: &'a Arc<FileVisibility>,
    /// Canonical logical source path for this header's owning prepared file.
    ///
    /// Synthetic Markdown content headers have a declaration path below this source (`content`);
    /// callers therefore supply the prepared source identity rather than deriving it from the
    /// declaration path.
    pub source_file_scope: PathId,
    pub type_environment: &'a mut TypeEnvironment,
    pub expression_builder: &'a mut AstExpressionBuilder,
    pub const_values: &'a mut ConstValueStore,
    pub warnings: &'a mut DiagnosticBag,
    pub path_fork: &'a mut PathInternerFork,
}

/// The declaring-module tables one constant header scope reads.
struct ConstantHeaderScopeInput<'a> {
    constant_name: Option<StringId>,
    constant_declaration_span: Option<SourceSpan>,
    top_level_declarations: Rc<TopLevelDeclarationTable>,
    resolved_constants: Rc<ResolvedConstantSet>,
    resolved_type_aliases: Rc<FxHashMap<PathId, ResolvedTypeAlias>>,
    resolved_struct_fields_by_path: Rc<FxHashMap<PathId, Vec<Declaration>>>,
    choice_variant_shells_by_path: Rc<FxHashMap<PathId, Vec<ChoiceVariant>>>,
    receiver_methods: Option<Rc<ReceiverMethodCatalog>>,
    file_visibility: &'a Arc<FileVisibility>,
    source_file_scope: PathId,
}

/// The scheduler owns a typed initializer until its resolved callees can execute.
pub(crate) enum ResolvedConstantHeader {
    Ready(Declaration),
    Pending {
        declaration: PendingConstantHeader,
        dependencies: Vec<RequiredDependency>,
    },
}

/// The declaration scheduler owns the executable between validation and its single evaluation.
pub(crate) struct PendingConstantHeader {
    declaration: Declaration,
    operation: ConstantInitializerOperation,
}

enum ConstantInitializerOperation {
    AlreadyResolved,
    CompleteRequiredCalls,
    ExecuteBlock(ConstFunctionExecutable),
}

/// One session for a single dependency-ordered Stage 3 declaration walk.
pub(crate) struct ConstantResolutionSession {
    module_view: ConstantResolutionSessionInput,

    /// One compatibility cache for the whole pass.
    ///
    /// The cache is keyed purely on canonical `TypeId` pairs and the pass only ever adds new
    /// types to the module `TypeEnvironment`, so entries stay valid until the session is dropped.
    compatibility_cache: TypeCompatibilityCache,
}

impl ConstantResolutionSession {
    pub(crate) fn new(module_view: ConstantResolutionSessionInput) -> Self {
        Self {
            module_view,
            compatibility_cache: TypeCompatibilityCache::new(),
        }
    }

    /// Parse and fold one constant header initializer.
    ///
    /// A pending declaration retains its typed initializer. The scheduler supplies it again
    /// once its callees are ready, so config resolution and constant publication occur once.
    pub(crate) fn resolve_constant_header(
        &mut self,
        header: &Header,
        input: ConstantHeaderInput<'_>,
        pending: Option<PendingConstantHeader>,
        string_table: &mut StringTable,
    ) -> Result<ResolvedConstantHeader, ExpressionParseError> {
        let ConstantHeaderInput {
            schedule_const_calls,
            directive_resume,
            top_level_declarations,
            resolved_constants,
            resolved_type_aliases,
            resolved_struct_fields_by_path,
            choice_variant_shells_by_path,
            receiver_methods,
            file_visibility,
            source_file_scope,
            type_environment,
            expression_builder,
            const_values,
            warnings,
            path_fork,
        } = input;

        let constant_name = path_fork.component(header.declaration_path);
        let constant_declaration_span = match &header.kind {
            HeaderKind::Constant { declaration, .. } => declaration.span,
            _ => header.name_span,
        };
        let mut scope_context = self.constant_header_scope(
            header,
            ConstantHeaderScopeInput {
                constant_name,
                constant_declaration_span,
                top_level_declarations,
                resolved_constants,
                resolved_type_aliases,
                resolved_struct_fields_by_path,
                choice_variant_shells_by_path,
                receiver_methods,
                file_visibility,
                source_file_scope,
            },
        );
        if let Some(wait) = directive_resume {
            scope_context.resume_directive(*wait)?;
        }

        let mut type_interner =
            AstTypeInterner::new(type_environment, &mut self.compatibility_cache);
        // Mandatory defaults finish while typing the initializer. Only then may
        // either declaration path execute the enclosing expression's arguments.
        if schedule_const_calls {
            scope_context.schedule_declaration_calls();
        } else if scope_context.has_const_functions() {
            scope_context.retain_declaration_calls();
        }
        let (mut declaration, operation) = if let Some(pending) = pending {
            (pending.declaration, pending.operation)
        } else {
            let declaration = match Self::parse_initializer(
                &self.module_view,
                header,
                &mut scope_context,
                &mut type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            ) {
                Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                    for warning in scope_context.take_emitted_warnings() {
                        warnings.push(warning);
                    }
                    wait.scope = Some(scope_context.suspend());
                    return Err(ExpressionParseError::DirectiveOperand(wait));
                }
                result => result?,
            };
            let mut block = None;
            let mut operation = ConstantInitializerOperation::AlreadyResolved;
            if let Some(initializer) = declaration.value.initializer() {
                if is_const_value_block(expression_builder.view(initializer)?.operation()) {
                    let prepared = prepare_const_value_block(
                        initializer,
                        declaration.type_id,
                        expression_builder,
                        ConstBodyReferenceScope {
                            scope: &scope_context,
                            path_fork,
                            constants: const_values,
                        },
                    )
                    .map_err(|error| -> ExpressionParseError {
                        match error {
                        ConstBodyPreparationError::Unsupported(rejection) => {
                            choices_control_flow::compile_time_evaluation_error(
                                CompileTimeEvaluationErrorReason::ConstantInitializerNotFoldable,
                                path_fork.component(declaration.id),
                                rejection.span.or(header.name_span),
                            )
                            .into()
                        }
                        ConstBodyPreparationError::Diagnostic(diagnostic) => diagnostic.into(),
                        ConstBodyPreparationError::Infrastructure(error) => error.into(),
                    }
                    })?;
                    block = Some(prepared);
                }
                if schedule_const_calls {
                    let dependencies = if let Some(block) = &mut block {
                        std::mem::take(&mut block.pending_dependencies)
                    } else {
                        required_const_dependencies(
                            initializer,
                            expression_builder,
                            &scope_context,
                            path_fork,
                        )?
                    };
                    if !dependencies.is_empty() {
                        for warning in scope_context.take_emitted_warnings() {
                            warnings.push(warning);
                        }
                        return Ok(ResolvedConstantHeader::Pending {
                            declaration: PendingConstantHeader {
                                declaration,
                                operation: match block {
                                    Some(block) => {
                                        ConstantInitializerOperation::ExecuteBlock(block)
                                    }
                                    None => ConstantInitializerOperation::CompleteRequiredCalls,
                                },
                            },
                            dependencies,
                        });
                    }
                    if block.is_none()
                        && has_deferred_required_call(
                            initializer,
                            expression_builder,
                            &scope_context,
                        )?
                    {
                        operation = ConstantInitializerOperation::CompleteRequiredCalls;
                    }
                } else if block.is_none()
                    && has_deferred_required_call(initializer, expression_builder, &scope_context)?
                {
                    operation = ConstantInitializerOperation::CompleteRequiredCalls;
                }
            }
            if let Some(block) = block {
                operation = ConstantInitializerOperation::ExecuteBlock(block);
            }
            (declaration, operation)
        };
        match operation {
            ConstantInitializerOperation::ExecuteBlock(block) => {
                let initializer = declaration.value.initializer().ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Prepared constant value block lost its typed initializer.",
                    )
                })?;
                let registry = scope_context.const_function_executables();
                let executables = registry.as_ref().map(|registry| registry.borrow());
                let empty = FxHashMap::default();
                let root = execute_const_value_block(
                    ConstExecutionServices {
                        builder: expression_builder,
                        constants: const_values,
                        executables: executables.as_deref().unwrap_or(&empty),
                        scope: &scope_context,
                        string_table,
                        types: type_interner.environment(),
                        path_fork,
                    },
                    &block,
                    initializer,
                )
                .map_err(ExpressionTypingError::from)?;
                declaration.value = DeclarationValue::Initializer(root);
            }
            ConstantInitializerOperation::CompleteRequiredCalls => {
                let initializer = declaration.value.initializer().ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Pending constant header lost its typed initializer.",
                    )
                })?;
                let root = complete_required_const_calls(
                    &scope_context,
                    expression_builder.own(initializer),
                    type_interner.environment(),
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                )?;
                declaration.value = DeclarationValue::Initializer(root.id());
            }
            ConstantInitializerOperation::AlreadyResolved => {}
        }

        // Top-level constant binding anchor is the header name token, not the initializer value
        // span left empty by synthetic content lowering.
        declaration.binding_span = header.name_span;
        if let Some(config_resolution) = &self.module_view.config_resolution {
            resolve_config_declaration(
                &mut declaration,
                &scope_context,
                &mut type_interner,
                expression_builder,
                const_values,
                config_resolution,
                string_table,
                path_fork,
            )?;
        }
        for warning in scope_context.take_emitted_warnings() {
            warnings.push(warning);
        }

        // After resolution, the initializer must be fully foldable at compile time.
        // Runtime expressions in constants are rejected here. Template payloads keep
        // their module-local reference, phase and overlay identity during classification.
        let initializer = declaration.value.initializer().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Constant header resolution completed without an initializer.",
            )
        })?;
        let mut initializer = expression_builder.view(initializer)?;
        declaration.type_id = initializer.value_type_id()?;
        declaration.value_mode = initializer.value_mode();
        let initializer_is_compile_time_constant = initializer
            .const_value_kind_with_template_classifier(const_values, &mut |template| {
                classify_template_from_effective_tir(
                    template,
                    &scope_context.template_ir_store,
                    expression_builder,
                    const_values,
                    Some(scope_context.external_package_registry.as_ref()),
                )
            })
            .map(|kind| kind.is_compile_time_value())
            .map_err(ExpressionParseError::from)?;
        if !initializer_is_compile_time_constant {
            let fold = constant_fold_initializer(
                initializer.id(),
                expression_builder,
                const_values,
                FoldServices::new(
                    string_table,
                    Some(&scope_context),
                    Some(scope_context.external_package_registry.as_ref()),
                ),
                type_interner.environment(),
                path_fork,
            );
            let folded = match fold {
                Ok(ConstantFoldOutcome::Folded(root)) => root,
                other => {
                    non_constant_initializer_fold_refusal(other)?;
                    return Err(choices_control_flow::compile_time_evaluation_error(
                        CompileTimeEvaluationErrorReason::ConstantInitializerNotFoldable,
                        path_fork.component(declaration.id),
                        header.name_span,
                    )
                    .into());
                }
            };
            initializer = expression_builder.view(folded)?;
        }
        let authored = initializer.id();
        let content = resolve_const_expression_content(
            authored,
            expression_builder,
            const_values,
            type_interner.environment(),
            &scope_context,
            string_table,
        )?;
        const_values.bind_module_constant(declaration.id, content)?;
        let bound = bound_constant_initializer(
            &declaration,
            authored,
            const_values,
            content,
            expression_builder,
        )?;
        declaration.value = DeclarationValue::Initializer(bound);

        increment_ast_counter(AstCounter::ConstantsResolved);

        Ok(ResolvedConstantHeader::Ready(declaration))
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "parsing borrows the module view and distinct mutable AST construction owners"
    )]
    fn parse_initializer(
        module_view: &ConstantResolutionSessionInput,
        header: &Header,
        scope_context: &mut ScopeContext,
        type_interner: &mut AstTypeInterner<'_>,
        expression_builder: &mut AstExpressionBuilder,
        const_values: &mut ConstValueStore,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
    ) -> Result<Declaration, ExpressionParseError> {
        let HeaderKind::Constant { declaration, .. } = &header.kind else {
            let error = InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Constant header resolver called for a non-constant header.",
            );
            return Err(error.into());
        };

        let file_owner = module_view.source_token_owners.get(&header.tokens.source());
        let file_tokens = file_owner.map(|owner| owner.tokens_ref());
        let payload = header.synthetic_content_payload;
        if matches!(payload, Some(SyntheticContentPayload::RenderedHtml(_))) && file_owner.is_some()
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "RenderedHtml synthetic content retained a canonical source token owner",
            )
            .into());
        }
        if file_tokens.is_none()
            && !matches!(payload, Some(SyntheticContentPayload::RenderedHtml(_)))
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "constant header has no canonical source token owner for its retained syntax",
            )
            .into());
        }

        let declaration = match payload {
            Some(SyntheticContentPayload::RenderedHtml(rendered_html)) => Declaration {
                id: header.declaration_path,
                type_syntax: None,
                type_id: builtin_type_ids::STRING,
                value_mode: ValueMode::ImmutableOwned,
                value: DeclarationValue::Initializer(
                    expression_builder
                        .string_slice(const_values, rendered_html, None, ValueMode::ImmutableOwned)?
                        .id(),
                ),
                binding_span: None,
                config_contract: declaration.config_contract,
            },
            Some(SyntheticContentPayload::MothTemplate { markdown_directive }) => {
                let owner = file_owner.ok_or_else(|| {
                    ExpressionParseError::from(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "MothTemplate synthetic content has no canonical source token owner",
                    ))
                })?;
                let directive_name = string_table.resolve(markdown_directive);
                if module_view.style_directives.find(directive_name).is_none() {
                    return Err(templates::invalid_template_directive(
                    Some(markdown_directive),
                    crate::compiler_frontend::compiler_messages::InvalidTemplateDirectiveReason::UnknownDirective,
                    None,
                )
                .into());
                }

                let mut donor_cursor = if let Some(sequence) = header.token_sequence {
                AstCursor::from_source_sequence(owner.tokens(), sequence)
            } else {
                AstCursor::from_source_tokens(owner.tokens(), header.tokens)
            }
            .map_err(|error| {
                ExpressionParseError::from(InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                    "MothTemplate synthetic body range is outside its canonical source owner: {error:?}"
                )))
            })?;
                let template_context = scope_context.new_template_parsing_context();
                let construction =
                crate::compiler_frontend::ast::templates::template::Template::new_moth_content_constant_with_type_interner(
                    &mut donor_cursor,
                    header.declaration_path,
                    &template_context,
                    type_interner,
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                    None,
                )
                .map_err(ExpressionParseError::from)?;
                let template = construction.template;
                let preparation = construction.preparation;
                let template_span = template.span;
                let template_kind = {
                    let store = template_context.template_ir_store.borrow();
                    store
                        .get_template(template.tir_reference.root)
                        .map(|template_ir| template_ir.kind.clone())
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::AstConstruction,
                                "Parsed template kind was missing from its module-local TIR store.",
                            )
                        })?
                };
                let value = if matches!(template_kind, TemplateType::String)
                    && !has_deferred_required_call(
                        template.tir_reference,
                        expression_builder,
                        &template_context,
                    )?
                    && matches!(preparation.outcome, TemplatePreparationOutcome::Foldable)
                    && !matches!(
                        preparation.facts.final_value_kind,
                        TemplateConstValueKind::WrapperTemplate
                    ) {
                    let reference = template.tir_reference;
                    let store = template_context.template_ir_store.borrow();
                    let view = TirView::with_minimum_phase(
                        &store,
                        reference.root,
                        reference.phase,
                        TemplateTirPhase::Composed,
                        reference.context,
                    )?;
                    let mut fold_context = template_context.new_tir_fold_context(
                        string_table,
                        expression_builder,
                        const_values,
                    );
                    fold_context.eager_ordered_types = Some(type_interner.environment());
                    let fold_result =
                        fold_prepared_template(&preparation, view, &mut fold_context)?;
                    if fold_result.refusal.is_some() {
                        // Structural text has no characters until the owning output boundary
                        // supplies them, so the template survives as a runtime value.
                        drop(fold_context);
                        expression_builder.template(template, ValueMode::ImmutableOwned)?
                    } else {
                        let empty = fold_context.string_table.intern("");
                        drop(fold_context);
                        let folded_expression = match fold_result.emission {
                            TemplateEmission::Output(value) => {
                                let value = const_values.insert_resolved(
                                    builtin_type_ids::STRING,
                                    ConstValuePayload::String(value),
                                    template_span,
                                )?;
                                expression_builder.constant(
                                    value,
                                    builtin_type_ids::STRING,
                                    template_span,
                                    ValueMode::ImmutableOwned,
                                )?
                            }
                            TemplateEmission::NoOutput => {
                                let value = const_values.insert_resolved(
                                    builtin_type_ids::STRING,
                                    ConstValuePayload::String(ConstStringValue::Text(empty)),
                                    template_span,
                                )?;
                                expression_builder.constant(
                                    value,
                                    builtin_type_ids::STRING,
                                    template_span,
                                    ValueMode::ImmutableOwned,
                                )?
                            }
                            TemplateEmission::Collection { .. } => {
                                return Err(InfrastructureFailure::internal(
                                    CompilerStage::AstConstruction,
                                    "Synthetic Text initializer produced ordered output.",
                                )
                                .into());
                            }
                        };
                        let mut input = expression_builder
                            .view_owned(folded_expression)?
                            .to_completed_input(expression_builder)?;
                        input.occurrence = Some(OccurrenceFacts {
                            provenance: fold_result.provenance,
                            diagnostic_spelling: None,
                        });
                        expression_builder.commit_replacement(input)?
                    }
                } else {
                    expression_builder.template(template, ValueMode::ImmutableOwned)?
                };
                Declaration {
                    id: header.declaration_path,
                    type_syntax: None,
                    type_id: expression_builder.view_owned(value)?.value_type_id()?,
                    value_mode: expression_builder.view_owned(value)?.value_mode(),
                    value: DeclarationValue::Initializer(value.id()),
                    binding_span: None,
                    config_contract: declaration.config_contract,
                }
            }
            None => {
                // Retain the canonical source owner for bounded initializer handoffs. This path never
                // reads parser facts from the cursor, so avoid materialising its initial token window
                // for every ordinary constant header.
                let body_cursor = file_owner
                .map(|owner| -> Result<AstCursor<'_>, ExpressionParseError> {
                    let tokens = owner.tokens_ref();
                    let full = tokens.full_range().map_err(|error| {
                        ExpressionParseError::from(InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                            "constant header source range could not be constructed: {error:?}"
                        )))
                    })?;
                    AstCursor::from_source_tokens_for_handoff(owner.tokens(), full).map_err(
                        |error| {
                            ExpressionParseError::from(InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                                "constant header source range is outside its source owner: {error:?}"
                            )))
                        },
                    )
                })
                .transpose()?;
                match resolve_declaration_syntax(
                    declaration,
                    header.declaration_path.to_owned(),
                    // The top-level constant's binding anchor is its header name token; the
                    // lowering path itself leaves the anchor empty for every `Ready` outcome.
                    header.name_span,
                    body_cursor.as_ref(),
                    scope_context,
                    type_interner,
                    expression_builder,
                    const_values,
                    DeclarationLoweringTables {
                        string_table,
                        path_fork,
                    },
                )? {
                    DeclarationLowering::Ready(declaration) => declaration,
                    // A constant header is parsed in `ContextKind::ConstantHeader`, so its
                    // declaration lowering never retains a pending numeric origin: compile-time
                    // constants fold at their own boundary and cannot return pending state.
                    DeclarationLowering::PendingNumeric(_) => {
                        return Err(ExpressionParseError::from(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "a numeric-dependent declaration outcome reached a constant header \
                             boundary, which cannot retain or complete it before the body root",
                        )));
                    }
                }
            }
        };

        Ok(declaration)
    }

    /// Build the scope one constant header is parsed in.
    ///
    /// Constant headers are parsed while the AST environment is still being assembled, so this
    /// scope carries explicit visibility and alias services instead of the completed
    /// `AstModuleLookups` package used by later body emission. Tables the environment builder
    /// still mutates arrive per call; the rest are shared handles prepared once by the session.
    fn constant_header_scope(
        &mut self,
        header: &Header,
        input: ConstantHeaderScopeInput<'_>,
    ) -> ScopeContext {
        let ConstantHeaderScopeInput {
            constant_name,
            constant_declaration_span,
            top_level_declarations,
            resolved_constants,
            resolved_type_aliases,
            resolved_struct_fields_by_path,
            choice_variant_shells_by_path,
            receiver_methods,
            file_visibility,
            source_file_scope,
        } = input;

        increment_ast_counter(AstCounter::ConstantResolutionContextsCreated);

        let module_view = &self.module_view;

        let mut context = ScopeContext::new(
            ContextKind::ConstantHeader,
            header.declaration_path.to_owned(),
            top_level_declarations,
            Arc::clone(&module_view.external_package_registry),
            0,
            Rc::clone(&module_view.template_ir_store),
        )
        .with_style_directives(&module_view.style_directives)
        .with_template_const_loop_iteration_limit(module_view.template_const_loop_iteration_limit)
        .with_constant_initializer_site(constant_name, constant_declaration_span)
        // Keep full module declarations for path identity, but gate every file-local lookup
        // through the header-built visibility package so namespace bindings and aliases behave
        // exactly like they do in function/entry body contexts.
        .with_file_visibility(Arc::clone(file_visibility))
        .with_early_const_function_signatures(Rc::clone(
            &module_view.early_const_function_signatures,
        ))
        .with_const_function_executables(Rc::clone(&module_view.const_function_executables))
        .with_has_const_functions(module_view.has_const_functions)
        .with_source_file_scope(source_file_scope)
        .with_declaring_file_id(header.tokens.source())
        .with_resolved_type_aliases(resolved_type_aliases)
        .with_resolved_module_constants(resolved_constants)
        .with_generic_declarations(Rc::clone(&module_view.generic_declarations_by_path))
        .with_resolved_struct_fields_by_path(resolved_struct_fields_by_path)
        .with_choice_variant_shells_by_path(choice_variant_shells_by_path)
        .with_nominal_type_ids_by_path(Rc::clone(&module_view.nominal_type_ids_by_path))
        .with_trait_environment(Rc::clone(&module_view.trait_environment));
        if let Some(receiver_methods) = receiver_methods {
            context = context.with_receiver_methods(receiver_methods);
        }
        if let Some(services) = &self.module_view.file_value_resolution {
            context = context.with_file_value_resolution(Rc::clone(services));
        }
        if !module_view.build_config_values.is_empty() {
            context = context
                .with_source_build_config_values(Arc::clone(&module_view.build_config_values));
        }
        context = context.with_source_build_config_contract_names(Arc::clone(
            &module_view.source_build_config_contract_names,
        ));
        if let Some(services) = &module_view.config_resolution {
            context = context.with_config_resolution(Rc::clone(services));
        }
        context
    }
}

/// Map the fold of a runtime constant initializer onto the header's error lanes.
///
/// A typed fold refusal keeps its precise diagnostic and a broken compiler invariant stays on
/// the infrastructure lane. A builder capacity diagnostic stays on the diagnostic lane so it
/// reaches the module build. `Ok(())` leaves the caller to report the ordinary
/// `ConstantInitializerNotFoldable` refusal, which also covers source fold diagnostics.
fn non_constant_initializer_fold_refusal(
    fold: Result<ConstantFoldOutcome, ConstantFoldError>,
) -> Result<(), ExpressionParseError> {
    match fold {
        Ok(ConstantFoldOutcome::Refused { reason, .. }) => {
            Err(ExpressionParseError::from(reason.into_draft()))
        }
        // A broken compiler invariant must not surface as a source refusal.
        Err(ConstantFoldError::Infrastructure(error)) => {
            Err(ExpressionParseError::Infrastructure(error))
        }
        // A builder capacity failure is not a source refusal: it must reach the module build.
        Err(
            ConstantFoldError::Diagnostic(diagnostic)
            | ConstantFoldError::NumericFailure(diagnostic),
        ) if diagnostic.code() == "MOTH-SYNTAX-0037" => {
            Err(ExpressionParseError::Diagnostic(diagnostic))
        }
        Err(ConstantFoldError::Budget(exhaustion)) => Err(ExpressionParseError::Diagnostic(
            exhaustion.into_diagnostic(),
        )),
        Ok(_)
        | Err(ConstantFoldError::Diagnostic(_))
        | Err(ConstantFoldError::NumericFailure(_)) => Ok(()),
    }
}

#[cfg(test)]
#[path = "constant_resolution_tests.rs"]
mod constant_resolution_tests;
