//! Borrow validation driver and side-table fact production.
//!
//! WHAT: orchestrates borrow checking for a complete immutable HIR module by building metadata,
//! running the fixed-point engine, applying transfer rules, and returning side-table facts.
//! WHY: borrow validation enforces source-language exclusivity before backend lowering while
//! keeping ownership/drop information separate from HIR node shapes.
//!
//! This module must not mutate HIR, perform backend ownership lowering, or use diagnostics as
//! analysis state. External-call access policy belongs in the metadata/transfer owners below.
//!
//! The `problem` and `last_use` seams compile only for the Boracle lane and its tests:
//! they are not part of the default compiler path. `boracle` is feature-gated and currently
//! isolated from the alpha path; the shared seams remain available to that lane and their tests.
//! The normal checker owns the metadata/transfer path below.

#[cfg(feature = "boracle")]
mod boracle;
mod diagnostics;
mod engine;
mod error;
#[cfg(any(feature = "boracle", test))]
mod last_use;
mod metadata;
#[cfg(any(feature = "boracle", test))]
mod problem;
mod return_alias;
mod state;
mod transfer;
mod types;

pub(crate) use error::BorrowCheckError;
use metadata::BorrowMetadataCache;
pub(crate) use return_alias::hir_call_allocation_layout;
#[cfg(test)]
pub(crate) use return_alias::{snapshot_quotient_for_test, with_snapshot_terms_for_test};
#[cfg(feature = "detailed_timers")]
pub(crate) use transfer::{BorrowTiming, BorrowTimingOwner};
pub(crate) use types::{BorrowAnalysis, BorrowCheckReport, BorrowDropSiteKind};

#[cfg(test)]
pub(crate) use types::{BorrowDropSite, LocalMode, OptionalTransferStatus};
pub(crate) type BorrowFacts = BorrowAnalysis;

// WHY: These optional re-exports expose the Boracle service to project tooling and focused tests.
// The feature-lane rows are consumed by the project command when enabled, while the test-only
// helper is gated separately. Keep allowances local to this optional boundary.
#[cfg(all(feature = "boracle", test))]
#[allow(unused_imports)]
pub(crate) use boracle::solve_hir_module;
#[cfg(feature = "boracle")]
pub use boracle::{BoracleDump, BoracleExperiment, BoracleReferenceRuleSet, BoracleRuleSelection};
#[cfg(feature = "boracle")]
#[allow(unused_imports)]
pub(crate) use boracle::{
    BoracleExperimentMetadata, BoracleModuleReport, BoracleReferencePromotionStatus,
    BoracleServiceOptions, OriginOverlapDecision, run_hir_module,
};
#[cfg(feature = "boracle")]
#[allow(unused_imports)]
pub(crate) use problem::{
    AccessKind, CallResultProvenance, CallResultUnknownReason, EventKind, OriginKind,
};
#[cfg(all(test, feature = "boracle"))]
pub(crate) use problem::{BindingDestination, RebindValue, TerminatorEventKind, UseKind};

use crate::compiler_frontend::analysis::borrow_checker::engine::BorrowChecker;
#[cfg(test)]
use crate::compiler_frontend::ast::generic_functions::with_registered_type_projection;
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeProjectionContext;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::hir::ids::FunctionId;
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::semantic_identity::GeneratedFunctionIdentity;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use rustc_hash::{FxHashMap, FxHashSet};

/// Proof about a resolved materialised body, independent of the delivered
/// call summary. Only an empty, unconditional ordinary void path qualifies.
pub(crate) fn final_hir_void_helper(
    module: &HirModule,
    id: crate::compiler_frontend::hir::ids::FunctionId,
) -> bool {
    use crate::compiler_frontend::hir::terminators::HirTerminator;

    let Some(function) = module.functions.iter().find(|function| function.id == id) else {
        return false;
    };
    if !function
        .return_contract
        .ordinary()
        .is_some_and(|returns| returns.success().is_empty() && returns.error().is_none())
    {
        return false;
    }
    let mut next = function.entry;
    for _ in 0..module.blocks.len() {
        let Some(block) = module.block(next) else {
            return false;
        };
        if !block.statements.is_empty() {
            return false;
        }
        match &block.terminator {
            HirTerminator::Return(values) => return module.expressions.values(*values).is_empty(),
            HirTerminator::Jump { target, args } if args.is_empty() => next = *target,
            _ => return false,
        }
    }
    false
}

