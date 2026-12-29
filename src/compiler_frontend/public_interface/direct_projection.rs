//! Direct declaration projection: the builder, named input/result, and the per-binding
//! declaration-record projection.
//!
//! WHAT: owns [`PublicInterfaceDraftBuilder`] and the declaration-centric projection that
//! consumes the direct-export seed, the resolved public type-root table, the callable seed
//! table, the direct trait projection and the folded-value context into one
//! [`PublicDeclarationRecord`] per stable origin. Export bindings drive the deterministic
//! iteration. Each non-trait binding consumes exactly one resolved root and immediately
//! produces its final [`PublicDeclarationSemantics`]; a direct trait binding projects its
//! final [`PublicTraitSemantics`]. Receiver methods are grouped by receiver origin and
//! attached to their owning struct or choice record. Folded constant values are projected by
//! exact defining path during the owning declaration projection.
//!
//! WHY: the compiler design overview requires one aggregate producer boundary with a
//! declaration-centric shape. Building records in export-binding order checks that every root,
//! trait root and receiver method joins exactly one binding. Keeping the builder and folded-value context in
//! one module separates the join from the model vocabulary, type projection, receiver
//! projection, trait projection and local finalization.

use super::export_projection::{DirectExportSeed, DirectExportSeedParts};
use super::model::{
    PublicAliasSemantics, PublicConstantSemantics, PublicCustomSemantics, PublicDeclarationRecord,
    PublicDeclarationSemantics, PublicFieldTypeSlot, PublicInterfaceDraft,
    PublicReceiverMethodSemantics,
};
use super::receiver_projection::{
    CallableSeed, CallableSeedKind, CallableSeedLookup, ReceiverProjectionContext,
    build_callable_seed_table, project_receiver_method_signatures,
    receiver_method_semantics_from_seed,
};
use super::trait_projection::DirectTraitProjection;
use super::type_projection::{
    RootIndex, TransientGenericParameterOriginResolver, TransientNominalOriginResolver,
    project_alias_target, project_constant_type_identity, project_custom_type,
    project_defaults_provenance, project_free_function_semantics, project_signature_provenance,
};
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::generic_functions::GenericFunctionTemplate;
use crate::compiler_frontend::ast::{
    AstPublicInterfaceProjectionInput, ResolvedPublicTypeRootKind, ResolvedPublicTypeRootTable,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTypeIdentity, CanonicalTypeProjectionContext,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::folded_template::PublicTemplateSites;
use crate::compiler_frontend::folded_value::{
    FoldedValueGenericParameterResolver, FoldedValueProjectionContext, PublicFoldedValue,
    convert_const_value_to_folded_value_with_sites,
};
use crate::compiler_frontend::hir::functions::FunctionOriginSeed;
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::semantic_identity::{
    ExportBinding, OriginDeclarationId, OriginTypeCategory, OriginTypeId,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use rustc_hash::{FxHashMap, FxHashSet};

/// Typed pre-HIR result carrying the draft and its transient exact declaration-path metadata.
///
/// WHAT: keeps the stable public draft separate from the `PathId` values needed only to
/// seed the HIR stable-origin/local-`FunctionId` relationship and validate generic body joins.
/// The path side table is consumed before HIR lowering and never enters `PublicInterfaceDraft` or
/// `ModuleSemanticResult`.
/// WHY: the origin join must be established while exact AST declaration identity is available;
/// later stages must not reconstruct it from rendered names, paths or declaration order.
pub(crate) struct PublicInterfaceDraftBuildResult {
    pub(crate) draft: PublicInterfaceDraft,
    pub(crate) function_origin_seeds: Vec<FunctionOriginSeed>,
    pub(crate) callable_seeds: Vec<CallableSeed>,
}
#[derive(Debug)]
pub(crate) enum PublicInterfaceDraftBuildFailure {
    Infrastructure(InfrastructureFailure),
    Diagnostic(DiagnosticDraft),
}

impl From<InfrastructureFailure> for PublicInterfaceDraftBuildFailure {
    fn from(failure: InfrastructureFailure) -> Self {
        Self::Infrastructure(failure)
    }
}

impl From<DiagnosticDraft> for PublicInterfaceDraftBuildFailure {
    fn from(diagnostic: DiagnosticDraft) -> Self {
        Self::Diagnostic(diagnostic)
    }
}

// ===========================================================================
//  Builder
// ===========================================================================

/// Named inputs for [`PublicInterfaceDraftBuilder`].
///
/// WHAT: groups the pre-AST direct-export seed, the post-AST public-interface projection
/// input and the shared projection side tables into one construction value so the builder
/// does not take a long positional parameter list.
/// WHY: keeping the inputs named makes the construction boundary easier to audit than seven
/// positional arguments.
pub(in crate::compiler_frontend) struct PublicInterfaceDraftBuilderInput<'a> {
    pub export_seed: DirectExportSeed,
    pub public_interface_projection_input: AstPublicInterfaceProjectionInput,
    pub public_source_nominal_type_origins: &'a FxHashMap<PathId, OriginTypeId>,
    pub public_source_trait_origins:
        &'a FxHashMap<PathId, crate::compiler_frontend::semantic_identity::OriginTraitId>,
    pub type_environment: &'a TypeEnvironment,
    pub external_registry: &'a ExternalPackageRegistry,
    pub string_table: &'a StringTable,
    pub path_fork: &'a PathInternerFork,
    /// Validated generic callable templates retained by AST generic-template validation.
    /// Borrowed only while the transient type projection records the corresponding stable callable
    /// origin and aliases receiver-method local generic parameter IDs; no path or template
    /// enters the declaration-centric draft.
    pub generic_function_templates: &'a FxHashMap<PathId, GenericFunctionTemplate>,
    /// The module-local folded-value authority from AST finalization.
    pub const_values: &'a ConstValueStore,
    /// The module-local resource table that issued structural-string resource handles, when
    /// available. Public projection never flattens a structural value when this is absent.
    pub module_resources: Option<&'a ModuleResourceTable>,
}

/// Builds the one aggregate [`PublicInterfaceDraft`] from already-resolved pre-HIR facts.
///
/// WHAT: the sole construction path for the draft. It internalizes the callable seed table,
/// the canonical type projection, the direct trait projection and the per-binding
/// declaration-record projection as private builder steps. It consumes the pre-AST direct-export seed, the
/// consolidated AST public-interface projection input and the transient expanded public
/// source-nominal and source-trait origin indexes, while both the `TypeEnvironment` and
/// `ExternalPackageRegistry` are still available. The output is retained only on overall
/// semantic success.
pub(in crate::compiler_frontend) struct PublicInterfaceDraftBuilder<'a> {
    input: PublicInterfaceDraftBuilderInput<'a>,
}

