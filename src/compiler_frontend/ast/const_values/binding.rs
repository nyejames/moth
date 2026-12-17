//! Binds authored constant initializers to their content in the constant store.
//!
//! WHAT: projects template-valued constant initializers through their exact TIR view, ingests the
//! result as constant content, and chooses the initializer declarations keep after binding.
//! WHY: header-time module constants and parse-time body-local constants bind here. Constant
//! content is owned by the constant store, so this binding must not depend on AST finalization,
//! which only reads the bound content afterwards.

use crate::compiler_frontend::ast::ast_nodes::Declaration;
use crate::compiler_frontend::ast::const_eval::{ConstantFoldError, FoldServices};
use crate::compiler_frontend::ast::const_values::const_execution::{
    ConstBodyRejection, ConstExpressionSafety, classify_const_expression,
    const_body_rejection_diagnostic, publish_eager_ordered, standalone_template_budget,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstTemplateValue, ConstValueId, ConstValuePayload,
    ConstValueStore, ConstValueStoreError,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionConstructionFailure, ExpressionOperationView,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeContext;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, Template, TemplateConstValueKind, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_folding::{
    OrderedTemplateItems, TemplateEmission, TirFoldContext,
};
use crate::compiler_frontend::ast::templates::tir::{
    CapacityProofMode, ConstructionOutput, FoldedConstTemplatePiece, SlotOccurrenceId,
    TemplatePreparation, TemplatePreparationMode, TemplatePreparationOutcome, TemplateTirPhase,
    TirSlotSchema, TirView, TirViewIdentity, fold_prepared_const_template_pattern,
    fold_prepared_template, prepare_tir_view, prepare_tir_view_with_source_scope,
    prove_fixed_template_capacity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, DiagnosticDraft,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, PublicConstTemplate, PublicConstTemplateKind, PublicConstTemplatePiece,
    PublicConstTemplateSlot, PublicTemplateSlotKey, project_const_template_default,
};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use rustc_hash::{FxHashMap, FxHashSet};

/// One exact module-constant template projection produced by constant binding.
///
/// WHAT: pairs preparation classification with the one public template projection and folded
///       scalar/provenance result needed by the compact constant store.
/// WHY: store construction must consume this result instead of preparing and folding the same
///       TIR view a second time.
#[derive(Clone)]
pub(crate) struct ProjectedConstTemplateValue {
    pub(crate) kind: TemplateConstValueKind,
    pub(crate) public: Option<PublicConstTemplate>,
    pub(crate) local: Option<(ConstructionOutput, std::rc::Rc<TirSlotSchema>)>,
    pub(crate) folded: Option<ConstStringValue>,
    /// Occurrence-only emission fact, never part of the stored value.
    skipped_inline: bool,
    pub(crate) provenance: SyntheticInterfaceProvenance,
}

/// Collect templates in authored order and return the first authored operation that content
/// ingestion must refuse.
///
/// WHY: ingestion replaces the authored composite with stored content, so a later body walk sees
///      only the constant. A body-local constant or record field in a const body would otherwise
///      construct a value, such as a map, that the body cannot construct directly. Ingestion
///      never executes a builtin call, which a const-call argument classifier can still admit.
fn collect_expression_templates(
    root: ExprId,
    builder: &AstExpressionBuilder,
    const_body: bool,
    templates: &mut Vec<Template>,
    strings: &mut StringTable,
) -> Result<Option<DiagnosticDraft>, InfrastructureFailure> {
    let mut visited = FxHashSet::default();
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }
        let view = builder.view(id)?;
        if const_body
            && let ConstExpressionSafety::Unsupported(operation) =
                classify_const_expression(view.operation())
        {
            let rejection = ConstBodyRejection {
                operation,
                span: view.span(),
            };
            return Ok(Some(const_body_rejection_diagnostic(
                &rejection, None, strings,
            )));
        }
        if matches!(
            view.operation(),
            ExpressionOperationView::CollectionBuiltin { .. }
                | ExpressionOperationView::MapBuiltin { .. }
        ) {
            return Ok(Some(choices_control_flow::compile_time_evaluation_error(
                CompileTimeEvaluationErrorReason::ConstantInitializerNotFoldable,
                None,
                view.span(),
            )));
        }
        if let ExpressionOperationView::Template(template) = view.operation() {
            templates.push(template.clone());
        }
        let children = pending.len();
        view.visit_child_ids(&mut |child| pending.push(child))?;
        pending[children..].reverse();
    }
    Ok(None)
}

