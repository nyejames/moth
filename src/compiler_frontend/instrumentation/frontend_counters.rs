//! Local-only frontend performance instrumentation.
//!
//! WHAT: exposes counters for clone-heavy, cache-sensitive, and remap-heavy frontend paths.
//! WHY: benchmark runs built with `benchmark_counters` need enough local evidence to
//! interpret small end-to-end timing changes, while normal compiler builds must not
//! pay for or print this diagnostic data. Counter storage and logging are gated by
//! `benchmark_counters`, independent of `detailed_timers`.

macro_rules! authored_counters {
    ($($(#[$attr:meta])* $site:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy)]
        pub(crate) enum AuthoredCounter { $($(#[$attr])* $site),+ }

        #[cfg(feature = "benchmark_counters")]
        impl AuthoredCounter {
            const ALL: &'static [Self] = &[$(Self::$site),+];

            fn name(self) -> &'static str {
                match self { $(Self::$site => concat!("borrow_authored_", $name)),+ }
            }
        }
    };
}

authored_counters! {
    #[cfg(feature = "benchmark_counters")]
    Declaration => "declaration",
    #[cfg(feature = "benchmark_counters")]
    LatticePending => "lattice_pending",
    #[cfg(feature = "benchmark_counters")]
    LatticeUnsupported => "lattice_unsupported",
    #[cfg(feature = "benchmark_counters")]
    LatticeNotApplicable => "lattice_not_applicable",
    Dispatches => "unsupported_dispatches",
    NonStatementAppend => "unsupported_nonstatement_append",
    MissingDispatchDeclaration => "unsupported_missing_dispatch_declaration",
    DispatchNotApplicable => "unsupported_dispatch_not_applicable",
    DispatchUnsupportedLocal => "unsupported_dispatch_local",
    DispatchUnselectedLocal => "unsupported_dispatch_unselected_local",
    DispatchUnsupportedTarget => "unsupported_dispatch_target",
    BoundaryWrites => "unsupported_boundary_writes",
    FamilyWrites => "unsupported_family_writes",
    LiveAcquisitions => "unsupported_live_acquisitions",
    PinPermissions => "unsupported_pin_permissions",
    PermissionReach => "unsupported_permission_reach",
    DispatchEffects => "unsupported_dispatch_effects",
    Retention => "unsupported_retention",
    ReturnReach => "unsupported_return_reach",
    ReturnSupport => "unsupported_return_support",
    RoleVisit => "unsupported_role_visit",
    ExitWriters => "unsupported_exit_writers",
    ExitMissingSource => "unsupported_exit_missing_source",
    ExitCertificate => "unsupported_exit_certificate",
    ExitNativeValue => "unsupported_exit_native_value",
    ExitBindingSuffix => "unsupported_exit_binding_suffix",
    ExitPrivateValue => "unsupported_exit_private_value",
    ExitPrivateSlot => "unsupported_exit_private_slot",
    ExitCellSuffix => "unsupported_exit_cell_suffix",
    ExitExactCell => "unsupported_exit_exact_cell",
    ExitFamily => "unsupported_exit_family",
    ExitResult => "unsupported_exit_result",
    ExitDestination => "unsupported_exit_destination",
    ExitAccess => "unsupported_exit_access",
    #[cfg(feature = "benchmark_counters")]
    SharedGuardPaths => "unsupported_shared_guard_paths",
    #[cfg(feature = "benchmark_counters")]
    GuardPathDecisions => "guard_path_decisions",
    #[cfg(feature = "benchmark_counters")]
    DispatchGuardPaths => "dispatch_guard_paths",
    WriterReadRoute => "unsupported_writer_read_route",
    WriterResolvePins => "unsupported_writer_resolve_pins",
    WriterFamilyEdit => "unsupported_writer_family_edit",
    WriterCellSuffix => "unsupported_writer_cell_suffix",
    WriterLive => "unsupported_writer_live",
    WriterExitLookup => "unsupported_writer_exit_lookup",
    WriterExitDemands => "unsupported_writer_exit_demands",
    WriterEntryPendingOperand => "unsupported_writer_entry_pending_operand",
    WriterDeferPin => "unsupported_writer_defer_pin",
    WriterColumn => "unsupported_writer_column",
    WriterEntryResolvePins => "unsupported_writer_entry_resolve_pins",
    WriterEntryLookup => "unsupported_writer_entry_lookup",
    WriterEntryDemands => "unsupported_writer_entry_demands",
    WriterEdgeEntry => "unsupported_writer_edge_entry",
    WriterBuiltinResult => "unsupported_writer_builtin_result",
    WriterBuiltinReceiver => "unsupported_writer_builtin_receiver",
    WriterStorePrefix => "unsupported_writer_store_prefix",
    WriterFamilyPrefix => "unsupported_writer_family_prefix",
    WriterNativeCell => "unsupported_writer_native_cell",
    WriterBindingAcquisition => "unsupported_writer_binding_acquisition",
    WriterBuiltinPredecessor => "unsupported_writer_builtin_predecessor",
    WriterDemand => "unsupported_writer_demand",
    WriterPredecessor => "unsupported_writer_predecessor",
    DispatchStatement => "unsupported_dispatch_statement",
    DispatchInvoke => "unsupported_dispatch_invoke",
    DispatchSubstitute => "unsupported_dispatch_substitute",
    DispatchOperands => "unsupported_dispatch_operands",
    DispatchUnresolvedRoute => "unsupported_dispatch_unresolved_route",
    DispatchOperandBackedge => "unsupported_dispatch_operand_backedge",
    DispatchOperandWriters => "unsupported_dispatch_operand_writers",
    DispatchOperandValue => "unsupported_dispatch_operand_value",
    DispatchReturns => "unsupported_dispatch_returns",
    DispatchOutcomeCondition => "unsupported_dispatch_outcome_condition",
    DispatchResultSupport => "unsupported_dispatch_result_support",
    DispatchWritableReach => "unsupported_dispatch_writable_reach",
    DispatchOutput => "unsupported_dispatch_output",
    DispatchWitnessCondition => "unsupported_dispatch_witness_condition",
    DispatchResultValue => "unsupported_dispatch_result_value",
    DispatchResultMutatedTail => "unsupported_dispatch_result_mutated_tail",
    DispatchResultTailAccess => "unsupported_dispatch_result_tail_access",
    DispatchLoad => "unsupported_dispatch_load",
    DispatchLoadAddress => "unsupported_dispatch_load_address",
    DispatchEdit => "unsupported_dispatch_edit",
    DispatchFamilyCertificate => "unsupported_dispatch_family_certificate",
    DispatchFamilyDemand => "unsupported_dispatch_family_demand",
    DispatchBindingCertificate => "unsupported_dispatch_binding_certificate",
    DispatchBindingDemand => "unsupported_dispatch_binding_demand",
    DispatchCellCertificate => "unsupported_dispatch_cell_certificate",
    DispatchCellDemand => "unsupported_dispatch_cell_demand",
    WriteLocalProjection => "unsupported_write_local_projection",
    WriteLocalDefinitions => "unsupported_write_local_definitions",
    WriteLocalBindingJoin => "unsupported_write_local_binding_join",
    WriteLocalBindingRoute => "unsupported_write_local_binding_route",
    WriteInput => "unsupported_write_input",
    WriteLocation => "unsupported_write_location",
    WriteFrozenHolder => "unsupported_write_frozen_holder",
    WriteRelocatedLoop => "unsupported_write_relocated_loop",
    WriteJoinedHolder => "unsupported_write_joined_holder",
    WritePendingProjection => "unsupported_write_pending_projection",
    WriteThroughRoute => "unsupported_write_through_route",
    WriteThroughLocation => "unsupported_write_through_location",
    WriteThroughSupport => "unsupported_write_through_support",
    WriteAcquire => "unsupported_write_acquire",
    LivePredecessor => "unsupported_live_predecessor",
    LiveBindingShape => "unsupported_live_binding_shape",
    LiveAliasShape => "unsupported_live_alias_shape",
    LiveAliasLocation => "unsupported_live_alias_location",
    LiveAliasSupport => "unsupported_live_alias_support",
    PinPermissionShape => "unsupported_pin_permission_shape",
    PinPermissionWidth => "unsupported_pin_permission_width",
    PinPermissionValue => "unsupported_pin_permission_value",
    PinPermissionSource => "unsupported_pin_permission_source",
    RetentionReach => "unsupported_retention_reach",
    RetentionDefinitions => "unsupported_retention_definitions",
    RetentionEntryFormal => "unsupported_retention_entry_formal",
    RetentionPin => "unsupported_retention_pin",
    RetentionMixed => "unsupported_retention_mixed",
    RetentionWriters => "unsupported_retention_writers",
    PinnedRootsDefinitions => "unsupported_pinned_roots_definitions",
    PinnedRootsFormal => "unsupported_pinned_roots_formal",
    PinnedRootsValue => "unsupported_pinned_roots_value",
    PinnedRootsWriter => "unsupported_pinned_roots_writer",
}

impl AuthoredCounter {
    /// Counts a failing authored stage. Ancestors may report it again as it propagates;
    /// the final lattice counters, not the sum of these reasons, count functions.
    #[inline]
    pub(crate) fn unsupported<T>(self) -> Option<T> {
        #[cfg(feature = "benchmark_counters")]
        increment_frontend_counter(FrontendCounter::BorrowAuthored(self));
        None
    }
}

/// Stable local benchmark counters grouped by the compiler stage that owns the work.
///
/// These counters are diagnostic evidence for benchmark reports. They deliberately stay in one
/// enum so the logging path has one current implementation and metric names remain stable.
#[derive(Clone, Copy)]
pub(crate) enum FrontendCounter {
    // Stage 0 and per-file preparation volume.
    ModuleCount,
    SourceFileCount,
    SourceByteCount,
    PreparedFileCount,
    FilePreparationPassCount,
    TokenCount,
    HeaderCount,
    PathSyntaxRowCount,
    DependencyClauseCount,
    DependencySelectionCount,
    ResolvedSourcePackageClauseCount,
    ResolvedProviderClauseCount,
    BoundNamespaceClauseCount,
    BoundSelectedNameCount,
    // Structural zero: Stage 0 consumes retained clause facts, so a raw token rescan
    // is unrepresentable. The counter exists so benchmark summaries can assert zero.
    #[allow(dead_code)]
    TokenRescanCount,
    TopLevelDeclarationCount,
    ModuleCompilationSerialCount,
    // Retained for benchmark-history schema stability while boundary generated-function
    // publication keeps module jobs serial. File preparation still uses Rayon independently.
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    ModuleCompilationParallelTaskCount,
    FilePreparationSerialModuleCount,
    FilePreparationParallelModuleCount,
    FilePreparationStrategySmallSerialCount,
    FilePreparationStrategyByteThresholdSerialCount,
    FilePreparationStrategyParallelCount,
    FilePreparationStrategyParallelPerFileCount,
    FilePreparationStrategyChunkedCount,
    FilePreparationInputFileCount,
    FilePreparationInputByteCount,
    FilePreparationResultMergeCount,
    FilePreparationIdentityRemapCount,
    FilePreparationNonIdentityRemapCount,
    Stage0SourceCacheHitCount,
    Stage0SourceCacheMissCount,
    Stage0ParallelSourceLoadCount,
    Stage0SerialSourceLoadCount,
    Stage0SourceBytesLoaded,

    // Dependency sorting volume.
    DependencyHeaderCount,
    DependencyEdgeCount,
    DependencyVisitCount,

    // AST construction and compile-time evaluation volume.
    AstHeaderCount,
    AstFunctionCount,
    AstStructCount,
    AstChoiceCount,
    AstConstantCount,
    AstTraitDeclarationCount,
    AstTraitConformanceCount,
    AstReceiverMethodCount,
    AstGenericTemplateCount,
    AstGenericInstanceCount,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    AstFunctionBodyRootCount,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    AstStartBodyRootCount,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    AstConstTemplateFoldedCount,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    AstRootScopeArenaCount,
    ConstantFoldAttemptCount,
    ConstantFoldSuccessCount,
    TemplateCount,
    ConstTemplateCount,
    RuntimeTemplateCount,
    // Defined with the module-local resource table. It starts counting when AST resource
    // classification interns its first origin.
    #[allow(dead_code)]
    ResourceOriginCount,

    // HIR and borrow-validation volume.
    PublicFoldedValueConversions,
    HirStaticBoolIfNodes,
    HirRuntimeIfNodes,
    #[cfg(feature = "benchmark_counters")]
    HirBlockCount,
    #[cfg(feature = "benchmark_counters")]
    HirStatementCount,
    #[cfg(feature = "benchmark_counters")]
    HirFunctionCount,
    #[cfg(feature = "benchmark_counters")]
    HirAuthoredProjectedPins,
    #[cfg(feature = "benchmark_counters")]
    HirAuthoredSharedPins,
    #[cfg(feature = "benchmark_counters")]
    HirAuthoredWholeStarts,
    #[cfg(feature = "benchmark_counters")]
    HirAuthoredStagedValues,
    // Dense store allocation observations, recorded at the final structural freeze.
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    EstimatedHirExpressions,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    EstimatedHirValueItems,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    HirExpressionCount,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    HirExpressionInitialCapacity,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    HirExpressionGrowthEvents,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    HirExpressionConstructionCapacity,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    HirExpressionFrozenCapacity,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    HirValueItemCount,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    HirValueItemInitialCapacity,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    HirValueItemGrowthEvents,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    HirValueItemConstructionCapacity,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    HirValueItemFrozenCapacity,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    HirSideStoreGrowthEvents,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    HirStoreConstructionBytes,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    HirStoreFrozenBytes,
    BorrowFunctionCount,
    BorrowBlockCount,
    BorrowConflictCheckCount,
    BorrowStateSnapshotCount,
    BorrowStatementVisitCount,
    BorrowTerminatorVisitCount,
    BorrowWorklistIterationCount,
    BorrowStateJoinCount,
    BorrowPlaceAccessCount,
    BorrowStatementFactCount,
    BorrowTerminatorFactCount,
    BorrowValueFactCount,
    #[cfg(feature = "benchmark_counters")]
    BorrowFirstExtractions,
    #[cfg(feature = "benchmark_counters")]
    BorrowDirtyReextractions,
    #[cfg(feature = "benchmark_counters")]
    BorrowDependencyRevisits,
    BorrowAllocationAdmissions,
    BorrowAllocationSeals,
    /// Receiver preflights attempted, including candidate admission failures.
    BorrowAllocationPreflights,
    /// Candidate posts compared against a live boundary witness.
    BorrowAllocationWitnessAttempts,
    /// Candidate alternatives and complete-witness certificate entries inspected.
    BorrowAllocationJointBranches,
    /// Factors inspected while building incidence, scoping rows or walking sealed proofs.
    BorrowAllocationFactorVisits,
    /// Exact transfer-bottom evaluations, never used for a sealed notification.
    #[cfg(feature = "benchmark_counters")]
    BorrowAllocationExactBottomChecks,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexRebuildFunctions,
    #[cfg(feature = "benchmark_counters")]
    BorrowMatcherGuardTests,
    #[cfg(feature = "benchmark_counters")]
    BorrowMatcherProductVisits,
    #[cfg(feature = "benchmark_counters")]
    BorrowCapturePostVisits,
    #[cfg(feature = "benchmark_counters")]
    BorrowEntryGuardPresentations,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredExitAttempts,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredExitPosts,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredCutAlternatives,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredCutRebases,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredExitReachGrowth,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredLoadDormantOpaqueSlot,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredLoadDormantOwnSlot,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredLoadUnmappedBindingLink,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredLoadUnmappedBindingProjection,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredLoadMutatedBinding,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredLoadUnmappedReplacement,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredLoadMutatedReplacement,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredLoadUnprovedRetained,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredLoadInvalidScalarProjection,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredPermissionCongruentCell,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthoredPinUnmappedEdge,
    #[cfg(feature = "benchmark_counters")]
    BorrowAuthored(AuthoredCounter),
    #[cfg(feature = "benchmark_counters")]
    BorrowProjectionAdjacencyVisits,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexEntryPorts,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexAccessIncidences,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexReachIncidences,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexSelectorIncidences,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexCompatibilityCandidates,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexSupportCandidates,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexReverseVisits,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexWriterLookups,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexWriterEdges,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexWriterIdentities,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexBindingAttempts,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexBindingEvidence,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexJointAttempts,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexJointEvidence,
    #[cfg(feature = "benchmark_counters")]
    BorrowIndexJointCoverage,
    BorrowArgumentPlansScanned,
    BorrowOptionalTransferCandidatesBeforeEligibility,
    BorrowOptionalTransferCandidatesAfterEligibility,
    BorrowOverlapCalls,
    BorrowOperandIndexKeys,
    BorrowOperandPostingRows,
    BorrowOperandSharingRows,
    BorrowOperandReachRows,
    BorrowReachIndexMaintenanceRows,
    BorrowPublisherGroupRowsInspected,
    BorrowPublisherGroupRowsMoved,
    BorrowRetirementWrapperRows,
    BorrowRetirementCellRows,
    BorrowRetirementAllocationRows,
    BorrowRetirementLocalRows,
    #[cfg(feature = "benchmark_counters")]
    BorrowValidationRowsCloned,
    #[cfg(feature = "benchmark_counters")]
    BorrowValidationRowsJoined,
    #[cfg(feature = "benchmark_counters")]
    BorrowValidationDenseLayoutSlots,
    BorrowOptionalTransferOverlapCalls,
    BorrowEntryRoleAlternativeRuns,
    BorrowEntryRoleAlternativeBlockVisits,
    BorrowEntryIdentityAlternativeRuns,
    BorrowEntryIdentityAlternativeBlockVisits,
    ConvergenceInitialBaseBorrowPasses,
    ConvergenceBaseBorrowPasses,
    ConvergenceGeneratedSidecarBorrowPasses,
    ConvergenceSummaryComparisons,
    ConvergenceSummaryChanges,

    // Implementation-pressure counters from shared frontend data structures.
    TypeEnvironmentFieldsForQueries,
    TypeEnvironmentFieldsReturned,
    TypeEnvironmentVariantsForQueries,
    TypeEnvironmentVariantsReturned,
    TypeEnvironmentSubstituteTypeIdCalls,
    GenericSubstitutionKeyBuilds,
    GenericSubstitutionKeySortedPairs,
    TypeEnvironmentSubstitutionCacheLookups,
    TypeEnvironmentSubstitutionCacheHits,
    TypeEnvironmentSubstitutionCacheMisses,
    TypeCompatibilityCacheLookups,
    TypeCompatibilityCacheHits,
    TypeCompatibilityCacheMisses,
    StringTableFullClones,
    StringTableForkSourceBaseCopies,
    StringTableMergeFromSourceEntriesScanned,
    StringTableDeltaMergeCalls,
    StringTableDeltaEntriesScanned,
    // These identity/non-identity counters are emitted only by explicit
    // benchmark-counter identity scans so default builds avoid extra remap
    // traversal cost.
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    StringTableDeltaIdentityRemaps,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    StringTableDeltaNonIdentityRemaps,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    StringTableDeltaNonIdentityEntries,
    // Path-table fork/merge volume. Node count totals interned nodes
    // including ROOT; max depth is a gauge updated on intern via fetch_max.
    PathNodeCount,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    PathTableCopyCount,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    PathTableCopyNodeRows,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    PathTableCopyBytes,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    PathMaxDepth,
    PathDeltaMergeCalls,
    PathDeltaEntriesScanned,
    PathDeltaIdentityRemaps,
    PathDeltaNonIdentityRemaps,
    PathDeltaNonIdentityEntries,
    ModuleRemapStringIdsCalls,
    FilePrepareOutputRemapCalls,
    FilePrepareErrorRemapCalls,
    AlreadyGlobalPreparedOutputRemapSkipCount,
    PreparedFileInvariantValidationCount,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    FilePrepareNonIdentityPayloadRemaps,

    // Arena capacity-estimate counters.
    EstimatedScopeFrames,
    ActualScopeFrames,
    ScopeArenaCapacity,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    ScopeFrameEstimateToActualBasisPoints,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    ScopeArenaCapacityToActualBasisPoints,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    ScopeFrameUnderEstimateCount,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    ScopeFrameOverEstimateCount,
    CappedCapacityEstimates,

    // External package metadata clone-pressure counters.
    ExternalPackageRegistryCloneCount,
    ExternalPackageDefinitionCloneCount,
    ExternalFunctionDefinitionCloneCount,
    ExternalSymbolPathCloneCount,
    ExternalAbiParameterCloneCount,
    // Owning-pass traffic, never observer traversal. Clone counters cover the
    // named sites only, not every expression clone or recursively copied bytes.
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusAstValidationExpressionExpansions,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusHirLowerExpressionEntries,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusConstantFoldEntries,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusFoldOutcomeFolded,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusFoldOutcomeRuntime,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusFoldOutcomeTextUnavailable,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCastFoldAttempts,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusDefaultApplicationClones,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusParameterDefaultViewClones,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusConstructorFieldViewsCreated,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCallKnownTypeCompatibilityAttempts,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusGenericCallAndMaterialisationSignatureSubstitutions,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusHirScalarPayloadCopiesSampled,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusHirNumberPayloadClonesSampled,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusHirStructuralPiecesClonesSampled,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCallFunctionEntries,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCallFunctionDefaultFills,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCallStructConstructorEntries,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCallStructConstructorDefaultFills,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCallChoiceConstructorEntries,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCallChoiceConstructorDefaultFills,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCallReceiverMethodEntries,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCallReceiverMethodDefaultFills,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCallBuiltinMemberEntries,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCallBuiltinMemberDefaultFills,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCallHostFunctionEntries,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCallHostFunctionDefaultFills,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCallAssertionEntries,
    #[cfg_attr(not(feature = "benchmark_counters"), allow(dead_code))]
    CensusCallAssertionDefaultFills,
}

#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::compiler_messages::compiler_dev_logging::log_benchmark_counter;

#[cfg(feature = "benchmark_counters")]
mod detailed {
    use super::{AuthoredCounter, FrontendCounter, log_benchmark_counter};
    #[cfg(test)]
    use std::cell::Cell;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static AUTHORED_COUNTERS: [AtomicUsize; AuthoredCounter::ALL.len()] =
        [const { AtomicUsize::new(0) }; AuthoredCounter::ALL.len()];

    static TYPE_ENVIRONMENT_FIELDS_FOR_QUERIES: AtomicUsize = AtomicUsize::new(0);
    static TYPE_ENVIRONMENT_FIELDS_RETURNED: AtomicUsize = AtomicUsize::new(0);
    static TYPE_ENVIRONMENT_VARIANTS_FOR_QUERIES: AtomicUsize = AtomicUsize::new(0);
    static TYPE_ENVIRONMENT_VARIANTS_RETURNED: AtomicUsize = AtomicUsize::new(0);
    static TYPE_ENVIRONMENT_SUBSTITUTE_TYPE_ID_CALLS: AtomicUsize = AtomicUsize::new(0);
    static GENERIC_SUBSTITUTION_KEY_BUILDS: AtomicUsize = AtomicUsize::new(0);
    static GENERIC_SUBSTITUTION_KEY_SORTED_PAIRS: AtomicUsize = AtomicUsize::new(0);
    static PUBLIC_FOLDED_VALUE_CONVERSIONS: AtomicUsize = AtomicUsize::new(0);
    static HIR_STATIC_BOOL_IF_NODES: AtomicUsize = AtomicUsize::new(0);
    static HIR_RUNTIME_IF_NODES: AtomicUsize = AtomicUsize::new(0);
    static TYPE_ENVIRONMENT_SUBSTITUTION_CACHE_LOOKUPS: AtomicUsize = AtomicUsize::new(0);
    static TYPE_ENVIRONMENT_SUBSTITUTION_CACHE_HITS: AtomicUsize = AtomicUsize::new(0);
    static TYPE_ENVIRONMENT_SUBSTITUTION_CACHE_MISSES: AtomicUsize = AtomicUsize::new(0);
    static TYPE_COMPATIBILITY_CACHE_LOOKUPS: AtomicUsize = AtomicUsize::new(0);
    static TYPE_COMPATIBILITY_CACHE_HITS: AtomicUsize = AtomicUsize::new(0);
    static TYPE_COMPATIBILITY_CACHE_MISSES: AtomicUsize = AtomicUsize::new(0);
    static STRING_TABLE_FULL_CLONES: AtomicUsize = AtomicUsize::new(0);
    static STRING_TABLE_FORK_SOURCE_BASE_COPIES: AtomicUsize = AtomicUsize::new(0);
    static STRING_TABLE_MERGE_FROM_SOURCE_ENTRIES_SCANNED: AtomicUsize = AtomicUsize::new(0);
    static MODULE_REMAP_STRING_IDS_CALLS: AtomicUsize = AtomicUsize::new(0);
    static ESTIMATED_SCOPE_FRAMES: AtomicUsize = AtomicUsize::new(0);
    static ACTUAL_SCOPE_FRAMES: AtomicUsize = AtomicUsize::new(0);
    static SCOPE_ARENA_CAPACITY: AtomicUsize = AtomicUsize::new(0);
    static SCOPE_FRAME_ESTIMATE_TO_ACTUAL_BASIS_POINTS: AtomicUsize = AtomicUsize::new(0);
    static SCOPE_ARENA_CAPACITY_TO_ACTUAL_BASIS_POINTS: AtomicUsize = AtomicUsize::new(0);
    static SCOPE_FRAME_UNDER_ESTIMATE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static SCOPE_FRAME_OVER_ESTIMATE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static CAPPED_CAPACITY_ESTIMATES: AtomicUsize = AtomicUsize::new(0);
    static EXTERNAL_PACKAGE_REGISTRY_CLONE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static EXTERNAL_PACKAGE_DEFINITION_CLONE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static EXTERNAL_FUNCTION_DEFINITION_CLONE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static EXTERNAL_SYMBOL_PATH_CLONE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static EXTERNAL_ABI_PARAMETER_CLONE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static MODULE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static SOURCE_FILE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static SOURCE_BYTE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static PREPARED_FILE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARATION_PASS_COUNT: AtomicUsize = AtomicUsize::new(0);
    static TOKEN_COUNT: AtomicUsize = AtomicUsize::new(0);
    static HEADER_COUNT: AtomicUsize = AtomicUsize::new(0);
    static PATH_SYNTAX_ROW_COUNT: AtomicUsize = AtomicUsize::new(0);
    static DEPENDENCY_CLAUSE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static DEPENDENCY_SELECTION_COUNT: AtomicUsize = AtomicUsize::new(0);
    static RESOLVED_SOURCE_PACKAGE_CLAUSE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static RESOLVED_PROVIDER_CLAUSE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BOUND_NAMESPACE_CLAUSE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BOUND_SELECTED_NAME_COUNT: AtomicUsize = AtomicUsize::new(0);
    static TOKEN_RESCAN_COUNT: AtomicUsize = AtomicUsize::new(0);
    static TOP_LEVEL_DECLARATION_COUNT: AtomicUsize = AtomicUsize::new(0);
    static MODULE_COMPILATION_SERIAL_COUNT: AtomicUsize = AtomicUsize::new(0);
    static MODULE_COMPILATION_PARALLEL_TASK_COUNT: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARATION_SERIAL_MODULE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARATION_PARALLEL_MODULE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARATION_STRATEGY_SMALL_SERIAL_COUNT: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARATION_STRATEGY_BYTE_THRESHOLD_SERIAL_COUNT: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARATION_STRATEGY_PARALLEL_COUNT: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARATION_STRATEGY_PARALLEL_PER_FILE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARATION_STRATEGY_CHUNKED_COUNT: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARATION_INPUT_FILE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARATION_INPUT_BYTE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARATION_RESULT_MERGE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARATION_IDENTITY_REMAP_COUNT: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARATION_NON_IDENTITY_REMAP_COUNT: AtomicUsize = AtomicUsize::new(0);
    static STAGE0_SOURCE_CACHE_HIT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static STAGE0_SOURCE_CACHE_MISS_COUNT: AtomicUsize = AtomicUsize::new(0);
    static STAGE0_PARALLEL_SOURCE_LOAD_COUNT: AtomicUsize = AtomicUsize::new(0);
    static STAGE0_SERIAL_SOURCE_LOAD_COUNT: AtomicUsize = AtomicUsize::new(0);
    static STAGE0_SOURCE_BYTES_LOADED: AtomicUsize = AtomicUsize::new(0);
    static DEPENDENCY_HEADER_COUNT: AtomicUsize = AtomicUsize::new(0);
    static DEPENDENCY_EDGE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static DEPENDENCY_VISIT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static AST_HEADER_COUNT: AtomicUsize = AtomicUsize::new(0);
    static AST_FUNCTION_COUNT: AtomicUsize = AtomicUsize::new(0);
    static AST_STRUCT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static AST_CHOICE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static AST_CONSTANT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static AST_TRAIT_DECLARATION_COUNT: AtomicUsize = AtomicUsize::new(0);
    static AST_TRAIT_CONFORMANCE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static AST_RECEIVER_METHOD_COUNT: AtomicUsize = AtomicUsize::new(0);
    static AST_GENERIC_TEMPLATE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static AST_GENERIC_INSTANCE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static AST_FUNCTION_BODY_ROOT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static AST_START_BODY_ROOT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static AST_CONST_TEMPLATE_FOLDED_COUNT: AtomicUsize = AtomicUsize::new(0);
    static AST_ROOT_SCOPE_ARENA_COUNT: AtomicUsize = AtomicUsize::new(0);
    static CONSTANT_FOLD_ATTEMPT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static CONSTANT_FOLD_SUCCESS_COUNT: AtomicUsize = AtomicUsize::new(0);
    static TEMPLATE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static CONST_TEMPLATE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static RUNTIME_TEMPLATE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static RESOURCE_ORIGIN_COUNT: AtomicUsize = AtomicUsize::new(0);
    static HIR_BLOCK_COUNT: AtomicUsize = AtomicUsize::new(0);
    static HIR_STATEMENT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static HIR_FUNCTION_COUNT: AtomicUsize = AtomicUsize::new(0);
    static HIR_AUTHORED_PROJECTED_PINS: AtomicUsize = AtomicUsize::new(0);
    static HIR_AUTHORED_SHARED_PINS: AtomicUsize = AtomicUsize::new(0);
    static HIR_AUTHORED_WHOLE_STARTS: AtomicUsize = AtomicUsize::new(0);
    static HIR_AUTHORED_STAGED_VALUES: AtomicUsize = AtomicUsize::new(0);
    static ESTIMATED_HIR_EXPRESSIONS: AtomicUsize = AtomicUsize::new(0);
    static ESTIMATED_HIR_VALUE_ITEMS: AtomicUsize = AtomicUsize::new(0);
    static HIR_EXPRESSION_COUNT: AtomicUsize = AtomicUsize::new(0);
    static HIR_EXPRESSION_INITIAL_CAPACITY: AtomicUsize = AtomicUsize::new(0);
    static HIR_EXPRESSION_GROWTH_EVENTS: AtomicUsize = AtomicUsize::new(0);
    static HIR_EXPRESSION_CONSTRUCTION_CAPACITY: AtomicUsize = AtomicUsize::new(0);
    static HIR_EXPRESSION_FROZEN_CAPACITY: AtomicUsize = AtomicUsize::new(0);
    static HIR_VALUE_ITEM_COUNT: AtomicUsize = AtomicUsize::new(0);
    static HIR_VALUE_ITEM_INITIAL_CAPACITY: AtomicUsize = AtomicUsize::new(0);
    static HIR_VALUE_ITEM_GROWTH_EVENTS: AtomicUsize = AtomicUsize::new(0);
    static HIR_VALUE_ITEM_CONSTRUCTION_CAPACITY: AtomicUsize = AtomicUsize::new(0);
    static HIR_VALUE_ITEM_FROZEN_CAPACITY: AtomicUsize = AtomicUsize::new(0);
    static HIR_SIDE_STORE_GROWTH_EVENTS: AtomicUsize = AtomicUsize::new(0);
    static HIR_STORE_CONSTRUCTION_BYTES: AtomicUsize = AtomicUsize::new(0);
    static HIR_STORE_FROZEN_BYTES: AtomicUsize = AtomicUsize::new(0);
    static BORROW_FUNCTION_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_BLOCK_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_CONFLICT_CHECK_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_STATE_SNAPSHOT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_STATEMENT_VISIT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_TERMINATOR_VISIT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_WORKLIST_ITERATION_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_STATE_JOIN_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_PLACE_ACCESS_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_STATEMENT_FACT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_TERMINATOR_FACT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_VALUE_FACT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_FIRST_EXTRACTIONS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_DIRTY_REEXTRACTIONS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_DEPENDENCY_REVISITS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_ALLOCATION_ADMISSIONS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_ALLOCATION_SEALS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_ALLOCATION_PREFLIGHTS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_ALLOCATION_WITNESS_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_ALLOCATION_JOINT_BRANCHES: AtomicUsize = AtomicUsize::new(0);
    static BORROW_ALLOCATION_FACTOR_VISITS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_ALLOCATION_EXACT_BOTTOM_CHECKS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_REBUILD_FUNCTIONS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_MATCHER_GUARD_TESTS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_MATCHER_PRODUCT_VISITS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_CAPTURE_POST_VISITS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_ENTRY_GUARD_PRESENTATIONS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_PROJECTION_ADJACENCY_VISITS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_ENTRY_PORTS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_ACCESS_INCIDENCES: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_REACH_INCIDENCES: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_SELECTOR_INCIDENCES: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_COMPATIBILITY_CANDIDATES: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_SUPPORT_CANDIDATES: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_REVERSE_VISITS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_WRITER_LOOKUPS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_WRITER_EDGES: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_WRITER_IDENTITIES: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_BINDING_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_BINDING_EVIDENCE: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_JOINT_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_JOINT_EVIDENCE: AtomicUsize = AtomicUsize::new(0);
    static BORROW_INDEX_JOINT_COVERAGE: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_EXIT_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_EXIT_POSTS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_CUT_ALTERNATIVES: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_CUT_REBASES: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_EXIT_REACH_GROWTH: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_LOAD_DORMANT_OPAQUE_SLOT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_LOAD_DORMANT_OWN_SLOT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_LOAD_UNMAPPED_BINDING_LINK: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_LOAD_UNMAPPED_BINDING_PROJECTION: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_LOAD_MUTATED_BINDING: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_LOAD_UNMAPPED_REPLACEMENT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_LOAD_MUTATED_REPLACEMENT: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_LOAD_UNPROVED_RETAINED: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_LOAD_INVALID_SCALAR_PROJECTION: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_PERMISSION_CONGRUENT_CELL: AtomicUsize = AtomicUsize::new(0);
    static BORROW_AUTHORED_PIN_UNMAPPED_EDGE: AtomicUsize = AtomicUsize::new(0);
    static BORROW_ARGUMENT_PLANS_SCANNED: AtomicUsize = AtomicUsize::new(0);
    static BORROW_OPTIONAL_TRANSFER_CANDIDATES_BEFORE_ELIGIBILITY: AtomicUsize =
        AtomicUsize::new(0);
    static BORROW_OPTIONAL_TRANSFER_CANDIDATES_AFTER_ELIGIBILITY: AtomicUsize = AtomicUsize::new(0);
    static BORROW_OVERLAP_CALLS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_OPERAND_INDEX_KEYS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_OPERAND_POSTING_ROWS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_OPERAND_SHARING_ROWS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_OPERAND_REACH_ROWS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_REACH_INDEX_MAINTENANCE_ROWS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_PUBLISHER_GROUP_ROWS_INSPECTED: AtomicUsize = AtomicUsize::new(0);
    static BORROW_PUBLISHER_GROUP_ROWS_MOVED: AtomicUsize = AtomicUsize::new(0);
    static BORROW_RETIREMENT_WRAPPER_ROWS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_RETIREMENT_CELL_ROWS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_RETIREMENT_ALLOCATION_ROWS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_RETIREMENT_LOCAL_ROWS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_VALIDATION_ROWS_CLONED: AtomicUsize = AtomicUsize::new(0);
    static BORROW_VALIDATION_ROWS_JOINED: AtomicUsize = AtomicUsize::new(0);
    static BORROW_VALIDATION_DENSE_LAYOUT_SLOTS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_OPTIONAL_TRANSFER_OVERLAP_CALLS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_ENTRY_ROLE_ALTERNATIVE_RUNS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_ENTRY_ROLE_ALTERNATIVE_BLOCK_VISITS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_ENTRY_IDENTITY_ALTERNATIVE_RUNS: AtomicUsize = AtomicUsize::new(0);
    static BORROW_ENTRY_IDENTITY_ALTERNATIVE_BLOCK_VISITS: AtomicUsize = AtomicUsize::new(0);
    static CONVERGENCE_INITIAL_BASE_BORROW_PASSES: AtomicUsize = AtomicUsize::new(0);
    static CONVERGENCE_BASE_BORROW_PASSES: AtomicUsize = AtomicUsize::new(0);
    static CONVERGENCE_GENERATED_SIDECAR_BORROW_PASSES: AtomicUsize = AtomicUsize::new(0);
    static CONVERGENCE_SUMMARY_COMPARISONS: AtomicUsize = AtomicUsize::new(0);
    static CONVERGENCE_SUMMARY_CHANGES: AtomicUsize = AtomicUsize::new(0);
    static STRING_TABLE_DELTA_MERGE_CALLS: AtomicUsize = AtomicUsize::new(0);
    static STRING_TABLE_DELTA_ENTRIES_SCANNED: AtomicUsize = AtomicUsize::new(0);
    static STRING_TABLE_DELTA_IDENTITY_REMAPS: AtomicUsize = AtomicUsize::new(0);
    static STRING_TABLE_DELTA_NON_IDENTITY_REMAPS: AtomicUsize = AtomicUsize::new(0);
    static STRING_TABLE_DELTA_NON_IDENTITY_ENTRIES: AtomicUsize = AtomicUsize::new(0);
    static PATH_NODE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static PATH_TABLE_COPY_COUNT: AtomicUsize = AtomicUsize::new(0);
    static PATH_TABLE_COPY_NODE_ROWS: AtomicUsize = AtomicUsize::new(0);
    static PATH_TABLE_COPY_BYTES: AtomicUsize = AtomicUsize::new(0);
    static PATH_MAX_DEPTH: AtomicUsize = AtomicUsize::new(0);
    static PATH_DELTA_MERGE_CALLS: AtomicUsize = AtomicUsize::new(0);
    static PATH_DELTA_ENTRIES_SCANNED: AtomicUsize = AtomicUsize::new(0);
    static PATH_DELTA_IDENTITY_REMAPS: AtomicUsize = AtomicUsize::new(0);
    static PATH_DELTA_NON_IDENTITY_REMAPS: AtomicUsize = AtomicUsize::new(0);
    static PATH_DELTA_NON_IDENTITY_ENTRIES: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARE_OUTPUT_REMAP_CALLS: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARE_ERROR_REMAP_CALLS: AtomicUsize = AtomicUsize::new(0);
    static ALREADY_GLOBAL_PREPARED_OUTPUT_REMAP_SKIP_COUNT: AtomicUsize = AtomicUsize::new(0);
    static PREPARED_FILE_INVARIANT_VALIDATION_COUNT: AtomicUsize = AtomicUsize::new(0);
    static FILE_PREPARE_NON_IDENTITY_PAYLOAD_REMAPS: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_AST_VALIDATION_EXPRESSION_EXPANSIONS: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_HIR_LOWER_EXPRESSION_ENTRIES: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CONSTANT_FOLD_ENTRIES: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_FOLD_OUTCOME_FOLDED: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_FOLD_OUTCOME_RUNTIME: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_FOLD_OUTCOME_TEXT_UNAVAILABLE: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CAST_FOLD_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_DEFAULT_APPLICATION_CLONES: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_PARAMETER_DEFAULT_VIEW_CLONES: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CONSTRUCTOR_FIELD_VIEWS_CREATED: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CALL_KNOWN_TYPE_COMPATIBILITY_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_GENERIC_CALL_AND_MATERIALISATION_SIGNATURE_SUBSTITUTIONS: AtomicUsize =
        AtomicUsize::new(0);
    static CENSUS_HIR_SCALAR_PAYLOAD_COPIES_SAMPLED: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_HIR_NUMBER_PAYLOAD_CLONES_SAMPLED: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_HIR_STRUCTURAL_PIECES_CLONES_SAMPLED: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CALL_FUNCTION_ENTRIES: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CALL_FUNCTION_DEFAULT_FILLS: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CALL_STRUCT_CONSTRUCTOR_ENTRIES: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CALL_STRUCT_CONSTRUCTOR_DEFAULT_FILLS: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CALL_CHOICE_CONSTRUCTOR_ENTRIES: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CALL_CHOICE_CONSTRUCTOR_DEFAULT_FILLS: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CALL_RECEIVER_METHOD_ENTRIES: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CALL_RECEIVER_METHOD_DEFAULT_FILLS: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CALL_BUILTIN_MEMBER_ENTRIES: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CALL_BUILTIN_MEMBER_DEFAULT_FILLS: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CALL_HOST_FUNCTION_ENTRIES: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CALL_HOST_FUNCTION_DEFAULT_FILLS: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CALL_ASSERTION_ENTRIES: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CALL_ASSERTION_DEFAULT_FILLS: AtomicUsize = AtomicUsize::new(0);
    #[cfg(test)]
    thread_local! {
        /// Whether this test thread is intentionally capturing instrumentation counters.
        ///
        /// WHAT: exact counter tests opt in before mutating the process-global
        ///      frontend counter atomics or logging counters into a collection session.
        /// WHY: most unit tests compile frontend snippets under `benchmark_counters`
        ///      without caring about counters. Letting those unrelated tests update
        ///      the same atomics, or log their AST counters into the shared collector,
        ///      makes exact assertions race under parallel `cargo test`.
        static TEST_COUNTER_CAPTURE_ACTIVE: Cell<bool> = const { Cell::new(false) };
    }

    /// Gated on `timers` as well as this module's `benchmark_counters` because every test that
    /// opts in also opens a timing session through `start_benchmark_collection`, which only
    /// exists with `timers`. Without the extra gate the counters-only lane compiles a guard no
    /// caller in that configuration can reach, and reports it as dead code.
    #[cfg(all(test, feature = "timers"))]
    pub(crate) struct CounterTestCaptureGuard {
        previous: bool,
    }

    #[cfg(all(test, feature = "timers"))]
    impl Drop for CounterTestCaptureGuard {
        fn drop(&mut self) {
            TEST_COUNTER_CAPTURE_ACTIVE.with(|active| active.set(self.previous));
        }
    }

    #[cfg(all(test, feature = "timers"))]
    pub(crate) fn capture_counters_for_test() -> CounterTestCaptureGuard {
        let previous = TEST_COUNTER_CAPTURE_ACTIVE.with(|active| {
            let previous = active.get();
            active.set(true);
            previous
        });

        CounterTestCaptureGuard { previous }
    }

    pub(crate) fn reset_frontend_counters() {
        // Under test, ignore callers whose thread has not opted into capture so an
        // unrelated compile test cannot wipe counters a guarded test owns.
        #[cfg(test)]
        if !test_counter_capture_active() {
            return;
        }

        for counter in counters() {
            atomic_counter(counter).store(0, Ordering::Relaxed);
        }
    }

    pub(crate) fn increment_frontend_counter(counter: FrontendCounter) {
        add_frontend_counter(counter, 1);
    }

    pub(crate) fn add_frontend_counter(counter: FrontendCounter, amount: usize) {
        add_frontend_counter_lazy(counter, || amount);
    }

    pub(crate) fn add_frontend_counter_lazy(
        counter: FrontendCounter,
        amount: impl FnOnce() -> usize,
    ) {
        if frontend_counters_active() {
            atomic_counter(counter).fetch_add(amount(), Ordering::Relaxed);
        }
    }

    #[inline]
    pub(crate) fn frontend_counters_active() -> bool {
        // Preserve explicit test capture, including direct reads of the counter atomics.
        #[cfg(test)]
        {
            test_counter_capture_active()
        }
        #[cfg(not(test))]
        {
            crate::timing_counters_active!()
        }
    }

    pub(crate) fn record_path_table_copy(node_rows: usize, bytes: usize) {
        increment_frontend_counter(FrontendCounter::PathTableCopyCount);
        add_frontend_counter(FrontendCounter::PathTableCopyNodeRows, node_rows);
        add_frontend_counter(FrontendCounter::PathTableCopyBytes, bytes);
    }

    /// Read a batch of counters directly, for focused merge-rejection counter tests.
    #[cfg(all(test, feature = "timers"))]
    pub(crate) fn frontend_counter_test_values(counters: &[FrontendCounter]) -> Vec<usize> {
        counters
            .iter()
            .map(|&counter| atomic_counter(counter).load(Ordering::Relaxed))
            .collect()
    }

    pub(crate) fn record_path_max_depth(depth: u32) {
        if frontend_counters_active() {
            atomic_counter(FrontendCounter::PathMaxDepth)
                .fetch_max(depth as usize, Ordering::Relaxed);
        }
    }

    pub(crate) fn log_frontend_counters() {
        if !frontend_counters_active() {
            return;
        }

        // With timers, counter call sites record only — stable MOTH_BENCH counter
        // lines and any human counter summary are emitted from the drained
        // snapshot after the command total. Without timers, log_benchmark_counter
        // emits directly.
        update_scope_capacity_derived_counters();

        for counter in counters() {
            let value = counter_value(counter);
            log_benchmark_counter(counter_metric_name(counter), value as f64);
        }
    }

    fn counters() -> impl Iterator<Item = FrontendCounter> {
        all_counters().iter().copied().chain(
            AuthoredCounter::ALL
                .iter()
                .copied()
                .map(FrontendCounter::BorrowAuthored),
        )
    }

    fn all_counters() -> &'static [FrontendCounter] {
        &[
            FrontendCounter::ModuleCount,
            FrontendCounter::SourceFileCount,
            FrontendCounter::SourceByteCount,
            FrontendCounter::PreparedFileCount,
            FrontendCounter::FilePreparationPassCount,
            FrontendCounter::TokenCount,
            FrontendCounter::HeaderCount,
            FrontendCounter::PathSyntaxRowCount,
            FrontendCounter::DependencyClauseCount,
            FrontendCounter::DependencySelectionCount,
            FrontendCounter::ResolvedSourcePackageClauseCount,
            FrontendCounter::ResolvedProviderClauseCount,
            FrontendCounter::BoundNamespaceClauseCount,
            FrontendCounter::BoundSelectedNameCount,
            FrontendCounter::TokenRescanCount,
            FrontendCounter::TopLevelDeclarationCount,
            FrontendCounter::ModuleCompilationSerialCount,
            FrontendCounter::ModuleCompilationParallelTaskCount,
            FrontendCounter::FilePreparationSerialModuleCount,
            FrontendCounter::FilePreparationParallelModuleCount,
            FrontendCounter::FilePreparationStrategySmallSerialCount,
            FrontendCounter::FilePreparationStrategyByteThresholdSerialCount,
            FrontendCounter::FilePreparationStrategyParallelCount,
            FrontendCounter::FilePreparationStrategyParallelPerFileCount,
            FrontendCounter::FilePreparationStrategyChunkedCount,
            FrontendCounter::FilePreparationInputFileCount,
            FrontendCounter::FilePreparationInputByteCount,
            FrontendCounter::FilePreparationResultMergeCount,
            FrontendCounter::FilePreparationIdentityRemapCount,
            FrontendCounter::FilePreparationNonIdentityRemapCount,
            FrontendCounter::Stage0SourceCacheHitCount,
            FrontendCounter::Stage0SourceCacheMissCount,
            FrontendCounter::Stage0ParallelSourceLoadCount,
            FrontendCounter::Stage0SerialSourceLoadCount,
            FrontendCounter::Stage0SourceBytesLoaded,
            FrontendCounter::DependencyHeaderCount,
            FrontendCounter::DependencyEdgeCount,
            FrontendCounter::DependencyVisitCount,
            FrontendCounter::AstHeaderCount,
            FrontendCounter::AstFunctionCount,
            FrontendCounter::AstStructCount,
            FrontendCounter::AstChoiceCount,
            FrontendCounter::AstConstantCount,
            FrontendCounter::AstTraitDeclarationCount,
            FrontendCounter::AstTraitConformanceCount,
            FrontendCounter::AstReceiverMethodCount,
            FrontendCounter::AstGenericTemplateCount,
            FrontendCounter::AstGenericInstanceCount,
            FrontendCounter::AstFunctionBodyRootCount,
            FrontendCounter::AstStartBodyRootCount,
            FrontendCounter::AstConstTemplateFoldedCount,
            FrontendCounter::AstRootScopeArenaCount,
            FrontendCounter::ConstantFoldAttemptCount,
            FrontendCounter::ConstantFoldSuccessCount,
            FrontendCounter::TemplateCount,
            FrontendCounter::ConstTemplateCount,
            FrontendCounter::RuntimeTemplateCount,
            FrontendCounter::ResourceOriginCount,
            FrontendCounter::PublicFoldedValueConversions,
            FrontendCounter::HirStaticBoolIfNodes,
            FrontendCounter::HirRuntimeIfNodes,
            FrontendCounter::HirBlockCount,
            FrontendCounter::HirStatementCount,
            FrontendCounter::HirFunctionCount,
            FrontendCounter::HirAuthoredProjectedPins,
            FrontendCounter::HirAuthoredSharedPins,
            FrontendCounter::HirAuthoredWholeStarts,
            FrontendCounter::HirAuthoredStagedValues,
            FrontendCounter::EstimatedHirExpressions,
            FrontendCounter::EstimatedHirValueItems,
            FrontendCounter::HirExpressionCount,
            FrontendCounter::HirExpressionInitialCapacity,
            FrontendCounter::HirExpressionGrowthEvents,
            FrontendCounter::HirExpressionConstructionCapacity,
            FrontendCounter::HirExpressionFrozenCapacity,
            FrontendCounter::HirValueItemCount,
            FrontendCounter::HirValueItemInitialCapacity,
            FrontendCounter::HirValueItemGrowthEvents,
            FrontendCounter::HirValueItemConstructionCapacity,
            FrontendCounter::HirValueItemFrozenCapacity,
            FrontendCounter::HirSideStoreGrowthEvents,
            FrontendCounter::HirStoreConstructionBytes,
            FrontendCounter::HirStoreFrozenBytes,
            FrontendCounter::BorrowFunctionCount,
            FrontendCounter::BorrowBlockCount,
            FrontendCounter::BorrowConflictCheckCount,
            FrontendCounter::BorrowStateSnapshotCount,
            FrontendCounter::BorrowStatementVisitCount,
            FrontendCounter::BorrowTerminatorVisitCount,
            FrontendCounter::BorrowWorklistIterationCount,
            FrontendCounter::BorrowStateJoinCount,
            FrontendCounter::BorrowPlaceAccessCount,
            FrontendCounter::BorrowStatementFactCount,
            FrontendCounter::BorrowTerminatorFactCount,
            FrontendCounter::BorrowValueFactCount,
            FrontendCounter::BorrowFirstExtractions,
            FrontendCounter::BorrowDirtyReextractions,
            FrontendCounter::BorrowDependencyRevisits,
            FrontendCounter::BorrowAllocationAdmissions,
            FrontendCounter::BorrowAllocationSeals,
            FrontendCounter::BorrowAllocationPreflights,
            FrontendCounter::BorrowAllocationWitnessAttempts,
            FrontendCounter::BorrowAllocationJointBranches,
            FrontendCounter::BorrowAllocationFactorVisits,
            FrontendCounter::BorrowAllocationExactBottomChecks,
            FrontendCounter::BorrowIndexRebuildFunctions,
            FrontendCounter::BorrowMatcherGuardTests,
            FrontendCounter::BorrowMatcherProductVisits,
            FrontendCounter::BorrowCapturePostVisits,
            FrontendCounter::BorrowEntryGuardPresentations,
            FrontendCounter::BorrowAuthoredExitAttempts,
            FrontendCounter::BorrowAuthoredExitPosts,
            FrontendCounter::BorrowAuthoredCutAlternatives,
            FrontendCounter::BorrowAuthoredCutRebases,
            FrontendCounter::BorrowAuthoredExitReachGrowth,
            FrontendCounter::BorrowAuthoredLoadDormantOpaqueSlot,
            FrontendCounter::BorrowAuthoredLoadDormantOwnSlot,
            FrontendCounter::BorrowAuthoredLoadUnmappedBindingLink,
            FrontendCounter::BorrowAuthoredLoadUnmappedBindingProjection,
            FrontendCounter::BorrowAuthoredLoadMutatedBinding,
            FrontendCounter::BorrowAuthoredLoadUnmappedReplacement,
            FrontendCounter::BorrowAuthoredLoadMutatedReplacement,
            FrontendCounter::BorrowAuthoredLoadUnprovedRetained,
            FrontendCounter::BorrowAuthoredLoadInvalidScalarProjection,
            FrontendCounter::BorrowAuthoredPermissionCongruentCell,
            FrontendCounter::BorrowAuthoredPinUnmappedEdge,
            FrontendCounter::BorrowProjectionAdjacencyVisits,
            FrontendCounter::BorrowIndexEntryPorts,
            FrontendCounter::BorrowIndexAccessIncidences,
            FrontendCounter::BorrowIndexReachIncidences,
            FrontendCounter::BorrowIndexSelectorIncidences,
            FrontendCounter::BorrowIndexCompatibilityCandidates,
            FrontendCounter::BorrowIndexSupportCandidates,
            FrontendCounter::BorrowIndexReverseVisits,
            FrontendCounter::BorrowIndexWriterLookups,
            FrontendCounter::BorrowIndexWriterEdges,
            FrontendCounter::BorrowIndexWriterIdentities,
            FrontendCounter::BorrowIndexBindingAttempts,
            FrontendCounter::BorrowIndexBindingEvidence,
            FrontendCounter::BorrowIndexJointAttempts,
            FrontendCounter::BorrowIndexJointEvidence,
            FrontendCounter::BorrowIndexJointCoverage,
            FrontendCounter::BorrowArgumentPlansScanned,
            FrontendCounter::BorrowOptionalTransferCandidatesBeforeEligibility,
            FrontendCounter::BorrowOptionalTransferCandidatesAfterEligibility,
            FrontendCounter::BorrowOverlapCalls,
            FrontendCounter::BorrowOperandIndexKeys,
            FrontendCounter::BorrowOperandPostingRows,
            FrontendCounter::BorrowOperandSharingRows,
            FrontendCounter::BorrowOperandReachRows,
            FrontendCounter::BorrowReachIndexMaintenanceRows,
            FrontendCounter::BorrowPublisherGroupRowsInspected,
            FrontendCounter::BorrowPublisherGroupRowsMoved,
            FrontendCounter::BorrowRetirementWrapperRows,
            FrontendCounter::BorrowRetirementCellRows,
            FrontendCounter::BorrowRetirementAllocationRows,
            FrontendCounter::BorrowRetirementLocalRows,
            FrontendCounter::BorrowValidationRowsCloned,
            FrontendCounter::BorrowValidationRowsJoined,
            FrontendCounter::BorrowValidationDenseLayoutSlots,
            FrontendCounter::BorrowOptionalTransferOverlapCalls,
            FrontendCounter::BorrowEntryRoleAlternativeRuns,
            FrontendCounter::BorrowEntryRoleAlternativeBlockVisits,
            FrontendCounter::BorrowEntryIdentityAlternativeRuns,
            FrontendCounter::BorrowEntryIdentityAlternativeBlockVisits,
            FrontendCounter::ConvergenceInitialBaseBorrowPasses,
            FrontendCounter::ConvergenceBaseBorrowPasses,
            FrontendCounter::ConvergenceGeneratedSidecarBorrowPasses,
            FrontendCounter::ConvergenceSummaryComparisons,
            FrontendCounter::ConvergenceSummaryChanges,
            FrontendCounter::TypeEnvironmentFieldsForQueries,
            FrontendCounter::TypeEnvironmentFieldsReturned,
            FrontendCounter::TypeEnvironmentVariantsForQueries,
            FrontendCounter::TypeEnvironmentVariantsReturned,
            FrontendCounter::TypeEnvironmentSubstituteTypeIdCalls,
            FrontendCounter::GenericSubstitutionKeyBuilds,
            FrontendCounter::GenericSubstitutionKeySortedPairs,
            FrontendCounter::TypeEnvironmentSubstitutionCacheLookups,
            FrontendCounter::TypeEnvironmentSubstitutionCacheHits,
            FrontendCounter::TypeEnvironmentSubstitutionCacheMisses,
            FrontendCounter::TypeCompatibilityCacheLookups,
            FrontendCounter::TypeCompatibilityCacheHits,
            FrontendCounter::TypeCompatibilityCacheMisses,
            FrontendCounter::StringTableFullClones,
            FrontendCounter::StringTableForkSourceBaseCopies,
            FrontendCounter::StringTableMergeFromSourceEntriesScanned,
            FrontendCounter::StringTableDeltaMergeCalls,
            FrontendCounter::StringTableDeltaEntriesScanned,
            FrontendCounter::StringTableDeltaIdentityRemaps,
            FrontendCounter::StringTableDeltaNonIdentityRemaps,
            FrontendCounter::StringTableDeltaNonIdentityEntries,
            FrontendCounter::PathNodeCount,
            FrontendCounter::PathTableCopyCount,
            FrontendCounter::PathTableCopyNodeRows,
            FrontendCounter::PathTableCopyBytes,
            FrontendCounter::PathMaxDepth,
            FrontendCounter::PathDeltaMergeCalls,
            FrontendCounter::PathDeltaEntriesScanned,
            FrontendCounter::PathDeltaIdentityRemaps,
            FrontendCounter::PathDeltaNonIdentityRemaps,
            FrontendCounter::PathDeltaNonIdentityEntries,
            FrontendCounter::ModuleRemapStringIdsCalls,
            FrontendCounter::FilePrepareOutputRemapCalls,
            FrontendCounter::FilePrepareErrorRemapCalls,
            FrontendCounter::AlreadyGlobalPreparedOutputRemapSkipCount,
            FrontendCounter::PreparedFileInvariantValidationCount,
            FrontendCounter::FilePrepareNonIdentityPayloadRemaps,
            FrontendCounter::EstimatedScopeFrames,
            FrontendCounter::ActualScopeFrames,
            FrontendCounter::ScopeArenaCapacity,
            FrontendCounter::ScopeFrameEstimateToActualBasisPoints,
            FrontendCounter::ScopeArenaCapacityToActualBasisPoints,
            FrontendCounter::ScopeFrameUnderEstimateCount,
            FrontendCounter::ScopeFrameOverEstimateCount,
            FrontendCounter::CappedCapacityEstimates,
            FrontendCounter::ExternalPackageRegistryCloneCount,
            FrontendCounter::ExternalPackageDefinitionCloneCount,
            FrontendCounter::ExternalFunctionDefinitionCloneCount,
            FrontendCounter::ExternalSymbolPathCloneCount,
            FrontendCounter::ExternalAbiParameterCloneCount,
            FrontendCounter::CensusAstValidationExpressionExpansions,
            FrontendCounter::CensusHirLowerExpressionEntries,
            FrontendCounter::CensusConstantFoldEntries,
            FrontendCounter::CensusFoldOutcomeFolded,
            FrontendCounter::CensusFoldOutcomeRuntime,
            FrontendCounter::CensusFoldOutcomeTextUnavailable,
            FrontendCounter::CensusCastFoldAttempts,
            FrontendCounter::CensusDefaultApplicationClones,
            FrontendCounter::CensusParameterDefaultViewClones,
            FrontendCounter::CensusConstructorFieldViewsCreated,
            FrontendCounter::CensusCallKnownTypeCompatibilityAttempts,
            FrontendCounter::CensusGenericCallAndMaterialisationSignatureSubstitutions,
            FrontendCounter::CensusHirScalarPayloadCopiesSampled,
            FrontendCounter::CensusHirNumberPayloadClonesSampled,
            FrontendCounter::CensusHirStructuralPiecesClonesSampled,
            FrontendCounter::CensusCallFunctionEntries,
            FrontendCounter::CensusCallFunctionDefaultFills,
            FrontendCounter::CensusCallStructConstructorEntries,
            FrontendCounter::CensusCallStructConstructorDefaultFills,
            FrontendCounter::CensusCallChoiceConstructorEntries,
            FrontendCounter::CensusCallChoiceConstructorDefaultFills,
            FrontendCounter::CensusCallReceiverMethodEntries,
            FrontendCounter::CensusCallReceiverMethodDefaultFills,
            FrontendCounter::CensusCallBuiltinMemberEntries,
            FrontendCounter::CensusCallBuiltinMemberDefaultFills,
            FrontendCounter::CensusCallHostFunctionEntries,
            FrontendCounter::CensusCallHostFunctionDefaultFills,
            FrontendCounter::CensusCallAssertionEntries,
            FrontendCounter::CensusCallAssertionDefaultFills,
        ]
    }

    #[cfg(test)]
    pub(crate) fn test_counter_capture_active() -> bool {
        TEST_COUNTER_CAPTURE_ACTIVE.with(Cell::get)
    }

    fn atomic_counter(counter: FrontendCounter) -> &'static AtomicUsize {
        match counter {
            FrontendCounter::ModuleCount => &MODULE_COUNT,

            FrontendCounter::SourceFileCount => &SOURCE_FILE_COUNT,

            FrontendCounter::SourceByteCount => &SOURCE_BYTE_COUNT,

            FrontendCounter::PreparedFileCount => &PREPARED_FILE_COUNT,

            FrontendCounter::FilePreparationPassCount => &FILE_PREPARATION_PASS_COUNT,

            FrontendCounter::TokenCount => &TOKEN_COUNT,

            FrontendCounter::HeaderCount => &HEADER_COUNT,

            FrontendCounter::PathSyntaxRowCount => &PATH_SYNTAX_ROW_COUNT,

            FrontendCounter::DependencyClauseCount => &DEPENDENCY_CLAUSE_COUNT,

            FrontendCounter::DependencySelectionCount => &DEPENDENCY_SELECTION_COUNT,

            FrontendCounter::ResolvedSourcePackageClauseCount => {
                &RESOLVED_SOURCE_PACKAGE_CLAUSE_COUNT
            }

            FrontendCounter::ResolvedProviderClauseCount => &RESOLVED_PROVIDER_CLAUSE_COUNT,

            FrontendCounter::BoundNamespaceClauseCount => &BOUND_NAMESPACE_CLAUSE_COUNT,

            FrontendCounter::BoundSelectedNameCount => &BOUND_SELECTED_NAME_COUNT,

            FrontendCounter::TokenRescanCount => &TOKEN_RESCAN_COUNT,

            FrontendCounter::TopLevelDeclarationCount => &TOP_LEVEL_DECLARATION_COUNT,

            FrontendCounter::ModuleCompilationSerialCount => &MODULE_COMPILATION_SERIAL_COUNT,

            FrontendCounter::ModuleCompilationParallelTaskCount => {
                &MODULE_COMPILATION_PARALLEL_TASK_COUNT
            }

            FrontendCounter::FilePreparationSerialModuleCount => {
                &FILE_PREPARATION_SERIAL_MODULE_COUNT
            }

            FrontendCounter::FilePreparationParallelModuleCount => {
                &FILE_PREPARATION_PARALLEL_MODULE_COUNT
            }

            FrontendCounter::FilePreparationStrategySmallSerialCount => {
                &FILE_PREPARATION_STRATEGY_SMALL_SERIAL_COUNT
            }

            FrontendCounter::FilePreparationStrategyByteThresholdSerialCount => {
                &FILE_PREPARATION_STRATEGY_BYTE_THRESHOLD_SERIAL_COUNT
            }

            FrontendCounter::FilePreparationStrategyParallelCount => {
                &FILE_PREPARATION_STRATEGY_PARALLEL_COUNT
            }

            FrontendCounter::FilePreparationStrategyParallelPerFileCount => {
                &FILE_PREPARATION_STRATEGY_PARALLEL_PER_FILE_COUNT
            }

            FrontendCounter::FilePreparationStrategyChunkedCount => {
                &FILE_PREPARATION_STRATEGY_CHUNKED_COUNT
            }

            FrontendCounter::FilePreparationInputFileCount => &FILE_PREPARATION_INPUT_FILE_COUNT,

            FrontendCounter::FilePreparationInputByteCount => &FILE_PREPARATION_INPUT_BYTE_COUNT,

            FrontendCounter::FilePreparationResultMergeCount => {
                &FILE_PREPARATION_RESULT_MERGE_COUNT
            }

            FrontendCounter::FilePreparationIdentityRemapCount => {
                &FILE_PREPARATION_IDENTITY_REMAP_COUNT
            }

            FrontendCounter::FilePreparationNonIdentityRemapCount => {
                &FILE_PREPARATION_NON_IDENTITY_REMAP_COUNT
            }

            FrontendCounter::Stage0SourceCacheHitCount => &STAGE0_SOURCE_CACHE_HIT_COUNT,

            FrontendCounter::Stage0SourceCacheMissCount => &STAGE0_SOURCE_CACHE_MISS_COUNT,

            FrontendCounter::Stage0ParallelSourceLoadCount => &STAGE0_PARALLEL_SOURCE_LOAD_COUNT,

            FrontendCounter::Stage0SerialSourceLoadCount => &STAGE0_SERIAL_SOURCE_LOAD_COUNT,

            FrontendCounter::Stage0SourceBytesLoaded => &STAGE0_SOURCE_BYTES_LOADED,

            FrontendCounter::DependencyHeaderCount => &DEPENDENCY_HEADER_COUNT,

            FrontendCounter::DependencyEdgeCount => &DEPENDENCY_EDGE_COUNT,

            FrontendCounter::DependencyVisitCount => &DEPENDENCY_VISIT_COUNT,

            FrontendCounter::AstHeaderCount => &AST_HEADER_COUNT,

            FrontendCounter::AstFunctionCount => &AST_FUNCTION_COUNT,

            FrontendCounter::AstStructCount => &AST_STRUCT_COUNT,

            FrontendCounter::AstChoiceCount => &AST_CHOICE_COUNT,

            FrontendCounter::AstConstantCount => &AST_CONSTANT_COUNT,

            FrontendCounter::AstTraitDeclarationCount => &AST_TRAIT_DECLARATION_COUNT,

            FrontendCounter::AstTraitConformanceCount => &AST_TRAIT_CONFORMANCE_COUNT,

            FrontendCounter::AstReceiverMethodCount => &AST_RECEIVER_METHOD_COUNT,

            FrontendCounter::AstGenericTemplateCount => &AST_GENERIC_TEMPLATE_COUNT,

            FrontendCounter::AstGenericInstanceCount => &AST_GENERIC_INSTANCE_COUNT,

            FrontendCounter::AstFunctionBodyRootCount => &AST_FUNCTION_BODY_ROOT_COUNT,

            FrontendCounter::AstStartBodyRootCount => &AST_START_BODY_ROOT_COUNT,

            FrontendCounter::AstConstTemplateFoldedCount => &AST_CONST_TEMPLATE_FOLDED_COUNT,

            FrontendCounter::AstRootScopeArenaCount => &AST_ROOT_SCOPE_ARENA_COUNT,

            FrontendCounter::ConstantFoldAttemptCount => &CONSTANT_FOLD_ATTEMPT_COUNT,

            FrontendCounter::ConstantFoldSuccessCount => &CONSTANT_FOLD_SUCCESS_COUNT,

            FrontendCounter::TemplateCount => &TEMPLATE_COUNT,

            FrontendCounter::ConstTemplateCount => &CONST_TEMPLATE_COUNT,

            FrontendCounter::RuntimeTemplateCount => &RUNTIME_TEMPLATE_COUNT,

            FrontendCounter::ResourceOriginCount => &RESOURCE_ORIGIN_COUNT,

            FrontendCounter::PublicFoldedValueConversions => &PUBLIC_FOLDED_VALUE_CONVERSIONS,

            FrontendCounter::HirStaticBoolIfNodes => &HIR_STATIC_BOOL_IF_NODES,

            FrontendCounter::HirRuntimeIfNodes => &HIR_RUNTIME_IF_NODES,

            FrontendCounter::HirBlockCount => &HIR_BLOCK_COUNT,

            FrontendCounter::HirStatementCount => &HIR_STATEMENT_COUNT,

            FrontendCounter::HirFunctionCount => &HIR_FUNCTION_COUNT,
            FrontendCounter::HirAuthoredProjectedPins => &HIR_AUTHORED_PROJECTED_PINS,
            FrontendCounter::HirAuthoredSharedPins => &HIR_AUTHORED_SHARED_PINS,
            FrontendCounter::HirAuthoredWholeStarts => &HIR_AUTHORED_WHOLE_STARTS,
            FrontendCounter::HirAuthoredStagedValues => &HIR_AUTHORED_STAGED_VALUES,
            FrontendCounter::EstimatedHirExpressions => &ESTIMATED_HIR_EXPRESSIONS,
            FrontendCounter::EstimatedHirValueItems => &ESTIMATED_HIR_VALUE_ITEMS,
            FrontendCounter::HirExpressionCount => &HIR_EXPRESSION_COUNT,
            FrontendCounter::HirExpressionInitialCapacity => &HIR_EXPRESSION_INITIAL_CAPACITY,
            FrontendCounter::HirExpressionGrowthEvents => &HIR_EXPRESSION_GROWTH_EVENTS,
            FrontendCounter::HirExpressionConstructionCapacity => {
                &HIR_EXPRESSION_CONSTRUCTION_CAPACITY
            }
            FrontendCounter::HirExpressionFrozenCapacity => &HIR_EXPRESSION_FROZEN_CAPACITY,
            FrontendCounter::HirValueItemCount => &HIR_VALUE_ITEM_COUNT,
            FrontendCounter::HirValueItemInitialCapacity => &HIR_VALUE_ITEM_INITIAL_CAPACITY,
            FrontendCounter::HirValueItemGrowthEvents => &HIR_VALUE_ITEM_GROWTH_EVENTS,
            FrontendCounter::HirValueItemConstructionCapacity => {
                &HIR_VALUE_ITEM_CONSTRUCTION_CAPACITY
            }
            FrontendCounter::HirValueItemFrozenCapacity => &HIR_VALUE_ITEM_FROZEN_CAPACITY,
            FrontendCounter::HirSideStoreGrowthEvents => &HIR_SIDE_STORE_GROWTH_EVENTS,
            FrontendCounter::HirStoreConstructionBytes => &HIR_STORE_CONSTRUCTION_BYTES,
            FrontendCounter::HirStoreFrozenBytes => &HIR_STORE_FROZEN_BYTES,

            FrontendCounter::BorrowFunctionCount => &BORROW_FUNCTION_COUNT,

            FrontendCounter::BorrowBlockCount => &BORROW_BLOCK_COUNT,

            FrontendCounter::BorrowConflictCheckCount => &BORROW_CONFLICT_CHECK_COUNT,

            FrontendCounter::BorrowStateSnapshotCount => &BORROW_STATE_SNAPSHOT_COUNT,

            FrontendCounter::BorrowStatementVisitCount => &BORROW_STATEMENT_VISIT_COUNT,

            FrontendCounter::BorrowTerminatorVisitCount => &BORROW_TERMINATOR_VISIT_COUNT,

            FrontendCounter::BorrowWorklistIterationCount => &BORROW_WORKLIST_ITERATION_COUNT,

            FrontendCounter::BorrowStateJoinCount => &BORROW_STATE_JOIN_COUNT,

            FrontendCounter::BorrowPlaceAccessCount => &BORROW_PLACE_ACCESS_COUNT,

            FrontendCounter::BorrowStatementFactCount => &BORROW_STATEMENT_FACT_COUNT,

            FrontendCounter::BorrowTerminatorFactCount => &BORROW_TERMINATOR_FACT_COUNT,

            FrontendCounter::BorrowFirstExtractions => &BORROW_FIRST_EXTRACTIONS,
            FrontendCounter::BorrowDirtyReextractions => &BORROW_DIRTY_REEXTRACTIONS,
            FrontendCounter::BorrowDependencyRevisits => &BORROW_DEPENDENCY_REVISITS,
            FrontendCounter::BorrowAllocationAdmissions => &BORROW_ALLOCATION_ADMISSIONS,
            FrontendCounter::BorrowAllocationSeals => &BORROW_ALLOCATION_SEALS,
            FrontendCounter::BorrowAllocationPreflights => &BORROW_ALLOCATION_PREFLIGHTS,
            FrontendCounter::BorrowAllocationWitnessAttempts => &BORROW_ALLOCATION_WITNESS_ATTEMPTS,
            FrontendCounter::BorrowAllocationJointBranches => &BORROW_ALLOCATION_JOINT_BRANCHES,
            FrontendCounter::BorrowAllocationFactorVisits => &BORROW_ALLOCATION_FACTOR_VISITS,
            FrontendCounter::BorrowAllocationExactBottomChecks => {
                &BORROW_ALLOCATION_EXACT_BOTTOM_CHECKS
            }
            FrontendCounter::BorrowIndexRebuildFunctions => &BORROW_INDEX_REBUILD_FUNCTIONS,
            FrontendCounter::BorrowMatcherGuardTests => &BORROW_MATCHER_GUARD_TESTS,
            FrontendCounter::BorrowMatcherProductVisits => &BORROW_MATCHER_PRODUCT_VISITS,
            FrontendCounter::BorrowCapturePostVisits => &BORROW_CAPTURE_POST_VISITS,
            FrontendCounter::BorrowEntryGuardPresentations => &BORROW_ENTRY_GUARD_PRESENTATIONS,
            FrontendCounter::BorrowAuthoredExitAttempts => &BORROW_AUTHORED_EXIT_ATTEMPTS,
            FrontendCounter::BorrowAuthoredExitPosts => &BORROW_AUTHORED_EXIT_POSTS,
            FrontendCounter::BorrowAuthoredCutAlternatives => &BORROW_AUTHORED_CUT_ALTERNATIVES,
            FrontendCounter::BorrowAuthoredCutRebases => &BORROW_AUTHORED_CUT_REBASES,
            FrontendCounter::BorrowAuthoredExitReachGrowth => &BORROW_AUTHORED_EXIT_REACH_GROWTH,
            FrontendCounter::BorrowProjectionAdjacencyVisits => &BORROW_PROJECTION_ADJACENCY_VISITS,
            FrontendCounter::BorrowValueFactCount => &BORROW_VALUE_FACT_COUNT,
            FrontendCounter::BorrowIndexEntryPorts => &BORROW_INDEX_ENTRY_PORTS,
            FrontendCounter::BorrowIndexAccessIncidences => &BORROW_INDEX_ACCESS_INCIDENCES,
            FrontendCounter::BorrowIndexReachIncidences => &BORROW_INDEX_REACH_INCIDENCES,
            FrontendCounter::BorrowIndexSelectorIncidences => &BORROW_INDEX_SELECTOR_INCIDENCES,
            FrontendCounter::BorrowIndexCompatibilityCandidates => {
                &BORROW_INDEX_COMPATIBILITY_CANDIDATES
            }
            FrontendCounter::BorrowIndexSupportCandidates => &BORROW_INDEX_SUPPORT_CANDIDATES,
            FrontendCounter::BorrowIndexReverseVisits => &BORROW_INDEX_REVERSE_VISITS,
            FrontendCounter::BorrowIndexWriterLookups => &BORROW_INDEX_WRITER_LOOKUPS,
            FrontendCounter::BorrowIndexWriterEdges => &BORROW_INDEX_WRITER_EDGES,
            FrontendCounter::BorrowIndexWriterIdentities => &BORROW_INDEX_WRITER_IDENTITIES,
            FrontendCounter::BorrowIndexBindingAttempts => &BORROW_INDEX_BINDING_ATTEMPTS,
            FrontendCounter::BorrowIndexBindingEvidence => &BORROW_INDEX_BINDING_EVIDENCE,
            FrontendCounter::BorrowIndexJointAttempts => &BORROW_INDEX_JOINT_ATTEMPTS,
            FrontendCounter::BorrowIndexJointEvidence => &BORROW_INDEX_JOINT_EVIDENCE,
            FrontendCounter::BorrowIndexJointCoverage => &BORROW_INDEX_JOINT_COVERAGE,
            FrontendCounter::BorrowAuthoredLoadDormantOpaqueSlot => {
                &BORROW_AUTHORED_LOAD_DORMANT_OPAQUE_SLOT
            }
            FrontendCounter::BorrowAuthoredLoadDormantOwnSlot => {
                &BORROW_AUTHORED_LOAD_DORMANT_OWN_SLOT
            }
            FrontendCounter::BorrowAuthoredLoadUnmappedBindingLink => {
                &BORROW_AUTHORED_LOAD_UNMAPPED_BINDING_LINK
            }
            FrontendCounter::BorrowAuthoredLoadUnmappedBindingProjection => {
                &BORROW_AUTHORED_LOAD_UNMAPPED_BINDING_PROJECTION
            }
            FrontendCounter::BorrowAuthoredLoadMutatedBinding => {
                &BORROW_AUTHORED_LOAD_MUTATED_BINDING
            }
            FrontendCounter::BorrowAuthoredLoadUnmappedReplacement => {
                &BORROW_AUTHORED_LOAD_UNMAPPED_REPLACEMENT
            }
            FrontendCounter::BorrowAuthoredLoadMutatedReplacement => {
                &BORROW_AUTHORED_LOAD_MUTATED_REPLACEMENT
            }
            FrontendCounter::BorrowAuthoredLoadUnprovedRetained => {
                &BORROW_AUTHORED_LOAD_UNPROVED_RETAINED
            }
            FrontendCounter::BorrowAuthoredLoadInvalidScalarProjection => {
                &BORROW_AUTHORED_LOAD_INVALID_SCALAR_PROJECTION
            }
            FrontendCounter::BorrowAuthoredPermissionCongruentCell => {
                &BORROW_AUTHORED_PERMISSION_CONGRUENT_CELL
            }
            FrontendCounter::BorrowAuthoredPinUnmappedEdge => &BORROW_AUTHORED_PIN_UNMAPPED_EDGE,
            FrontendCounter::BorrowAuthored(site) => &AUTHORED_COUNTERS[site as usize],
            FrontendCounter::BorrowArgumentPlansScanned => &BORROW_ARGUMENT_PLANS_SCANNED,
            FrontendCounter::BorrowOptionalTransferCandidatesBeforeEligibility => {
                &BORROW_OPTIONAL_TRANSFER_CANDIDATES_BEFORE_ELIGIBILITY
            }
            FrontendCounter::BorrowOptionalTransferCandidatesAfterEligibility => {
                &BORROW_OPTIONAL_TRANSFER_CANDIDATES_AFTER_ELIGIBILITY
            }
            FrontendCounter::BorrowOverlapCalls => &BORROW_OVERLAP_CALLS,
            FrontendCounter::BorrowOperandIndexKeys => &BORROW_OPERAND_INDEX_KEYS,
            FrontendCounter::BorrowOperandPostingRows => &BORROW_OPERAND_POSTING_ROWS,
            FrontendCounter::BorrowOperandSharingRows => &BORROW_OPERAND_SHARING_ROWS,
            FrontendCounter::BorrowOperandReachRows => &BORROW_OPERAND_REACH_ROWS,
            FrontendCounter::BorrowReachIndexMaintenanceRows => {
                &BORROW_REACH_INDEX_MAINTENANCE_ROWS
            }
            FrontendCounter::BorrowPublisherGroupRowsInspected => {
                &BORROW_PUBLISHER_GROUP_ROWS_INSPECTED
            }
            FrontendCounter::BorrowPublisherGroupRowsMoved => &BORROW_PUBLISHER_GROUP_ROWS_MOVED,
            FrontendCounter::BorrowRetirementWrapperRows => &BORROW_RETIREMENT_WRAPPER_ROWS,
            FrontendCounter::BorrowRetirementCellRows => &BORROW_RETIREMENT_CELL_ROWS,
            FrontendCounter::BorrowRetirementAllocationRows => &BORROW_RETIREMENT_ALLOCATION_ROWS,
            FrontendCounter::BorrowRetirementLocalRows => &BORROW_RETIREMENT_LOCAL_ROWS,
            FrontendCounter::BorrowValidationRowsCloned => &BORROW_VALIDATION_ROWS_CLONED,
            FrontendCounter::BorrowValidationRowsJoined => &BORROW_VALIDATION_ROWS_JOINED,
            FrontendCounter::BorrowValidationDenseLayoutSlots => {
                &BORROW_VALIDATION_DENSE_LAYOUT_SLOTS
            }
            FrontendCounter::BorrowOptionalTransferOverlapCalls => {
                &BORROW_OPTIONAL_TRANSFER_OVERLAP_CALLS
            }
            FrontendCounter::BorrowEntryRoleAlternativeRuns => &BORROW_ENTRY_ROLE_ALTERNATIVE_RUNS,
            FrontendCounter::BorrowEntryRoleAlternativeBlockVisits => {
                &BORROW_ENTRY_ROLE_ALTERNATIVE_BLOCK_VISITS
            }
            FrontendCounter::BorrowEntryIdentityAlternativeRuns => {
                &BORROW_ENTRY_IDENTITY_ALTERNATIVE_RUNS
            }
            FrontendCounter::BorrowEntryIdentityAlternativeBlockVisits => {
                &BORROW_ENTRY_IDENTITY_ALTERNATIVE_BLOCK_VISITS
            }

            FrontendCounter::ConvergenceInitialBaseBorrowPasses => {
                &CONVERGENCE_INITIAL_BASE_BORROW_PASSES
            }

            FrontendCounter::ConvergenceBaseBorrowPasses => &CONVERGENCE_BASE_BORROW_PASSES,

            FrontendCounter::ConvergenceGeneratedSidecarBorrowPasses => {
                &CONVERGENCE_GENERATED_SIDECAR_BORROW_PASSES
            }

            FrontendCounter::ConvergenceSummaryComparisons => &CONVERGENCE_SUMMARY_COMPARISONS,

            FrontendCounter::ConvergenceSummaryChanges => &CONVERGENCE_SUMMARY_CHANGES,

            FrontendCounter::TypeEnvironmentFieldsForQueries => {
                &TYPE_ENVIRONMENT_FIELDS_FOR_QUERIES
            }

            FrontendCounter::TypeEnvironmentFieldsReturned => &TYPE_ENVIRONMENT_FIELDS_RETURNED,

            FrontendCounter::TypeEnvironmentVariantsForQueries => {
                &TYPE_ENVIRONMENT_VARIANTS_FOR_QUERIES
            }

            FrontendCounter::TypeEnvironmentVariantsReturned => &TYPE_ENVIRONMENT_VARIANTS_RETURNED,

            FrontendCounter::TypeEnvironmentSubstituteTypeIdCalls => {
                &TYPE_ENVIRONMENT_SUBSTITUTE_TYPE_ID_CALLS
            }

            FrontendCounter::GenericSubstitutionKeyBuilds => &GENERIC_SUBSTITUTION_KEY_BUILDS,

            FrontendCounter::GenericSubstitutionKeySortedPairs => {
                &GENERIC_SUBSTITUTION_KEY_SORTED_PAIRS
            }

            FrontendCounter::TypeEnvironmentSubstitutionCacheLookups => {
                &TYPE_ENVIRONMENT_SUBSTITUTION_CACHE_LOOKUPS
            }

            FrontendCounter::TypeEnvironmentSubstitutionCacheHits => {
                &TYPE_ENVIRONMENT_SUBSTITUTION_CACHE_HITS
            }

            FrontendCounter::TypeEnvironmentSubstitutionCacheMisses => {
                &TYPE_ENVIRONMENT_SUBSTITUTION_CACHE_MISSES
            }

            FrontendCounter::TypeCompatibilityCacheLookups => &TYPE_COMPATIBILITY_CACHE_LOOKUPS,

            FrontendCounter::TypeCompatibilityCacheHits => &TYPE_COMPATIBILITY_CACHE_HITS,

            FrontendCounter::TypeCompatibilityCacheMisses => &TYPE_COMPATIBILITY_CACHE_MISSES,

            FrontendCounter::StringTableFullClones => &STRING_TABLE_FULL_CLONES,

            FrontendCounter::StringTableForkSourceBaseCopies => {
                &STRING_TABLE_FORK_SOURCE_BASE_COPIES
            }

            FrontendCounter::StringTableMergeFromSourceEntriesScanned => {
                &STRING_TABLE_MERGE_FROM_SOURCE_ENTRIES_SCANNED
            }

            FrontendCounter::StringTableDeltaMergeCalls => &STRING_TABLE_DELTA_MERGE_CALLS,

            FrontendCounter::StringTableDeltaEntriesScanned => &STRING_TABLE_DELTA_ENTRIES_SCANNED,

            FrontendCounter::StringTableDeltaIdentityRemaps => &STRING_TABLE_DELTA_IDENTITY_REMAPS,

            FrontendCounter::StringTableDeltaNonIdentityRemaps => {
                &STRING_TABLE_DELTA_NON_IDENTITY_REMAPS
            }

            FrontendCounter::StringTableDeltaNonIdentityEntries => {
                &STRING_TABLE_DELTA_NON_IDENTITY_ENTRIES
            }
            FrontendCounter::PathNodeCount => &PATH_NODE_COUNT,
            FrontendCounter::PathTableCopyCount => &PATH_TABLE_COPY_COUNT,
            FrontendCounter::PathTableCopyNodeRows => &PATH_TABLE_COPY_NODE_ROWS,
            FrontendCounter::PathTableCopyBytes => &PATH_TABLE_COPY_BYTES,
            FrontendCounter::PathMaxDepth => &PATH_MAX_DEPTH,
            FrontendCounter::PathDeltaMergeCalls => &PATH_DELTA_MERGE_CALLS,
            FrontendCounter::PathDeltaEntriesScanned => &PATH_DELTA_ENTRIES_SCANNED,
            FrontendCounter::PathDeltaIdentityRemaps => &PATH_DELTA_IDENTITY_REMAPS,
            FrontendCounter::PathDeltaNonIdentityRemaps => &PATH_DELTA_NON_IDENTITY_REMAPS,
            FrontendCounter::PathDeltaNonIdentityEntries => &PATH_DELTA_NON_IDENTITY_ENTRIES,

            FrontendCounter::ModuleRemapStringIdsCalls => &MODULE_REMAP_STRING_IDS_CALLS,

            FrontendCounter::FilePrepareOutputRemapCalls => &FILE_PREPARE_OUTPUT_REMAP_CALLS,

            FrontendCounter::FilePrepareErrorRemapCalls => &FILE_PREPARE_ERROR_REMAP_CALLS,

            FrontendCounter::AlreadyGlobalPreparedOutputRemapSkipCount => {
                &ALREADY_GLOBAL_PREPARED_OUTPUT_REMAP_SKIP_COUNT
            }

            FrontendCounter::PreparedFileInvariantValidationCount => {
                &PREPARED_FILE_INVARIANT_VALIDATION_COUNT
            }

            FrontendCounter::FilePrepareNonIdentityPayloadRemaps => {
                &FILE_PREPARE_NON_IDENTITY_PAYLOAD_REMAPS
            }

            FrontendCounter::EstimatedScopeFrames => &ESTIMATED_SCOPE_FRAMES,

            FrontendCounter::ActualScopeFrames => &ACTUAL_SCOPE_FRAMES,

            FrontendCounter::ScopeArenaCapacity => &SCOPE_ARENA_CAPACITY,

            FrontendCounter::ScopeFrameEstimateToActualBasisPoints => {
                &SCOPE_FRAME_ESTIMATE_TO_ACTUAL_BASIS_POINTS
            }

            FrontendCounter::ScopeArenaCapacityToActualBasisPoints => {
                &SCOPE_ARENA_CAPACITY_TO_ACTUAL_BASIS_POINTS
            }

            FrontendCounter::ScopeFrameUnderEstimateCount => &SCOPE_FRAME_UNDER_ESTIMATE_COUNT,

            FrontendCounter::ScopeFrameOverEstimateCount => &SCOPE_FRAME_OVER_ESTIMATE_COUNT,

            FrontendCounter::CappedCapacityEstimates => &CAPPED_CAPACITY_ESTIMATES,

            FrontendCounter::ExternalPackageRegistryCloneCount => {
                &EXTERNAL_PACKAGE_REGISTRY_CLONE_COUNT
            }

            FrontendCounter::ExternalPackageDefinitionCloneCount => {
                &EXTERNAL_PACKAGE_DEFINITION_CLONE_COUNT
            }

            FrontendCounter::ExternalFunctionDefinitionCloneCount => {
                &EXTERNAL_FUNCTION_DEFINITION_CLONE_COUNT
            }

            FrontendCounter::ExternalSymbolPathCloneCount => &EXTERNAL_SYMBOL_PATH_CLONE_COUNT,

            FrontendCounter::ExternalAbiParameterCloneCount => &EXTERNAL_ABI_PARAMETER_CLONE_COUNT,
            FrontendCounter::CensusAstValidationExpressionExpansions => {
                &CENSUS_AST_VALIDATION_EXPRESSION_EXPANSIONS
            }
            FrontendCounter::CensusHirLowerExpressionEntries => {
                &CENSUS_HIR_LOWER_EXPRESSION_ENTRIES
            }
            FrontendCounter::CensusConstantFoldEntries => &CENSUS_CONSTANT_FOLD_ENTRIES,
            FrontendCounter::CensusFoldOutcomeFolded => &CENSUS_FOLD_OUTCOME_FOLDED,
            FrontendCounter::CensusFoldOutcomeRuntime => &CENSUS_FOLD_OUTCOME_RUNTIME,
            FrontendCounter::CensusFoldOutcomeTextUnavailable => {
                &CENSUS_FOLD_OUTCOME_TEXT_UNAVAILABLE
            }
            FrontendCounter::CensusCastFoldAttempts => &CENSUS_CAST_FOLD_ATTEMPTS,
            FrontendCounter::CensusDefaultApplicationClones => &CENSUS_DEFAULT_APPLICATION_CLONES,
            FrontendCounter::CensusParameterDefaultViewClones => {
                &CENSUS_PARAMETER_DEFAULT_VIEW_CLONES
            }
            FrontendCounter::CensusConstructorFieldViewsCreated => {
                &CENSUS_CONSTRUCTOR_FIELD_VIEWS_CREATED
            }
            FrontendCounter::CensusCallKnownTypeCompatibilityAttempts => {
                &CENSUS_CALL_KNOWN_TYPE_COMPATIBILITY_ATTEMPTS
            }
            FrontendCounter::CensusGenericCallAndMaterialisationSignatureSubstitutions => {
                &CENSUS_GENERIC_CALL_AND_MATERIALISATION_SIGNATURE_SUBSTITUTIONS
            }
            FrontendCounter::CensusHirScalarPayloadCopiesSampled => {
                &CENSUS_HIR_SCALAR_PAYLOAD_COPIES_SAMPLED
            }
            FrontendCounter::CensusHirNumberPayloadClonesSampled => {
                &CENSUS_HIR_NUMBER_PAYLOAD_CLONES_SAMPLED
            }
            FrontendCounter::CensusHirStructuralPiecesClonesSampled => {
                &CENSUS_HIR_STRUCTURAL_PIECES_CLONES_SAMPLED
            }
            FrontendCounter::CensusCallFunctionEntries => &CENSUS_CALL_FUNCTION_ENTRIES,
            FrontendCounter::CensusCallFunctionDefaultFills => &CENSUS_CALL_FUNCTION_DEFAULT_FILLS,
            FrontendCounter::CensusCallStructConstructorEntries => {
                &CENSUS_CALL_STRUCT_CONSTRUCTOR_ENTRIES
            }
            FrontendCounter::CensusCallStructConstructorDefaultFills => {
                &CENSUS_CALL_STRUCT_CONSTRUCTOR_DEFAULT_FILLS
            }
            FrontendCounter::CensusCallChoiceConstructorEntries => {
                &CENSUS_CALL_CHOICE_CONSTRUCTOR_ENTRIES
            }
            FrontendCounter::CensusCallChoiceConstructorDefaultFills => {
                &CENSUS_CALL_CHOICE_CONSTRUCTOR_DEFAULT_FILLS
            }
            FrontendCounter::CensusCallReceiverMethodEntries => {
                &CENSUS_CALL_RECEIVER_METHOD_ENTRIES
            }
            FrontendCounter::CensusCallReceiverMethodDefaultFills => {
                &CENSUS_CALL_RECEIVER_METHOD_DEFAULT_FILLS
            }
            FrontendCounter::CensusCallBuiltinMemberEntries => &CENSUS_CALL_BUILTIN_MEMBER_ENTRIES,
            FrontendCounter::CensusCallBuiltinMemberDefaultFills => {
                &CENSUS_CALL_BUILTIN_MEMBER_DEFAULT_FILLS
            }
            FrontendCounter::CensusCallHostFunctionEntries => &CENSUS_CALL_HOST_FUNCTION_ENTRIES,
            FrontendCounter::CensusCallHostFunctionDefaultFills => {
                &CENSUS_CALL_HOST_FUNCTION_DEFAULT_FILLS
            }
            FrontendCounter::CensusCallAssertionEntries => &CENSUS_CALL_ASSERTION_ENTRIES,
            FrontendCounter::CensusCallAssertionDefaultFills => {
                &CENSUS_CALL_ASSERTION_DEFAULT_FILLS
            }
        }
    }

    fn counter_metric_name(counter: FrontendCounter) -> &'static str {
        match counter {
            FrontendCounter::BorrowAuthored(site) => site.name(),
            FrontendCounter::ModuleCount => "module_count",

            FrontendCounter::SourceFileCount => "source_file_count",

            FrontendCounter::SourceByteCount => "source_byte_count",

            FrontendCounter::PreparedFileCount => "prepared_file_count",

            FrontendCounter::FilePreparationPassCount => "file_preparation_pass_count",

            FrontendCounter::TokenCount => "token_count",

            FrontendCounter::HeaderCount => "header_count",

            FrontendCounter::PathSyntaxRowCount => "path_syntax_row_count",

            FrontendCounter::DependencyClauseCount => "dependency_clause_count",

            FrontendCounter::DependencySelectionCount => "dependency_selection_count",

            FrontendCounter::ResolvedSourcePackageClauseCount => {
                "resolved_source_package_clause_count"
            }

            FrontendCounter::ResolvedProviderClauseCount => "resolved_provider_clause_count",

            FrontendCounter::BoundNamespaceClauseCount => "bound_namespace_clause_count",

            FrontendCounter::BoundSelectedNameCount => "bound_selected_name_count",

            FrontendCounter::TokenRescanCount => "token_rescan_count",

            FrontendCounter::TopLevelDeclarationCount => "top_level_declaration_count",

            FrontendCounter::ModuleCompilationSerialCount => "module_compilation_serial_count",

            FrontendCounter::ModuleCompilationParallelTaskCount => {
                "module_compilation_parallel_task_count"
            }

            FrontendCounter::FilePreparationSerialModuleCount => {
                "file_preparation_serial_module_count"
            }

            FrontendCounter::FilePreparationParallelModuleCount => {
                "file_preparation_parallel_module_count"
            }

            FrontendCounter::FilePreparationStrategySmallSerialCount => {
                "file_preparation_strategy_small_serial_count"
            }

            FrontendCounter::FilePreparationStrategyByteThresholdSerialCount => {
                "file_preparation_strategy_byte_threshold_serial_count"
            }

            FrontendCounter::FilePreparationStrategyParallelCount => {
                "file_preparation_strategy_parallel_count"
            }

            FrontendCounter::FilePreparationStrategyParallelPerFileCount => {
                "file_preparation_strategy_parallel_per_file_count"
            }

            FrontendCounter::FilePreparationStrategyChunkedCount => {
                "file_preparation_strategy_chunked_count"
            }

            FrontendCounter::FilePreparationInputFileCount => "file_preparation_input_file_count",

            FrontendCounter::FilePreparationInputByteCount => "file_preparation_input_byte_count",

            FrontendCounter::FilePreparationResultMergeCount => {
                "file_preparation_result_merge_count"
            }

            FrontendCounter::FilePreparationIdentityRemapCount => {
                "file_preparation_identity_remap_count"
            }

            FrontendCounter::FilePreparationNonIdentityRemapCount => {
                "file_preparation_non_identity_remap_count"
            }

            FrontendCounter::Stage0SourceCacheHitCount => "stage0_source_cache_hit_count",

            FrontendCounter::Stage0SourceCacheMissCount => "stage0_source_cache_miss_count",

            FrontendCounter::Stage0ParallelSourceLoadCount => "stage0_parallel_source_load_count",

            FrontendCounter::Stage0SerialSourceLoadCount => "stage0_serial_source_load_count",

            FrontendCounter::Stage0SourceBytesLoaded => "stage0_source_bytes_loaded",

            FrontendCounter::DependencyHeaderCount => "dependency_header_count",

            FrontendCounter::DependencyEdgeCount => "dependency_edge_count",

            FrontendCounter::DependencyVisitCount => "dependency_visit_count",

            FrontendCounter::AstHeaderCount => "ast_header_count",

            FrontendCounter::AstFunctionCount => "ast_function_count",

            FrontendCounter::AstStructCount => "ast_struct_count",

            FrontendCounter::AstChoiceCount => "ast_choice_count",

            FrontendCounter::AstConstantCount => "ast_constant_count",

            FrontendCounter::AstTraitDeclarationCount => "ast_trait_declaration_count",

            FrontendCounter::AstTraitConformanceCount => "ast_trait_conformance_count",

            FrontendCounter::AstReceiverMethodCount => "ast_receiver_method_count",

            FrontendCounter::AstGenericTemplateCount => "ast_generic_template_count",

            FrontendCounter::AstGenericInstanceCount => "ast_generic_instance_count",

            FrontendCounter::AstFunctionBodyRootCount => "ast_function_body_root_count",

            FrontendCounter::AstStartBodyRootCount => "ast_start_body_root_count",

            FrontendCounter::AstConstTemplateFoldedCount => "ast_const_template_folded_count",

            FrontendCounter::AstRootScopeArenaCount => "ast_root_scope_arena_count",

            FrontendCounter::ConstantFoldAttemptCount => "constant_fold_attempt_count",

            FrontendCounter::ConstantFoldSuccessCount => "constant_fold_success_count",

            FrontendCounter::TemplateCount => "template_count",

            FrontendCounter::ConstTemplateCount => "const_template_count",

            FrontendCounter::RuntimeTemplateCount => "runtime_template_count",

            FrontendCounter::ResourceOriginCount => "resource_origin_count",

            FrontendCounter::PublicFoldedValueConversions => "public_folded_value_conversions",

            FrontendCounter::HirStaticBoolIfNodes => "hir_static_bool_if_nodes",

            FrontendCounter::HirRuntimeIfNodes => "hir_runtime_if_nodes",

            FrontendCounter::HirBlockCount => "hir_block_count",

            FrontendCounter::HirStatementCount => "hir_statement_count",

            FrontendCounter::HirFunctionCount => "hir_function_count",
            FrontendCounter::HirAuthoredProjectedPins => "hir_authored_projected_pins",
            FrontendCounter::HirAuthoredSharedPins => "hir_authored_shared_pins",
            FrontendCounter::HirAuthoredWholeStarts => "hir_authored_whole_starts",
            FrontendCounter::HirAuthoredStagedValues => "hir_authored_staged_values",
            FrontendCounter::EstimatedHirExpressions => "estimated_hir_expressions",
            FrontendCounter::EstimatedHirValueItems => "estimated_hir_value_items",
            FrontendCounter::HirExpressionCount => "hir_expression_count",
            FrontendCounter::HirExpressionInitialCapacity => "hir_expression_initial_capacity",
            FrontendCounter::HirExpressionGrowthEvents => "hir_expression_growth_events",
            FrontendCounter::HirExpressionConstructionCapacity => {
                "hir_expression_construction_capacity"
            }
            FrontendCounter::HirExpressionFrozenCapacity => "hir_expression_frozen_capacity",
            FrontendCounter::HirValueItemCount => "hir_value_item_count",
            FrontendCounter::HirValueItemInitialCapacity => "hir_value_item_initial_capacity",
            FrontendCounter::HirValueItemGrowthEvents => "hir_value_item_growth_events",
            FrontendCounter::HirValueItemConstructionCapacity => {
                "hir_value_item_construction_capacity"
            }
            FrontendCounter::HirValueItemFrozenCapacity => "hir_value_item_frozen_capacity",
            FrontendCounter::HirSideStoreGrowthEvents => "hir_side_store_growth_events",
            FrontendCounter::HirStoreConstructionBytes => "hir_store_construction_bytes",
            FrontendCounter::HirStoreFrozenBytes => "hir_store_frozen_bytes",

            FrontendCounter::BorrowFunctionCount => "borrow_function_count",

            FrontendCounter::BorrowBlockCount => "borrow_block_count",

            FrontendCounter::BorrowConflictCheckCount => "borrow_conflict_check_count",

            FrontendCounter::BorrowStateSnapshotCount => "borrow_state_snapshot_count",

            FrontendCounter::BorrowStatementVisitCount => "borrow_statement_visit_count",

            FrontendCounter::BorrowTerminatorVisitCount => "borrow_terminator_visit_count",

            FrontendCounter::BorrowWorklistIterationCount => "borrow_worklist_iteration_count",

            FrontendCounter::BorrowStateJoinCount => "borrow_state_join_count",

            FrontendCounter::BorrowPlaceAccessCount => "borrow_place_access_count",

            FrontendCounter::BorrowStatementFactCount => "borrow_statement_fact_count",

            FrontendCounter::BorrowTerminatorFactCount => "borrow_terminator_fact_count",

            FrontendCounter::BorrowValueFactCount => "borrow_value_fact_count",
            FrontendCounter::BorrowFirstExtractions => "borrow_first_extractions",
            FrontendCounter::BorrowDirtyReextractions => "borrow_dirty_reextractions",
            FrontendCounter::BorrowDependencyRevisits => "borrow_dependency_revisits",
            FrontendCounter::BorrowAllocationAdmissions => "borrow_allocation_admissions",
            FrontendCounter::BorrowAllocationSeals => "borrow_allocation_seals",
            FrontendCounter::BorrowAllocationPreflights => "borrow_allocation_preflights",
            FrontendCounter::BorrowAllocationWitnessAttempts => {
                "borrow_allocation_witness_attempts"
            }
            FrontendCounter::BorrowAllocationJointBranches => "borrow_allocation_joint_branches",
            FrontendCounter::BorrowAllocationFactorVisits => "borrow_allocation_factor_visits",
            FrontendCounter::BorrowAllocationExactBottomChecks => {
                "borrow_allocation_exact_bottom_checks"
            }
            FrontendCounter::BorrowIndexRebuildFunctions => "borrow_index_rebuild_functions",
            FrontendCounter::BorrowMatcherGuardTests => "borrow_matcher_guard_tests",
            FrontendCounter::BorrowMatcherProductVisits => "borrow_matcher_product_visits",
            FrontendCounter::BorrowCapturePostVisits => "borrow_capture_post_visits",
            FrontendCounter::BorrowEntryGuardPresentations => "borrow_entry_guard_presentations",
            FrontendCounter::BorrowAuthoredExitAttempts => "borrow_authored_exit_attempts",
            FrontendCounter::BorrowAuthoredExitPosts => "borrow_authored_exit_posts",
            FrontendCounter::BorrowAuthoredCutAlternatives => "borrow_authored_cut_alternatives",
            FrontendCounter::BorrowAuthoredCutRebases => "borrow_authored_cut_rebases",
            FrontendCounter::BorrowAuthoredExitReachGrowth => "borrow_authored_exit_reach_growth",
            FrontendCounter::BorrowProjectionAdjacencyVisits => {
                "borrow_projection_adjacency_visits"
            }
            FrontendCounter::BorrowIndexEntryPorts => "borrow_index_entry_ports",
            FrontendCounter::BorrowIndexAccessIncidences => "borrow_index_access_incidences",
            FrontendCounter::BorrowIndexReachIncidences => "borrow_index_reach_incidences",
            FrontendCounter::BorrowIndexSelectorIncidences => "borrow_index_selector_incidences",
            FrontendCounter::BorrowIndexCompatibilityCandidates => {
                "borrow_index_compatibility_candidates"
            }
            FrontendCounter::BorrowIndexSupportCandidates => "borrow_index_support_candidates",
            FrontendCounter::BorrowIndexReverseVisits => "borrow_index_reverse_visits",
            FrontendCounter::BorrowIndexWriterLookups => "borrow_index_writer_lookups",
            FrontendCounter::BorrowIndexWriterEdges => "borrow_index_writer_edges",
            FrontendCounter::BorrowIndexWriterIdentities => "borrow_index_writer_identities",
            FrontendCounter::BorrowIndexBindingAttempts => "borrow_index_binding_attempts",
            FrontendCounter::BorrowIndexBindingEvidence => "borrow_index_binding_evidence",
            FrontendCounter::BorrowIndexJointAttempts => "borrow_index_joint_attempts",
            FrontendCounter::BorrowIndexJointEvidence => "borrow_index_joint_evidence",
            FrontendCounter::BorrowIndexJointCoverage => "borrow_index_joint_coverage",
            FrontendCounter::BorrowAuthoredLoadDormantOpaqueSlot => {
                "borrow_authored_load_dormant_opaque_slot"
            }
            FrontendCounter::BorrowAuthoredLoadDormantOwnSlot => {
                "borrow_authored_load_dormant_own_slot"
            }
            FrontendCounter::BorrowAuthoredLoadUnmappedBindingLink => {
                "borrow_authored_load_unmapped_binding_link"
            }
            FrontendCounter::BorrowAuthoredLoadUnmappedBindingProjection => {
                "borrow_authored_load_unmapped_binding_projection"
            }
            FrontendCounter::BorrowAuthoredLoadMutatedBinding => {
                "borrow_authored_load_mutated_binding"
            }
            FrontendCounter::BorrowAuthoredLoadUnmappedReplacement => {
                "borrow_authored_load_unmapped_replacement"
            }
            FrontendCounter::BorrowAuthoredLoadMutatedReplacement => {
                "borrow_authored_load_mutated_replacement"
            }
            FrontendCounter::BorrowAuthoredLoadUnprovedRetained => {
                "borrow_authored_load_unproved_retained"
            }
            FrontendCounter::BorrowAuthoredLoadInvalidScalarProjection => {
                "borrow_authored_load_invalid_scalar_projection"
            }
            FrontendCounter::BorrowAuthoredPermissionCongruentCell => {
                "borrow_authored_permission_congruent_cell"
            }
            FrontendCounter::BorrowAuthoredPinUnmappedEdge => "borrow_authored_pin_unmapped_edge",
            FrontendCounter::BorrowArgumentPlansScanned => "borrow_argument_plans_scanned",
            FrontendCounter::BorrowOptionalTransferCandidatesBeforeEligibility => {
                "borrow_optional_transfer_candidates_before_eligibility"
            }
            FrontendCounter::BorrowOptionalTransferCandidatesAfterEligibility => {
                "borrow_optional_transfer_candidates_after_eligibility"
            }
            FrontendCounter::BorrowOverlapCalls => "borrow_overlap_calls",
            FrontendCounter::BorrowOperandIndexKeys => "borrow_operand_index_keys",
            FrontendCounter::BorrowOperandPostingRows => "borrow_operand_posting_rows",
            FrontendCounter::BorrowOperandSharingRows => "borrow_operand_sharing_rows",
            FrontendCounter::BorrowOperandReachRows => "borrow_operand_reach_rows",
            FrontendCounter::BorrowReachIndexMaintenanceRows => {
                "borrow_reach_index_maintenance_rows"
            }
            FrontendCounter::BorrowPublisherGroupRowsInspected => {
                "borrow_publisher_group_rows_inspected"
            }
            FrontendCounter::BorrowPublisherGroupRowsMoved => "borrow_publisher_group_rows_moved",
            FrontendCounter::BorrowRetirementWrapperRows => "borrow_retirement_wrapper_rows",
            FrontendCounter::BorrowRetirementCellRows => "borrow_retirement_cell_rows",
            FrontendCounter::BorrowRetirementAllocationRows => "borrow_retirement_allocation_rows",
            FrontendCounter::BorrowRetirementLocalRows => "borrow_retirement_local_rows",
            FrontendCounter::BorrowValidationRowsCloned => "borrow_validation_rows_cloned",
            FrontendCounter::BorrowValidationRowsJoined => "borrow_validation_rows_joined",
            FrontendCounter::BorrowValidationDenseLayoutSlots => {
                "borrow_validation_dense_layout_slots"
            }
            FrontendCounter::BorrowOptionalTransferOverlapCalls => {
                "borrow_optional_transfer_overlap_calls"
            }
            FrontendCounter::BorrowEntryRoleAlternativeRuns => "borrow_entry_role_alternative_runs",
            FrontendCounter::BorrowEntryRoleAlternativeBlockVisits => {
                "borrow_entry_role_alternative_block_visits"
            }
            FrontendCounter::BorrowEntryIdentityAlternativeRuns => {
                "borrow_entry_identity_alternative_runs"
            }
            FrontendCounter::BorrowEntryIdentityAlternativeBlockVisits => {
                "borrow_entry_identity_alternative_block_visits"
            }

            FrontendCounter::ConvergenceInitialBaseBorrowPasses => {
                "convergence_initial_base_borrow_passes"
            }

            FrontendCounter::ConvergenceBaseBorrowPasses => "convergence_base_borrow_passes",

            FrontendCounter::ConvergenceGeneratedSidecarBorrowPasses => {
                "convergence_generated_sidecar_borrow_passes"
            }

            FrontendCounter::ConvergenceSummaryComparisons => "convergence_summary_comparisons",

            FrontendCounter::ConvergenceSummaryChanges => "convergence_summary_changes",

            FrontendCounter::TypeEnvironmentFieldsForQueries => {
                "type_environment_fields_for_queries"
            }

            FrontendCounter::TypeEnvironmentFieldsReturned => "type_environment_fields_returned",

            FrontendCounter::TypeEnvironmentVariantsForQueries => {
                "type_environment_variants_for_queries"
            }

            FrontendCounter::TypeEnvironmentVariantsReturned => {
                "type_environment_variants_returned"
            }

            FrontendCounter::TypeEnvironmentSubstituteTypeIdCalls => {
                "type_environment_substitute_type_id_calls"
            }

            FrontendCounter::GenericSubstitutionKeyBuilds => "generic_substitution_key_builds",

            FrontendCounter::GenericSubstitutionKeySortedPairs => {
                "generic_substitution_key_sorted_pairs"
            }

            FrontendCounter::TypeEnvironmentSubstitutionCacheLookups => {
                "type_environment_substitution_cache_lookups"
            }

            FrontendCounter::TypeEnvironmentSubstitutionCacheHits => {
                "type_environment_substitution_cache_hits"
            }

            FrontendCounter::TypeEnvironmentSubstitutionCacheMisses => {
                "type_environment_substitution_cache_misses"
            }

            FrontendCounter::TypeCompatibilityCacheLookups => "type_compatibility_cache_lookups",

            FrontendCounter::TypeCompatibilityCacheHits => "type_compatibility_cache_hits",

            FrontendCounter::TypeCompatibilityCacheMisses => "type_compatibility_cache_misses",

            FrontendCounter::StringTableFullClones => "string_table_full_clones",

            FrontendCounter::StringTableForkSourceBaseCopies => {
                "string_table_fork_source_base_copies"
            }

            FrontendCounter::StringTableMergeFromSourceEntriesScanned => {
                "string_table_merge_source_entries_scanned"
            }

            FrontendCounter::StringTableDeltaMergeCalls => "string_table_delta_merge_calls",

            FrontendCounter::StringTableDeltaEntriesScanned => "string_table_delta_entries_scanned",

            FrontendCounter::StringTableDeltaIdentityRemaps => "string_table_delta_identity_remaps",

            FrontendCounter::StringTableDeltaNonIdentityRemaps => {
                "string_table_delta_non_identity_remaps"
            }

            FrontendCounter::StringTableDeltaNonIdentityEntries => {
                "string_table_delta_non_identity_entries"
            }
            FrontendCounter::PathNodeCount => "path_node_count",
            FrontendCounter::PathTableCopyCount => "path_table_copy_count",
            FrontendCounter::PathTableCopyNodeRows => "path_table_copy_node_rows",
            FrontendCounter::PathTableCopyBytes => "path_table_copy_bytes",
            FrontendCounter::PathMaxDepth => "path_max_depth",
            FrontendCounter::PathDeltaMergeCalls => "path_delta_merge_calls",
            FrontendCounter::PathDeltaEntriesScanned => "path_delta_entries_scanned",
            FrontendCounter::PathDeltaIdentityRemaps => "path_delta_identity_remaps",
            FrontendCounter::PathDeltaNonIdentityRemaps => "path_delta_non_identity_remaps",
            FrontendCounter::PathDeltaNonIdentityEntries => "path_delta_non_identity_entries",

            FrontendCounter::ModuleRemapStringIdsCalls => "module_remap_string_ids_calls",

            FrontendCounter::FilePrepareOutputRemapCalls => "file_prepare_output_remap_calls",

            FrontendCounter::FilePrepareErrorRemapCalls => "file_prepare_error_remap_calls",

            FrontendCounter::AlreadyGlobalPreparedOutputRemapSkipCount => {
                "already_global_prepared_output_remap_skip_count"
            }

            FrontendCounter::PreparedFileInvariantValidationCount => {
                "prepared_file_invariant_validation_count"
            }

            FrontendCounter::FilePrepareNonIdentityPayloadRemaps => {
                "file_prepare_non_identity_payload_remaps"
            }

            FrontendCounter::EstimatedScopeFrames => "estimated_scope_frames",

            FrontendCounter::ActualScopeFrames => "actual_scope_frames",

            FrontendCounter::ScopeArenaCapacity => "scope_arena_capacity",

            FrontendCounter::ScopeFrameEstimateToActualBasisPoints => {
                "scope_frame_estimate_to_actual_bps"
            }

            FrontendCounter::ScopeArenaCapacityToActualBasisPoints => {
                "scope_arena_capacity_to_actual_bps"
            }

            FrontendCounter::ScopeFrameUnderEstimateCount => "scope_frame_under_estimate_count",

            FrontendCounter::ScopeFrameOverEstimateCount => "scope_frame_over_estimate_count",

            FrontendCounter::CappedCapacityEstimates => "capped_capacity_estimates",

            FrontendCounter::ExternalPackageRegistryCloneCount => {
                "external_package_registry_clone_count"
            }

            FrontendCounter::ExternalPackageDefinitionCloneCount => {
                "external_package_definition_clone_count"
            }

            FrontendCounter::ExternalFunctionDefinitionCloneCount => {
                "external_function_definition_clone_count"
            }

            FrontendCounter::ExternalSymbolPathCloneCount => "external_symbol_path_clone_count",

            FrontendCounter::ExternalAbiParameterCloneCount => "external_abi_parameter_clone_count",
            FrontendCounter::CensusAstValidationExpressionExpansions => {
                "frontend_census_ast_validation_expression_expansions"
            }
            FrontendCounter::CensusHirLowerExpressionEntries => {
                "frontend_census_hir_lower_expression_entries"
            }
            FrontendCounter::CensusConstantFoldEntries => "frontend_census_constant_fold_entries",
            FrontendCounter::CensusFoldOutcomeFolded => "frontend_census_fold_outcome_folded",
            FrontendCounter::CensusFoldOutcomeRuntime => "frontend_census_fold_outcome_runtime",
            FrontendCounter::CensusFoldOutcomeTextUnavailable => {
                "frontend_census_fold_outcome_text_unavailable"
            }
            FrontendCounter::CensusCastFoldAttempts => "frontend_census_cast_fold_attempts",
            FrontendCounter::CensusDefaultApplicationClones => {
                "frontend_census_default_application_clones"
            }
            FrontendCounter::CensusParameterDefaultViewClones => {
                "frontend_census_parameter_default_view_clones"
            }
            FrontendCounter::CensusConstructorFieldViewsCreated => {
                "frontend_census_constructor_field_views_created"
            }
            FrontendCounter::CensusCallKnownTypeCompatibilityAttempts => {
                "frontend_census_call_known_type_compatibility_attempts"
            }
            FrontendCounter::CensusGenericCallAndMaterialisationSignatureSubstitutions => {
                "frontend_census_generic_call_and_materialisation_signature_substitutions"
            }
            FrontendCounter::CensusHirScalarPayloadCopiesSampled => {
                "frontend_census_hir_scalar_payload_copies_sampled"
            }
            FrontendCounter::CensusHirNumberPayloadClonesSampled => {
                "frontend_census_hir_number_payload_clones_sampled"
            }
            FrontendCounter::CensusHirStructuralPiecesClonesSampled => {
                "frontend_census_hir_structural_pieces_clones_sampled"
            }
            FrontendCounter::CensusCallFunctionEntries => "frontend_census_call_function_entries",
            FrontendCounter::CensusCallFunctionDefaultFills => {
                "frontend_census_call_function_default_fills"
            }
            FrontendCounter::CensusCallStructConstructorEntries => {
                "frontend_census_call_struct_constructor_entries"
            }
            FrontendCounter::CensusCallStructConstructorDefaultFills => {
                "frontend_census_call_struct_constructor_default_fills"
            }
            FrontendCounter::CensusCallChoiceConstructorEntries => {
                "frontend_census_call_choice_constructor_entries"
            }
            FrontendCounter::CensusCallChoiceConstructorDefaultFills => {
                "frontend_census_call_choice_constructor_default_fills"
            }
            FrontendCounter::CensusCallReceiverMethodEntries => {
                "frontend_census_call_receiver_method_entries"
            }
            FrontendCounter::CensusCallReceiverMethodDefaultFills => {
                "frontend_census_call_receiver_method_default_fills"
            }
            FrontendCounter::CensusCallBuiltinMemberEntries => {
                "frontend_census_call_builtin_member_entries"
            }
            FrontendCounter::CensusCallBuiltinMemberDefaultFills => {
                "frontend_census_call_builtin_member_default_fills"
            }
            FrontendCounter::CensusCallHostFunctionEntries => {
                "frontend_census_call_host_function_entries"
            }
            FrontendCounter::CensusCallHostFunctionDefaultFills => {
                "frontend_census_call_host_function_default_fills"
            }
            FrontendCounter::CensusCallAssertionEntries => "frontend_census_call_assertion_entries",
            FrontendCounter::CensusCallAssertionDefaultFills => {
                "frontend_census_call_assertion_default_fills"
            }
        }
    }

    fn counter_value(counter: FrontendCounter) -> usize {
        atomic_counter(counter).load(Ordering::Relaxed)
    }

    fn update_scope_capacity_derived_counters() {
        let estimated = ESTIMATED_SCOPE_FRAMES.load(Ordering::Relaxed);
        let actual = ACTUAL_SCOPE_FRAMES.load(Ordering::Relaxed);
        let capacity = SCOPE_ARENA_CAPACITY.load(Ordering::Relaxed);

        SCOPE_FRAME_ESTIMATE_TO_ACTUAL_BASIS_POINTS
            .store(ratio_basis_points(estimated, actual), Ordering::Relaxed);
        SCOPE_ARENA_CAPACITY_TO_ACTUAL_BASIS_POINTS
            .store(ratio_basis_points(capacity, actual), Ordering::Relaxed);

        if actual > estimated {
            SCOPE_FRAME_UNDER_ESTIMATE_COUNT.store(actual - estimated, Ordering::Relaxed);
            SCOPE_FRAME_OVER_ESTIMATE_COUNT.store(0, Ordering::Relaxed);
        } else {
            SCOPE_FRAME_UNDER_ESTIMATE_COUNT.store(0, Ordering::Relaxed);
            SCOPE_FRAME_OVER_ESTIMATE_COUNT.store(estimated - actual, Ordering::Relaxed);
        }
    }

    fn ratio_basis_points(numerator: usize, denominator: usize) -> usize {
        numerator
            .saturating_mul(10_000)
            .checked_div(denominator)
            .unwrap_or(0)
    }
}

#[cfg(feature = "benchmark_counters")]
pub(crate) use detailed::{
    add_frontend_counter, add_frontend_counter_lazy, frontend_counters_active,
    increment_frontend_counter, log_frontend_counters, record_path_max_depth,
    record_path_table_copy, reset_frontend_counters,
};

#[cfg(all(test, feature = "benchmark_counters", feature = "timers"))]
pub(crate) use detailed::{capture_counters_for_test, frontend_counter_test_values};

#[cfg(all(test, feature = "benchmark_counters"))]
pub(crate) use detailed::test_counter_capture_active;

#[cfg(not(feature = "benchmark_counters"))]
pub(crate) fn reset_frontend_counters() {}

#[cfg(not(feature = "benchmark_counters"))]
pub(crate) fn increment_frontend_counter(_counter: FrontendCounter) {}

#[cfg(not(feature = "benchmark_counters"))]
pub(crate) fn add_frontend_counter(_counter: FrontendCounter, _amount: usize) {}
#[cfg(not(feature = "benchmark_counters"))]
pub(crate) fn record_path_table_copy(_node_rows: usize, _bytes: usize) {}

#[cfg(not(feature = "benchmark_counters"))]
pub(crate) fn log_frontend_counters() {}
#[cfg(not(feature = "benchmark_counters"))]
pub(crate) fn record_path_max_depth(_depth: u32) {}
