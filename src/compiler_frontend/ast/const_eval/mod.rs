//! Conservative constant folding over the phase-owned expression DAG.
//!
//! Operations execute their retained resolved domains against borrowed constant content.
//! Fold output stays producer-local until the complete root is accepted; refusal retains
//! the original root and never publishes an intermediate constant or expression row.
mod external_calls;

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValueCandidate, ConstValueField, ConstValueId,
    ConstValueMetadata, ConstValuePayload, ConstValueStore, ConstValueStoreError,
    StagedValueBudget,
};
use crate::compiler_frontend::ast::expressions::expression_kind::Operator;
use crate::compiler_frontend::ast::expressions::expression_rpn::{
    ResolvedComparisonOperation, ResolvedNumericOperation, ResolvedOperation, ResolvedOperationKind,
};
use crate::compiler_frontend::ast::expressions::expression_store::*;
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::expressions::expression_types::{
    FallibleHandling, ResolvedCastEvidence,
};
use crate::compiler_frontend::ast::expressions::failure_facts::ExpressionFailureFacts;
use crate::compiler_frontend::ast::field_access::project_explicit_const_record_field;
use crate::compiler_frontend::ast::statements::value_production::expression_build::commit_constant_result_block;
use crate::compiler_frontend::ast::statements::value_production::types::ValueBlock;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template_folding::TemplateWorkBudget;
use crate::compiler_frontend::builtins::casts::policies::BuiltinCastError;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::builtins::casts::{BuiltinCastLiteral, apply_builtin_cast_policy};
use crate::compiler_frontend::compiler_errors::{InfrastructureErrors, InfrastructureFailure};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::GeneratedLinkReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, InvalidCastReason,
};
pub(crate) use crate::compiler_frontend::datatypes::const_budget::{
    ConstBudgetCategory, ConstBudgetUnit,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::datatypes::number::{NumberArithmeticError, NumberValue};
use crate::compiler_frontend::datatypes::numeric_operators::{
    NumericComparisonDomain, NumericOperator,
};
use crate::compiler_frontend::datatypes::numeric_power;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::external_packages::{
    ExternalConstEvalOp, ExternalPackageRegistry, TextConstEvalOp,
};
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use crate::compiler_frontend::paths::generated_link::{generated_link_target, is_generated_key};
use crate::compiler_frontend::source::FrozenIdentityHandle;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarClass, FixedScalarValue};
use moth_lexical::numeric::precision::BinaryFloatPrecision;
use std::borrow::Cow;

#[derive(Debug)]
pub(crate) enum ConstantFoldError {
    Diagnostic(DiagnosticDraft),
    NumericFailure(DiagnosticDraft),
    /// A bound refused evaluation. Every evaluation path surfaces this as an error: speculative
    /// binding folds never swallow a budget refusal, so it always reaches the module build.
    Budget(ConstBudgetExhaustion),
    Infrastructure(Box<InfrastructureErrors>),
}

/// One active const call site and the source domain that owns its span.
#[derive(Clone, Debug)]
pub(crate) struct OwnedConstCallSite {
    pub span: SourceSpan,
    /// `None` keeps a consumer-local call site from inheriting a provider body's owner during unwind.
    pub owner: Option<FrozenIdentityHandle>,
}

/// One typed budget refusal with the effective limit and the setting that raises it.
#[derive(Clone, Debug)]
pub(crate) struct ConstBudgetExhaustion {
    pub category: ConstBudgetCategory,
    pub unit: ConstBudgetUnit,
    pub limit: u64,
    pub setting: Option<&'static str>,
    /// Innermost source location that spent the allowance.
    pub span: Option<SourceSpan>,
    /// Declaring-domain owner of `span`, when the allowance was spent in a provider body.
    pub span_owner: Option<FrozenIdentityHandle>,
    /// Active const-call sites, outermost first, retained for required diagnostics.
    pub call_chain: Vec<OwnedConstCallSite>,
}

impl ConstBudgetExhaustion {
    pub(crate) fn into_diagnostic(self) -> DiagnosticDraft {
        debug_assert_eq!(
            self.category,
            self.unit.category(),
            "a budget refusal must charge its unit to the category that owns it"
        );
        let reason = match (self.unit.category(), self.setting) {
            (ConstBudgetCategory::Memory, Some(_)) => {
                CompileTimeEvaluationErrorReason::ConstMemoryLimitExceeded
            }
            (ConstBudgetCategory::Work, Some(_)) => {
                CompileTimeEvaluationErrorReason::ConstWorkLimitExceeded
            }
            _ => CompileTimeEvaluationErrorReason::ConstHardSafetyLimitExceeded,
        };
        // The effective limit is known for fixed safety bounds too, so it always becomes the
        // typed `limit` fact. The compact family has no fact word left for `unit`: its four-word
        // fact area already holds reason, operation, numeric type and limit. The renderer can
        // therefore keep the hard-limit sentence generic rather than printing a bare count.
        let effective_limit = usize::try_from(self.limit).ok();
        let mut diagnostic = choices_control_flow::compile_time_evaluation_error_with_limit(
            reason,
            None,
            effective_limit,
            self.span,
        );
        if let Some(owner) = self.span_owner {
            diagnostic = diagnostic.with_primary_frozen_identity_handle(owner);
        }
        for site in self.call_chain.into_iter().rev() {
            let index = diagnostic.label_count();
            diagnostic =
                diagnostic.with_label(Some(site.span), Some(LabelDraftMessage::ConstCallSite));
            if let Some(owner) = site.owner {
                diagnostic = diagnostic.with_label_frozen_identity_handle(index, owner);
            }
        }
        diagnostic
    }
}

#[derive(Debug)]
pub(crate) enum ConstantFoldOutcome {
    Folded(ExprId),
    NotConstant(ExprId),
    Refused {
        root: ExprId,
        reason: ConstantFoldRefusalReason,
    },
}

/// The result of folding an expression for its value alone; no expression row is written.
#[derive(Debug)]
pub(crate) enum ConstantValueFold {
    Value(ConstValueId),
    NotConstant,
    Refused(ConstantFoldRefusalReason),
}

#[derive(Debug)]
pub(crate) enum ConstantFoldRefusalReason {
    StructuralTextUnavailable(DiagnosticDraft),
    EvaluationOutputBoundExceeded(DiagnosticDraft),
    /// The operation failed only after substituting a template binding.
    NumericFailure(DiagnosticDraft),
    /// A supported cast failed on a substituted value or in an active const catch.
    CastConversion {
        error: BuiltinCastError,
        source: TypeId,
        target: TypeId,
        span: Option<SourceSpan>,
    },
}

impl ConstantFoldRefusalReason {
    pub(crate) fn into_draft(self) -> DiagnosticDraft {
        match self {
            Self::StructuralTextUnavailable(diagnostic)
            | Self::EvaluationOutputBoundExceeded(diagnostic)
            | Self::NumericFailure(diagnostic) => diagnostic,
            Self::CastConversion {
                source,
                target,
                span,
                ..
            } => calls_data::invalid_cast(
                InvalidCastReason::BuiltinCastFailedInConst,
                Some(source),
                Some(target),
                span,
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FoldRequirement {
    Required,
    Opportunistic,
}

/// Shared borrowed services supplied to every expression-folding entry point.
pub(crate) struct FoldServices<'a> {
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) scope: Option<&'a ScopeContext>,
    pub(crate) registry: Option<&'a ExternalPackageRegistry>,
    recover_cast_failure: bool,
    comparison_work: Option<&'a TemplateWorkBudget>,
}

impl<'a> FoldServices<'a> {
    pub(crate) fn new(
        string_table: &'a mut StringTable,
        scope: Option<&'a ScopeContext>,
        registry: Option<&'a ExternalPackageRegistry>,
    ) -> Self {
        Self {
            string_table,
            scope,
            registry,
            recover_cast_failure: false,
            comparison_work: None,
        }
    }

    pub(crate) fn recover_cast_failure(mut self, recover: bool) -> Self {
        self.recover_cast_failure = recover;
        self
    }

    pub(crate) fn comparison_work(mut self, work: &'a TemplateWorkBudget) -> Self {
        self.comparison_work = Some(work);
        self
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConstStringRequirement {
    EqualityComparison,
    CastOrParse,
    CompileTimeMapKey,
    DuplicateKeyValidation,
    ExternalCall,
    CharacterObservation,
}

impl ConstStringRequirement {
    fn operation_name(self) -> &'static str {
        match self {
            Self::EqualityComparison => "string equality comparison",
            Self::CastOrParse => "string cast or parse",
            Self::CompileTimeMapKey => "compile-time map key",
            Self::DuplicateKeyValidation => "duplicate map-key validation",
            Self::ExternalCall => "Core Text operation",
            Self::CharacterObservation => "character access",
        }
    }
}

/// Returns the operation for a registered infallible host call. The operation's slot table
/// owns the result arity; materialisation checks it against the call's success types.
pub(crate) fn registered_external_const_eval_op(
    expression: ExpressionView<'_>,
    registry: Option<&ExternalPackageRegistry>,
) -> Option<ExternalConstEvalOp> {
    let ExpressionOperationView::Call(call) = expression.operation() else {
        return None;
    };
    if call.handling().is_some() || call.metadata().error_type.is_some() {
        return None;
    }
    let ResolvedCallableTarget::Host(function_id) = call.metadata().target else {
        return None;
    };
    registry?.get_function_by_id(function_id)?.const_eval
}

impl From<DiagnosticDraft> for ConstantFoldError {
    fn from(diagnostic: DiagnosticDraft) -> Self {
        Self::Diagnostic(diagnostic)
    }
}

impl From<InfrastructureFailure> for ConstantFoldError {
    fn from(error: InfrastructureFailure) -> Self {
        ConstantFoldError::Infrastructure(error.into())
    }
}

impl From<Box<InfrastructureErrors>> for ConstantFoldError {
    fn from(errors: Box<InfrastructureErrors>) -> Self {
        Self::Infrastructure(errors)
    }
}

impl From<TemplateError> for ConstantFoldError {
    fn from(error: TemplateError) -> Self {
        match error {
            TemplateError::Diagnostic(diagnostic)
            | TemplateError::NonConstantReferenceInConstant(diagnostic) => {
                Self::Diagnostic(diagnostic)
            }
            TemplateError::Diagnostics(_) => {
                Self::from(TemplateError::unlowered_statement_diagnostics())
            }
            TemplateError::Budget(exhaustion) => Self::Budget(exhaustion),
            TemplateError::DeferredConstruction(_) | TemplateError::DirectiveOperand(_) => {
                TemplateError::unlowered_construction().into()
            }
            TemplateError::Infrastructure(error) => Self::Infrastructure(error),
        }
    }
}

impl From<ExpressionConstructionFailure> for ConstantFoldError {
    fn from(error: ExpressionConstructionFailure) -> Self {
        match error {
            ExpressionConstructionFailure::Diagnostic(diagnostic) => Self::Diagnostic(diagnostic),
            ExpressionConstructionFailure::Invariant(error) => error.into(),
        }
    }
}
impl From<ConstValueStoreError> for ConstantFoldError {
    fn from(error: ConstValueStoreError) -> Self {
        match error {
            ConstValueStoreError::Diagnostic(diagnostic) => Self::Diagnostic(diagnostic),
            ConstValueStoreError::Infrastructure(error) => Self::Infrastructure(error),
        }
    }
}

pub(crate) fn require_concrete_text(
    value: ExpressionView<'_>,
    constants: &ConstValueStore,
    requirement: ConstStringRequirement,
    strings: &mut StringTable,
) -> Result<Option<StringId>, DiagnosticDraft> {
    let ExpressionOperationView::Constant(id) = value.operation() else {
        return Ok(None);
    };
    let Some(payload) = constants.payload(id) else {
        return Ok(None);
    };
    concrete_payload_text(payload, value.span(), requirement, strings)
}
pub(crate) fn concrete_payload_text(
    payload: &ConstValuePayload,
    span: Option<SourceSpan>,
    requirement: ConstStringRequirement,
    strings: &mut StringTable,
) -> Result<Option<StringId>, DiagnosticDraft> {
    let value = match payload {
        ConstValuePayload::String(value)
        | ConstValuePayload::Template {
            folded: Some(value),
            ..
        } => value,
        _ => return Ok(None),
    };
    match value {
        ConstStringValue::Text(text) => Ok(Some(*text)),
        ConstStringValue::Pieces(pieces) => {
            let mut text = String::new();
            for piece in pieces {
                match piece {
                    ConstStringPiece::Text(part) => text.push_str(strings.resolve(*part)),
                    ConstStringPiece::Resource(..)
                    | ConstStringPiece::SiteRoot(_)
                    | ConstStringPiece::GeneratedLink(..) => {
                        return Err(unavailable_text_diagnostic(requirement, span, strings));
                    }
                }
            }
            Ok(Some(strings.get_or_intern(text)))
        }
    }
}

pub(crate) fn unavailable_text_diagnostic(
    requirement: ConstStringRequirement,
    span: Option<SourceSpan>,
    strings: &mut StringTable,
) -> DiagnosticDraft {
    let operation = strings.intern(requirement.operation_name());
    choices_control_flow::compile_time_evaluation_error(
        CompileTimeEvaluationErrorReason::StructuralStringRequiresFinalText,
        Some(operation),
        span,
    )
}

use crate::compiler_frontend::ast::expressions::expression_rewrite::rewrite_expression_children;
/// Whether the consumer needs a complete constant or may retain a runtime expression.
#[derive(Clone, Copy)]
enum FoldBoundary<'a> {
    Runtime {
        requirement: FoldRequirement,
    },
    Content {
        types: &'a TypeEnvironment,
        requirement: FoldRequirement,
    },
}

impl<'a> FoldBoundary<'a> {
    fn requirement(self) -> FoldRequirement {
        match self {
            Self::Runtime { requirement } | Self::Content { requirement, .. } => requirement,
        }
    }

    fn folds_composites(self) -> bool {
        !matches!(self, Self::Runtime { .. })
    }

    /// Only content boundaries materialize composite values.
    fn types(self) -> Result<&'a TypeEnvironment, InfrastructureFailure> {
        match self {
            Self::Content { types, .. } => Ok(types),
            Self::Runtime { .. } => crate::compiler_bug!(
                CompilerStage::ConstantEvaluation,
                "Composite constant folding requires a constant content boundary.",
            ),
        }
    }
}

/// Buffers one fold reuses for every trusted call it settles, so a call allocates no argument,
/// payload or slot vector of its own.
#[derive(Default)]
struct ExternalCallScratch {
    arguments: Vec<Option<ConstValueId>>,
    payloads: Vec<Option<ConstValuePayload>>,
    slots: Vec<ConstValueId>,
}

/// Executes against an immutable expression prefix and a discardable constant candidate.
struct FoldContext<'a, 'prefix, F> {
    values: &'a mut ConstValueCandidate<'prefix>,
    strings: &'a mut StringTable,
    lookup: F,
    boundary: FoldBoundary<'a>,
    recover_cast_failure: bool,
    comparison_work: Option<&'a TemplateWorkBudget>,
    scope: Option<&'a ScopeContext>,
    registry: Option<&'a ExternalPackageRegistry>,
    /// Expression rows the walk reads. The fold never mutates them.
    expressions: &'a AstExpressionBuilder,
    refusal: Option<ConstantFoldRefusalReason>,
    external_calls: ExternalCallScratch,
    /// Nesting depth inside the right operand of a `Dec` power.
    ///
    /// WHAT: incremented while the walk visits a `Dec` power's exponent subtree.
    /// WHY: that subtree is `I32` arithmetic by the power row, so an integer overflow there
    ///      needs the `Dec` exponent rule instead of a bare integer-overflow message.
    dec_power_exponent_depth: u32,
}

/// One step of the explicit fold walk. Frames hold ids and a result base, so depth costs heap
/// space rather than Rust stack frames.
#[derive(Clone, Copy)]
enum FoldStep {
    /// Visit one expression: settle it now, or park it beneath the children it needs.
    Enter(ExprId),
    /// Combine the child results from `base` onwards into this expression's value.
    Complete { expression: ExprId, base: usize },
    /// Stage a cast whose source has settled. Its policy is checked before visiting the source.
    CompleteCast {
        expression: ExprId,
        base: usize,
        policy: BuiltinCastPolicyId,
    },
    /// Enter the exponent subtree of a `Dec` power.
    EnterDecPowerExponent,
    /// Leave that exponent subtree after its result settles.
    LeaveDecPowerExponent,
}

/// Entry can settle a root without allocating work or result slots.
enum FoldEntry {
    Settled(Option<ConstValueId>),
    Deferred,
}

/// Work stack and result slots for one fold walk. A settled child pushes exactly one slot,
/// so the children of a parked node are the last `n` slots from its `base`.
#[derive(Default)]
struct FoldWalk {
    steps: Vec<FoldStep>,
    results: Vec<Option<ConstValueId>>,
}

impl FoldWalk {
    /// Parks `step` beneath the child ids. Reverse only the newly pushed steps, so the first
    /// authored child is entered first without a separate child buffer.
    fn defer(&mut self, step: FoldStep, children: impl IntoIterator<Item = ExprId>) {
        self.steps.push(step);
        let child_start = self.steps.len();
        self.steps.extend(children.into_iter().map(FoldStep::Enter));
        self.steps[child_start..].reverse();
    }
}
impl<F: FnMut(PathId, &ConstValueStore) -> Option<ConstValueId>> FoldContext<'_, '_, F> {
    fn insert(
        &mut self,
        expression: ExpressionView<'_>,
        payload: ConstValuePayload,
        kind: ConstValueKind,
        inherited_provenance: Option<&SyntheticInterfaceProvenance>,
    ) -> Result<Option<ConstValueId>, ConstantFoldError> {
        let mut metadata = ConstValueStore::metadata_from_view(expression, kind)?;
        if let Some(provenance) = inherited_provenance {
            metadata.synthetic_interface_provenance.merge(provenance);
        }
        Ok(Some(self.values.insert_value(metadata, payload)?))
    }