fn const_template_view<'a>(
    template: &Template,
    store: &'a crate::compiler_frontend::ast::templates::tir::TemplateIrStore,
) -> Result<TirView<'a>, InfrastructureFailure> {
    let reference = template.tir_reference;
    TirView::with_minimum_phase(
        store,
        reference.root,
        reference.phase,
        TemplateTirPhase::Composed,
        reference.context,
    )
}

/// Capture template projections before ingestion mutably borrows the constant owner.
pub(crate) fn resolve_const_expression_content(
    root: ExprId,
    builder: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    type_environment: &TypeEnvironment,
    scope: &ScopeContext,
    strings: &mut StringTable,
) -> Result<ConstValueId, ConstValueStoreError> {
    let mut templates = Vec::new();
    if let Some(refusal) = collect_expression_templates(
        root,
        builder,
        scope.is_const_body(),
        &mut templates,
        strings,
    )? {
        return Err(refusal.into());
    }
    let store = scope.template_ir_store.borrow();
    let resources = scope
        .file_value_resolution
        .as_ref()
        .map(|services| services.module_resources.borrow());
    let mut projections = FxHashMap::default();
    for template in templates {
        let identity = const_template_view(&template, &store)?.identity();
        if projections.contains_key(&identity) {
            continue;
        }
        let projected = project_const_template_value(
            &template,
            &store,
            builder,
            constants,
            FoldServices::new(
                strings,
                None,
                Some(scope.external_package_registry.as_ref()),
            ),
            scope.template_const_loop_iteration_limit,
            resources.as_deref(),
        )?;
        projections.insert(identity, projected);
    }
    constants.ingest_view(
        builder.view(root)?,
        type_environment,
        strings,
        &mut |template| {
            let identity = const_template_view(template, &store)?.identity();
            let projected = projections.get(&identity).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Constant ingestion has no exact-view template projection.",
                )
            })?;
            const_template_value_from_projection(projected.clone(), template)
        },
    )
}

/// Named completed values read the folded binding. Structural templates retain authored TIR
/// for composition, including its independent emission and slot state.
pub(crate) fn bound_constant_initializer(
    declaration: &Declaration,
    authored: ExprId,
    constants: &ConstValueStore,
    content: ConstValueId,
    builder: &mut AstExpressionBuilder,
) -> Result<ExprId, ExpressionConstructionFailure> {
    let view = builder.view(authored)?;
    if matches!(view.operation(), ExpressionOperationView::Template(_))
        && matches!(
            constants.payload(content),
            Some(ConstValuePayload::Template { .. })
        )
    {
        return Ok(authored);
    }
    let constant = builder.constant(
        content,
        declaration.type_id,
        view.span(),
        declaration.value_mode,
    )?;
    Ok(builder
        .preserve_authored_metadata(constant, builder.own(authored))?
        .id())
}

