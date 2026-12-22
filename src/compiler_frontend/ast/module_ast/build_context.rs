//! Shared AST build inputs.
//!
//! WHAT: groups long-lived frontend services and per-build settings used by the AST phases.
//! WHY: environment building, node emission, and finalization all need the same build services,
//!      but each phase owns its own mutable state and must borrow the `StringTable` independently.
//!
//! ## Phase separation
//!
//! `AstBuildContext` carries the full context including a mutable `StringTable` reference.
//! `AstPhaseContext` is a narrowed view that omits the `StringTable` so each phase can borrow
//! it mutably while still accessing the shared immutable services.
//!
//! The entry point creates one `AstBuildContext`, then each phase narrows to `AstPhaseContext`
//! and re-borrows the `StringTable` as needed.
//!
//! ## Semantic storage ownership
//!
//! One phase owns its expression builder and constant content alongside its module-local TIR.
//! Parsing reborrows semantic builders explicitly. Only TIR construction uses the shared handle.
//! Finalisation consumes the phase context and moves its builder into freeze after the last
//! TIR reader has been released so no replacement builder remains beside the frozen store.

use crate::compiler_frontend::arena::FrontendArenaCapacityEstimate;
use crate::compiler_frontend::ast::const_values::store::{ConstExecutionMeter, ConstValueStore};
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::templates::tir::TemplateIrStore;
use crate::compiler_frontend::build_config::{
    BuildInputName, ConfigResolutionServices, ResolvedBuildConfigMap,
};
use crate::compiler_frontend::builder_root_slots::BuilderRootSlotSchema;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::module_compilation::AstRecoveryPolicy;
use crate::compiler_frontend::module_compilation::{
    ConstExecutionLimits, ProviderMaterialisationRegistry,
};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
#[cfg(feature = "timers")]
use crate::timing::TimingMetric;
use rustc_hash::FxHashSet;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// Exact current-schema metric family for one AST construction path.
///
/// Frontend modules, `@config.moth`, and generated materialisation all use the
/// same AST implementation but have deliberately distinct timing identities.
/// Keeping that choice in the AST context prevents a config or generated AST
/// span from being misreported as module-attributed frontend work.
#[cfg(feature = "timers")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AstTimingMetricFamily {
    Frontend,
    Config,
    Generated,
}

#[cfg(feature = "timers")]
impl AstTimingMetricFamily {
    pub(crate) const fn total(self) -> TimingMetric {
        match self {
            Self::Frontend => TimingMetric::FrontendAstTotal,
            Self::Config => TimingMetric::ConfigAstTotal,
            Self::Generated => TimingMetric::FrontendGeneratedAstTotal,
        }
    }

    pub(crate) const fn environment(self) -> TimingMetric {
        match self {
            Self::Frontend => TimingMetric::FrontendAstEnvironment,
            Self::Config => TimingMetric::ConfigAstEnvironment,
            Self::Generated => TimingMetric::FrontendGeneratedAstEnvironment,
        }
    }

    pub(crate) const fn emit(self) -> TimingMetric {
        match self {
            Self::Frontend => TimingMetric::FrontendAstEmit,
            Self::Config => TimingMetric::ConfigAstEmit,
            Self::Generated => TimingMetric::FrontendGeneratedAstEmit,
        }
    }

    pub(crate) const fn finalise(self) -> TimingMetric {
        match self {
            Self::Frontend => TimingMetric::FrontendAstFinalise,
            Self::Config => TimingMetric::ConfigAstFinalise,
            Self::Generated => TimingMetric::FrontendGeneratedAstFinalise,
        }
    }

    /// Constant-header semantic resolution metric, nested inside the
    /// environment pass. These four constant-sensitive metrics are
    /// frontend-module-attributed evidence only, so `None` is returned for
    /// Config and Generated.
    pub(crate) const fn constant_header_resolution(self) -> Option<TimingMetric> {
        match self {
            Self::Frontend => Some(TimingMetric::FrontendAstEnvironmentConstantHeaderResolution),
            Self::Config => None,
            Self::Generated => None,
        }
    }

    /// Const-template parsing metric, nested inside the emission pass.
    /// Frontend-module-attributed evidence only, so `None` is returned
    /// for Config and Generated.
    pub(crate) const fn const_template_parse(self) -> Option<TimingMetric> {
        match self {
            Self::Frontend => Some(TimingMetric::FrontendAstEmitConstTemplateParse),
            Self::Config => None,
            Self::Generated => None,
        }
    }

    /// Const-template folding metric, nested inside the emission pass.
    /// Frontend-module-attributed evidence only, so `None` is returned
    /// for Config and Generated.
    pub(crate) const fn const_template_fold(self) -> Option<TimingMetric> {
        match self {
            Self::Frontend => Some(TimingMetric::FrontendAstEmitConstTemplateFold),
            Self::Config => None,
            Self::Generated => None,
        }
    }