    /// Labels a numeric failure with the $config inputs its operand constants retained. Each numeric
    /// operator labels its own operands, as the baseline did.
    fn label_numeric_failure(
        &mut self,
        error: ConstantFoldError,
        operands: &[ConstValueId],
    ) -> ConstantFoldError {
        let ConstantFoldError::NumericFailure(diagnostic) = error else {
            return error;
        };
        let provenances = operands
            .iter()
            .filter_map(|operand| self.values.metadata(*operand))
            .map(|metadata| &metadata.synthetic_interface_provenance)
            .collect::<Vec<_>>();
        match attach_source_config_origin_labels(diagnostic, &provenances, self.strings, self.scope)
        {
            Ok(diagnostic) => ConstantFoldError::NumericFailure(diagnostic),
            Err(error) => error,
        }
    }

    /// Folds `root` and every expression it reaches. The walk is iterative, so nesting depth grows
    /// the heap work stack rather than the Rust stack. Children are entered in authored order, so
    /// diagnostics keep their order.
    fn fold_walk(&mut self, root: ExprId) -> Result<Option<ConstValueId>, ConstantFoldError> {
        let expressions = self.expressions;
        let expression = expressions.view(root)?;
        let mut walk = FoldWalk::default();
        if let FoldEntry::Settled(value) = self.enter(&mut walk, expression)? {
            return Ok(value);
        }
        while let Some(step) = walk.steps.pop() {
            match step {
                FoldStep::Enter(id) => {
                    let expression = expressions.view(id)?;
                    if let FoldEntry::Settled(value) = self.enter(&mut walk, expression)? {
                        walk.results.push(value);
                    }
                }
                FoldStep::Complete { expression, base } => {
                    let view = expressions.view(expression)?;
                    let value = self.complete(view, &walk.results[base..])?;
                    walk.results.truncate(base);
                    walk.results.push(value);
                }
                FoldStep::CompleteCast {
                    expression,
                    base,
                    policy,
                } => {
                    let view = expressions.view(expression)?;
                    let result = self.complete_cast(view, policy, &walk.results[base..])?;
                    if matches!(
                        self.refusal,
                        Some(ConstantFoldRefusalReason::CastConversion { .. })
                    ) {
                        return Ok(None);
                    }
                    walk.results.truncate(base);
                    walk.results.push(result);
                }
                FoldStep::EnterDecPowerExponent => {
                    let Some(depth) = self.dec_power_exponent_depth.checked_add(1) else {
                        crate::compiler_bug!(
                            CompilerStage::ConstantEvaluation,
                            "Dec power exponent nesting depth overflowed its counter.",
                        );
                    };
                    self.dec_power_exponent_depth = depth;
                }
                FoldStep::LeaveDecPowerExponent => {
                    let Some(depth) = self.dec_power_exponent_depth.checked_sub(1) else {
                        crate::compiler_bug!(
                            CompilerStage::ConstantEvaluation,
                            "Dec power exponent context ended without a matching entry.",
                        );
                    };
                    self.dec_power_exponent_depth = depth;
                }
            }
        }
        match walk.results.pop() {
            Some(value) => Ok(value),
            None => Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Constant fold walk finished without a root result.",
            )
            .into()),
        }
    }

    /// Settles one trusted call whose argument results are known. A refusal records its reason and
    /// returns `false`. A folded call leaves its slot ids in `external_calls.slots`.
    fn settle_external_call(
        &mut self,
        operation: TextConstEvalOp,
        call: ExpressionView<'_>,
        arguments: &[Option<ConstValueId>],
    ) -> Result<bool, ConstantFoldError> {
        let evaluation = external_calls::evaluate_external_call(
            operation,
            arguments,
            self.values,
            self.strings,
            call.span(),
            &mut self.external_calls.payloads,
        )?;
        match evaluation {
            external_calls::ExternalCallEvaluation::Refused(reason) => {
                self.refusal.get_or_insert(reason);
                Ok(false)
            }
            external_calls::ExternalCallEvaluation::Folded => {
                let mut provenance = SyntheticInterfaceProvenance::empty();
                for argument in arguments.iter().flatten() {
                    let argument_metadata = self.values.metadata(*argument).ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::ConstantEvaluation,
                            "Settled external-call argument lost its metadata.",
                        )
                    })?;
                    provenance.merge(&argument_metadata.synthetic_interface_provenance);
                }
                external_calls::materialise_success_slots(
                    operation.success_slot_types(),
                    call.success_types(),
                    self.external_calls.payloads.drain(..),
                    call,
                    &provenance,
                    self.values,
                    &mut self.external_calls.slots,
                )?;
                Ok(true)
            }
        }
    }

    /// Folds the arguments of a root Host call with zero or several result slots, then settles the
    /// call. Its slot ids are returned only when every argument and the operation settle.
    fn fold_host_result_slots(
        &mut self,
        operation: TextConstEvalOp,
        call: ExpressionView<'_>,
    ) -> Result<Option<Vec<ConstValueId>>, ConstantFoldError> {
        let ExpressionOperationView::Call(record) = call.operation() else {
            crate::compiler_bug!(
                CompilerStage::ConstantEvaluation,
                "Host result folding was given a row that is not a call.",
            );
        };
        // The argument buffer leaves `self` for the duration of the walks, because each walk
        // borrows `self` mutably.
        let mut arguments = std::mem::take(&mut self.external_calls.arguments);
        arguments.clear();
        for argument in record.arguments().iter() {
            arguments.push(self.fold_walk(argument.value().id())?);
        }
        let settled = arguments.iter().all(Option::is_some)
            && self.settle_external_call(operation, call, &arguments)?;
        self.external_calls.arguments = arguments;
        Ok(settled.then(|| std::mem::take(&mut self.external_calls.slots)))
    }

    /// Settles one expression, or parks it beneath the children that its completion combines.
    /// Each guard here mirrors the matching arm in [`Self::complete`], so a parked node always
    /// reaches the arm it was parked for. The guards read only `Copy` boundary state.
    fn enter(
        &mut self,
        walk: &mut FoldWalk,
        expression: ExpressionView<'_>,
    ) -> Result<FoldEntry, ConstantFoldError> {
        use ExpressionOperationView as Operation;
        let type_id = match expression.success_shape() {
            SuccessShape::One(id) => id,
            _ => return Ok(FoldEntry::Settled(None)),
        };
        let base = walk.results.len();
        match expression.operation() {
            Operation::Constant(id) => {
                if self.values.metadata(id).map(|metadata| metadata.type_id) != Some(type_id) {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "Constant expression disagrees with content type.",
                    )
                    .into());
                }
                let value = self.values.with_occurrence_provenance(expression, id)?;
                return Ok(FoldEntry::Settled(Some(value)));
            }
            Operation::Reference(path) => {
                let Some(id) = (self.lookup)(path, self.values.prefix) else {
                    return Ok(FoldEntry::Settled(None));
                };
                if self.values.metadata(id).map(|metadata| metadata.type_id) != Some(type_id) {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "Constant binding disagrees with reference type.",
                    )
                    .into());
                }
                let value = self.values.with_occurrence_provenance(expression, id)?;
                return Ok(FoldEntry::Settled(Some(value)));
            }
            Operation::NumericUnary { operand, .. } | Operation::LogicalNot { operand } => {
                walk.defer(
                    FoldStep::Complete {
                        expression: expression.id(),
                        base,
                    },
                    [operand.id()],
                );
            }
            Operation::NumericBinary { left, right, facts } if facts.is_dec_power() => {
                // A Dec power takes an I32 exponent, so the right operand is evaluated as I32
                // arithmetic before the Dec power runs. Bracket that subtree so any integer
                // overflow inside it reports the Dec exponent rule with its own explanation.
                walk.steps.push(FoldStep::Complete {
                    expression: expression.id(),
                    base,
                });
                walk.steps.push(FoldStep::LeaveDecPowerExponent);
                walk.steps.push(FoldStep::Enter(right.id()));
                walk.steps.push(FoldStep::EnterDecPowerExponent);
                walk.steps.push(FoldStep::Enter(left.id()));
            }
            Operation::NumericBinary { left, right, .. }
            | Operation::Compare { left, right, .. }
            | Operation::LogicalBinary { left, right, .. } => {
                walk.defer(
                    FoldStep::Complete {
                        expression: expression.id(),
                        base,
                    },
                    [left.id(), right.id()],
                );
            }
            Operation::Call(call)
                if matches!(call.metadata().target, ResolvedCallableTarget::Host(_))
                    && call.handling().is_none()
                    && call.metadata().error_type.is_none() =>
            {
                walk.defer(
                    FoldStep::Complete {
                        expression: expression.id(),
                        base,
                    },
                    call.arguments()
                        .iter()
                        .map(|argument| argument.value().id()),
                );
            }
            Operation::Range { start, end, .. } if self.boundary.folds_composites() => {
                walk.defer(
                    FoldStep::Complete {
                        expression: expression.id(),
                        base,
                    },
                    [start.id(), end.id()],
                );
            }
            Operation::Coerce {
                value,
                operation: CoercionOperation::ToType(_),
            } if self.boundary.folds_composites() => {
                // Both pre-checks run before visiting the child.
                self.boundary.types()?;
                value.value_type_id()?;
                walk.defer(
                    FoldStep::Complete {
                        expression: expression.id(),
                        base,
                    },
                    [value.id()],
                );
            }
            Operation::Collection(items)
                if self.boundary.folds_composites()
                    || expression.success_types() == [builtin_type_ids::STRING] =>
            {
                walk.defer(
                    FoldStep::Complete {
                        expression: expression.id(),
                        base,
                    },
                    items.iter().map(|item| item.id()),
                );
            }
            Operation::Map(entries) if self.boundary.folds_composites() => {
                walk.defer(
                    FoldStep::Complete {
                        expression: expression.id(),
                        base,
                    },
                    entries.keys_and_values().map(|child| child.id()),
                );
            }
            Operation::Struct { fields } if self.boundary.folds_composites() => {
                walk.defer(
                    FoldStep::Complete {
                        expression: expression.id(),
                        base,
                    },
                    fields.iter().map(|field| field.value().id()),
                );
            }
            Operation::Choice { fields, .. } if self.boundary.folds_composites() => {
                // The nominal type check runs before visiting the fields.
                self.boundary.types()?;
                walk.defer(
                    FoldStep::Complete {
                        expression: expression.id(),
                        base,
                    },
                    fields.iter().map(|field| field.value().id()),
                );
            }
            Operation::Cast { .. } => return self.enter_cast(walk, expression),
            Operation::ValueBlock(ValueBlock::Catch(block))
                if matches!(block.handler, FallibleHandling::Handler { .. }) =>
            {
                return self.enter_cast(walk, expression);
            }
            Operation::HandleFallible { value, .. } => {
                // A tail step: the wrapped value's result is the result of this expression.
                walk.steps.push(FoldStep::Enter(value.id()));
            }
            _ => {
                // Runtime parents still expose statically invalid child arithmetic.
                let child_start = walk.steps.len();
                expression.visit_children(|child| walk.steps.push(FoldStep::Enter(child.id())));
                if walk.steps.len() == child_start {
                    return Ok(FoldEntry::Settled(self.complete(expression, &[])?));
                }
                // Reverse completion with the children to park it beneath authored-order visits.
                walk.steps.push(FoldStep::Complete {
                    expression: expression.id(),
                    base,
                });
                walk.steps[child_start..].reverse();
            }
        }
        Ok(FoldEntry::Deferred)
    }

    /// Parks a cast beneath its source once its policy is known. A cast that cannot fold here
    /// leaves its source unvisited.
    fn enter_cast(
        &mut self,
        walk: &mut FoldWalk,
        expression: ExpressionView<'_>,
    ) -> Result<FoldEntry, ConstantFoldError> {
        let Some((source, facts)) = cast_operands(expression)? else {
            return Ok(FoldEntry::Settled(None));
        };
        let Some(policy) = self.cast_policy(expression, facts)? else {
            return Ok(FoldEntry::Settled(None));
        };
        let base = walk.results.len();
        walk.defer(
            FoldStep::CompleteCast {
                expression: expression.id(),
                base,
                policy,
            },
            [source.id()],
        );
        Ok(FoldEntry::Deferred)
    }

    /// Chooses the builtin policy for a cast, or refuses before its source is visited. `Ok(None)`
    /// leaves the cast unfolded and unvisited. A constant context reports non-foldable evidence.
    fn cast_policy(
        &self,
        original: ExpressionView<'_>,
        facts: &CastFacts,
    ) -> Result<Option<BuiltinCastPolicyId>, ConstantFoldError> {
        #[cfg(feature = "benchmark_counters")]
        increment_frontend_counter(FrontendCounter::CensusCastFoldAttempts);
        Ok(const_cast_policy(
            facts,
            original.span(),
            self.boundary.requirement(),
        )?)
    }

    /// Combines the settled children of an expression that [`Self::enter`] parked. `children`
    /// holds one slot per child in authored order, and a `None` slot means that child did not fold.
    fn complete(
        &mut self,
        expression: ExpressionView<'_>,
        children: &[Option<ConstValueId>],
    ) -> Result<Option<ConstValueId>, ConstantFoldError> {
        use ExpressionOperationView as Operation;
        let payload = match expression.operation() {
            Operation::NumericUnary { facts, .. } => {
                let [value] = child_slots::<1>(children)?;
                let Some(value) = value else {
                    return Ok(None);
                };
                numeric_negation_payload(
                    numeric_operand(self.values, value),
                    self.strings,
                    facts,
                    self.dec_power_exponent_depth > 0,
                )
                .map_err(|error| self.label_numeric_failure(error, &[value]))?
            }
            Operation::LogicalNot { .. } => {
                let [operand] = child_slots::<1>(children)?;
                let Some(operand) = operand else {
                    return Ok(None);
                };
                let Some(ConstValuePayload::Bool(value)) = self.values.payload(operand) else {
                    return Ok(None);
                };
                ConstValuePayload::Bool(!value)
            }
            Operation::NumericBinary { facts, .. } | Operation::Compare { facts, .. } => {
                let [left, right] = child_slots::<2>(children)?;
                let (Some(left), Some(right)) = (left, right) else {
                    return Ok(None);
                };
                let left_payload = numeric_operand(self.values, left);
                let right_payload = numeric_operand(self.values, right);
                if matches!(facts.operator, Operator::Equality | Operator::NotEqual)
                    && [left_payload, right_payload].into_iter().any(|payload| {
                        matches!(
                            payload,
                            ConstValuePayload::Record(_)
                                | ConstValuePayload::Choice { .. }
                                | ConstValuePayload::OptionSome(_)
                                | ConstValuePayload::OptionNone
                        )
                    })
                {
                    let equal = match folded_aggregate_equality(
                        self.values,
                        left,
                        right,
                        expression.span(),
                        self.strings,
                        self.comparison_work,
                    ) {
                        Ok(Some(equal)) => equal,
                        Ok(None) => return Ok(None),
                        Err(ConstantFoldError::Diagnostic(diagnostic)) => {
                            self.refusal.get_or_insert(
                                ConstantFoldRefusalReason::StructuralTextUnavailable(diagnostic),
                            );
                            return Ok(None);
                        }
                        Err(error) => return Err(error),
                    };
                    let inherited = self.operand_provenance(children);
                    return self.insert(
                        expression,
                        ConstValuePayload::Bool(
                            equal == matches!(facts.operator, Operator::Equality),
                        ),
                        ConstValueKind::Literal,
                        Some(&inherited),
                    );
                }
                match binary_payload(
                    left_payload,
                    right_payload,
                    facts,
                    expression.span(),
                    self.strings,
                    self.dec_power_exponent_depth > 0,
                    self.boundary.requirement(),
                ) {
                    Ok(PayloadFoldOutcome::Folded(payload)) => payload,
                    Ok(PayloadFoldOutcome::NotConstant) => return Ok(None),
                    Ok(PayloadFoldOutcome::TextUnavailable(diagnostic)) => {
                        self.refusal.get_or_insert(
                            ConstantFoldRefusalReason::StructuralTextUnavailable(diagnostic),
                        );
                        return Ok(None);
                    }
                    Err(error) if matches!(facts.kind, ResolvedOperationKind::Numeric(_)) => {
                        return Err(self.label_numeric_failure(error, &[left, right]));
                    }
                    Err(error) => return Err(error),
                }
            }
            Operation::LogicalBinary { operation, .. } => {
                let [left, right] = child_slots::<2>(children)?;
                let (Some(left), Some(right)) = (left, right) else {
                    return Ok(None);
                };
                let (Some(ConstValuePayload::Bool(left)), Some(ConstValuePayload::Bool(right))) =
                    (self.values.payload(left), self.values.payload(right))
                else {
                    return Ok(None);
                };
                ConstValuePayload::Bool(match operation {
                    LogicalOperator::And => *left && *right,
                    LogicalOperator::Or => *left || *right,
                })
            }
            Operation::Call(call) => {
                let Some(ExternalConstEvalOp::Text(operation)) =
                    registered_external_const_eval_op(expression, self.registry)
                else {
                    return Ok(None);
                };
                if children.len() != call.arguments().len() {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "External call completion lost an argument result slot.",
                    )
                    .into());
                }
                if children.iter().any(Option::is_none) {
                    return Ok(None);
                }
                if !self.settle_external_call(operation, expression, children)? {
                    return Ok(None);
                }
                let &[value] = self.external_calls.slots.as_slice() else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "Trusted Core Text call did not materialise its one success slot.",
                    )
                    .into());
                };
                return Ok(Some(value));
            }
            Operation::Range { .. } if self.boundary.folds_composites() => {
                let [start, end] = child_slots::<2>(children)?;
                let (Some(start), Some(end)) = (start, end) else {
                    return Ok(None);
                };
                return self.insert(
                    expression,
                    ConstValuePayload::Range { start, end },
                    ConstValueKind::Composite,
                    None,
                );
            }
            Operation::Coerce {
                value: source,
                operation: CoercionOperation::ToType(target),
            } if self.boundary.folds_composites() => {
                let types = self.boundary.types()?;
                let source_type = source.value_type_id()?;
                let [value] = child_slots::<1>(children)?;
                let Some(value) = value else {
                    return Ok(None);
                };
                let payload = if types.option_inner_type(target) == Some(source_type) {
                    ConstValuePayload::OptionSome(value)
                } else {
                    ConstValuePayload::Coerced(value)
                };
                return self.insert(expression, payload, ConstValueKind::Composite, None);
            }
            Operation::Collection(_)
                if self.boundary.folds_composites()
                    || expression.success_types() == [builtin_type_ids::STRING] =>
            {
                if expression.value_type_id()? == builtin_type_ids::STRING {
                    let mut text = String::with_capacity(children.len());
                    for value in children {
                        let Some(value) = value else { return Ok(None) };
                        let Some(ConstValuePayload::Char(scalar)) = self.values.payload(*value)
                        else {
                            return Err(InfrastructureFailure::internal(
                                CompilerStage::ConstantEvaluation,
                                "Text construction retained a non-character element.",
                            )
                            .into());
                        };
                        text.push(*scalar);
                    }
                    let text = self.strings.get_or_intern(text);
                    return self.insert(
                        expression,
                        ConstValuePayload::String(ConstStringValue::Text(text)),
                        ConstValueKind::Composite,
                        None,
                    );
                }
                let Some(values) = children.iter().copied().collect::<Option<Vec<_>>>() else {
                    return Ok(None);
                };
                return self.insert(
                    expression,
                    ConstValuePayload::Collection(values),
                    ConstValueKind::Composite,
                    None,
                );
            }
            Operation::Map(authored) if self.boundary.folds_composites() => {
                let Some(entries) = children
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&[key, value]| {
                        Some(MapEntry {
                            key: key?,
                            value: value?,
                        })
                    })
                    .collect::<Option<Vec<_>>>()
                else {
                    return Ok(None);
                };
                // Authored keys were checked by the literal, but a staged call can
                // complete as resource text after that check.
                for (entry, authored) in entries.iter().zip(authored.iter()) {
                    let Some(key) = self.values.payload(entry.key) else {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::ConstantEvaluation,
                            "Folded map key has no stored payload.",
                        )
                        .into());
                    };
                    concrete_payload_text(
                        key,
                        authored.key().span(),
                        ConstStringRequirement::CompileTimeMapKey,
                        self.strings,
                    )?;
                }
                return self.insert(
                    expression,
                    ConstValuePayload::Map(entries),
                    ConstValueKind::Composite,
                    None,
                );
            }
            Operation::Struct { fields } if self.boundary.folds_composites() => {
                let Some(fields) = record_fields(fields, children) else {
                    return Ok(None);
                };
                return self.insert(
                    expression,
                    ConstValuePayload::Record(fields),
                    ConstValueKind::Composite,
                    None,
                );
            }
            Operation::Choice { tag, fields } if self.boundary.folds_composites() => {
                let types = self.boundary.types()?;
                let SuccessShape::One(type_id) = expression.success_shape() else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "Folded choice lost its success type.",
                    )
                    .into());
                };
                let Some(fields) = record_fields(fields, children) else {
                    return Ok(None);
                };
                let nominal_path = *types.nominal_path(type_id).ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "Folded choice has no canonical nominal identity.",
                    )
                })?;
                let payload = ConstValuePayload::Choice {
                    nominal_path,
                    tag: tag as usize,
                    fields,
                };
                return self.insert(expression, payload, ConstValueKind::Composite, None);
            }
            _ => return Ok(None),
        };
        let inherited = self.operand_provenance(children);
        self.insert(
            expression,
            payload,
            ConstValueKind::Literal,
            Some(&inherited),
        )
    }

    /// The $config inputs a folded operator depends on through its operands. Allocates only when
    /// an operand carries some.
    fn operand_provenance(
        &self,
        operands: &[Option<ConstValueId>],
    ) -> SyntheticInterfaceProvenance {
        let mut provenance = SyntheticInterfaceProvenance::empty();
        for operand in operands.iter().flatten() {
            if let Some(metadata) = self.values.metadata(*operand) {
                provenance.merge(&metadata.synthetic_interface_provenance);
            }
        }
        provenance
    }

    /// Completes a cast once its source has folded to the single child slot.
    fn complete_cast(
        &mut self,
        expression: ExpressionView<'_>,
        policy: BuiltinCastPolicyId,
        children: &[Option<ConstValueId>],
    ) -> Result<Option<ConstValueId>, ConstantFoldError> {
        let [value] = child_slots::<1>(children)?;
        let Some(value) = value else {
            return Ok(None);
        };
        let Some((source, facts)) = cast_operands(expression)? else {
            crate::compiler_bug!(
                CompilerStage::ConstantEvaluation,
                "Cast completion lost its cast operands.",
            );
        };
        self.cast_complete(expression, source, facts, policy, value)
    }

    /// Stages the folded result of a cast whose source produced `value`. Runs only after the
    /// source folded, so the policy and evidence checks have already passed.
    fn cast_complete(
        &mut self,
        original: ExpressionView<'_>,
        source: ExpressionView<'_>,
        facts: &CastFacts,
        policy: BuiltinCastPolicyId,
        value: ConstValueId,
    ) -> Result<Option<ConstValueId>, ConstantFoldError> {
        let payload = self
            .values
            .payload(value)
            .expect("cast fold returned an owned value");
        let literal = match payload {
            ConstValuePayload::Bool(value) => BuiltinCastLiteral::Bool(*value),
            ConstValuePayload::FixedScalar(value) => BuiltinCastLiteral::Fixed(*value),
            ConstValuePayload::Number(value) => BuiltinCastLiteral::Number(value.clone()),
            ConstValuePayload::Char(value) => BuiltinCastLiteral::Char(*value),
            ConstValuePayload::String(_) => match concrete_payload_text(
                payload,
                source.span(),
                ConstStringRequirement::CastOrParse,
                self.strings,
            ) {
                Ok(Some(value)) => {
                    BuiltinCastLiteral::String(self.strings.resolve(value).to_owned())
                }
                Ok(None) => return Ok(None),
                Err(diagnostic) => {
                    self.refusal.get_or_insert(
                        ConstantFoldRefusalReason::StructuralTextUnavailable(diagnostic),
                    );
                    return Ok(None);
                }
            },
            _ => return Ok(None),
        };
        if let (
            BuiltinCastPolicyId::StringToGeneratedLink(family),
            BuiltinCastLiteral::String(key),
        ) = (policy, &literal)
        {
            if !is_generated_key(key) {
                return Err(project_config::invalid_generated_link(
                    GeneratedLinkReason::InvalidKey,
                    None,
                    source.span(),
                )
                .into());
            }
            let target = generated_link_target(self.strings.resolve(family), key);
            let link = ConstStringPiece::GeneratedLink(self.strings.get_or_intern(target), 0);
            return self.publish_cast(
                original,
                facts,
                value,
                ConstValuePayload::String(ConstStringValue::Pieces(vec![link])),
            );
        }
        let literal = match apply_builtin_cast_policy(policy, &literal) {
            Ok(literal) => literal,
            Err(error) => {
                let failure = ConstantFoldRefusalReason::CastConversion {
                    error,
                    source: facts.source_type_id,
                    target: facts.target_type_id,
                    span: original.span(),
                };
                // Source folding must diagnose a known-invalid conversion even under a catch.
                // An already validated body can discover a recoverable failure on frame values.
                if self.recover_cast_failure {
                    self.refusal.get_or_insert(failure);
                    return Ok(None);
                }
                return Err(failure.into_draft().into());
            }
        };
        let payload = match literal {
            BuiltinCastLiteral::Bool(value) => ConstValuePayload::Bool(value),
            BuiltinCastLiteral::Fixed(value) => ConstValuePayload::FixedScalar(value),
            BuiltinCastLiteral::Number(value) => ConstValuePayload::Number(value),
            BuiltinCastLiteral::Char(value) => ConstValuePayload::Char(value),
            BuiltinCastLiteral::String(value) => {
                ConstValuePayload::String(ConstStringValue::Text(self.strings.get_or_intern(value)))
            }
            BuiltinCastLiteral::Error { .. } => return Ok(None),
        };
        self.publish_cast(original, facts, value, payload)
    }

    fn publish_cast(
        &mut self,
        original: ExpressionView<'_>,
        facts: &CastFacts,
        value: ConstValueId,
        payload: ConstValuePayload,
    ) -> Result<Option<ConstValueId>, ConstantFoldError> {
        // The success value carries its source's provenance, as the baseline cast did. The
        // occurrence (for example a Catch that also names a handler) must not add members.
        let source_provenance = self
            .values
            .metadata(value)
            .map(|source| source.synthetic_interface_provenance.clone())
            .unwrap_or_default();
        let mut metadata = ConstValueStore::metadata_from_view(original, ConstValueKind::Literal)?;
        metadata.type_id = facts.target_type_id;
        metadata.synthetic_interface_provenance = source_provenance.clone();
        let value = self.values.insert_value(metadata, payload)?;
        if facts.requires_optional_wrap_after_cast {
            let mut wrapper =
                ConstValueStore::metadata_from_view(original, ConstValueKind::Composite)?;
            wrapper.synthetic_interface_provenance = source_provenance;
            Ok(Some(self.values.insert_value(
                wrapper,
                ConstValuePayload::OptionSome(value),
            )?))
        } else {
            Ok(Some(value))
        }
    }
}