impl<'a> PublicInterfaceDraftBuilder<'a> {
    /// Construct the builder from one named input value.
    ///
    /// Compiler-internal: the frontend orchestration constructs this once per module
    /// compilation, after AST construction succeeds and before HIR lowering consumes the AST.
    pub(crate) fn new(input: PublicInterfaceDraftBuilderInput<'a>) -> Self {
        Self { input }
    }

    /// Build the aggregate draft.
    ///
    /// WHAT: runs the projection steps in order, then projects one declaration record per
    /// stable origin in deterministic export-binding order:
    /// 1. build the callable seed table from the seed and the resolved root table,
    /// 2. build the canonical type projection context (transient nominal and generic
    ///    parameter origin resolvers) and project receiver-method signatures once,
    /// 3. build the direct trait projection state,
    /// 4. iterate the export bindings: each non-trait binding consumes exactly one resolved
    ///    root and immediately produces its final `PublicDeclarationSemantics`; a direct
    ///    trait binding projects its final `PublicTraitSemantics`. Receiver methods attach
    ///    once to their owning struct or choice record, and constant values fold by exact
    ///    defining path.
    ///
    /// Each step is total: invalid generic receiver ownership or alignment produces typed
    /// diagnostics. Missing, duplicate, unmatched or malformed projection facts remain
    /// `InfrastructureFailure` rather than a silent omission.
    /// The transient projection indexes and the seed are consumed before the draft boundary.
    pub(crate) fn build(
        self,
    ) -> Result<PublicInterfaceDraftBuildResult, PublicInterfaceDraftBuildFailure> {
        let PublicInterfaceDraftBuilderInput {
            export_seed,
            public_interface_projection_input,
            public_source_nominal_type_origins,
            public_source_trait_origins,
            type_environment,
            external_registry,
            string_table,
            path_fork,
            generic_function_templates,
            const_values,
            module_resources,
        } = self.input;

        let AstPublicInterfaceProjectionInput {
            root_table,
            trait_roots,
            callable_body_provenance,
        } = public_interface_projection_input;

        // One shared transient nominal origin resolver backs the type and folded-value
        // projections. Its expanded origin index also resolves references outside this facade's
        // declaration roots, including selected methods on a reached child.
        let nominal_resolver = TransientNominalOriginResolver::new(
            type_environment,
            public_source_nominal_type_origins,
            string_table,
            path_fork,
        );

        let local_origins = export_seed.local_origins();
        let mut root_index = RootIndex::new(&root_table.roots, local_origins)?;

        // Build the transient generic-parameter origin resolver from the resolved roots and
        // their local origins, then the canonical type projection context used by the
        // free-function, nominal, alias, constant-type and receiver-method projections.
        let mut type_generic_resolver = TransientGenericParameterOriginResolver::new();
        super::type_projection::register_generic_parameter_origins(
            &mut type_generic_resolver,
            &root_table,
            local_origins,
            generic_function_templates,
            &nominal_resolver,
            type_environment,
            string_table,
        )?;
        let type_projection_context = CanonicalTypeProjectionContext::new(
            &nominal_resolver,
            &type_generic_resolver,
            external_registry,
        );

        // Build the one transient callable seed table at the post-AST boundary where the
        // resolved root table, receiver entries, generic-template classification and stable
        // origins are all available.
        let callable_seeds = build_callable_seed_table(
            export_seed.export_bindings(),
            &root_index,
            local_origins,
            &root_table,
            generic_function_templates,
            CallableSeedLookup {
                strings: string_table,
                paths: path_fork,
                types: type_environment,
                public_nominals: public_source_nominal_type_origins,
            },
        )?;

        // Build the folded-value projection context from the same shared nominal resolver and
        // module-local resource table. Folded constants are concrete, so a generic parameter
        // reaching this projection remains an invariant violation.
        let folded_generic_resolver = FoldedValueGenericParameterResolver;
        let folded_projection_context = CanonicalTypeProjectionContext::new(
            &nominal_resolver,
            &folded_generic_resolver,
            external_registry,
        );
        let folded_value_projection_context = FoldedValueProjectionContext {
            type_environment,
            string_table,
            projection_context: &folded_projection_context,
            resources: module_resources,
            path_fork,
        };
        let folded_value_context = FoldedValueJoinContext {
            folded_value_projection_context: &folded_value_projection_context,
            const_values,
            path_fork,
        };
        let receiver_projection_context = ReceiverProjectionContext {
            type_environment,
            projection_context: &type_projection_context,
            string_table,
            folded_value_context: &folded_value_context,
            generic_function_templates,
            root_table: &root_table,
            public_source_trait_origins,
        };
        let receiver_method_signatures = project_receiver_method_signatures(
            &callable_seeds,
            &root_table.receiver_methods,
            &receiver_projection_context,
        )?;

        // Group receiver-method seeds by their stable receiver origin so each struct or choice
        // record attaches its methods exactly once. A duplicate method origin is rejected here.
        let mut receiver_seeds_by_receiver: FxHashMap<OriginTypeId, Vec<&CallableSeed>> =
            FxHashMap::default();
        let mut seen_method_origins: FxHashSet<
            crate::compiler_frontend::semantic_identity::OriginFunctionId,
        > = FxHashSet::default();
        for seed in &callable_seeds {
            let CallableSeedKind::ReceiverMethod {
                receiver_origin, ..
            } = &seed.kind
            else {
                continue;
            };
            if !seen_method_origins.insert(seed.origin.clone()) {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!(
                        "public-interface draft join: two callable seeds share method origin {:?}; a duplicate must not silently overwrite the first",
                        seed.origin
                    ),
                )
                .into());
            }
            receiver_seeds_by_receiver
                .entry(receiver_origin.clone())
                .or_default()
                .push(seed);
        }

        // Track consumption by store ID so each public constant joins one owned value row
        // exactly once. The store remains the sole folded-value owner.
        let mut consumed_const_values = FxHashSet::default();

        // The trait projection joins direct bindings and projects their contracts in the
        // same form as the unbound contracts needed by representation.
        let mut trait_projection =
            DirectTraitProjection::new(super::trait_projection::DirectTraitProjectionInput {
                trait_roots: &trait_roots,
                public_source_nominal_type_origins,
                public_source_trait_origins,
                type_environment,
                external_registry,
                string_table,
                path_fork,
            })?;
        let type_context = DeclarationTypeProjectionContext {
            type_projection_context: &type_projection_context,
            public_source_trait_origins,
            type_environment,
            string_table,
            path_fork,
            generic_function_templates,
            folded_value_context: &folded_value_context,
            callable_body_provenance: &callable_body_provenance,
        };
        let mut state = DeclarationRecordProjectionState {
            receiver_seeds_by_receiver: &mut receiver_seeds_by_receiver,
            receiver_method_signatures: &receiver_method_signatures,
            consumed_const_values: &mut consumed_const_values,
            trait_projection: &mut trait_projection,
            folded_value_context: &folded_value_context,
        };
        let declarations = project_declaration_records(
            export_seed.export_bindings(),
            &root_table,
            &mut root_index,
            &type_context,
            &mut state,
        )?;

        let function_origin_seeds = callable_seeds
            .iter()
            .filter(|seed| !seed.generic_template && seed.evaluation.has_runtime_body())
            .map(|seed| FunctionOriginSeed {
                path: seed.path,
                origin: seed.origin.clone(),
            })
            .collect();

        // Only stable origins and bindings cross into the draft.
        let DirectExportSeedParts {
            module_origin,
            export_bindings,
            export_diagnostic_provenance,
            binding_exports,
        } = export_seed.into_parts();

        Ok(PublicInterfaceDraftBuildResult {
            draft: PublicInterfaceDraft {
                module_origin,
                export_bindings,
                export_diagnostic_provenance,
                binding_exports,
                declarations,
            },
            function_origin_seeds,
            callable_seeds,
        })
    }
}
/// Context for joining module-store folded values into public declaration records.
///
/// WHAT: bundles the shared public folded-value conversion context with the module value store,
/// keeping resource-table lookup and canonical projection together at the declaration boundary.
/// WHY: the converter must read structural strings through the table that issued their local
/// handles and emit portable stable origins, never flattening them to text.
pub(super) struct FoldedValueJoinContext<'a> {
    pub(super) folded_value_projection_context: &'a FoldedValueProjectionContext<'a>,
    pub(super) const_values: &'a ConstValueStore,
    pub(super) path_fork: &'a PathInternerFork,
}

