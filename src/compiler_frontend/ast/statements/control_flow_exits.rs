//! Pure AST control-flow exit analysis.
//!
//! WHAT: summarises every reachable way a statement sequence can leave its current position:
//! falling through to the next statement, producing values for an enclosing value block,
//! returning to the caller, diverging, or targeting the nearest loop with `break`/`continue`.
//! WHY: function terminality, value-production completeness and loop scanning all depend on the
//! same control-flow facts. One owner keeps branch union, statement sequencing and nearest-loop
//! exit consumption consistent instead of duplicating conservative walkers per consumer.
//!
//! The walk is deliberately structural. It evaluates only folded `Bool` conditions from the
//! shared constant store; every dynamic condition stays a possible exit. Consumers own their
//! diagnostic policy and ask named questions such as `may_complete_normally` or
//! `is_value_producing_branch_complete`.
//!
//! Loop accounting follows Moth's unlabelled nearest-loop rule: `break` and `continue` set facts
//! on the body summary, and the owning loop consumes them at its boundary. A nested loop
//! therefore cannot leak its exits into an outer loop. Range and collection loops stay
//! conservative because their iteration count can be zero.

use crate::compiler_frontend::ast::ast_nodes::{
    AstNode, LoopBindings, MatchExhaustiveness, NodeKind,
};
use crate::compiler_frontend::ast::const_values::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExprId, ExpressionOperationView, ExpressionStore,
};
use crate::compiler_frontend::ast::expressions::expression_types::FallibleHandling;
use crate::compiler_frontend::ast::statements::match_patterns::MatchArm;
use crate::compiler_frontend::ast::statements::value_production::types::{
    ValueBlock, ValueIfBlock,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use rustc_hash::FxHashMap;

/// The same authored branch occurrence in the untouched AST and its specialised candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum StaticIfSite {
    Statement(PathId),
    ValueBlock(PathId),
    InlineValue { scope: PathId, span: SourceSpan },
}

impl StaticIfSite {
    pub(crate) fn value(value: &ValueIfBlock) -> Option<Self> {
        if value.then_scope != value.else_scope {
            Some(Self::ValueBlock(value.then_scope))
        } else {
            // Inline branches share a scope. Their exact source occurrence distinguishes them
            // from other inline receivers in that scope even if normalisation replaces ExprIds.
            Some(Self::InlineValue {
                scope: value.then_scope,
                span: value.span?,
            })
        }
    }
}

pub(crate) type StaticIfSelections = FxHashMap<StaticIfSite, bool>;

/// One required arm in an authored occurrence's own static ancestry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StaticIfArm {
    pub(crate) site: StaticIfSite,
    pub(crate) then_branch: bool,
}

/// Independent facts about every reachable exit from a statement sequence.
///
/// WHAT: keeps fallthrough, value production, caller returns, divergence and nearest-loop exits
/// separate. A branch may both produce on one path and return on another, so no single
/// classification can represent the summary.
/// WHY: function terminality needs fallthrough, value completeness accepts produce-or-exit,
/// declared Never bodies need all-path divergence, and loop boundaries need to consume only the
/// break/continue facts that target them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ControlFlowExitSummary<Condition = bool> {
    pub(crate) can_fall_through: Condition,
    pub(crate) produces_value: Condition,
    pub(crate) returns_to_caller: Condition,
    pub(crate) diverges: Condition,
    pub(crate) breaks_current_loop: Condition,
    pub(crate) continues_current_loop: Condition,
}

impl ControlFlowExitSummary {
    /// An empty or ordinary statement sequence: control reaches the next statement.
    pub(crate) const FALLS_THROUGH: Self = Self {
        can_fall_through: true,
        produces_value: false,
        returns_to_caller: false,
        diverges: false,
        breaks_current_loop: false,
        continues_current_loop: false,
    };

    /// A `then` statement produces values and does not continue in the same sequence.
    pub(crate) const PRODUCES_VALUE: Self = Self {
        can_fall_through: false,
        produces_value: true,
        returns_to_caller: false,
        diverges: false,
        breaks_current_loop: false,
        continues_current_loop: false,
    };

    /// `return` or `return!` hands control back to the caller.
    pub(crate) const RETURNS_TO_CALLER: Self = Self {
        can_fall_through: false,
        produces_value: false,
        returns_to_caller: true,
        diverges: false,
        breaks_current_loop: false,
        continues_current_loop: false,
    };

