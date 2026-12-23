//! Compile-time template folding over immutable, owner-bound semantic expressions.
//!
//! Exact prepared TIR views retain structural authority. Bindings share committed IDs;
//! the ordinary expression folder owns isolated replacement construction and fold refusal.

use crate::compiler_frontend::ast::const_eval::{
    BindingFold, BindingFoldResult, ConstantFoldError, ConstantFoldOutcome,
    ConstantFoldRefusalReason, ConstantValueFold, FoldRequirement, FoldServices, constant_fold,
    fold_expression_with_bindings, fold_value_with_constants,
};
use crate::compiler_frontend::ast::const_values::const_execution::{
    TirCollectionCapture, TirLiveItem, TirOrderedValue, reserve_fold_capacity,
};
use crate::compiler_frontend::ast::const_values::required_calls::has_deferred_required_call;
use crate::compiler_frontend::ast::const_values::store::{
    ConstAttemptCounters, ConstExecutionMeter, ConstStringValue, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::eval_expression::complete_required_const_calls_in_scope;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeContext;
use crate::compiler_frontend::ast::statements::match_patterns::MatchPattern;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBindingValue, TemplateFoldBinding,
};
use crate::compiler_frontend::ast::templates::tir::{
    FoldedConstTemplatePiece, TemplateIrNodeId, TemplateIrStore, TemplatePreparationMode,
    TemplateTirPhase, TirView, TirViewIdentity, prepare_tir_view,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::invalid_template_structure;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;

use rustc_hash::FxHashSet;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Executes required const calls in one TIR expression site at the moment the fold selects it.
///
/// WHAT: gives the const executor a callback at the exact selected expression site.
/// WHY: a template call inside a branch or loop body can only run with that site's active
///      bindings; pre-rewriting every collected site would execute inactive branches and fail
///      loop-body references before their bindings exist.
pub(crate) struct TirSiteInputs<'a> {
    pub(crate) expression_builder: &'a mut AstExpressionBuilder,
    pub(crate) const_values: &'a mut ConstValueStore,
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) source_scope: Option<&'a ScopeContext>,
    pub(crate) bindings: &'a [TemplateFoldBinding],
}

/// A selected header site owns its required-call attempt. A function body's sites share
/// the executing frame's access witnesses, bindings and budget.
pub(crate) enum TirCallExecution<'a> {
    Initializer {
        types: &'a TypeEnvironment,
        paths: &'a PathInternerFork,
        // Only non-entry proof is invariant across iterations. Selection,
        // bindings and emitted values are never shared.
        checked_skips: FxHashSet<(TirViewIdentity, TemplateIrNodeId, Option<TemplateIrNodeId>)>,
    },
    Body(&'a mut dyn RequiredCallSiteRewriter),
}

impl TirCallExecution<'_> {
    pub(super) fn body_rewriter(&mut self) -> Option<&mut dyn RequiredCallSiteRewriter> {
        match self {
            Self::Body(rewriter) => Some(&mut **rewriter),
            Self::Initializer { .. } => None,
        }
    }
}

/// A live site can transfer to an enclosing const catch instead of producing a value.
/// The interpreter retains the actual return/recovery; the fold only needs to unwind.
#[derive(Debug)]
pub(crate) enum FoldInterrupt {
    Error(TemplateError),
    Transferred,
}

impl<E> From<E> for FoldInterrupt
where
    TemplateError: From<E>,
{
    fn from(error: E) -> Self {
        Self::Error(error.into())
    }
}

pub(crate) type FoldStep<T> = Result<T, FoldInterrupt>;

/// `None` means the pattern did not match. A bare matching tag has zero bindings.
pub(crate) type PatternSelection = (
    Option<Vec<TemplateFoldBinding>>,
    SyntheticInterfaceProvenance,
);

/// An outer `Ok(None)` means evaluation transferred to a handler.
pub(crate) trait RequiredCallSiteRewriter {
    fn rewrite_site(
        &mut self,
        expression: ExprId,
        inputs: TirSiteInputs<'_>,
    ) -> Result<Option<ExprId>, ConstantFoldError>;

    fn capture_collection(
        &mut self,
        expression: ExprId,
        needs_items: bool,
        inputs: TirSiteInputs<'_>,
    ) -> Result<Option<TirCollectionCapture>, ConstantFoldError>;