// ===========================================================================
//  Per-binding declaration-record projection
// ===========================================================================

/// Read-only shared type-projection inputs for per-binding declaration-record projection.
///
/// WHAT: bundles the canonical type projection context, the public source-trait origin index,
/// the type environment and related inputs shared by per-binding projection helpers.
struct DeclarationTypeProjectionContext<'a> {
    type_projection_context: &'a CanonicalTypeProjectionContext<'a>,
    public_source_trait_origins:
        &'a FxHashMap<PathId, crate::compiler_frontend::semantic_identity::OriginTraitId>,
    type_environment: &'a TypeEnvironment,
    string_table: &'a StringTable,
    path_fork: &'a PathInternerFork,
    generic_function_templates: &'a FxHashMap<PathId, GenericFunctionTemplate>,
    folded_value_context: &'a FoldedValueJoinContext<'a>,
    callable_body_provenance: &'a FxHashMap<PathId, SyntheticInterfaceProvenance>,
}

/// Mutable per-binding join state consumed while projecting declaration records.
///
/// WHAT: bundles the receiver-method seed index and signatures, the module-constant value IDs
/// index, the trait projection and the folded-value context so the per-binding projection
/// uses one named state value for these related inputs. The
/// `'a` lifetime is the shared data lifetime for borrowed callable seeds, declarations and the
/// trait projection internals; the second lifetime covers the state’s borrowed inputs.
struct DeclarationRecordProjectionState<'a, 'b> {
    receiver_seeds_by_receiver: &'b mut FxHashMap<OriginTypeId, Vec<&'a CallableSeed>>,
    receiver_method_signatures:
        &'b FxHashMap<usize, super::type_projection::ProjectedReceiverMethodSignature>,
    consumed_const_values: &'b mut FxHashSet<PathId>,
    trait_projection: &'b mut DirectTraitProjection<'a>,
    folded_value_context: &'b FoldedValueJoinContext<'a>,
}