    /// A folded-false assertion or a proven non-exiting loop stops the path.
    ///
    /// A standalone call whose published contract is `-> !` also diverges: it has no fallthrough
    /// path and no value, error or optional result for a continuation to consume.
    pub(crate) const DIVERGES: Self = Self {
        can_fall_through: false,
        produces_value: false,
        returns_to_caller: false,
        diverges: true,
        breaks_current_loop: false,
        continues_current_loop: false,
    };

    /// `break` resumes after the nearest loop.
    pub(crate) const BREAKS_CURRENT_LOOP: Self = Self {
        can_fall_through: false,
        produces_value: false,
        returns_to_caller: false,
        diverges: false,
        breaks_current_loop: true,
        continues_current_loop: false,
    };

    /// `continue` starts the next iteration of the nearest loop.
    pub(crate) const CONTINUES_CURRENT_LOOP: Self = Self {
        can_fall_through: false,
        produces_value: false,
        returns_to_caller: false,
        diverges: false,
        breaks_current_loop: false,
        continues_current_loop: true,
    };

    /// Unions alternative branches such as `if`/`else` or match arms.
    pub(crate) fn union(self, other: Self) -> Self {
        self.alternative(other, &mut BooleanExitPaths::authored())
    }

    /// Sequences the next statement only onto paths that still fall through.
    ///
    /// WHY: once every path leaves, later statements are unreachable and must not contribute
    /// exits, values or diagnostic facts to the sequence summary.
    pub(crate) fn then_sequence(self, next: Self) -> Self {
        self.sequence(next, &mut BooleanExitPaths::authored())
    }

    /// An ordinary function body may reach its end without an explicit exit.
    pub(crate) fn may_complete_normally(self) -> bool {
        self.can_fall_through
    }

    /// Every reachable path diverges instead of leaving the function body.
    ///
    /// WHAT: requires divergence and rejects every other exit from the body: falling through,
    /// producing a value for an enclosing receiver, returning to the caller, and loop control
    /// that would resume outside the current body.
    /// WHY: a declared `-> !` contract is a promise that no caller-visible continuation exists,
    /// so any reachable caller return or fallthrough makes the body invalid. A value produced by
    /// a hidden block is not a function return but still continues an enclosing receiver, so it
    /// cannot satisfy the contract either. Loop exits are already consumed by their owning loop
    /// inside the analysis; a surviving fact here means control resumed outside this body.
    pub(crate) fn diverges_on_every_path(self) -> bool {
        self.diverges
            && !self.can_fall_through
            && !self.produces_value
            && !self.returns_to_caller
            && !self.breaks_current_loop
            && !self.continues_current_loop
    }

    /// Every path leaves the value-producing branch without falling through.
    ///
    /// A branch may produce values, return to the caller, diverge or leave through a `break` or
    /// `continue` targeting a loop outside this block. A loop nested inside the branch consumes
    /// its own exits at that loop boundary, so its `break` or `continue` cannot satisfy this
    /// branch's completeness. Loop exits remain separate facts and never count as divergence.
    pub(crate) fn is_value_producing_branch_complete(self) -> bool {
        !self.can_fall_through
    }

    /// At least one reachable path produces values.
    pub(crate) fn has_producing_path(self) -> bool {
        self.produces_value
    }

    /// Every path leaves without observing a value at the enclosing receiver.
    ///
    /// WHY: static control-flow selection drops a value receiver when its selected body never
    /// gives the receiver a value, so HIR must not invent an unreachable merge or result local.
    pub(crate) fn leaves_without_value(self) -> bool {
        self.is_value_producing_branch_complete() && !self.produces_value
    }

    fn lift<Paths: ControlFlowPaths>(self) -> ControlFlowExitSummary<Paths::Condition> {
        let condition = |possible| {
            if possible {
                Paths::POSSIBLE
            } else {
                Paths::IMPOSSIBLE
            }
        };
        ControlFlowExitSummary {
            can_fall_through: condition(self.can_fall_through),
            produces_value: condition(self.produces_value),
            returns_to_caller: condition(self.returns_to_caller),
            diverges: condition(self.diverges),
            breaks_current_loop: condition(self.breaks_current_loop),
            continues_current_loop: condition(self.continues_current_loop),
        }
    }
}

