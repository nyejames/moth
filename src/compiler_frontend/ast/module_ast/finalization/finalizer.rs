//! Final AST assembly.
//!
//! WHAT: owns HIR-boundary cleanup and final [`AstBuildResult`] construction, separating the
//! executable [`Ast`] from the public-interface and generic-template side results.
//! WHY: environment building and node emission should finish before template/module-constant
//! normalization mutates or packages the final AST output.
//!
//! [`AstBuildResult`]: crate::compiler_frontend::ast::AstBuildResult

use super::super::build_context::AstPhaseContext;
use super::super::emission::AstEmission;
use super::super::environment::{AstModuleEnvironment, AstModuleLookups, ResolvedPublicTraitRoot};
use super::normalize_ast::{TemplateNormalizationError, discard_nonexecutable_template_artifacts};
use super::static_if_specialization::{
    CommittedGenericRequests, StaticIfCandidate, StaticIfSpecialization,
};
use crate::compiler_frontend::ast::ast_nodes::{AstFunctionIdentity, AstNode, NodeKind};
use crate::compiler_frontend::ast::authored_failure_validation::{
    AuthoredFailureCallee, AuthoredFailureValidation,
};
use crate::compiler_frontend::ast::const_values::ConstValueStore;
use crate::compiler_frontend::ast::const_values::store::ConstValueStoreError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExprId, ExpressionFreezeRoots, PlaceId,
};
use crate::compiler_frontend::ast::expressions::failure_classification::{
    AstBuiltinFailureSummaries, SelectedRequestActivity, TemplateFailureSelection,
    selected_function_failure_facts,
};
use crate::compiler_frontend::ast::generic_bounds::BoundEvidenceSelection;
use crate::compiler_frontend::ast::generic_bounds::BoundLookup;
use crate::compiler_frontend::ast::generic_functions::{
    GenericRequestSlot, ModuleMaterialisationEnvironmentInput,
    ModuleMaterialisationPreparationBuilder, TemplateGuaranteeValidationInput,
    generic_template_closures, symbolic_call_is_infallible, validate_template_call_guarantees,
};
use crate::compiler_frontend::ast::statements::control_flow_exits::{
    ControlFlowExitSummary, analyze_control_flow_exits_with_never_targets,
};
use crate::compiler_frontend::ast::statements::terminality::{
    FunctionTerminalityPolicy, NeverProofNode, never_proof_cycle, terminality_policy_for_signature,
    validate_function_body_terminality, validate_function_body_terminality_with_exits,
};
use crate::compiler_frontend::ast::templates::top_level_templates::collect_const_top_level_fragments;
use crate::compiler_frontend::ast::{
    Ast, AstBuildResult, AstChoiceDefinition, AstPublicInterfaceProjectionInput,
    normalize_fast_operation_witnesses,
};
use crate::compiler_frontend::builtins::casts::conventions::Conversions;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastFallibility;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::{InfrastructureErrors, InfrastructureFailure};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    BuiltinFailureOriginKind, BuiltinFailureWitness, DiagnosticBag, DiagnosticDraft,
    InvalidFallibleHandlingReason, PreparedFailure,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::execution_constraints::{
    AstGenericMethodSelection, ConstraintOrigin, ConstraintSite, ExecutionConstraint,
    SelectedMethod, SelectedMethodConstraint, SelectedMethodConsumer,
};
use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;
use crate::compiler_frontend::headers::parse_file_headers::TopLevelConstFragment;
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::source::FrozenIdentityHandle;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use crate::compiler_frontend::traits::environment::CoreTraitKind;
use crate::compiler_frontend::traits::evidence::environment::InfallibleCastEvidenceContract;
use crate::timing_scope_attributed_opt;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

#[cfg(debug_assertions)]
use super::debug_type_validation::debug_validate_type_ids_for_hir;

/// Orchestrates the final AST assembly phase.
///
/// WHAT: consumes the resolved module environment and emitted AST nodes to
/// produce a fully normalized, validated [`Ast`] ready for HIR lowering.
///
/// WHY: separates finalization orchestration from environment building and
/// node emission so each phase has a single, clear responsibility.
pub(in crate::compiler_frontend::ast) struct AstFinalizer<'context, 'services> {
    pub(super) context: AstPhaseContext<'services>,
    pub(super) environment: AstModuleEnvironment,
    pub(super) path_fork:
        &'context mut crate::compiler_frontend::symbols::path_interner::PathInternerFork,
}

/// When AST finalization builds the declaring-module generic materialisation context.
///
/// WHAT: modules always retain the context, while a generated sidecar retains it only as the
///       requester of the nested generic requests its own body deferred.
/// WHY: the context copies module-wide lookup state. Building it for every generated sidecar
///      made generic instantiation quadratic in module size, although only nested requests read it.
pub(in crate::compiler_frontend::ast) enum MaterialisationContextRetention {
    Always,
    ForDeferredRequests,
}

/// Transient owners needed to detach the generated leaves of a typed equation.
pub(crate) struct AuthoredFailureRequesterCapture {
    pub(crate) builder: ModuleMaterialisationPreparationBuilder,
    pub(crate) constants: ConstValueStore,
    pub(crate) resources: Rc<RefCell<ModuleResourceTable>>,
}

impl ExpressionFreezeRoots for Vec<AstNode> {
    fn visit_expression_ids(&self, visitor: &mut dyn FnMut(ExprId)) {
        for node in self {
            node.visit_expression_ids(visitor);
        }
    }

    fn visit_expression_ids_mut(&mut self, visitor: &mut dyn FnMut(&mut ExprId)) {
        for node in self {
            node.visit_expression_ids_mut(visitor);
        }
    }

    fn visit_place_ids(&self, visitor: &mut dyn FnMut(PlaceId)) {
        for node in self {
            node.visit_place_ids(visitor);
        }
    }

    fn visit_place_ids_mut(&mut self, visitor: &mut dyn FnMut(&mut PlaceId)) {
        for node in self {
            node.visit_place_ids_mut(visitor);
        }
    }
}

impl<'context, 'services> AstFinalizer<'context, 'services> {
    /// Creates a finalizer owning the phase context and borrowing the path table.
    pub(in crate::compiler_frontend::ast) fn new(
        context: AstPhaseContext<'services>,
        environment: AstModuleEnvironment,
        path_fork: &'context mut crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    ) -> Self {
        Self {
            context,
            environment,
            path_fork,
        }
    }