/// Classify one template projection into the value the module constant store holds.
///
/// WHAT: maps const-template classifications onto the store's template payload and rejects the
/// `NonConst` classification.
/// WHY: the store must not re-derive template identity, and the classification rule is the same
/// for every module constant, so it belongs beside the projection that produced it rather than
/// inline at each binding site.
pub(crate) fn const_template_value_from_projection(
    projected: ProjectedConstTemplateValue,
    template: &Template,
) -> Result<ConstTemplateValue, ConstValueStoreError> {
    if let Some((output, schema)) = projected.local {
        return Ok(ConstTemplateValue::Local {
            output,
            schema,
            kind: if projected.kind == TemplateConstValueKind::SlotInsertHelper {
                ConstValueKind::SlotInsertTemplate
            } else {
                ConstValueKind::TemplateWrapper
            },
        });
    }
    if projected.kind == TemplateConstValueKind::RenderableString
        && let Some(value) = projected.folded
    {
        return Ok(ConstTemplateValue::Folded {
            value,
            provenance: projected.provenance,
        });
    }

    // A template only projects when preparation classified it foldable or as a slot-insert
    // helper. Anything else is runtime-dependent: still a valid executable template value, but
    // never a compile-time constant one. `final_value_kind` alone cannot answer this, because a
    // renderable or wrapper template can carry a runtime outcome.
    let Some(public) = projected.public else {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::NonFoldableConstTemplate,
            template.span,
        )
        .into());
    };

    match projected.kind {
        TemplateConstValueKind::RenderableString => crate::compiler_bug!(
            CompilerStage::ConstantEvaluation,
            "Completed text reached structural template publication.",
        ),

        // A wrapper keeps its folded string while its structured pieces remain available to the
        // public interface.
        TemplateConstValueKind::WrapperTemplate => {
            let folded = projected.folded.unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ConstantEvaluation,
                    "Wrapper module constant did not complete exact TIR finalization.",
                )
            });
            Ok(ConstTemplateValue::Public {
                template: public,
                kind: ConstValueKind::TemplateWrapper,
                folded: Some(folded),
                provenance: projected.provenance,
            })
        }

        // INVARIANT: `$in name: ...` helpers are composition inputs, not values. They keep their
        // public projection without a folded string.
        TemplateConstValueKind::SlotInsertHelper => Ok(ConstTemplateValue::Public {
            template: public,
            kind: ConstValueKind::SlotInsertTemplate,
            folded: None,
            provenance: projected.provenance,
        }),

        // Preparation never publishes non-const values, so the guard above already rejected them.
        TemplateConstValueKind::NonConst => crate::compiler_bug!(
            CompilerStage::ConstantEvaluation,
            "A non-const template classification reached module-constant store construction with a public projection.",
        ),
    }
}

/// Prepare and fold one const template into its single projection.
///
/// WHAT: classifies the template through its exact effective TIR view, then folds that view once
/// into both the owned public projection and the scalar emission.
/// WHY: the module-constant store, the public interface and generated materialisation all consume
/// the same result, so the view must be prepared and folded exactly once per template.
pub(crate) fn project_const_template_value(
    template: &Template,
    store: &crate::compiler_frontend::ast::templates::tir::TemplateIrStore,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    fold_services: FoldServices<'_>,
    template_const_loop_iteration_limit: usize,
    module_resources: Option<&ModuleResourceTable>,
) -> Result<ProjectedConstTemplateValue, ConstValueStoreError> {
    let FoldServices {
        string_table,
        registry,
        ..
    } = fold_services;
    let view = const_template_view(template, store)?;
    let prepared = prepare_tir_view(
        &view,
        &*expression_builder,
        &*const_values,
        TemplatePreparationMode::ConstRequired,
        registry,
    )?;
    let mut fold_context = TirFoldContext::new(
        string_table,
        expression_builder,
        const_values,
        registry,
        template_const_loop_iteration_limit,
    );
    project_prepared_const_template(view, prepared, &mut fold_context, module_resources)
}