impl<Condition: Copy> ControlFlowExitSummary<Condition> {
    fn alternative(
        self,
        other: Self,
        paths: &mut impl ControlFlowPaths<Condition = Condition>,
    ) -> Self {
        let mut combined = self.with_nested_expression_exits(other, paths);
        combined.can_fall_through = paths.either(self.can_fall_through, other.can_fall_through);
        combined.produces_value = paths.either(self.produces_value, other.produces_value);
        combined
    }

    fn gated(
        self,
        condition: Condition,
        paths: &mut impl ControlFlowPaths<Condition = Condition>,
    ) -> Self {
        Self {
            can_fall_through: paths.through(condition, self.can_fall_through),
            produces_value: paths.through(condition, self.produces_value),
            returns_to_caller: paths.through(condition, self.returns_to_caller),
            diverges: paths.through(condition, self.diverges),
            breaks_current_loop: paths.through(condition, self.breaks_current_loop),
            continues_current_loop: paths.through(condition, self.continues_current_loop),
        }
    }

    fn sequence(
        self,
        next: Self,
        paths: &mut impl ControlFlowPaths<Condition = Condition>,
    ) -> Self {
        let reachable_next = next.gated(self.can_fall_through, paths);
        let mut combined = self.with_nested_expression_exits(reachable_next, paths);
        combined.can_fall_through = reachable_next.can_fall_through;
        combined.produces_value = paths.either(self.produces_value, reachable_next.produces_value);
        combined
    }

    /// Value and catch expressions can add exits without removing the statement's success path.
    fn with_nested_expression_exits(
        self,
        nested: Self,
        paths: &mut impl ControlFlowPaths<Condition = Condition>,
    ) -> Self {
        Self {
            returns_to_caller: paths.either(self.returns_to_caller, nested.returns_to_caller),
            diverges: paths.either(self.diverges, nested.diverges),
            breaks_current_loop: paths.either(self.breaks_current_loop, nested.breaks_current_loop),
            continues_current_loop: paths
                .either(self.continues_current_loop, nested.continues_current_loop),
            ..self
        }
    }

    /// A loop consumes the nearest-loop facts before its exits pass outward.
    fn with_loop_control_consumed(self, impossible: Condition) -> Self {
        Self {
            breaks_current_loop: impossible,
            continues_current_loop: impossible,
            ..self
        }
    }
}

/// Operations shared by concrete exit checks and authored failure predicates.
pub(crate) trait ControlFlowPaths {
    type Condition: Copy + Eq;

    const POSSIBLE: Self::Condition;
    const IMPOSSIBLE: Self::Condition;

    fn either(&mut self, left: Self::Condition, right: Self::Condition) -> Self::Condition;
    fn through(&mut self, before: Self::Condition, after: Self::Condition) -> Self::Condition;
    fn static_if(&mut self, _: StaticIfSite) -> Option<(Self::Condition, Self::Condition)> {
        None
    }
    fn catch_handler(
        &mut self,
        expressions: &ExpressionStore,
        protected: ExprId,
    ) -> Self::Condition;
}

pub(crate) struct BooleanExitPaths<HandlerRouting = fn(&ExpressionStore, ExprId) -> bool> {
    handler_routes: HandlerRouting,
}

impl BooleanExitPaths {
    fn authored() -> Self {
        Self {
            handler_routes: |_, _| true,
        }
    }
}

impl<HandlerRouting: FnMut(&ExpressionStore, ExprId) -> bool> ControlFlowPaths
    for BooleanExitPaths<HandlerRouting>
{
    type Condition = bool;

    const POSSIBLE: bool = true;
    const IMPOSSIBLE: bool = false;

    fn either(&mut self, left: bool, right: bool) -> bool {
        left || right
    }

    fn through(&mut self, before: bool, after: bool) -> bool {
        before && after
    }

    fn catch_handler(&mut self, expressions: &ExpressionStore, protected: ExprId) -> bool {
        (self.handler_routes)(expressions, protected)
    }
}