/// Project one [`PublicDeclarationRecord`] per stable origin in deterministic export-binding
/// order.
///
/// WHAT: iterates the export bindings in their deterministic order. For each unique origin the
/// matching resolved root is consumed (non-trait bindings) and its semantic facts are projected
/// directly into a [`PublicDeclarationRecord`]. When multiple bindings name the same origin, one
/// record is produced at the first binding's deterministic position and every binding is
/// preserved separately in the draft. Receiver methods are grouped by receiver origin and
/// attached to their owning struct or choice record. Direct trait bindings project their final
/// [`PublicTraitSemantics`]. A declaration category mismatch against the resolved root is
/// rejected rather than silently dropped. Leftover roots, trait roots and receiver methods are
/// unmatched facts that must not leak: this function reports them after the loop.
///
/// WHY: the resolved roots, callable seeds and trait projection already validate binding
/// joins, so the inputs are consistent. This projection reshapes them into the
/// declaration-centric model the draft owns, producing final records directly in export-binding
/// order rather than first assembling complete aggregate category vectors and rejoining them.
fn project_declaration_records<'a>(
    export_bindings: &'a [ExportBinding],
    root_table: &'a ResolvedPublicTypeRootTable,
    root_index: &mut RootIndex<'_>,
    type_context: &DeclarationTypeProjectionContext<'_>,
    state: &mut DeclarationRecordProjectionState<'a, '_>,
) -> Result<Vec<PublicDeclarationRecord>, PublicInterfaceDraftBuildFailure> {
    let mut declarations = Vec::new();
    let mut seen_origins: FxHashSet<OriginDeclarationId> = FxHashSet::default();

    for binding in export_bindings {
        // A completed provider supplies its record at closure. A flattened
        // child supplies resolved source roots instead, including trait roots.
        if !root_index.projects_binding(binding)
            && !matches!(binding.origin(), OriginDeclarationId::Trait(origin) if state.trait_projection.has_root(origin))
        {
            continue;
        }

        // One declaration record per unique origin. A second binding for the same origin is
        // preserved in the export-bindings list but does not produce a second record.
        if !seen_origins.insert(binding.origin().clone()) {
            continue;
        }

        match binding.origin() {
            OriginDeclarationId::Function(function_origin) => {
                let root = root_index.take_for_binding(binding)?;
                let ResolvedPublicTypeRootKind::Function {
                    signature,
                    generic_parameter_list_id,
                    evaluation,
                } = &root.kind
                else {
                    return Err(super::type_projection::origin_category_mismatch_error(
                        "function", binding,
                    )
                    .into());
                };
                let mut provenance = project_signature_provenance(
                    signature,
                    type_context.folded_value_context.const_values,
                )?;
                if (!evaluation.has_runtime_body() || generic_parameter_list_id.is_some())
                    && let Some(body_provenance) =
                        type_context.callable_body_provenance.get(&root.path)
                {
                    provenance.merge(body_provenance);
                }
                let semantics = project_free_function_semantics(
                    function_origin.clone(),
                    *generic_parameter_list_id,
                    signature,
                    *evaluation,
                    root_table.declared_constraints_for(&root.path),
                    type_context.type_environment,
                    type_context.type_projection_context,
                    &root_table.trait_source_facts,
                    type_context.public_source_trait_origins,
                    type_context.string_table,
                    type_context.folded_value_context,
                    type_context.generic_function_templates.get(&root.path),
                )?;
                declarations.push(PublicDeclarationRecord {
                    origin: binding.origin().clone(),
                    synthetic_interface_provenance: provenance,
                    semantics: PublicDeclarationSemantics::Function(semantics),
                });
            }
            OriginDeclarationId::Type(type_origin) => match type_origin.category() {
                OriginTypeCategory::Custom => {
                    let root = root_index.take_for_binding(binding)?;
                    let ResolvedPublicTypeRootKind::Custom { type_id } = &root.kind else {
                        return Err(super::type_projection::origin_category_mismatch_error(
                            "custom", binding,
                        )
                        .into());
                    };
                    declarations.push(project_custom_declaration(
                        type_origin.clone(),
                        root.path,
                        *type_id,
                        root_table,
                        type_context,
                        state,
                    )?);
                }
                OriginTypeCategory::TransparentAlias => {
                    let root = root_index.take_for_binding(binding)?;
                    let ResolvedPublicTypeRootKind::TransparentAlias { target_type_id } =
                        &root.kind
                    else {
                        return Err(super::type_projection::origin_category_mismatch_error(
                            "alias", binding,
                        )
                        .into());
                    };
                    let target_type_identity = project_alias_target(
                        *target_type_id,
                        type_context.type_environment,
                        type_context.type_projection_context,
                    )?;
                    declarations.push(PublicDeclarationRecord {
                        origin: binding.origin().clone(),
                        synthetic_interface_provenance: SyntheticInterfaceProvenance::empty(),
                        semantics: PublicDeclarationSemantics::TransparentAlias(
                            PublicAliasSemantics {
                                target_type_identity,
                            },
                        ),
                    });
                }
            },
            OriginDeclarationId::Constant(_) => {
                let root = root_index.take_for_binding(binding)?;
                let ResolvedPublicTypeRootKind::Constant { type_id } = &root.kind else {
                    return Err(super::type_projection::origin_category_mismatch_error(
                        "constant", binding,
                    )
                    .into());
                };
                let type_identity = project_constant_type_identity(
                    *type_id,
                    type_context.type_environment,
                    type_context.type_projection_context,
                )?;
                let (folded_value, synthetic_interface_provenance, template_sites, sites) =
                    fold_constant_value(
                        root.path,
                        state.consumed_const_values,
                        state.folded_value_context,
                    )?;
                declarations.push(PublicDeclarationRecord {
                    origin: binding.origin().clone(),
                    synthetic_interface_provenance,
                    semantics: PublicDeclarationSemantics::Constant(PublicConstantSemantics {
                        type_identity,
                        folded_value,
                        template_sites,
                        sites,
                    }),
                });
            }
            OriginDeclarationId::Trait(_) => {
                let semantics = state.trait_projection.project_binding(binding)?;
                declarations.push(PublicDeclarationRecord {
                    origin: binding.origin().clone(),
                    synthetic_interface_provenance: SyntheticInterfaceProvenance::empty(),
                    semantics: PublicDeclarationSemantics::Trait(semantics),
                });
            }
        }
    }

    project_stored_custom_types(
        root_table,
        type_context,
        state,
        &mut seen_origins,
        &mut declarations,
    )?;
    for root in &root_table.representation_traits {
        let origin = state.trait_projection.representation_origin(root)?;
        if seen_origins.insert(origin.clone()) {
            let semantics = state.trait_projection.project_requirements(root)?;
            declarations.push(PublicDeclarationRecord {
                origin,
                synthetic_interface_provenance: SyntheticInterfaceProvenance::empty(),
                semantics: PublicDeclarationSemantics::Trait(semantics),
            });
        }
    }
    project_literal_types(type_context, &mut seen_origins, &mut declarations)?;

    // Every non-trait root must have joined a binding. A root left in the index is stale
    // or extra: it has no matching export binding, so it would otherwise leak into no record.
    let leftover_roots = root_index.remaining_origins();
    if !leftover_roots.is_empty() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "public-interface draft join: public type roots {leftover_roots:?} have no matching export binding"
            ),
        )
        .into());
    }
    // Every direct trait root must have joined a binding.
    let leftover_traits = state.trait_projection.remaining_origins();
    if !leftover_traits.is_empty() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "public-interface draft join: trait roots {leftover_traits:?} have no matching trait export binding"
            ),
        )
        .into());
    }
    // Every receiver method must have attached to its owning nominal record.
    let leftover_receiver_methods: usize = state
        .receiver_seeds_by_receiver
        .values()
        .map(Vec::len)
        .sum();
    if leftover_receiver_methods > 0 {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "public-interface draft join: {} receiver method(s) have no matching struct or choice export binding",
                leftover_receiver_methods
            ),
        )
        .into());
    }
    Ok(declarations)
}