/// Finish one retained declaration or argument template through ordinary AST
/// projection. Only calls reached at selected sites enter const execution.
pub(crate) fn complete_initializer_template(
    expression: ExprId,
    builder: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    scope: &ScopeContext,
    strings: &mut StringTable,
    types: &TypeEnvironment,
    paths: &PathInternerFork,
) -> Result<(ExprId, bool), ConstantFoldError> {
    let original = builder.view(expression)?;
    let ExpressionOperationView::Template(template) = original.operation() else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "staged template completion requires a typed template",
        )
        .into());
    };
    let reference = template.tir_reference;
    let store = scope.template_ir_store.borrow();
    let view = TirView::new(&store, reference.root, reference.phase, reference.context)?;
    let preparation = super::resolver::prepare_required_template(
        &view,
        builder,
        constants,
        scope,
        TemplatePreparationMode::ConstRequired,
    )?;
    let output = view.root_template()?.output;
    if output.constructs_collection()
        && preparation.facts.has_open_slots
        && preparation.outcome == TemplatePreparationOutcome::Foldable
    {
        // Select declaration work once. The binder must see the completed
        // local pattern, not the source with its executable sites still live.
        let mut template = template.clone();
        let schema = store
            .completed_slot_schema(reference.root, reference.context)
            .cloned()
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Open initializer lost its completed slot schema.",
                )
            })?;
        let mode = original.value_mode();
        let (limits, work) = standalone_template_budget(constants, template.span);
        let mut context = scope
            .new_tir_fold_context(strings, builder, constants)
            .for_initializer(types, paths);
        context.template_output_limits = Some(limits);
        context.template_work = Some(work);
        let pattern = fold_prepared_const_template_pattern(preparation, view, &mut context)?;
        drop(store);
        let mut store = scope.template_ir_store.borrow_mut();
        template.tir_reference = crate::compiler_frontend::ast::templates::tir::public_const_rebuild::rebuild_local_pattern(
            &mut store, builder, constants, strings, &template, pattern.pieces,
        )?;
        // The selected pattern, including its defaults, owns the declaration
        // proof. Applications prove their own routed output after composition.
        {
            let reference = template.tir_reference;
            let completed =
                TirView::new(&store, reference.root, reference.phase, reference.context)?;
            if let Some(bound) = prove_fixed_template_capacity(
                &completed,
                types,
                builder,
                constants,
                strings,
                CapacityProofMode::Complete,
            )?
            .root_bound
            {
                store.set_capacity_bound(reference.root, bound)?;
            }
        }
        // A zero-trip body can contain the only occurrence of a declared
        // key. The authored schema still consumes its argument, even when
        // the selected pattern contains no copy of that occurrence.
        let span = template.span;
        let completed = builder.typed_template(template, output.result_type(), mode)?;
        let completed =
            builder.with_synthetic_interface_provenance(completed, pattern.provenance)?;
        let completed = builder.preserve_authored_metadata(completed, builder.own(expression))?;
        let value = constants.insert_template_value(
            builder.view_owned(completed)?,
            ConstTemplateValue::Local {
                output,
                schema,
                kind: ConstValueKind::TemplateWrapper,
            },
        )?;
        let replacement = builder.constant(value, output.result_type(), span, mode)?;
        return Ok((
            builder
                .preserve_authored_metadata(replacement, completed)?
                .id(),
            false,
        ));
    }
    let span = original.span();
    let mode = original.value_mode();
    let type_id = original.value_type_id()?;
    let mut fold_context = scope
        .new_tir_fold_context(strings, builder, constants)
        .for_initializer(types, paths);
    let (value, provenance, skipped) = if output.constructs_collection() {
        publish_ordered_initializer(expression, view, &preparation, &mut fold_context)?
    } else {
        let resources = scope
            .file_value_resolution
            .as_ref()
            .map(|services| services.module_resources.borrow());
        let projected = project_prepared_const_template(
            view,
            preparation,
            &mut fold_context,
            resources.as_deref(),
        )?;
        let skipped = projected.skipped_inline;
        let original = builder.view(expression)?;
        let ExpressionOperationView::Template(template) = original.operation() else {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "projection changed the original template row"
            )
        };
        let content = const_template_value_from_projection(projected, template)?;
        let value = constants.insert_template_value(original, content)?;
        let provenance = constants
            .metadata(value)
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "inserted template lost its metadata"
                )
            })
            .synthetic_interface_provenance
            .clone();
        (value, provenance, skipped)
    };
    let replacement = builder.constant(value, type_id, span, mode)?;
    let replacement = builder
        .with_synthetic_interface_provenance(replacement, provenance)?
        .id();
    Ok((replacement, skipped))
}

/// Publish a completed ordered initializer in the same constant store used by both lanes.
fn publish_ordered_initializer(
    expression: ExprId,
    view: TirView<'_>,
    prepared: &TemplatePreparation,
    fold_context: &mut TirFoldContext<'_>,
) -> Result<(ConstValueId, SyntheticInterfaceProvenance, bool), ConstValueStoreError> {
    if prepared.outcome != TemplatePreparationOutcome::Foldable {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::NonFoldableConstTemplate,
            fold_context.expression_builder.view(expression)?.span(),
        )
        .into());
    }
    let mut result = fold_prepared_template(prepared, view, fold_context)?;
    if let Some(diagnostic) = result.take_required_diagnostic() {
        return Err(diagnostic.into());
    }
    let TemplateEmission::Collection {
        items: OrderedTemplateItems::Folded(items),
        emitted_output,
        ..
    } = result.emission
    else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Ordered initializer lost its folded membership.",
        )
        .into());
    };
    let original = fold_context.expression_builder.view(expression)?;
    let mut metadata = ConstValueStore::metadata_from_view(original, ConstValueKind::Composite)?;
    metadata.synthetic_interface_provenance = metadata
        .synthetic_interface_provenance
        .union(&result.provenance);
    let value = publish_eager_ordered(
        fold_context.const_values,
        fold_context.string_table,
        metadata,
        items,
    )?;
    Ok((value, result.provenance, !emitted_output))
}