/// Reads the settled child slots of a node with a fixed child count. A mismatch means the walk
/// and the completion disagree about the node's shape, which is a compiler bug.
fn child_slots<const N: usize>(
    children: &[Option<ConstValueId>],
) -> Result<[Option<ConstValueId>; N], ConstantFoldError> {
    <[Option<ConstValueId>; N]>::try_from(children).map_err(|_| {
        ConstantFoldError::from(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Constant fold walk settled an unexpected child count.",
        ))
    })
}

/// Pairs settled field values with their names. Returns `None` when any field did not fold.
fn record_fields(
    fields: FieldListView<'_>,
    children: &[Option<ConstValueId>],
) -> Option<Vec<ConstValueField>> {
    let mut values = Vec::with_capacity(children.len());
    for (field, child) in fields.iter().zip(children) {
        values.push(ConstValueField {
            name: field.name(),
            value: (*child)?,
        });
    }
    Some(values)
}

/// The cast that a fold of `expression` completes: the cast itself, or the cast that a handled
/// Catch wraps. `None` means the expression is not a cast fold.
fn cast_operands(
    expression: ExpressionView<'_>,
) -> Result<Option<(ExpressionView<'_>, &CastFacts)>, InfrastructureFailure> {
    match expression.operation() {
        ExpressionOperationView::Cast { source, facts } => Ok(Some((source, facts))),
        ExpressionOperationView::ValueBlock(ValueBlock::Catch(block))
            if matches!(block.handler, FallibleHandling::Handler { .. }) =>
        {
            let handled = expression.bind(block.handled_value)?;
            match handled.operation() {
                ExpressionOperationView::Cast { source, facts } => Ok(Some((source, facts))),
                _ => Ok(None),
            }
        }
        _ => Ok(None),
    }
}