    /// Assembles the final [`AstBuildResult`] from emitted nodes and the resolved environment.
    ///
    /// WHAT: runs template normalization, module-constant normalization, type-boundary
    /// validation, builtin merging, and choice-definition gathering in dependency order.
    ///
    /// WHY: each step mutates or consumes intermediate state that later steps depend on,
    /// so they must run sequentially in a single orchestration function.
    ///
    /// [`AstBuildResult`]: crate::compiler_frontend::ast::AstBuildResult
    pub(in crate::compiler_frontend::ast) fn finalize(
        mut self,
        mut emitted: AstEmission,
        top_level_const_fragments: &[TopLevelConstFragment],
        materialisation_retention: MaterialisationContextRetention,
        string_table: &mut StringTable,
    ) -> Result<AstBuildResult, PreparedFailure> {
        // ----------------------------
        //  Collect doc fragments
        // ----------------------------
        let doc_fragments = std::mem::take(&mut emitted.doc_fragments);
        // Constraint boundaries stay in authored attachment order for later verification.
        let constraint_boundaries = std::mem::take(&mut emitted.constraint_boundaries);
        let mut fast_operation_witnesses = std::mem::take(&mut emitted.fast_operation_witnesses);

        // ----------------------------
        //  Collect const top-level fragments
        // ----------------------------
        let const_top_level_fragments = collect_const_top_level_fragments(
            top_level_const_fragments,
            &mut emitted.const_templates_by_path,
        )
        .map_err(|error| self.error_messages(error, &mut emitted.warnings, string_table))?;

        // ----------------------------
        //  Normalize module constants
        // ----------------------------
        timing_scope_attributed_opt!(
            _module_constant_guard,
            self.context.timing_metric_family.module_constant(),
            self.context.timing_context
        );
        self.prepare_emitted_constants(&mut emitted, string_table)?;

        let mut static_candidate =
            self.prepare_authored_static_if_candidate(&mut emitted, string_table)?;
        let authored_failure_validation = {
            let generic_demand = emitted.deferred_generic_requests.iter().any(|slot| {
                matches!(
                    slot,
                    GenericRequestSlot::Concrete(_) | GenericRequestSlot::AssertionValidation(_)
                )
            });
            // A generated body can participate through an ordinary bound method without
            // containing choices or requests of its own.
            let generated_body = matches!(
                materialisation_retention,
                MaterialisationContextRetention::ForDeferredRequests
            );
            if generated_body || !static_candidate.selections().is_empty() || generic_demand {
                Some(self.project_authored_failure(
                    &mut emitted,
                    &static_candidate,
                    string_table,
                )?)
            } else {
                None
            }
        };
        if static_candidate.has_selections() {
            // The selected projection owns its exact annotated TIR contexts. Normalize and
            // validate those active views before publishing it.
            self.normalize_ast_templates_for_hir(static_candidate.ast_mut(), string_table)
                .map_err(|error| {
                    self.template_normalization_error_messages(
                        error,
                        &mut emitted.warnings,
                        string_table,
                    )
                })?;
            self.validate_no_unresolved_executable_types(static_candidate.ast(), None)
                .map_err(|error| self.error_messages(error, &mut emitted.warnings, string_table))?;
        }

        // Const bodies never reach the runtime-template materialization pass, so promote their
        // retained template handles to the finalized view identity the AST type boundary
        // requires. Modules without const bodies have no such handle: normalization already
        // promoted every runtime template. Materialised provider bodies also parse into this
        // expression store, but they are never validated at that boundary, so the emitted-body
        // check remains a complete proxy for "a retained handle finalization did not visit".
        if !emitted.const_function_bodies.is_empty() {
            self.context
                .expression_builder
                .finalize_retained_template_references();
        }

        // Required const bodies never reach HIR, but their authored types must still be fully
        // resolved before compile-time execution consumes them.
        self.validate_no_unresolved_executable_types(
            &emitted.const_function_bodies,
            Some((&self.environment.lookups, self.path_fork)),
        )
        .map_err(|error| self.error_messages(error, &mut emitted.warnings, string_table))?;

        let mut specialization = static_candidate.publish(&mut emitted.ast);

        // Authored assertion messages and stored insert declarations remain available to the
        // type/TIR boundary validation above. Discard their executable roots only after it succeeds.
        discard_nonexecutable_template_artifacts(
            &mut emitted.ast,
            &mut self.context.expression_builder,
            &mut self.context.const_values,
            self.path_fork,
            string_table,
        )
        .map_err(|error| {
            self.template_normalization_error_messages(error, &mut emitted.warnings, string_table)
        })?;

        // ----------------------------
        //  Specialise static Bool control flow
        // ----------------------------
        let template_specialization = StaticIfSpecialization::run(
            &mut emitted.validated_generic_template_bodies,
            &mut self.context.const_values,
            &mut self.context.expression_builder,
            Rc::clone(&self.context.template_ir_store),
            string_table,
            &self.environment.type_environment,
            Some(self.context.external_package_registry.as_ref()),
        )
        .map_err(|error| {
            self.template_normalization_error_messages(error, &mut emitted.warnings, string_table)
        })?;
        specialization.merge(template_specialization);
        // Const bodies retain their own executable roots, but they must see the same static Bool
        // specialisation ordinary and generic bodies receive before terminality analysis.
        let const_specialization = StaticIfSpecialization::run(
            &mut emitted.const_function_bodies,
            &mut self.context.const_values,
            &mut self.context.expression_builder,
            Rc::clone(&self.context.template_ir_store),
            string_table,
            &self.environment.type_environment,
            Some(self.context.external_package_registry.as_ref()),
        )
        .map_err(|error| {
            self.template_normalization_error_messages(error, &mut emitted.warnings, string_table)
        })?;
        specialization.merge(const_specialization);
        // Validation-only generic and const bodies never publish HIR blocks. Capture their
        // selected conditions as well as ordinary callees before committing requests.
        let static_if_function_provenance = specialization.take_function_provenance();
        // Inactive static branches are gone from every finalised executable body. Retain their
        // conservative authored spans so HIR projection can drop the fast-use evidence and
        // statement boundaries recorded while both branches were still live.
        let constraint_pruned_regions = specialization.constraint_pruned_regions().to_vec();
        // The Never proof graph and per-body terminality need the same exit analysis, so each
        // declared Never body is summarised once and both consumers read that summary. The
        // executable declarations lead the node list and keep their exact call targets; a
        // requester unions them with its generated sidecars' nodes after materialisation.
        let (mut never_proof_nodes, executable_never_count, never_exit_summaries) = self
            .declared_never_proof_nodes(
                &emitted.ast,
                &emitted.validated_generic_template_bodies,
                &emitted.const_function_bodies,
                &emitted.closures,
            );
        self.validate_never_proof_cycles(&never_proof_nodes, &mut emitted.warnings, string_table)?;
        never_proof_nodes.truncate(executable_never_count);
        let exact_never_proofs = never_proof_nodes;
        self.validate_specialized_function_terminality(
            &emitted.ast,
            &never_exit_summaries,
            &emitted.closures,
            &mut emitted.warnings,
            string_table,
        )?;
        self.validate_specialized_function_terminality(
            &emitted.validated_generic_template_bodies,
            &never_exit_summaries,
            &emitted.closures,
            &mut emitted.warnings,
            string_table,
        )?;
        self.validate_specialized_function_terminality(
            &emitted.const_function_bodies,
            &never_exit_summaries,
            &emitted.closures,
            &mut emitted.warnings,
            string_table,
        )?;
        let infallible_cast_evidence =
            self.collect_infallible_cast_evidence(&emitted.ast, &emitted.closures, string_table);
        let has_assertion_validation_candidates = emitted
            .deferred_generic_requests
            .iter()
            .any(|slot| matches!(slot, GenericRequestSlot::AssertionValidation(_)));
        // This is the ledger's single normalization point: resolution records one push per
        // selected operation, and duplicates or unordered rows are resolved once after every
        // emitter has contributed.
        normalize_fast_operation_witnesses(&mut fast_operation_witnesses);
        let has_request_bodies = !emitted.deferred_generic_requests.is_empty();
        let mut request_activity = SelectedRequestActivity::default();
        for slot in &emitted.deferred_generic_requests {
            match slot {
                GenericRequestSlot::NominalDemand(demand) if demand.constructor => {
                    request_activity.expect_constructor(demand.span)
                }
                GenericRequestSlot::DeferredNominal { demands, .. } => {
                    for demand in demands {
                        request_activity.expect_constructor(demand.span);
                    }
                }
                _ => {}
            }
        }
        let (function_failure_facts, assertion_validation_paths, symbolic_guarantees) = {
            let templates = self.context.template_ir_store.borrow();
            // Only selected concrete bodies contribute executable failure facts. Dormant generic
            // templates receive source checks separately and never supply HIR contributors.
            let facts = selected_function_failure_facts(
                &emitted.ast,
                &templates,
                &self.context.const_values,
                &self.context.expression_builder,
                has_request_bodies.then_some(&mut request_activity),
            )
            .map_err(|error| self.error_messages(error, &mut emitted.warnings, string_table))?;
            let symbolic_guarantees = if emitted.validated_generic_template_bodies.is_empty() {
                FxHashMap::default()
            } else {
                let lookups = &self.environment.lookups;
                let sites = lookups.receiver_methods.template_calls.take();
                let typed_call_is_infallible = |span| {
                    symbolic_call_is_infallible(sites.get(&span), &lookups.trait_environment)
                };
                let summaries = AstBuiltinFailureSummaries::compute(
                    &[&emitted.validated_generic_template_bodies, &emitted.ast],
                    Some(TemplateFailureSelection {
                        boundaries: &constraint_boundaries,
                        typed_call_is_infallible: &typed_call_is_infallible,
                    }),
                    &templates,
                    &self.context.const_values,
                    &self.context.expression_builder,
                )
                .map_err(|error| self.error_messages(error, &mut emitted.warnings, string_table))?;
                let formed_closures = generic_template_closures(
                    &emitted.validated_generic_template_bodies,
                    &emitted.closures,
                    &summaries,
                );
                let includes_body = |node: &AstNode, closures: &FxHashSet<PathId>| {
                    !matches!(
                        node.function_identity(),
                        Some(AstFunctionIdentity::Authored(path))
                            if emitted.closures.contains(&path) && !closures.contains(&path)
                    )
                };
                let template_bodies = emitted.validated_generic_template_bodies.iter();
                let public_paths = lookups
                    .exported_callable_paths
                    .iter()
                    .copied()
                    .filter(|path| {
                        lookups
                            .generic_function_templates_by_path
                            .contains_key(path)
                    })
                    .collect();
                let package = self
                    .context
                    .file_value_resolution
                    .as_ref()
                    .and_then(|services| services.module_origin.as_ref())
                    .map(|origin| origin.package());
                let guarantees = validate_template_call_guarantees(
                    template_bodies
                        .clone()
                        .filter(|node| includes_body(node, &formed_closures.selected)),
                    TemplateGuaranteeValidationInput {
                        summaries: &summaries,
                        boundaries: &constraint_boundaries,
                        traits: &lookups.trait_environment,
                        templates: &lookups.generic_function_templates_by_path,
                        sites: &sites,
                        published_paths: &public_paths,
                        package,
                    },
                    string_table,
                )
                .map_err(|diagnostic| {
                    self.diagnostic_failure(diagnostic, &mut emitted.warnings, string_table)
                })?;
                self.validate_generic_builtin_failure_boundaries(
                    &summaries,
                    template_bodies.filter(|node| includes_body(node, &formed_closures.authored)),
                    &mut emitted.warnings,
                    string_table,
                )?;
                guarantees
            };
            let assertion_paths = if has_assertion_validation_candidates {
                facts
                    .values()
                    .flat_map(|function| function.assertion_validation_paths())
                    .collect::<FxHashSet<_>>()
            } else {
                FxHashSet::default()
            };
            (facts, assertion_paths, symbolic_guarantees)
        };
        let (skipped_request_bodies, formed_closures) =
            request_activity.into_active_bodies(&emitted.closures);
        let committed_generic_requests = specialization
            .commit_generic_requests(
                std::mem::take(&mut emitted.deferred_generic_requests),
                &assertion_validation_paths,
                &skipped_request_bodies,
                &formed_closures,
            )
            .map_err(|error| self.error_messages(error, &mut emitted.warnings, string_table))?;
        let selected_method_constraints = self
            .collect_selected_method_constraints(&committed_generic_requests)
            .map_err(|error| {
                self.template_normalization_error_messages(
                    error,
                    &mut emitted.warnings,
                    string_table,
                )
            })?;

        // ----------------------------
        //  Synchronize finalized public defaults
        // ----------------------------
        // Defaults are already folded handles from their declaration boundary. Synchronize
        // those canonical handles into public and receiver contracts, without folding again.
        self.synchronize_normalized_public_defaults(&emitted.ast)
            .map_err(|error| {
                self.template_normalization_error_messages(
                    error,
                    &mut emitted.warnings,
                    string_table,
                )
            })?;

        let mut choice_definitions = self.collect_choice_definitions();
        for imported in &self.environment.lookups.imported_choice_definitions {
            if !choice_definitions
                .iter()
                .any(|definition| definition.nominal_path == imported.nominal_path)
            {
                choice_definitions.push(imported.clone());
            }
        }

        let AstModuleEnvironment {
            root_receiver_types: _,
            lookups,
            type_environment,
            resolved_public_type_roots,
            resolved_public_trait_roots,
            support_public_type_roots,
            support_public_trait_roots,
        } = self.environment;

        // Emission is complete, so the environment lookups `Rc` is the sole strong reference.
        // Recovering owned access lets the donor-local generic-template map and the builtin
        // struct nodes move directly into the build result without cloning body tokens or an
        // `Rc::try_unwrap` dance in semantic orchestration.
        let mut owned_lookups = match Rc::try_unwrap(lookups) {
            Ok(lookups) => lookups,
            Err(shared) => {
                let error = InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!(
                        "AST finalization: the module environment lookups has {} remaining \
                     reference(s) after emission; a non-unique environment is an internal \
                     invariant violation",
                        Rc::strong_count(&shared)
                    ),
                );
                return Err(PreparedFailure::Infrastructure(error.into()));
            }
        };

