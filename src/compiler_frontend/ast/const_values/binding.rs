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
    ConstMemoryCharge, ConstStringPiece, ConstStringValue, ConstTemplateValue, ConstValueId,
    ConstValueMetadata, ConstValuePayload, ConstValueStore, ConstValueStoreError,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionConstructionFailure, ExpressionOperationView,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeContext;
use crate::compiler_frontend::ast::templates::template::{
    Template, TemplateConstValueKind, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_control_flow::TemplateFoldBinding;
use crate::compiler_frontend::ast::templates::template_folding::{
    FoldedOrderedMembers, OrderedTemplateItems, TemplateEmission, TirFoldContext,
};
use crate::compiler_frontend::ast::templates::tir::insert_checks::{self, InsertChecks};
use crate::compiler_frontend::ast::templates::tir::{
    CapacityProofMode, ConstructionOutput, FoldedConstTemplatePiece, SlotValueContract,
    TemplateIrNodeKind, TemplatePreparation, TemplatePreparationMode, TemplatePreparationOutcome,
    TemplateSite, TemplateTirPhase, TirSlotSchema, TirView, collect_tir_slot_schema,
    fold_prepared_const_template_pattern, fold_prepared_template, prepare_tir_view,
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
    ConstTemplatePattern, LocalLeaves, LocalTemplateSites, SlotDefaultKind, SlotReceiver,
    SlotReceiverDefault, SlotReceiverValue, SlotValue, TemplateLoopBindings,
    TemplateOccurrenceSite, TemplatePatternKind, TemplatePiece, TemplateReceiverSite,
    TemplateSites, TemplateSlot,
};
use crate::compiler_frontend::folded_value::{resolve_const_value, resolve_const_value_charged};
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
pub(crate) struct ProjectedConstTemplateValue {
    pub(crate) kind: TemplateConstValueKind,
    pub(crate) pattern: Option<ConstTemplatePattern<LocalLeaves>>,
    /// Present with `pattern`.
    pub(crate) sites: Option<Box<LocalTemplateSites>>,
    check_charge: Option<ConstMemoryCharge>,
    pub(crate) local: Option<(ConstructionOutput, std::rc::Rc<TirSlotSchema>)>,
    pub(crate) folded: Option<ConstStringValue>,
    /// Occurrence-only emission fact, never part of the stored value.
    skipped_inline: bool,
    pub(crate) provenance: SyntheticInterfaceProvenance,
}

impl ProjectedConstTemplateValue {
    fn take_ingestion_occurrence(&mut self) -> Self {
        // Repeated occurrences share immutable ranges. Only the first row can
        // take responsibility for their new backing.
        Self {
            kind: self.kind,
            pattern: self.pattern.clone(),
            sites: self.sites.clone(),
            check_charge: self.check_charge.take(),
            local: self.local.clone(),
            folded: self.folded.clone(),
            skipped_inline: self.skipped_inline,
            provenance: self.provenance.clone(),
        }
    }
}

/// Collect templates in authored order and return the first authored operation that content
/// ingestion must refuse.
///
/// WHY: ingestion replaces the authored composite with stored content, so a later body walk sees
///      only the constant. A body-local constant or record field in a const body would otherwise
///      construct a value, such as a map, that the body cannot construct directly. Ingestion
///      never executes a builtin call, which a const-call argument classifier can still admit.
pub(in crate::compiler_frontend::ast) fn visit_ingestion_operands(
    root: ExprId,
    builder: &AstExpressionBuilder,
    const_body: bool,
    mut template_found: impl FnMut(&Template),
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
            template_found(template);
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
    if let Some(refusal) = visit_ingestion_operands(
        root,
        builder,
        scope.is_const_body(),
        |template| templates.push(template.clone()),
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
    let initializer = builder.view(root)?;
    let direct = matches!(
        initializer.operation(),
        ExpressionOperationView::Template(_)
    );

    let content =
        constants.ingest_view(initializer, type_environment, strings, &mut |template| {
            let identity = const_template_view(template, &store)?.identity();
            let projected = if direct {
                projections.remove(&identity)
            } else {
                projections
                    .get_mut(&identity)
                    .map(ProjectedConstTemplateValue::take_ingestion_occurrence)
            }
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Constant ingestion has no exact-view template projection.",
                )
            })?;
            const_template_value_from_projection(projected, template)
        })?;

    drop(store);
    // A local name may keep its authored initializer instead of rebuilding a
    // reference. Both forms consult the same committed contract at routing.
    if let Some(ConstValuePayload::Template { template, .. }) = constants.payload(content)
        && !template.pattern().checks.is_empty()
        && let ExpressionOperationView::Template(local) = builder.view(root)?.operation()
    {
        scope
            .template_ir_store
            .borrow_mut()
            .remember_insert_contract(local.tir_reference.root, content);
    }
    Ok(content)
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
            check_charge: projected.check_charge,
            provenance: projected.provenance,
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
                check_charge: projected.check_charge,
                kind: ConstValueKind::TemplateWrapper,
                folded: Some(folded),
                provenance: projected.provenance,
            })
        }

        // INVARIANT: `[in name]` helpers are composition inputs, not values. They keep their
        // public projection without a folded string.
        TemplateConstValueKind::SlotInsertHelper => Ok(ConstTemplateValue::Portable {
            template: Box::new(pattern),
            sites,
            check_charge: projected.check_charge,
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
#[allow(
    clippy::too_many_arguments,
    reason = "an initializer uses its caller’s captures while preparing and folding nested templates"
)]
pub(crate) fn complete_initializer_template(
    expression: ExprId,
    captures: &[TemplateFoldBinding],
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
    let paths_in_scope: Vec<_> = captures.iter().map(|binding| binding.path).collect();
    let preparation = super::resolver::prepare_required_template(
        &view,
        builder,
        constants,
        scope,
        TemplatePreparationMode::ConstRequired,
        &paths_in_scope,
    )?;
    let output = view.root_template()?.output;
    let open_schema = if preparation.facts.has_open_slots
        && preparation.outcome == TemplatePreparationOutcome::Foldable
    {
        Some(
            store
                .completed_slot_schema(reference.root, reference.context)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Open initializer lost its completed slot schema.",
                    )
                })?,
        )
    } else {
        None
    };
    if let Some(schema) = open_schema.filter(|schema| schema.needs_local_pattern(output)) {
        // Select declaration work once. The binder must see the completed
        // local pattern, not the source with its executable sites still live.
        let mut template = template.clone();
        let schema = std::rc::Rc::clone(schema);
        let mode = original.value_mode();
        let (limits, work) = standalone_template_budget(constants, template.span);
        let mut context = scope
            .new_tir_fold_context(strings, builder, constants)
            .for_initializer(types, paths);
        context.bindings.extend_from_slice(captures);
        context.template_output_limits = Some(limits);
        context.template_work = Some(work);
        let (checks, check_charge) = insert_checks::project(&view, &context)?;
        let mut pattern =
            fold_prepared_const_template_pattern(preparation, view.clone(), &mut context)?;
        // Publication records each selected ordered run's constant in authored order.
        // Rebuild must follow so local TIR reuses those ids instead of publishing the same
        // run again.
        let mut published_runs = Vec::new();
        let (published, sites) = assemble_const_template_pattern(
            &view,
            checks,
            &mut pattern.pieces,
            &mut context,
            &mut pattern.provenance,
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
                type_environment: types,
                path_fork: paths,
            },
        )?;
        // The rebuilt root keeps the authored receiving contract, including guard ancestry
        // whose only occurrence the fold selected away.
        if !schema.declarations.is_empty() {
            store
                .set_slot_declarations(template.tir_reference.root, schema.declarations.as_slice());
        }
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
                check_charge,
                // The completed expression already carries the pattern's dependencies.
                provenance: SyntheticInterfaceProvenance::empty(),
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
    fold_context.bindings.extend_from_slice(captures);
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
            check_charge: None,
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
        && (schema.needs_local_pattern(root.output)
            || kind == TemplateConstValueKind::SlotInsertHelper
                && prepared.facts.has_escaped_insert_helpers)
    {
        // Same-module application keeps the authored construction. Publication reads the
        // pattern, whose selected runs publish under one standalone template budget.
        let local = (root.output, std::rc::Rc::clone(schema));
        let (limits, work) = standalone_template_budget(fold_context.const_values, root.span);
        let outer_limits = fold_context.template_output_limits.replace(limits);
        let outer_work = fold_context.template_work.replace(work);
        let projected = project_const_template_view(view.clone(), prepared, fold_context, false);
        fold_context.template_output_limits = outer_limits;
        fold_context.template_work = outer_work;
        let projected = projected?;
        return Ok(ProjectedConstTemplateValue {
            kind,
            sites: Some(projected.sites),
            pattern: Some(projected.template),
            check_charge: projected.check_charge,
            local: Some(local),
            folded: None,
            skipped_inline: false,
            provenance: projected.provenance,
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
            check_charge: None,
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
        check_charge: projected.check_charge,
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
    keeps_folded_string: bool,
) -> Result<ProjectedTemplateView, ConstValueStoreError> {
    let (checks, check_charge) = insert_checks::project(&view, fold_context)?;
    let mut pattern = fold_prepared_const_template_pattern(prepared, view.clone(), fold_context)?;
    let mut folded_provenance = SyntheticInterfaceProvenance::empty();
    let (template, sites) = assemble_const_template_pattern(
        &view,
        checks,
        &mut pattern.pieces,
        fold_context,
        &mut pattern.provenance,
        keeps_folded_string.then_some(&mut folded_provenance),
        None,
    )?;

    Ok(ProjectedTemplateView {
        template: ConstTemplatePattern {
            folded_provenance,
            ..template
        },
        sites,
        check_charge,
        emission: pattern.emission,
        provenance: pattern.provenance,
    })
}

/// Assemble one stored pattern from the selected pieces of its exact view.
///
/// WHAT: names the view's kind and output, records one receiver per authored key from its
///       schema, and projects pieces. Returns the declaration sites read from the same schema.
/// WHY: the module-constant projection and the open-initializer path select pieces differently,
///      but both publish the same pattern for the same view. Diagnostics at a later application
///      label the sites, including in another module.
///      The open-initializer caller also records each published ordered run in authored order
///      so its local TIR rebuild can reuse the id instead of publishing the run again.
fn assemble_const_template_pattern(
    view: &TirView<'_>,
    checks: InsertChecks,
    pieces: &mut [FoldedConstTemplatePiece],
    fold_context: &mut TirFoldContext<'_>,
    provenance: &mut SyntheticInterfaceProvenance,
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
        None => std::rc::Rc::new(collect_tir_slot_schema(view.store(), view.root_ref())?),
    };
    let receivers = schema.ordered_receivers(fold_context.string_table);
    let mut declaration = template.declaration_site.unwrap_or(TemplateSite {
        span: template.span,
        owner: None,
    });
    // A stored insert's useful declaration is its authored keyword, not the opening bracket.
    // Rebuilt imports have no local keyword site and retain their original donor instead.
    if matches!(kind, TemplatePatternKind::SlotInsert(_))
        && let Some(span) = view.store().slot_insert_directive_span(view.root_ref())
    {
        declaration.span = Some(span);
    }
    let site_owners = view.store().site_owners();
    // Each receiver keeps its own owner, so composing a local declaration with an imported
    // wrapper still labels the imported slot in downstream diagnostics.
    use crate::compiler_frontend::ast::templates::tir::TirSlotDeclaration as Authored;
    use crate::compiler_frontend::folded_template::SlotDeclaration;
    let indices: FxHashMap<_, _> = receivers
        .iter()
        .enumerate()
        .map(|(i, (key, _))| (*key, i))
        .collect();
    let mut declarations = Vec::with_capacity(schema.declarations.len());
    let mut locations = Vec::with_capacity(schema.declarations.len());
    for &event in &schema.declarations {
        let (declaration, site) = match event {
            Authored::Guard {
                key,
                receiver,
                inherited,
            } => (
                SlotDeclaration::Guard {
                    receiver: indices[&key],
                    fixed: (!inherited).then(|| receiver.output.pattern_output()),
                },
                receiver.site(),
            ),
            Authored::Read {
                fallback,
                key,
                receiver,
                inherited,
            } => (
                SlotDeclaration::Read {
                    fallback: fallback.map(ConstructionOutput::pattern_output),
                    receiver: indices[&key],
                    inherited,
                    declares_default: receiver
                        .value()
                        .is_some_and(|value| value.default.is_some_and(|d| !d.implied)),
                },
                receiver.site(),
            ),
            Authored::EndGuard => (
                SlotDeclaration::EndGuard,
                TemplateSite {
                    span: None,
                    owner: None,
                },
            ),
        };
        declarations.push(declaration);
        locations.push(TemplateOccurrenceSite {
            span: site.span,
            owner: site.owner.map(|owner| site_owners.handle(owner)),
        });
    }
    let sites = Box::new(TemplateSites {
        declaration: declaration.span,
        checks: checks.sites,
        declarations: locations.into_boxed_slice(),
        receivers: receivers
            .iter()
            .map(|(_, receiving)| {
                let site = receiving.site();
                TemplateReceiverSite {
                    default: receiving
                        .value()
                        .and_then(|v| v.default)
                        .filter(|d| !d.implied)
                        .map(|d| TemplateOccurrenceSite {
                            span: d.site.span,
                            owner: d.site.owner.map(|owner| site_owners.handle(owner)),
                        }),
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
        published_runs,
    };
    let pieces = projection.pieces(pieces, output, folded_provenance)?;
    let formatted_insert =
        matches!(kind, TemplatePatternKind::SlotInsert(_)) && template.supplies_formatted_text();
    let pattern = ConstTemplatePattern {
        kind,
        checks: checks.checks,
        output: output.pattern_output(),
        declarations,
        receivers: receivers
            .into_iter()
            .map(|(key, receiving)| {
                Ok(SlotReceiver {
                    replay_condition: schema.receiver_replay_condition(&key),
                    key,
                    output: receiving.output.pattern_output(),
                    consumes_value: receiving.consumes_value(),
                    value: receiving
                        .value()
                        .map(|value| projection.receiver_value(value, provenance))
                        .transpose()?,
                })
            })
            .collect::<Result<_, ConstValueStoreError>>()?,
        pieces,
        formatted_insert,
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
    check_charge: Option<ConstMemoryCharge>,
    emission: TemplateEmission,
    provenance: SyntheticInterfaceProvenance,
}

/// Borrowed services for projecting one folded piece list into the stored pattern.
///
/// WHAT: groups text and structural runs into one string value, publishes each selected ordered
///       run, projects slot occurrences and recursively projects nested bodies.
/// WHY: a body is authored composition, not rendered text, so it keeps the piece boundaries an
///      application needs to resolve guards and route members again. One recursion owns the outer
///      template and every body.
struct PatternProjection<'p, 'v, 'f, 'c> {
    view: &'p TirView<'v>,
    fold_context: &'f mut TirFoldContext<'c>,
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
            if !string_run.is_empty() && !matches!(piece, Piece::Text(_) | Piece::Anchor(_)) {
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
                Piece::Anchor(anchor) => {
                    string_run.push(anchor.clone());
                    run_has_structural = true;
                }
                Piece::Provenance(provenance) => {
                    if let Some(folded_provenance) = folded_provenance.as_deref_mut() {
                        folded_provenance.merge(provenance);
                    }
                    projected.push(TemplatePiece::Provenance(provenance.clone()));
                }
                Piece::Slot {
                    source,
                    selected_default,
                } => {
                    let TemplateIrNodeKind::Slot { placeholder } =
                        &self.view.effective_node(*source)?.kind
                    else {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::ConstantEvaluation,
                            "A projected slot did not retain its slot node.",
                        )
                        .into());
                    };
                    // Only collecting slots own an occurrence default. The folded
                    // companion depends on what actually rendered, not hidden reads.
                    let default = if placeholder.parameter.is_none()
                        || *selected_default && folded_provenance.is_some()
                    {
                        placeholder
                            .default
                            .map(|id| self.slot_default(id))
                            .transpose()?
                    } else {
                        None
                    };
                    if *selected_default
                        && let Some(folded_provenance) = folded_provenance.as_deref_mut()
                        && let Some(default) = &default
                    {
                        folded_provenance.merge(&default.provenance);
                    }
                    let default = default.filter(|_| placeholder.parameter.is_none());
                    projected.push(TemplatePiece::Slot(TemplateSlot {
                        key: placeholder.key,
                        default,
                    }));
                }
                Piece::InsertValue { whole, value } => projected.push(TemplatePiece::InsertValue {
                    whole: *whole,
                    value: value.clone(),
                }),
                Piece::InsertChild { body } => projected.push(TemplatePiece::InsertChild {
                    body: self.pieces(body, output, None)?,
                }),
                Piece::InsertControl { body } => projected.push(TemplatePiece::InsertControl {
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
                    escape_html,
                    body,
                    ..
                } => {
                    let output = *output;
                    projected.push(TemplatePiece::Group {
                        output: output.pattern_output(),
                        escape_html: *escape_html,
                        body: self.pieces(body, output, folded_provenance.as_deref_mut())?,
                    });
                }
                Piece::SlotLoop {
                    key,
                    output: loop_output,
                    source,
                    item_path,
                    index_path,
                    value_lane,
                    step,
                    body,
                    ..
                } => {
                    let source =
                        self.pieces(source, loop_output.slot_loop_source(*value_lane), None)?;
                    let body = self.pieces(body, output, None)?;
                    projected.push(TemplatePiece::SlotLoop {
                        key: *key,
                        output: loop_output.pattern_output(),
                        source,
                        bindings: TemplateLoopBindings {
                            item: item_path.is_some(),
                            index: index_path.is_some(),
                        },
                        value_lane: *value_lane,
                        step: *step,
                        body,
                    });
                }
                Piece::LoopHead {
                    output: aggregate_output,
                    aggregate,
                    wrapper,
                    ..
                } => projected.push(TemplatePiece::LoopHead {
                    output: aggregate_output.pattern_output(),
                    aggregate: self.pieces(
                        aggregate,
                        *aggregate_output,
                        folded_provenance.as_deref_mut(),
                    )?,
                    wrapper: self.pieces(wrapper, output, folded_provenance.as_deref_mut())?,
                }),
                Piece::LoopAggregate => projected.push(TemplatePiece::LoopAggregate),
                Piece::BindingTest {
                    read, test, body, ..
                } => projected.push(TemplatePiece::BindingTest {
                    read: read.clone(),
                    test: test
                        .try_map(
                            |&(_, type_id)| Ok::<_, std::convert::Infallible>(type_id),
                            |constant| Ok(constant.clone()),
                            |&tag| Ok(tag),
                        )
                        .unwrap_or_else(|never| match never {}),
                    body: self.pieces(body, output, None)?,
                }),
                Piece::LoopItem { role, read } => projected.push(TemplatePiece::LoopItem {
                    role: *role,
                    read: read.clone(),
                }),
                Piece::LoopIndex {
                    role,
                    level,
                    coerced,
                } => projected.push(TemplatePiece::LoopIndex {
                    role: *role,
                    level: *level,
                    coerced: *coerced,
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

    /// Projects one stored default with its structural provenance.
    fn receiver_value(
        &self,
        contract: &SlotValueContract,
        provenance: &mut SyntheticInterfaceProvenance,
    ) -> Result<SlotReceiverValue<LocalLeaves>, ConstValueStoreError> {
        let default = if let Some(default) = contract.default {
            let limits = self.fold_context.template_output_limits.as_ref();
            let charge = |bytes| -> Result<(), ConstValueStoreError> {
                if let Some(limits) = limits {
                    limits.charge_bytes(bytes)?;
                }
                Ok(())
            };
            let (_, _, facts) =
                resolve_const_value_charged(self.fold_context.const_values, default.value, charge)?;
            if !facts.is_subset_of(provenance) {
                charge(provenance.union_allocation_bytes(&facts))?;
                provenance.merge(&facts);
            }
            charge(std::mem::size_of::<SlotReceiverDefault<LocalLeaves>>())?;
            let kind = match default.author {
                Some(author) => SlotDefaultKind::Authored(self.view.store().default_origin(author)),
                None if default.implied => SlotDefaultKind::Implied,
                None => SlotDefaultKind::Local,
            };
            Some(Box::new(SlotReceiverDefault {
                value: default.value,
                provenance: facts,
                kind,
            }))
        } else {
            None
        };
        Ok(SlotReceiverValue {
            type_id: contract.type_id,
            body: contract.body.map(ConstructionOutput::pattern_output),
            default,
        })
    }

    fn slot_default(
        &self,
        value: ConstValueId,
    ) -> Result<SlotValue<LocalLeaves>, ConstValueStoreError> {
        let (_, _, provenance) = resolve_const_value(&*self.fold_context.const_values, value)?;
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
        Ok(SlotValue {
            type_id,
            value,
            provenance,
        })
    }
}