/// Check resolved cast eligibility without evaluating an operand.
pub(crate) fn const_cast_policy(
    facts: &CastFacts,
    span: Option<SourceSpan>,
    requirement: FoldRequirement,
) -> Result<Option<BuiltinCastPolicyId>, DiagnosticDraft> {
    let reason = match facts.evidence {
        ResolvedCastEvidence::Builtin { policy } if policy.is_const_foldable() => {
            return Ok(Some(policy));
        }
        _ if requirement == FoldRequirement::Opportunistic => return Ok(None),
        ResolvedCastEvidence::Builtin { .. } => InvalidCastReason::BuiltinEvidenceNotConstFoldable,
        ResolvedCastEvidence::UserDefined { .. } => {
            InvalidCastReason::UserDefinedEvidenceNotConstFoldable
        }
        ResolvedCastEvidence::GenericBound
        | ResolvedCastEvidence::GenericStoreConversion { .. } => {
            InvalidCastReason::GenericBoundEvidenceNotConstFoldable
        }
    };
    Err(calls_data::invalid_cast(
        reason,
        Some(facts.source_type_id),
        Some(facts.target_type_id),
        span,
    ))
}

enum PayloadFoldOutcome {
    Folded(ConstValuePayload),
    NotConstant,
    TextUnavailable(DiagnosticDraft),
}
/// A numeric coercion is transparent to arithmetic and comparison, so a `Coerced` operand
/// reads as the scalar it wraps.
fn numeric_operand<'a>(
    values: &'a ConstValueCandidate<'_>,
    mut id: ConstValueId,
) -> &'a ConstValuePayload {
    loop {
        let payload = values.payload(id).expect("fold returned an owned operand");
        let ConstValuePayload::Coerced(inner) = payload else {
            return payload;
        };
        id = *inner;
    }
}

/// Computes a numeric negation from its operand payload. The caller labels any failure from the operand.
fn numeric_negation_payload(
    value: &ConstValuePayload,
    strings: &mut StringTable,
    facts: &ResolvedOperation,
    inside_dec_power_exponent: bool,
) -> Result<ConstValuePayload, ConstantFoldError> {
    if let Some(numeric) = fast_numeric_operation(facts) {
        return fold_fast_numeric_negation(value, numeric);
    }
    let ResolvedOperationKind::Numeric(numeric) = facts.kind else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Numeric unary operation lacks numeric facts.",
        )
        .into());
    };
    let mut context = NumericFoldFailure {
        operator: &facts.operator,
        span: facts.span,
        string_table: strings,
        domain: numeric.domain,
        inside_dec_power_exponent,
    };
    match numeric.domain {
        NumericScalar::Number(_) => {
            let ConstValuePayload::Number(value) = value else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Dec negation received a non-Dec operand.",
                )
                .into());
            };
            Ok(ConstValuePayload::Number(value.negated()))
        }
        domain if domain.is_integer() => {
            let value = integer_value_from_payload(value).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Integer negation received a non-integer operand.",
                )
            })?;
            let Some(value) = value.checked_neg() else {
                return integer_overflow_error(&mut context);
            };
            let (minimum, maximum) = domain.integer_range().expect("integer domain has bounds");
            if !(minimum..=maximum).contains(&value) {
                return integer_overflow_error(&mut context);
            }
            Ok(integer_result_payload(domain, value))
        }
        domain => {
            let precision = domain.binary_float_precision().ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Negation lacks a numeric domain.",
                )
            })?;
            let value = float_value_from_payload(value).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Float negation received a non-float operand.",
                )
            })?;
            Ok(float_result_payload(
                domain,
                checked_float_result(-value, precision, &mut context)?,
            ))
        }
    }
}

/// The resolved numeric operation when it selected fast arithmetic.
///
/// WHY: unary completion matches on the resolved operation kind, so one predicate keeps fast
///      selection reading the resolved semantics instead of re-deriving it from the domain or the
///      enclosing scope.
fn fast_numeric_operation(facts: &ResolvedOperation) -> Option<&ResolvedNumericOperation> {
    match &facts.kind {
        ResolvedOperationKind::Numeric(numeric) if numeric.semantics.is_fast() => Some(numeric),
        _ => None,
    }
}

/// Why one fast numeric operation cannot produce a value.
///
/// WHAT: the semantic trap causes a fast fold can observe, named by the same numeric failure
///       family the ordinary checked fold reports.
/// WHY: a fast fault is a fatal trap at runtime, but compile-time evaluation must still explain
///      the invalid constant through the existing numeric failure categories. One small cause set
///      keeps opportunistic folding (leave the runtime operation) and required-const folding
///      (diagnose) reading the same decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FastNumericTrap {
    /// A zero integer divisor, or a zero binary-float divisor for `/` and `%`.
    DivideByZero,
    /// Signed `MIN // -1`, whose quotient has no value in the result domain.
    IntegerOverflow,
    /// A signed integer power with a negative exponent.
    InvalidExponent,
    /// A binary-float operation whose rounded result is not finite.
    FloatNonFinite,
}

/// The outcome of one fast numeric fold.
///
/// WHAT: either the value fast arithmetic produces or the trap that prevents one.
/// WHY: a fast operation that wraps is a valid constant, while a trapped one must stay a runtime
///      operation in an opportunistic fold and become a diagnostic in a required-const context.
enum FastNumericFold {
    Value(ConstValuePayload),
    Trapped(FastNumericTrap),
}

impl FastNumericFold {
    /// Converts one fast outcome into the enclosing fold's payload outcome.
    fn into_payload_outcome(
        self,
        requirement: FoldRequirement,
        context: &mut NumericFoldFailure<'_, '_>,
    ) -> Result<PayloadFoldOutcome, ConstantFoldError> {
        match self {
            Self::Value(payload) => Ok(PayloadFoldOutcome::Folded(payload)),
            // The runtime operation owns the trap, so an optional fold keeps the authored
            // expression instead of publishing a value the backend would never produce.
            Self::Trapped(_) if requirement == FoldRequirement::Opportunistic => {
                Ok(PayloadFoldOutcome::NotConstant)
            }
            Self::Trapped(trap) => Err(fast_numeric_trap_error(trap, context)),
        }
    }
}

/// Folds one binary operation under the fast contract.
///
/// WHAT: fixed integers wrap `wrap_N` for `+ - *`, trap on the documented divisors, and compute
///       powers modularly; binary floats share ordinary rounding and trap on a zero divisor or a
///       non-finite result.
/// WHY: fast arithmetic differs from checked arithmetic only in wrapping and in converting the
///      remaining faults into traps, so this is the one fold entry point that implements that
///      difference for both optional and required receivers.
fn fold_fast_numeric_binary(
    lhs: &ConstValuePayload,
    rhs: &ConstValuePayload,
    numeric: &ResolvedNumericOperation,
) -> Result<FastNumericFold, ConstantFoldError> {
    if numeric.domain.is_integer() {
        return fold_fast_integer_binary(lhs, rhs, numeric);
    }
    if numeric.domain.is_binary_float() {
        return fold_fast_float_binary(lhs, rhs, numeric);
    }
    // `numeric_semantics` never selects fast mode for a Dec domain, so a Dec operation here is a
    // broken invariant rather than a source-reachable combination.
    Err(InfrastructureFailure::internal(
        CompilerStage::ConstantEvaluation,
        "Fast folding received a domain outside fixed integers and binary floats.",
    )
    .into())
}

/// Folds one fixed-integer binary operation under the fast contract.
fn fold_fast_integer_binary(
    lhs: &ConstValuePayload,
    rhs: &ConstValuePayload,
    numeric: &ResolvedNumericOperation,
) -> Result<FastNumericFold, ConstantFoldError> {
    let domain = numeric.domain;
    let NumericScalar::Fixed(scalar) = domain else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Integer fast folding received a non-fixed result domain.",
        )
        .into());
    };
    let left = integer_value_from_payload(lhs).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Integer fast folding received a non-integer left operand.",
        )
    })?;
    let right = integer_value_from_payload(rhs).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Integer fast folding received a non-integer right operand.",
        )
    })?;
    let mask = fixed_integer_mask(scalar);
    let signed = scalar.class() == FixedScalarClass::SignedInteger;
    // `is_integer` above proves a fixed integer class, whose declared range is always known.
    let minimum = domain
        .integer_range()
        .expect("an integer fast domain has bounds")
        .0;

    let outcome = match numeric.operator {
        NumericOperator::Add => FastNumericFold::Value(integer_wrapped_payload(
            domain,
            (left as u64).wrapping_add(right as u64) & mask,
        )),
        NumericOperator::Subtract => FastNumericFold::Value(integer_wrapped_payload(
            domain,
            (left as u64).wrapping_sub(right as u64) & mask,
        )),
        NumericOperator::Multiply => FastNumericFold::Value(integer_wrapped_payload(
            domain,
            (left as u64).wrapping_mul(right as u64) & mask,
        )),
        NumericOperator::IntegerDivide => {
            if right == 0 {
                return Ok(FastNumericFold::Trapped(FastNumericTrap::DivideByZero));
            }
            // The mathematical quotient of `MIN` and `-1` exceeds the signed domain, and fast
            // arithmetic traps instead of producing the wrapping negation.
            if signed && left == minimum && right == -1 {
                return Ok(FastNumericFold::Trapped(FastNumericTrap::IntegerOverflow));
            }
            // Both operands already carry the result domain, so a non-trapping quotient stays
            // inside it; `i128` division truncates towards zero exactly as the contract requires.
            FastNumericFold::Value(integer_result_payload(domain, left / right))
        }
        NumericOperator::Remainder => {
            if right == 0 {
                return Ok(FastNumericFold::Trapped(FastNumericTrap::DivideByZero));
            }
            // Remainder by `-1` is zero even where the paired quotient has no value.
            if signed && left == minimum && right == -1 {
                FastNumericFold::Value(integer_result_payload(domain, 0))
            } else {
                FastNumericFold::Value(integer_result_payload(domain, left % right))
            }
        }
        NumericOperator::Power => {
            if right < 0 {
                return Ok(FastNumericFold::Trapped(FastNumericTrap::InvalidExponent));
            }
            FastNumericFold::Value(integer_wrapped_payload(
                domain,
                modular_power(left as u64 & mask, right as u128, mask),
            ))
        }
        NumericOperator::Divide | NumericOperator::Negate => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                format!(
                    "Integer fast folding received unsupported numeric operator '{}'",
                    numeric.operator.name()
                ),
            )
            .into());
        }
    };

    Ok(outcome)
}

/// Folds one fixed binary-float binary operation under the fast contract.
///
/// WHAT: applies the same operand conversion, single rounding step and result domain as ordinary
///       folding, then reports a zero divisor or non-finite result as a trap.
/// WHY: fast mode never changes a float's accepted value, its precision or signed zero; only the
///      failure delivery differs, so both modes must share one arithmetic sequence.
fn fold_fast_float_binary(
    lhs: &ConstValuePayload,
    rhs: &ConstValuePayload,
    numeric: &ResolvedNumericOperation,
) -> Result<FastNumericFold, ConstantFoldError> {
    let domain = numeric.domain;
    let precision = domain.binary_float_precision().ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Fast float folding received a domain without binary-float precision.",
        )
    })?;
    let left = float_operand_in_domain(lhs, numeric.left_conversion).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Fast float folding received a non-float left operand.",
        )
    })?;
    let right = float_operand_in_domain(rhs, numeric.right_conversion).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Fast float folding received a non-float right operand.",
        )
    })?;
    let value = match numeric.operator {
        NumericOperator::Add => left + right,
        NumericOperator::Subtract => left - right,
        NumericOperator::Multiply => left * right,
        NumericOperator::Divide => {
            // A signed zero divisor is still a zero divisor, so the sign never rescues it.
            if right == 0.0 {
                return Ok(FastNumericFold::Trapped(FastNumericTrap::DivideByZero));
            }
            left / right
        }
        NumericOperator::Remainder => {
            if right == 0.0 {
                return Ok(FastNumericFold::Trapped(FastNumericTrap::DivideByZero));
            }
            left % right
        }
        NumericOperator::Power => numeric_power::pow(left, right),
        NumericOperator::IntegerDivide | NumericOperator::Negate => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                format!(
                    "Binary-float fast folding received unsupported numeric operator '{}'",
                    numeric.operator.name()
                ),
            )
            .into());
        }
    };
    let rounded = precision.round(value);
    if !rounded.is_finite() {
        return Ok(FastNumericFold::Trapped(FastNumericTrap::FloatNonFinite));
    }
    Ok(FastNumericFold::Value(float_result_payload(
        domain, rounded,
    )))
}

/// Folds one fixed numeric unary negation under the fast contract.
///
/// WHAT: a signed integer negation wraps in the result domain and a binary-float negation is
///       exact at its precision, including signed zero.
/// WHY: fast unary negation has no trap cause, so it always yields a constant and records no
///      failure where the checked fold would report overflow.
fn fold_fast_numeric_negation(
    operand: &ConstValuePayload,
    numeric: &ResolvedNumericOperation,
) -> Result<ConstValuePayload, ConstantFoldError> {
    let domain = numeric.domain;
    if domain.is_integer() {
        let NumericScalar::Fixed(scalar) = domain else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Integer fast negation received a non-fixed result domain.",
            )
            .into());
        };
        let value = integer_value_from_payload(operand).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Integer fast negation received a non-integer operand.",
            )
        })?;
        let mask = fixed_integer_mask(scalar);
        return Ok(integer_wrapped_payload(
            domain,
            (value as u64).wrapping_neg() & mask,
        ));
    }
    if domain.is_binary_float() {
        let precision = domain.binary_float_precision().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Fast float negation received a domain without binary-float precision.",
            )
        })?;
        let value = float_value_from_payload(operand).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Fast float negation received a non-float operand.",
            )
        })?;
        // Negation flips the sign bit without changing the magnitude, so the rounded result is
        // finite and exact at the domain precision; rounding again keeps one result rule.
        return Ok(float_result_payload(domain, precision.round(-value)));
    }
    // `negation_domain` only resolves signed integers and binary floats, so this is defensive.
    Err(InfrastructureFailure::internal(
        CompilerStage::ConstantEvaluation,
        "Fast negation received a domain outside fixed integers and binary floats.",
    )
    .into())
}

/// The low-bit mask of one fixed integer width.
fn fixed_integer_mask(scalar: FixedScalar) -> u64 {
    let width = scalar.bit_width();
    if width >= u64::BITS {
        u64::MAX
    } else {
        (1u64 << width) - 1
    }
}

/// Reinterprets one `wrap_N` bit pattern as a value of the fixed integer result domain.
///
/// WHAT: masks the mathematical result modulo `2^N` and sign-extends it for a signed domain.
/// WHY: every fast integer arithmetic rule, including modular power, produces its result as a
///      low-bit pattern, so one constructor keeps the domain range invariant without a second
///      per-operator width table.
fn integer_wrapped_payload(domain: NumericScalar, bits: u64) -> ConstValuePayload {
    let NumericScalar::Fixed(scalar) = domain else {
        crate::compiler_bug!(
            CompilerStage::ConstantEvaluation,
            "a wrapped integer result requires a fixed integer domain"
        )
    };
    let width = scalar.bit_width();
    let masked = bits & fixed_integer_mask(scalar);
    let value = match scalar.class() {
        FixedScalarClass::SignedInteger => {
            // Sign-extend the N-bit pattern through the 64-bit carrier.
            let sign_extended = if width >= u64::BITS {
                masked
            } else if masked & (1u64 << (width - 1)) != 0 {
                masked | !fixed_integer_mask(scalar)
            } else {
                masked
            };
            i128::from(sign_extended as i64)
        }
        FixedScalarClass::UnsignedInteger => i128::from(masked),
        FixedScalarClass::BinaryFloat | FixedScalarClass::Octet => crate::compiler_bug!(
            CompilerStage::ConstantEvaluation,
            "a wrapped integer result requires an integer result domain"
        ),
    };
    integer_result_payload(domain, value)
}