        for (path, dependencies) in symbolic_guarantees {
            let template = owned_lookups
                .generic_function_templates_by_path
                .get_mut(&path)
                .expect("published guarantee dependencies belong to a resolved generic template");
            template.symbolic_guarantee_dependencies = dependencies;
        }

        let retain_materialisation_context = !owned_lookups.const_function_body_tokens.is_empty()
            || match materialisation_retention {
                MaterialisationContextRetention::Always => true,
                MaterialisationContextRetention::ForDeferredRequests => {
                    !committed_generic_requests.executable.is_empty()
                        || !committed_generic_requests.assertion_validation.is_empty()
                        || selected_method_constraints
                            .iter()
                            .any(|check| matches!(check.method, SelectedMethod::Generic(_)))
                        || authored_failure_validation
                            .as_ref()
                            .is_some_and(Self::failure_validation_needs_requester)
                }
            };
        let materialisation_context = if retain_materialisation_context {
            let source_files_by_declaration =
                std::mem::take(&mut owned_lookups.module_symbols.canonical_source_by_symbol_path);
            Some(Self::capture_materialisation_context(
                &self.context,
                &owned_lookups,
                source_files_by_declaration,
                &type_environment,
                &[
                    &resolved_public_trait_roots,
                    &resolved_public_type_roots.representation_traits,
                    support_public_trait_roots.as_deref().unwrap_or_default(),
                    support_public_type_roots
                        .as_ref()
                        .map_or(&[], |roots| roots.representation_traits.as_slice()),
                ],
                string_table,
            ))
        } else {
            None
        };

        #[cfg(feature = "benchmark_counters")]
        super::expression_census::record_published_expression_census(
            &self.context.expression_builder,
        );

