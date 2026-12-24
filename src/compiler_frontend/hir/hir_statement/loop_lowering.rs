//! Extracted HIR lowering for loop statements.
//!
//! WHAT: lowers range and collection loops into explicit CFG blocks with deterministic runtime
//! semantics.
//! WHY: loop lowering is the densest control-flow transformation in HIR and benefits from one
//! dedicated module boundary.
//!
//! Every preallocated block id here names a jump *target*. Jump *sources* are always the live
//! continuation block, read through `emit_jump_from_current_block`. Lowering an iterable, a range
//! bound, or a compiler-generated checked update can split the block it started in, so a remembered
//! block id is only valid until the next helper that may emit control flow.

use crate::compiler_frontend::ast::ast_nodes::{
    AstNode, LoopBindings, RangeEndKind, RangeLoopSpec,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExprId, ExpressionStore, ExpressionView,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::datatypes::numeric_operators::{NumericOperator, NumericSemantics};
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::external_packages::ExternalFunctionId;
use crate::compiler_frontend::hir::expression_store::HirConstructionFailure;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::hir_builder::{HirBuilder, LoopExitPolicy};
use crate::compiler_frontend::hir::ids::{BlockId, HirValueId, LocalId, RegionId};
use crate::compiler_frontend::hir::numeric::{
    GeneratedNumericDelivery, HirNumericOp, HirNumericOperands, LoopStepFailureCause,
    NumericFailureMode,
};
use crate::compiler_frontend::hir::operators::HirBinOp;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{
    HirLocalDestination, HirStatementKind, HirWriteTarget,
};
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarClass, FixedScalarValue};
use std::num::NonZeroI64;

/// Jump targets of the range-loop CFG pipeline. These are destinations only. The module header
/// explains why the source of each edge is read live instead of stored here.
#[derive(Clone, Copy)]
struct RangeLoopBlocks {
    /// The evaluated-step zero guard exists only for an authored step; the implicit `+1` step
    /// cannot be zero.
    step_zero_guard: Option<RangeLoopGuardBlocks>,
    /// Receives the non-zero step, records `ascending = step > 0` and selects the header edge.
    header_selector: BlockId,
    header_ascending: BlockId,
    header_descending: BlockId,
    body: BlockId,
    /// Inclusive-endpoint check and the candidate producer.
    step: BlockId,
    step_candidate: BlockId,
    /// Binary-float counters alone need the rounded-result no-progress guard.
    step_stall: Option<RangeLoopGuardBlocks>,
    step_commit: BlockId,
    exit: BlockId,
}

/// A generated two-block guard: the test and the block it selects on failure.
#[derive(Clone, Copy)]
struct RangeLoopGuardBlocks {
    check: BlockId,
    failure: BlockId,
}

#[derive(Clone, Copy)]
struct RangeLoopLocals {
    current: LocalId,
    end: LocalId,
    step: LoopStepOperand,
    ascending: LocalId,
    /// Present exactly when the header declares the second (ordinal) binding.
    iteration_index: Option<LocalId>,
    next_value: LocalId,
    candidate_in_range: LocalId,
}

#[derive(Clone, Copy)]
struct RangeLoopTypes {
    binding: TypeId,
    domain: NumericScalar,
    bool_type: TypeId,
    int_type: TypeId,
}

/// The step's own completed type and scalar before its temporary is allocated.
///
/// WHY: the step type is resolved with the counter types but its local must still be allocated
///      in the established local order.
#[derive(Clone, Copy)]
struct LoopStepType {
    ty: TypeId,
    scalar: FixedScalar,
}

#[derive(Clone, Copy)]
struct RangeLoopRuntime {
    blocks: RangeLoopBlocks,
    locals: RangeLoopLocals,
    types: RangeLoopTypes,
}

/// The delivery semantics of one range loop's generated guards and ordinal update.
///
/// WHAT: `Fast` when the header was authored under `$fast_math`, else `Ordinary`.
/// WHY: range guards are generated, so they carry the owning loop statement's mode rather than a
///      numeric operation's; one helper keeps the zero-step guard, the float stall guard and the
///      ordinal update reading the same captured fact.
fn range_guard_semantics(range: &RangeLoopSpec) -> NumericSemantics {
    if range.fast_math {
        NumericSemantics::Fast
    } else {
        NumericSemantics::Ordinary
    }
}

/// How a range loop's generated ordinal update delivers its overflow.
///
/// WHAT: `Fatal` under `$fast_math`, else the enclosing handler and return-contract selection.
/// WHY: D11 makes the generated ordinal increment overflow fatal under fast mode even though the
///      increment keeps ordinary checked semantics — fast arithmetic would wrap, which would leave
///      the loop stepping in place forever. `Fatal` (not `Trap`) keeps a private no-slot
///      function's inferred lane from rewriting the overflow into a recoverable `Invoke`.
fn range_ordinal_delivery(semantics: NumericSemantics) -> GeneratedNumericDelivery {
    if semantics.is_fast() {
        GeneratedNumericDelivery::Fatal
    } else {
        GeneratedNumericDelivery::Inherit
    }
}

/// One evaluated loop step and the fixed type it keeps across both loop kinds.
///
/// WHAT: pairs the step's temporary with its own completed type and numeric scalar.
/// WHY: range and collection loops guard the same zero step, test the same positive sign and
///      compare against the same zero literal without converting the step to a counter type.
#[derive(Clone, Copy)]
struct LoopStepOperand {
    local: LocalId,
    ty: TypeId,
    scalar: FixedScalar,
}

/// Jump targets shared by both collection-loop modes.
#[derive(Clone, Copy)]
struct CollectionLoopBlocks {
    body: BlockId,
    step: BlockId,
    exit: BlockId,
}

/// The stride a stepped collection loop evaluates.
#[derive(Clone, Copy)]
enum CollectionLoopStep<'source> {
    /// An authored runtime expression.
    Authored(ExpressionView<'source>),
    /// A slot loop's stride, already exact at the wrapper declaration.
    Constant {
        value: NonZeroI64,
        span: Option<SourceSpan>,
    },
}

/// The collection loop's one execution mode.
///
/// The default `+1` loop keeps a lean repeated header comparing the index with the captured
/// length. An explicit step needs the stepped pipeline instead: guard the evaluated step, prove
/// the source nonempty, select the first and final index by sign, then advance with one
/// `RangeCandidate` per iteration. The variants are mutually exclusive by construction, so
/// lowering matches this field once per seam instead of re-checking independent option fields.
#[derive(Clone, Copy)]
enum CollectionLoopMode<'source> {
    Default {
        /// Repeated header. Stepped loops commit the candidate and re-enter the body without
        /// re-testing a header.
        header: BlockId,
    },
    Stepped {
        /// Evaluated exactly once after the source and length snapshot.
        step: CollectionLoopStep<'source>,
        blocks: CollectionLoopStepBlocks,
        locals: CollectionLoopSteppedLocals,
    },
}

#[derive(Clone, Copy)]
struct CollectionLoopStepBlocks {
    /// Absent for a constant step, whose sign and nonzero value are already known.
    authored: Option<AuthoredStepBlocks>,
    empty_check: BlockId,
    seed: BlockId,
    step_candidate: BlockId,
    step_commit: BlockId,
}

#[derive(Clone, Copy)]
struct AuthoredStepBlocks {
    zero_check: BlockId,
    zero_failure: BlockId,
    seed_positive: BlockId,
    seed_negative: BlockId,
}

#[derive(Clone, Copy)]
struct CollectionLoopLocals {
    /// Holds the source once. When the source is a place its definition is the single
    /// `Load`-of-place write that borrow checking follows to the source root.
    iterable: LocalId,
    length: LocalId,
    /// Actual source index, also the second loop binding when present.
    index: LocalId,
}

#[derive(Clone, Copy)]
struct CollectionLoopSteppedLocals {
    /// Inclusive final source index selected by the step sign.
    last: LocalId,
    step: LoopStepOperand,
    next_value: LocalId,
    candidate_in_range: LocalId,
}

#[derive(Clone, Copy)]
struct CollectionLoopTypes {
    iterable: TypeId,
    element: TypeId,
    /// Exact `I32` source-index and captured-length identity.
    index: TypeId,
    bool_type: TypeId,
}

#[derive(Clone, Copy)]
struct CollectionLoopRuntime<'source> {
    blocks: CollectionLoopBlocks,
    locals: CollectionLoopLocals,
    mode: CollectionLoopMode<'source>,
    types: CollectionLoopTypes,
}

#[derive(Clone, Copy)]
enum CollectionIterationOrigin {
    Statement(Option<SourceSpan>),
    Construction,
}

pub(crate) type LoopFirstEntry<'a> =
    &'a mut dyn FnMut(&mut HirBuilder<'_>) -> Result<(), HirConstructionFailure>;

/// The first-entry emitter, when present, can run only after a successful initial test.
/// All backedges reach the ordinary body without visiting it.
pub(crate) struct LoopBodyEmitter<'a, F> {
    pub(crate) first_entry: Option<LoopFirstEntry<'a>>,
    pub(crate) body: F,
}

impl<F> LoopBodyEmitter<'_, F> {
    pub(crate) fn repeating(body: F) -> Self {
        Self {
            first_entry: None,
            body,
        }
    }
}

fn loop_first_entry_target(
    builder: &mut HirBuilder<'_>,
    has_capture: bool,
    span: &Option<SourceSpan>,
    region: RegionId,
    body: BlockId,
) -> BlockId {
    if has_capture {
        builder.create_block(region, span, "loop-first-entry")
    } else {
        body
    }
}

fn lower_loop_first_entry(
    builder: &mut HirBuilder<'_>,
    emitter: Option<LoopFirstEntry<'_>>,
    span: &Option<SourceSpan>,
    first_entry: BlockId,
    body: BlockId,
) -> Result<(), HirConstructionFailure> {
    if let Some(emitter) = emitter {
        builder.set_current_block(first_entry)?;
        emitter(builder)?;
        if !builder.block_has_explicit_terminator(builder.current_block_id_or_error()?)? {
            builder.emit_jump_from_current_block(body, span, "loop.first.body")?;
        }
    }
    Ok(())
}