fn independent_fresh_literal(
    expressions: &crate::compiler_frontend::hir::expression_store::HirExpressionStore,
    value: crate::compiler_frontend::hir::ids::HirValueId,
) -> bool {
    use crate::compiler_frontend::hir::expressions::HirExpressionKind;

    matches!(expressions.expression(value).kind, HirExpressionKind::StructConstruct { fields, .. }
        if expressions.struct_fields(fields).iter().all(|&(_, child)|
            return_alias::independent_scalar_literal(expressions, child)))
}

fn ordered_named_receiver(
    projections: &[crate::compiler_frontend::hir::expression_store::HirProjection],
) -> Option<(
    crate::compiler_frontend::hir::ids::FieldId,
    &[crate::compiler_frontend::hir::expression_store::HirProjection],
)> {
    use crate::compiler_frontend::hir::expression_store::HirProjection;

    let (HirProjection::Field(field), receiver) = projections.split_last()? else {
        return None;
    };
    receiver
        .iter()
        .all(|projection| matches!(projection, HirProjection::Field(_)))
        .then_some((*field, receiver))
}

/// A no-allocation prefilter for staging. The structural index proves typed
/// routes, support closure and exact authority before freezing a descriptor.
pub(crate) fn may_order_stable_writes(
    module: &HirModule,
    function: &crate::compiler_frontend::hir::functions::HirFunction,
    entry: &crate::compiler_frontend::hir::blocks::HirBlock,
    mut helper_proved: impl FnMut(&GeneratedFunctionIdentity) -> bool,
) -> bool {
    use crate::compiler_frontend::external_packages::CallTarget;
    use crate::compiler_frontend::hir::expressions::HirExpressionKind;
    use crate::compiler_frontend::hir::statements::{HirStatementKind, HirWriteTarget};
    use crate::compiler_frontend::hir::terminators::HirTerminator;

    let HirTerminator::Return(values) = entry.terminator else {
        return false;
    };
    if !function
        .return_contract
        .ordinary()
        .is_some_and(|returns| returns.error().is_none())
        || !module
            .expressions
            .values(values)
            .iter()
            .all(|&value| return_alias::independent_scalar_literal(&module.expressions, value))
    {
        return false;
    }
    let mut writes = 0;
    let mut first_fresh = None;
    let mut has_fresh_collision = false;
    let mut multiple_fresh_fields = false;
    for statement in &entry.statements {
        match &statement.kind {
            HirStatementKind::Write {
                target: HirWriteTarget::AssignPlace(place),
                value,
            } if !place.projections.is_empty() && function.params.contains(&place.root) => {
                if !return_alias::independent_scalar_literal(&module.expressions, *value) {
                    if !independent_fresh_literal(&module.expressions, *value) {
                        return false;
                    }
                    let Some((field, receiver)) =
                        ordered_named_receiver(module.expressions.projections(place.projections))
                    else {
                        return false;
                    };
                    // The globally unique field ID names its owning nominal layout too.
                    let (first_field, first_root, first_receiver) =
                        *first_fresh.get_or_insert((field, place.root, receiver));
                    if field == first_field {
                        has_fresh_collision |=
                            place.root != first_root || receiver != first_receiver;
                    } else {
                        multiple_fresh_fields = true;
                    }
                }
                writes += 1;
            }
            HirStatementKind::Call {
                target: CallTarget::Generated(identity),
                results,
                ..
            } if writes == 0 && results.is_empty() && helper_proved(identity) => {}
            _ => return false,
        }
    }
    if writes < 2 || first_fresh.is_some() && !has_fresh_collision {
        return false;
    }
    if !multiple_fresh_fields {
        return true;
    }
    // Only mixed cohorts need the second pass. Check every fresh field
    // against the borrowed HIR: no second index, no cutoff, and no scan here
    // for a scalar body or a single fresh stream.
    let first_field = first_fresh.expect("mixed cohorts have a first field").0;
    let fresh_receivers = || {
        entry.statements.iter().filter_map(|statement| {
            let HirStatementKind::Write {
                target: HirWriteTarget::AssignPlace(place),
                value,
            } = statement.kind
            else {
                return None;
            };
            if !matches!(
                module.expressions.expression(value).kind,
                HirExpressionKind::StructConstruct { .. }
            ) {
                return None;
            }
            let projections = module.expressions.projections(place.projections);
            let (field, receiver) = ordered_named_receiver(projections)?;
            (field != first_field).then_some((field, place.root, receiver))
        })
    };
    fresh_receivers().all(|(field, root, receiver)| {
        fresh_receivers().any(|(peer, peer_root, peer_receiver)| {
            peer == field && (peer_root != root || peer_receiver != receiver)
        })
    })
}