/// Project the exact prepared view with the caller's fold services. A scheduled header may
/// supply its executing TIR site rewriter so wrapper slots and structural strings survive.
fn project_prepared_const_template(
    view: TirView<'_>,
    prepared: TemplatePreparation,
    fold_context: &mut TirFoldContext<'_>,
    module_resources: Option<&ModuleResourceTable>,
) -> Result<ProjectedConstTemplateValue, ConstValueStoreError> {
    let kind = prepared.facts.final_value_kind;
    let publish = matches!(prepared.outcome, TemplatePreparationOutcome::Foldable)
        || matches!(
            prepared.outcome,
            TemplatePreparationOutcome::SlotInsertHelper
        );
    if !publish {
        return Ok(ProjectedConstTemplateValue {
            kind,
            public: None,
            local: None,
            folded: None,
            skipped_inline: false,
            provenance: SyntheticInterfaceProvenance::empty(),
        });
    }
    let root = view.root_template()?;
    if matches!(
        kind,
        TemplateConstValueKind::WrapperTemplate | TemplateConstValueKind::SlotInsertHelper
    ) && let Some(schema) = view
        .store()
        .completed_slot_schema(view.root_ref(), view.context())
        && (root.output.constructs_collection()
            || !schema.is_portable_text()
            || kind == TemplateConstValueKind::SlotInsertHelper
                && prepared.facts.has_escaped_insert_helpers)
    {
        return Ok(ProjectedConstTemplateValue {
            kind,
            public: None,
            local: Some((root.output, std::rc::Rc::clone(schema))),
            folded: None,
            skipped_inline: false,
            provenance: SyntheticInterfaceProvenance::empty(),
        });
    }
    if root.output.constructs_collection() {
        // Ordered constructions complete in the canonical membership lane, not the
        // portable string-pattern format. Typed structural publication is separate.
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::OrderedConstruction {
                restriction: crate::compiler_frontend::compiler_messages::OrderedConstructionRestriction::Wrapper,
            },
            root.span,
        )
        .into());
    }
    // The ordered output guard above leaves only text emissions in this projection.
    if kind == TemplateConstValueKind::RenderableString {
        let mut result = fold_prepared_template(&prepared, view, fold_context)?;
        if let Some(diagnostic) = result.take_required_diagnostic() {
            return Err(diagnostic.into());
        }
        let skipped_inline = !result.emission.emitted_output();
        let folded = match result.emission {
            TemplateEmission::NoOutput => {
                ConstStringValue::Text(fold_context.string_table.intern(""))
            }
            TemplateEmission::Output(value) => value,
            TemplateEmission::Collection { .. } => {
                unreachable!("text view cannot emit ordered membership")
            }
        };
        return Ok(ProjectedConstTemplateValue {
            kind,
            public: None,
            local: None,
            folded: Some(folded),
            skipped_inline,
            provenance: result.provenance,
        });
    }

    let projected = project_const_template_view(
        view,
        prepared,
        fold_context,
        &mut FxHashSet::default(),
        module_resources,
        kind == TemplateConstValueKind::WrapperTemplate,
    )?;
    let folded = match kind {
        TemplateConstValueKind::WrapperTemplate => Some(match projected.emission {
            TemplateEmission::NoOutput => {
                ConstStringValue::Text(fold_context.string_table.intern(""))
            }
            TemplateEmission::Output(value) => value,
            TemplateEmission::Collection { .. } => {
                unreachable!("text pattern cannot emit ordered membership")
            }
        }),
        TemplateConstValueKind::SlotInsertHelper => None,
        _ => unreachable!("only structural text reaches template publication"),
    };

    Ok(ProjectedConstTemplateValue {
        kind,
        public: Some(projected.template),
        local: None,
        folded,
        skipped_inline: false,
        provenance: projected.provenance,
    })
}