        #[cfg(debug_assertions)]
        {
            // Runs after the builtin merge so the boundary check walks the complete
            // builtin+source AST. The shared module store is the authority for finalized views.
            let template_ir_store = self.context.template_ir_store.borrow();
            debug_validate_type_ids_for_hir(
                &emitted.ast,
                &self.context.const_values,
                &choice_definitions,
                &type_environment,
                &template_ir_store,
                &self.context.expression_builder,
            );
        }
        // Collect transitive synthetic-interface provenance for const and generic bodies before
        // their validation-only AST roots are released.
        let callable_body_provenance = collect_callable_body_provenance(
            &self.context,
            &owned_lookups,
            self.path_fork,
            &emitted.ast,
            &emitted.validated_generic_template_bodies,
            &emitted.const_function_bodies,
            &static_if_function_provenance,
        )
        .map_err(|error| PreparedFailure::Infrastructure(error.into()))?;
        // Validation-only roots stay available through every TIR, failure and debug reader.
        // Only completed executable roots enter the consuming freeze after this barrier.
        emitted.validated_generic_template_bodies.clear();
        emitted.const_function_bodies.clear();
        let AstPhaseContext {
            template_ir_store,
            expression_builder,
            const_values,
            file_value_resolution,
            synthesizes_entry_start,
            ..
        } = self.context;
        let template_ir_store = Rc::try_unwrap(template_ir_store).map_err(|shared| {
            PreparedFailure::Infrastructure(
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!(
                        "AST finalization: {} TIR references remain at the last-reader barrier",
                        Rc::strong_count(&shared)
                    ),
                )
                .into(),
            )
        })?;
        drop(template_ir_store);
        let expressions = expression_builder
            .freeze(&mut emitted.ast)
            .map_err(|error| PreparedFailure::Infrastructure(error.into()))?;

        let support_callable_body_provenance = support_public_type_roots
            .as_ref()
            .map(|_| callable_body_provenance.clone());
        let public_interface_projection_input = AstPublicInterfaceProjectionInput {
            root_table: resolved_public_type_roots,
            trait_roots: resolved_public_trait_roots,

            callable_body_provenance,
        };
        let support_public_interface_projection_input =
            match (support_public_type_roots, support_public_trait_roots) {
                (Some(root_table), Some(trait_roots)) => Some(AstPublicInterfaceProjectionInput {
                    root_table,
                    trait_roots,

                    callable_body_provenance: support_callable_body_provenance.unwrap_or_default(),
                }),
                _ => None,
            };
        let module_resources = file_value_resolution
            .as_ref()
            .map(|services| Rc::clone(&services.module_resources));
        Ok(AstBuildResult {
            authored_failure_validation,
            selected_method_constraints,
            ast: Ast {
                nodes: emitted.ast,
                closures: emitted.closures,
                expressions,
                const_values,
                doc_fragments,
                constraint_boundaries,
                fast_operation_witnesses,
                function_failure_facts,
                exported_callable_paths: owned_lookups.exported_callable_paths,
                constraint_pruned_regions,
                synthesizes_entry_start,
                const_top_level_fragments,
                warnings: emitted.warnings,
                choice_definitions,
                imported_struct_definitions: owned_lookups.imported_struct_definitions,
                type_environment,
                imported_functions_by_local_path: owned_lookups.imported_functions_by_local_path,
                infallible_cast_evidence,
            },
            module_resources,
            public_interface_projection_input,
            support_public_interface_projection_input,
            materialisation_context,
            deferred_generic_requests: committed_generic_requests.executable,
            assertion_validation_generic_requests: committed_generic_requests.assertion_validation,
            exact_never_proofs,
        })
    }

    /// Finish only the typed authored input needed to answer a generated failure query.
    pub(in crate::compiler_frontend::ast) fn finalize_for_failure_validation(
        mut self,
        mut emitted: AstEmission,
        string_table: &mut StringTable,
    ) -> Result<
        (
            AuthoredFailureValidation,
            Option<AuthoredFailureRequesterCapture>,
        ),
        PreparedFailure,
    > {
        self.prepare_emitted_constants(&mut emitted, string_table)?;
        let candidate = self.prepare_authored_static_if_candidate(&mut emitted, string_table)?;
        let mut validation =
            self.project_authored_failure(&mut emitted, &candidate, string_table)?;
        // Demand dependencies contribute equations. Inactive source obligations belong to
        // their actual compilation roots and can refer to that root's diagnostic type arena.
        let mut demands = FxHashSet::default();
        for equation in validation.equations.values_mut() {
            equation.inactive_catches.clear();
            equation.inactive_assertions.clear();
            demands.extend(equation.demanded_paths());
        }
        validation.callees.retain(|path, _| demands.contains(path));
        let requester = if Self::failure_validation_needs_requester(&validation) {
            let resources = self
                .context
                .file_value_resolution
                .as_ref()
                .map(|services| Rc::clone(&services.module_resources))
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Generated failure validation has no sidecar-local resource table",
                    )
                })?;
            Some(AuthoredFailureRequesterCapture {
                builder: Self::capture_materialisation_context(
                    &self.context,
                    &self.environment.lookups,
                    // Generated failure validation reconstructs retained bodies without headers.
                    FxHashMap::default(),
                    &self.environment.type_environment,
                    &[
                        &self.environment.resolved_public_trait_roots,
                        &self
                            .environment
                            .resolved_public_type_roots
                            .representation_traits,
                        self.environment
                            .support_public_trait_roots
                            .as_deref()
                            .unwrap_or_default(),
                        self.environment
                            .support_public_type_roots
                            .as_ref()
                            .map_or(&[], |roots| roots.representation_traits.as_slice()),
                    ],
                    string_table,
                ),
                constants: self.context.const_values,
                resources,
            })
        } else {
            None
        };
        Ok((validation, requester))
    }

    fn failure_validation_needs_requester(validation: &AuthoredFailureValidation) -> bool {
        validation
            .callees
            .values()
            .any(|callee| matches!(callee, AuthoredFailureCallee::Generated(_)))
    }

    fn prepare_emitted_constants(
        &mut self,
        emitted: &mut AstEmission,
        string_table: &mut StringTable,
    ) -> Result<(), PreparedFailure> {
        // Content has been owned by the phase since declaration/default construction. Module
        // rows bind header-resolved values into that same owner, never a second graph.
        let mut const_values = std::mem::take(&mut self.context.const_values);
        const_values
            .populate_from_declaration_table(
                &self.environment.lookups.declaration_table,
                &self.environment.lookups.resolved_module_constants,
            )
            .map_err(|error| {
                self.const_value_store_error_messages(error, &mut emitted.warnings, string_table)
            })?;
        self.context.const_values = const_values;
        Ok(())
    }

    fn project_authored_failure(
        &self,
        emitted: &mut AstEmission,
        candidate: &StaticIfCandidate,
        string_table: &StringTable,
    ) -> Result<AuthoredFailureValidation, PreparedFailure> {
        let templates = self.context.template_ir_store.borrow();
        AuthoredFailureValidation::project(
            &emitted.ast,
            &templates,
            &self.context.const_values,
            &self.context.expression_builder,
            candidate.selections(),
            &self.environment.lookups.imported_functions_by_local_path,
            &emitted.deferred_generic_requests,
        )
        .map_err(|error| self.error_messages(error, &mut emitted.warnings, string_table))
    }

    fn capture_materialisation_context(
        services: &AstPhaseContext<'_>,
        lookups: &AstModuleLookups,
        source_files_by_declaration: FxHashMap<PathId, PathId>,
        type_environment: &TypeEnvironment,
        public_trait_roots: &[&[ResolvedPublicTraitRoot]],
        string_table: &StringTable,
    ) -> ModuleMaterialisationPreparationBuilder {
        ModuleMaterialisationPreparationBuilder::from_environment(
            ModuleMaterialisationEnvironmentInput {
                lookups,
                source_files_by_declaration,
                type_environment,
                public_trait_paths: public_trait_roots
                    .iter()
                    .flat_map(|roots| roots.iter().map(|root| root.canonical_path))
                    .collect(),
                synthetic_origins: services
                    .file_value_resolution
                    .as_ref()
                    .and_then(|services| match services.literal_domain.as_ref()? {
                        crate::compiler_frontend::ast::LiteralDomain::Source {
                            origins, ..
                        } if origins.is_synthetic() => Some(Arc::clone(origins)),
                        _ => None,
                    }),
                module_origin: services
                    .file_value_resolution
                    .as_ref()
                    .and_then(|services| services.module_origin.clone()),
                public_source_trait_origins: services
                    .file_value_resolution
                    .as_ref()
                    .map(|services| Arc::clone(&services.public_source_trait_origins))
                    .unwrap_or_default(),
                stage0_resolution_facts: services
                    .file_value_resolution
                    .as_ref()
                    .and_then(|services| services.stage0_resolution_facts.clone()),
                frozen_identity_handle: services
                    .file_value_resolution
                    .as_ref()
                    .map(|services| services.frozen_identity_handle.clone())
                    .unwrap_or_else(FrozenIdentityHandle::new),
                string_table,
                template_const_loop_iteration_limit: services.template_const_loop_iteration_limit,
            },
        )
    }

    /// Record static choices and validate the authored tree while both arms are still present.
    fn prepare_authored_static_if_candidate(
        &mut self,
        emitted: &mut AstEmission,
        string_table: &mut StringTable,
    ) -> Result<StaticIfCandidate, PreparedFailure> {
        // Selection edits its projection. Validate the original arms while the authored
        // tree and its deferred request ledger are still intact.
        let candidate = StaticIfCandidate::prepare(
            &emitted.ast,
            &mut self.context.const_values,
            &mut self.context.expression_builder,
            Rc::clone(&self.context.template_ir_store),
            string_table,
            &self.environment.type_environment,
            Some(self.context.external_package_registry.as_ref()),
        )
        .map_err(|error| {
            self.template_normalization_error_messages(error, &mut emitted.warnings, string_table)
        })?;

        self.normalize_ast_templates_for_hir(&mut emitted.ast, string_table)
            .map_err(|error| {
                self.template_normalization_error_messages(
                    error,
                    &mut emitted.warnings,
                    string_table,
                )
            })?;
        self.validate_no_unresolved_executable_types(&emitted.ast, None)
            .map_err(|error| self.error_messages(error, &mut emitted.warnings, string_table))?;
        Ok(candidate)
    }

    fn diagnostic_failure(
        &self,
        diagnostic: DiagnosticDraft,
        warnings: &mut Vec<DiagnosticDraft>,
        string_table: &mut StringTable,
    ) -> PreparedFailure {
        warnings.clear();
        PreparedFailure::capture_diagnosed(
            DiagnosticBag::from(diagnostic),
            string_table.take_for_handoff(),
            Some(&self.environment.type_environment),
            Some(Arc::new(self.path_fork.shared_table())),
        )
    }
    fn append_builtin_failure_witness_labels(
        mut diagnostic: DiagnosticDraft,
        witness: &BuiltinFailureWitness,
    ) -> DiagnosticDraft {
        for span in witness.call_spans.iter().copied().flatten() {
            diagnostic =
                diagnostic.with_label(Some(span), Some(LabelDraftMessage::BuiltinFailureCall));
        }
        if let Some(span) = witness.origin_span {
            let message = match witness.origin {
                BuiltinFailureOriginKind::Operation => LabelDraftMessage::BuiltinFailureOrigin,
                BuiltinFailureOriginKind::CompoundWriteBack { target } => {
                    LabelDraftMessage::BuiltinWriteBackOrigin {
                        target_type_id: target,
                    }
                }
            };
            diagnostic = diagnostic.with_label(Some(span), Some(message));
        }
        diagnostic
    }

    /// Routes infrastructure failures through their typed lane.
    pub(in crate::compiler_frontend::ast) fn error_messages(
        &self,
        error: impl Into<Box<InfrastructureErrors>>,
        _warnings: &mut Vec<DiagnosticDraft>,
        _string_table: &StringTable,
    ) -> PreparedFailure {
        PreparedFailure::Infrastructure(error.into())
    }

    /// Converts a [`TemplateNormalizationError`] into a prepared or infrastructure failure.
    fn template_normalization_error_messages(
        &self,
        error: TemplateNormalizationError,
        warnings: &mut Vec<DiagnosticDraft>,
        string_table: &mut StringTable,
    ) -> PreparedFailure {
        match error {
            TemplateNormalizationError::Diagnostic(diagnostic) => {
                self.diagnostic_failure(diagnostic, warnings, string_table)
            }
            TemplateNormalizationError::Infrastructure(error) => {
                self.error_messages(error, warnings, string_table)
            }
        }
    }

    fn const_value_store_error_messages(
        &self,
        error: ConstValueStoreError,
        warnings: &mut Vec<DiagnosticDraft>,
        string_table: &mut StringTable,
    ) -> PreparedFailure {
        match error {
            ConstValueStoreError::Diagnostic(diagnostic) => {
                self.diagnostic_failure(diagnostic, warnings, string_table)
            }
            ConstValueStoreError::Infrastructure(error) => {
                self.error_messages(error, warnings, string_table)
            }
        }
    }

    /// Signature selection scans only demanded pairs. Project executable requests and nominal
    /// applications after pruning so validating a branch cannot impose its guarantees.
    fn collect_selected_method_constraints(
        &self,
        requests: &CommittedGenericRequests,
    ) -> Result<
        Vec<SelectedMethodConstraint<AstGenericMethodSelection, PathId>>,
        TemplateNormalizationError,
    > {
        let lookups = &self.environment.lookups;
        let receiver_methods = &lookups.receiver_methods;
        let demanded = receiver_methods.demanded.borrow();
        let active_nominal_demands = receiver_methods.active_nominal_demands.borrow();
        let request_demands = requests.executable.iter().flat_map(|request| {
            let consumer = Some(SelectedMethodConsumer::Generated(request.instance_path));
            request.evidence.iter().filter_map(move |selection| {
                let (target, trait_id) = match *selection {
                    BoundEvidenceSelection::Matched {
                        target_type_id,
                        trait_id,
                    } => (target_type_id, trait_id),
                    // Replay installs signature matches. This call, not the earlier template
                    // check, makes the selected guarantee an obligation.
                    BoundEvidenceSelection::Registered(id) => {
                        let row = lookups.trait_evidence_environment.get(id)?;
                        (row.target_type_id, row.trait_id)
                    }
                    BoundEvidenceSelection::BuiltinCastProof { .. } => return None,
                };
                Some((target, trait_id, request.call_span, consumer))
            })
        });
        let mut active = active_nominal_demands
            .iter()
            .copied()
            .chain(requests.nominal_demands.iter().copied())
            .map(|demand| {
                (
                    demand.target,
                    demand.trait_id,
                    demand.span,
                    demand.catch_scope.map(SelectedMethodConsumer::CatchHandler),
                )
            })
            .chain(request_demands);
        let mut visited_pairs = FxHashSet::default();
        let mut visited_guarantees = FxHashSet::default();
        let mut checks = Vec::new();

        let mut dependencies = std::collections::VecDeque::new();
        while let Some((target, trait_id, demand_span, consumer)) =
            active.next().or_else(|| dependencies.pop_front())
        {
            if !visited_pairs.insert((target, trait_id, consumer)) {
                continue;
            }
            let infallible = match lookups.trait_environment.core_trait_kind(trait_id) {
                Some(CoreTraitKind::Castable { fallibility, .. }) => {
                    if !matches!(
                        self.environment.type_environment.get(target),
                        Some(TypeDefinition::GenericInstance(_))
                    ) {
                        continue;
                    }
                    fallibility == BuiltinCastFallibility::Infallible
                }
                Some(CoreTraitKind::Displayable) | None => false,
            };
            let evidence = demanded
                .lookup(target, trait_id)
                .and_then(|id| demanded.get(id))
                .or_else(|| {
                    let installed = &lookups.trait_evidence_environment;
                    installed
                        .lookup(target, trait_id)
                        .and_then(|id| installed.get(id))
                })
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "An active trait demand lost its selected members",
                    )
                })?;
            let definition = lookups.trait_environment.get(trait_id).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "An active trait demand lost its requirement definition",
                )
            })?;
            if evidence.requirements.len() != definition.requirements.len() {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "An active trait demand has an incomplete member selection",
                )
                .into());
            }
            for (mapping, requirement) in evidence.requirements.iter().zip(&definition.requirements)
            {
                if mapping.requirement_id != requirement.id {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "An active trait demand has an out-of-order member selection",
                    )
                    .into());
                }
                let Some(method) = requirement.method() else {
                    continue; // Common fields have no execution contract.
                };
                let (trait_sites, trait_source_owner) = lookups
                    .trait_environment
                    .imported_constraint_sites(requirement.id)
                    .map_or((&method.constraint_sites, None), |(sites, owner)| {
                        (sites, Some(owner))
                    });
                let path = mapping.member.source_path();
                let template =
                    path.and_then(|path| lookups.generic_function_templates_by_path.get(&path));
                // Eligibility also selected the receiver's own limits. They may impose
                // guarantees even when this consumer never calls the method.
                if let Some(template) = template {
                    let types = &self.environment.type_environment;
                    let Some(TypeDefinition::GenericInstance(instance)) = types.get(target) else {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "Selected generic method has no receiver arguments",
                        )
                        .into());
                    };
                    let parameters = types
                        .generic_parameters(template.generic_parameter_list_id)
                        .expect("selected template has resolved parameters");
                    for (parameter, &argument) in
                        parameters.parameters.iter().zip(&instance.arguments)
                    {
                        for &bound in parameter.limit.traits() {
                            dependencies.push_back((argument, bound, demand_span, consumer));
                        }
                    }
                }
                for constraint in method
                    .constraints
                    .iter()
                    .map(Some)
                    .chain(infallible.then_some(None))
                {
                    let selected = if let Some(path) = path {
                        if !visited_guarantees.insert((
                            path,
                            template.map(|_| target),
                            constraint,
                            consumer,
                        )) {
                            continue;
                        }
                        // A template is not an executable guarantee. Convergence joins the exact
                        // receiver to the active method instance before checking its summary.
                        if template.is_some() {
                            SelectedMethod::Generic(AstGenericMethodSelection {
                                path,
                                receiver: target,
                            })
                        } else {
                            SelectedMethod::Source(
                                lookups
                                    .imported_functions_by_local_path
                                    .get(&path)
                                    .map_or(SourceFunctionTarget::Local(path), |contract| {
                                        contract.target.clone()
                                    }),
                            )
                        }
                    } else if constraint == Some(ExecutionConstraint::NotFail)
                        && method
                            .return_contract
                            .ordinary()
                            .is_some_and(|returns| returns.is_fallible())
                    {
                        // Builtins are synchronous, ordinary operations. Their only possible
                        // violation still needs a live consumer before it becomes a diagnostic.
                        SelectedMethod::FallibleBuiltin(requirement.name)
                    } else {
                        continue;
                    };
                    let span = demand_span.or(requirement.span).ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "A selected method guarantee has no demand or requirement site",
                        )
                    })?;
                    checks.push(SelectedMethodConstraint {
                        method: selected,
                        consumer,
                        constraint,
                        site: ConstraintSite {
                            span,
                            origin: ConstraintOrigin::Conformance {
                                trait_span: constraint.and_then(|c| trait_sites.span(c)),
                            },
                        },
                        trait_source_owner: trait_source_owner.cloned(),
                        imported_method_site: path
                            .and_then(|path| receiver_methods.imported_method_site(path)),
                    });
                }
            }
        }
        Ok(checks)
    }

    /// Every emitted conversion has a proof obligation, including an uncalled nongeneric method.
    /// Generated instances are emitted below their retained template's path. Use that path for
    /// method identity and the authored site, but match the concrete body's substituted signature.
    fn collect_infallible_cast_evidence(
        &self,
        concrete_nodes: &[AstNode],
        closures: &FxHashSet<PathId>,
        string_table: &StringTable,
    ) -> FxHashMap<PathId, InfallibleCastEvidenceContract> {
        let lookups = &self.environment.lookups;
        let methods = &lookups.receiver_methods;
        let conversions = Conversions {
            types: &self.environment.type_environment,
            traits: &lookups.trait_environment,
            lookup: BoundLookup::declarations(
                &lookups.trait_evidence_environment,
                methods,
                self.path_fork,
                &lookups.generic_function_templates_by_path,
                None,
            ),
            strings: string_table,
        };
        let mut contracts = FxHashMap::default();
        for node in concrete_nodes {
            let NodeKind::Function(path, signature, _) = &node.kind else {
                continue;
            };
            if closures.contains(path) {
                continue;
            }
            let (method, signature_span) = if let Some(method) = methods.by_function_path.get(path)
            {
                (method, method.declaration_span.or(node.span))
            } else {
                let Some(template_path) = self.path_fork.parent(*path) else {
                    continue;
                };
                let Some(template) = lookups
                    .generic_function_templates_by_path
                    .get(&template_path)
                else {
                    continue;
                };
                let Some(method) = methods.by_function_path.get(&template_path) else {
                    continue;
                };
                (method, template.declaration_span)
            };
            if method.evaluation != CallableEvaluation::Runtime {
                continue;
            }
            let Some(name) = self.path_fork.component(method.function_path) else {
                continue;
            };
            let Some(parameter) = signature.parameters.first() else {
                continue;
            };
            let receiver_type = parameter.type_id;
            let Some(target) = conversions.infallible_target(receiver_type, name, signature) else {
                continue;
            };
            contracts.insert(
                *path,
                InfallibleCastEvidenceContract {
                    receiver_type,
                    target,
                    signature_span,
                },
            );
        }
        contracts
    }

    /// Check ordinary template failure rules using AST-local call and catch closure. Conversion
    /// obligations belong only to concrete bodies and are discharged later by HIR convergence.
    fn validate_generic_builtin_failure_boundaries<'body>(
        &self,
        summaries: &AstBuiltinFailureSummaries,
        selected_template_bodies: impl Iterator<Item = &'body AstNode>,
        warnings: &mut Vec<DiagnosticDraft>,
        string_table: &mut StringTable,
    ) -> Result<(), PreparedFailure> {
        let builtin_error_type = self
            .environment
            .type_environment
            .type_id_for_canonical_identity(&CanonicalTypeIdentity::Builtin(
                CanonicalBuiltinType::Error,
            ));
        for node in selected_template_bodies {
            let signature = match &node.kind {
                NodeKind::Function(_, signature, _) | NodeKind::EntryStart(signature, _) => {
                    signature
                }
                _ => continue,
            };
            let Some(identity) = node.function_identity() else {
                continue;
            };
            let Some(pending) = summaries.function_facts(identity) else {
                continue;
            };
            let authored_path = match identity {
                AstFunctionIdentity::Authored(path) => Some(path),
                AstFunctionIdentity::Entry => None,
            };
            for check in &pending.body.deferred_custom_catches {
                let candidate = check
                    .candidates
                    .iter()
                    .find(|candidate| summaries.is_active(candidate));
                if check.eligibility_only {
                    if candidate.is_some() {
                        continue;
                    }
                    return Err(self.diagnostic_failure(
                        choices_control_flow::invalid_fallible_handling(
                            InvalidFallibleHandlingReason::CatchOnNonFallible,
                            check.catch_span,
                        ),
                        warnings,
                        string_table,
                    ));
                }
                if let Some(candidate) = candidate {
                    let mut diagnostic = choices_control_flow::invalid_fallible_handling(
                        InvalidFallibleHandlingReason::CustomErrorMixedWithImplicitFailure {
                            error_type_id: check.error_type_id,
                            typed_producer_span: check.typed_producer_span,
                            implicit_producer_span: candidate.span,
                        },
                        check.catch_span,
                    );
                    if let Some(span) = check.typed_producer_span {
                        diagnostic = diagnostic.with_label(
                            Some(span),
                            Some(LabelDraftMessage::TypedFailureProducer {
                                error_type_id: check.error_type_id,
                            }),
                        );
                    }
                    if let Some(span) = candidate.span {
                        diagnostic = diagnostic.with_label(
                            Some(span),
                            Some(LabelDraftMessage::ImplicitFailureProducer),
                        );
                    }
                    return Err(self.diagnostic_failure(diagnostic, warnings, string_table));
                }
            }
            if let Some(contributor) = pending
                .assertion_message_calls
                .iter()
                .find(|contributor| summaries.is_active(contributor))
            {
                return Err(self.diagnostic_failure(
                    choices_control_flow::invalid_fallible_handling(
                        InvalidFallibleHandlingReason::AssertionMessageCannotEscape,
                        contributor.span.or(node.span),
                    ),
                    warnings,
                    string_table,
                ));
            }
            // Never contracts have no error channel and are closed boundaries even when private.
            let custom_error = match signature.return_contract.ordinary() {
                None => None,
                Some(returns) => match returns.error() {
                    Some(error_type) if Some(error_type) == builtin_error_type => continue,
                    Some(error_type) => Some(error_type),
                    None if authored_path.is_some_and(|path| {
                        self.environment
                            .lookups
                            .exported_callable_paths
                            .contains(&path)
                    }) =>
                    {
                        None
                    }
                    None => continue,
                },
            };
            let contributor = summaries.first_active(&pending.body.implicit);
            let Some(contributor) = contributor else {
                continue;
            };
            let witness = summaries.witness(contributor);
            let reason_witness = BuiltinFailureWitness {
                call_spans: Vec::new(),
                origin_span: None,
                origin: witness.origin,
                elided_call_hops: witness.elided_call_hops,
            };
            let reason = match (signature.return_contract.is_never(), custom_error) {
                (true, _) => {
                    InvalidFallibleHandlingReason::UnhandledBuiltinFailureInNeverFunction {
                        witness: Box::new(reason_witness),
                    }
                }
                (false, Some(error_type_id)) => {
                    InvalidFallibleHandlingReason::UnhandledBuiltinFailureInCustomErrorFunction {
                        error_type_id,
                        witness: Box::new(reason_witness),
                    }
                }
                (false, None) => {
                    InvalidFallibleHandlingReason::UnhandledBuiltinFailureInExportedFunction {
                        witness: Box::new(reason_witness),
                    }
                }
            };
            let diagnostic = choices_control_flow::invalid_fallible_handling(
                reason,
                node.span.or(contributor.span),
            );
            let diagnostic = Self::append_builtin_failure_witness_labels(diagnostic, &witness);
            return Err(self.diagnostic_failure(diagnostic, warnings, string_table));
        }
        Ok(())
    }

    /// Rejects a circular divergence proof in this module's declaring template graph before
    /// per-body validation runs.
    ///
    /// WHAT: checks the declared Never dependency graph across concrete functions and generic
    ///       template bodies in this module, resolving concrete generic calls to their template
    ///       declarations, then reports the first circular proof.
    /// WHY: a body must not validate against an unproven peer contract. Checking the graph once
    ///      per module keeps the bookkeeping compiler-local and independent of declaration order;
    ///      an acyclic group is valid whether it is declared before or after its dependency.
    ///      This graph proves declarations, including uncalled templates. A requester's exact
    ///      call-target graph, checked after generated materialisation, proves the generated
    ///      instances that this graph deliberately folds into their templates.
    fn validate_never_proof_cycles(
        &self,
        nodes: &[NeverProofNode],
        warnings: &mut Vec<DiagnosticDraft>,
        string_table: &mut StringTable,
    ) -> Result<(), PreparedFailure> {
        let templates = &self.environment.lookups.generic_function_templates_by_path;
        let template_declaration = |target: PathId| {
            let Some(parent) = self.path_fork.parent(target) else {
                return target;
            };
            match templates.get(&parent) {
                // A template's callback parameter is its child too, but no instance of it.
                Some(template)
                    if !template
                        .signature
                        .parameters
                        .iter()
                        .any(|parameter| parameter.id == target) =>
                {
                    parent
                }
                _ => target,
            }
        };
        let Some((_, diagnostic)) = never_proof_cycle(nodes, template_declaration) else {
            return Ok(());
        };
        Err(self.diagnostic_failure(diagnostic, warnings, string_table))
    }

    /// Collects every declared `-> !` function's proof node and exit summary.
    ///
    /// WHAT: analyses each Never body once, executable declarations first and validated generic
    ///       template bodies after, keeping each body's exact Never call targets. Returns the
    ///       nodes, the count of leading executable nodes and the summary keyed by declaration
    ///       path.
    /// WHY: the proof graph and per-body terminality both need the exit analysis; one pass keeps
    ///      every Never body from being walked twice. Exact targets serve both graphs without a
    ///      second copy: the template check resolves instance paths at check time, and the
    ///      executable prefix becomes the requester's exact-target nodes.
    fn declared_never_proof_nodes(
        &self,
        executable: &[AstNode],
        template_bodies: &[AstNode],
        const_bodies: &[AstNode],
        closures: &FxHashSet<PathId>,
    ) -> (
        Vec<NeverProofNode>,
        usize,
        FxHashMap<PathId, ControlFlowExitSummary>,
    ) {
        let mut nodes = Vec::new();
        let mut executable_count = 0;
        let mut summaries = FxHashMap::default();
        for (is_executable, ast_nodes) in [
            (true, executable),
            (false, template_bodies),
            (false, const_bodies),
        ] {
            for node in ast_nodes {
                let NodeKind::Function(path, signature, body) = &node.kind else {
                    continue;
                };
                if !signature.return_contract.is_never() {
                    continue;
                }
                let (summary, dependencies) = analyze_control_flow_exits_with_never_targets(
                    body,
                    self.context.expression_builder.store(),
                    &self.context.const_values,
                );
                summaries.insert(*path, summary);
                nodes.push(NeverProofNode {
                    key: *path,
                    function_name: self.authored_function_name(*path, closures),
                    span: node.span,
                    dependencies,
                });
            }
            if is_executable {
                executable_count = nodes.len();
            }
        }
        (nodes, executable_count, summaries)
    }

    /// The name an author gave this function. A closure has only a compiler-made one.
    fn authored_function_name(
        &self,
        path: PathId,
        closures: &FxHashSet<PathId>,
    ) -> Option<StringId> {
        (!closures.contains(&path))
            .then(|| self.path_fork.component(path))
            .flatten()
    }

    fn validate_specialized_function_terminality(
        &self,
        ast_nodes: &[crate::compiler_frontend::ast::ast_nodes::AstNode],
        never_exit_summaries: &FxHashMap<PathId, ControlFlowExitSummary>,
        closures: &FxHashSet<PathId>,
        warnings: &mut Vec<DiagnosticDraft>,
        string_table: &mut StringTable,
    ) -> Result<(), PreparedFailure> {
        for node in ast_nodes {
            let (signature, body, function_name, function_path) = match &node.kind {
                NodeKind::Function(path, signature, body) => (
                    signature,
                    body,
                    self.authored_function_name(*path, closures),
                    Some(*path),
                ),
                NodeKind::EntryStart(signature, body) => (signature, body, None, None),
                _ => continue,
            };
            let policy = match terminality_policy_for_signature(
                signature,
                matches!(&node.kind, NodeKind::EntryStart(..)),
            ) {
                // A closure can't declare `-> !`, so one that never returns still fits its slot.
                FunctionTerminalityPolicy::RejectUnannotatedDivergence
                    if function_path.is_some_and(|path| closures.contains(&path)) =>
                {
                    FunctionTerminalityPolicy::AllowImplicitUnit
                }
                policy => policy,
            };
            let terminality_diagnostic =
                match function_path.and_then(|path| never_exit_summaries.get(&path)) {
                    Some(exits) => validate_function_body_terminality_with_exits(
                        *exits,
                        policy,
                        node.span,
                        function_name,
                    ),
                    None => validate_function_body_terminality(
                        body,
                        policy,
                        node.span,
                        function_name,
                        self.context.expression_builder.store(),
                        &self.context.const_values,
                    ),
                };
            if let Some(diagnostic) = terminality_diagnostic {
                return Err(self.diagnostic_failure(diagnostic, warnings, string_table));
            }
        }
        Ok(())
    }

    /// Collects all non-generic choice definitions from the resolved environment.
    ///
    /// WHAT: iterates the declaration table and extracts choice definitions that
    /// have no generic parameters, so HIR can emit them as concrete nominal types.
    ///
    /// WHY: generic choices are templates, not concrete types, and must not be
    /// emitted as standalone definitions.
    fn collect_choice_definitions(&self) -> Vec<AstChoiceDefinition> {
        let mut choice_definitions = vec![];
        for entry in self.environment.lookups.declaration_table.iter() {
            let Some(TypeDefinition::Custom(definition)) =
                self.environment.type_environment.get(entry.type_id)
            else {
                continue;
            };

            if !definition.has_variants() || definition.generic_parameters.is_some() {
                continue;
            }

            choice_definitions.push(AstChoiceDefinition {
                nominal_path: definition.path,
            });
        }

        choice_definitions
    }
}

