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
    const_body_rejection_diagnostic, publish_eager_ordered, reserve_ordered_members,
    standalone_template_budget,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstTemplateValue, ConstValueId, ConstValueMetadata,
    ConstValuePayload, ConstValueStore, ConstValueStoreError,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionConstructionFailure, ExpressionOperationView,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeContext;
use crate::compiler_frontend::ast::templates::template::{
    Template, TemplateConstValueKind, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_folding::{
    FoldedOrderedMembers, OrderedTemplateItems, TemplateEmission, TirFoldContext,
};
use crate::compiler_frontend::ast::templates::tir::{
    CapacityProofMode, ConstructionOutput, FoldedConstTemplatePiece, TemplateIrNodeKind,
    TemplatePreparation, TemplatePreparationMode, TemplatePreparationOutcome, TemplateSite,
    TemplateTirPhase, TemplateWrapperSetId, TirSlotPlaceholder, TirSlotSchema, TirView,
    TirViewIdentity, collect_tir_slot_schema_with_context, fold_prepared_const_template_pattern,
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
use crate::compiler_frontend::folded_template::{
    ConstTemplatePattern, LocalLeaves, LocalTemplateSites, SlotDefault, SlotReceiver,
    TemplateLoopBindings, TemplatePatternKind, TemplatePiece, TemplateReceiverSite, TemplateSites,
    TemplateSlot,
};
use crate::compiler_frontend::folded_value::resolve_const_value;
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
    pub(crate) pattern: Option<ConstTemplatePattern<LocalLeaves>>,
    /// Present with `pattern`.
    pub(crate) sites: Option<Box<LocalTemplateSites>>,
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
            Some(type_environment),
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
        let (Some(pattern), Some(sites)) = (projected.pattern, projected.sites) else {
            crate::compiler_bug!(
                CompilerStage::ConstantEvaluation,
                "A local template wrapper lost its published pattern",
            )
        };
        return Ok(ConstTemplateValue::Local {
            output,
            schema,
            kind: if projected.kind == TemplateConstValueKind::SlotInsertHelper {
                ConstValueKind::SlotInsertTemplate
            } else {
                ConstValueKind::TemplateWrapper
            },
            pattern: Box::new(pattern),
            sites,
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
    let (Some(pattern), Some(sites)) = (projected.pattern, projected.sites) else {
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
            Ok(ConstTemplateValue::Portable {
                template: Box::new(pattern),
                sites,
                kind: ConstValueKind::TemplateWrapper,
                folded: Some(folded),
                provenance: projected.provenance,
            })
        }

        // INVARIANT: `$in name: ...` helpers are composition inputs, not values. They keep their
        // public projection without a folded string.
        TemplateConstValueKind::SlotInsertHelper => Ok(ConstTemplateValue::Portable {
            template: Box::new(pattern),
            sites,
            kind: ConstValueKind::SlotInsertTemplate,
            folded: None,
            provenance: projected.provenance,
        }),

        // Preparation never publishes non-const values, so the guard above already rejected them.
        TemplateConstValueKind::NonConst => crate::compiler_bug!(
            CompilerStage::ConstantEvaluation,
            "A non-const template classification reached module-constant store construction with a pattern.",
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
    publication_types: Option<&TypeEnvironment>,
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
    project_prepared_const_template(view, prepared, &mut fold_context, publication_types)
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
        let mut pattern =
            fold_prepared_const_template_pattern(preparation, view.clone(), &mut context)?;
        // Publication records each selected ordered run's constant in authored order.
        // Rebuild must follow so local TIR reuses those ids instead of publishing the same
        // run again.
        let mut published_runs = Vec::new();
        let (published, sites) = assemble_const_template_pattern(
            &view,
            &mut pattern.pieces,
            &mut context,
            &mut FxHashSet::default(),
            None,
            Some(&mut published_runs),
        )?;
        drop(context);
        drop(store);
        let mut store = scope.template_ir_store.borrow_mut();
        template.tir_reference = crate::compiler_frontend::ast::templates::tir::public_const_rebuild::rebuild_local_pattern(
            &mut store,
            builder,
            constants,
            strings,
            &template,
            crate::compiler_frontend::ast::templates::tir::public_const_rebuild::LocalPatternRebuild {
                pieces: pattern.pieces,
                receivers: &published.receivers,
                published_runs,
            },
        )?;
        // The rebuilt root keeps the authored receiving contract, including guard ancestry
        // whose only occurrence the fold selected away.
        store.remember_completed_slot_schema(template.tir_reference, std::rc::Rc::clone(&schema));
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
                pattern: Box::new(published),
                sites,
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
        let projected =
            project_prepared_const_template(view, preparation, &mut fold_context, None)?;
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
///
/// A published pattern may hold ordered sites, such as a typed wrapper's literal contributions
/// or a slot-loop source with aggregate elements. They complete under `publication_types` when
/// the caller's fold has no eager ordered lane of its own.
fn project_prepared_const_template<'c>(
    view: TirView<'_>,
    prepared: TemplatePreparation,
    fold_context: &mut TirFoldContext<'c>,
    publication_types: Option<&'c TypeEnvironment>,
) -> Result<ProjectedConstTemplateValue, ConstValueStoreError> {
    let outer_types = fold_context.eager_ordered_types;
    fold_context.eager_ordered_types = outer_types.or(publication_types);
    let projected = project_prepared_const_template_with_types(view, prepared, fold_context);
    fold_context.eager_ordered_types = outer_types;
    projected
}

fn project_prepared_const_template_with_types(
    view: TirView<'_>,
    prepared: TemplatePreparation,
    fold_context: &mut TirFoldContext<'_>,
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
            pattern: None,
            sites: None,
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
        // Same-module application keeps the authored construction. Publication reads the
        // pattern, whose selected runs publish under one standalone template budget.
        let local = (root.output, std::rc::Rc::clone(schema));
        let (limits, work) = standalone_template_budget(fold_context.const_values, root.span);
        let outer_limits = fold_context.template_output_limits.replace(limits);
        let outer_work = fold_context.template_work.replace(work);
        let projected = project_const_template_view(
            view.clone(),
            prepared,
            fold_context,
            &mut FxHashSet::default(),
            false,
        );
        fold_context.template_output_limits = outer_limits;
        fold_context.template_work = outer_work;
        let projected = projected?;
        return Ok(ProjectedConstTemplateValue {
            kind,
            sites: Some(projected.sites),
            pattern: Some(projected.template),
            local: Some(local),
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
            pattern: None,
            sites: None,
            local: None,
            folded: Some(folded),
            skipped_inline,
            provenance: result.provenance,
        });
    }

    let projected = project_const_template_view(
        view.clone(),
        prepared,
        fold_context,
        &mut FxHashSet::default(),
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
        pattern: Some(projected.template),
        sites: Some(projected.sites),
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
    keeps_folded_string: bool,
) -> Result<ProjectedTemplateView, ConstValueStoreError> {
    if !visiting.insert(view.identity()) {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Const-template projection encountered a recursive wrapper view after preparation.",
        )
        .into());
    }

    let mut pattern = fold_prepared_const_template_pattern(prepared, view.clone(), fold_context)?;
    let mut folded_provenance = SyntheticInterfaceProvenance::empty();
    let (template, sites) = assemble_const_template_pattern(
        &view,
        &mut pattern.pieces,
        fold_context,
        visiting,
        keeps_folded_string.then_some(&mut folded_provenance),
        None,
    )?;
    visiting.remove(&view.identity());

    Ok(ProjectedTemplateView {
        template: ConstTemplatePattern {
            folded_provenance,
            ..template
        },
        sites,
        emission: pattern.emission,
        provenance: pattern.provenance,
    })
}

/// Assemble one stored pattern from the selected pieces of its exact view.
///
/// WHAT: names the view's kind and output, records one receiver per authored key from its
///       schema, and projects pieces and conditional child wrappers. Returns the declaration
///       sites read from the same schema.
/// WHY: the module-constant projection and the open-initializer path select pieces differently,
///      but both publish the same pattern for the same view. Diagnostics at a later application
///      label the sites, including in another module.
///      The open-initializer caller also records each published ordered run in authored order
///      so its local TIR rebuild can reuse the id instead of publishing the run again.
fn assemble_const_template_pattern(
    view: &TirView<'_>,
    pieces: &mut [FoldedConstTemplatePiece],
    fold_context: &mut TirFoldContext<'_>,
    visiting: &mut FxHashSet<TirViewIdentity>,
    folded_provenance: Option<&mut SyntheticInterfaceProvenance>,
    published_runs: Option<&mut Vec<ConstValueId>>,
) -> Result<(ConstTemplatePattern<LocalLeaves>, Box<LocalTemplateSites>), ConstValueStoreError> {
    let template = view.root_template()?;
    let output = template.output;
    let kind = match &template.kind {
        TemplateType::String | TemplateType::StringFunction => TemplatePatternKind::Wrapper,
        TemplateType::SlotInsert(key) => TemplatePatternKind::SlotInsert(*key),
        _ => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Const-template projection received a non-wrapper template kind.",
            )
            .into());
        }
    };
    let schema = match view
        .store()
        .completed_slot_schema(view.root_ref(), view.context())
    {
        Some(schema) => std::rc::Rc::clone(schema),
        None => std::rc::Rc::new(collect_tir_slot_schema_with_context(
            view.store(),
            view.root_ref(),
            view.context(),
        )?),
    };
    let receivers = schema.ordered_receivers(fold_context.string_table);
    let declaration = template.declaration_site.unwrap_or(TemplateSite {
        span: template.span,
        owner: None,
    });
    let site_owners = view.store().site_owners();
    // Each receiver keeps its own owner, so composing a local declaration with an imported
    // decorator still labels the imported slot in downstream diagnostics.
    let sites = Box::new(TemplateSites {
        declaration: declaration.span,
        receivers: receivers
            .iter()
            .map(|(_, receiving)| {
                let site = receiving.site();
                TemplateReceiverSite {
                    span: site.span,
                    owner: site.owner.map(|owner| site_owners.handle(owner)),
                }
            })
            .collect(),
        owner: declaration.owner.map(|owner| site_owners.handle(owner)),
    });
    let mut projection = PatternProjection {
        view,
        fold_context,
        visiting,
        published_runs,
    };
    let pieces = projection.pieces(pieces, output, folded_provenance)?;
    let conditional_child_wrappers =
        projection.wrapper_set(template.conditional_child_wrapper_set)?;
    let pattern = ConstTemplatePattern {
        kind,
        output: output.pattern_output(),
        receivers: receivers
            .into_iter()
            .map(|(key, receiving)| SlotReceiver {
                replay_condition: schema.receiver_replay_condition(&key),
                key,
                output: receiving.output.pattern_output(),
                consumes_value: receiving.consumes_value(),
            })
            .collect(),
        pieces,
        conditional_child_wrappers,
        folded_provenance: SyntheticInterfaceProvenance::empty(),
    };
    Ok((pattern, sites))
}