fn project_const_template_view(
    view: TirView<'_>,
    prepared: TemplatePreparation,
    fold_context: &mut TirFoldContext<'_>,
    visiting: &mut FxHashSet<TirViewIdentity>,
    module_resources: Option<&ModuleResourceTable>,
    keeps_folded_string: bool,
) -> Result<ProjectedTemplateView, ConstValueStoreError> {
    if !visiting.insert(view.identity()) {
        return Err(InfrastructureFailure::internal(CompilerStage::ConstantEvaluation,
            "Public const-template projection encountered a recursive wrapper view after preparation.",
        )
        .into());
    }

    let template = view.root_template()?;
    let kind = project_template_kind(&template.kind, fold_context.string_table)?;
    let pattern = fold_prepared_const_template_pattern(prepared, view.clone(), fold_context)?;
    let emission = pattern.emission;
    let provenance = pattern.provenance;
    let mut folded_provenance = SyntheticInterfaceProvenance::empty();
    let pieces = project_folded_pieces(
        pattern.pieces,
        &view,
        fold_context,
        visiting,
        module_resources,
        keeps_folded_string.then_some(&mut folded_provenance),
    )?;

    let conditional_child_wrappers = project_wrapper_set(
        &view,
        template.conditional_child_wrapper_set,
        fold_context,
        visiting,
        module_resources,
    )?;
    visiting.remove(&view.identity());

    Ok(ProjectedTemplateView {
        template: PublicConstTemplate {
            kind,
            pieces,
            conditional_child_wrappers,
            folded_provenance,
        },
        emission,
        provenance,
    })
}

/// Projects one pre-coalesced fold piece list into the public composition vocabulary.
///
/// WHAT: groups text and structural runs into [`OwnedFoldedString`] values, projects each slot
///       occurrence and recursively projects a guard body with its own run boundaries.
/// WHY: a guard body is authored composition, not rendered text, so it must keep the same piece
///      boundaries an application needs in order to resolve the guard again. Recursing here keeps
///      slot and wrapper projection on one implementation for the outer template and every body.
fn project_folded_pieces(
    pieces: Vec<FoldedConstTemplatePiece>,
    view: &TirView<'_>,
    fold_context: &mut TirFoldContext<'_>,
    visiting: &mut FxHashSet<TirViewIdentity>,
    module_resources: Option<&ModuleResourceTable>,
    mut folded_provenance: Option<&mut SyntheticInterfaceProvenance>,
) -> Result<Vec<PublicConstTemplatePiece>, ConstValueStoreError> {
    let mut projected = Vec::with_capacity(pieces.len());
    let mut string_run = Vec::new();
    let mut run_has_structural = false;

    for piece in pieces {
        if !string_run.is_empty()
            && !matches!(
                piece,
                FoldedConstTemplatePiece::Text(_)
                    | FoldedConstTemplatePiece::Resource(_)
                    | FoldedConstTemplatePiece::SiteRoot
            )
        {
            flush_projected_string_run(
                &mut string_run,
                run_has_structural,
                &mut projected,
                module_resources,
                fold_context.string_table,
            )?;
            run_has_structural = false;
        }
        match piece {
            FoldedConstTemplatePiece::Members(_)
            | FoldedConstTemplatePiece::Member { .. }
            | FoldedConstTemplatePiece::Group { .. }
            | FoldedConstTemplatePiece::LocalSlot(_) => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Local typed pattern reached portable text projection.",
                )
                .into());
            }
            FoldedConstTemplatePiece::Text(text) => {
                string_run.push(ConstStringPiece::Text(
                    fold_context.string_table.intern(&text),
                ));
            }
            FoldedConstTemplatePiece::Resource(resource) => {
                string_run.push(ConstStringPiece::Resource(resource));
                run_has_structural = true;
            }
            FoldedConstTemplatePiece::SiteRoot => {
                string_run.push(ConstStringPiece::SiteRoot);
                run_has_structural = true;
            }
            FoldedConstTemplatePiece::Provenance(provenance) => {
                if let Some(folded_provenance) = folded_provenance.as_deref_mut() {
                    folded_provenance.merge(&provenance);
                }
                projected.push(PublicConstTemplatePiece::Provenance(provenance));
            }
            FoldedConstTemplatePiece::Slot {
                occurrence,
                selected_default,
            } => {
                let slot =
                    project_slot(view, occurrence, fold_context, visiting, module_resources)?;
                if selected_default
                    && let Some(folded_provenance) = folded_provenance.as_deref_mut()
                {
                    folded_provenance.merge(&slot.default_provenance);
                }
                projected.push(PublicConstTemplatePiece::Slot(slot));
            }
            FoldedConstTemplatePiece::InsertChild {
                skip_parent_child_wrappers,
                body,
            } => {
                projected.push(PublicConstTemplatePiece::InsertChild {
                    skip_parent_child_wrappers,
                    body: project_folded_pieces(
                        body,
                        view,
                        fold_context,
                        visiting,
                        module_resources,
                        None,
                    )?,
                });
            }
            FoldedConstTemplatePiece::SuppliedGuard { key, body, .. } => {
                projected.push(PublicConstTemplatePiece::SuppliedGuard {
                    key: project_slot_key(&key, fold_context.string_table),
                    body: project_folded_pieces(
                        body,
                        view,
                        fold_context,
                        visiting,
                        module_resources,
                        None,
                    )?,
                });
            }
        }
    }

    flush_projected_string_run(
        &mut string_run,
        run_has_structural,
        &mut projected,
        module_resources,
        fold_context.string_table,
    )?;
    Ok(projected)
}

