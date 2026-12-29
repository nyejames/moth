//! Metadata passes for HIR module construction.
//!
//! WHAT: fills non-CFG module metadata after declarations and constants have
//! been prepared.
//! WHY: function origins are executable HIR metadata consumed by builders and later validation.
//! Resolved documentation fragments are non-HIR compiler metadata extracted into the lowering
//! metadata result boundary, not stored on `HirModule`.

use crate::compiler_frontend::ast::Ast;
use crate::compiler_frontend::ast::ast_nodes::{AstFunctionIdentity, NodeKind};
use crate::compiler_frontend::ast::expressions::expression_store::ExpressionView;
use crate::compiler_frontend::ast::expressions::failure_classification::{
    ConditionedFailureContributor, PredicateNode,
};
use crate::compiler_frontend::ast::expressions::failure_facts::ImplicitFailureSource;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expression_store::HirConstructionFailure;
use crate::compiler_frontend::hir::failure_facts::{
    HirBuiltinFailureBoundary, HirBuiltinFailureContributor, HirBuiltinFailureSource,
    HirConstraintBoundary, HirConstraintEvidence, HirDeferredCustomCatchCheck,
    HirFastUseProvenance, HirFastUseWitness, HirFunctionFailureFacts, HirSelectedCallSiteLedger,
};
use crate::compiler_frontend::hir::functions::{HirFunctionOrigin, HirStableFunctionOrigin};
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId};
use crate::compiler_frontend::hir::numeric::NumericFailureMode;
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use crate::compiler_frontend::hir::utils::{collect_reachable_blocks, for_each_terminator_target};
use crate::compiler_frontend::module_metadata::ModuleDocFragment;
use crate::compiler_frontend::source::{SourceSpan, SpanResolutionSources};
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use rustc_hash::{FxHashMap, FxHashSet};
use std::convert::Infallible;

impl<'a> HirBuilder<'a> {
    /// Record this expression's synthetic-interface provenance in its owning HIR block.
    ///
    /// WHAT: retains a transient block projection so post-convergence catch pruning can remove
    ///       inactive handler provenance before link facts are published.
    /// WHY: expression lowering already visits every provenance-bearing AST value; this avoids
    ///      introducing another AST walk or storing provenance on every HIR expression.
    pub(crate) fn accumulate_function_provenance(&mut self, expression: ExpressionView<'_>) {
        let Some(occurrence) = expression.occurrence_facts() else {
            return;
        };
        self.accumulate_block_provenance(&occurrence.provenance);
    }

    pub(crate) fn accumulate_block_provenance(
        &mut self,
        provenance: &SyntheticInterfaceProvenance,
    ) {
        if provenance.is_empty() {
            return;
        }
        let Some(function_id) = self.current_function else {
            return;
        };
        let block_provenance = self
            .module
            .function_provenance_by_block
            .entry((function_id, self.current_block))
            .or_default();
        if !provenance.is_subset_of(block_provenance) {
            block_provenance.merge(provenance);
        }
    }

    pub(super) fn assign_function_origins(&mut self) -> Result<(), InfrastructureFailure> {
        // WHAT: classify every lowered function and retain stable origins for direct public
        // functions and receiver methods.
        // WHY: downstream public-interface finalization needs an explicit semantic join while
        // backend-facing origin tags remain unchanged for private functions and entry start.
        self.module.function_origins.clear();
        self.module.function_ids_by_origin.clear();
        self.module.function_ids_by_private_origin.clear();

        for function in &self.module.functions {
            self.module
                .function_origins
                .insert(function.id, HirFunctionOrigin::Normal);

            if Some(function.id) == self.module.start_function {
                continue;
            }

            let function_path = self
                .side_table
                .function_name_path(function.id)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(CompilerStage::HirConstruction, format!(
                        "HIR function-origin lowering is missing the declaration path for local function {:?}",
                        function.id
                    ))
                })?;

            let Some(origin) = self
                .function_origin_lookup
                .consume_origin_for(&function_path)
            else {
                continue;
            };

