//! Bounded execution of prepared const functions at required call sites.
//!
//! WHAT: owns the executable row, the preparation entry points and this module map. Sibling
//!       modules compile bodies, rewrite required source calls and run the bounded typed-AST
//!       frame machine over live storage and immutable `ConstValueStore` payloads.
//! WHY: constant initializers and required calls fold during environment construction, before
//!      HIR exists. The typed AST body and the canonical expression store are the only available
//!      representation at that boundary, so execution stays over that typed vocabulary and never
//!      starts a second parser or a second template engine.
//! MUST NOT: publish partial results, evaluate runtime-only operations, or add a second expression
//!           parser.
//!
//! Architecture decision: required const calls fold during Stage 4 before HIR exists. Stage 5
//! lowers HIR only after the completed AST is available, so an early HIR executor would require
//! a parallel lowering pipeline or a retained incomplete environment. This module tree is
//! therefore the canonical typed-AST execution boundary: it consumes typed expressions and
//! `ConstValueStore` values, and delegates numeric, cast, Text and template semantics to their
//! existing owners.
//!
//! ## Module map
//!
//! - `eligibility`: the single operation eligibility policy that validates prepared bodies.
//! - `rewrite`: required AST expression rewriting and provenance transfer.
//!   `rewrite_required_const_calls` is the module-tree entry point for the expression evaluator.
//! - `instructions`: the compiled instruction vocabulary and declaration-time body compiler.
//! - `labels`: the operation names shared by classification and execution refusals.
//! - `state`: the interpreter's borrowed service context, live execution state and handler
//!   snapshots.
//! - `storage`: bounded dynamic binding cells, aggregate edges and access permissions.
//! - `execute`: the one executed-frame machine, including expression evaluation,
//!   range/collection bindings and the TIR template adapter.
//! - `matching`: match arm selection over the AST's resolved patterns, guards and captures.
//! - `places`: typed place resolution, collection operations and fallible handler execution.
//! - `values`: constant folding and projection/index helpers, error constructors and
//!   expression-with-value construction.
//! - `budget`: limits, meters and allocation charging. It answers how much work an attempt may
//!   still spend; live interpreter state belongs to `state`.
//!
//! Data flow: `executable_for_const_declaration` compiles and validates one declaration;
//! the frame machine returns ordered live values. The rewrite layer freezes a result only
//! when an AST consumer needs a replacement. Place operations share the attempt-local arena.
//! There is exactly one `ConstFunctionExecutable`, one eligibility policy and one executed-frame
//! machine.