/// Modular exponentiation over `2^N` without constructing the unwrapped power.
///
/// WHAT: square-and-multiply in the low `N` bits, one bit of the exponent per iteration.
/// WHY: the contract forbids building a huge host power before truncation, and `0 ^ 0` is `1`
///      because the empty product is one.
fn modular_power(mut base: u64, mut exponent: u128, mask: u64) -> u64 {
    let mut result = 1u64 & mask;
    base &= mask;
    while exponent != 0 {
        if exponent & 1 == 1 {
            result = result.wrapping_mul(base) & mask;
        }
        exponent >>= 1;
        if exponent != 0 {
            base = base.wrapping_mul(base) & mask;
        }
    }
    result
}

/// Maps one fast trap cause onto the existing numeric failure diagnostic family.
fn fast_numeric_trap_error(
    trap: FastNumericTrap,
    context: &mut NumericFoldFailure<'_, '_>,
) -> ConstantFoldError {
    match trap {
        FastNumericTrap::DivideByZero => divide_by_zero_diagnostic(context),
        FastNumericTrap::IntegerOverflow => integer_overflow_diagnostic(context),
        FastNumericTrap::InvalidExponent => exponent_operand_context_diagnostic(context),
        FastNumericTrap::FloatNonFinite => float_non_finite_diagnostic(context),
    }
}

/// A total decimal operation needs no result allocation when its value is
/// discarded. Its guard still uses the ordinary exponent and divisor policy.
pub(crate) fn check_template_decimal_guard(
    facts: &ResolvedOperation,
    right: Option<&ConstValuePayload>,
    literal_zero: Option<bool>,
    strings: &mut StringTable,
) -> Result<(), ConstantFoldError> {
    use num_traits::Zero;
    let ResolvedOperationKind::Numeric(numeric) = facts.kind else {
        unreachable!("typed decimal operation")
    };
    let mut context = NumericFoldFailure {
        operator: &facts.operator,
        span: facts.span,
        string_table: strings,
        domain: numeric.domain,
        inside_dec_power_exponent: false,
    };
    match numeric.operator {
        operator if operator.has_divisor() => {
            let zero = literal_zero.or_else(|| match right? {
                ConstValuePayload::Number(number) => Some(number.coefficient().is_zero()),
                value => integer_value_from_payload(value).map(|value| value == 0),
            });
            if zero.is_some_and(|zero| NumberValue::check_divisor(zero).is_err()) {
                return divide_by_zero_error(&mut context);
            }
        }
        NumericOperator::Power => {
            if let Some(ConstValuePayload::FixedScalar(exponent)) = right
                && NumberValue::check_exponent(exponent.as_i64().expect("I32 exponent")).is_err()
            {
                return exponent_operand_context_error(&mut context);
            }
        }
        _ => {}
    }
    Ok(())
}

/// Check one template arithmetic step with the same value and trap policy as
/// ordinary opportunistic folding. No representative value is interned.
pub(crate) fn fold_template_arithmetic(
    left: &ConstValuePayload,
    right: Option<&ConstValuePayload>,
    facts: &ResolvedOperation,
    strings: &mut StringTable,
    inside_exponent: bool,
) -> Result<Option<ConstValuePayload>, ConstantFoldError> {
    if let Some(right) = right {
        return match binary_payload(
            left,
            right,
            facts,
            facts.span,
            strings,
            inside_exponent,
            FoldRequirement::Opportunistic,
        )? {
            PayloadFoldOutcome::Folded(value) => Ok(Some(value)),
            PayloadFoldOutcome::NotConstant => Ok(None),
            PayloadFoldOutcome::TextUnavailable(error) => Err(ConstantFoldError::Diagnostic(error)),
        };
    }
    numeric_negation_payload(left, strings, facts, inside_exponent).map(Some)
}

fn binary_payload(
    left: &ConstValuePayload,
    right: &ConstValuePayload,
    facts: &ResolvedOperation,
    span: Option<SourceSpan>,
    strings: &mut StringTable,
    inside_dec_power_exponent: bool,
    requirement: FoldRequirement,
) -> Result<PayloadFoldOutcome, ConstantFoldError> {
    if let ResolvedOperationKind::Numeric(numeric) = &facts.kind {
        let mut context = NumericFoldFailure {
            operator: &facts.operator,
            span: facts.span,
            string_table: strings,
            domain: numeric.domain,
            inside_dec_power_exponent,
        };
        if numeric.semantics.is_fast() {
            let folded = fold_fast_numeric_binary(left, right, numeric)?;
            return folded.into_payload_outcome(requirement, &mut context);
        }
        let folded = fold_numeric_binary(left, right, numeric, &mut context)?;
        return Ok(PayloadFoldOutcome::Folded(folded));
    }
    if let ResolvedOperationKind::Comparison(comparison) = &facts.kind {
        return Ok(
            match fold_numeric_comparison(left, right, &facts.operator, comparison) {
                Some(value) => PayloadFoldOutcome::Folded(ConstValuePayload::Bool(value)),
                None => PayloadFoldOutcome::NotConstant,
            },
        );
    }
    let value = match (left, right) {
        (ConstValuePayload::Bool(left), ConstValuePayload::Bool(right)) => match facts.operator {
            Operator::And => Some(*left && *right),
            Operator::Or => Some(*left || *right),
            Operator::Equality => Some(left == right),
            Operator::NotEqual => Some(left != right),
            _ => invalid_operator_for_compile_time_type(&facts.operator, strings, facts.span)?,
        },
        (ConstValuePayload::FixedScalar(_), ConstValuePayload::FixedScalar(_))
        | (ConstValuePayload::Char(_), ConstValuePayload::Char(_)) => {
            fold_nonnumeric_order(left, right, &facts.operator)
        }
        (ConstValuePayload::String(_), ConstValuePayload::String(_)) => {
            if !matches!(facts.operator, Operator::Equality | Operator::NotEqual) {
                invalid_operator_for_compile_time_type::<()>(&facts.operator, strings, facts.span)?;
            }
            match fold_text_equality(left, right, &facts.operator, span, strings) {
                Ok(value) => value,
                Err(diagnostic) => return Ok(PayloadFoldOutcome::TextUnavailable(diagnostic)),
            }
        }
        _ => None,
    };
    Ok(match value {
        Some(value) => PayloadFoldOutcome::Folded(ConstValuePayload::Bool(value)),
        None => PayloadFoldOutcome::NotConstant,
    })
}

/// Payload families an explicit `#` constant may take when it replaces an operand.
///
/// WHY: numeric operators fold scalar payloads, while equality comparisons, template
/// interpolation, and trusted text calls read `String` payloads. One replacement rule serves every
/// consumer, so an explicit constant reaches the fold engine the same way whichever one reads it.
#[derive(Clone, Copy)]
pub(crate) enum ExplicitConstantPayload {
    Numeric,
    Text,
    Any,
}

impl ExplicitConstantPayload {
    fn accepts(self, payload: &ConstValuePayload) -> bool {
        match self {
            Self::Numeric => matches!(
                payload,
                ConstValuePayload::FixedScalar(_) | ConstValuePayload::Number(_)
            ),
            Self::Text => matches!(payload, ConstValuePayload::String(_)),
            Self::Any => true,
        }
    }
}

/// Replace an operand that names an explicit `#` constant with that constant's value.
///
/// WHAT: a reference, a zero-projection copy, or a field of an explicit record constant becomes a
/// constant occurrence that keeps the authored metadata and the selected value's provenance.
/// Returns `None` unless the operand has one result backed by an explicit constant of the same
/// type and an accepted payload.
/// WHY: an explicit constant has one value wherever it is named, so operators, template
/// interpolation, and trusted host calls must read the same value.
pub(crate) fn explicit_constant_operand(
    operand: OwnedExpr,
    payloads: ExplicitConstantPayload,
    context: &ScopeContext,
    path_fork: &PathInternerFork,
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> Result<Option<OwnedExpr>, ExpressionConstructionFailure> {
    let view = expressions.view_owned(operand)?;
    // WHY: only a single success value can name an explicit constant. A template head may hold a
    // call with no or several success values; that keeps its own diagnostic instead of hitting
    // the single-value invariant of `value_type_id`.
    let Some(type_id) = view.success_shape().single() else {
        return Ok(None);
    };
    let path = match view.operation() {
        ExpressionOperationView::Reference(path) => path,
        ExpressionOperationView::Copy(place) if place.projections().len() == 0 => {
            place.metadata().root
        }
        ExpressionOperationView::FieldAccess { .. } | ExpressionOperationView::Copy(_) => {
            let Some(replacement) = project_explicit_const_record_field(
                operand,
                context,
                path_fork,
                expressions,
                const_values,
            )?
            else {
                return Ok(None);
            };
            let replacement_view = expressions.view_owned(replacement)?;
            let ExpressionOp::Constant(value) = replacement_view.operation_id() else {
                return Ok(None);
            };
            if replacement_view.success_shape().single() != Some(type_id)
                || admitted_constant_metadata(value, type_id, payloads, const_values).is_none()
            {
                return Ok(None);
            }
            return Ok(Some(
                expressions.preserve_authored_metadata(replacement, operand)?,
            ));
        }
        _ => return Ok(None),
    };
    let Some(value) = context.explicit_constant_value(&path, path_fork, const_values) else {
        return Ok(None);
    };
    let Some(metadata) = admitted_constant_metadata(value, type_id, payloads, const_values) else {
        return Ok(None);
    };
    let mut input = view.to_completed_input(expressions)?;
    input.operation = ExpressionOp::Constant(value);
    input.error_type = None;
    let value_provenance = &metadata.synthetic_interface_provenance;
    // The fold engine combines occurrence dependencies when evaluating a selected expression.
    if !value_provenance.is_empty() {
        let occurrence = input.occurrence.get_or_insert_with(|| OccurrenceFacts {
            provenance: SyntheticInterfaceProvenance::empty(),
            diagnostic_spelling: None,
        });
        occurrence.provenance.merge(value_provenance);
    }
    Ok(Some(expressions.commit_replacement(input)?))
}

fn admitted_constant_metadata(
    value: ConstValueId,
    type_id: TypeId,
    payloads: ExplicitConstantPayload,
    const_values: &ConstValueStore,
) -> Option<&ConstValueMetadata> {
    let metadata = const_values.metadata(value)?;
    let payload = const_values.payload(value)?;
    (metadata.type_id == type_id && payloads.accepts(payload)).then_some(metadata)
}

pub(crate) fn constant_fold(
    root: ExprId,
    builder: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    services: FoldServices<'_>,
    requirement: FoldRequirement,
) -> Result<ConstantFoldOutcome, ConstantFoldError> {
    constant_fold_with_dec_power_exponent_depth(root, builder, constants, services, requirement, 0)
}

/// Fold a required initializer with its composite operands available for comparison.
pub(crate) fn constant_fold_initializer(
    root: ExprId,
    builder: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    services: FoldServices<'_>,
    types: &TypeEnvironment,
    paths: &PathInternerFork,
) -> Result<ConstantFoldOutcome, ConstantFoldError> {
    let scope = services.scope;
    // Folding replaces the authored operation. Apply const-body eligibility before that
    // replacement, including operands that a short circuit would skip.
    if scope.is_some_and(ScopeContext::is_const_body)
        && let Some(refusal) =
            crate::compiler_frontend::ast::const_values::binding::visit_ingestion_operands(
                root,
                builder,
                true,
                |_| {},
                services.string_table,
            )?
    {
        return Err(refusal.into());
    }
    fold_root(
        root,
        builder,
        constants,
        services,
        FoldBoundary::Content {
            types,
            requirement: FoldRequirement::Required,
        },
        |path, prefix| scope?.explicit_constant_value(&path, paths, prefix),
        0,
    )
}

/// Fold a completed expression that is already known to sit inside a `Dec` power's exponent.
///
/// WHAT: starts the fold walk with the retained exponent nesting depth.
/// WHY: expression construction folds each operator as soon as its operands are constant, so an
///      `I32` exponent overflow is reported before any enclosing `Dec` power is completed. The
///      caller supplies the structural depth it read from the authored power sequence.
pub(crate) fn constant_fold_with_dec_power_exponent_depth(
    root: ExprId,
    builder: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    services: FoldServices<'_>,
    requirement: FoldRequirement,
    initial_dec_power_exponent_depth: u32,
) -> Result<ConstantFoldOutcome, ConstantFoldError> {
    #[cfg(feature = "benchmark_counters")]
    increment_frontend_counter(FrontendCounter::CensusConstantFoldEntries);
    let outcome = fold_root(
        root,
        builder,
        constants,
        services,
        FoldBoundary::Runtime { requirement },
        |_, _| None,
        initial_dec_power_exponent_depth,
    )?;
    #[cfg(feature = "benchmark_counters")]
    match &outcome {
        ConstantFoldOutcome::Folded(_) => {
            increment_frontend_counter(FrontendCounter::CensusFoldOutcomeFolded)
        }
        ConstantFoldOutcome::NotConstant(_) => {
            increment_frontend_counter(FrontendCounter::CensusFoldOutcomeRuntime)
        }
        ConstantFoldOutcome::Refused { .. } => {
            increment_frontend_counter(FrontendCounter::CensusFoldOutcomeTextUnavailable)
        }
    }
    Ok(outcome)
}

#[derive(Clone, Copy)]
enum BindingFoldCoverage {
    Changed,
    All,
}

/// Scope, registry and failure policy for one loop-binding substitution.
#[derive(Clone, Copy)]
pub(crate) struct BindingFold<'a> {
    scope: Option<&'a ScopeContext>,
    registry: Option<&'a ExternalPackageRegistry>,
    requirement: FoldRequirement,
    coverage: BindingFoldCoverage,
}

impl<'a> BindingFold<'a> {
    /// Keep failures discovered through substituted bindings for the template receiver.
    pub(crate) fn speculative(
        scope: Option<&'a ScopeContext>,
        registry: Option<&'a ExternalPackageRegistry>,
    ) -> Self {
        Self {
            scope,
            registry,
            requirement: FoldRequirement::Opportunistic,
            coverage: BindingFoldCoverage::Changed,
        }
    }

    /// A selected aggregate subject must settle every operand, even when binding
    /// substitution left that operand unchanged.
    pub(crate) fn selected_subject(
        scope: Option<&'a ScopeContext>,
        registry: Option<&'a ExternalPackageRegistry>,
    ) -> Self {
        Self {
            scope,
            registry,
            requirement: FoldRequirement::Opportunistic,
            coverage: BindingFoldCoverage::All,
        }
    }

    /// A fold refusal is reported to the constant-required receiver.
    pub(crate) fn strict(
        scope: Option<&'a ScopeContext>,
        registry: Option<&'a ExternalPackageRegistry>,
    ) -> Self {
        Self {
            scope,
            registry,
            requirement: FoldRequirement::Required,
            coverage: BindingFoldCoverage::Changed,
        }
    }
}

/// One binding substitution walk: the rewritten root and the refusal it recorded.
///
/// WHAT: a speculative walk keeps the first refusal beside the expression it left unfolded.
/// WHY: the caller reads that refusal directly instead of re-evaluating the same expression to
///      recover an outcome the walk already discarded. A strict walk reports its refusal as an
///      error, so its result never carries one.
#[derive(Debug)]
pub(crate) struct BindingFoldResult {
    pub(crate) expression: ExprId,
    pub(crate) refusal: Option<ConstantFoldRefusalReason>,
}

/// One step of the binding substitution walk. Frames hold ids and a result base only.
#[derive(Clone, Copy)]
enum SubstituteStep {
    /// Defer exponent arithmetic until its owning Dec power can classify it.
    Enter(ExprId, bool),
    /// Only visit a logical right operand if the completed left requires it.
    SelectRight {
        expression: ExprId,
        operation: LogicalOperator,
        right: ExprId,
        base: usize,
    },
    /// Rewrite `expression` once its children have pushed their pairs from `base` onwards.
    Complete {
        expression: ExprId,
        base: usize,
        /// Whether a speculative fold may run on the rewritten row.
        can_fold: bool,
    },
}