/// Syntactic call shape shared by staging and the forwarding proof.
fn ordered_forward_call<'a>(
    module: &HirModule,
    function: &crate::compiler_frontend::hir::functions::HirFunction,
    entry: &'a crate::compiler_frontend::hir::blocks::HirBlock,
) -> Option<(
    &'a crate::compiler_frontend::external_packages::CallTarget,
    crate::compiler_frontend::hir::expression_store::HirValueRange,
)> {
    use crate::compiler_frontend::hir::statements::HirStatementKind;
    use crate::compiler_frontend::hir::terminators::HirTerminator;

    let [statement] = entry.statements.as_slice() else {
        return None;
    };
    let HirStatementKind::Call {
        target,
        args,
        results,
    } = &statement.kind
    else {
        return None;
    };
    let HirTerminator::Return(values) = entry.terminator else {
        return None;
    };
    (results.is_empty()
        && module.expressions.values(values).is_empty()
        && function
            .return_contract
            .ordinary()
            .is_some_and(|returns| returns.success().is_empty() && returns.error().is_none()))
    .then_some((target, *args))
}

fn whole_forward_actual(
    expressions: &crate::compiler_frontend::hir::expression_store::HirExpressionStore,
    value: crate::compiler_frontend::hir::ids::HirValueId,
) -> Option<crate::compiler_frontend::hir::ids::LocalId> {
    use crate::compiler_frontend::hir::expressions::HirExpressionKind;

    let HirExpressionKind::Load(place) = expressions.expression(value).kind else {
        return None;
    };
    place.projections.is_empty().then_some(place.root)
}

fn may_order_stable_forward(
    module: &HirModule,
    function: &crate::compiler_frontend::hir::functions::HirFunction,
    entry: &crate::compiler_frontend::hir::blocks::HirBlock,
    has_ordered_target: impl FnOnce(&crate::compiler_frontend::external_packages::CallTarget) -> bool,
) -> bool {
    let Some((target, args)) = ordered_forward_call(module, function, entry) else {
        return false;
    };
    has_ordered_target(target)
        && args.len() <= function.params.len()
        && module.expressions.values(args).iter().all(|&actual| {
            whole_forward_actual(&module.expressions, actual)
                .is_some_and(|root| function.params.contains(&root))
        })
}

#[cfg(test)]
pub(in crate::compiler_frontend) fn check_borrows(
    module: &HirModule,
    type_environment: &TypeEnvironment,
    external_package_registry: &ExternalPackageRegistry,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
    inputs: (
        FxHashMap<FunctionId, PublicCallSummary>,
        &CanonicalTypeProjectionContext<'_>,
    ),
) -> Result<BorrowCheckReport, BorrowCheckError> {
    BorrowChecker::new(
        module,
        type_environment,
        external_package_registry,
        path_fork,
        string_table,
    )
    .with_type_projection(inputs.1)
    .run(inputs.0)
}