            match origin {
                HirStableFunctionOrigin::Public(origin) => {
                    let facts = self
                        .module
                        .function_failure_facts
                        .get_mut(&function.id)
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::HirConstruction,
                                "HIR function-origin lowering is missing projected failure facts",
                            )
                        })?;
                    if facts.boundary == HirBuiltinFailureBoundary::InferPrivate {
                        facts.boundary = HirBuiltinFailureBoundary::ExportedNoSlot;
                    }
                    if self.module.function_ids_by_origin.contains_key(&origin) {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::HirConstruction,
                            format!(
                                "HIR function-origin lowering received duplicate stable origin {:?}",
                                origin
                            ),
                        ));
                    }
                    self.module
                        .function_ids_by_origin
                        .insert(origin, function.id);
                }
                HirStableFunctionOrigin::ModulePrivate(origin) => {
                    if self
                        .module
                        .function_ids_by_private_origin
                        .contains_key(&origin)
                    {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::HirConstruction,
                            format!(
                                "HIR function-origin lowering received duplicate private origin {:?}",
                                origin
                            ),
                        ));
                    }
                    self.module
                        .function_ids_by_private_origin
                        .insert(origin, function.id);
                }
            }
        }

        // Reject any concrete origin seed that no lowered function consumed. An unmatched seed
        // means a public callable declaration did not lower to local HIR, which is an internal
        // invariant failure rather than a silent deferral to public-interface finalization.
        self.function_origin_lookup.validate_all_seeds_consumed()?;

        for closure in self.formed_closures.values() {
            self.module
                .function_origins
                .insert(closure.function, closure.origin());
        }
        if let Some(start_function) = self.module.start_function {
            self.module
                .function_origins
                .insert(start_function, HirFunctionOrigin::EntryStart);
        }

        Ok(())
    }

    /// Project AST failure facts and constraint evidence onto HIR functions.
    ///
    /// WHAT: reads the authored-order contributors, deferred catches and assertion-message calls
    ///       finalization retained on the AST, then freezes the same function's constraint evidence.
    /// WHY: the AST classifier is the single owner of failure decisions; this pass only resolves
    ///      its facts onto HIR call targets instead of reclassifying the frozen AST.
    pub(super) fn project_function_failure_facts(
        &mut self,
        ast: &Ast,
        span_sources: SpanResolutionSources<'_>,
    ) -> Result<(), HirConstructionFailure> {
        let mut constraint_evidence = self.project_constraint_evidence(ast, &span_sources)?;
        let builtin_error_type =
            self.type_environment
                .type_id_for_canonical_identity(&CanonicalTypeIdentity::Builtin(
                    CanonicalBuiltinType::Error,
                ));

        let mut call_targets = FxHashMap::default();
        for node in &ast.nodes {
            let signature = match &node.kind {
                NodeKind::Function(_, signature, _) | NodeKind::EntryStart(signature, _) => {
                    signature
                }
                _ => continue,
            };
            let Some(identity) = node.function_identity() else {
                continue;
            };
            // A closure in discarded code was never formed, so it has no function to describe.
            if let AstFunctionIdentity::Authored(path) = identity
                && ast.closures.contains(&path)
                && !self.formed_closures.contains_key(&path)
            {
                continue;
            }
            let function_id = match identity {
                AstFunctionIdentity::Authored(path) => self.resolve_function_id_or_error(&path)?,
                AstFunctionIdentity::Entry => self.module.start_function.ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::HirConstruction,
                        "completed AST has an entry body but HIR allocated no entry function",
                    )
                })?,
            };
            let boundary = if signature.return_contract.is_never() {
                // A `-> !` body has no error channel. Implicit built-in failure that can escape
                // the body is a closed-boundary diagnostic, not a private lane.
                HirBuiltinFailureBoundary::Never
            } else {
                match signature
                    .return_contract
                    .ordinary()
                    .and_then(|returns| returns.error())
                {
                    Some(error_type) if Some(error_type) == builtin_error_type => {
                        HirBuiltinFailureBoundary::BuiltinErrorSlot
                    }
                    Some(error_type) => HirBuiltinFailureBoundary::CustomErrorSlot(error_type),
                    None if matches!(identity, AstFunctionIdentity::Authored(path) if ast.exported_callable_paths.contains(&path)) => {
                        HirBuiltinFailureBoundary::ExportedNoSlot
                    }
                    None => HirBuiltinFailureBoundary::InferPrivate,
                }
            };
            let pending = ast.function_failure_facts.get(&identity).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::HirConstruction,
                    "completed function has no AST failure facts",
                )
            })?;
            let constraint = constraint_evidence.remove(&function_id).unwrap_or_default();
            let mut predicates = Vec::with_capacity(pending.predicates.len());
            for predicate in &pending.predicates {
                predicates.push(match predicate {
                    PredicateNode::Call { target, span } => PredicateNode::Call {
                        target: self.failure_call_target(*target, &mut call_targets)?,
                        span: *span,
                    },
                    PredicateNode::Either(left, right) => PredicateNode::Either(*left, *right),
                    PredicateNode::Through(left, right) => PredicateNode::Through(*left, *right),
                    PredicateNode::StaticArm { .. } => {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::HirConstruction,
                            "selected function has a static failure choice",
                        )
                        .into());
                    }
                });
            }
            let contributors =
                self.project_failure_contributors(&pending.contributors, &mut call_targets)?;
            // Inert messages can validate exact generated summaries without a runtime edge.
            let assertion_message_calls = self.project_failure_contributors(
                &pending.assertion_message_calls,
                &mut call_targets,
            )?;
            let mut deferred_custom_catches =
                Vec::with_capacity(pending.deferred_custom_catches.len());
            for check in &pending.deferred_custom_catches {
                deferred_custom_catches.push(HirDeferredCustomCatchCheck {
                    catch_span: check.catch_span,
                    error_type_id: check.error_type_id,
                    typed_producer_span: check.typed_producer_span,
                    eligibility_only: check.eligibility_only,
                    candidates: self
                        .project_failure_contributors(&check.candidates, &mut call_targets)?,
                });
            }
            self.module.function_failure_facts.insert(
                function_id,
                HirFunctionFailureFacts {
                    span: node.span,
                    boundary,
                    infallible_cast_evidence: match identity {
                        AstFunctionIdentity::Authored(path) => {
                            ast.infallible_cast_evidence.get(&path).copied()
                        }
                        AstFunctionIdentity::Entry => None,
                    },
                    predicates,
                    contributors,
                    assertion_message_calls,
                    deferred_custom_catches,
                    constraint,
                },
            );
        }

        Ok(())
    }

    /// Projects source constraint boundaries and selected fast-use evidence onto HIR functions.
    ///
    /// WHAT: maps AST callable identities to lowered `FunctionId`s, drops evidence inside inactive
    ///       static-`if` regions of the same callable, and merges the AST fast-operation ledger
    ///       with fast operations present in retained HIR.
    /// WHY: verification runs after AST bodies and directive syntax are gone. Dormant generic
    ///       template rows have no HIR function and are dropped here, which makes them inert; a
    ///       materialised instance is an ordinary function in its sidecar and projects normally.
    ///       Deduplication is by `(provenance, span)`, so one authored operation recorded before
    ///       folding and retained as HIR appears once, while a folded-away row survives.
    fn project_constraint_evidence(
        &self,
        ast: &Ast,
        span_sources: &SpanResolutionSources<'_>,
    ) -> Result<FxHashMap<FunctionId, HirConstraintEvidence>, HirConstructionFailure> {
        let mut evidence = self
            .module
            .functions
            .iter()
            .map(|function| (function.id, HirConstraintEvidence::default()))
            .collect::<FxHashMap<_, _>>();

        self.project_authored_constraint_evidence(ast, span_sources, &mut evidence);
        self.project_selected_hir_evidence(ast, span_sources, &mut evidence);

        for function_evidence in evidence.values_mut() {
            function_evidence.fast_use.sort_unstable();
            function_evidence.fast_use.dedup();
        }

        Ok(evidence)
    }

    /// Projects boundaries and the authored fast-operation ledger, excluding inactive branches.
    fn project_authored_constraint_evidence(
        &self,
        ast: &Ast,
        span_sources: &SpanResolutionSources<'_>,
        evidence: &mut FxHashMap<FunctionId, HirConstraintEvidence>,
    ) {
        let function_id = |identity: AstFunctionIdentity| match identity {
            AstFunctionIdentity::Entry => self.module.start_function,
            AstFunctionIdentity::Authored(path) => self.functions_by_name.get(&path).copied(),
        };
        let is_pruned = |identity: AstFunctionIdentity, scope, span: Option<SourceSpan>| {
            ast.constraint_pruned_regions.iter().any(|region| {
                region.function == identity
                    && (region.scope.is_some_and(|region_scope| {
                        self.path_fork.starts_with(scope, region_scope)
                    }) || span.is_some_and(|span| {
                        span_sources.span_within(span, region.start, region.end)
                    }))
            })
        };

        for boundary in &ast.constraint_boundaries {
            let Some(function_id) = function_id(boundary.function) else {
                continue;
            };
            if let Some(statement) = boundary.statement
                && (is_pruned(boundary.function, boundary.scope, Some(statement.start))
                    || is_pruned(boundary.function, boundary.scope, Some(statement.end)))
            {
                continue;
            }
            evidence
                .entry(function_id)
                .or_default()
                .boundaries
                .push(HirConstraintBoundary {
                    statement: boundary.statement,
                    required: boundary.required,
                });
        }

        for witness in &ast.fast_operation_witnesses {
            let Some(function_id) = function_id(witness.function) else {
                continue;
            };
            if is_pruned(witness.function, witness.scope, witness.span) {
                continue;
            }
            evidence
                .entry(function_id)
                .or_default()
                .fast_use
                .push(HirFastUseWitness {
                    provenance: HirFastUseProvenance::AuthoredArithmetic,
                    span: witness.span,
                });
        }
    }

    /// Projects fast operations and direct call targets from retained HIR.
    fn project_selected_hir_evidence(
        &self,
        ast: &Ast,
        span_sources: &SpanResolutionSources<'_>,
        evidence: &mut FxHashMap<FunctionId, HirConstraintEvidence>,
    ) {
        for function in &self.module.functions {
            let mut fast_use = Vec::new();
            let mut selected_call_sites = HirSelectedCallSiteLedger::default();
            let function_blocks = self.selected_function_blocks(function.id, function.entry);
            for block_id in &function_blocks {
                let Some(block) = self
                    .block_index_by_id
                    .get(block_id)
                    .and_then(|index| self.module.blocks.get(*index))
                else {
                    continue;
                };
                self.record_block_constraint_evidence(
                    block,
                    &mut fast_use,
                    &mut selected_call_sites,
                );
            }
            // Skipped call evidence is filtered by the same callable identity and discarded
            // static-`if` spans as the authored evidence ledger.
            let identity = if self.module.start_function == Some(function.id) {
                Some(AstFunctionIdentity::Entry)
            } else {
                self.functions_by_name.iter().find_map(|(path, id)| {
                    (*id == function.id).then_some(AstFunctionIdentity::Authored(*path))
                })
            };
            let is_pruned = |span: Option<SourceSpan>| {
                span.is_some_and(|span| {
                    ast.constraint_pruned_regions.iter().any(|region| {
                        identity.is_none_or(|identity| region.function == identity)
                            && span_sources.span_within(span, region.start, region.end)
                    })
                })
            };
            if let Some(skipped) = self.skipped_source_evidence.get(&function.id) {
                // The omitted statements still have authored source. Drop evidence that lives only
                // in an inactive static-`if` branch, using the same pruned regions and span rule as
                // the authored evidence ledger. Skipped rows follow the live rows they share a
                // ledger with, so deduplication keeps the live occurrence.
                for site in skipped.call_sites() {
                    if !is_pruned(site.span) {
                        selected_call_sites.push(&site.target, site.span);
                    }
                }
                for witness in skipped.fast_use() {
                    if !is_pruned(witness.span) {
                        fast_use.push(*witness);
                    }
                }
            }
            let function_evidence = evidence.entry(function.id).or_default();
            function_evidence.fast_use.extend(fast_use);
            function_evidence.selected_call_sites = selected_call_sites.into_sites();
        }
    }

    /// Block ids of one function's selected code, including unrouted catch-handler subgraphs.
    ///
    /// WHAT: the entry-reachable CFG plus every handler root and successor not yet linked to it.
    /// WHY: convergence may prune an unrouted handler later, so its fast operations and call
    ///      targets must be recorded now while the blocks still exist.
    fn selected_function_blocks(&self, function: FunctionId, entry: BlockId) -> Vec<BlockId> {
        let reachable_from = |root: BlockId| -> Vec<BlockId> {
            let Ok(order) = collect_reachable_blocks::<Infallible>(root, |block_id, visit| {
                if let Some(block) = self
                    .block_index_by_id
                    .get(&block_id)
                    .and_then(|index| self.module.blocks.get(*index))
                {
                    for_each_terminator_target(&block.terminator, visit);
                }
                Ok(())
            });
            order
        };
        let mut blocks = reachable_from(entry);
        let mut seen_blocks = blocks.iter().copied().collect::<FxHashSet<_>>();
        for record in &self.catch_handlers {
            if record.owner != function || seen_blocks.contains(&record.handler.block) {
                continue;
            }
            let handler_blocks = reachable_from(record.handler.block);
            for block_id in handler_blocks {
                if seen_blocks.insert(block_id) {
                    blocks.push(block_id);
                }
            }
        }
        blocks
    }

    /// Records the fast-use and direct-call evidence one retained block owns.
    fn record_block_constraint_evidence(
        &self,
        block: &HirBlock,
        fast_use: &mut Vec<HirFastUseWitness>,
        selected_call_sites: &mut HirSelectedCallSiteLedger,
    ) {
        for statement in &block.statements {
            match &statement.kind {
                HirStatementKind::Call { target, .. } => {
                    selected_call_sites.push(target, statement.span);
                }
                HirStatementKind::NumericOp { op, .. } if op.semantics.is_fast() => {
                    fast_use.push(HirFastUseWitness {
                        provenance: HirFastUseProvenance::AuthoredArithmetic,
                        span: statement.span,
                    });
                }
                // A generated `$fast_math` range ordinal keeps ordinary checked semantics (so it
                // never wraps) but delivers its overflow fatally. Fast authored operations hit
                // the arm above, so a fatal operation here is the generated ordinal; it must still
                // count as fast range evidence or `must NOT_USE_FAST_MATH` accepts a trapping loop.
                HirStatementKind::NumericOp {
                    failure_mode: NumericFailureMode::Fatal,
                    ..
                } => {
                    fast_use.push(HirFastUseWitness {
                        provenance: HirFastUseProvenance::RangeGuard,
                        span: statement.span,
                    });
                }
                HirStatementKind::LoopStepFailure { semantics, .. } if semantics.is_fast() => {
                    fast_use.push(HirFastUseWitness {
                        provenance: HirFastUseProvenance::RangeGuard,
                        span: statement.span,
                    });
                }
                // Every fast write-back is selected fast semantics, including the total integer
                // wrap that carries `Infallible` delivery.
                HirStatementKind::FastStoreConversion { .. } => {
                    fast_use.push(HirFastUseWitness {
                        provenance: HirFastUseProvenance::StoreConversion,
                        span: statement.span,
                    });
                }
                _ => {}
            }
        }
        if let HirTerminator::Invoke {
            span,
            operation: HirFallibleOperation::NumericOp { op, .. },
            ..
        } = &block.terminator
            && op.semantics.is_fast()
        {
            fast_use.push(HirFastUseWitness {
                provenance: HirFastUseProvenance::AuthoredArithmetic,
                span: *span,
            });
        }
        match &block.terminator {
            HirTerminator::Invoke {
                span,
                operation: HirFallibleOperation::Call { target, .. },
                ..
            } => selected_call_sites.push(target, *span),
            HirTerminator::NeverCall { target, .. } => selected_call_sites.push(
                target,
                self.module.side_table.terminator_span(block.id).copied(),
            ),
            _ => {}
        }
    }

    fn project_failure_contributors(
        &self,
        pending: &[ConditionedFailureContributor],
        call_targets: &mut FxHashMap<PathId, CallTarget>,
    ) -> Result<Vec<HirBuiltinFailureContributor>, HirConstructionFailure> {
        let mut contributors = Vec::with_capacity(pending.len());
        for entry in pending {
            let contributor = entry.origin;
            let source = match contributor.source {
                ImplicitFailureSource::NumericOperation => {
                    HirBuiltinFailureSource::NumericOperation
                }
                ImplicitFailureSource::AuthoredCastConversion => {
                    HirBuiltinFailureSource::AuthoredCastConversion
                }
                ImplicitFailureSource::CompoundWriteBack {
                    target,
                    arithmetic_span,
                } => HirBuiltinFailureSource::CompoundWriteBack {
                    target,
                    arithmetic_span,
                },
                ImplicitFailureSource::PrivateCall(path) => {
                    HirBuiltinFailureSource::Call(self.failure_call_target(path, call_targets)?)
                }
            };
            contributors.push(HirBuiltinFailureContributor {
                condition: entry.condition,
                source,
                span: contributor.span,
                codes: contributor.codes.to_vec(),
            });
        }
        Ok(contributors)
    }

    fn failure_call_target(
        &self,
        path: PathId,
        targets: &mut FxHashMap<PathId, CallTarget>,
    ) -> Result<CallTarget, HirConstructionFailure> {
        if let Some(target) = targets.get(&path) {
            return Ok(target.clone());
        }
        let target = self.resolve_call_target_or_error(&path)?;
        targets.insert(path, target.clone());
        Ok(target)
    }

    pub(super) fn resolve_doc_fragments(&mut self, ast: &Ast) {
        self.extracted_metadata.doc_fragments.clear();

        for fragment in &ast.doc_fragments {
            self.extracted_metadata
                .doc_fragments
                .push(ModuleDocFragment {
                    target: fragment.target,
                    rendered_text: self.string_table.resolve(fragment.value).to_owned(),
                    span: fragment.span,
                });
        }
    }
}