/// Work stack and results for one substitution walk. A settled expression pushes one
/// `(original, replacement)` pair, so a parent's pairs are the slice from its `base`.
#[derive(Default)]
pub(crate) struct SubstituteWalk {
    rewritten: rustc_hash::FxHashMap<ExprId, ExprId>,
    steps: Vec<SubstituteStep>,
    results: Vec<(ExprId, ExprId)>,
    children: Vec<ExprId>,
    /// The refusal a speculative fold reported, which the returned root stays unfolded for.
    refusal: Option<ConstantFoldRefusalReason>,
}

/// Substitute loop bindings without erasing coercion, template or runtime structure.
///
/// Rewrites bindings under `root` and speculatively folds rewritten constant parents. The walk is
/// iterative, so nesting depth grows the heap work stack rather than the Rust stack. Children are
/// visited in authored order and memoised when their substitution result settles.
pub(crate) fn fold_expression_with_bindings(
    root: ExprId,
    builder: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    strings: &mut StringTable,
    folding: BindingFold<'_>,
    mut lookup: impl FnMut(PathId) -> Option<ExprId>,
) -> Result<BindingFoldResult, ConstantFoldError> {
    let mut walk = SubstituteWalk::new(root);
    while let Some((original, replacement)) =
        walk.next(builder, constants, strings, folding, &mut lookup)?
    {
        walk.settle(original, replacement);
    }
    walk.finish()
}

/// Selects the member at `index` from the completed record a field read's `base` holds.
///
/// The replacement keeps the read's authored metadata and carries the returned dependencies of
/// every traversed value. `None` means the base is not a completed record.
pub(crate) fn project_completed_field(
    authored: ExprId,
    base: ExprId,
    index: usize,
    builder: &mut AstExpressionBuilder,
    constants: &ConstValueStore,
) -> Result<Option<(ExprId, SyntheticInterfaceProvenance)>, ConstantFoldError> {
    let lost = || {
        InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Field projection lost its completed record member.",
        )
    };
    let base = builder.view(base)?;
    let mut value = match base.operation() {
        ExpressionOperationView::Constant(value) => value,
        ExpressionOperationView::Reference(path) => {
            let Some(value) = constants.value_for_path(&path) else {
                return Ok(None);
            };
            value
        }
        _ => return Ok(None),
    };
    let mut provenance = base
        .occurrence_facts()
        .map(|facts| facts.provenance.clone())
        .unwrap_or_default();
    let field = loop {
        let metadata = constants.metadata(value).ok_or_else(lost)?;
        provenance = provenance.union(&metadata.synthetic_interface_provenance);
        match constants.payload(value) {
            Some(ConstValuePayload::Coerced(inner)) => value = *inner,
            Some(ConstValuePayload::Record(fields) | ConstValuePayload::Choice { fields, .. }) => {
                break fields.get(index).ok_or_else(lost)?.value;
            }
            _ => return Ok(None),
        }
    };
    let metadata = constants.metadata(field).ok_or_else(lost)?;
    provenance = provenance.union(&metadata.synthetic_interface_provenance);
    let view = builder.view(authored)?;
    let selected = builder.constant(field, metadata.type_id, view.span(), view.value_mode())?;
    let selected = builder.with_synthetic_interface_provenance(selected, provenance.clone())?;
    let selected = builder.preserve_authored_metadata(selected, builder.own(authored))?;
    Ok(Some((selected.id(), provenance)))
}

impl SubstituteWalk {
    pub(crate) fn new(root: ExprId) -> Self {
        Self {
            steps: vec![SubstituteStep::Enter(root, false)],
            ..Self::default()
        }
    }

    /// Yield a rewritten parent before memoising it. The template reducer can now
    /// materialise a projection with its own work meter and nested template context.
    pub(crate) fn next(
        &mut self,
        builder: &mut AstExpressionBuilder,
        constants: &mut ConstValueStore,
        strings: &mut StringTable,
        folding: BindingFold<'_>,
        mut lookup: impl FnMut(PathId) -> Option<ExprId>,
    ) -> Result<Option<(ExprId, ExprId)>, ConstantFoldError> {
        while let Some(step) = self.steps.pop() {
            match step {
                SubstituteStep::Enter(expression, in_exponent) => {
                    if let Some(&result) = self.rewritten.get(&expression) {
                        self.results.push((expression, result));
                        continue;
                    }
                    let view = builder.view(expression)?;
                    if let ExpressionOperationView::Reference(path) = view.operation() {
                        let result = lookup(path).unwrap_or(expression);
                        builder.view(result)?;
                        self.rewritten.insert(expression, result);
                        self.results.push((expression, result));
                        continue;
                    }
                    let can_fold = match view.operation() {
                        ExpressionOperationView::Call(_) => {
                            registered_external_const_eval_op(view, folding.registry).is_some()
                        }
                        ExpressionOperationView::NumericUnary { .. }
                        | ExpressionOperationView::NumericBinary { .. }
                        | ExpressionOperationView::LogicalNot { .. }
                        | ExpressionOperationView::LogicalBinary { .. }
                        | ExpressionOperationView::Compare { .. }
                        | ExpressionOperationView::Cast { .. }
                        | ExpressionOperationView::Range { .. } => true,
                        _ => false,
                    };
                    let base = self.results.len();
                    if let ExpressionOperationView::LogicalBinary {
                        left,
                        right,
                        operation,
                    } = view.operation()
                    {
                        self.steps.push(SubstituteStep::SelectRight {
                            expression,
                            operation,
                            right: right.id(),
                            base,
                        });
                        self.steps.push(SubstituteStep::Enter(left.id(), false));
                        continue;
                    }
                    self.steps.push(SubstituteStep::Complete {
                        expression,
                        base,
                        can_fold: can_fold && !in_exponent,
                    });
                    if let ExpressionOperationView::NumericBinary { left, right, facts } =
                        view.operation()
                        && facts.is_dec_power()
                    {
                        self.steps.push(SubstituteStep::Enter(right.id(), true));
                        self.steps
                            .push(SubstituteStep::Enter(left.id(), in_exponent));
                        continue;
                    }
                    view.visit_children(|child| self.children.push(child.id()));
                    self.steps.extend(
                        self.children
                            .drain(..)
                            .rev()
                            .map(|child| SubstituteStep::Enter(child, in_exponent)),
                    );
                }
                SubstituteStep::SelectRight {
                    expression,
                    operation,
                    right,
                    base,
                } => {
                    let left = self.results[base].1;
                    if let ExpressionOperationView::Constant(value) =
                        builder.view(left)?.operation()
                        && let Some(ConstValuePayload::Bool(value)) = constants.payload(value)
                        && *value == matches!(operation, LogicalOperator::Or)
                    {
                        self.results.truncate(base);
                        let selected = builder.preserve_authored_metadata(
                            builder.own(left),
                            builder.own(expression),
                        )?;
                        return Ok(Some((expression, selected.id())));
                    }
                    self.steps.push(SubstituteStep::Complete {
                        expression,
                        base,
                        can_fold: true,
                    });
                    self.steps.push(SubstituteStep::Enter(right, false));
                }
                SubstituteStep::Complete {
                    expression,
                    base,
                    can_fold,
                } => {
                    let root = builder.own(expression);
                    let replacements = builder.own_slice(&self.results[base..]);
                    let mut result = rewrite_expression_children(builder, root, replacements)?.id();
                    // A field read of a substituted record binding selects its member.
                    if result != expression
                        && matches!(folding.coverage, BindingFoldCoverage::Changed)
                        && let ExpressionOperationView::FieldAccess {
                            base,
                            common_index: Some(common_index),
                            ..
                        } = builder.view(result)?.operation()
                    {
                        let base = base.id();
                        if let Some((selected, _)) = project_completed_field(
                            result,
                            base,
                            common_index as usize,
                            builder,
                            constants,
                        )? {
                            result = selected;
                        }
                    }
                    if can_fold
                        && (result != expression
                            || matches!(folding.coverage, BindingFoldCoverage::All))
                    {
                        // Only substitution can turn a binding-dependent operation into a
                        // known failure. The template receiver decides whether to diagnose it
                        // or keep the original loop, even when the parent is a constructor.
                        let speculative = folding.requirement == FoldRequirement::Opportunistic;
                        let refusal = match constant_fold(
                            result,
                            builder,
                            constants,
                            FoldServices::new(&mut *strings, folding.scope, folding.registry)
                                .recover_cast_failure(speculative),
                            folding.requirement,
                        ) {
                            Ok(
                                ConstantFoldOutcome::Folded(root)
                                | ConstantFoldOutcome::NotConstant(root),
                            ) => {
                                result = root;
                                None
                            }
                            Ok(ConstantFoldOutcome::Refused { reason, .. }) => Some(reason),
                            Err(ConstantFoldError::NumericFailure(diagnostic)) if speculative => {
                                Some(ConstantFoldRefusalReason::NumericFailure(diagnostic))
                            }
                            // Capacity exhaustion is never a speculative refusal: it must reach the module build.
                            Err(ConstantFoldError::Diagnostic(diagnostic))
                                if speculative && diagnostic.code() != "MOTH-SYNTAX-0037" =>
                            {
                                None
                            }
                            Err(error) => return Err(error),
                        };
                        if let Some(reason) = refusal {
                            if !speculative {
                                return Err(reason.into_draft().into());
                            }
                            self.refusal.get_or_insert(reason);
                            if matches!(folding.coverage, BindingFoldCoverage::All) {
                                // A required selector cannot publish a parent after a refused child.
                                self.results.clear();
                                self.results.push((expression, result));
                                return Ok(None);
                            }
                        }
                    }
                    self.results.truncate(base);
                    return Ok(Some((expression, result)));
                }
            }
        }
        Ok(None)
    }

    pub(crate) fn settle(&mut self, original: ExprId, result: ExprId) {
        self.rewritten.insert(original, result);
        self.results.push((original, result));
    }

    pub(crate) fn finish(mut self) -> Result<BindingFoldResult, ConstantFoldError> {
        match self.results.pop() {
            Some((_, expression)) => Ok(BindingFoldResult {
                expression,
                refusal: self.refusal,
            }),
            None => Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Binding substitution finished without a root result.",
            )
            .into()),
        }
    }
}

/// Fold `root` as constant content, returning its value without writing expression rows.
///
/// WHY: const execution and constant resolution consume only the value; a replacement row
///      committed here would never be referenced.
pub(crate) fn fold_value_with_constants(
    root: ExprId,
    builder: &AstExpressionBuilder,
    constants: &mut ConstValueStore,
    services: FoldServices<'_>,
    types: &TypeEnvironment,
    requirement: FoldRequirement,
    mut lookup: impl FnMut(PathId) -> Option<ConstValueId>,
) -> Result<ConstantValueFold, ConstantFoldError> {
    fold_value(
        root,
        builder,
        constants,
        services,
        FoldBoundary::Content { types, requirement },
        |path, _| lookup(path),
        0,
    )
}

/// Complete one original expression from already settled child values, without rewriting its row.
///
/// A cast takes the source as its single slot and inherits only source provenance.
/// Other operands have already executed in authored order and arrive here in resolved slot order.
pub(crate) fn fold_completed_content(
    root: ExprId,
    builder: &AstExpressionBuilder,
    constants: &mut ConstValueStore,
    services: FoldServices<'_>,
    types: &TypeEnvironment,
    children: &[Option<ConstValueId>],
    dec_power_exponent_depth: u32,
) -> Result<ConstantValueFold, ConstantFoldError> {
    stage_fold_value(
        builder,
        constants,
        services,
        FoldBoundary::Content {
            types,
            requirement: FoldRequirement::Required,
        },
        |_, _| None,
        dec_power_exponent_depth,
        |context| {
            let expression = builder.view(root)?;
            if !matches!(expression.success_shape(), SuccessShape::One(_)) {
                return Ok(None);
            }
            match expression.operation() {
                ExpressionOperationView::Constant(_) => {
                    child_slots::<0>(children)?;
                    let mut walk = FoldWalk::default();
                    match context.enter(&mut walk, expression)? {
                        FoldEntry::Settled(value) => Ok(value),
                        FoldEntry::Deferred => unreachable!("constant entry must settle"),
                    }
                }
                ExpressionOperationView::Cast { facts, .. } => {
                    let Some(policy) = context.cast_policy(expression, facts)? else {
                        return Ok(None);
                    };
                    context.complete_cast(expression, policy, children)
                }
                _ => {
                    let mut provenance = SyntheticInterfaceProvenance::default();
                    for &child in children.iter().flatten() {
                        if let Some(metadata) = context.values.metadata(child) {
                            provenance.merge(&metadata.synthetic_interface_provenance);
                        }
                    }
                    let Some(result) = context.complete(expression, children)? else {
                        return Ok(None);
                    };
                    Ok(Some(
                        context
                            .values
                            .with_completed_root_provenance(result, &provenance)?,
                    ))
                }
            }
        },
    )
}

/// Fold one constant-boundary expression (a declaration or signature default).
///
/// Unlike [`constant_fold`], this materialises every foldable constructor (collections, records, choices,
/// ranges and coercions) so the stored constant carries its full shape.
pub(crate) fn fold_constant_content(
    root: ExprId,
    builder: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    services: FoldServices<'_>,
    types: &TypeEnvironment,
) -> Result<ConstantFoldOutcome, ConstantFoldError> {
    fold_root(
        root,
        builder,
        constants,
        services,
        FoldBoundary::Content {
            types,
            requirement: FoldRequirement::Required,
        },
        |_, _| None,
        0,
    )
}

/// Returns the trusted operation for a Runtime Host call with zero or several result slots.
/// One-slot calls keep the scalar path, which folds them to one `Constant`.
fn multi_result_host_op(
    boundary: FoldBoundary<'_>,
    expression: ExpressionView<'_>,
    registry: Option<&ExternalPackageRegistry>,
) -> Option<TextConstEvalOp> {
    if !matches!(boundary, FoldBoundary::Runtime { .. })
        || matches!(expression.success_shape(), SuccessShape::One(_))
    {
        return None;
    }
    match registered_external_const_eval_op(expression, registry)? {
        ExternalConstEvalOp::Text(operation) => Some(operation),
    }
}