/// Validate against the already-converged contracts without replaying extraction.
pub(in crate::compiler_frontend) fn check_borrows_attributed(
    module: &HirModule,
    type_environment: &TypeEnvironment,
    external_package_registry: &ExternalPackageRegistry,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
    (summaries, projection, metadata): (
        FxHashMap<FunctionId, PublicCallSummary>,
        &CanonicalTypeProjectionContext<'_>,
        &BorrowMetadataCache,
    ),
    #[cfg(feature = "detailed_timers")] timing: Option<BorrowTiming>,
) -> Result<BorrowCheckReport, BorrowCheckError> {
    let mut checker = BorrowChecker::new(
        module,
        type_environment,
        external_package_registry,
        path_fork,
        string_table,
    )
    .with_type_projection(projection);
    #[cfg(feature = "detailed_timers")]
    {
        checker = checker.with_timing(timing);
    }
    checker.public_call_summaries = summaries;
    checker.run_validation(|id| metadata.validation_index(id))
}

#[cfg(test)]
pub(in crate::compiler_frontend) fn check_borrows_cold(
    module: &HirModule,
    type_environment: &TypeEnvironment,
    external_package_registry: &ExternalPackageRegistry,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
) -> Result<BorrowCheckReport, BorrowCheckError> {
    BorrowChecker::new(
        module,
        type_environment,
        external_package_registry,
        path_fork,
        string_table,
    )
    .run_cold()
}

/// Cold allocation extraction used to check exact convergence against final HIR.
#[cfg(test)]
pub(in crate::compiler_frontend) fn summarize_call_allocations(
    module: &HirModule,
    type_environment: &TypeEnvironment,
    external_package_registry: &ExternalPackageRegistry,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
) -> Result<BorrowCheckReport, BorrowCheckError> {
    with_registered_type_projection(type_environment, external_package_registry, |projection| {
        summarize_call_allocations_with_projection(
            module,
            type_environment,
            external_package_registry,
            path_fork,
            string_table,
            projection,
        )
    })
}

#[cfg(test)]
pub(in crate::compiler_frontend) fn summarize_call_allocations_with_projection(
    module: &HirModule,
    type_environment: &TypeEnvironment,
    external_package_registry: &ExternalPackageRegistry,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
    projection: &CanonicalTypeProjectionContext<'_>,
) -> Result<BorrowCheckReport, BorrowCheckError> {
    let mut checker = BorrowChecker::new(
        module,
        type_environment,
        external_package_registry,
        path_fork,
        string_table,
    )
    .with_type_projection(projection);
    let indices = checker.build_public_call_summaries()?;
    let mut report = BorrowCheckReport {
        metadata: BorrowMetadataCache::from_cold_indices(module, indices),
        ..BorrowCheckReport::default()
    };
    report.analysis.public_call_summaries = checker.public_call_summaries;
    Ok(report)
}

#[cfg(test)]
pub(in crate::compiler_frontend) fn check_borrows_with_projection_for_test(
    module: &HirModule,
    type_environment: &TypeEnvironment,
    external_package_registry: &ExternalPackageRegistry,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
    projection: &CanonicalTypeProjectionContext<'_>,
) -> Result<BorrowCheckReport, BorrowCheckError> {
    BorrowChecker::new(
        module,
        type_environment,
        external_package_registry,
        path_fork,
        string_table,
    )
    .with_type_projection(projection)
    .run_cold()
}