/// Intermediate projection of one exact template view.
///
/// WHAT: keeps the pattern, folded structural emission and provenance together until the caller
///       stores the final module-constant projection.
/// WHY: all three results come from one prepared/folded view and must not be recomputed through
///      separate TIR traversals.
struct ProjectedTemplateView {
    template: ConstTemplatePattern<LocalLeaves>,
    sites: Box<LocalTemplateSites>,
    emission: TemplateEmission,
    provenance: SyntheticInterfaceProvenance,
}

/// Borrowed services for projecting one folded piece list into the stored pattern.
///
/// WHAT: groups text and structural runs into one string value, publishes each selected ordered
///       run, projects slot occurrences and recursively projects nested bodies and wrappers.
/// WHY: a body is authored composition, not rendered text, so it keeps the piece boundaries an
///      application needs to resolve guards and route members again. One recursion owns the outer
///      template, every body and every wrapper.
struct PatternProjection<'p, 'v, 'f, 'c> {
    view: &'p TirView<'v>,
    fold_context: &'f mut TirFoldContext<'c>,
    visiting: &'p mut FxHashSet<TirViewIdentity>,
    /// Ordered run ids recorded in traversal order for local TIR rebuild.
    published_runs: Option<&'p mut Vec<ConstValueId>>,
}