/// Reusable expression worklist for one exit-analysis traversal.
///
/// WHAT: holds pending expression IDs while statement bodies recurse, and optionally collects the
/// `-> !` call targets that a declared Never body's divergence proof can rely on.
/// WHY: expression graphs can be deep, so descending through them iteratively avoids stack
/// growth proportional to expression depth. Statement-body recursion stays bounded by source
/// nesting, matching the other AST walkers. Proof targets are only collected when the caller asks:
/// ordinary terminality and value completeness pay nothing for them.
pub(crate) struct ControlFlowExitScratch<Paths = BooleanExitPaths> {
    pending_expressions: Vec<ExprId>,
    never_call_targets: Option<Vec<PathId>>,
    paths: Paths,
}

impl Default for ControlFlowExitScratch {
    fn default() -> Self {
        // Authored terminality checks every retained handler.
        Self::with_paths(BooleanExitPaths::authored())
    }
}

impl ControlFlowExitScratch {
    /// Creates a worklist for a consumer that must project lowered emitted work.
    ///
    /// WHAT: statically infallible catch handlers contribute no `break`, `continue` or `return`
    ///       edges, matching HIR, which lowers them only as skipped evidence.
    /// WHY: failure classification decides whether a statement is emitted;
    ///      counting a pruned handler's control transfer would keep a `loop true` fallthrough
    ///      alive and fold or classify a tail HIR never lowers.
    pub(crate) fn for_emitted_work() -> Self {
        Self::with_handler_routing(|expressions, protected| {
            !expressions
                .view(protected)
                .ok()
                .and_then(|view| view.failure_facts())
                .is_some_and(|facts| facts.is_statically_infallible_catch())
        })
    }
}

impl<HandlerRouting> ControlFlowExitScratch<BooleanExitPaths<HandlerRouting>> {
    fn with_handler_routing(handler_routes: HandlerRouting) -> Self {
        Self::with_paths(BooleanExitPaths { handler_routes })
    }
}

impl<Paths> ControlFlowExitScratch<Paths> {
    pub(crate) fn with_paths(paths: Paths) -> Self {
        Self {
            pending_expressions: Vec::new(),
            never_call_targets: None,
            paths,
        }
    }

    pub(crate) fn paths_mut(&mut self) -> &mut Paths {
        &mut self.paths
    }

    /// Runs one reachable-body walk and returns the Never call targets it saw.
    fn take_never_call_targets(&mut self) -> Vec<PathId> {
        self.never_call_targets.take().unwrap_or_default()
    }

    /// Records one reachable standalone `-> !` call as a divergence-proof dependency.
    fn record_never_call(&mut self, target: PathId) {
        if let Some(targets) = self.never_call_targets.as_mut() {
            targets.push(target);
        }
    }

    /// Stops collecting proof targets for a nested body the caller consumes differently.
    ///
    /// WHAT: parks the target sink while `walk` runs, then restores the same sink.
    /// WHY: loop bodies and expression-owned statement bodies never decide whether the enclosing
    /// function body can fall through, so a Never call inside them cannot be part of its proof.
    fn without_never_call_targets<R>(&mut self, walk: impl FnOnce(&mut Self) -> R) -> R {
        let targets = self.never_call_targets.take();
        let result = walk(self);
        self.never_call_targets = targets;
        result
    }
}

/// Analyses a statement sequence into independent exit facts.
///
/// WHAT: walks statements in order and applies each next statement only to paths that still
/// fall through. Stops once no path can reach the next statement.
/// WHY: nested `if`/`match` can produce on one path and terminate on another; later statements
/// must not run on those exited paths.
pub(crate) fn analyze_control_flow_exits(
    body: &[AstNode],
    expressions: &ExpressionStore,
    constants: &ConstValueStore,
) -> ControlFlowExitSummary {
    analyze_control_flow_exits_in_scratch(
        body,
        expressions,
        Some(constants),
        &mut ControlFlowExitScratch::default(),
    )
}

/// Whether a statement range loop's generated ordinal update reaches lowered HIR.
///
/// WHAT: true only when the header binds the optional ordinal and the body can reach the step
///       block by falling through or executing `continue`; statically infallible catch handlers
///       contribute nothing because lowering emits them as skipped evidence, not as CFG.
/// WHY: the ordinal update lives in the step block, which lowering discards when the body cannot
///       reach it. Failure classification, skipped-source constraint evidence and live lowering
///       must project the same emitted work, so all call this one owner instead of re-deriving
///       reachability. `constants` is `None` for a provisional projection that has no store yet,
///       which keeps every condition dynamic.
pub(crate) fn range_ordinal_update_is_emitted(
    bindings: &LoopBindings,
    body: &[AstNode],
    expressions: &ExpressionStore,
    constants: Option<&ConstValueStore>,
) -> bool {
    if bindings.index.is_none() {
        return false;
    }
    let mut scratch = ControlFlowExitScratch::for_emitted_work();
    let exits = analyze_control_flow_exits_in_scratch(body, expressions, constants, &mut scratch);
    exits.can_fall_through || exits.continues_current_loop
}