/// Fold `root` and commit the rows that carry its constant result.
fn fold_root(
    root: ExprId,
    builder: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    services: FoldServices<'_>,
    boundary: FoldBoundary<'_>,
    lookup: impl FnMut(PathId, &ConstValueStore) -> Option<ConstValueId>,
    initial_dec_power_exponent_depth: u32,
) -> Result<ConstantFoldOutcome, ConstantFoldError> {
    let view = builder.view(root)?;
    if let Some(operation) = multi_result_host_op(boundary, view, services.registry) {
        // A Host call with zero or several results folds into one constant result block. Its slot
        // rows commit as one unit; a refused or unsettled call leaves the authored call intact.
        let FoldServices {
            string_table: strings,
            scope,
            registry,
            recover_cast_failure,
            comparison_work,
        } = services;
        let block_scope = scope.map(|context| context.scope);
        let mut refusal = None;
        let slots = constants.stage_values(|values| {
            let mut context = FoldContext {
                values,
                strings,
                lookup,
                boundary,
                recover_cast_failure,
                comparison_work,
                scope,
                registry,
                expressions: &*builder,
                refusal: None,
                external_calls: ExternalCallScratch::default(),
                dec_power_exponent_depth: initial_dec_power_exponent_depth,
            };
            let slots = context.fold_host_result_slots(operation, view)?;
            refusal = context.refusal;
            Ok::<_, ConstantFoldError>(if refusal.is_some() || block_scope.is_none() {
                None
            } else {
                slots
            })
        })?;
        if let Some(reason) = refusal {
            return Ok(ConstantFoldOutcome::Refused { root, reason });
        }
        let (Some(slots), Some(block_scope)) = (slots, block_scope) else {
            return Ok(ConstantFoldOutcome::NotConstant(root));
        };
        let eligibility = folded_constant_eligibility(view);
        return Ok(ConstantFoldOutcome::Folded(
            commit_constant_result_block(builder, root, &slots, block_scope, eligibility)?.id(),
        ));
    }
    let value = match fold_value(
        root,
        builder,
        constants,
        services,
        boundary,
        lookup,
        initial_dec_power_exponent_depth,
    )? {
        ConstantValueFold::Value(value) => value,
        ConstantValueFold::NotConstant => return Ok(ConstantFoldOutcome::NotConstant(root)),
        ConstantValueFold::Refused(reason) => {
            return Ok(ConstantFoldOutcome::Refused { root, reason });
        }
    };
    if matches!(
        view.operation(),
        ExpressionOperationView::Constant(existing) if existing == value
    ) {
        return Ok(ConstantFoldOutcome::Folded(root));
    }
    // A builtin cast result, including a Catch that resolves to one, carries only its source's
    // provenance. The handler named by a Catch occurrence is never part of the success value.
    let cast_root = matches!(
        view.operation(),
        ExpressionOperationView::Cast { .. }
            | ExpressionOperationView::ValueBlock(ValueBlock::Catch(_))
    );
    let occurrence = view.occurrence_facts().map(|facts| {
        let mut facts = facts.clone();
        if cast_root {
            facts.provenance = constants
                .metadata(value)
                .map(|source| source.synthetic_interface_provenance.clone())
                .unwrap_or_default();
        }
        facts
    });
    let input = CompletedExpressionInput {
        operation: ExpressionOp::Constant(value),
        success: view.success_shape(),
        error_type: None,
        span: view.span(),
        value_mode: view.value_mode(),
        classification: view.classification(),
        failure: folded_constant_eligibility(view),
        occurrence,
    };
    Ok(ConstantFoldOutcome::Folded(
        builder.commit_replacement(input)?.id(),
    ))
}

/// The failure facts a folded replacement of `view` keeps.
///
/// WHY: a folded constant cannot fail at runtime, so it keeps only the authored eligibility of the
///      operation it replaces, never origins or witnesses. A Catch with a Handler keeps none,
///      matching baseline `fold_resolved_cast`.
fn folded_constant_eligibility(view: ExpressionView<'_>) -> Option<ExpressionFailureFacts> {
    match view.operation() {
        ExpressionOperationView::ValueBlock(ValueBlock::Catch(block))
            if matches!(block.handler, FallibleHandling::Handler { .. }) =>
        {
            None
        }
        _ => view
            .failure_facts()
            .map(ExpressionFailureFacts::folded_constant_eligibility)
            .filter(|facts| *facts != ExpressionFailureFacts::default()),
    }
}

/// Run one staged fold walk over `root` without writing expression rows.
///
/// The walk's reachable values commit to `constants` only when it settles to a value; a refusal
/// or non-constant result publishes nothing.
fn fold_value(
    root: ExprId,
    builder: &AstExpressionBuilder,
    constants: &mut ConstValueStore,
    services: FoldServices<'_>,
    boundary: FoldBoundary<'_>,
    lookup: impl FnMut(PathId, &ConstValueStore) -> Option<ConstValueId>,
    initial_dec_power_exponent_depth: u32,
) -> Result<ConstantValueFold, ConstantFoldError> {
    stage_fold_value(
        builder,
        constants,
        services,
        boundary,
        lookup,
        initial_dec_power_exponent_depth,
        |context| context.fold_walk(root),
    )
}

/// Stage either a walk or a completed node under the same publication and refusal rules.
fn stage_fold_value<F: FnMut(PathId, &ConstValueStore) -> Option<ConstValueId>>(
    builder: &AstExpressionBuilder,
    constants: &mut ConstValueStore,
    services: FoldServices<'_>,
    boundary: FoldBoundary<'_>,
    lookup: F,
    initial_dec_power_exponent_depth: u32,
    evaluate: impl FnOnce(
        &mut FoldContext<'_, '_, F>,
    ) -> Result<Option<ConstValueId>, ConstantFoldError>,
) -> Result<ConstantValueFold, ConstantFoldError> {
    let FoldServices {
        string_table: strings,
        scope,
        registry,
        recover_cast_failure,
        comparison_work,
    } = services;
    let mut refusal = None;
    let value = constants.stage_values(|values| {
        let mut context = FoldContext {
            values,
            strings,
            lookup,
            boundary,
            recover_cast_failure,
            comparison_work,
            scope,
            registry,
            expressions: builder,
            refusal: None,
            external_calls: ExternalCallScratch::default(),
            dec_power_exponent_depth: initial_dec_power_exponent_depth,
        };
        let value = evaluate(&mut context)?;
        refusal = context.refusal;
        Ok::<_, ConstantFoldError>(if refusal.is_some() { None } else { value })
    })?;
    Ok(match (refusal, value) {
        (Some(reason), _) => ConstantValueFold::Refused(reason),
        (None, Some(value)) => ConstantValueFold::Value(value),
        (None, None) => ConstantValueFold::NotConstant,
    })
}

fn attach_source_config_origin_labels(
    mut diagnostic: DiagnosticDraft,
    provenances: &[&SyntheticInterfaceProvenance],
    string_table: &mut StringTable,
    scope_context: Option<&ScopeContext>,
) -> Result<DiagnosticDraft, ConstantFoldError> {
    let mut input_names = provenances
        .iter()
        .flat_map(|provenance| provenance.source_config_member_names())
        .collect::<Vec<_>>();
    input_names.sort_unstable();
    input_names.dedup();
    if input_names.is_empty() {
        return Ok(diagnostic);
    }

    let Some(scope_context) = scope_context else {
        return Err(InfrastructureFailure::internal(CompilerStage::ConstantEvaluation,
            "A numeric compile-time diagnostic retained source $config provenance without its owning scope resolver.",
        )
        .into());
    };

    for input_name in input_names {
        let Some((origin, Some(label_span))) =
            scope_context.source_config_diagnostic_origin(input_name)
        else {
            return Err(InfrastructureFailure::internal(CompilerStage::ConstantEvaluation, format!(
                "A numeric compile-time diagnostic retained source $config input '{input_name}' without a matching resolver origin and source anchor."
            ))
            .into());
        };
        diagnostic = diagnostic.with_label(
            Some(label_span),
            Some(LabelDraftMessage::ConfigInputOrigin {
                input_name: string_table.intern(input_name),
                origin,
            }),
        );
    }

    Ok(diagnostic)
}

fn compile_time_evaluation_diagnostic(
    reason: CompileTimeEvaluationErrorReason,
    operation: Option<String>,
    string_table: &mut StringTable,
    span: Option<SourceSpan>,
) -> ConstantFoldError {
    compile_time_evaluation_diagnostic_with_numeric_type(
        reason,
        operation,
        None,
        string_table,
        span,
    )
}

/// Builds a numeric failure that names the overflowing domain.
///
/// WHAT: interns the operation spelling and keeps the numeric domain as its typed value.
/// WHY: overflow diagnostics must say which type overflowed, and the fold owns the exact
///      `NumericScalar` domain while the diagnostic layer only renders typed facts.
fn compile_time_evaluation_diagnostic_with_numeric_type(
    reason: CompileTimeEvaluationErrorReason,
    operation: Option<String>,
    numeric_type: Option<NumericScalar>,
    string_table: &mut StringTable,
    span: Option<SourceSpan>,
) -> ConstantFoldError {
    let operation = operation.map(|operation| string_table.get_or_intern(operation));
    ConstantFoldError::NumericFailure(
        choices_control_flow::compile_time_evaluation_error_with_numeric_type(
            reason,
            operation,
            numeric_type,
            span,
        ),
    )
}

fn integer_overflow_diagnostic(ctx: &mut NumericFoldFailure<'_, '_>) -> ConstantFoldError {
    // An overflow inside a Dec power's exponent follows that power's I32 exponent rule, so it
    // reports the dedicated reason instead of a bare integer overflow.
    let reason = if ctx.inside_dec_power_exponent {
        CompileTimeEvaluationErrorReason::DecExponentIntegerOverflow
    } else {
        CompileTimeEvaluationErrorReason::IntegerOverflow
    };
    compile_time_evaluation_diagnostic_with_numeric_type(
        reason,
        Some(ctx.operator.to_str().to_string()),
        Some(ctx.domain),
        ctx.string_table,
        ctx.span,
    )
}

fn integer_overflow_error<T>(ctx: &mut NumericFoldFailure<'_, '_>) -> Result<T, ConstantFoldError> {
    Err(integer_overflow_diagnostic(ctx))
}

fn float_non_finite_diagnostic(ctx: &mut NumericFoldFailure<'_, '_>) -> ConstantFoldError {
    compile_time_evaluation_diagnostic_with_numeric_type(
        CompileTimeEvaluationErrorReason::FloatOverflow,
        Some(ctx.operator.to_str().to_string()),
        Some(ctx.domain),
        ctx.string_table,
        ctx.span,
    )
}

fn float_non_finite_error<T>(ctx: &mut NumericFoldFailure<'_, '_>) -> Result<T, ConstantFoldError> {
    Err(float_non_finite_diagnostic(ctx))
}

/// Shared failure context for one numeric fold attempt.
///
/// WHAT: carries the authored operator, its span, the operation's numeric domain, the enclosing
///       Dec power exponent state and the shared string table.
/// WHY: keeps the fold-function argument lists short while failures retain the same span and
///       operation identity that the standalone parameters provided, and lets an overflow name
///       the exact type that overflowed.
struct NumericFoldFailure<'table, 'operator> {
    operator: &'operator Operator,
    span: Option<SourceSpan>,
    string_table: &'table mut StringTable,
    /// Numeric domain the failing operation evaluated in.
    domain: NumericScalar,
    /// Whether the failure happened inside the exponent operand of a `Dec` power.
    inside_dec_power_exponent: bool,
}

fn checked_float_result(
    value: f64,
    precision: BinaryFloatPrecision,
    ctx: &mut NumericFoldFailure<'_, '_>,
) -> Result<f64, ConstantFoldError> {
    // Every numeric float domain rounds its semantic result once before the finite-value check.
    let rounded = precision.round(value);
    if rounded.is_finite() {
        Ok(rounded)
    } else {
        float_non_finite_error(ctx)
    }
}

/// Folds one integer operation exactly in `i128` and checks the result against the operation
/// domain's inclusive `range`, so every fixed integer type shares one set of rules.
fn checked_int_binary_result(
    lhs: i128,
    rhs: i128,
    (minimum, maximum): (i128, i128),
    numeric_operator: NumericOperator,
    ctx: &mut NumericFoldFailure<'_, '_>,
) -> Result<i128, ConstantFoldError> {
    let checked = match numeric_operator {
        NumericOperator::Add => lhs.checked_add(rhs),
        NumericOperator::Subtract => lhs.checked_sub(rhs),
        NumericOperator::Multiply => lhs.checked_mul(rhs),
        NumericOperator::IntegerDivide => {
            if rhs == 0 {
                return divide_by_zero_error(ctx);
            }

            lhs.checked_div(rhs)
        }
        NumericOperator::Remainder => {
            if rhs == 0 {
                return divide_by_zero_error(ctx);
            }

            // Remainder by -1 is zero even where the paired quotient overflows.
            if rhs == -1 {
                Some(0)
            } else {
                lhs.checked_rem(rhs)
            }
        }
        NumericOperator::Power => {
            if rhs < 0 {
                return exponent_operand_context_error(ctx);
            }

            // Trivial bases have exact answers even when the exponent cannot fit u32. Other
            // powers use checked exponentiation, whose work grows logarithmically with exponent.
            if lhs == 0 {
                Some(if rhs == 0 { 1 } else { 0 })
            } else if lhs == 1 {
                Some(1)
            } else if lhs == -1 {
                Some(if rhs % 2 == 0 { 1 } else { -1 })
            } else {
                let Ok(exponent) = u32::try_from(rhs) else {
                    return integer_overflow_error(ctx);
                };
                lhs.checked_pow(exponent)
            }
        }
        NumericOperator::Divide | NumericOperator::Negate => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                format!(
                    "Integer folding received unsupported numeric operator '{}'",
                    ctx.operator.to_str()
                ),
            )
            .into());
        }
    };

    let Some(value) = checked else {
        return integer_overflow_error(ctx);
    };
    if !(minimum..=maximum).contains(&value) {
        return integer_overflow_error(ctx);
    }

    Ok(value)
}

fn divide_by_zero_diagnostic(ctx: &mut NumericFoldFailure<'_, '_>) -> ConstantFoldError {
    compile_time_evaluation_diagnostic(
        CompileTimeEvaluationErrorReason::DivideByZero,
        None,
        ctx.string_table,
        ctx.span,
    )
}

fn divide_by_zero_error<T>(ctx: &mut NumericFoldFailure<'_, '_>) -> Result<T, ConstantFoldError> {
    Err(divide_by_zero_diagnostic(ctx))
}

fn exponent_operand_context_diagnostic(ctx: &mut NumericFoldFailure<'_, '_>) -> ConstantFoldError {
    compile_time_evaluation_diagnostic(
        CompileTimeEvaluationErrorReason::InvalidExponent,
        Some(ctx.operator.to_str().to_string()),
        ctx.string_table,
        ctx.span,
    )
}

fn exponent_operand_context_error<T>(
    ctx: &mut NumericFoldFailure<'_, '_>,
) -> Result<T, ConstantFoldError> {
    Err(exponent_operand_context_diagnostic(ctx))
}

fn invalid_operator_for_compile_time_type<T>(
    op: &Operator,
    string_table: &mut StringTable,
    span: Option<SourceSpan>,
) -> Result<T, ConstantFoldError> {
    Err(compile_time_evaluation_diagnostic(
        CompileTimeEvaluationErrorReason::InvalidOperatorForType,
        Some(op.to_str().to_string()),
        string_table,
        span,
    ))
}

fn integer_value_from_payload(expression: &ConstValuePayload) -> Option<i128> {
    match expression {
        ConstValuePayload::FixedScalar(value) => match value.scalar().class() {
            // The `u64` payload widens exactly into `i128`, so `U64` values above
            // `i64::MAX` keep their full unsigned value through checked folding and
            // comparison without a lossy intermediate.
            FixedScalarClass::SignedInteger => value.as_i64().map(i128::from),
            FixedScalarClass::UnsignedInteger => value.as_u64().map(i128::from),
            FixedScalarClass::BinaryFloat | FixedScalarClass::Octet => None,
        },
        _ => None,
    }
}

fn float_value_from_payload(expression: &ConstValuePayload) -> Option<f64> {
    match expression {
        ConstValuePayload::FixedScalar(value) => value.as_f64(),
        _ => None,
    }
}

fn float_operand_in_domain(
    expression: &ConstValuePayload,
    conversion: Option<NumericScalar>,
) -> Option<f64> {
    if let Some(target) = conversion {
        let precision = target.binary_float_precision()?;
        if let Some(integer) = integer_value_from_payload(expression) {
            return Some(precision.round_integer(integer));
        }
        return float_value_from_payload(expression).map(|value| precision.round(value));
    }

    float_value_from_payload(expression)
}