/// Create declaration contracts for failure inference. Extracting from provisional bodies
/// would produce allocation facts that nobody reads before private failure lane installation.
pub(in crate::compiler_frontend) fn seed_call_summaries(
    module: &HirModule,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
) -> Result<BorrowCheckReport, BorrowCheckError> {
    let mut report = BorrowCheckReport::default();
    report.analysis.public_call_summaries = BorrowChecker::seed_public_call_summaries(
        module,
        &diagnostics::BorrowDiagnostics::new(module, path_fork, string_table),
    )?;
    report.metadata = metadata::BorrowMetadataCache::bootstrap(module);
    Ok(report)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(in crate::compiler_frontend) fn stabilize_call_metadata(
    module: &HirModule,
    type_environment: &TypeEnvironment,
    external_package_registry: &ExternalPackageRegistry,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
    projection: &CanonicalTypeProjectionContext<'_>,
    report: &mut BorrowCheckReport,
    scope: Option<&FxHashSet<FunctionId>>,
) -> Result<Vec<(FunctionId, bool)>, BorrowCheckError> {
    let changed = stabilize_call_metadata_attributed(
        module,
        type_environment,
        external_package_registry,
        path_fork,
        string_table,
        projection,
        report,
        scope,
        #[cfg(feature = "detailed_timers")]
        None,
    )?;
    if let Some(scope) = scope {
        for &(source, notify) in &changed {
            if notify {
                report.metadata.notify_scoped_callers(module, scope, source);
            }
        }
    }
    Ok(changed)
}

/// Solve the local fixed point. For a scoped solve, the driver must notify outgoing local callers
/// only after accepting the changed rows at its stable handoff.
#[allow(clippy::too_many_arguments)]
pub(in crate::compiler_frontend) fn stabilize_call_metadata_attributed(
    module: &HirModule,
    type_environment: &TypeEnvironment,
    external_package_registry: &ExternalPackageRegistry,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
    projection: &CanonicalTypeProjectionContext<'_>,
    report: &mut BorrowCheckReport,
    scope: Option<&FxHashSet<FunctionId>>,
    #[cfg(feature = "detailed_timers")] timing: Option<BorrowTiming>,
) -> Result<Vec<(FunctionId, bool)>, BorrowCheckError> {
    if !scope.map_or_else(
        || report.metadata.has_work(),
        |scope| report.metadata.has_work_for(scope),
    ) {
        return Ok(Vec::new());
    }
    let checker = BorrowChecker::new(
        module,
        type_environment,
        external_package_registry,
        path_fork,
        string_table,
    )
    .with_type_projection(projection);
    #[cfg(feature = "detailed_timers")]
    let checker = checker.with_timing(timing);
    let mut checker = checker;
    checker.public_call_summaries = std::mem::take(&mut report.analysis.public_call_summaries);
    let result = report.metadata.solve(&mut checker, scope);
    report.analysis.public_call_summaries = checker.public_call_summaries;
    result
}

/// Widen call mutation effects from already-validated reaches, without replaying transfer.
pub(in crate::compiler_frontend) fn refresh_call_mutation_effects_attributed(
    module: &HirModule,
    type_environment: &TypeEnvironment,
    external_package_registry: &ExternalPackageRegistry,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
    report: &mut BorrowCheckReport,
    #[cfg(feature = "detailed_timers")] timing: Option<BorrowTiming>,
) -> Result<(), BorrowCheckError> {
    #[cfg(feature = "detailed_timers")]
    let _refresh_timing = timing.map(|timing| {
        timing.start(
            crate::timing::TimingMetric::FrontendBorrowConvergeDirtyRefresh,
            crate::timing::TimingMetric::FrontendGeneratedBorrowDirtyRefresh,
        )
    });
    let checker = BorrowChecker::without_transfer_indices(
        module,
        type_environment,
        external_package_registry,
        path_fork,
        string_table,
    );
    #[cfg(feature = "detailed_timers")]
    let checker = checker.with_timing(timing);
    let mut checker = checker;
    checker.public_call_summaries = std::mem::take(&mut report.analysis.public_call_summaries);
    checker.finalize_public_call_summary_effects_to_fixed_point(report)?;
    report.analysis.public_call_summaries = checker.public_call_summaries;
    Ok(())
}

#[cfg(test)]
mod tests;