/// Analyses a statement sequence for both exit facts and `-> !` proof dependencies.
///
/// WHAT: returns the ordinary exit summary together with every standalone Never call target
/// reached on a path that can still fall through the body.
/// WHY: recursive proof safety must know which Never contracts a declared Never body uses as its
/// own divergence proof. Callers decide how to key the targets: the declaring module's template
/// graph folds concrete generic instances into their templates, while a requester's exact-target
/// union keeps the original call paths. Calls after an independent divergence are unreachable and
/// are not collected, and calls inside loop bodies or expression-owned statement bodies cannot
/// decide whether the enclosing body falls through, so they are excluded too.
pub(crate) fn analyze_control_flow_exits_with_never_targets(
    body: &[AstNode],
    expressions: &ExpressionStore,
    constants: &ConstValueStore,
) -> (ControlFlowExitSummary, Vec<PathId>) {
    let mut scratch = ControlFlowExitScratch {
        never_call_targets: Some(Vec::new()),
        ..ControlFlowExitScratch::default()
    };
    let summary =
        analyze_control_flow_exits_in_scratch(body, expressions, Some(constants), &mut scratch);
    (summary, scratch.take_never_call_targets())
}

/// Analyses a statement sequence while reusing an expression worklist.
///
/// WHY: callers that analyse every statement in a body can keep one worklist instead of
/// allocating a new vector for each statement.
pub(crate) fn analyze_control_flow_exits_in_scratch<Paths: ControlFlowPaths>(
    body: &[AstNode],
    expressions: &ExpressionStore,
    constants: Option<&ConstValueStore>,
    scratch: &mut ControlFlowExitScratch<Paths>,
) -> ControlFlowExitSummary<Paths::Condition> {
    let mut summary = ControlFlowExitSummary::FALLS_THROUGH.lift::<Paths>();

    for statement in body {
        let next = statement_exits(statement, expressions, constants, scratch);
        summary = summary.sequence(next, &mut scratch.paths);
        if summary.can_fall_through == Paths::IMPOSSIBLE {
            break;
        }
    }

    summary
}