    /// Module-constant finalisation metric, nested inside the finalisation
    /// pass. Frontend-module-attributed evidence only, so `None` is
    /// returned for Config and Generated.
    pub(crate) const fn module_constant(self) -> Option<TimingMetric> {
        match self {
            Self::Frontend => Some(TimingMetric::FrontendAstFinaliseModuleConstant),
            Self::Config => None,
            Self::Generated => None,
        }
    }
}

/// Shared dependencies and configuration required to build one module AST.
///
/// WHAT: holds all immutable registries, the mutable string table, and path/build settings
///       that remain constant for the lifetime of a single module compilation.
/// WHY: centralises service ownership so the environment builder, emitter, and finalizer
///      do not need to track these individually.
pub(in crate::compiler_frontend) struct AstBuildContext<'a> {
    /// Backend-provided virtual package metadata and external symbol registry.
    pub external_package_registry: Arc<ExternalPackageRegistry>,

    /// Frontend-owned style directive registry used by tokenizer and template parsing.
    pub style_directives: &'a StyleDirectiveRegistry,

    /// Mutable string table for interning paths, symbols, and diagnostic strings.
    pub string_table: &'a mut StringTable,

    /// Module-local path fork that owns every `PathId` in this build.
    pub path_fork: &'a mut PathInternerFork,

    /// Canonical path of the module entry directory.
    pub entry_dir: PathId,
    /// Whether preparation synthesized the compiler-owned entry `start` body.
    pub synthesizes_entry_start: bool,

    /// Stage 0 file-reference outcomes and module-local structural resource identity.
    pub file_value_resolution: Option<
        Rc<crate::compiler_frontend::ast::module_ast::scope_context::FileValueResolutionServices>,
    >,

    /// Compiler-owned grouped-project config resolution services, present only for `@config.moth`.
    pub config_resolution: Option<Rc<ConfigResolutionServices>>,

    /// Immutable project/package source `$config` values resolved before AST construction.
    pub build_config_values: Arc<ResolvedBuildConfigMap>,

    /// Named destinations the active builder registers for direct top-level const contributions.
    ///
    /// `None` for AST work with no builder input, such as config-only or generated-only builds.
    pub builder_root_slots: Option<&'a BuilderRootSlotSchema>,

    /// Completed provider materialisation contexts published earlier in this compilation
    /// boundary.
    ///
    /// WHAT: lets imported const callables recover their retained provider body before constant
    ///       initializers fold.
    /// WHY: generic materialisation resolves this registry after AST construction; const calls
    ///      fold during environment construction, so the same registry is borrowed here.
    pub provider_materialisations: Option<&'a ProviderMaterialisationRegistry>,

    /// Per-loop expansion limit for compile-time template loops.
    pub template_const_loop_iteration_limit: usize,
    /// Configured work and retained-memory allowances for const execution.
    pub const_execution_limits: ConstExecutionLimits,

    /// Module-level frontend arena capacity policy gathered before AST construction.
    pub capacity_estimate: FrontendArenaCapacityEstimate,

    /// Timer-only attribution context for this AST build.
    ///
    /// Module AST construction carries the module key; config and generated
    /// materialisation pass `None` so their raw observations never appear as
    /// module AST children in the basic report.
    #[cfg(feature = "timers")]
    pub(crate) timing_context: Option<crate::timing::TimingContext>,

    /// Selects the current-schema identity family for this AST construction.
    #[cfg(feature = "timers")]
    pub(crate) timing_metric_family: AstTimingMetricFamily,
}

/// Narrowed phase-local view of `AstBuildContext` without the mutable `StringTable`.
///
/// WHAT: allows a phase to borrow the `StringTable` mutably while retaining access to all
///       other shared build services.
/// WHY: prevents simultaneous mutable borrows of the string table and the context struct
pub(crate) struct AstPhaseContext<'a> {
    pub(crate) recovery_policy: AstRecoveryPolicy,
    pub(crate) external_package_registry: Arc<ExternalPackageRegistry>,
    pub(crate) style_directives: &'a StyleDirectiveRegistry,
    pub(crate) entry_dir: PathId,
    pub(crate) file_value_resolution: Option<
        Rc<crate::compiler_frontend::ast::module_ast::scope_context::FileValueResolutionServices>,
    >,
    /// Compiler-owned grouped-project config resolution services, present only for `@config.moth`.
    pub(crate) config_resolution: Option<Rc<ConfigResolutionServices>>,
    /// Immutable project/package source `$config` values resolved before AST construction.
    pub(crate) build_config_values: Arc<ResolvedBuildConfigMap>,
    /// Named destinations the active builder registers for direct top-level const contributions.
    pub(crate) builder_root_slots:
        Option<&'a crate::compiler_frontend::builder_root_slots::BuilderRootSlotSchema>,
    /// Completed provider materialisation contexts available at environment construction.
    pub(crate) provider_materialisations: Option<&'a ProviderMaterialisationRegistry>,
    /// Names of source `$config` contracts declared by this module.
    pub(crate) source_build_config_contract_names: Arc<FxHashSet<BuildInputName>>,
    pub(crate) synthesizes_entry_start: bool,
    pub(crate) template_const_loop_iteration_limit: usize,
    pub(crate) capacity_estimate: FrontendArenaCapacityEstimate,

    /// Shared module-local TIR store for this AST phase.
    pub(crate) template_ir_store: Rc<RefCell<TemplateIrStore>>,

    /// Completed semantic nodes in this phase's expression/TIR domain.
    pub(crate) expression_builder: AstExpressionBuilder,
    /// Constant content is available at declaration, default and body-fold boundaries.
    pub(crate) const_values: ConstValueStore,

    /// Timer-only attribution context for this AST phase.
    #[cfg(feature = "timers")]
    pub(crate) timing_context: Option<crate::timing::TimingContext>,

    /// Exact stable metric names selected by the owning AST path.
    #[cfg(feature = "timers")]
    pub(crate) timing_metric_family: AstTimingMetricFamily,
}