    fn collection_item(
        &mut self,
        capture: &mut TirCollectionCapture,
        index: usize,
        span: Option<SourceSpan>,
        provenance: &SyntheticInterfaceProvenance,
        inputs: TirSiteInputs<'_>,
    ) -> Result<TirLiveItem, ConstantFoldError>;

    fn ordered_item(
        &mut self,
        value: TirOrderedValue,
        span: Option<SourceSpan>,
        provenance: &SyntheticInterfaceProvenance,
        inputs: TirSiteInputs<'_>,
    ) -> Result<TirLiveItem, ConstantFoldError>;

    fn capture_pattern(
        &mut self,
        expression: ExprId,
        pattern: &MatchPattern,
        provenance: &SyntheticInterfaceProvenance,
        inputs: TirSiteInputs<'_>,
    ) -> Result<Option<PatternSelection>, ConstantFoldError>;

    fn evaluate_ordered_site(
        &mut self,
        expression: ExprId,
        splice: bool,
        inputs: TirSiteInputs<'_>,
    ) -> Result<Option<(TirOrderedValue, usize, SyntheticInterfaceProvenance)>, ConstantFoldError>;

    fn append_ordered_members(
        &mut self,
        source: TirOrderedValue,
        count: usize,
        span: Option<SourceSpan>,
        destination: &mut Vec<TirOrderedValue>,
        inputs: TirSiteInputs<'_>,
    ) -> Result<(), ConstantFoldError>;

    fn seal_ordered_collection(
        &mut self,
        type_id: TypeId,
        items: Vec<TirOrderedValue>,
        provenance: SyntheticInterfaceProvenance,
        span: Option<SourceSpan>,
        inputs: TirSiteInputs<'_>,
    ) -> Result<TirOrderedValue, ConstantFoldError>;

    fn seal_ordered_string(
        &mut self,
        value: ConstStringValue,
        inputs: TirSiteInputs<'_>,
    ) -> Result<TirOrderedValue, ConstantFoldError>;
}

/// Byte and structural-piece ceilings supplied by a bounded consumer, with the charges already
/// accumulated against them.
///
/// WHY: a template loop can multiply one retained string far beyond the instruction budget. The
/// reducer checks these before reserving or appending output, so a bounded caller fails at the
/// owning budget instead of exhausting memory.
#[derive(Clone, Debug)]
pub(crate) struct TemplateOutputLimits {
    /// Remaining byte allowance for this fold.
    pub(crate) max_bytes: usize,
    /// Full byte ceiling that controls the remaining allowance.
    pub(crate) byte_limit: usize,
    /// Remaining structural-piece allowance for this fold.
    pub(crate) max_structural_pieces: usize,
    /// Full structural-piece ceiling that controls the remaining allowance.
    pub(crate) piece_limit: usize,
    pub(crate) span: Option<SourceSpan>,
    /// Charges accumulated by every reducer output state below this consumer.
    ///
    /// WHY: a loop folds each iteration into a fresh output state and wrappers add levels of
    /// their own. Per-state counters would restart at zero for each of them and let their
    /// combined output pass the consumer's ceiling.
    pub(crate) meter: Rc<TemplateOutputMeter>,
}

/// Running output totals for one bounded template fold.
///
/// WHAT: counts the bytes and structural pieces the reducer materialises for one consumer.
/// WHY: the charge must be cumulative across every iteration and nested level of that fold, while
/// each retained copy is still charged exactly once: the state that first materialises it pays,
/// and an enclosing state that concatenates the finished emission does not.
#[derive(Debug, Default)]
pub(crate) struct TemplateOutputMeter {
    pub(crate) retained_bytes: Cell<usize>,
    pub(crate) retained_pieces: Cell<usize>,
}

impl TemplateOutputMeter {
    /// Adds the bytes of one materialised copy and returns the fold's running total.
    pub(crate) fn charge_bytes(&self, bytes: usize) -> usize {
        let total = self.retained_bytes.get().saturating_add(bytes);
        self.retained_bytes.set(total);
        total
    }

    /// Adds retained pieces and returns the fold's running total.
    pub(crate) fn charge_pieces(&self, count: usize) -> usize {
        let total = self.retained_pieces.get().saturating_add(count);
        self.retained_pieces.set(total);
        total
    }
}