impl<'a> HirBuilder<'a> {
    pub(super) fn lower_while_statement_impl(
        &mut self,
        expressions: &ExpressionStore,
        condition: ExpressionView<'_>,
        body: &[AstNode],
        span_ref: &Option<SourceSpan>,
        span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        // A statement loop whose condition folded false never enters its body. Skipping the body
        // here matches the AST exit analysis, so a failing call in the body neither demands a
        // private failure lane nor reaches the CFG. Its selected call and fast-use evidence still
        // needs recording, exactly like a skipped catch handler.
        if self.folded_bool_condition(condition) == Some(false) {
            self.record_skipped_statement_evidence(expressions, body)?;
            return Ok(());
        }
        self.lower_while_with_body_emitter(
            condition,
            LoopExitPolicy::Statement,
            span_ref,
            span,
            LoopBodyEmitter::repeating(|builder: &mut HirBuilder<'_>| {
                builder.lower_statement_sequence(expressions, body)
            }),
        )
    }

    /// Lowers a conditional loop into CFG while letting callers choose the body emitter.
    ///
    /// Runtime template loops need the same while-header/body/backedge shape as
    /// statement loops, but their body appends render units instead of lowering
    /// statement nodes. Keeping the CFG owner here avoids a second conditional
    /// loop lowering path in the template HIR code.
    pub(crate) fn lower_while_with_body_emitter(
        &mut self,
        condition: ExpressionView<'_>,
        exit_policy: LoopExitPolicy,
        span_ref: &Option<SourceSpan>,
        span: Option<SourceSpan>,
        emitter: LoopBodyEmitter<
            '_,
            impl FnOnce(&mut HirBuilder<'_>) -> Result<(), HirConstructionFailure>,
        >,
    ) -> Result<(), HirConstructionFailure> {
        let parent_region = self.current_region_or_error()?;

        let header_block = self.create_block(parent_region, span_ref, "while-header");
        let body_region = self.create_child_region(parent_region);
        let body_block = self.create_block(body_region, span_ref, "while-body");
        let exit_block = self.create_block(parent_region, span_ref, "while-exit");

        let first_entry = loop_first_entry_target(
            self,
            emitter.first_entry.is_some(),
            span_ref,
            parent_region,
            body_block,
        );
        let first_header = if emitter.first_entry.is_some() {
            self.create_block(parent_region, span_ref, "while-first-header")
        } else {
            header_block
        };
        self.emit_jump_from_current_block(first_header, span_ref, "while.enter")?;

        // Read the same folded Bool fact the exit analysis used, before lowering the condition.
        // Recognising only HIR's lowered literal would disagree with a named or body-local folded
        // Bool and leave an accepted non-exiting body unterminated.
        let condition_is_folded_true = exit_policy == LoopExitPolicy::Statement
            && self.folded_bool_condition(condition) == Some(true);

        self.emit_while_loop_test(
            first_header,
            condition,
            (first_entry, exit_block),
            condition_is_folded_true,
            span_ref,
            span,
        )?;
        if first_header != header_block {
            self.emit_while_loop_test(
                header_block,
                condition,
                (body_block, exit_block),
                condition_is_folded_true,
                span_ref,
                span,
            )?;
        }
        lower_loop_first_entry(self, emitter.first_entry, span_ref, first_entry, body_block)?;

        self.set_current_block(body_block)?;
        self.push_loop_targets(exit_block, header_block);
        let body_result = (emitter.body)(self);
        let body_breaks = self.current_loop_saw_break();
        self.pop_loop_targets();
        body_result?;

        let body_tail_block = self.current_block_id_or_error()?;
        if !self.block_has_explicit_terminator(body_tail_block)? {
            let backedge_block = self.create_block(parent_region, span_ref, "while-backedge");
            self.emit_jump_to(
                body_tail_block,
                backedge_block,
                span_ref,
                "while.body.backedge",
            )?;

            self.set_current_block(backedge_block)?;
            self.emit_jump_to(backedge_block, header_block, span_ref, "while.backedge")?;
        }

        if condition_is_folded_true && !body_breaks {
            // Nothing can resume after this loop. Drop the preallocated exit and leave the
            // cursor on the loop header, whose explicit terminator gives the same
            // "current path terminated" state as a return block. Later statements are then
            // not lowered and the function-end check sees an explicit terminator.
            let removed = self.discard_unreachable_empty_block(exit_block)?;
            if !removed {
                return Err(InfrastructureFailure::hir_transformation(
                    "A folded-true loop without a break left a reachable exit block.",
                )
                .into());
            }

            return Ok(self.set_current_block(header_block)?);
        }

        Ok(self.set_current_block(exit_block)?)
    }

    fn emit_while_loop_test(
        &mut self,
        header: BlockId,
        condition: ExpressionView<'_>,
        (body, exit): (BlockId, BlockId),
        folded_true: bool,
        span_ref: &Option<SourceSpan>,
        span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        self.set_current_block(header)?;
        let condition = self.lower_expression_value_to_current_block(condition)?;
        let tail = self.current_block_id_or_error()?;
        if folded_true {
            self.emit_jump_from_current_block(body, span_ref, "while.true.unconditional")?;
        } else {
            self.emit_terminator_with_span(
                tail,
                HirTerminator::If {
                    condition,
                    then_block: body,
                    else_block: exit,
                },
                span_ref,
                span,
            )?;
            self.log_control_flow_edge(tail, body, "while.true");
            self.log_control_flow_edge(tail, exit, "while.false");
        }
        Ok(())
    }

    pub(super) fn lower_range_loop_statement_impl(
        &mut self,
        expressions: &ExpressionStore,
        bindings: &LoopBindings,
        range: &RangeLoopSpec,
        body: &[AstNode],
        span_ref: &Option<SourceSpan>,
        span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        self.lower_range_loop_with_body_emitter_and_span(
            expressions,
            bindings,
            range,
            span_ref,
            span,
            LoopBodyEmitter::repeating(|builder: &mut HirBuilder<'_>| {
                builder.lower_statement_sequence(expressions, body)
            }),
        )
    }

    pub(crate) fn lower_range_loop_with_body_emitter(
        &mut self,
        anchor: ExpressionView<'_>,
        bindings: &LoopBindings,
        range: &RangeLoopSpec,
        span_ref: &Option<SourceSpan>,
        emitter: LoopBodyEmitter<
            '_,
            impl FnMut(&mut HirBuilder<'_>) -> Result<(), HirConstructionFailure>,
        >,
    ) -> Result<(), HirConstructionFailure> {
        let expressions = anchor.store();
        // Template loops are generated scaffolding: headers stay spanless. Statement
        // loops use the span-aware entry below with the authored `for` span.
        self.lower_range_loop_with_body_emitter_and_span(
            expressions,
            bindings,
            range,
            span_ref,
            None,
            emitter,
        )
    }

    fn lower_range_loop_with_body_emitter_and_span(
        &mut self,
        expressions: &ExpressionStore,
        bindings: &LoopBindings,
        range: &RangeLoopSpec,
        span_ref: &Option<SourceSpan>,
        span: Option<SourceSpan>,
        mut emitter: LoopBodyEmitter<
            '_,
            impl FnMut(&mut HirBuilder<'_>) -> Result<(), HirConstructionFailure>,
        >,
    ) -> Result<(), HirConstructionFailure> {
        // Build a CFG pipeline so each update is produced only if a next item remains:
        // an authored step's zero guard -> step-sign direction -> direction header -> candidate
        // update.
        let parent_region = self.current_region_or_error()?;
        // Integer candidate addition is exact, so only a binary-float counter can round a
        // candidate back onto the current value and needs the no-progress guard.
        let uses_stall_guard = range.has_no_progress_guard();
        let blocks = self.create_range_loop_blocks(
            parent_region,
            span_ref,
            uses_stall_guard,
            range.has_zero_step_guard(),
        );
        let (types, step_type) = self.resolve_range_loop_types(expressions, range)?;
        let locals = self.allocate_range_loop_locals(types, step_type, bindings.index.is_some())?;
        let runtime = RangeLoopRuntime {
            blocks,
            locals,
            types,
        };

        self.initialize_range_loop_state(expressions, range, runtime, span_ref)?;

        let step_span = range
            .step
            .map(|id| expressions.view(id))
            .transpose()?
            .and_then(|step| step.span());
        let guard_semantics = range_guard_semantics(range);

        // Only an authored step can evaluate to zero; the implicit `+1` step needs no guard.
        if let Some(zero_guard) = runtime.blocks.step_zero_guard {
            self.emit_jump_from_current_block(zero_guard.check, span_ref, "for.enter")?;

            self.emit_loop_zero_step_guard(
                runtime.locals.step,
                zero_guard.check,
                zero_guard.failure,
                runtime.blocks.header_selector,
                guard_semantics,
                span_ref,
                &step_span,
                "for.step.zero",
                "for.step.non_zero",
            )?;
        } else {
            self.emit_jump_from_current_block(
                runtime.blocks.header_selector,
                span_ref,
                "for.enter",
            )?;
        }
        self.emit_range_loop_direction(runtime, span_ref)?;
        let first_entry = loop_first_entry_target(
            self,
            emitter.first_entry.is_some(),
            span_ref,
            parent_region,
            blocks.body,
        );
        let initial = RangeLoopRuntime {
            blocks: RangeLoopBlocks {
                body: first_entry,
                ..blocks
            },
            ..runtime
        };
        self.emit_range_loop_header_checks(expressions, range, initial, span_ref, span)?;
        lower_loop_first_entry(
            self,
            emitter.first_entry,
            span_ref,
            first_entry,
            blocks.body,
        )?;
        let step_block_is_reachable = self.lower_range_loop_body_with_emitter(
            bindings,
            runtime,
            span_ref,
            &mut emitter.body,
        )?;
        if step_block_is_reachable {
            self.emit_range_loop_step(
                runtime,
                range.end_kind,
                guard_semantics,
                span_ref,
                &step_span,
            )?;
        } else {
            self.discard_unreachable_range_step_blocks(blocks)?;
        }

        Ok(self.set_current_block(blocks.exit)?)
    }

    fn create_range_loop_blocks(
        &mut self,
        parent_region: RegionId,
        span_ref: &Option<SourceSpan>,
        uses_stall_guard: bool,
        has_explicit_step: bool,
    ) -> RangeLoopBlocks {
        let step_zero_guard = has_explicit_step.then(|| RangeLoopGuardBlocks {
            check: self.create_block(parent_region, span_ref, "for-step-zero-check"),
            failure: self.create_block(parent_region, span_ref, "for-step-zero-failure"),
        });
        let header_selector = self.create_block(parent_region, span_ref, "for-header-selector");
        let header_ascending = self.create_block(parent_region, span_ref, "for-header-ascending");
        let header_descending = self.create_block(parent_region, span_ref, "for-header-descending");
        let body_region = self.create_child_region(parent_region);
        let body = self.create_block(body_region, span_ref, "for-body");
        let step = self.create_block(parent_region, span_ref, "for-step");
        let step_candidate = self.create_block(parent_region, span_ref, "for-step-candidate");
        let step_stall = uses_stall_guard.then(|| RangeLoopGuardBlocks {
            check: self.create_block(parent_region, span_ref, "for-step-stall-check"),
            failure: self.create_block(parent_region, span_ref, "for-step-stall-failure"),
        });
        let step_commit = self.create_block(parent_region, span_ref, "for-step-commit");
        let exit = self.create_block(parent_region, span_ref, "for-exit");

        RangeLoopBlocks {
            step_zero_guard,
            header_selector,
            header_ascending,
            header_descending,
            body,
            step,
            step_candidate,
            step_stall,
            step_commit,
            exit,
        }
    }

    fn discard_unreachable_range_step_blocks(
        &mut self,
        blocks: RangeLoopBlocks,
    ) -> Result<(), HirConstructionFailure> {
        // Discard in CFG order: each removed step block drops the incoming edges that kept its
        // successor alive. The caller has already discarded `blocks.step` itself.
        let mut step_blocks = vec![blocks.step_candidate];
        if let Some(stall) = blocks.step_stall {
            step_blocks.push(stall.check);
            step_blocks.push(stall.failure);
        }
        step_blocks.push(blocks.step_commit);

        for block in step_blocks {
            if !self.discard_unreachable_empty_block(block)? {
                return Err(InfrastructureFailure::hir_transformation(
                    "Unreachable range-loop step block was not empty and unowned",
                )
                .into());
            }
        }

        Ok(())
    }

    /// Resolves the selected range-loop counter domain, the step's own type and derived types.
    ///
    /// WHAT: reads the bounds-selected counter domain and the completed type of the step
    ///       expression, then derives the counter type, step type, boolean flag type and exact
    ///       `I32` positional-index type.
    /// WHY: counter selection consumes the bounds' canonical types, which exist only at AST
    ///      construction. The step has its own completed type and is never re-derived or coerced
    ///      to the counter here: an integer counter accepts an independent signed integer step,
    ///      and a float counter already coerced its step to the counter type at AST construction.
    fn resolve_range_loop_types(
        &mut self,
        expressions: &ExpressionStore,
        range: &RangeLoopSpec,
    ) -> Result<(RangeLoopTypes, LoopStepType), HirConstructionFailure> {
        let domain = range.domain;
        if matches!(domain, NumericScalar::Number(_)) {
            crate::compiler_bug!(
                CompilerStage::HirConstruction,
                "Range-loop Dec item bindings are unsupported",
            );
        }

        let step_type = match range.step {
            Some(step_expression) => {
                let step_expression_type = expressions.view(step_expression)?.value_type_id()?;
                let step_type = self.lower_type_id(step_expression_type)?;
                let scalar = match NumericScalar::from_type_id(step_type, &self.type_environment) {
                    Some(NumericScalar::Fixed(scalar)) => scalar,
                    _ => {
                        return Err(InfrastructureFailure::hir_transformation(
                            "Range-loop step did not complete with a fixed numeric type",
                        )
                        .into());
                    }
                };
                LoopStepType {
                    ty: step_type,
                    scalar,
                }
            }
            // An omitted integer-range step is positive one of the independent default I32 type.
            None => LoopStepType {
                ty: builtin_type_ids::fixed_scalar(FixedScalar::I32),
                scalar: FixedScalar::I32,
            },
        };

        Ok((
            RangeLoopTypes {
                binding: domain.type_id(&self.type_environment),
                domain,
                bool_type: builtin_type_ids::BOOL,
                // The automatically supplied iteration index uses the language's exact I32
                // positional-index identity; it never follows the range counter's domain.
                int_type: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            },
            step_type,
        ))
    }

    fn allocate_range_loop_locals(
        &mut self,
        types: RangeLoopTypes,
        step_type: LoopStepType,
        has_index_binding: bool,
    ) -> Result<RangeLoopLocals, HirConstructionFailure> {
        // Allocation order is observable in HIR snapshots and must remain stable.
        let current = self.allocate_temp_local(types.binding, None)?;
        let end = self.allocate_temp_local(types.binding, None)?;
        let step = LoopStepOperand {
            local: self.allocate_temp_local(step_type.ty, None)?,
            ty: step_type.ty,
            scalar: step_type.scalar,
        };
        let ascending = self.allocate_temp_local(types.bool_type, None)?;
        // Nothing can observe an ordinal the header does not bind, and its checked `I32` update
        // would otherwise add a recoverable numeric failure producer to an infallible loop.
        let iteration_index = if has_index_binding {
            Some(self.allocate_temp_local(types.int_type, None)?)
        } else {
            None
        };
        let next_value = self.allocate_temp_local(types.binding, None)?;
        let candidate_in_range = self.allocate_temp_local(types.bool_type, None)?;

        Ok(RangeLoopLocals {
            current,
            end,
            step,
            ascending,
            iteration_index,
            next_value,
            candidate_in_range,
        })
    }

    /// Snapshots source places so body mutations cannot change already evaluated loop state.
    ///
    /// Range bounds and explicit collection steps both need the value that the header evaluated
    /// once, not a place that a body mutation could change before a later use.
    fn snapshot_loop_operand(
        &mut self,
        value: HirValueId,
    ) -> Result<HirValueId, HirConstructionFailure> {
        let row = self.module.expressions.expression(value);
        let (HirExpressionKind::Load(place), ValueKind::Place) = (&row.kind, row.value_kind) else {
            return Ok(value);
        };
        let place = *place;
        let ty = row.ty;
        let region = row.region;
        let span = row.span;
        self.make_expression(
            &span,
            HirExpressionKind::Copy(place),
            ty,
            ValueKind::RValue,
            region,
        )
    }

    fn initialize_range_loop_state(
        &mut self,
        expressions: &ExpressionStore,
        range: &RangeLoopSpec,
        runtime: RangeLoopRuntime,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        // Generated loop-state spills: `current`/`end`/`step`/`index` temps are compiler
        // scaffolding, so these definitions stay spanless even though the lowered bound values
        // themselves carry expression spans. Only the header bounds checks below carry the
        // authored `for` span.
        let RangeLoopRuntime { locals, types, .. } = runtime;

        let lowered_start =
            self.lower_expression_value_to_current_block(expressions.view(range.start)?)?;
        let lowered_start = self.snapshot_loop_operand(lowered_start)?;
        let lowered_start = self.convert_numeric_operand_to_domain(lowered_start, types.domain)?;
        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(locals.current),
                value: lowered_start,
            },
            span_ref,
        )?;

        let lowered_end =
            self.lower_expression_value_to_current_block(expressions.view(range.end)?)?;
        let lowered_end = self.snapshot_loop_operand(lowered_end)?;
        let lowered_end = self.convert_numeric_operand_to_domain(lowered_end, types.domain)?;
        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(locals.end),
                value: lowered_end,
            },
            span_ref,
        )?;

        // The step keeps its own completed type. Integer counters never convert it to the
        // counter domain, and a float counter's step was already coerced to the counter type at
        // AST construction.
        if let Some(step_expression) = &range.step {
            let lowered_step =
                self.lower_expression_value_to_current_block(expressions.view(*step_expression)?)?;
            let lowered_step = self.snapshot_loop_operand(lowered_step)?;

            self.emit_statement_kind(
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(locals.step.local),
                    value: lowered_step,
                },
                span_ref,
            )?;
        } else {
            let step_region = self.current_region_or_error()?;
            let default_step = self.range_loop_unit_literal(locals.step, span_ref, step_region)?;

            self.emit_statement_kind(
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(locals.step.local),
                    value: default_step,
                },
                span_ref,
            )?;
        }

        if let Some(iteration_index) = locals.iteration_index {
            let index_region = self.current_region_or_error()?;
            let zero_index = self.make_expression(
                span_ref,
                HirExpressionKind::FixedScalar(
                    FixedScalarValue::signed(FixedScalar::I32, 0)
                        .expect("zero is representable in I32"),
                ),
                types.int_type,
                ValueKind::Const,
                index_region,
            )?;
            self.emit_statement_kind(
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(iteration_index),
                    value: zero_index,
                },
                span_ref,
            )?;
        }

        Ok(())
    }

    /// Fails a dynamic zero step before any loop bound or emptiness check.
    ///
    /// WHAT: branches from `zero_check` to the recoverable built-in step failure or to
    ///       `non_zero_target`.
    /// WHY: range and collection loops share one language-defined failure lane, and a zero step
    ///      must fail even when the loop would visit nothing.
    #[allow(
        clippy::too_many_arguments,
        reason = "the guard names its step value, three CFG destinations, both spans and two edge labels"
    )]
    fn emit_loop_zero_step_guard(
        &mut self,
        step: LoopStepOperand,
        zero_check: BlockId,
        zero_failure: BlockId,
        non_zero_target: BlockId,
        semantics: NumericSemantics,
        span_ref: &Option<SourceSpan>,
        step_span: &Option<SourceSpan>,
        zero_label: &str,
        non_zero_label: &str,
    ) -> Result<(), HirConstructionFailure> {
        // Retain the authored step span: this is a language-defined failure, not an invariant trap.
        self.set_current_block(zero_check)?;
        let zero_check_region = self.current_region_or_error()?;
        let step_value =
            self.emit_loop_local_load(step.local, step.ty, span_ref, zero_check_region)?;
        let zero_literal = self.emit_loop_step_zero_literal(step, span_ref, zero_check_region)?;
        let step_is_zero = self.emit_loop_comparison(
            step_value,
            HirBinOp::Eq,
            zero_literal,
            builtin_type_ids::BOOL,
            span_ref,
            zero_check_region,
        )?;
        self.emit_terminator(
            zero_check,
            HirTerminator::If {
                condition: step_is_zero,
                then_block: zero_failure,
                else_block: non_zero_target,
            },
            span_ref,
        )?;
        self.log_control_flow_edge(zero_check, zero_failure, zero_label);
        self.log_control_flow_edge(zero_check, non_zero_target, non_zero_label);

        self.set_current_block(zero_failure)?;
        self.emit_loop_step_failure(
            LoopStepFailureCause::ZeroStep,
            semantics,
            step_span,
            span_ref,
        )
    }

    /// Records the loop direction once from the evaluated non-zero step.
    ///
    /// WHY: the step sign alone selects the header and candidate bounds. The loop never infers a
    ///      direction from its start and end bounds, and any authored zero guard has already run.
    fn emit_range_loop_direction(
        &mut self,
        runtime: RangeLoopRuntime,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let RangeLoopRuntime {
            blocks,
            locals,
            types,
        } = runtime;

        self.set_current_block(blocks.header_selector)?;
        let direction_region = self.current_region_or_error()?;
        let ascending_value = self.emit_loop_step_positive_test(
            locals.step,
            types.bool_type,
            span_ref,
            direction_region,
        )?;
        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(locals.ascending),
                value: ascending_value,
            },
            span_ref,
        )
    }

    fn emit_range_loop_header_checks(
        &mut self,
        expressions: &ExpressionStore,
        range: &RangeLoopSpec,
        runtime: RangeLoopRuntime,
        span_ref: &Option<SourceSpan>,
        span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let RangeLoopRuntime {
            blocks,
            locals,
            types,
        } = runtime;

        self.set_current_block(blocks.header_selector)?;
        let header_selector_region = self.current_region_or_error()?;
        let ascending_for_header = self.make_expression(
            span_ref,
            HirExpressionKind::Load(HirPlace::local(locals.ascending)),
            types.bool_type,
            ValueKind::Place,
            header_selector_region,
        )?;
        self.emit_terminator(
            blocks.header_selector,
            HirTerminator::If {
                condition: ascending_for_header,
                then_block: blocks.header_ascending,
                else_block: blocks.header_descending,
            },
            span_ref,
        )?;
        self.log_control_flow_edge(
            blocks.header_selector,
            blocks.header_ascending,
            "for.header.asc",
        );
        self.log_control_flow_edge(
            blocks.header_selector,
            blocks.header_descending,
            "for.header.desc",
        );

        // `to` (exclusive) vs `to &` (inclusive) become strict vs inclusive comparators per direction branch.
        self.set_current_block(blocks.header_ascending)?;
        let header_ascending_region = self.current_region_or_error()?;
        let asc_current_value = self.make_expression(
            span_ref,
            HirExpressionKind::Load(HirPlace::local(locals.current)),
            types.binding,
            ValueKind::Place,
            header_ascending_region,
        )?;
        let asc_end_value = self.make_expression(
            span_ref,
            HirExpressionKind::Load(HirPlace::local(locals.end)),
            types.binding,
            ValueKind::Place,
            header_ascending_region,
        )?;
        let asc_comparison_op = match range.end_kind {
            RangeEndKind::Exclusive => HirBinOp::Lt,
            RangeEndKind::Inclusive => HirBinOp::Le,
        };
        let asc_condition = self.make_expression(
            span_ref,
            HirExpressionKind::BinOp {
                left: asc_current_value,
                op: asc_comparison_op,
                right: asc_end_value,
            },
            types.bool_type,
            ValueKind::RValue,
            header_ascending_region,
        )?;
        // Authored loop header: the ascending bounds check carries the `for`
        // statement span. The selector dispatch above is generated scaffolding
        // and stays spanless.
        self.emit_terminator_with_span(
            blocks.header_ascending,
            HirTerminator::If {
                condition: asc_condition,
                then_block: blocks.body,
                else_block: blocks.exit,
            },
            span_ref,
            span.or(expressions.view(range.end)?.span()),
        )?;
        self.log_control_flow_edge(blocks.header_ascending, blocks.body, "for.asc.true");
        self.log_control_flow_edge(blocks.header_ascending, blocks.exit, "for.asc.false");

        self.set_current_block(blocks.header_descending)?;
        let header_descending_region = self.current_region_or_error()?;
        let desc_current_value = self.make_expression(
            span_ref,
            HirExpressionKind::Load(HirPlace::local(locals.current)),
            types.binding,
            ValueKind::Place,
            header_descending_region,
        )?;
        let desc_end_value = self.make_expression(
            span_ref,
            HirExpressionKind::Load(HirPlace::local(locals.end)),
            types.binding,
            ValueKind::Place,
            header_descending_region,
        )?;
        let desc_comparison_op = match range.end_kind {
            RangeEndKind::Exclusive => HirBinOp::Gt,
            RangeEndKind::Inclusive => HirBinOp::Ge,
        };
        let desc_condition = self.make_expression(
            span_ref,
            HirExpressionKind::BinOp {
                left: desc_current_value,
                op: desc_comparison_op,
                right: desc_end_value,
            },
            types.bool_type,
            ValueKind::RValue,
            header_descending_region,
        )?;
        // Authored loop header: the descending bounds check carries the `for`
        // statement span.
        self.emit_terminator_with_span(
            blocks.header_descending,
            HirTerminator::If {
                condition: desc_condition,
                then_block: blocks.body,
                else_block: blocks.exit,
            },
            span_ref,
            span.or(expressions.view(range.end)?.span()),
        )?;
        self.log_control_flow_edge(blocks.header_descending, blocks.body, "for.desc.true");
        self.log_control_flow_edge(blocks.header_descending, blocks.exit, "for.desc.false");

        Ok(())
    }

    fn lower_range_loop_body_with_emitter(
        &mut self,
        bindings: &LoopBindings,
        runtime: RangeLoopRuntime,
        span_ref: &Option<SourceSpan>,
        emit_body: &mut impl FnMut(&mut HirBuilder<'_>) -> Result<(), HirConstructionFailure>,
    ) -> Result<bool, HirConstructionFailure> {
        let RangeLoopRuntime {
            blocks,
            locals,
            types,
        } = runtime;

        self.set_current_block(blocks.body)?;
        let body_region_id = self.current_region_or_error()?;
        let mut visible_bindings = Vec::new();

        if let Some(item_binding) = &bindings.item {
            let body_current_value = self.make_expression(
                span_ref,
                HirExpressionKind::Copy(HirPlace::local(locals.current)),
                types.binding,
                ValueKind::RValue,
                body_region_id,
            )?;
            let binding = self.register_loop_binding_local(
                item_binding,
                types.binding,
                body_current_value,
                span_ref,
            )?;
            visible_bindings.push(binding);
        }

        if let Some(index_binding) = &bindings.index {
            let Some(iteration_index) = locals.iteration_index else {
                crate::compiler_bug!(
                    CompilerStage::HirConstruction,
                    "Range-loop ordinal binding has no allocated ordinal local",
                );
            };
            let index_value = self.make_expression(
                span_ref,
                HirExpressionKind::Copy(HirPlace::local(iteration_index)),
                types.int_type,
                ValueKind::RValue,
                body_region_id,
            )?;
            let binding = self.register_loop_binding_local(
                index_binding,
                types.int_type,
                index_value,
                span_ref,
            )?;
            visible_bindings.push(binding);
        }

        self.push_loop_targets(blocks.exit, blocks.step);
        let body_result =
            self.with_temporary_local_bindings(visible_bindings, |builder| emit_body(builder));
        self.pop_loop_targets();
        body_result?;

        let body_tail_block = self.current_block_id_or_error()?;
        if !self.block_has_explicit_terminator(body_tail_block)? {
            self.emit_jump_to(body_tail_block, blocks.step, span_ref, "for.body.step")?;
        }

        Ok(!self.discard_unreachable_empty_block(blocks.step)?)
    }

    fn emit_range_loop_step(
        &mut self,
        runtime: RangeLoopRuntime,
        end_kind: RangeEndKind,
        semantics: NumericSemantics,
        span_ref: &Option<SourceSpan>,
        step_span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let RangeLoopRuntime {
            blocks,
            locals,
            types,
        } = runtime;
        let inclusive = matches!(end_kind, RangeEndKind::Inclusive);

        // An inclusive endpoint has no successor, so its equality test runs before the candidate.
        self.set_current_block(blocks.step)?;
        if inclusive {
            let step_region = self.current_region_or_error()?;
            let current =
                self.emit_loop_local_load(locals.current, types.binding, span_ref, step_region)?;
            let end =
                self.emit_loop_local_load(locals.end, types.binding, span_ref, step_region)?;
            let at_endpoint = self.emit_loop_comparison(
                current,
                HirBinOp::Eq,
                end,
                types.bool_type,
                span_ref,
                step_region,
            )?;
            self.emit_loop_branch(
                at_endpoint,
                blocks.exit,
                blocks.step_candidate,
                span_ref,
                "for.step.inclusive-end",
                "for.step.candidate",
            )?;
        } else {
            self.emit_jump_from_current_block(
                blocks.step_candidate,
                span_ref,
                "for.step.candidate",
            )?;
        }

        // One backend-neutral candidate computes the signed successor and reports both its value
        // and whether it lies within the bound in the step's direction. The authored step
        // position is the candidate's location: a target that cannot round this counter domain
        // (an `F16` loop on Wasm) must report the step the author can repair.
        self.set_current_block(blocks.step_candidate)?;
        let candidate_region = self.current_region_or_error()?;
        let current =
            self.emit_loop_local_load(locals.current, types.binding, span_ref, candidate_region)?;
        let step = self.emit_loop_local_load(
            locals.step.local,
            locals.step.ty,
            span_ref,
            candidate_region,
        )?;
        let end =
            self.emit_loop_local_load(locals.end, types.binding, span_ref, candidate_region)?;
        self.emit_statement_kind_with_span(
            HirStatementKind::RangeCandidate {
                current,
                step,
                end,
                inclusive,
                domain: types.domain,
                candidate_result: HirLocalDestination::Define(locals.next_value),
                in_range_result: HirLocalDestination::Define(locals.candidate_in_range),
            },
            span_ref,
            *step_span,
        )?;

        let in_range = self.emit_loop_local_load(
            locals.candidate_in_range,
            types.bool_type,
            span_ref,
            candidate_region,
        )?;
        let in_range_target = blocks
            .step_stall
            .map_or(blocks.step_commit, |stall| stall.check);
        self.emit_loop_branch(
            in_range,
            in_range_target,
            blocks.exit,
            span_ref,
            "for.step.candidate-in-range",
            "for.step.candidate-out",
        )?;

        // Binary floats alone can round a candidate back onto the current value.
        if let Some(stall) = blocks.step_stall {
            self.set_current_block(stall.check)?;
            let stall_region = self.current_region_or_error()?;
            let current =
                self.emit_loop_local_load(locals.current, types.binding, span_ref, stall_region)?;
            let candidate = self.emit_loop_local_load(
                locals.next_value,
                types.binding,
                span_ref,
                stall_region,
            )?;
            let stalled = self.emit_loop_comparison(
                candidate,
                HirBinOp::Eq,
                current,
                types.bool_type,
                span_ref,
                stall_region,
            )?;
            self.emit_loop_branch(
                stalled,
                stall.failure,
                blocks.step_commit,
                span_ref,
                "for.step.stalled",
                "for.step.advances",
            )?;

            self.set_current_block(stall.failure)?;
            self.emit_loop_step_failure(
                LoopStepFailureCause::NoProgress,
                semantics,
                step_span,
                span_ref,
            )?;
        }

        self.set_current_block(blocks.step_commit)?;
        let commit_region = self.current_region_or_error()?;
        let candidate = self.make_expression(
            span_ref,
            HirExpressionKind::Copy(HirPlace::local(locals.next_value)),
            types.binding,
            ValueKind::RValue,
            commit_region,
        )?;
        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::AssignPlace(HirPlace::local(locals.current)),
                value: candidate,
            },
            span_ref,
        )?;

        if let Some(iteration_index) = locals.iteration_index {
            let index_current = self.emit_loop_local_load(
                iteration_index,
                types.int_type,
                span_ref,
                commit_region,
            )?;
            let index_delta = self.make_expression(
                span_ref,
                HirExpressionKind::FixedScalar(
                    FixedScalarValue::signed(FixedScalar::I32, 1)
                        .expect("one is representable in I32"),
                ),
                types.int_type,
                ValueKind::Const,
                commit_region,
            )?;
            self.emit_checked_numeric_assignment(
                HirLocalDestination::Update(iteration_index),
                HirNumericOp {
                    operator: NumericOperator::Add,
                    domain: NumericScalar::Fixed(FixedScalar::I32),
                    // The ordinal is generated bookkeeping, not authored arithmetic: under
                    // `$fast_math` its overflow must fail fatally (D11), so it keeps ordinary
                    // checked semantics and the caller forces fatal delivery.
                    semantics: NumericSemantics::Ordinary,
                },
                index_current,
                index_delta,
                range_ordinal_delivery(semantics),
                span_ref,
            )?;
        }
        // The candidate already proved the bound in the step direction, so the next iteration
        // re-enters the body directly instead of repeating the header test.
        self.emit_jump_from_current_block(blocks.body, span_ref, "for.backedge")
    }

    fn emit_loop_local_load(
        &mut self,
        local: LocalId,
        ty: TypeId,
        span_ref: &Option<SourceSpan>,
        region: RegionId,
    ) -> Result<HirValueId, HirConstructionFailure> {
        self.make_expression(
            span_ref,
            HirExpressionKind::Load(HirPlace::local(local)),
            ty,
            ValueKind::Place,
            region,
        )
    }

    fn emit_loop_comparison(
        &mut self,
        left: HirValueId,
        operator: HirBinOp,
        right: HirValueId,
        bool_type: TypeId,
        span_ref: &Option<SourceSpan>,
        region: RegionId,
    ) -> Result<HirValueId, HirConstructionFailure> {
        self.make_expression(
            span_ref,
            HirExpressionKind::BinOp {
                left,
                op: operator,
                right,
            },
            bool_type,
            ValueKind::RValue,
            region,
        )
    }

    fn emit_loop_branch(
        &mut self,
        condition: HirValueId,
        then_block: BlockId,
        else_block: BlockId,
        span_ref: &Option<SourceSpan>,
        then_label: &str,
        else_label: &str,
    ) -> Result<(), HirConstructionFailure> {
        let source_block = self.current_block_id_or_error()?;
        self.emit_terminator(
            source_block,
            HirTerminator::If {
                condition,
                then_block,
                else_block,
            },
            span_ref,
        )?;
        self.log_control_flow_edge(source_block, then_block, then_label);
        self.log_control_flow_edge(source_block, else_block, else_label);
        Ok(())
    }

    /// A zero of the step's own fixed type, used by the zero guard and sign test.
    fn emit_loop_step_zero_literal(
        &mut self,
        step: LoopStepOperand,
        span_ref: &Option<SourceSpan>,
        region: RegionId,
    ) -> Result<HirValueId, HirConstructionFailure> {
        let zero = match step.scalar.class() {
            FixedScalarClass::SignedInteger => FixedScalarValue::signed(step.scalar, 0),
            FixedScalarClass::BinaryFloat => FixedScalarValue::binary_float(step.scalar, 0.0),
            FixedScalarClass::UnsignedInteger | FixedScalarClass::Octet => {
                return Err(InfrastructureFailure::hir_transformation(
                    "Loop step must be a signed integer or binary float",
                )
                .into());
            }
        }
        .expect("zero is representable in the step's fixed type");
        self.make_expression(
            span_ref,
            HirExpressionKind::FixedScalar(zero),
            step.ty,
            ValueKind::Const,
            region,
        )
    }

    /// Evaluates `step > 0` once from the step's own type.
    ///
    /// WHY: the sign alone selects loop direction. Range loops record it and collection loops
    ///      use it to choose the first source index and inclusive final index.
    fn emit_loop_step_positive_test(
        &mut self,
        step: LoopStepOperand,
        bool_type: TypeId,
        span_ref: &Option<SourceSpan>,
        region: RegionId,
    ) -> Result<HirValueId, HirConstructionFailure> {
        let step_value = self.emit_loop_local_load(step.local, step.ty, span_ref, region)?;
        let zero = self.emit_loop_step_zero_literal(step, span_ref, region)?;
        self.emit_loop_comparison(step_value, HirBinOp::Gt, zero, bool_type, span_ref, region)
    }

    /// The default omitted step: positive one of the independent `I32` step type.
    fn range_loop_unit_literal(
        &mut self,
        step: LoopStepOperand,
        span_ref: &Option<SourceSpan>,
        region: RegionId,
    ) -> Result<HirValueId, HirConstructionFailure> {
        let one = FixedScalarValue::signed(step.scalar, 1)
            .expect("one is representable in the step's fixed type");
        self.make_expression(
            span_ref,
            HirExpressionKind::FixedScalar(one),
            step.ty,
            ValueKind::Const,
            region,
        )
    }

    pub(super) fn lower_collection_loop_statement_impl(
        &mut self,
        bindings: &LoopBindings,
        iterable: ExpressionView<'_>,
        step: Option<ExprId>,
        body: &[AstNode],
        span_ref: &Option<SourceSpan>,
        span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let expressions = iterable.store();
        self.lower_collection_loop_with_body_emitter_and_span(
            bindings,
            iterable,
            step,
            span_ref,
            CollectionIterationOrigin::Statement(span),
            LoopBodyEmitter::repeating(|builder: &mut HirBuilder<'_>| {
                builder.lower_statement_sequence(expressions, body)
            }),
        )
    }

    pub(crate) fn lower_collection_loop_with_body_emitter(
        &mut self,
        bindings: &LoopBindings,
        iterable: ExpressionView<'_>,
        step: Option<ExprId>,
        span_ref: &Option<SourceSpan>,
        emitter: LoopBodyEmitter<
            '_,
            impl FnMut(&mut HirBuilder<'_>) -> Result<(), HirConstructionFailure>,
        >,
    ) -> Result<(), HirConstructionFailure> {
        // Template loops are generated scaffolding: headers stay spanless. Statement
        // loops use the span-aware entry below with the authored `for` span.
        self.lower_collection_loop_with_body_emitter_and_span(
            bindings,
            iterable,
            step,
            span_ref,
            CollectionIterationOrigin::Construction,
            emitter,
        )
    }

    /// Lowers a slot loop whose ordered source has already been evaluated.
    pub(crate) fn lower_slot_collection_loop_from_value(
        &mut self,
        bindings: &LoopBindings,
        source: HirValueId,
        // The source collection type, then its element type.
        types: (TypeId, TypeId),
        step: NonZeroI64,
        span_ref: &Option<SourceSpan>,
        emitter: LoopBodyEmitter<
            '_,
            impl FnMut(&mut HirBuilder<'_>) -> Result<(), HirConstructionFailure>,
        >,
    ) -> Result<(), HirConstructionFailure> {
        // A forward stride of one is the default header.
        let step = (step.get() != 1).then_some(CollectionLoopStep::Constant {
            value: step,
            span: *span_ref,
        });
        let runtime = self.create_collection_loop_runtime(types, step, span_ref)?;
        let LoopBodyEmitter {
            first_entry,
            mut body,
        } = emitter;
        let emit_body = |builder: &mut HirBuilder<'_>, runtime: CollectionLoopRuntime<'_>| {
            let visible_bindings =
                builder.emit_collection_loop_bindings(bindings, runtime, span_ref)?;
            builder.with_temporary_local_bindings(visible_bindings, |builder| body(builder))
        };
        self.lower_collection_loop_from_value(
            source,
            runtime,
            span_ref,
            *span_ref,
            *span_ref,
            LoopBodyEmitter {
                first_entry,
                body: emit_body,
            },
        )
    }

    /// Builds the one collection-loop CFG shared by statements and runtime templates.
    ///
    /// WHAT: evaluates the source into a compiler temporary, snapshots its length, then either
    ///       installs the lean default `+1` header or the stepped pipeline: one evaluated step,
    ///       zero guard, empty-source exit, sign-selected first and final index, and one
    ///       `RangeCandidate` per advance.
    /// WHY: a collection source and its length must be captured before an authored step, and a
    ///      dynamic zero step must fail even when the loop would visit nothing. Both shapes keep
    ///      the same body and loop targets so `break` and `continue` stay independent of stepping.
    fn lower_collection_loop_with_body_emitter_and_span(
        &mut self,
        bindings: &LoopBindings,
        iterable: ExpressionView<'_>,
        step: Option<ExprId>,
        span_ref: &Option<SourceSpan>,
        origin: CollectionIterationOrigin,
        emitter: LoopBodyEmitter<
            '_,
            impl FnMut(&mut HirBuilder<'_>) -> Result<(), HirConstructionFailure>,
        >,
    ) -> Result<(), HirConstructionFailure> {
        // Generated collection spills: the iterable/length/index temps, the length call, step
        // evaluation and jump edges are compiler scaffolding and stay spanless. Authored spans
        // stay on the header/emptiness check and on loop-step failures.
        let types = self.collection_iteration_types(iterable)?;
        let step = step
            .map(|step| iterable.bind(step).map(CollectionLoopStep::Authored))
            .transpose()?;
        let runtime = self.create_collection_loop_runtime(types, step, span_ref)?;
        let span = match origin {
            CollectionIterationOrigin::Statement(span) => span,
            CollectionIterationOrigin::Construction => None,
        };
        let source = self.lower_expression_value_to_current_block(iterable)?;
        let LoopBodyEmitter {
            first_entry,
            mut body,
        } = emitter;
        let emit_body = |builder: &mut HirBuilder<'_>, runtime: CollectionLoopRuntime<'_>| {
            let visible_bindings =
                builder.emit_collection_loop_bindings(bindings, runtime, span_ref)?;
            builder.with_temporary_local_bindings(visible_bindings, |builder| body(builder))
        };
        self.lower_collection_loop_from_value(
            source,
            runtime,
            span_ref,
            span.or(iterable.span()),
            None,
            LoopBodyEmitter {
                first_entry,
                body: emit_body,
            },
        )
    }

    /// A splice is an ordinary default-stride loop with a compiler-generated body.
    pub(crate) fn lower_collection_splice_with_element_emitter(
        &mut self,
        source: HirValueId,
        source_type: TypeId,
        element_type: TypeId,
        span: &Option<SourceSpan>,
        mut emit_element: impl FnMut(
            &mut HirBuilder<'_>,
            HirValueId,
        ) -> Result<(), HirConstructionFailure>,
    ) -> Result<(), HirConstructionFailure> {
        let runtime =
            self.create_collection_loop_runtime((source_type, element_type), None, span)?;
        // If the target rejects the length call, point to the splice that required it.
        self.lower_collection_loop_from_value(
            source,
            runtime,
            span,
            *span,
            *span,
            LoopBodyEmitter::repeating(
                |builder: &mut HirBuilder<'_>, runtime: CollectionLoopRuntime<'_>| {
                    let element = builder.emit_collection_loop_element(runtime, span)?;
                    emit_element(builder, element)
                },
            ),
        )
    }

    fn lower_collection_loop_from_value(
        &mut self,
        source: HirValueId,
        runtime: CollectionLoopRuntime<'_>,
        span_ref: &Option<SourceSpan>,
        header_span: Option<SourceSpan>,
        length_span: Option<SourceSpan>,
        mut emitter: LoopBodyEmitter<
            '_,
            impl FnMut(
                &mut HirBuilder<'_>,
                CollectionLoopRuntime<'_>,
            ) -> Result<(), HirConstructionFailure>,
        >,
    ) -> Result<(), HirConstructionFailure> {
        self.capture_collection_loop_source_and_length(source, runtime, span_ref, length_span)?;
        let parent_region = self.current_region_or_error()?;
        let first_entry = loop_first_entry_target(
            self,
            emitter.first_entry.is_some(),
            span_ref,
            parent_region,
            runtime.blocks.body,
        );
        let initial = CollectionLoopRuntime {
            blocks: CollectionLoopBlocks {
                body: first_entry,
                ..runtime.blocks
            },
            ..runtime
        };
        let exit = runtime.blocks.exit;
        match runtime.mode {
            CollectionLoopMode::Default { header } => {
                let first_header = if emitter.first_entry.is_some() {
                    self.create_block(parent_region, span_ref, "loop-collection-first-header")
                } else {
                    header
                };
                self.emit_collection_loop_default_seed(initial, first_header, span_ref)?;
                self.emit_collection_loop_default_test(
                    initial,
                    first_header,
                    span_ref,
                    header_span,
                )?;
                if first_header != header {
                    self.emit_collection_loop_default_test(runtime, header, span_ref, header_span)?;
                }
            }
            CollectionLoopMode::Stepped {
                step,
                blocks,
                locals,
            } => {
                self.emit_collection_loop_stepped_prefix(
                    step,
                    initial,
                    blocks,
                    locals,
                    span_ref,
                    header_span,
                )?;
            }
        }
        lower_loop_first_entry(
            self,
            emitter.first_entry,
            span_ref,
            first_entry,
            runtime.blocks.body,
        )?;

        let step_block_is_reachable =
            self.lower_collection_loop_body_with_emitter(runtime, span_ref, &mut emitter.body)?;
        if step_block_is_reachable {
            match runtime.mode {
                CollectionLoopMode::Default { header } => {
                    self.emit_collection_loop_default_step(runtime, header, span_ref)?;
                }
                CollectionLoopMode::Stepped {
                    step,
                    blocks,
                    locals,
                } => {
                    // The authored step position anchors the candidate that a target may reject.
                    let step_span = match step {
                        CollectionLoopStep::Authored(step) => step.span(),
                        CollectionLoopStep::Constant { span, .. } => span,
                    };
                    self.emit_collection_loop_stepped_step(
                        runtime, blocks, locals, span_ref, &step_span,
                    )?;
                }
            }
        } else if let CollectionLoopMode::Stepped { blocks, .. } = runtime.mode {
            self.discard_unreachable_collection_step_blocks(blocks)?;
        }

        Ok(self.set_current_block(exit)?)
    }

    fn create_collection_loop_runtime<'source>(
        &mut self,
        (iterable_type, element_type): (TypeId, TypeId),
        step: Option<CollectionLoopStep<'source>>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<CollectionLoopRuntime<'source>, HirConstructionFailure> {
        let parent_region = self.current_region_or_error()?;
        let body_region = self.create_child_region(parent_region);
        let body = self.create_block(body_region, span_ref, "loop-collection-body");
        let step_block = self.create_block(parent_region, span_ref, "loop-collection-step");
        let exit = self.create_block(parent_region, span_ref, "loop-collection-exit");

        let types = CollectionLoopTypes {
            iterable: iterable_type,
            element: element_type,
            // Collection lengths and positional indices use the language's exact I32 identity.
            index: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            bool_type: builtin_type_ids::BOOL,
        };

        // Allocation order is observable in HIR snapshots and must remain stable.
        // The cursor reads a captured source. It never writes through that capture.
        let iterable = self.allocate_read_only_temp_local(types.iterable)?;
        let length = self.allocate_temp_local(types.index, None)?;
        let index = self.allocate_temp_local(types.index, None)?;

        let mode = match step {
            Some(step) => {
                let (step_type, step_scalar) = match step {
                    CollectionLoopStep::Authored(step) => {
                        self.resolve_collection_loop_step_types(step)?
                    }
                    CollectionLoopStep::Constant { .. } => (
                        self.lower_type_id(builtin_type_ids::fixed_scalar(FixedScalar::I64))?,
                        FixedScalar::I64,
                    ),
                };
                let last = self.allocate_temp_local(types.index, None)?;
                let step_local = self.allocate_temp_local(step_type, None)?;
                let next_value = self.allocate_temp_local(types.index, None)?;
                let candidate_in_range = self.allocate_temp_local(types.bool_type, None)?;
                CollectionLoopMode::Stepped {
                    step,
                    blocks: self.create_collection_loop_step_blocks(
                        matches!(step, CollectionLoopStep::Authored(_)),
                        parent_region,
                        span_ref,
                    ),
                    locals: CollectionLoopSteppedLocals {
                        last,
                        step: LoopStepOperand {
                            local: step_local,
                            ty: step_type,
                            scalar: step_scalar,
                        },
                        next_value,
                        candidate_in_range,
                    },
                }
            }
            None => CollectionLoopMode::Default {
                header: self.create_block(parent_region, span_ref, "loop-collection-header"),
            },
        };

        Ok(CollectionLoopRuntime {
            blocks: CollectionLoopBlocks {
                body,
                step: step_block,
                exit,
            },
            locals: CollectionLoopLocals {
                iterable,
                length,
                index,
            },
            mode,
            types,
        })
    }

    fn create_collection_loop_step_blocks(
        &mut self,
        authored: bool,
        parent_region: RegionId,
        span_ref: &Option<SourceSpan>,
    ) -> CollectionLoopStepBlocks {
        // Allocation order is observable in HIR snapshots and must remain stable.
        let zero = authored.then(|| {
            (
                self.create_block(parent_region, span_ref, "loop-collection-step-zero-check"),
                self.create_block(parent_region, span_ref, "loop-collection-step-zero-failure"),
            )
        });
        let empty_check = self.create_block(parent_region, span_ref, "loop-collection-empty-check");
        let seed = self.create_block(parent_region, span_ref, "loop-collection-seed-selector");
        let authored = zero.map(|(zero_check, zero_failure)| AuthoredStepBlocks {
            zero_check,
            zero_failure,
            seed_positive: self.create_block(
                parent_region,
                span_ref,
                "loop-collection-seed-positive",
            ),
            seed_negative: self.create_block(
                parent_region,
                span_ref,
                "loop-collection-seed-negative",
            ),
        });
        CollectionLoopStepBlocks {
            authored,
            empty_check,
            seed,
            step_candidate: self.create_block(
                parent_region,
                span_ref,
                "loop-collection-step-candidate",
            ),
            step_commit: self.create_block(parent_region, span_ref, "loop-collection-step-commit"),
        }
    }

    /// Captures the actual source and its length exactly once.
    ///
    /// WHY: the iterable temporary's definition stays the single `Load`-of-place write that the
    ///      borrow checker follows to the source root, so later body mutation conflicts remain
    ///      rejected. The length snapshot also means later source mutation cannot change the
    ///      loop bound.
    fn capture_collection_loop_source_and_length(
        &mut self,
        lowered_iterable: HirValueId,
        runtime: CollectionLoopRuntime<'_>,
        span_ref: &Option<SourceSpan>,
        length_span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(runtime.locals.iterable),
                value: lowered_iterable,
            },
            span_ref,
        )?;
        if runtime.types.iterable == crate::compiler_frontend::datatypes::builtin_type_ids::STRING {
            self.side_table
                .record_guarded_text_iteration(runtime.locals.iterable);
            // An authored stride is only known when the loop runs.
            if let CollectionLoopMode::Stepped {
                step: CollectionLoopStep::Constant { value, .. },
                ..
            } = runtime.mode
                && value.get() < 0
            {
                self.side_table
                    .record_reverse_text_iteration(runtime.locals.iterable, *span_ref);
            }
        }

        let length_region = self.current_region_or_error()?;
        let iterable_for_length = self.emit_loop_local_load(
            runtime.locals.iterable,
            runtime.types.iterable,
            span_ref,
            length_region,
        )?;
        let length_args = self
            .module
            .expressions
            .append_values(&[iterable_for_length], *span_ref)?;
        self.emit_generated_collection_call(
            ExternalFunctionId::CollectionLength,
            length_args,
            vec![HirLocalDestination::Define(runtime.locals.length)],
            *span_ref,
            length_span,
        )
    }

    /// Seeds the default `+1` loop and installs its repeated header.
    ///
    /// WHY: the default stride needs no zero guard, emptiness branch or inclusive final index.
    ///      Its header compares the index with the captured length and its step is a checked add,
    ///      which is the smallest CFG that preserves `continue`, `break` and overflow semantics.
    fn emit_collection_loop_default_seed(
        &mut self,
        runtime: CollectionLoopRuntime,
        header: BlockId,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let seed_region = self.current_region_or_error()?;
        let zero_index = self.emit_collection_index_literal(0, span_ref, seed_region)?;
        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(runtime.locals.index),
                value: zero_index,
            },
            span_ref,
        )?;

        self.emit_jump_from_current_block(header, span_ref, "loop.collection.enter")
    }

    fn emit_collection_loop_default_test(
        &mut self,
        runtime: CollectionLoopRuntime,
        header: BlockId,
        span_ref: &Option<SourceSpan>,
        header_span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        self.set_current_block(header)?;
        let header_region = self.current_region_or_error()?;
        let current_index = self.emit_loop_local_load(
            runtime.locals.index,
            runtime.types.index,
            span_ref,
            header_region,
        )?;
        let collection_length = self.emit_loop_local_load(
            runtime.locals.length,
            runtime.types.index,
            span_ref,
            header_region,
        )?;
        let continue_condition = self.emit_loop_comparison(
            current_index,
            HirBinOp::Lt,
            collection_length,
            runtime.types.bool_type,
            span_ref,
            header_region,
        )?;
        // Authored loop header: the bounds check carries the `for` statement span,
        // falling back to the iterable span when identity-free.
        self.emit_terminator_with_span(
            header,
            HirTerminator::If {
                condition: continue_condition,
                then_block: runtime.blocks.body,
                else_block: runtime.blocks.exit,
            },
            span_ref,
            header_span,
        )?;
        self.log_control_flow_edge(header, runtime.blocks.body, "loop.collection.true");
        self.log_control_flow_edge(header, runtime.blocks.exit, "loop.collection.false");

        Ok(())
    }

    /// Evaluates and guards an explicit step, proves the source nonempty and seeds by sign.
    ///
    /// Ordering is semantic: source and length were captured by the caller, then the step is
    /// evaluated once, then a zero step fails before any emptiness check, then an empty source
    /// exits, then the sign chooses the first and inclusive final source index.
    fn emit_collection_loop_stepped_prefix(
        &mut self,
        step: CollectionLoopStep<'_>,
        runtime: CollectionLoopRuntime,
        stepped_blocks: CollectionLoopStepBlocks,
        stepped_locals: CollectionLoopSteppedLocals,
        span_ref: &Option<SourceSpan>,
        header_span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let (lowered_step, step_span) = match step {
            CollectionLoopStep::Authored(view) => {
                let lowered = self.lower_expression_value_to_current_block(view)?;
                (self.snapshot_loop_operand(lowered)?, view.span())
            }
            CollectionLoopStep::Constant { value, span } => {
                let literal = FixedScalarValue::signed(FixedScalar::I64, value.get())
                    .expect("every I64 is representable in I64");
                let region = self.current_region_or_error()?;
                let lowered = self.make_expression(
                    span_ref,
                    HirExpressionKind::FixedScalar(literal),
                    stepped_locals.step.ty,
                    ValueKind::Const,
                    region,
                )?;
                (lowered, span)
            }
        };
        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(stepped_locals.step.local),
                value: lowered_step,
            },
            span_ref,
        )?;

        if let Some(authored) = stepped_blocks.authored {
            self.emit_jump_from_current_block(
                authored.zero_check,
                span_ref,
                "loop.collection.step.enter",
            )?;
            self.emit_loop_zero_step_guard(
                stepped_locals.step,
                authored.zero_check,
                authored.zero_failure,
                stepped_blocks.empty_check,
                NumericSemantics::Ordinary,
                span_ref,
                &step_span,
                "loop.collection.step.zero",
                "loop.collection.step.non_zero",
            )?;
        } else {
            self.emit_jump_from_current_block(
                stepped_blocks.empty_check,
                span_ref,
                "loop.collection.step.enter",
            )?;
        }

        self.emit_collection_loop_empty_check(runtime, stepped_blocks, span_ref, header_span)?;
        self.emit_collection_loop_sign_seed(step, runtime, stepped_locals, stepped_blocks, span_ref)
    }

    /// Exits before the first visit when the captured source length is zero.
    ///
    /// WHY: a negative seed would otherwise build the invalid index `length - 1`, and a positive
    ///      seed would enter the body once for an empty source.
    fn emit_collection_loop_empty_check(
        &mut self,
        runtime: CollectionLoopRuntime,
        stepped_blocks: CollectionLoopStepBlocks,
        span_ref: &Option<SourceSpan>,
        header_span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        self.set_current_block(stepped_blocks.empty_check)?;
        let empty_region = self.current_region_or_error()?;
        let collection_length = self.emit_loop_local_load(
            runtime.locals.length,
            runtime.types.index,
            span_ref,
            empty_region,
        )?;
        let zero_length = self.emit_collection_index_literal(0, span_ref, empty_region)?;
        let is_empty = self.emit_loop_comparison(
            collection_length,
            HirBinOp::Eq,
            zero_length,
            runtime.types.bool_type,
            span_ref,
            empty_region,
        )?;
        self.emit_terminator_with_span(
            stepped_blocks.empty_check,
            HirTerminator::If {
                condition: is_empty,
                then_block: runtime.blocks.exit,
                else_block: stepped_blocks.seed,
            },
            span_ref,
            header_span,
        )?;
        self.log_control_flow_edge(
            stepped_blocks.empty_check,
            runtime.blocks.exit,
            "loop.collection.empty",
        );
        self.log_control_flow_edge(
            stepped_blocks.empty_check,
            stepped_blocks.seed,
            "loop.collection.non_empty",
        );
        Ok(())
    }

    /// Seeds the cursor and inclusive final index from the evaluated step sign.
    ///
    /// WHAT: captures `length - 1` once after the emptiness check, then a positive step starts
    ///       at zero with the captured final index, while a negative step starts at the captured
    ///       final index and resets the final index to zero.
    fn emit_collection_loop_sign_seed(
        &mut self,
        step: CollectionLoopStep<'_>,
        runtime: CollectionLoopRuntime,
        stepped_locals: CollectionLoopSteppedLocals,
        stepped_blocks: CollectionLoopStepBlocks,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        self.set_current_block(stepped_blocks.seed)?;
        let selector_region = self.current_region_or_error()?;
        let collection_length = self.emit_loop_local_load(
            runtime.locals.length,
            runtime.types.index,
            span_ref,
            selector_region,
        )?;
        let one = self.emit_collection_index_literal(1, span_ref, selector_region)?;
        // The empty check already proved the captured length is at least one, so `length - 1`
        // is always representable in `I32`. Emitting this through the checked path would add an
        // `IntOverflow` edge the collection loop contract never raises and that definition
        // classification deliberately omits.
        self.emit_numeric_op_statement(
            HirNumericOp {
                operator: NumericOperator::Subtract,
                domain: NumericScalar::Fixed(FixedScalar::I32),
                semantics: NumericSemantics::Ordinary,
            },
            NumericFailureMode::Infallible,
            HirNumericOperands::Binary {
                left: collection_length,
                right: one,
            },
            HirLocalDestination::Define(stepped_locals.last),
            span_ref,
        )?;

        let Some(authored) = stepped_blocks.authored else {
            let CollectionLoopStep::Constant { value, .. } = step else {
                return Err(InfrastructureFailure::hir_transformation(
                    "Authored collection-loop step lost its sign blocks",
                )
                .into());
            };
            return if value.get() > 0 {
                self.emit_collection_loop_positive_seed(runtime, span_ref)
            } else {
                self.emit_collection_loop_negative_seed(runtime, stepped_locals, span_ref)
            };
        };
        let step_is_positive = self.emit_loop_step_positive_test(
            stepped_locals.step,
            runtime.types.bool_type,
            span_ref,
            selector_region,
        )?;
        self.emit_loop_branch(
            step_is_positive,
            authored.seed_positive,
            authored.seed_negative,
            span_ref,
            "loop.collection.step.positive",
            "loop.collection.step.negative",
        )?;

        self.set_current_block(authored.seed_positive)?;
        self.emit_collection_loop_positive_seed(runtime, span_ref)?;
        self.set_current_block(authored.seed_negative)?;
        self.emit_collection_loop_negative_seed(runtime, stepped_locals, span_ref)
    }

    /// Starts at zero. The captured final index already bounds a positive step.
    fn emit_collection_loop_positive_seed(
        &mut self,
        runtime: CollectionLoopRuntime,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let positive_region = self.current_region_or_error()?;
        let zero_index = self.emit_collection_index_literal(0, span_ref, positive_region)?;
        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(runtime.locals.index),
                value: zero_index,
            },
            span_ref,
        )?;
        self.emit_jump_from_current_block(
            runtime.blocks.body,
            span_ref,
            "loop.collection.seed.body",
        )
    }

    /// Starts at the captured final index and makes zero the final one.
    fn emit_collection_loop_negative_seed(
        &mut self,
        runtime: CollectionLoopRuntime,
        stepped_locals: CollectionLoopSteppedLocals,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let negative_region = self.current_region_or_error()?;
        let last_index = self.make_expression(
            span_ref,
            HirExpressionKind::Copy(HirPlace::local(stepped_locals.last)),
            runtime.types.index,
            ValueKind::RValue,
            negative_region,
        )?;
        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(runtime.locals.index),
                value: last_index,
            },
            span_ref,
        )?;
        let zero_last = self.emit_collection_index_literal(0, span_ref, negative_region)?;
        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::AssignPlace(HirPlace::local(stepped_locals.last)),
                value: zero_last,
            },
            span_ref,
        )?;
        self.emit_jump_from_current_block(
            runtime.blocks.body,
            span_ref,
            "loop.collection.seed.body",
        )
    }

    fn emit_collection_loop_element(
        &mut self,
        runtime: CollectionLoopRuntime<'_>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<HirValueId, HirConstructionFailure> {
        let body_region = self.current_region_or_error()?;
        let item_index = self.emit_loop_local_load(
            runtime.locals.index,
            runtime.types.index,
            span_ref,
            body_region,
        )?;
        let item_place = HirPlace::local(runtime.locals.iterable).with_index(
            item_index,
            &mut self.module.expressions,
            *span_ref,
        )?;
        self.make_expression(
            span_ref,
            HirExpressionKind::Load(item_place),
            runtime.types.element,
            ValueKind::Place,
            body_region,
        )
    }

    fn emit_collection_loop_bindings(
        &mut self,
        bindings: &LoopBindings,
        runtime: CollectionLoopRuntime<'_>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<Vec<(PathId, LocalId)>, HirConstructionFailure> {
        let body_region_id = self.current_region_or_error()?;
        let mut visible_bindings = Vec::new();

        if let Some(item_binding) = &bindings.item {
            let item_value = self.emit_collection_loop_element(runtime, span_ref)?;
            let binding = self.register_loop_binding_local(
                item_binding,
                runtime.types.element,
                item_value,
                span_ref,
            )?;
            visible_bindings.push(binding);
        }

        if let Some(index_binding) = &bindings.index {
            // The second binding is the actual source index, already the cursor local.
            let user_index_value = self.emit_loop_local_load(
                runtime.locals.index,
                runtime.types.index,
                span_ref,
                body_region_id,
            )?;
            let binding = self.register_loop_binding_local(
                index_binding,
                runtime.types.index,
                user_index_value,
                span_ref,
            )?;
            visible_bindings.push(binding);
        }

        Ok(visible_bindings)
    }

    fn lower_collection_loop_body_with_emitter(
        &mut self,
        runtime: CollectionLoopRuntime<'_>,
        span_ref: &Option<SourceSpan>,
        emit_body: &mut impl FnMut(
            &mut HirBuilder<'_>,
            CollectionLoopRuntime<'_>,
        ) -> Result<(), HirConstructionFailure>,
    ) -> Result<bool, HirConstructionFailure> {
        self.set_current_block(runtime.blocks.body)?;

        self.push_loop_targets(runtime.blocks.exit, runtime.blocks.step);
        let body_result = emit_body(self, runtime);
        self.pop_loop_targets();
        body_result?;

        let body_tail_block = self.current_block_id_or_error()?;
        if !self.block_has_explicit_terminator(body_tail_block)? {
            self.emit_jump_to(
                body_tail_block,
                runtime.blocks.step,
                span_ref,
                "loop.collection.body.step",
            )?;
        }

        Ok(!self.discard_unreachable_empty_block(runtime.blocks.step)?)
    }

    /// Advances the default `+1` loop and re-tests its header.
    fn emit_collection_loop_default_step(
        &mut self,
        runtime: CollectionLoopRuntime,
        header: BlockId,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        self.set_current_block(runtime.blocks.step)?;
        let step_region = self.current_region_or_error()?;
        let step_current = self.emit_loop_local_load(
            runtime.locals.index,
            runtime.types.index,
            span_ref,
            step_region,
        )?;
        let step_delta = self.emit_collection_index_literal(1, span_ref, step_region)?;
        self.emit_checked_numeric_assignment(
            HirLocalDestination::Update(runtime.locals.index),
            HirNumericOp {
                operator: NumericOperator::Add,
                domain: NumericScalar::Fixed(FixedScalar::I32),
                semantics: NumericSemantics::Ordinary,
            },
            step_current,
            step_delta,
            GeneratedNumericDelivery::Inherit,
            span_ref,
        )?;
        self.emit_jump_from_current_block(header, span_ref, "loop.collection.backedge")
    }

    /// Advances a stepped loop without ever constructing an invalid source index.
    ///
    /// WHAT: exits when the cursor is the inclusive final index, otherwise produces one
    ///       `RangeCandidate` over the `I32` index with the step's own type, anchored on the
    ///       authored step position. A candidate outside the final-index bound exits, and an
    ///       in-bound candidate commits the cursor and re-enters the body.
    /// WHY: this is the shared narrow operation that adds a wider signed step to an `I32` index
    ///      exactly, so a huge negative step visits the last element once and exits instead of
    ///      materialising a negative or narrowed index.
    fn emit_collection_loop_stepped_step(
        &mut self,
        runtime: CollectionLoopRuntime,
        stepped_blocks: CollectionLoopStepBlocks,
        stepped_locals: CollectionLoopSteppedLocals,
        span_ref: &Option<SourceSpan>,
        step_span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        self.set_current_block(runtime.blocks.step)?;
        let step_region = self.current_region_or_error()?;
        let index = self.emit_loop_local_load(
            runtime.locals.index,
            runtime.types.index,
            span_ref,
            step_region,
        )?;
        let last = self.emit_loop_local_load(
            stepped_locals.last,
            runtime.types.index,
            span_ref,
            step_region,
        )?;
        let at_last = self.emit_loop_comparison(
            index,
            HirBinOp::Eq,
            last,
            runtime.types.bool_type,
            span_ref,
            step_region,
        )?;
        self.emit_loop_branch(
            at_last,
            runtime.blocks.exit,
            stepped_blocks.step_candidate,
            span_ref,
            "loop.collection.step.last",
            "loop.collection.step.candidate",
        )?;

        self.set_current_block(stepped_blocks.step_candidate)?;
        let candidate_region = self.current_region_or_error()?;
        let current = self.emit_loop_local_load(
            runtime.locals.index,
            runtime.types.index,
            span_ref,
            candidate_region,
        )?;
        let step = self.emit_loop_local_load(
            stepped_locals.step.local,
            stepped_locals.step.ty,
            span_ref,
            candidate_region,
        )?;
        let end = self.emit_loop_local_load(
            stepped_locals.last,
            runtime.types.index,
            span_ref,
            candidate_region,
        )?;
        self.emit_statement_kind_with_span(
            HirStatementKind::RangeCandidate {
                current,
                step,
                end,
                inclusive: true,
                domain: NumericScalar::Fixed(FixedScalar::I32),
                candidate_result: HirLocalDestination::Define(stepped_locals.next_value),
                in_range_result: HirLocalDestination::Define(stepped_locals.candidate_in_range),
            },
            span_ref,
            *step_span,
        )?;

        let in_range = self.emit_loop_local_load(
            stepped_locals.candidate_in_range,
            runtime.types.bool_type,
            span_ref,
            candidate_region,
        )?;
        self.emit_loop_branch(
            in_range,
            stepped_blocks.step_commit,
            runtime.blocks.exit,
            span_ref,
            "loop.collection.step.candidate-in-range",
            "loop.collection.step.candidate-out",
        )?;

        self.set_current_block(stepped_blocks.step_commit)?;
        let commit_region = self.current_region_or_error()?;
        let candidate = self.make_expression(
            span_ref,
            HirExpressionKind::Copy(HirPlace::local(stepped_locals.next_value)),
            runtime.types.index,
            ValueKind::RValue,
            commit_region,
        )?;
        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::AssignPlace(HirPlace::local(runtime.locals.index)),
                value: candidate,
            },
            span_ref,
        )?;
        // The candidate already proved the final-index bound, so the next iteration re-enters
        // the body directly instead of repeating a header test.
        self.emit_jump_from_current_block(runtime.blocks.body, span_ref, "loop.collection.backedge")
    }

    fn discard_unreachable_collection_step_blocks(
        &mut self,
        blocks: CollectionLoopStepBlocks,
    ) -> Result<(), HirConstructionFailure> {
        // Discard in CFG order: removing the candidate drops the edge that kept the commit alive.
        for block in [blocks.step_candidate, blocks.step_commit] {
            if !self.discard_unreachable_empty_block(block)? {
                return Err(InfrastructureFailure::hir_transformation(
                    "Unreachable collection-loop step block was not empty and unowned",
                )
                .into());
            }
        }
        Ok(())
    }

    fn resolve_collection_loop_step_types(
        &mut self,
        step: ExpressionView<'_>,
    ) -> Result<(TypeId, FixedScalar), HirConstructionFailure> {
        let step_type = self.lower_type_id(step.value_type_id()?)?;
        let step_scalar = match NumericScalar::from_type_id(step_type, &self.type_environment) {
            Some(NumericScalar::Fixed(scalar))
                if scalar.class() == FixedScalarClass::SignedInteger =>
            {
                scalar
            }
            _ => {
                return Err(InfrastructureFailure::hir_transformation(
                    "Collection-loop step did not complete with a signed fixed integer type",
                )
                .into());
            }
        };
        Ok((step_type, step_scalar))
    }

    fn emit_collection_index_literal(
        &mut self,
        value: i32,
        span_ref: &Option<SourceSpan>,
        region: RegionId,
    ) -> Result<HirValueId, HirConstructionFailure> {
        let literal = FixedScalarValue::signed(FixedScalar::I32, i64::from(value))
            .expect("collection index literal is representable in I32");
        self.make_expression(
            span_ref,
            HirExpressionKind::FixedScalar(literal),
            builtin_type_ids::fixed_scalar(FixedScalar::I32),
            ValueKind::Const,
            region,
        )
    }

    fn register_loop_binding_local(
        &mut self,
        binding: &crate::compiler_frontend::ast::ast_nodes::Declaration,
        ty: TypeId,
        value: HirValueId,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(PathId, LocalId), HirConstructionFailure> {
        // AST scopes own no-shadowing. A replayed template body binds the same path inside its
        // own instance, which shadows the outer one until its temporary scope ends.
        let local_id =
            self.register_authored_local(binding.id, ty, false, binding.binding_span, *span_ref)?;

        // Authored binding materialization carries the explicit binding span.
        // Jumps and numeric step updates elsewhere stay spanless as generated
        // scaffolding.
        self.emit_statement_kind_with_span(
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(local_id),
                value,
            },
            span_ref,
            binding.binding_span,
        )?;

        Ok((binding.id, local_id))
    }

    fn collection_iteration_types(
        &mut self,
        iterable: ExpressionView<'_>,
    ) -> Result<(TypeId, TypeId), HirConstructionFailure> {
        // Frontend type resolution canonicalizes reference wrappers, so collection loops
        // accept either direct collections or shared references to collections uniformly.
        let iterable_type = self.lower_type_id(iterable.value_type_id()?)?;
        let element = match self.type_environment.collection_element_type(iterable_type) {
            Some(element) => element,
            None => {
                return Err(InfrastructureFailure::hir_transformation(
                    "Collection loop iterable did not lower to a collection HIR type",
                )
                .into());
            }
        };

        Ok((iterable_type, element))
    }
}