impl<'a> AstPhaseContext<'a> {
    /// Split the full build context into its phase-local view and the mutable tables.
    ///
    /// WHAT: extracts all fields except `string_table`/`path_fork` into `AstPhaseContext` and
    ///       returns the tables as separate mutable references.
    /// WHY: lets the caller pass the phase context and tables independently.
    /// Owner-token allocation failures retain the mutable string table's diagnostic context.
    pub(in crate::compiler_frontend) fn from_build_context(
        context: AstBuildContext<'a>,
        source_build_config_contract_names: Arc<FxHashSet<BuildInputName>>,
        recovery_policy: AstRecoveryPolicy,
    ) -> Result<(Self, &'a mut StringTable, &'a mut PathInternerFork), InfrastructureFailure> {
        let mut const_values = ConstValueStore::default();
        const_values.set_const_execution_limits(context.const_execution_limits);
        Self::from_build_context_with_store(
            context,
            source_build_config_contract_names,
            const_values,
            recovery_policy,
        )
    }

    /// Split a build context whose value store must charge an existing aggregate meter.
    ///
    /// WHY: generated sidecars join the requester module's allowance before their first fold. The
    ///      meter is a construction input here, so a sidecar path cannot silently allocate and
    ///      keep a fresh module meter. The meter already carries the configured limits, so the
    ///      build context's copy is not installed again.
    pub(in crate::compiler_frontend) fn from_build_context_with_execution_meter(
        context: AstBuildContext<'a>,
        source_build_config_contract_names: Arc<FxHashSet<BuildInputName>>,
        const_execution_meter: Rc<RefCell<ConstExecutionMeter>>,
    ) -> Result<(Self, &'a mut StringTable, &'a mut PathInternerFork), InfrastructureFailure> {
        Self::from_build_context_with_store(
            context,
            source_build_config_contract_names,
            ConstValueStore::with_execution_meter(const_execution_meter),
            AstRecoveryPolicy::configured_defaults(),
        )
    }

    fn from_build_context_with_store(
        context: AstBuildContext<'a>,
        source_build_config_contract_names: Arc<FxHashSet<BuildInputName>>,
        const_values: ConstValueStore,
        recovery_policy: AstRecoveryPolicy,
    ) -> Result<(Self, &'a mut StringTable, &'a mut PathInternerFork), InfrastructureFailure> {
        let AstBuildContext {
            external_package_registry,
            style_directives,
            string_table,
            path_fork,
            entry_dir,
            synthesizes_entry_start,
            file_value_resolution,
            config_resolution,
            build_config_values,
            builder_root_slots,
            provider_materialisations,
            template_const_loop_iteration_limit,
            const_execution_limits: _,
            capacity_estimate,
            #[cfg(feature = "timers")]
            timing_context,
            #[cfg(feature = "timers")]
            timing_metric_family,
        } = context;

        let template_ir_store = Rc::new(RefCell::new(TemplateIrStore::with_capacity_estimate(
            capacity_estimate,
        )));
        let expression_builder = AstExpressionBuilder::with_capacity_estimate(capacity_estimate)?;
        Ok((
            Self {
                recovery_policy,
                external_package_registry,
                style_directives,
                entry_dir,
                synthesizes_entry_start,
                file_value_resolution,
                config_resolution,
                build_config_values,
                builder_root_slots,
                provider_materialisations,
                source_build_config_contract_names,
                template_const_loop_iteration_limit,
                capacity_estimate,
                template_ir_store,
                expression_builder,
                const_values,
                #[cfg(feature = "timers")]
                timing_context,
                #[cfg(feature = "timers")]
                timing_metric_family,
            },
            string_table,
            path_fork,
        ))
    }
}