/// A binding and a representation dependency share the same declaration shape and defaults.
/// Active sibling publications supply their own records before closure. A flattened child
/// without a draft contributes a storage record here under its already resolved origin.
fn project_stored_custom_types(
    root_table: &ResolvedPublicTypeRootTable,
    context: &DeclarationTypeProjectionContext<'_>,
    state: &mut DeclarationRecordProjectionState<'_, '_>,
    seen: &mut FxHashSet<OriginDeclarationId>,
    declarations: &mut Vec<PublicDeclarationRecord>,
) -> Result<(), PublicInterfaceDraftBuildFailure> {
    let types = context.type_environment;
    let nominal_origins = context.type_projection_context.nominal_origins();
    for &(path, type_id) in &root_table.stored_definitions {
        let nominal_id = types.nominal_id_for_path(&path).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Representation dependency has no resolved nominal.",
            )
        })?;
        let origin = nominal_origins.resolve_nominal_origin(nominal_id)?;
        if seen.insert(OriginDeclarationId::Type(origin.clone())) {
            declarations.push(project_custom_declaration(
                origin, path, type_id, root_table, context, state,
            )?);
        }
    }

    Ok(())
}

fn project_custom_declaration(
    origin: OriginTypeId,
    path: PathId,
    type_id: TypeId,
    root_table: &ResolvedPublicTypeRootTable,
    context: &DeclarationTypeProjectionContext<'_>,
    state: &mut DeclarationRecordProjectionState<'_, '_>,
) -> Result<PublicDeclarationRecord, PublicInterfaceDraftBuildFailure> {
    let (receiver_methods, receiver_provenance) = receiver_methods_for_origin(
        &origin,
        state.receiver_seeds_by_receiver,
        state.receiver_method_signatures,
        context.callable_body_provenance,
    )?;
    let fields = root_table.fields_for(&path);
    let variants = root_table.variants_for(&path);
    let defaults = fields
        .iter()
        .chain(variants.iter().flat_map(|variant| variant.fields()))
        .map(|field| field.value.default());
    let mut synthetic_interface_provenance =
        project_defaults_provenance(defaults, context.folded_value_context.const_values)?;
    synthetic_interface_provenance.merge(&receiver_provenance);
    let custom = project_custom_type(
        &origin,
        type_id,
        fields,
        variants,
        context.type_environment,
        context.type_projection_context,
        root_table,
        context.public_source_trait_origins,
        context.string_table,
        context.folded_value_context,
        receiver_methods,
    )?;
    Ok(PublicDeclarationRecord {
        origin: OriginDeclarationId::Type(origin),
        synthetic_interface_provenance,
        semantics: PublicDeclarationSemantics::Custom(custom),
    })
}

