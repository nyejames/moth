//! Function and CFG emission helpers for the JavaScript backend.
//!
//! This module recognises acyclic branch regions and emits their shared continuation once.
//! Cyclic or unsupported control flow retains the dispatcher fallback.

use crate::backends::js::JsEmitter;
use crate::backends::js::js_statement::PreparedInvoke;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, compiler_errors::InfrastructureFailure,
};
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::ids::{BlockId, HirValueId};
use crate::compiler_frontend::hir::patterns::{HirMatchArm, HirPattern};
use crate::compiler_frontend::hir::terminators::{HirJumpArgument, HirTerminator};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ControlFlowStrategy {
    Structured,
    Dispatcher,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BranchTermination {
    Jump(BlockId),
    Terminated,
}

impl<'hir> JsEmitter<'hir> {
    pub(super) fn emit_function(
        &mut self,
        function: &'hir HirFunction,
        declaration_blocks: &[BlockId],
        live_blocks: &[BlockId],
        strategy: ControlFlowStrategy,
    ) -> Result<(), InfrastructureFailure> {
        let function_name = self.function_name(function.id)?.to_owned();

        let mut parameters = Vec::with_capacity(function.params.len());
        for parameter_local in &function.params {
            parameters.push(self.local_name(*parameter_local)?.to_owned());
        }

        self.emit_line(&format!(
            "function {}({}) {{",
            function_name,
            parameters.join(", ")
        ));

        self.indent += 1;

        self.emit_function_local_declarations(function, declaration_blocks)?;
        self.emit_parameter_binding_setup(function)?;

        self.current_function = Some(function);
        let emit_body_result = match strategy {
            ControlFlowStrategy::Structured => self.emit_structured_function_body(function),
            ControlFlowStrategy::Dispatcher => {
                self.emit_dispatcher_for_function(function, live_blocks)
            }
        };
        self.current_function = None;
        self.text_storage = Default::default();
        emit_body_result?;

        self.indent -= 1;
        self.emit_line("}");

        Ok(())
    }

    /// Reserve one `let` per non-parameter local declared by the function's CFG blocks.
    ///
    /// WHAT: `declaration_blocks` is the unpruned reachable set, so a local declared in a block
    ///       whose only incoming edge is a pruned Invoke failure edge still gets its name.
    /// WHY: HIR validation only checks same-function ownership, so a pruned block's declaration
    ///      can be the only one for a slot that live success emission writes. An unused `let` is
    ///      harmless; a missing one is a runtime `ReferenceError`.
    fn emit_function_local_declarations(
        &mut self,
        function: &HirFunction,
        declaration_blocks: &[BlockId],
    ) -> Result<(), InfrastructureFailure> {
        let parameter_set = function.params.iter().copied().collect::<HashSet<_>>();
        let mut local_ids = Vec::new();

        for block_id in declaration_blocks {
            let block = self.block_by_id(*block_id)?;
            for local in &block.locals {
                if !parameter_set.contains(&local.id) {
                    local_ids.push(local.id);
                }
            }
        }

        local_ids.sort_by_key(|local_id| local_id.0);
        local_ids.dedup_by_key(|local_id| local_id.0);

        for local_id in local_ids {
            let local_name = self.local_name(local_id)?;
            // Definitions and edge transfers establish wrappers when they execute. A function
            // declaration reserves the JS name without creating an unused binding occurrence.
            self.emit_line(&format!("let {local_name};"));
        }

        if !declaration_blocks.is_empty() || !function.params.is_empty() {
            self.emit_line("");
        }

        Ok(())
    }

    pub(crate) fn function_is_fallible(&self, function: &HirFunction) -> bool {
        function
            .return_contract
            .ordinary()
            .is_some_and(|returns| returns.is_fallible())
    }

    fn emit_parameter_binding_setup(
        &mut self,
        function: &HirFunction,
    ) -> Result<(), InfrastructureFailure> {
        for parameter_local in &function.params {
            let parameter_name = self.local_name(*parameter_local)?;
            let setup = self.text_parameter_binding(*parameter_local);
            self.emit_line(&format!("{parameter_name} = {setup}({parameter_name});"));
        }

        if !function.params.is_empty() {
            self.emit_line("");
        }

        Ok(())
    }

    pub(super) fn choose_control_flow_strategy(
        &self,
        function: &HirFunction,
    ) -> Result<ControlFlowStrategy, InfrastructureFailure> {
        if self.has_cfg_cycle(function.entry)? {
            return Ok(ControlFlowStrategy::Dispatcher);
        }

        // Follow lexical regions from entry through their joins, not every CFG block independently.
        // One ownership set catches shared bodies even across separate continuation regions and
        // visits each nested branch once instead of repeatedly inspecting success-chain suffixes.
        let mut owned_blocks = HashSet::new();
        let mut cursor = function.entry;
        loop {
            let block = self.block_by_id(cursor)?;
            let termination = match &block.terminator {
                HirTerminator::Match { arms, .. } => {
                    if !owned_blocks.insert(cursor) {
                        return Ok(ControlFlowStrategy::Dispatcher);
                    }
                    self.inspect_match_termination(arms, &mut owned_blocks)
                }

                _ => self.inspect_branch_termination(cursor, &mut owned_blocks),
            };
            match termination {
                Ok(BranchTermination::Jump(target)) => cursor = target,
                Ok(BranchTermination::Terminated) => return Ok(ControlFlowStrategy::Structured),
                Err(_) => return Ok(ControlFlowStrategy::Dispatcher),
            }
        }
    }

    pub(crate) fn emit_jump_argument_transfer(
        &mut self,
        args: &[HirJumpArgument],
    ) -> Result<(), InfrastructureFailure> {
        if args.is_empty() {
            return Ok(());
        }

        let mut captured_values = Vec::with_capacity(args.len());
        for argument in args {
            // Jump producers stage identity at the earlier definition. Their edge only consumes
            // that staged value, so a fresh compact string needs no new retained cell here.
            let captured_name = self.next_temp_identifier("__jump_arg");
            let source = self.local_name(argument.source)?;
            self.emit_line(&format!(
                "const {captured_name} = __moth_read_storage({source});"
            ));
            captured_values.push(captured_name);
        }

        for (argument, captured_name) in args.iter().zip(captured_values) {
            self.emit_value_destination(
                crate::compiler_frontend::hir::statements::HirLocalDestination::Define(
                    argument.destination,
                ),
                &captured_name,
            )?;
        }

        Ok(())
    }

    fn has_cfg_cycle(&self, entry_block: BlockId) -> Result<bool, InfrastructureFailure> {
        fn dfs(
            emitter: &JsEmitter<'_>,
            block_id: BlockId,
            visiting: &mut HashSet<BlockId>,
            visited: &mut HashSet<BlockId>,
        ) -> Result<bool, InfrastructureFailure> {
            if visiting.contains(&block_id) {
                return Ok(true);
            }

            if visited.contains(&block_id) {
                return Ok(false);
            }

            visiting.insert(block_id);

            let block = emitter.block_by_id(block_id)?;
            let mut cycle = false;
            emitter.for_each_live_terminator_target(&block.terminator, |successor| {
                if cycle {
                    return Ok(());
                }
                cycle = dfs(emitter, successor, visiting, visited)?;
                Ok(())
            })?;
            if cycle {
                return Ok(true);
            }

            visiting.remove(&block_id);
            visited.insert(block_id);

            Ok(false)
        }

        dfs(self, entry_block, &mut HashSet::new(), &mut HashSet::new())
    }

    fn emit_structured_function_body(
        &mut self,
        function: &HirFunction,
    ) -> Result<(), InfrastructureFailure> {
        let mut emitted_blocks = HashSet::new();
        self.emit_structured_block(function.entry, &mut emitted_blocks)
    }

    fn emit_structured_block(
        &mut self,
        block_id: BlockId,
        emitted_blocks: &mut HashSet<BlockId>,
    ) -> Result<(), InfrastructureFailure> {
        if emitted_blocks.contains(&block_id) {
            return Ok(());
        }

        emitted_blocks.insert(block_id);

        let block = self.block_by_id(block_id)?;
        self.emit_block_statements(block)?;

        match &block.terminator {
            HirTerminator::Jump { target, args } => {
                self.emit_jump_argument_transfer(args)?;
                self.emit_structured_block(*target, emitted_blocks)
            }

            HirTerminator::If {
                condition,
                then_block,
                else_block,
            } => self.emit_structured_if(*condition, *then_block, *else_block, emitted_blocks),

            HirTerminator::Invoke { .. } => {
                self.emit_structured_invoke(&block.terminator, None, emitted_blocks)?;
                Ok(())
            }

            HirTerminator::Match { scrutinee, arms } => {
                self.emit_structured_match(*scrutinee, arms, emitted_blocks)
            }

            HirTerminator::Return(expressions) => self.emit_return_terminator(*expressions),
            HirTerminator::ReturnError(expression) => {
                self.emit_error_return_terminator(*expression)
            }
            // Unreachable: `validate_blocks` rejects `Uninitialized` blocks before lowering.
            HirTerminator::Uninitialized => crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "JavaScript backend: structured lowering encountered Uninitialized terminator"
            ),
            HirTerminator::RuntimeFailure { message, .. } => {
                self.emit_runtime_failure_terminator(message);
                Ok(())
            }
            HirTerminator::AssertFailure {
                message,
                message_evaluation,
            } => self.emit_assert_failure_terminator(*message, *message_evaluation),

            HirTerminator::NeverCall { target, args } => {
                self.emit_never_call_terminator(target, *args)?;
                Ok(())
            }

            HirTerminator::Break { .. } | HirTerminator::Continue { .. } => {
                Err(InfrastructureFailure::internal(
                    CompilerStage::BackendLowering,
                    "JavaScript backend: structured lowering does not support Break/Continue terminators",
                ))
            }
        }
    }

    fn emit_structured_if(
        &mut self,
        condition: HirValueId,
        then_block: BlockId,
        else_block: BlockId,
        emitted_blocks: &mut HashSet<BlockId>,
    ) -> Result<(), InfrastructureFailure> {
        let mut branch_blocks = HashSet::new();
        let then_termination = self.inspect_branch_termination(then_block, &mut branch_blocks)?;
        let else_termination = self.inspect_branch_termination(else_block, &mut branch_blocks)?;
        let merge_target = Self::resolve_branch_merge_target(then_termination, else_termination)?;

        let condition = self.lower_expr(condition)?;

        self.emit_line(&format!("if ({condition}) {{"));
        self.indent += 1;
        self.emit_branch_block(then_block, merge_target, emitted_blocks)?;
        self.indent -= 1;

        self.emit_line("} else {");
        self.indent += 1;
        self.emit_branch_block(else_block, merge_target, emitted_blocks)?;
        self.indent -= 1;
        self.emit_line("}");

        if let Some(merge_target) = merge_target {
            self.emit_structured_block(merge_target, emitted_blocks)?;
        }

        Ok(())
    }

    fn emit_structured_invoke(
        &mut self,
        terminator: &HirTerminator,
        expected_merge_target: Option<BlockId>,
        emitted_blocks: &mut HashSet<BlockId>,
    ) -> Result<BranchTermination, InfrastructureFailure> {
        let HirTerminator::Invoke {
            id,
            operation,
            success: success_block,
            success_results,
            failure: error_block,
            error_result,
            ..
        } = terminator
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::BackendLowering,
                "JavaScript backend: expected Invoke",
            ));
        };
        let success_block = *success_block;
        let error_block = *error_block;
        let prepared = self.prepare_invoke(*id, operation, success_results, *error_result)?;
        let PreparedInvoke::Captured { value: captured } = prepared else {
            // A scalar numeric or proven-narrowing Invoke always takes its success edge and
            // `prepare_invoke` has already stored its value. An enclosing branch still owns the
            // join, so continue along that branch line until the join. Otherwise the
            // continuation is the rest of the function and is emitted whole. Skipping
            // `inspect_branch_termination` here also keeps a chain of scalar Invokes linear
            // instead of re-inspecting the same suffix per Invoke.
            if expected_merge_target.is_some() {
                return self.emit_branch_block(
                    success_block,
                    expected_merge_target,
                    emitted_blocks,
                );
            }
            self.emit_structured_block(success_block, emitted_blocks)?;
            return Ok(BranchTermination::Terminated);
        };

        let mut branch_blocks = HashSet::new();
        let success_termination =
            self.inspect_branch_termination(success_block, &mut branch_blocks)?;
        let error_termination = self.inspect_branch_termination(error_block, &mut branch_blocks)?;
        let merge_target =
            Self::resolve_branch_merge_target(success_termination, error_termination)?;
        if expected_merge_target.is_some()
            && merge_target != expected_merge_target
            && merge_target.is_some()
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::BackendLowering,
                "JavaScript backend: Invoke unexpected merge",
            ));
        }

        self.emit_line(&format!("if ({captured}.tag === \"ok\") {{"));
        self.indent += 1;
        self.emit_invoke_success_transfer(&captured, success_results)?;
        self.emit_branch_block(success_block, merge_target, emitted_blocks)?;
        self.indent -= 1;

        self.emit_line("} else {");
        self.indent += 1;
        self.emit_invoke_error_transfer(&captured, *error_result)?;
        self.emit_branch_block(error_block, merge_target, emitted_blocks)?;
        self.indent -= 1;
        self.emit_line("}");

        if expected_merge_target.is_none()
            && let Some(merge_target) = merge_target
        {
            self.emit_structured_block(merge_target, emitted_blocks)?;
        }
        Ok(merge_target.map_or(BranchTermination::Terminated, BranchTermination::Jump))
    }

    fn emit_structured_match(
        &mut self,
        scrutinee: HirValueId,
        arms: &[HirMatchArm],
        emitted_blocks: &mut HashSet<BlockId>,
    ) -> Result<(), InfrastructureFailure> {
        let merge_target = self.resolve_match_merge_target(arms)?;
        self.emit_match_branches(scrutinee, arms, merge_target, emitted_blocks)?;
        if let Some(merge_target) = merge_target {
            self.emit_structured_block(merge_target, emitted_blocks)?;
        }
        Ok(())
    }

    fn emit_match_branches(
        &mut self,
        scrutinee: HirValueId,
        arms: &[HirMatchArm],
        merge_target: Option<BlockId>,
        emitted_blocks: &mut HashSet<BlockId>,
    ) -> Result<(), InfrastructureFailure> {
        let scrutinee_type = self.hir.expressions.expression(scrutinee).ty;
        let scrutinee = self.lower_expr(scrutinee)?;
        let scrutinee_temp = self.next_temp_identifier("__match_value");
        let synthetic_merge_wildcard = merge_target.and_then(|target| {
            arms.iter()
                .position(|arm| matches!(arm.pattern, HirPattern::Wildcard) && arm.body == target)
        });

        self.emit_line(&format!("const {scrutinee_temp} = {scrutinee};"));

        let mut emitted_arm_count = 0usize;
        for (index, arm) in arms.iter().enumerate() {
            if synthetic_merge_wildcard == Some(index) {
                continue;
            }

            let mut condition =
                self.lower_match_arm_condition(&scrutinee_temp, scrutinee_type, arm)?;
            let mut body = arm.body;
            if let Some((guard, guarded_body)) = self.simple_match_guard(arms, index)? {
                emitted_blocks.insert(body);
                condition = format!("({condition}) && ({})", self.lower_expr(guard)?);
                body = guarded_body;
            }

            if emitted_arm_count == 0 {
                self.emit_line(&format!("if ({condition}) {{"));
            } else {
                self.emit_line(&format!("else if ({condition}) {{"));
            }

            self.indent += 1;
            self.emit_branch_block(body, merge_target, emitted_blocks)?;
            self.indent -= 1;
            self.emit_line("}");
            emitted_arm_count += 1;
        }

        Ok(())
    }

    fn emit_branch_block(
        &mut self,
        block_id: BlockId,
        expected_merge_target: Option<BlockId>,
        emitted_blocks: &mut HashSet<BlockId>,
    ) -> Result<BranchTermination, InfrastructureFailure> {
        if expected_merge_target == Some(block_id) {
            return Ok(BranchTermination::Jump(block_id));
        }

        if emitted_blocks.contains(&block_id) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::BackendLowering,
                "JavaScript backend: branch block was emitted more than once during structured lowering",
            ));
        }

        emitted_blocks.insert(block_id);

        let block = self.block_by_id(block_id)?;
        self.emit_block_statements(block)?;

        match &block.terminator {
            HirTerminator::Jump { target, args } => {
                if expected_merge_target == Some(*target) {
                    self.emit_jump_argument_transfer(args)?;
                    Ok(BranchTermination::Jump(*target))
                } else {
                    Err(InfrastructureFailure::internal(
                        CompilerStage::BackendLowering,
                        "JavaScript backend: structured branch jumped to unexpected target",
                    ))
                }
            }

            HirTerminator::If {
                condition,
                then_block,
                else_block,
            } => {
                let condition = self.lower_expr(*condition)?;
                self.emit_nested_branch(
                    &condition,
                    *then_block,
                    *else_block,
                    expected_merge_target,
                    emitted_blocks,
                )
            }

            HirTerminator::Invoke { .. } => self.emit_structured_invoke(
                &block.terminator,
                expected_merge_target,
                emitted_blocks,
            ),

            HirTerminator::Match { scrutinee, arms } => {
                self.emit_match_branches(*scrutinee, arms, expected_merge_target, emitted_blocks)?;
                Ok(expected_merge_target
                    .map_or(BranchTermination::Terminated, BranchTermination::Jump))
            }

            HirTerminator::Return(expression) => {
                self.emit_return_terminator(*expression)?;
                Ok(BranchTermination::Terminated)
            }

            HirTerminator::ReturnError(expression) => {
                self.emit_error_return_terminator(*expression)?;
                Ok(BranchTermination::Terminated)
            }

            HirTerminator::AssertFailure {
                message,
                message_evaluation,
            } => {
                self.emit_assert_failure_terminator(*message, *message_evaluation)?;
                Ok(BranchTermination::Terminated)
            }

            HirTerminator::RuntimeFailure { message, .. } => {
                self.emit_runtime_failure_terminator(message);
                Ok(BranchTermination::Terminated)
            }

            HirTerminator::NeverCall { target, args } => {
                self.emit_never_call_terminator(target, *args)?;
                Ok(BranchTermination::Terminated)
            }

            _ => Err(InfrastructureFailure::internal(
                CompilerStage::BackendLowering,
                "JavaScript backend: structured lowering encountered unsupported branch terminator",
            )),
        }
    }

    /// Keep nested edges inside their selected arm, leaving the shared join to its outer owner.
    fn emit_nested_branch(
        &mut self,
        condition: &str,
        then_block: BlockId,
        else_block: BlockId,
        expected_merge_target: Option<BlockId>,
        emitted_blocks: &mut HashSet<BlockId>,
    ) -> Result<BranchTermination, InfrastructureFailure> {
        self.emit_line(&format!("if ({condition}) {{"));
        self.indent += 1;
        let then_termination =
            self.emit_branch_block(then_block, expected_merge_target, emitted_blocks)?;
        self.indent -= 1;

        self.emit_line("} else {");
        self.indent += 1;
        let else_termination =
            self.emit_branch_block(else_block, expected_merge_target, emitted_blocks)?;
        self.indent -= 1;
        self.emit_line("}");

        Ok(
            Self::resolve_branch_merge_target(then_termination, else_termination)?
                .map_or(BranchTermination::Terminated, BranchTermination::Jump),
        )
    }

    fn inspect_branch_termination(
        &self,
        block_id: BlockId,
        branch_blocks: &mut HashSet<BlockId>,
    ) -> Result<BranchTermination, InfrastructureFailure> {
        // Branch bodies need one lexical owner. A shared exit is safe only when represented
        // by a jump target, which the enclosing conditional emits after its arms.
        if !branch_blocks.insert(block_id) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::BackendLowering,
                "JavaScript backend: structured branches share a non-merge block",
            ));
        }

        let block = self.block_by_id(block_id)?;

        match &block.terminator {
            HirTerminator::Jump { target, .. } => Ok(BranchTermination::Jump(*target)),

            HirTerminator::If {
                then_block,
                else_block,
                ..
            } => self.inspect_branch_pair(*then_block, *else_block, branch_blocks),

            HirTerminator::Match { arms, .. } => {
                self.inspect_match_termination(arms, branch_blocks)
            }

            HirTerminator::Invoke {
                id,
                operation,
                success,
                failure,
                ..
            } => {
                // A scalar numeric or proven-narrowing Invoke always takes its success edge, so
                // its handler is not a live branch body. The liveness owner decides that.
                if self.invoke_failure_edge_is_live(*id, operation)? {
                    self.inspect_branch_pair(*success, *failure, branch_blocks)
                } else {
                    self.inspect_branch_termination(*success, branch_blocks)
                }
            }

            HirTerminator::Return(_)
            | HirTerminator::ReturnError(_)
            | HirTerminator::RuntimeFailure { .. }
            | HirTerminator::NeverCall { .. }
            | HirTerminator::AssertFailure { .. } => Ok(BranchTermination::Terminated),

            // Unreachable: `validate_blocks` rejects `Uninitialized` blocks before lowering.
            HirTerminator::Uninitialized => crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "JavaScript backend: branch inspection encountered Uninitialized terminator"
            ),

            _ => Err(InfrastructureFailure::internal(
                CompilerStage::BackendLowering,
                "JavaScript backend: branch terminator is unsupported for structured lowering",
            )),
        }
    }

    /// Resolve the join shared by both arms of one live branch.
    ///
    /// WHAT: inspects both arm bodies in the caller's ownership set, then reduces their
    ///       terminations to the merge target the enclosing conditional emits after its arms.
    /// WHY: `If` and a live-failure `Invoke` resolve their join identically, so one helper keeps
    ///      the two terminator arms from drifting apart.
    fn inspect_branch_pair(
        &self,
        then_block: BlockId,
        else_block: BlockId,
        branch_blocks: &mut HashSet<BlockId>,
    ) -> Result<BranchTermination, InfrastructureFailure> {
        let then_termination = self.inspect_branch_termination(then_block, branch_blocks)?;
        let else_termination = self.inspect_branch_termination(else_block, branch_blocks)?;
        Ok(
            Self::resolve_branch_merge_target(then_termination, else_termination)?
                .map_or(BranchTermination::Terminated, BranchTermination::Jump),
        )
    }

    fn resolve_branch_merge_target(
        then_termination: BranchTermination,
        else_termination: BranchTermination,
    ) -> Result<Option<BlockId>, InfrastructureFailure> {
        match (then_termination, else_termination) {
            (BranchTermination::Jump(then_target), BranchTermination::Jump(else_target)) => {
                if then_target == else_target {
                    Ok(Some(then_target))
                } else {
                    Err(InfrastructureFailure::internal(
                        CompilerStage::BackendLowering,
                        "JavaScript backend: structured if-branches jump to different merge targets",
                    ))
                }
            }

            (BranchTermination::Jump(target), BranchTermination::Terminated)
            | (BranchTermination::Terminated, BranchTermination::Jump(target)) => Ok(Some(target)),

            (BranchTermination::Terminated, BranchTermination::Terminated) => Ok(None),
        }
    }

    fn resolve_match_merge_target(
        &self,
        arms: &[HirMatchArm],
    ) -> Result<Option<BlockId>, InfrastructureFailure> {
        Ok(
            match self.inspect_match_termination(arms, &mut HashSet::new())? {
                BranchTermination::Jump(target) => Some(target),
                BranchTermination::Terminated => None,
            },
        )
    }

    fn inspect_match_termination(
        &self,
        arms: &[HirMatchArm],
        owned_blocks: &mut HashSet<BlockId>,
    ) -> Result<BranchTermination, InfrastructureFailure> {
        if arms.is_empty() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::BackendLowering,
                "JavaScript backend: structured match has no arms",
            ));
        }

        // A synthetic wildcard points directly at the continuation. Inspect the other arms
        // first so this block remains owned by the post-match region, regardless of arm order.
        let wildcard = arms
            .iter()
            .position(|arm| matches!(arm.pattern, HirPattern::Wildcard));
        let mut termination = BranchTermination::Terminated;
        for (index, arm) in arms.iter().enumerate() {
            if !matches!(
                arm.pattern,
                HirPattern::Literal(_)
                    | HirPattern::OptionNone
                    | HirPattern::OptionValue { .. }
                    | HirPattern::OptionRelational { .. }
                    | HirPattern::OptionPresent
                    | HirPattern::Wildcard
                    | HirPattern::ChoiceVariant { .. }
            ) {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::BackendLowering,
                    "JavaScript backend: match pattern is unsupported for structured lowering",
                ));
            }
            if Some(index) == wildcard {
                continue;
            }

            let body = if let Some((_, guarded_body)) = self.simple_match_guard(arms, index)? {
                if !owned_blocks.insert(arm.body) {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::BackendLowering,
                        "JavaScript backend: structured branches share a guard block",
                    ));
                }
                guarded_body
            } else {
                arm.body
            };
            let arm_termination = self.inspect_branch_termination(body, owned_blocks)?;
            termination = Self::resolve_branch_merge_target(termination, arm_termination)?
                .map_or(BranchTermination::Terminated, BranchTermination::Jump);
        }

        if let Some(index) = wildcard {
            let arm = &arms[index];
            if termination != BranchTermination::Jump(arm.body) {
                let arm_termination = self.inspect_branch_termination(arm.body, owned_blocks)?;
                termination = Self::resolve_branch_merge_target(termination, arm_termination)?
                    .map_or(BranchTermination::Terminated, BranchTermination::Jump);
            }
        }

        Ok(termination)
    }

    /// A statement-free guard can share the pattern's short-circuit condition. Guard work that
    /// requires statements or additional CFG retains the general dispatcher fallback.
    fn simple_match_guard(
        &self,
        arms: &[HirMatchArm],
        index: usize,
    ) -> Result<Option<(HirValueId, BlockId)>, InfrastructureFailure> {
        if arms.len() != 2 || index != 0 || !matches!(arms[1].pattern, HirPattern::Wildcard) {
            return Ok(None);
        }
        let guard = self.block_by_id(arms[0].body)?;
        if !guard.statements.is_empty() {
            return Ok(None);
        }
        match &guard.terminator {
            HirTerminator::If {
                condition,
                then_block,
                else_block,
            } if *else_block == arms[1].body => Ok(Some((*condition, *then_block))),
            _ => Ok(None),
        }
    }
}