use crate::compiler_frontend::ast::ast_nodes::AstNode;
use crate::compiler_frontend::ast::const_eval::ConstantFoldError;
use crate::compiler_frontend::ast::const_values::store::{
    ConstExecutionMeter, ConstMemoryCharge, ConstStringValue, ConstValueId, ConstValueMetadata,
    ConstValuePayload, ConstValueStore, StagedValueBudget,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeContext;
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::ast::statements::value_production::types::ValueBlock;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template_folding::{
    FoldedOrderedMembers, TemplateOutputLimits, TemplateOutputMeter, TemplateWorkBudget,
};
use crate::compiler_frontend::compiler_errors::{InfrastructureErrors, InfrastructureFailure};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashMap;
use std::rc::Rc;

mod budget;
mod eligibility;
mod execute;
mod instructions;
mod labels;
mod matching;
mod places;
mod rewrite;
mod state;
mod storage;
mod values;

pub(crate) use budget::{EagerOrderedPublication, MAX_PROJECTION_DEPTH};
pub(crate) use eligibility::{
    ConstExpressionSafety, classify_const_expression, const_body_rejection_diagnostic,
};
pub(crate) use execute::{TirCollectionCapture, TirLiveItem, TirOrderedValue};
pub(crate) use rewrite::rewrite_required_const_calls;
pub(crate) use state::ConstExecutionServices;

pub(crate) fn standalone_template_budget(
    constants: &ConstValueStore,
    span: Option<SourceSpan>,
) -> (TemplateOutputLimits, TemplateWorkBudget) {
    let budget = budget::ExecutionBudget::new(constants.execution_meter());
    (
        budget.template_output_limits(span),
        budget.template_work(span),
    )
}

pub(super) use budget::occurrence_payload_allocation;

/// Grow geometrically under the retained-memory meter, then append without any
/// implicit growth. The tracked capacity moves with the published payload.
pub(crate) fn reserve_ordered_members(
    destination: &mut FoldedOrderedMembers,
    additional: usize,
) -> Result<(), TemplateError> {
    reserve_fold_capacity(
        &mut destination.values,
        additional,
        destination.work.as_ref(),
        &mut destination.charge,
    )
}

/// The charge follows the backing allocation, not the number of active entries.
pub(crate) fn reserve_fold_capacity<T>(
    values: &mut Vec<T>,
    additional: usize,
    work: Option<&TemplateWorkBudget>,
    held: &mut Option<ConstMemoryCharge>,
) -> Result<(), TemplateError> {
    let required = values.len().saturating_add(additional);
    let old = values.capacity();
    if required <= old {
        return Ok(());
    }
    let capacity = required.max(old.saturating_mul(2)).max(4);
    if let Some(work) = work {
        let bytes = (capacity - old).saturating_mul(std::mem::size_of::<T>());
        budget::ExecutionBudget::retain_attempt_memory(
            &work.meter,
            &work.attempt,
            bytes,
            work.span,
        )?;
        if let Some(charge) = held {
            charge.set_bytes(charge.bytes() + bytes);
        } else {
            *held = Some(ConstMemoryCharge::new(&work.meter, &work.attempt, bytes));
        }
    }
    values.reserve_exact(capacity - values.len());
    debug_assert_eq!(values.capacity(), capacity);
    Ok(())
}

pub(crate) fn publish_eager_ordered(
    constants: &mut ConstValueStore,
    strings: &mut StringTable,
    mut metadata: ConstValueMetadata,
    items: FoldedOrderedMembers,
) -> Result<ConstValueId, TemplateError> {
    let work = items.work.as_ref().ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "Eager ordered publication lost its fold budget.",
        )
    })?;
    metadata.value_kind = ConstValueKind::Composite;
    let mut publication = EagerOrderedPublication::new(work, metadata.span);
    if metadata.type_id == builtin_type_ids::STRING {
        use crate::compiler_frontend::ast::const_values::store::StagedValueBudget;
        let mut text = String::new();
        for &item in &items.values {
            publication.step()?;
            let Some(ConstValuePayload::Char(scalar)) = constants.payload(item) else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Ordered text retained a non-character member.",
                )
                .into());
            };
            let required = text.len() + scalar.len_utf8();
            if required > text.capacity() {
                let capacity = required.max(text.capacity() * 2);
                publication.charge_scratch(capacity - text.capacity())?;
                text.reserve_exact(capacity - text.len());
            }
            text.push(*scalar);
        }
        let value = ConstStringValue::Text(strings.get_or_intern(text));
        publication.charge_scratch(
            metadata
                .synthetic_interface_provenance
                .owned_allocation_bytes(),
        )?;
        return publication.publish(constants, metadata, ConstValuePayload::String(value));
    }
    publication.charge_scratch(
        metadata
            .synthetic_interface_provenance
            .owned_allocation_bytes(),
    )?;
    let value = publication.publish(
        constants,
        metadata,
        ConstValuePayload::Collection(items.values),
    )?;
    if let Some(mut charge) = items.charge {
        charge.set_bytes(0); // The published payload owns the already charged backing.
    }
    Ok(value)
}

pub(crate) fn publish_eager_ordered_string(
    constants: &mut ConstValueStore,
    strings: &StringTable,
    value: ConstStringValue,
    work: &TemplateWorkBudget,
) -> Result<ConstValueId, TemplateError> {
    let metadata = ConstValueMetadata::resolved(
        builtin_type_ids::STRING,
        work.span,
        ValueMode::ImmutableOwned,
    );
    let mut publication = EagerOrderedPublication::new(work, metadata.span);
    publication.retain_text_value(&value, strings, &metadata.synthetic_interface_provenance)?;
    publication.publish(constants, metadata, ConstValuePayload::String(value))
}

use crate::compiler_frontend::headers::RequiredDependency;
use eligibility::{ConstBodyKind, validate_const_body_expressions};
use instructions::{ConstInstruction, compile_body, compile_initializer};