/// Take the receiver-method seeds for one nominal origin and project each into a
/// [`super::model::PublicReceiverMethodSemantics`] attached to that record.
///
/// The returned provenance is the aggregate of every receiver parameter default. It is kept on
/// the declaration record rather than on the folded-value payload or method semantic leaf.
fn receiver_methods_for_origin(
    type_origin: &OriginTypeId,
    receiver_seeds_by_receiver: &mut FxHashMap<OriginTypeId, Vec<&CallableSeed>>,
    receiver_method_signatures: &FxHashMap<
        usize,
        super::type_projection::ProjectedReceiverMethodSignature,
    >,
    callable_body_provenance: &FxHashMap<PathId, SyntheticInterfaceProvenance>,
) -> Result<
    (
        Vec<PublicReceiverMethodSemantics>,
        SyntheticInterfaceProvenance,
    ),
    InfrastructureFailure,
> {
    let seeds = receiver_seeds_by_receiver
        .remove(type_origin)
        .unwrap_or_default();
    let mut provenance = SyntheticInterfaceProvenance::empty();
    let mut methods = Vec::with_capacity(seeds.len());

    for seed in seeds {
        let method_index = match &seed.kind {
            CallableSeedKind::ReceiverMethod { method_index, .. } => *method_index,
            CallableSeedKind::FreeFunction => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!(
                        "public-interface draft join: free-function callable seed {:?} was indexed \
                     under receiver origin {:?}",
                        seed.origin, type_origin
                    ),
                ));
            }
        };
        let signature = receiver_method_signatures
            .get(&method_index)
            .ok_or_else(|| {
                InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                    "public-interface draft join: receiver-method seed with method_index {} has no \
                 projected signature",
                    method_index
                ))
            })?;
        provenance.merge(&signature.default_provenance);
        if (!seed.evaluation.has_runtime_body() || seed.generic_template)
            && let Some(body_provenance) = callable_body_provenance.get(&seed.path)
        {
            provenance.merge(body_provenance);
        }
        methods.push(receiver_method_semantics_from_seed(
            seed,
            receiver_method_signatures,
        )?);
    }

    Ok((methods, provenance))
}