/// Shared work meter for one bounded const-execution template fold.
///
/// WHY: template loops can execute many low-output iterations. The reducer charges each iteration
/// to the same aggregate execution meter required calls use, so total work stays bounded even
/// when the output ceiling is never reached. Attempt and aggregate limits are read from that
/// shared meter rather than copied here.
#[derive(Clone, Debug)]
pub(crate) struct TemplateWorkBudget {
    pub(crate) meter: Rc<RefCell<ConstExecutionMeter>>,
    pub(crate) attempt: Rc<ConstAttemptCounters>,
    pub(crate) span: Option<SourceSpan>,
}

/// Folded membership owns its temporary module charge until published or discarded.
#[derive(Debug, Default)]
pub(crate) struct FoldedOrderedMembers {
    pub(crate) values: Vec<crate::compiler_frontend::ast::const_values::ConstValueId>,
    pub(crate) work: Option<TemplateWorkBudget>,
    pub(crate) charge:
        Option<crate::compiler_frontend::ast::const_values::store::ConstMemoryCharge>,
}

impl PartialEq for FoldedOrderedMembers {
    fn eq(&self, other: &Self) -> bool {
        self.values == other.values
    }
}

impl Eq for FoldedOrderedMembers {}

pub(crate) struct TirFoldContext<'a> {
    pub string_table: &'a mut StringTable,
    pub expression_builder: &'a mut AstExpressionBuilder,
    pub const_values: &'a mut ConstValueStore,
    /// Available at eager ordered value sites, which can ingest typed aggregates.
    pub(crate) eager_ordered_types: Option<&'a TypeEnvironment>,
    pub template_const_loop_iteration_limit: usize,
    /// Optional output ceiling for a bounded const-execution attempt.
    pub(crate) template_output_limits: Option<TemplateOutputLimits>,
    /// Optional work meter for a bounded const-execution template fold.
    pub(crate) template_work: Option<TemplateWorkBudget>,
    pub(crate) bindings: Vec<TemplateFoldBinding>,
    pub(crate) binding_charge:
        Option<crate::compiler_frontend::ast::const_values::store::ConstMemoryCharge>,
    pub(crate) source_scope: Option<&'a ScopeContext>,
    pub(crate) external_package_registry: Option<&'a ExternalPackageRegistry>,
    /// Optional executor callback for selected required-call expression sites.
    pub(crate) required_call_rewriter: Option<TirCallExecution<'a>>,
    /// Slot loops currently open in projected output.
    ///
    /// A projected lexical read records the level of the loop that declared its binding, so
    /// nested loops rebind each read to the right loop after publication.
    pub(crate) open_slot_loops: u32,
}

/// Structural no-output is distinct from an emitted empty string for parent wrappers.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TemplateEmission {
    NoOutput,
    Output(ConstStringValue),
    Collection {
        items: OrderedTemplateItems,
        collection_type: crate::compiler_frontend::datatypes::ids::TypeId,
        element_type: crate::compiler_frontend::datatypes::ids::TypeId,
        emitted_output: bool,
    },
}