/// Why one authored const body cannot become a bounded typed executable.
///
/// WHAT: the first unsupported operation and its authored location, if the body supplied one.
/// WHY: declaration preparation and imported publication both need the same refusal site.
#[derive(Clone, Debug)]
pub(crate) struct ConstBodyRejection {
    pub(crate) operation: &'static str,
    pub(crate) span: Option<SourceSpan>,
}

/// Preparation failure kept separate from a source-level unsupported body.
#[derive(Debug)]
pub(crate) enum ConstBodyPreparationError {
    Unsupported(ConstBodyRejection),
    Diagnostic(DiagnosticDraft),
    Infrastructure(Box<InfrastructureErrors>),
}

/// One const function compiled into bounded typed instructions.
///
/// WHY: a call can execute before HIR exists. The prepared body keeps the canonical typed
///      expression IDs and statement shape so every call reuses one compilation instead of
///      reparsing or re-lowering the declaration.
#[derive(Clone, Debug)]
pub(crate) struct ConstFunctionExecutable {
    /// Resolved source const callees in declaration traversal order, including unexecuted paths.
    pub(crate) callees: Vec<PathId>,
    /// Calls folded during body preparation, distinct from executable recursion edges.
    pub(crate) declaration_callees: Vec<PathId>,
    /// Actual donor preparation order, used when replaying declaration-time calls.
    pub(crate) preparation_order: usize,
    /// Transient required edges retain their authored sites and omitted slots.
    pub(crate) pending_dependencies: Vec<RequiredDependency>,
    parameters: Vec<(PathId, Option<ConstValueId>)>,
    return_slots: Vec<TypeId>,
    instructions: Rc<[ConstInstruction]>,
    /// Catch bodies compiled once during declaration preparation, keyed by their authored catch
    /// expression.
    handler_bodies: Rc<FxHashMap<ExprId, Rc<[ConstInstruction]>>>,
    /// Declaring-domain owner for a body imported from a provider boundary.
    ///
    /// Reparsed provider spans belong to the donor source database, not the consumer's. Execution
    /// diagnostics carry this handle so report rendering resolves them against the authored file.
    donor_identity: Option<FrozenIdentityHandle>,
}

impl ConstFunctionExecutable {
    /// Keep an already prepared body aligned with a newly published default.
    pub(crate) fn set_parameter_default(&mut self, index: usize, default: ConstValueId) {
        self.parameters[index].1 = Some(default);
    }

    /// Mark this executable's body as owned by a foreign declaring domain.
    pub(crate) fn set_donor_identity(&mut self, donor_identity: FrozenIdentityHandle) {
        self.donor_identity = Some(donor_identity);
    }
}

/// One resolved field or index step inside an interpreted place.
#[derive(Clone, Copy, Debug)]
enum ResolvedPlaceProjection {
    Field(StringId),
    Index(usize),
}

/// One constant value with its completed type, span and authored value mode.
#[derive(Clone, Copy, Debug)]
pub(super) struct ProjectedConstant {
    pub(super) value: ConstValueId,
    pub(super) type_id: TypeId,
    pub(super) span: Option<SourceSpan>,
    pub(super) value_mode: ValueMode,
}

/// The declaration-scope facts a prepared const body's references are checked against.
///
/// WHAT: the scope that owns the body's authored names, the path interner that reads them and the
///       constant store that holds explicit `#` values.
/// WHY: declaration preparation must reject a body whose reference can never produce a value. A
///      frame-local name or an explicit constant can be interpreted; a template content reference
///      cannot, and only the declaration scope can tell them apart before any call runs.
pub(crate) struct ConstBodyReferenceScope<'a> {
    pub(crate) scope: &'a ScopeContext,
    pub(crate) path_fork: &'a PathInternerFork,
    pub(crate) constants: &'a ConstValueStore,
}

/// Build the executable row for one const declaration when its body and result shape are supported.
pub(crate) fn executable_for_const_declaration(
    signature: &FunctionSignature,
    body: &[AstNode],
    expressions: &AstExpressionBuilder,
    references: ConstBodyReferenceScope<'_>,
) -> Result<ConstFunctionExecutable, ConstBodyPreparationError> {
    let mut executable = executable_for_body(signature, body, expressions)
        .map_err(ConstBodyPreparationError::Unsupported)?;
    // A call must produce a value to fold into its site; several ordered slots commit together.
    if executable.return_slots.is_empty() {
        return Err(ConstBodyPreparationError::Unsupported(ConstBodyRejection {
            operation: labels::ZERO_SUCCESS_RESULTS,
            span: None,
        }));
    }
    validate_const_body_expressions(
        &mut executable,
        expressions,
        references,
        ConstBodyKind::Function,
    )?;
    Ok(executable)
}