/// A folded literal has a canonical site but no authored field defaults or export binding.
/// Use projected types and folded values, including default graphs and empty containers, to
/// preserve its definition independently of source-named and inline declarations.
fn project_literal_types(
    context: &DeclarationTypeProjectionContext<'_>,
    seen: &mut FxHashSet<OriginDeclarationId>,
    declarations: &mut Vec<PublicDeclarationRecord>,
) -> Result<(), InfrastructureFailure> {
    let mut pending = Vec::new();
    let mut enqueue = |identity: &CanonicalTypeIdentity, pending: &mut Vec<OriginTypeId>| {
        if let CanonicalTypeIdentity::SourceNominal(origin) = identity
            && origin.const_site().is_some()
            && seen.insert(OriginDeclarationId::Type(origin.clone()))
        {
            pending.push(origin.clone());
        }
    };
    for declaration in declarations.iter() {
        super::interface_validation::visit_declaration_type_identities(
            declaration,
            &mut |identity| enqueue(identity, &mut pending),
        );
    }
    let types = context.type_environment;
    while let Some(origin) = pending.pop() {
        let members = types
            .type_id_for_canonical_identity(&CanonicalTypeIdentity::SourceNominal(origin.clone()))
            .and_then(|ty| types.fields_for(ty))
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "public literal has no registered field definitions",
                )
            })?;
        let mut fields = Vec::with_capacity(members.len());
        for member in members {
            let component = context.path_fork.component(member.name).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "public literal field has no name",
                )
            })?;
            let type_identity = project_constant_type_identity(
                member.type_id,
                types,
                context.type_projection_context,
            )?;
            type_identity.visit(&mut |identity| enqueue(identity, &mut pending));
            fields.push(PublicFieldTypeSlot {
                private: types.is_private_field(member.name),
                default_sites: Default::default(),
                binding_span: member.span.or_else(|| {
                    types
                        .imported_field_site(member.name)
                        .map(|(span, _)| *span)
                }),
                name: context.string_table.resolve(component).to_owned(),
                type_identity,
                folded_default: None,
            });
        }
        declarations.push(PublicDeclarationRecord {
            origin: OriginDeclarationId::Type(origin),
            synthetic_interface_provenance: SyntheticInterfaceProvenance::empty(),
            semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
                generic_parameters: Vec::new(),
                fields,
                variants: Vec::new(),
                receiver_methods: Vec::new(),
                unselected_method_sites: Box::new([]),
            }),
        });
    }
    Ok(())
}