impl TemplateEmission {
    pub(crate) fn emitted_output(&self) -> bool {
        match self {
            Self::NoOutput => false,
            Self::Output(_) => true,
            Self::Collection { emitted_output, .. } => *emitted_output,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum OrderedTemplateItems {
    Folded(FoldedOrderedMembers),
    Live(Vec<TirOrderedValue>),
}

/// Provenance follows only the exact selected emission path, never an ambient accumulator.
#[derive(Debug)]
pub(crate) struct TemplateFoldResult {
    pub(crate) emission: TemplateEmission,
    pub(crate) provenance: SyntheticInterfaceProvenance,
    pub(crate) projection_pieces: Option<Vec<FoldedConstTemplatePiece>>,
    /// Set when an operation inside the fold refused to produce text, so `emission` is empty.
    ///
    /// The consuming boundary owns the decision: a const-required context reports the refusal as
    /// its diagnostic, while a value context keeps the template for runtime materialization.
    pub(crate) refusal: Option<ConstantFoldRefusalReason>,
}

impl TemplateFoldResult {
    pub(crate) fn with_projection(
        emission: TemplateEmission,
        provenance: SyntheticInterfaceProvenance,
        projection_pieces: Option<Vec<FoldedConstTemplatePiece>>,
    ) -> Self {
        Self {
            emission,
            provenance,
            projection_pieces,
            refusal: None,
        }
    }

    pub(crate) fn with_refusal(mut self, refusal: Option<ConstantFoldRefusalReason>) -> Self {
        self.refusal = refusal;
        self
    }

    /// Converts a recorded refusal into the diagnostic a required-text boundary must report.
    ///
    /// WHAT: consumes the refusal and leaves the emission, provenance and projection pieces alone.
    /// WHY: every required-text boundary reports the same refusal diagnostic, while opportunistic
    ///      boundaries keep the result to materialize the template at runtime.
    pub(crate) fn take_required_diagnostic(&mut self) -> Option<DiagnosticDraft> {
        self.refusal
            .take()
            .map(ConstantFoldRefusalReason::into_draft)
    }
}
impl<'a> TirFoldContext<'a> {
    /// Required fragments and declarations can apply fixed receivers even inside String.
    pub(crate) fn for_initializer(
        mut self,
        types: &'a TypeEnvironment,
        paths: &'a PathInternerFork,
    ) -> Self {
        self.eager_ordered_types = Some(types);
        self.required_call_rewriter = Some(TirCallExecution::Initializer {
            types,
            paths,
            checked_skips: FxHashSet::default(),
        });
        self
    }

    /// Creates a fold context with an optional module registry but no active bindings or source scope.
    pub(crate) fn new(
        string_table: &'a mut StringTable,
        expression_builder: &'a mut AstExpressionBuilder,
        const_values: &'a mut ConstValueStore,
        external_package_registry: Option<&'a ExternalPackageRegistry>,
        template_const_loop_iteration_limit: usize,
    ) -> Self {
        Self {
            string_table,
            expression_builder,
            const_values,
            eager_ordered_types: None,
            external_package_registry,
            template_const_loop_iteration_limit,
            template_output_limits: None,
            template_work: None,
            bindings: Vec::new(),
            binding_charge: None,
            source_scope: None,
            required_call_rewriter: None,
            open_slot_loops: 0,
        }
    }
}

impl TirFoldContext<'_> {
    pub(crate) fn push_bindings(&mut self, bindings: Vec<TemplateFoldBinding>) -> FoldStep<usize> {
        let previous_len = self.bindings.len();
        reserve_fold_capacity(
            &mut self.bindings,
            bindings.len(),
            self.template_work.as_ref(),
            &mut self.binding_charge,
        )?;
        self.bindings.extend(bindings);
        Ok(previous_len)
    }

    /// The level of the open slot-loop item or capture bound to `path`.
    pub(crate) fn open_item_level(&self, path: PathId) -> Option<u32> {
        self.bindings
            .iter()
            .rev()
            .find(|binding| binding.path == path)
            .and_then(|binding| match binding.value {
                TemplateBindingValue::LoopItem { level } => Some(level),
                _ => None,
            })
    }

    pub(crate) fn restore_bindings(&mut self, previous_len: usize) {
        self.bindings.truncate(previous_len);
    }

    pub(super) fn ordered_site(
        &mut self,
    ) -> Option<(&mut dyn RequiredCallSiteRewriter, TirSiteInputs<'_>)> {
        let rewriter = self.required_call_rewriter.as_mut()?.body_rewriter()?;
        Some((
            rewriter,
            TirSiteInputs {
                expression_builder: self.expression_builder,
                const_values: self.const_values,
                string_table: self.string_table,
                source_scope: self.source_scope,
                bindings: &self.bindings,
            },
        ))
    }
}

pub(crate) fn resolve_fold_bindings_in_expression(
    mut expression: ExprId,
    fold_context: &mut TirFoldContext<'_>,
) -> FoldStep<BindingFoldResult> {
    if let Some(rewriter) = fold_context
        .required_call_rewriter
        .as_mut()
        .and_then(TirCallExecution::body_rewriter)
    {
        expression = rewriter
            .rewrite_site(
                expression,
                TirSiteInputs {
                    expression_builder: fold_context.expression_builder,
                    const_values: fold_context.const_values,
                    string_table: fold_context.string_table,
                    source_scope: fold_context.source_scope,
                    bindings: &fold_context.bindings,
                },
            )?
            .ok_or(FoldInterrupt::Transferred)?;
    }
    let original = fold_context.expression_builder.view(expression)?;
    if let ExpressionOperationView::Reference(path) = original.operation()
        && let Some(binding) = fold_context
            .bindings
            .iter()
            .rev()
            .find(|binding| binding.path == path)
        && let Some(value) = binding.value.folded()
    {
        // A binding is already a completed value. Preserve optional wrappers and nested
        // template identity rather than evaluating or reconstructing the bound root.
        fold_context.expression_builder.view(value)?;
        return Ok(BindingFoldResult {
            expression: value,
            refusal: None,
        });
    }
    let bindings = &fold_context.bindings;
    let mut resolved = if bindings.is_empty() {
        BindingFoldResult {
            expression,
            refusal: None,
        }
    } else {
        fold_expression_with_bindings(
            expression,
            fold_context.expression_builder,
            fold_context.const_values,
            fold_context.string_table,
            BindingFold::speculative(
                fold_context.source_scope,
                fold_context.external_package_registry,
            ),
            |path| {
                bindings
                    .iter()
                    .rev()
                    .find(|binding| binding.path == path)
                    .and_then(|binding| binding.value.folded())
            },
        )?
    };
    if let Some(TirCallExecution::Initializer { types, paths, .. }) =
        &fold_context.required_call_rewriter
        && let Some(scope) = fold_context.source_scope
        && !matches!(
            fold_context
                .expression_builder
                .view(resolved.expression)?
                .operation(),
            ExpressionOperationView::Template(_)
        )
        && has_deferred_required_call(resolved.expression, fold_context.expression_builder, scope)?
    {
        resolved.expression = complete_required_const_calls_in_scope(
            &fold_context.bindings,
            scope,
            fold_context.expression_builder.own(resolved.expression),
            types,
            fold_context.expression_builder,
            fold_context.const_values,
            fold_context.string_table,
            paths,
        )
        .map_err(ExpressionParseError::from)?
        .id();
    }
    Ok(resolved)
}

pub(crate) fn selected_pattern_captures_with_provenance(
    scrutinee: ExprId,
    pattern: &MatchPattern,
    store: &TemplateIrStore,
    fold_context: &mut TirFoldContext<'_>,
) -> FoldStep<PatternSelection> {
    if let Some(rewriter) = fold_context
        .required_call_rewriter
        .as_mut()
        .and_then(TirCallExecution::body_rewriter)
    {
        let source_provenance =
            expression_provenance(fold_context.expression_builder.view(scrutinee)?);
        let (captures, provenance) = rewriter
            .capture_pattern(
                scrutinee,
                pattern,
                &source_provenance,
                TirSiteInputs {
                    expression_builder: fold_context.expression_builder,
                    const_values: fold_context.const_values,
                    string_table: fold_context.string_table,
                    source_scope: fold_context.source_scope,
                    bindings: &fold_context.bindings,
                },
            )?
            .ok_or(FoldInterrupt::Transferred)?;
        return Ok((captures, source_provenance.union(&provenance)));
    }

    if matches!(pattern, MatchPattern::OptionPresentCapture { .. }) {
        let (capture, provenance) = selected_option_capture_payload_with_provenance(
            scrutinee,
            pattern,
            store,
            fold_context,
        )?;
        return Ok((capture.map(|capture| vec![capture]), provenance));
    }

    let resolved = resolve_fold_bindings_in_expression(scrutinee, fold_context)?.expression;
    let view = fold_context.expression_builder.view(resolved)?;
    let mut provenance = expression_provenance(view);
    let MatchPattern::Custom { tag, captures, .. } = pattern else {
        return Err(pattern_subject_not_const(view).into());
    };
    let ExpressionOperationView::Constant(id) = view.operation() else {
        return Err(pattern_subject_not_const(view).into());
    };
    if let Some(metadata) = fold_context.const_values.metadata(id) {
        provenance = provenance.union(&metadata.synthetic_interface_provenance);
    }
    let fields = match fold_context.const_values.payload(id) {
        Some(ConstValuePayload::Record(fields)) if tag.is_none() => fields,
        Some(ConstValuePayload::Choice {
            tag: actual,
            fields,
            ..
        }) => {
            if tag.is_some_and(|expected| expected != *actual) {
                return Ok((None, provenance));
            }
            fields
        }
        _ => return Err(pattern_subject_not_const(view).into()),
    };
    let common_count = if captures.iter().any(|capture| {
        matches!(
            capture.selector,
            crate::compiler_frontend::ast::statements::match_patterns::CaptureSelector::Payload(_)
        )
    }) {
        let types = fold_context
            .eager_ordered_types
            .ok_or_else(|| pattern_subject_not_const(view))?;
        let type_id = fold_context
            .const_values
            .metadata(id)
            .ok_or_else(|| pattern_subject_not_const(view))?
            .type_id;
        types
            .fields_for(type_id)
            .ok_or_else(|| pattern_subject_not_const(view))?
            .len()
    } else {
        0
    };
    let span = view.span();
    let mode = view.value_mode();
    let mut bindings = Vec::with_capacity(captures.len());
    for capture in captures {
        use crate::compiler_frontend::ast::statements::match_patterns::CaptureSelector;
        let index = match capture.selector {
            CaptureSelector::Common(index) => index,
            CaptureSelector::Payload(index) => common_count + index,
        };
        let path = capture.binding_path;
        let value = fields
            .get(index)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Missing selected constant field.",
                )
            })?
            .value;
        let metadata = fold_context.const_values.metadata(value).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Missing selected constant field metadata.",
            )
        })?;
        let type_id = metadata.type_id;
        let selected_provenance = metadata.synthetic_interface_provenance.clone();
        let expression = fold_context
            .expression_builder
            .constant(value, type_id, span, mode)?;
        let expression = fold_context
            .expression_builder
            .with_synthetic_interface_provenance(expression, selected_provenance.clone())?
            .id();
        provenance = provenance.union(&selected_provenance);
        bindings.push(TemplateFoldBinding {
            path,
            value: expression.into(),
        });
    }
    Ok((Some(bindings), provenance))
}