/// Only the closed value-producing control at a module declaration's root runs as a body.
pub(crate) fn is_const_value_block(operation: ExpressionOperationView<'_>) -> bool {
    match operation {
        ExpressionOperationView::ValueBlock(ValueBlock::If(_) | ValueBlock::Match(_)) => true,
        ExpressionOperationView::ValueBlock(ValueBlock::LexicalScope(block)) => {
            !block.folded_result
        }
        _ => false,
    }
}

/// Validate every authored branch against the bounded instruction set before running any of them.
pub(crate) fn prepare_const_value_block(
    root: ExprId,
    expected_type: TypeId,
    expressions: &AstExpressionBuilder,
    references: ConstBodyReferenceScope<'_>,
) -> Result<ConstFunctionExecutable, ConstBodyPreparationError> {
    let span = expressions
        .view(root)
        .map_err(|error| ConstBodyPreparationError::Infrastructure(error.into()))?
        .span();
    let mut executable = ConstFunctionExecutable {
        callees: Vec::new(),
        declaration_callees: Vec::new(),
        preparation_order: 0,
        pending_dependencies: Vec::new(),
        parameters: Vec::new(),
        return_slots: vec![expected_type],
        instructions: compile_initializer(root, span, expressions)
            .map_err(ConstBodyPreparationError::Unsupported)?,
        handler_bodies: Rc::new(FxHashMap::default()),
        donor_identity: None,
    };
    let kind = if references.scope.is_const_body() {
        ConstBodyKind::Function
    } else {
        ConstBodyKind::Initializer
    };
    validate_const_body_expressions(&mut executable, expressions, references, kind)?;
    Ok(executable)
}

/// All required declarations are ready before this entry point. The ordinary frame machine
/// selects one result, with the same access and budget checks as a required call.
pub(crate) fn execute_const_value_block(
    mut services: ConstExecutionServices<'_>,
    executable: &ConstFunctionExecutable,
    root: ExprId,
) -> Result<ExprId, ConstantFoldError> {
    let mut budget = budget::ExecutionBudget::new(services.constants.execution_meter());
    let mut state = state::ExecutionState::default();
    let mut interpreter = services.interpreter(&mut budget, &mut state);
    let view = interpreter.builder.view(root)?;
    let span = view.span();
    let mut provenance = view
        .occurrence_facts()
        .map(|facts| facts.provenance.clone())
        .unwrap_or_default();
    interpreter.budget.span = span;
    let slots = interpreter.execute_body(None, executable, state::FrameBindings::default())?;
    for slot in slots.iter() {
        if let Some(metadata) = interpreter.constants.metadata(slot.shape) {
            provenance.merge(&metadata.synthetic_interface_provenance);
        }
    }
    let view = interpreter.builder.view(root)?;
    let ast_bytes = values::call_result_ast_bytes(view, 1, &provenance);
    let frozen =
        interpreter.freeze_result_for_ast(&slots, Some(&executable.return_slots), ast_bytes, 0)?;
    values::commit_call_result(
        interpreter.builder,
        root,
        &frozen,
        interpreter.scope.scope,
        provenance,
    )
}

/// Build the executable row for one prepared body when every statement is executable.
fn executable_for_body(
    signature: &FunctionSignature,
    body: &[AstNode],
    expressions: &AstExpressionBuilder,
) -> Result<ConstFunctionExecutable, ConstBodyRejection> {
    let return_slots = signature
        .return_contract
        .ordinary()
        .ok_or(ConstBodyRejection {
            operation: "ordinary success result",
            span: None,
        })?;
    Ok(ConstFunctionExecutable {
        callees: Vec::new(),
        declaration_callees: Vec::new(),
        preparation_order: 0,
        pending_dependencies: Vec::new(),
        parameters: signature
            .parameters
            .iter()
            .map(|parameter| (parameter.id, parameter.default))
            .collect(),
        return_slots: return_slots.success().to_vec(),
        instructions: compile_body(body, expressions)?,
        handler_bodies: Rc::new(FxHashMap::default()),
        donor_identity: None,
    })
}

#[cfg(test)]
mod tests;