fn integer_result_payload(domain: NumericScalar, value: i128) -> ConstValuePayload {
    match domain {
        NumericScalar::Fixed(scalar) => match scalar.class() {
            FixedScalarClass::SignedInteger => {
                // The checked domain range immediately precedes construction.
                let value = i64::try_from(value).expect("signed fixed result fits its i64 carrier");
                let value = FixedScalarValue::signed(scalar, value)
                    .expect("checked result fits the signed fixed domain");
                ConstValuePayload::FixedScalar(value)
            }
            FixedScalarClass::UnsignedInteger => {
                // The checked domain range immediately precedes construction.
                let value =
                    u64::try_from(value).expect("unsigned fixed result fits its u64 carrier");
                let value = FixedScalarValue::unsigned(scalar, value)
                    .expect("checked result fits the unsigned fixed domain");
                ConstValuePayload::FixedScalar(value)
            }
            FixedScalarClass::BinaryFloat | FixedScalarClass::Octet => {
                crate::compiler_bug!(
                    CompilerStage::ConstantEvaluation,
                    "integer result domain must be an integer scalar"
                )
            }
        },
        NumericScalar::Number(_) => crate::compiler_bug!(
            CompilerStage::ConstantEvaluation,
            "Number results use the exact Number constructor"
        ),
    }
}

fn float_result_payload(domain: NumericScalar, value: f64) -> ConstValuePayload {
    match domain {
        NumericScalar::Fixed(scalar) if scalar.class() == FixedScalarClass::BinaryFloat => {
            let value = FixedScalarValue::binary_float(scalar, value)
                .expect("rounded finite result fits the fixed float domain");
            ConstValuePayload::FixedScalar(value)
        }
        NumericScalar::Fixed(_) | NumericScalar::Number(_) => crate::compiler_bug!(
            CompilerStage::ConstantEvaluation,
            "float result domain must be a binary float scalar"
        ),
    }
}

fn number_operand_in_domain(
    expression: &ConstValuePayload,
    scale: NumberScale,
    conversion: Option<NumericScalar>,
) -> Option<Cow<'_, NumberValue>> {
    match expression {
        ConstValuePayload::Number(value) if value.scale() == scale => Some(Cow::Borrowed(value)),
        // Exact fixed integers join the mixed-integer rule with their complete value,
        // including `U64` above `i64::MAX` and signed values below zero.
        ConstValuePayload::FixedScalar(_) if conversion == Some(NumericScalar::Number(scale)) => {
            integer_value_from_payload(expression)
                .map(|integer| Cow::Owned(NumberValue::from_integer(integer, scale)))
        }
        _ => None,
    }
}

fn fold_number_binary(
    lhs: &ConstValuePayload,
    rhs: &ConstValuePayload,
    numeric: &ResolvedNumericOperation,
    ctx: &mut NumericFoldFailure<'_, '_>,
) -> Result<ConstValuePayload, ConstantFoldError> {
    let numeric_operator = numeric.operator;
    let NumericScalar::Number(scale) = numeric.domain else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Dec folding received a non-Dec operation domain.",
        )
        .into());
    };

    let result = if numeric_operator == NumericOperator::Power {
        let ConstValuePayload::Number(base) = lhs else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Dec power folding received a non-Dec base.",
            )
            .into());
        };
        // `Dec ^ I32` is the only Dec power row. The operator table already selected the
        // exact `I32` exponent, so any other exponent is a broken invariant rather than a
        // wider receiver repair.
        let ConstValuePayload::FixedScalar(exponent) = rhs else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Dec power folding received a non-I32 exponent.",
            )
            .into());
        };
        if exponent.scalar() != FixedScalar::I32 {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Dec power folding received a non-I32 exponent.",
            )
            .into());
        }
        let Some(exponent) = exponent.as_i64() else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Dec power folding received an unreadable I32 exponent.",
            )
            .into());
        };
        base.checked_power(exponent)
    } else {
        let Some(left_value) = number_operand_in_domain(lhs, scale, numeric.left_conversion) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Dec folding could not materialize the left operand in the result scale.",
            )
            .into());
        };
        let Some(right_value) = number_operand_in_domain(rhs, scale, numeric.right_conversion)
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Dec folding could not materialize the right operand in the result scale.",
            )
            .into());
        };

        left_value
            .as_ref()
            .checked_binary(numeric_operator, right_value.as_ref())
    };

    let value = match result {
        Ok(value) => value,
        Err(NumberArithmeticError::DivideByZero) => {
            return divide_by_zero_error(ctx);
        }
        Err(NumberArithmeticError::InvalidExponent) => {
            return exponent_operand_context_error(ctx);
        }
        Err(NumberArithmeticError::InvalidOperation) => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                format!(
                    "Dec folding received unsupported numeric operator '{}'",
                    ctx.operator.to_str()
                ),
            )
            .into());
        }
    };

    Ok(ConstValuePayload::Number(value))
}

fn fold_numeric_binary(
    lhs: &ConstValuePayload,
    rhs: &ConstValuePayload,
    numeric: &ResolvedNumericOperation,
    ctx: &mut NumericFoldFailure<'_, '_>,
) -> Result<ConstValuePayload, ConstantFoldError> {
    let numeric_operator = numeric.operator;
    let domain = numeric.domain;
    if matches!(domain, NumericScalar::Number(_)) {
        return fold_number_binary(lhs, rhs, numeric, ctx);
    }

    if domain.is_integer() {
        let left_value = integer_value_from_payload(lhs)
            .expect("integer operation domains only accept integer-valued expressions");
        let right_value = integer_value_from_payload(rhs)
            .expect("integer operation domains only accept integer-valued expressions");
        let Some(range) = domain.integer_range() else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Integer folding received a non-integer result domain.",
            )
            .into());
        };
        let value =
            checked_int_binary_result(left_value, right_value, range, numeric_operator, ctx)?;
        return Ok(integer_result_payload(domain, value));
    }

    let Some(precision) = domain.binary_float_precision() else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Numeric folding received a domain without integer or binary-float arithmetic.",
        )
        .into());
    };
    let left_value = float_operand_in_domain(lhs, numeric.left_conversion)
        .expect("binary-float operation domains only accept numeric expressions");
    let right_value = float_operand_in_domain(rhs, numeric.right_conversion)
        .expect("binary-float operation domains only accept numeric expressions");

    let value = match numeric_operator {
        NumericOperator::Add => left_value + right_value,
        NumericOperator::Subtract => left_value - right_value,
        NumericOperator::Multiply => left_value * right_value,
        NumericOperator::Divide => {
            if right_value == 0.0 {
                return divide_by_zero_error(ctx);
            }
            left_value / right_value
        }
        NumericOperator::Remainder => {
            if right_value == 0.0 {
                return divide_by_zero_error(ctx);
            }
            left_value % right_value
        }
        NumericOperator::Power => numeric_power::pow(left_value, right_value),
        NumericOperator::IntegerDivide | NumericOperator::Negate => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                format!(
                    "Binary-float folding received unsupported numeric operator '{}'",
                    ctx.operator.to_str()
                ),
            )
            .into());
        }
    };
    let value = checked_float_result(value, precision, ctx)?;
    Ok(float_result_payload(domain, value))
}

/// Compare completed nominal and option graphs without expanding shared subgraphs repeatedly.
/// The type checker establishes equality eligibility before this fold.
fn folded_aggregate_equality(
    values: &ConstValueCandidate<'_>,
    left: ConstValueId,
    right: ConstValueId,
    span: Option<SourceSpan>,
    strings: &mut StringTable,
    work: Option<&TemplateWorkBudget>,
) -> Result<Option<bool>, ConstantFoldError> {
    let mut budget = values.comparison_budget(span, work);
    let mut pending = Vec::new();
    let mut seen = rustc_hash::FxHashMap::default();
    let mut seen_bytes = 0;
    budget.push(&mut pending, (left, right))?;
    while let Some((left, right)) = pending.pop() {
        budget.step()?;
        let left_value = values.payload(left).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Missing equality operand.",
            )
        })?;
        let right_value = values.payload(right).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Missing equality operand.",
            )
        })?;
        match (left_value, right_value) {
            (ConstValuePayload::Coerced(inner), _) => {
                budget.push(&mut pending, (*inner, right))?;
            }
            (_, ConstValuePayload::Coerced(inner)) => {
                budget.push(&mut pending, (left, *inner))?;
            }
            (ConstValuePayload::OptionNone, ConstValuePayload::OptionNone) => {}
            (ConstValuePayload::OptionSome(left), ConstValuePayload::OptionSome(right)) => {
                budget.push(&mut pending, (*left, *right))?;
            }
            (ConstValuePayload::OptionNone, _) | (_, ConstValuePayload::OptionNone) => {
                return Ok(Some(false));
            }
            (ConstValuePayload::OptionSome(inner), _) => {
                budget.push(&mut pending, (*inner, right))?;
            }
            (_, ConstValuePayload::OptionSome(inner)) => {
                budget.push(&mut pending, (left, *inner))?;
            }
            (ConstValuePayload::Record(left_fields), ConstValuePayload::Record(right_fields))
            | (
                ConstValuePayload::Choice {
                    fields: left_fields,
                    ..
                },
                ConstValuePayload::Choice {
                    fields: right_fields,
                    ..
                },
            ) => {
                if values.metadata(left).map(|metadata| metadata.type_id)
                    != values.metadata(right).map(|metadata| metadata.type_id)
                {
                    return Ok(Some(false));
                }
                if let (
                    ConstValuePayload::Choice {
                        nominal_path: left_path,
                        tag: left_tag,
                        ..
                    },
                    ConstValuePayload::Choice {
                        nominal_path: right_path,
                        tag: right_tag,
                        ..
                    },
                ) = (left_value, right_value)
                    && (left_path != right_path || left_tag != right_tag)
                {
                    return Ok(Some(false));
                }
                if left_fields.len() != right_fields.len()
                    || left_fields
                        .iter()
                        .zip(right_fields)
                        .any(|(left, right)| left.name != right.name)
                {
                    return Ok(Some(false));
                }
                let pair = (
                    values.allocation_definition(left).unwrap_or(left),
                    values.allocation_definition(right).unwrap_or(right),
                );
                if seen.contains_key(&pair) {
                    continue;
                }
                budget.reserve_map(&mut seen, &mut seen_bytes)?;
                seen.insert(pair, ());
                for (left, right) in left_fields.iter().zip(right_fields).rev() {
                    budget.push(&mut pending, (left.value, right.value))?;
                }
            }
            _ => match fold_pattern_comparison(
                left_value,
                right_value,
                &Operator::Equality,
                span,
                strings,
            ) {
                Ok(Some(true)) => {}
                Ok(Some(false)) => return Ok(Some(false)),
                Ok(None) => return Ok(None),
                Err(diagnostic) => return Err(ConstantFoldError::Diagnostic(diagnostic)),
            },
        }
    }
    Ok(Some(true))
}

fn comparison_result(op: &Operator, ordering: std::cmp::Ordering) -> Option<bool> {
    match op {
        Operator::Equality => Some(ordering.is_eq()),
        Operator::NotEqual => Some(!ordering.is_eq()),
        Operator::GreaterThan => Some(ordering.is_gt()),
        Operator::GreaterThanOrEqual => Some(!ordering.is_lt()),
        Operator::LessThan => Some(ordering.is_lt()),
        Operator::LessThanOrEqual => Some(!ordering.is_gt()),
        _ => None,
    }
}

fn fold_numeric_comparison(
    lhs: &ConstValuePayload,
    rhs: &ConstValuePayload,
    op: &Operator,
    comparison: &ResolvedComparisonOperation,
) -> Option<bool> {
    fold_numeric_comparison_in_domain(
        lhs,
        rhs,
        op,
        comparison.domain,
        (comparison.left_conversion, comparison.right_conversion),
    )
}

fn fold_numeric_comparison_in_domain(
    lhs: &ConstValuePayload,
    rhs: &ConstValuePayload,
    op: &Operator,
    domain: NumericComparisonDomain,
    (left_conversion, right_conversion): (Option<NumericScalar>, Option<NumericScalar>),
) -> Option<bool> {
    let ordering = match domain {
        NumericComparisonDomain::ExactInteger => {
            // Both values widen exactly into i128, including the complete U64 range.
            integer_value_from_payload(lhs)?.cmp(&integer_value_from_payload(rhs)?)
        }
        NumericComparisonDomain::BinaryFloat => {
            let left = float_value_from_payload(lhs)?;
            let right = float_value_from_payload(rhs)?;
            let Some(ordering) = left.partial_cmp(&right) else {
                // IEEE unordered values never match an equality or relational pattern, but
                // compare unequal under the ordinary `!=` operator.
                return Some(matches!(op, Operator::NotEqual));
            };
            ordering
        }
        NumericComparisonDomain::Number(scale) => {
            let left = number_operand_in_domain(lhs, scale, left_conversion)?;
            let right = number_operand_in_domain(rhs, scale, right_conversion)?;
            left.coefficient().cmp(right.coefficient())
        }
    };
    comparison_result(op, ordering)
}

fn fold_nonnumeric_order(
    left: &ConstValuePayload,
    right: &ConstValuePayload,
    op: &Operator,
) -> Option<bool> {
    let ordering = match (left, right) {
        (ConstValuePayload::FixedScalar(left), ConstValuePayload::FixedScalar(right))
            if left.scalar() == FixedScalar::Byte && right.scalar() == FixedScalar::Byte =>
        {
            left.as_u64()?.cmp(&right.as_u64()?)
        }
        (ConstValuePayload::Char(left), ConstValuePayload::Char(right)) => left.cmp(right),
        (ConstValuePayload::Bool(left), ConstValuePayload::Bool(right))
            if matches!(op, Operator::Equality | Operator::NotEqual) =>
        {
            left.cmp(right)
        }
        _ => return None,
    };
    comparison_result(op, ordering)
}

fn fold_text_equality(
    left: &ConstValuePayload,
    right: &ConstValuePayload,
    op: &Operator,
    span: Option<SourceSpan>,
    strings: &mut StringTable,
) -> Result<Option<bool>, DiagnosticDraft> {
    let requirement = ConstStringRequirement::EqualityComparison;
    let left = concrete_payload_text(left, span, requirement, strings)?;
    let right = concrete_payload_text(right, span, requirement, strings)?;
    Ok(left
        .zip(right)
        .map(|(left, right)| (left == right) == matches!(op, Operator::Equality)))
}

/// Compare a match scrutinee with one pattern value of the same value type.
///
/// WHAT: `op` is `Equality` for a literal pattern or the relational pattern's operator. Returns
///       `Ok(None)` when the payloads are not one comparable family.
/// WHY: a pattern value materialises at its subject's value type, so the payload selects the
///      comparison domain without resolved comparison facts. Text compares only as final text,
///      exactly like an equality operator.
pub(crate) fn fold_pattern_comparison(
    scrutinee: &ConstValuePayload,
    pattern: &ConstValuePayload,
    op: &Operator,
    span: Option<SourceSpan>,
    strings: &mut StringTable,
) -> Result<Option<bool>, DiagnosticDraft> {
    let domain = match (scrutinee, pattern) {
        (ConstValuePayload::FixedScalar(left), ConstValuePayload::FixedScalar(right))
            if left.scalar() == right.scalar() =>
        {
            match left.scalar().class() {
                FixedScalarClass::BinaryFloat => Some(NumericComparisonDomain::BinaryFloat),
                FixedScalarClass::SignedInteger | FixedScalarClass::UnsignedInteger => {
                    Some(NumericComparisonDomain::ExactInteger)
                }
                FixedScalarClass::Octet => None,
            }
        }
        (ConstValuePayload::Number(left), ConstValuePayload::Number(right))
            if left.scale() == right.scale() =>
        {
            Some(NumericComparisonDomain::Number(left.scale()))
        }
        (ConstValuePayload::String(_), ConstValuePayload::String(_))
            if matches!(op, Operator::Equality) =>
        {
            return fold_text_equality(scrutinee, pattern, op, span, strings);
        }
        _ => None,
    };
    Ok(match domain {
        Some(domain) => {
            fold_numeric_comparison_in_domain(scrutinee, pattern, op, domain, (None, None))
        }
        None => fold_nonnumeric_order(scrutinee, pattern, op),
    })
}

#[cfg(test)]
#[path = "tests/constant_folding_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/folded_transport_tests.rs"]
mod folded_transport_tests;