/// Summarises the authored exits of one statement.
///
/// WHY: sequence walks, loop boundaries and the failure classifier's emitted-work reachability
///      query must all apply the same per-statement rule. One owner prevents a consumer from
///      re-deriving reachability with a subtly different approximation.
pub(crate) fn statement_exits<Paths: ControlFlowPaths>(
    statement: &AstNode,
    expressions: &ExpressionStore,
    constants: Option<&ConstValueStore>,
    scratch: &mut ControlFlowExitScratch<Paths>,
) -> ControlFlowExitSummary<Paths::Condition> {
    let summary = match &statement.kind {
        NodeKind::ThenValue(_) => ControlFlowExitSummary::PRODUCES_VALUE.lift::<Paths>(),

        NodeKind::Return(_) | NodeKind::ReturnError(_) => {
            ControlFlowExitSummary::RETURNS_TO_CALLER.lift::<Paths>()
        }

        NodeKind::If(_, then_body, else_body, metadata) => {
            let arms = scratch
                .paths
                .static_if(StaticIfSite::Statement(metadata.then_scope));
            if_owned_exits(
                then_body,
                else_body.as_deref().unwrap_or_default(),
                arms,
                expressions,
                constants,
                scratch,
            )
        }

        NodeKind::Match {
            arms,
            default,
            exhaustiveness,
            ..
        } => match_exits(
            arms,
            default.as_deref(),
            *exhaustiveness,
            expressions,
            constants,
            scratch,
        ),

        NodeKind::LexicalScope { body, .. } => {
            analyze_control_flow_exits_in_scratch(body, expressions, constants, scratch)
        }

        NodeKind::WhileLoop(condition, body) => {
            while_loop_exits(*condition, body, expressions, constants, scratch)
        }

        NodeKind::RangeLoop { body, .. } | NodeKind::CollectionLoop { body, .. } => {
            finite_loop_exits(body, expressions, constants, scratch)
        }

        NodeKind::Break => ControlFlowExitSummary::BREAKS_CURRENT_LOOP.lift::<Paths>(),

        NodeKind::Continue => ControlFlowExitSummary::CONTINUES_CURRENT_LOOP.lift::<Paths>(),

        // A call whose published contract is `-> !` has no fallthrough, no value and no error or
        // optional result. Statement sequencing therefore makes everything after it unreachable,
        // and a declared Never body may rely on the call for its own divergence proof.
        NodeKind::NeverCall(call) => {
            if let crate::compiler_frontend::ast::statements::never_call::NeverCallTarget::Source(
                target,
            ) = call.target
            {
                scratch.record_never_call(target);
            }
            ControlFlowExitSummary::DIVERGES.lift::<Paths>()
        }

        NodeKind::Assert { condition, .. } => {
            if folded_bool_condition(*condition, expressions, constants) == Some(false) {
                ControlFlowExitSummary::DIVERGES.lift::<Paths>()
            } else {
                ControlFlowExitSummary::FALLS_THROUGH.lift::<Paths>()
            }
        }

        // Declarations, assignments, expression statements and runtime fragment pushes fall
        // through; their expression-owned exits are folded below.
        _ => ControlFlowExitSummary::FALLS_THROUGH.lift::<Paths>(),
    };

    let nested = nested_expression_exits(statement, expressions, constants, scratch);
    let receives_value = summary.gated(nested.can_fall_through, &mut scratch.paths);
    receives_value.with_nested_expression_exits(nested, &mut scratch.paths)
}

fn if_owned_exits<Paths: ControlFlowPaths>(
    then_body: &[AstNode],
    else_body: &[AstNode],
    arms: Option<(Paths::Condition, Paths::Condition)>,
    expressions: &ExpressionStore,
    constants: Option<&ConstValueStore>,
    scratch: &mut ControlFlowExitScratch<Paths>,
) -> ControlFlowExitSummary<Paths::Condition> {
    let mut then_exits =
        analyze_control_flow_exits_in_scratch(then_body, expressions, constants, scratch);
    let mut else_exits =
        analyze_control_flow_exits_in_scratch(else_body, expressions, constants, scratch);
    if let Some((then_reaches, else_reaches)) = arms {
        then_exits = then_exits.gated(then_reaches, &mut scratch.paths);
        else_exits = else_exits.gated(else_reaches, &mut scratch.paths);
    }
    then_exits.alternative(else_exits, &mut scratch.paths)
}

/// Collects exits from statement bodies owned by expressions directly on this statement.
///
/// WHAT: walks each immediate expression root iteratively and unions the exits of value-producing
/// `if`, `match`, lexical-scope and catch bodies.
/// WHY: a declaration, assignment or catch statement can hide a `return` or an escaping loop
/// exit inside a value block. The statement itself still has a producing or success path, so
/// only the non-fallthrough facts are folded in. Expression depth uses the shared worklist rather
/// than the call stack.
fn nested_expression_exits<Paths: ControlFlowPaths>(
    statement: &AstNode,
    expressions: &ExpressionStore,
    constants: Option<&ConstValueStore>,
    scratch: &mut ControlFlowExitScratch<Paths>,
) -> ControlFlowExitSummary<Paths::Condition> {
    // A statement whose expressions own statement bodies always keeps its own fallthrough fact,
    // so a Never call inside those bodies cannot decide whether this sequence leaves. Only the
    // statement-position walk contributes divergence-proof dependencies.
    let proof_targets = scratch.never_call_targets.take();
    let mut nested = ControlFlowExitSummary::FALLS_THROUGH.lift::<Paths>();
    let base = scratch.pending_expressions.len();
    statement.visit_immediate_expression_ids(&mut |expression| {
        scratch.pending_expressions.push(expression);
    });

    while scratch.pending_expressions.len() > base {
        let Some(expression) = scratch.pending_expressions.pop() else {
            break;
        };
        let Ok(view) = expressions.view(expression) else {
            continue;
        };

        if let ExpressionOperationView::ValueBlock(block) = view.operation() {
            let exits = value_block_owned_exits(block, expressions, constants, scratch);
            let completes = scratch
                .paths
                .through(nested.can_fall_through, exits.can_fall_through);
            nested = nested.with_nested_expression_exits(exits, &mut scratch.paths);
            nested.can_fall_through = completes;
        } else {
            view.visit_children(|child| scratch.pending_expressions.push(child.id()));
        }
    }

    debug_assert_eq!(scratch.pending_expressions.len(), base);
    scratch.pending_expressions.truncate(base);
    scratch.never_call_targets = proof_targets;
    nested
}

