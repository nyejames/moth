//! Shared template folding helpers for AST finalization.
//!
//! WHAT: Provides common template folding utilities used by both AST node
//! normalization and module constant normalization.
//!
//! WHY: Consolidates duplicated template folding logic to ensure consistent
//! behavior across all normalization contexts.

use crate::compiler_frontend::ast::const_values::const_execution::publish_eager_ordered;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringValue, ConstValueId, ConstValueMetadata, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::module_ast::finalization::normalize_ast::TemplateNormalizationError;
use crate::compiler_frontend::ast::templates::template::Template;
use crate::compiler_frontend::ast::templates::template_folding::{
    OrderedTemplateItems, TemplateEmission, TirFoldContext,
};
use crate::compiler_frontend::ast::templates::tir::{
    RuntimeTemplateReason, TemplateIrStore, TemplatePreparation, TemplatePreparationMode,
    TemplatePreparationOutcome, TemplateTirPhase, TirView, fold_prepared_template,
    prepare_tir_view,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::{CompilerStage, InvalidTemplateStructureReason};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use crate::compiler_frontend::value_mode::ValueMode;
use std::cell::RefCell;
use std::rc::Rc;

/// A prepared template finishes as a folded value, runtime proof or structural helper.
pub(super) enum FinalizedTemplateValue {
    Folded(Option<ConstStringValue>, SyntheticInterfaceProvenance),
    /// An ordered construction, such as the body of an optional value.
    FoldedCollection(ConstValueId, SyntheticInterfaceProvenance),
    Runtime(TemplatePreparation),
    Structural(InvalidTemplateStructureReason),
}

/// Prepares and finalizes one exact template value for its owning boundary.
pub(super) fn finalize_template_value(
    template: &Template,
    fold_inputs: TemplateValueFinalizationInputs<'_, '_>,
    preparation_mode: TemplatePreparationMode,
) -> Result<FinalizedTemplateValue, TemplateNormalizationError> {
    let reference = &template.tir_reference;

    if !reference.phase.is_at_least(TemplateTirPhase::Composed) {
        return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
            "AST finalization template folding requires Composed-or-later TIR, but root {} is at phase {}.",
            reference.root, reference.phase
        ))
        .into());
    }

    let store_handle = Rc::clone(fold_inputs.template_ir_store);

    increment_ast_counter(AstCounter::TirFinalizationFoldAttempts);

    let store = store_handle.borrow();
    let view = TirView::with_minimum_phase(
        &store,
        reference.root,
        reference.phase,
        TemplateTirPhase::Composed,
        reference.context,
    )?;
    if let Some(kind) = store.stored_template_kind(*reference) {
        return Ok(FinalizedTemplateValue::Structural(kind.escape_reason()));
    }

    // Preparation validates and classifies the exact view before reducer
    // folding. Its compact result is the sole final-value decision source.
    let preparation = prepare_tir_view(
        &view,
        fold_inputs.expression_builder,
        fold_inputs.const_values,
        preparation_mode,
        fold_inputs.external_package_registry,
    )?;
    if let Some(kind) = preparation.stored_template_kind() {
        return Ok(FinalizedTemplateValue::Structural(kind.escape_reason()));
    }
    if matches!(preparation.outcome, TemplatePreparationOutcome::Runtime(_)) {
        return Ok(FinalizedTemplateValue::Runtime(preparation));
    }
    let fold_preparation = preparation;

    let mut fold_context = TirFoldContext::new(
        fold_inputs.string_table,
        fold_inputs.expression_builder,
        fold_inputs.const_values,
        fold_inputs.external_package_registry,
        fold_inputs.template_const_loop_iteration_limit,
    );
    // A text root can still own an ordered site, such as a slot-loop source whose elements are
    // typed aggregates.
    fold_context.eager_ordered_types = Some(fold_inputs.types);
    let mut result = fold_prepared_template(&fold_preparation, view, &mut fold_context)?;
    if let Some(diagnostic) = result.take_required_diagnostic() {
        if matches!(preparation_mode, TemplatePreparationMode::ConstRequired) {
            return Err(diagnostic.into());
        }

        let mut runtime_preparation = fold_preparation;
        runtime_preparation.outcome =
            TemplatePreparationOutcome::Runtime(RuntimeTemplateReason::RuntimeExpression);
        return Ok(FinalizedTemplateValue::Runtime(runtime_preparation));
    }
    let provenance = result.provenance;
    let finalized = match result.emission {
        TemplateEmission::NoOutput => FinalizedTemplateValue::Folded(None, provenance),
        TemplateEmission::Output(output) => {
            FinalizedTemplateValue::Folded(Some(output), provenance)
        }
        TemplateEmission::Collection {
            items: OrderedTemplateItems::Folded(items),
            collection_type,
            ..
        } => {
            let metadata = ConstValueMetadata::resolved(
                collection_type,
                template.span,
                ValueMode::ImmutableOwned,
            );
            let value = publish_eager_ordered(
                fold_inputs.const_values,
                fold_inputs.string_table,
                metadata,
                items,
            )?;
            FinalizedTemplateValue::FoldedCollection(value, provenance)
        }
        TemplateEmission::Collection { .. } => {
            return Err(
                crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                    crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                    "live ordered members reached template finalization",
                )
                .into(),
            );
        }
    };
    increment_ast_counter(AstCounter::TemplatesFoldedDuringFinalization);
    increment_ast_counter(AstCounter::TirFinalizationFoldSuccesses);
    Ok(finalized)
}

/// Inputs for finalization-time template folding.
///
/// WHAT: bundles the string interner, loop policy and TIR ownership handle needed
/// to build the exact finalization view and run one fold operation.
/// WHY: finalization owns the module-store handle while the active `TirView`
/// carries structural authority through preparation and folding.
pub(super) struct TemplateValueFinalizationInputs<'store, 'strings> {
    pub(super) string_table: &'strings mut StringTable,
    pub(super) template_const_loop_iteration_limit: usize,
    pub(super) template_ir_store: &'store Rc<RefCell<TemplateIrStore>>,
    pub(super) external_package_registry: Option<&'store ExternalPackageRegistry>,
    pub(super) types: &'store TypeEnvironment,
    pub(super) expression_builder: &'strings mut AstExpressionBuilder,
    pub(super) const_values: &'strings mut ConstValueStore,
}