/// Emits the pending text and structural run as one owned string piece.
fn flush_projected_string_run(
    string_run: &mut Vec<ConstStringPiece>,
    run_has_structural: bool,
    projected: &mut Vec<PublicConstTemplatePiece>,
    module_resources: Option<&ModuleResourceTable>,
    string_table: &StringTable,
) -> Result<(), ConstValueStoreError> {
    if let Some(text) = project_owned_string_run(
        string_run,
        run_has_structural,
        module_resources,
        string_table,
    )? {
        projected.push(PublicConstTemplatePiece::Text(text));
    }
    Ok(())
}

/// Intermediate owned projection of one exact template view.
///
/// WHAT: keeps the public composition tree, folded structural emission and provenance together
///       until the caller stores the final module-constant projection.
/// WHY: all three results come from one prepared/folded view and must not be recomputed through
///      separate TIR traversals.
struct ProjectedTemplateView {
    template: PublicConstTemplate,
    emission: TemplateEmission,
    provenance: SyntheticInterfaceProvenance,
}

/// Converts one contiguous non-slot projection run to the shared owned string vocabulary.
///
/// WHAT: resolves module-local text IDs and, for structural runs, delegates resource-origin
///       conversion to [`crate::compiler_frontend::folded_value::owned_folded_string_from_const_string`].
/// WHY: const-template projections outlive the donor TIR store, so only stable resource origins may
///      cross the public boundary and text coalescing must stop at each structural anchor.
fn project_owned_string_run(
    string_run: &mut Vec<ConstStringPiece>,
    has_structural: bool,
    module_resources: Option<&ModuleResourceTable>,
    string_table: &StringTable,
) -> Result<Option<OwnedFoldedString>, ConstValueStoreError> {
    if string_run.is_empty() {
        return Ok(None);
    }

    if has_structural {
        // The anchors already establish presence for this run. A zero-byte text
        // event matters only in an otherwise empty run, never beside an anchor.
        string_run.retain(|piece| {
            !matches!(piece, ConstStringPiece::Text(text) if string_table.resolve(*text).is_empty())
        });
        let resources = module_resources.ok_or_else(|| {
            InfrastructureFailure::internal(CompilerStage::ConstantEvaluation,
                "Const-template projection reached a structural string without the issuing module resource table.",
            )
        })?;
        let value = ConstStringValue::Pieces(std::mem::take(string_run));
        return Ok(Some(
            crate::compiler_frontend::folded_value::owned_folded_string_from_const_string(
                &value,
                resources,
                string_table,
            )?,
        ));
    }

    let mut text = String::new();
    for piece in string_run.drain(..) {
        match piece {
            ConstStringPiece::Text(text_id) => {
                text.push_str(string_table.resolve(text_id));
            }
            ConstStringPiece::Resource(_) | ConstStringPiece::SiteRoot => {
                return Err(InfrastructureFailure::internal(CompilerStage::ConstantEvaluation,
                    "Const-template projection string-run invariant violated: a structural piece reached text-only conversion.",
                )
                .into());
            }
        }
    }
    Ok(Some(OwnedFoldedString::Text(text)))
}