fn value_block_owned_exits<Paths: ControlFlowPaths>(
    block: &ValueBlock,
    expressions: &ExpressionStore,
    constants: Option<&ConstValueStore>,
    scratch: &mut ControlFlowExitScratch<Paths>,
) -> ControlFlowExitSummary<Paths::Condition> {
    let mut exits = ControlFlowExitSummary::FALLS_THROUGH.lift::<Paths>();

    match block {
        ValueBlock::If(value_if) => {
            let arms = StaticIfSite::value(value_if).and_then(|site| scratch.paths.static_if(site));
            let chosen = if_owned_exits(
                &value_if.then_body,
                &value_if.else_body,
                arms,
                expressions,
                constants,
                scratch,
            );
            exits = exits.alternative(chosen, &mut scratch.paths);
            if arms.is_some() {
                // A receiver vanishes when its statically selected body leaves without a value.
                exits.can_fall_through = chosen.produces_value;
            }
        }

        ValueBlock::LexicalScope(scope) => {
            let body =
                analyze_control_flow_exits_in_scratch(&scope.body, expressions, constants, scratch);
            exits = exits.alternative(body, &mut scratch.paths);
        }

        ValueBlock::Match(value_match) => {
            for arm in &value_match.arms {
                let arm = analyze_control_flow_exits_in_scratch(
                    &arm.body,
                    expressions,
                    constants,
                    scratch,
                );
                exits = exits.alternative(arm, &mut scratch.paths);
            }
            if let Some(default) = &value_match.default {
                let default =
                    analyze_control_flow_exits_in_scratch(default, expressions, constants, scratch);
                exits = exits.alternative(default, &mut scratch.paths);
            }
        }

        ValueBlock::Catch(value_catch) => {
            if let FallibleHandling::Handler { body, .. } = &value_catch.handler {
                let handler = scratch
                    .paths
                    .catch_handler(expressions, value_catch.handled_value);
                if handler != Paths::IMPOSSIBLE {
                    let body = analyze_control_flow_exits_in_scratch(
                        body,
                        expressions,
                        constants,
                        scratch,
                    );
                    let routed_body = body.gated(handler, &mut scratch.paths);
                    exits = exits.alternative(routed_body, &mut scratch.paths);
                }
            }
        }
    }

    exits
}

fn match_exits<Paths: ControlFlowPaths>(
    arms: &[MatchArm],
    default_body: Option<&[AstNode]>,
    exhaustiveness: MatchExhaustiveness,
    expressions: &ExpressionStore,
    constants: Option<&ConstValueStore>,
    scratch: &mut ControlFlowExitScratch<Paths>,
) -> ControlFlowExitSummary<Paths::Condition> {
    let mut combined: Option<ControlFlowExitSummary<Paths::Condition>> = None;

    for arm in arms {
        if arm.guard.is_some_and(|guard| {
            folded_bool_condition(guard, expressions, constants) == Some(false)
        }) {
            continue;
        }
        let arm_exits =
            analyze_control_flow_exits_in_scratch(&arm.body, expressions, constants, scratch);
        combined = Some(match combined {
            Some(existing) => existing.alternative(arm_exits, &mut scratch.paths),
            None => arm_exits,
        });
    }

    match exhaustiveness {
        MatchExhaustiveness::HasDefault => {
            let Some(default_body) = default_body else {
                // A default-marked match without a default body has an uncharted path.
                return combined
                    .unwrap_or(ControlFlowExitSummary::FALLS_THROUGH.lift::<Paths>())
                    .alternative(
                        ControlFlowExitSummary::FALLS_THROUGH.lift::<Paths>(),
                        &mut scratch.paths,
                    );
            };
            let default_exits = analyze_control_flow_exits_in_scratch(
                default_body,
                expressions,
                constants,
                scratch,
            );
            combined
                .unwrap_or(default_exits)
                .alternative(default_exits, &mut scratch.paths)
        }

        // An exhaustive choice match is closed only when it has at least one arm. A match with
        // no arms cannot witness an exit, so it stays a fallthrough path.
        MatchExhaustiveness::ExhaustiveChoice => {
            combined.unwrap_or(ControlFlowExitSummary::FALLS_THROUGH.lift::<Paths>())
        }
    }
}