/// Fold one public constant root's value by exact defining path and collect its value provenance.
///
/// WHAT: looks up the root's defining `PathId` in the module-local store, marks that defining
/// path consumed, and converts it through the shared store visitor. The conversion returns the
/// canonical union of the root metadata and every nested folded value node, while the public
/// folded payload remains unchanged.
///
/// Consumption is keyed by defining path, not stored value ID: two distinct exported constants
/// may alias one immutable store value, and each must still publish its own declaration record.
fn fold_constant_value(
    defining_path: PathId,
    consumed_const_values: &mut FxHashSet<PathId>,
    context: &FoldedValueJoinContext,
) -> Result<
    (
        PublicFoldedValue,
        SyntheticInterfaceProvenance,
        Vec<PublicTemplateSites>,
        crate::compiler_frontend::folded_value::FoldedSites,
    ),
    InfrastructureFailure,
> {
    let Some(value_id) = context.const_values.value_for_path(&defining_path) else {
        let mut scratch = Vec::new();
        let defining_path = context.path_fork.render_portable(
            defining_path,
            context.folded_value_projection_context.string_table,
            &mut scratch,
        );
        let mut available_paths = context
            .const_values
            .module_constant_paths()
            .map(|path| {
                context.path_fork.render_portable(
                    *path,
                    context.folded_value_projection_context.string_table,
                    &mut scratch,
                )
            })
            .collect::<Vec<_>>();
        available_paths.sort();
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "public-interface draft join: constant export binding {defining_path:?} has no \
             matching finalized module constant declaration; available defining paths are \
             {available_paths:?} and the folded value cannot be projected without the \
             donor-local AST expression"
            ),
        ));
    };

    if !consumed_const_values.insert(defining_path) {
        let mut scratch = Vec::new();
        let defining_path = context.path_fork.render_portable(
            defining_path,
            context.folded_value_projection_context.string_table,
            &mut scratch,
        );
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "public-interface draft join: constant export binding {defining_path:?} folded more than once"
            ),
        ));
    }

    convert_const_value_to_folded_value_with_sites(
        context.const_values,
        value_id,
        context.folded_value_projection_context,
    )
}