pub(crate) fn selected_option_capture_payload_with_provenance(
    scrutinee: ExprId,
    pattern: &MatchPattern,
    store: &TemplateIrStore,
    fold_context: &mut TirFoldContext<'_>,
) -> FoldStep<(Option<TemplateFoldBinding>, SyntheticInterfaceProvenance)> {
    let MatchPattern::OptionPresentCapture { binding_path, .. } = pattern else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "Template option-capture folding received a non-capture pattern.",
        )
        .into());
    };
    let resolved = resolve_fold_bindings_in_expression(scrutinee, fold_context)?.expression;
    let view = fold_context.expression_builder.view(resolved)?;
    let provenance = expression_provenance(view);
    let payload = match view.operation() {
        ExpressionOperationView::Constant(id) => match fold_context.const_values.payload(id) {
            Some(ConstValuePayload::OptionNone) => return Ok((None, provenance)),
            Some(ConstValuePayload::OptionSome(value) | ConstValuePayload::Coerced(value)) => {
                let metadata = fold_context.const_values.metadata(*value).ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Missing option capture constant.",
                    )
                })?;
                let value = *value;
                let type_id = metadata.type_id;
                let span = view.span();
                let mode = view.value_mode();
                fold_context
                    .expression_builder
                    .constant(value, type_id, span, mode)?
                    .id()
            }
            _ => return Err(pattern_subject_not_const(view).into()),
        },
        ExpressionOperationView::Coerce { value, .. } => {
            let constant = value
                .const_value_kind_with_template_classifier(
                    fold_context.const_values,
                    &mut |template| {
                        let reference = template.tir_reference;
                        let view = TirView::with_minimum_phase(
                            store,
                            reference.root,
                            reference.phase,
                            TemplateTirPhase::Composed,
                            reference.context,
                        )?;
                        Ok(prepare_tir_view(
                            &view,
                            fold_context.expression_builder,
                            fold_context.const_values,
                            TemplatePreparationMode::Value,
                            fold_context.external_package_registry,
                        )?
                        .facts
                        .final_value_kind)
                    },
                )?
                .is_compile_time_value();
            if !constant {
                return Err(pattern_subject_not_const(view).into());
            }
            value.id()
        }
        _ => return Err(pattern_subject_not_const(view).into()),
    };
    let provenance = provenance.union(&expression_provenance(
        fold_context.expression_builder.view(payload)?,
    ));
    Ok((
        Some(TemplateFoldBinding {
            path: *binding_path,
            value: payload.into(),
        }),
        provenance,
    ))
}