/// A conditional loop whose condition is a folded `true` and whose body has no reachable break
/// never reaches its post-loop continuation.
fn while_loop_exits<Paths: ControlFlowPaths>(
    condition: ExprId,
    body: &[AstNode],
    expressions: &ExpressionStore,
    constants: Option<&ConstValueStore>,
    scratch: &mut ControlFlowExitScratch<Paths>,
) -> ControlFlowExitSummary<Paths::Condition> {
    match folded_bool_condition(condition, expressions, constants) {
        // A folded-false loop never runs its body, so body exits are unreachable.
        Some(false) => ControlFlowExitSummary::FALLS_THROUGH.lift::<Paths>(),

        Some(true) => {
            // A folded-true loop with no reachable break never resumes after the loop, whatever
            // its body does, so a Never call inside the body is not part of the enclosing body's
            // divergence proof.
            let body_exits = scratch.without_never_call_targets(|scratch| {
                analyze_control_flow_exits_in_scratch(body, expressions, constants, scratch)
            });
            let mut summary = body_exits.with_loop_control_consumed(Paths::IMPOSSIBLE);

            // Body fallthrough and `continue` both start another iteration. The loop's own
            // condition never becomes false, so those paths diverge at this boundary.
            let repeats = scratch.paths.either(
                body_exits.can_fall_through,
                body_exits.continues_current_loop,
            );
            summary.diverges = scratch.paths.either(summary.diverges, repeats);

            // A reachable break targeting this loop makes the continuation reachable.
            summary.can_fall_through = body_exits.breaks_current_loop;
            summary.produces_value = Paths::IMPOSSIBLE;
            summary
        }

        None => {
            // A dynamic condition may be false on the first evaluation, so the loop body's
            // exits are possible but cannot prove all-path non-fallthrough. A Never call in the
            // body is likewise not needed for the enclosing body's divergence proof.
            let body_exits = scratch.without_never_call_targets(|scratch| {
                analyze_control_flow_exits_in_scratch(body, expressions, constants, scratch)
            });
            let mut summary = body_exits.with_loop_control_consumed(Paths::IMPOSSIBLE);
            summary.can_fall_through = Paths::POSSIBLE;
            summary.produces_value = Paths::IMPOSSIBLE;
            summary
        }
    }
}

/// Range and collection loops may run zero times, so they always keep a fallthrough path while
/// still reporting the inner caller returns and divergence that can happen during an iteration.
fn finite_loop_exits<Paths: ControlFlowPaths>(
    body: &[AstNode],
    expressions: &ExpressionStore,
    constants: Option<&ConstValueStore>,
    scratch: &mut ControlFlowExitScratch<Paths>,
) -> ControlFlowExitSummary<Paths::Condition> {
    // A finite loop can run zero times, so its body never decides whether the enclosing function
    // diverges; a Never call inside it is not part of that proof.
    let body_exits = scratch.without_never_call_targets(|scratch| {
        analyze_control_flow_exits_in_scratch(body, expressions, constants, scratch)
    });
    let mut summary = body_exits.with_loop_control_consumed(Paths::IMPOSSIBLE);
    summary.can_fall_through = Paths::POSSIBLE;
    summary.produces_value = Paths::IMPOSSIBLE;
    summary
}

/// Reads a condition's folded `Bool` value.
///
/// `None` constants describe a provisional projection with no store yet, so the condition stays
/// dynamic.
pub(crate) fn folded_bool_condition(
    condition: ExprId,
    expressions: &ExpressionStore,
    constants: Option<&ConstValueStore>,
) -> Option<bool> {
    let view = expressions.view(condition).ok()?;
    constants?.folded_bool_value(view)
}

#[cfg(test)]
#[path = "tests/control_flow_exits_tests.rs"]
mod control_flow_exits_tests;