/// Projects one slot occurrence and its nested wrapper contexts.
///
/// WHAT: converts the module-local slot key and recursively projects both wrapper sets while
///       retaining the slot's authored occurrence identity.
/// WHY: public const-template consumers need composition structure after the donor TIR store is
///      released, but no local TIR ID may cross the boundary.
fn project_slot(
    view: &TirView<'_>,
    occurrence: SlotOccurrenceId,
    fold_context: &mut TirFoldContext<'_>,
    visiting: &mut FxHashSet<TirViewIdentity>,
    module_resources: Option<&ModuleResourceTable>,
) -> Result<PublicConstTemplateSlot, ConstValueStoreError> {
    let placeholder = view.slot_placeholder(occurrence).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Public const-template fold returned a slot occurrence absent from its TIR store.",
        )
    })?;

    let (default, default_provenance) = match placeholder.default {
        Some(value) => {
            let (value, provenance) = project_const_template_default(
                &*fold_context.const_values,
                value,
                module_resources,
                &*fold_context.string_table,
            )?;
            (Some(value), provenance)
        }
        None => (None, SyntheticInterfaceProvenance::empty()),
    };

    Ok(PublicConstTemplateSlot {
        key: project_slot_key(&placeholder.key, fold_context.string_table),
        default,
        default_provenance,
        applied_child_wrappers: project_wrapper_set(
            view,
            placeholder.applied_child_wrapper_set,
            fold_context,
            visiting,
            module_resources,
        )?,
        child_wrappers: project_wrapper_set(
            view,
            placeholder.child_wrapper_set,
            fold_context,
            visiting,
            module_resources,
        )?,
        skip_parent_child_wrappers: placeholder.skip_parent_child_wrappers,
    })
}
/// Projects one wrapper-set reference list recursively.
///
/// WHAT: follows each module-local wrapper view and reuses the same structural string conversion
///       and cycle guard as its parent template.
/// WHY: nested wrappers are authored composition, not rendered text, and must remain portable.
fn project_wrapper_set(
    parent_view: &TirView<'_>,
    wrapper_set_id: Option<crate::compiler_frontend::ast::templates::tir::TemplateWrapperSetId>,
    fold_context: &mut TirFoldContext<'_>,
    visiting: &mut FxHashSet<TirViewIdentity>,
    module_resources: Option<&ModuleResourceTable>,
) -> Result<Vec<PublicConstTemplate>, ConstValueStoreError> {
    let Some(wrapper_set_id) = wrapper_set_id else {
        return Ok(Vec::new());
    };
    let wrapper_set = parent_view
        .store()
        .get_wrapper_set(wrapper_set_id)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Public const-template wrapper set is missing.",
            )
        })?;
    let references = &wrapper_set.wrappers;
    let mut wrappers = Vec::with_capacity(references.len());

    for reference in references {
        let wrapper_view = parent_view.wrapper(*reference)?;
        let prepared = if let Some(scope) = fold_context.source_scope {
            prepare_tir_view_with_source_scope(
                &wrapper_view,
                fold_context.expression_builder,
                fold_context.const_values,
                TemplatePreparationMode::ConstRequired,
                scope,
            )?
        } else {
            prepare_tir_view(
                &wrapper_view,
                &*fold_context.expression_builder,
                &*fold_context.const_values,
                TemplatePreparationMode::ConstRequired,
                fold_context.external_package_registry,
            )?
        };
        wrappers.push(
            project_const_template_view(
                wrapper_view,
                prepared,
                fold_context,
                visiting,
                module_resources,
                false,
            )?
            .template,
        );
    }

    Ok(wrappers)
}

fn project_template_kind(
    kind: &TemplateType,
    string_table: &StringTable,
) -> Result<PublicConstTemplateKind, ConstValueStoreError> {
    match kind {
        TemplateType::String | TemplateType::StringFunction => Ok(PublicConstTemplateKind::Wrapper),
        TemplateType::SlotInsert(key) => Ok(PublicConstTemplateKind::SlotInsert(project_slot_key(
            key,
            string_table,
        ))),
        _ => Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Public const-template projection received a non-wrapper template kind.",
        )
        .into()),
    }
}

fn project_slot_key(key: &SlotKey, string_table: &StringTable) -> PublicTemplateSlotKey {
    match key {
        SlotKey::Default => PublicTemplateSlotKey::Default,
        SlotKey::Named(name) => {
            PublicTemplateSlotKey::Named(string_table.resolve(*name).to_owned())
        }
        SlotKey::Positional(position) => PublicTemplateSlotKey::Positional(*position),
    }
}