fn expression_provenance(expression: ExpressionView<'_>) -> SyntheticInterfaceProvenance {
    expression
        .occurrence_facts()
        .map_or_else(SyntheticInterfaceProvenance::empty, |facts| {
            facts.provenance.clone()
        })
}

fn pattern_subject_not_const(expression: ExpressionView<'_>) -> DiagnosticDraft {
    invalid_template_structure(
        InvalidTemplateStructureReason::TemplatePatternSubjectNotConst,
        expression.span(),
    )
}

/// One folded TIR condition operand.
///
/// WHAT: either the constant `Bool` the condition settled to, or the refusal that kept it
///       dynamic. Both carry the condition's synthetic provenance for the consuming node.
pub(crate) enum FoldedCondition {
    Selected {
        value: bool,
        provenance: SyntheticInterfaceProvenance,
    },
    Refused {
        reason: ConstantFoldRefusalReason,
        provenance: SyntheticInterfaceProvenance,
    },
}

/// Folds one `if` or `loop` condition through the shared constant engine.
///
/// WHAT: resolves fold bindings, folds the condition opportunistically, then reads the constant
///       `Bool` it settled to.
/// WHY: one owner serves both conditional forms, so a registered Core call in a condition folds
///      like any other fold operand, and a structural-text refusal keeps the template dynamic
///      instead of reporting the generic "condition is not const" structure error.
pub(crate) fn fold_condition_with_provenance(
    condition: ExprId,
    fallback_span: Option<SourceSpan>,
    not_constant: InvalidTemplateStructureReason,
    fold_context: &mut TirFoldContext<'_>,
) -> FoldStep<FoldedCondition> {
    let resolved = resolve_fold_bindings_in_expression(condition, fold_context)?;
    let mut provenance =
        expression_provenance(fold_context.expression_builder.view(resolved.expression)?);
    if let Some(reason) = resolved.refusal {
        return Ok(FoldedCondition::Refused { reason, provenance });
    }
    let folded = match constant_fold(
        resolved.expression,
        fold_context.expression_builder,
        fold_context.const_values,
        FoldServices::new(
            &mut *fold_context.string_table,
            fold_context.source_scope,
            fold_context.external_package_registry,
        ),
        FoldRequirement::Opportunistic,
    ) {
        Ok(
            ConstantFoldOutcome::Folded(expression) | ConstantFoldOutcome::NotConstant(expression),
        ) => expression,
        Ok(ConstantFoldOutcome::Refused { reason, .. }) => {
            return Ok(FoldedCondition::Refused { reason, provenance });
        }
        Err(
            ConstantFoldError::Diagnostic(diagnostic)
            | ConstantFoldError::NumericFailure(diagnostic),
        ) if diagnostic.code() != "MOTH-SYNTAX-0037" => resolved.expression,
        Err(error) => return Err(error.into()),
    };
    let view = fold_context.expression_builder.view(folded)?;
    // A condition which names a constant depends on whatever that constant was folded from.
    if let ExpressionOperationView::Constant(id) = view.operation()
        && let Some(metadata) = fold_context.const_values.metadata(id)
    {
        provenance.merge(&metadata.synthetic_interface_provenance);
    }
    let mut value = const_bool_value(view, fold_context.const_values);
    // An operand such as a written choice variant only materializes as constant content.
    if value.is_none()
        && let Some(types) = fold_context.eager_ordered_types
        && let ConstantValueFold::Value(content) = fold_value_with_constants(
            folded,
            fold_context.expression_builder,
            fold_context.const_values,
            FoldServices::new(
                &mut *fold_context.string_table,
                fold_context.source_scope,
                fold_context.external_package_registry,
            ),
            types,
            FoldRequirement::Opportunistic,
            |_| None,
        )?
        && let Some(ConstValuePayload::Bool(content)) = fold_context.const_values.payload(content)
    {
        value = Some(*content);
    }
    let view = fold_context.expression_builder.view(folded)?;
    let value = value
        .ok_or_else(|| invalid_template_structure(not_constant, view.span().or(fallback_span)))?;
    Ok(FoldedCondition::Selected { value, provenance })
}

/// The `Bool` a constant condition settles to, read through transparent coercion wrappers.
fn const_bool_value(condition: ExpressionView<'_>, constants: &ConstValueStore) -> Option<bool> {
    match condition.operation() {
        ExpressionOperationView::Constant(id) => {
            let mut payload = constants.payload(id);
            while let Some(ConstValuePayload::Coerced(value)) = payload {
                payload = constants.payload(*value);
            }
            if let Some(ConstValuePayload::Bool(value)) = payload {
                return Some(*value);
            }
            None
        }
        ExpressionOperationView::Coerce { value, .. } => const_bool_value(value, constants),
        _ => None,
    }
}