impl PatternProjection<'_, '_, '_, '_> {
    fn pieces(
        &mut self,
        pieces: &mut [FoldedConstTemplatePiece],
        output: ConstructionOutput,
        mut folded_provenance: Option<&mut SyntheticInterfaceProvenance>,
    ) -> Result<Vec<TemplatePiece<LocalLeaves>>, ConstValueStoreError> {
        use FoldedConstTemplatePiece as Piece;
        let mut projected = Vec::with_capacity(pieces.len());
        let mut string_run = Vec::new();
        let mut run_has_structural = false;

        for piece in pieces {
            if !string_run.is_empty()
                && !matches!(piece, Piece::Text(_) | Piece::Resource(_) | Piece::SiteRoot)
            {
                projected.push(TemplatePiece::Text(
                    self.string_run(&mut string_run, run_has_structural),
                ));
                run_has_structural = false;
            }
            match piece {
                Piece::Text(text) => {
                    string_run.push(ConstStringPiece::Text(
                        self.fold_context.string_table.intern(text.as_str()),
                    ));
                }
                Piece::Resource(resource) => {
                    string_run.push(ConstStringPiece::Resource(*resource));
                    run_has_structural = true;
                }
                Piece::SiteRoot => {
                    string_run.push(ConstStringPiece::SiteRoot);
                    run_has_structural = true;
                }
                Piece::Provenance(provenance) => {
                    if let Some(folded_provenance) = folded_provenance.as_deref_mut() {
                        folded_provenance.merge(provenance);
                    }
                    projected.push(TemplatePiece::Provenance(provenance.clone()));
                }
                Piece::Slot {
                    occurrence,
                    selected_default,
                } => {
                    let placeholder =
                        self.view.slot_placeholder(*occurrence).ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::ConstantEvaluation,
                                "Const-template fold returned a slot occurrence absent from its TIR store.",
                            )
                        })?;
                    let slot = self.slot(placeholder)?;
                    if *selected_default
                        && let Some(folded_provenance) = folded_provenance.as_deref_mut()
                        && let Some(default) = &slot.default
                    {
                        folded_provenance.merge(&default.provenance);
                    }
                    projected.push(TemplatePiece::Slot(slot));
                }
                Piece::LocalSlot(node) => {
                    let node = self.view.store().get_node(*node).ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::ConstantEvaluation,
                            "Const-template fold returned a slot node absent from its TIR store.",
                        )
                    })?;
                    let TemplateIrNodeKind::Slot { placeholder } = &node.kind else {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::ConstantEvaluation,
                            "A selected local slot did not retain its slot node.",
                        )
                        .into());
                    };
                    projected.push(TemplatePiece::Slot(self.slot(placeholder)?));
                }
                Piece::InsertChild {
                    skip_parent_child_wrappers,
                    body,
                } => projected.push(TemplatePiece::InsertChild {
                    skip_parent_child_wrappers: *skip_parent_child_wrappers,
                    body: self.pieces(body, output, None)?,
                }),
                Piece::SuppliedGuard { key, body, .. } => {
                    projected.push(TemplatePiece::SuppliedGuard {
                        key: *key,
                        body: self.pieces(body, output, None)?,
                    });
                }
                Piece::Members(run) => {
                    projected.push(TemplatePiece::Splice(self.splice(run, output)?))
                }
                Piece::Member {
                    output,
                    inline,
                    body,
                    ..
                } => {
                    let output = *output;
                    projected.push(TemplatePiece::Member {
                        output: output.pattern_output(),
                        inline: *inline,
                        body: self.pieces(body, output, None)?,
                    });
                }
                Piece::Group {
                    output,
                    wrappers,
                    body,
                    ..
                } => {
                    let output = *output;
                    projected.push(TemplatePiece::Group {
                        output: output.pattern_output(),
                        wrappers: self.wrapper_set(*wrappers)?,
                        body: self.pieces(body, output, None)?,
                    });
                }
                Piece::SlotLoop {
                    key,
                    output: loop_output,
                    source,
                    item_path,
                    index_path,
                    body,
                    ..
                } => {
                    let source = self.pieces(source, *loop_output, None)?;
                    let body = self.pieces(body, output, None)?;
                    projected.push(TemplatePiece::SlotLoop {
                        key: *key,
                        output: loop_output.pattern_output(),
                        source,
                        bindings: TemplateLoopBindings {
                            item: item_path.is_some(),
                            index: index_path.is_some(),
                        },
                        body,
                    });
                }
                Piece::LoopItem { role, level } => projected.push(TemplatePiece::LoopItem {
                    role: *role,
                    level: *level,
                }),
                Piece::LoopIndex { role, level } => projected.push(TemplatePiece::LoopIndex {
                    role: *role,
                    level: *level,
                }),
            }
        }

        if !string_run.is_empty() {
            projected.push(TemplatePiece::Text(
                self.string_run(&mut string_run, run_has_structural),
            ));
        }
        Ok(projected)
    }

    /// Emits the pending text and structural run as one string value. Text-only runs coalesce
    /// into one interned text so plain wrappers keep their fast path.
    fn string_run(
        &mut self,
        string_run: &mut Vec<ConstStringPiece>,
        has_structural: bool,
    ) -> ConstStringValue {
        let strings = &mut *self.fold_context.string_table;
        if has_structural {
            // The anchors already establish presence for this run. A zero-byte text event
            // matters only in an otherwise empty run, never beside an anchor.
            string_run.retain(|piece| {
                !matches!(piece, ConstStringPiece::Text(text) if strings.resolve(*text).is_empty())
            });
            return ConstStringValue::Pieces(std::mem::take(string_run));
        }
        let mut text = String::new();
        for piece in string_run.drain(..) {
            if let ConstStringPiece::Text(text_id) = piece {
                text.push_str(strings.resolve(text_id));
            }
        }
        ConstStringValue::Text(strings.intern(&text))
    }

    /// A selected run becomes one completed collection of the enclosing construction's type.
    /// A replay-shared run still copies its members; an authored unique run moves them into
    /// publication without duplicating the membership.
    fn splice(
        &mut self,
        run: &mut std::rc::Rc<FoldedOrderedMembers>,
        output: ConstructionOutput,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        let members = if let Some(members) = std::rc::Rc::get_mut(run) {
            std::mem::take(members)
        } else {
            let shared: &FoldedOrderedMembers = run;
            let mut members = FoldedOrderedMembers {
                work: shared.work.clone(),
                ..Default::default()
            };
            reserve_ordered_members(&mut members, shared.values.len())?;
            members.values.extend_from_slice(&shared.values);
            members
        };
        let type_id = output.result_type();
        let value = publish_eager_ordered(
            self.fold_context.const_values,
            self.fold_context.string_table,
            ConstValueMetadata::resolved(
                type_id,
                self.view.root_template()?.span,
                crate::compiler_frontend::value_mode::ValueMode::ImmutableOwned,
            ),
            members,
        )?;
        if let Some(published_runs) = self.published_runs.as_deref_mut() {
            published_runs.push(value);
        }
        Ok(value)
    }

    /// Projects one slot occurrence and its nested wrapper contexts.
    fn slot(
        &mut self,
        placeholder: &TirSlotPlaceholder,
    ) -> Result<TemplateSlot<LocalLeaves>, ConstValueStoreError> {
        let default = match placeholder.default {
            Some(value) => {
                let (_, _, provenance) =
                    resolve_const_value(&*self.fold_context.const_values, value)?;
                let type_id = self
                    .fold_context
                    .const_values
                    .metadata(value)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::ConstantEvaluation,
                            "A slot fallback lost its constant metadata.",
                        )
                    })?
                    .type_id;
                Some(SlotDefault {
                    type_id,
                    value,
                    provenance,
                })
            }
            None => None,
        };
        Ok(TemplateSlot {
            key: placeholder.key,
            default,
            applied_child_wrappers: self.wrapper_set(placeholder.applied_child_wrapper_set)?,
            child_wrappers: self.wrapper_set(placeholder.child_wrapper_set)?,
            skip_parent_child_wrappers: placeholder.skip_parent_child_wrappers,
        })
    }

    /// Projects one wrapper-set reference list recursively through the parent's cycle guard.
    fn wrapper_set(
        &mut self,
        wrapper_set_id: Option<TemplateWrapperSetId>,
    ) -> Result<Vec<ConstTemplatePattern<LocalLeaves>>, ConstValueStoreError> {
        let Some(wrapper_set_id) = wrapper_set_id else {
            return Ok(Vec::new());
        };
        let wrapper_set = self
            .view
            .store()
            .get_wrapper_set(wrapper_set_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Const-template wrapper set is missing.",
                )
            })?;
        let mut wrappers = Vec::with_capacity(wrapper_set.wrappers.len());
        for reference in &wrapper_set.wrappers {
            let wrapper_view = self.view.wrapper(*reference)?;
            let prepared = if let Some(scope) = self.fold_context.source_scope {
                prepare_tir_view_with_source_scope(
                    &wrapper_view,
                    self.fold_context.expression_builder,
                    self.fold_context.const_values,
                    TemplatePreparationMode::ConstRequired,
                    scope,
                )?
            } else {
                prepare_tir_view(
                    &wrapper_view,
                    &*self.fold_context.expression_builder,
                    &*self.fold_context.const_values,
                    TemplatePreparationMode::ConstRequired,
                    self.fold_context.external_package_registry,
                )?
            };
            wrappers.push(
                project_const_template_view(
                    wrapper_view,
                    prepared,
                    self.fold_context,
                    self.visiting,
                    false,
                )?
                .template,
            );
        }
        Ok(wrappers)
    }
}