/// Collect transitive synthetic-interface provenance for callable bodies that may not appear
/// in HIR link-fact reachability (const functions and generic templates).
fn collect_callable_body_provenance(
    context: &AstPhaseContext<'_>,
    lookups: &AstModuleLookups,
    paths: &crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    runtime_nodes: &[AstNode],
    generic_nodes: &[AstNode],
    const_nodes: &[AstNode],
    static_if_function_provenance: &FxHashMap<
        crate::compiler_frontend::ast::ast_nodes::AstFunctionIdentity,
        SyntheticInterfaceProvenance,
    >,
) -> Result<FxHashMap<PathId, SyntheticInterfaceProvenance>, InfrastructureFailure> {
    use crate::compiler_frontend::ast::ast_nodes::{AstFunctionIdentity, NodeKind};
    use crate::compiler_frontend::ast::expressions::expression_store::{
        ExpressionOperationView, ResolvedCallableTarget,
    };
    use crate::compiler_frontend::ast::templates::tir::{
        TirView, walk_tir_view_expression_payloads,
    };
    use crate::compiler_frontend::semantic_identity::OriginDeclarationId;

    let expressions = context.expression_builder.store();
    let const_values = &context.const_values;
    let templates = context.template_ir_store.borrow();

    let mut provenance_by_path: FxHashMap<PathId, SyntheticInterfaceProvenance> =
        FxHashMap::default();
    let mut call_edges: Vec<(PathId, PathId)> = Vec::new();

    for (identity, provenance) in static_if_function_provenance {
        if let AstFunctionIdentity::Authored(path) = identity {
            provenance_by_path
                .entry(*path)
                .or_default()
                .merge(provenance);
        }
    }

    let binding_environment = &lookups.binding_environment;
    let imported_provenance = |callee: PathId| -> Option<&SyntheticInterfaceProvenance> {
        let origin = lookups
            .receiver_methods
            .by_function_path
            .get(&callee)
            .and_then(|method| method.imported_origin.as_ref())
            .cloned()
            .map(OriginDeclarationId::Function)
            .or_else(|| {
                binding_environment
                    .imported_declarations_by_local_path
                    .get(&callee)
                    .cloned()
            })?;
        binding_environment
            .imported_declarations_by_origin
            .get(&origin)
            .map(|record| &record.synthetic_interface_provenance)
    };

    for nodes in [runtime_nodes, generic_nodes, const_nodes] {
        for node in nodes {
            let NodeKind::Function(path, _, body) = &node.kind else {
                continue;
            };
            let mut direct = provenance_by_path.remove(path).unwrap_or_default();
            let mut pending = Vec::new();
            for stmt in body {
                stmt.visit_expression_ids(&mut |expr| pending.push(expr));
            }
            let mut visited = FxHashSet::default();
            while let Some(expr_id) = pending.pop() {
                if !visited.insert(expr_id) {
                    continue;
                }
                let view = expressions.view(expr_id).map_err(|error| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        format!(
                            "Callable provenance walk could not read expression {expr_id:?}: {error:?}"
                        ),
                    )
                })?;
                if let Some(facts) = view.occurrence_facts()
                    && !facts.provenance.is_empty()
                {
                    direct.merge(&facts.provenance);
                }
                let mut merge_value = |value| {
                    if let Some(metadata) = const_values.metadata(value)
                        && !metadata.synthetic_interface_provenance.is_empty()
                    {
                        direct.merge(&metadata.synthetic_interface_provenance);
                    }
                };
                match view.operation() {
                    ExpressionOperationView::Constant(value) => merge_value(value),
                    ExpressionOperationView::Reference(path) => {
                        if let Some(value) = const_values.value_for_path(&path) {
                            merge_value(value);
                        }
                    }
                    ExpressionOperationView::PendingDefault(path) => {
                        if let Some(value) = lookups.published_field_default(path, paths) {
                            merge_value(value);
                        }
                    }
                    ExpressionOperationView::Copy(place) => {
                        if let Some(value) = const_values.value_for_path(&place.metadata().root) {
                            merge_value(value);
                        }
                    }
                    ExpressionOperationView::Call(call)
                    | ExpressionOperationView::MethodCall { call, .. } => {
                        if let ResolvedCallableTarget::Function(callee) = call.metadata().target {
                            call_edges.push((*path, callee));
                            if let Some(imported) = imported_provenance(callee)
                                && !imported.is_empty()
                            {
                                direct.merge(imported);
                            }
                        }
                    }
                    ExpressionOperationView::Closure(body) => call_edges.push((*path, body)),
                    ExpressionOperationView::Template(template) => {
                        let reference = template.tir_reference;
                        let tir_view = TirView::new(
                            &templates,
                            reference.root,
                            reference.phase,
                            reference.context,
                        )
                        .map_err(|error| {
                            InfrastructureFailure::internal(
                                CompilerStage::AstConstruction,
                                format!(
                                    "Callable provenance walk could not open TIR view for {:?}: {error:?}",
                                    reference.root
                                ),
                            )
                        })?;
                        walk_tir_view_expression_payloads(
                            &tir_view,
                            &context.expression_builder,
                            &mut |payload| {
                                pending.push(payload.id());
                                Ok(())
                            },
                        )?;
                    }
                    _ => {}
                }
                view.visit_children(|child| pending.push(child.id()));
            }
            if !direct.is_empty() {
                provenance_by_path.insert(*path, direct);
            }
        }
    }

    // Fixed-point propagation across local call edges (const -> const, generic -> helper, etc.).
    loop {
        let mut changed = false;
        for &(caller, callee) in &call_edges {
            let Some(callee_prov) = provenance_by_path.get(&callee).cloned() else {
                continue;
            };
            if callee_prov.is_empty() {
                continue;
            }
            let entry = provenance_by_path.entry(caller).or_default();
            if !callee_prov.is_subset_of(entry) {
                entry.merge(&callee_prov);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    Ok(provenance_by_path)
}
