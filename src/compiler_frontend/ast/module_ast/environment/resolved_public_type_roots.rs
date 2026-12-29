//! Transient AST-owned resolved public type-root table.
//!
//! Retains each facade's resolved declaration roots and selected methods, plus the complete
//! representation dependencies behind their types. Representation dependency collection is
//! independent of source-accessible path validation.
//! WHY: canonical type projection needs resolved roots available immediately before HIR
//! lowering without reconstructing public semantics from HIR or source. This is transient
//! donor-local AST data consumed before HIR; it never enters `ModuleSemanticResult`,
//! `Module`, or a cross-module interface.

use super::resolved_public_trait_roots::ResolvedPublicTraitRoot;
use crate::compiler_frontend::ast::ast_nodes::{ChoiceVariant, Declaration};
use crate::compiler_frontend::ast::const_values::store::{
    ConstValueId, ConstValuePayload, ConstValueStore, try_visit_payload_children,
};
use crate::compiler_frontend::ast::generic_functions::GenericFunctionTemplate;
use crate::compiler_frontend::ast::module_ast::environment::TopLevelDeclarationTable;
use crate::compiler_frontend::ast::module_ast::scope_context::ReceiverMethodCatalog;
use crate::compiler_frontend::ast::receiver_methods::ReceiverMethodEntry;
use crate::compiler_frontend::ast::statements::functions::{FunctionParameter, FunctionSignature};
use crate::compiler_frontend::ast::type_resolution::{
    ResolvedFunctionSignature, ResolvedTypeAlias,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTraitIdentity, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{GenericParameterListId, TypeId};
use crate::compiler_frontend::datatypes::{
    CallableEvaluation, FunctionReturnContract, ReceiverKey,
};
use crate::compiler_frontend::execution_constraints::ConstraintSet;
use crate::compiler_frontend::folded_template::TemplateDependency;
use crate::compiler_frontend::headers::parse_file_headers::{Header, HeaderKind};
use crate::compiler_frontend::semantic_identity::OriginTraitId;
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::traits::definitions::{
    ResolvedTraitDefinition, ResolvedTraitRequirement, TraitRequirementKind, TraitVisibility,
};
use crate::compiler_frontend::traits::environment::{CoreTraitKind, TraitEnvironment};
use crate::compiler_frontend::traits::ids::TraitId;
use std::rc::Rc;

use rustc_hash::{FxHashMap, FxHashSet};

/// The resolved category and identity of one directly-defined active-root public type root.
///
/// WHAT: one root admitted by the active-root public declaration-kind gate, carrying the
/// resolved `TypeId` facts already produced by AST environment construction.
/// WHY: keeps the table value-shaped and deterministic so later projection reads named
/// roots and their resolved identities without re-scanning headers or HIR.
/// Consumed by the defined public type-surface projection immediately before HIR lowering.
#[derive(Clone, Debug)]
pub(crate) enum ResolvedPublicTypeRootKind {
    /// Public free function with resolved parameter and return `TypeId`s.
    ///
    /// WHAT: carries the full resolved signature so parameter and return `TypeId`s, including
    /// generic-parameter `TypeId`s, remain intact for later projection. Receiver methods are
    /// not free roots; they are selected in a separate pass into `receiver_methods`.
    Function {
        signature: FunctionSignature,
        generic_parameter_list_id: Option<GenericParameterListId>,
        /// Whether every call is required compile-time evaluation.
        evaluation: CallableEvaluation,
    },

    /// All reachable field defaults are shared by path in the containing root table.
    Custom { type_id: TypeId },

    /// Public transparent type alias with its completed target `TypeId`.
    ///
    /// WHAT: consumes the required target identity already produced by AST alias resolution.
    /// WHY: public projection must not resolve an alias target again or manufacture identity for
    /// the transparent alias itself.
    TransparentAlias { target_type_id: TypeId },
    /// Public compile-time constant with its resolved `TypeId`.
    Constant { type_id: TypeId },
}

/// One named directly-defined active-root public type root.
/// Consumed by the defined public type-surface projection immediately before HIR lowering.
#[derive(Clone, Debug)]
pub(crate) struct ResolvedPublicTypeRoot {
    pub(crate) path: PathId,
    pub(crate) kind: ResolvedPublicTypeRootKind,
}

/// Resolved source fact for one trait, retained transiently for bound projection.
///
/// WHAT: carries either the trait's source canonical declaration path, the provider origin of
/// an imported source trait, or its compiler-owned core classifier. It never carries the
/// `TraitEnvironment`, requirement bodies, evidence or a `TraitId` registry handle.
/// WHY: generic-bound projection needs to resolve each bound `TraitId` to a stable canonical
/// trait identity. An imported trait's canonical path is synthesised in this module and never
/// appears in the header-derived public origin index, so the fact carries its origin instead.
/// Retaining only these facts keeps the transient table minimal and consumed with the rest of
/// [`ResolvedPublicTypeRootTable`] before HIR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ResolvedTraitSourceFact {
    /// A compiler-owned core trait identified by its canonical kind.
    Core(CoreTraitKind),
    /// A source-defined trait identified by its canonical declaration path.
    Source(PathId),
    /// A source trait imported from a provider, identified by the provider's stable origin.
    Imported(OriginTraitId),
}

impl ResolvedTraitSourceFact {
    /// Classify one trait id as the source fact that public-interface projection consumes.
    ///
    /// WHAT: a core trait maps to `Core(kind)`; a trait that already carries a `Source` identity
    /// maps to `Imported(origin)`; every other trait maps to `Source(canonical_path)`, which
    /// projection resolves through the public source-trait origin index. A `TraitId` with no
    /// resolved definition is an `InfrastructureFailure`.
    /// WHY: this is the one classifier for both generic-bound projection and evidence projection.
    /// Both run on the environment that exists before public-interface freezing, where only an
    /// imported trait carries a `Source` identity. Freezing registers local identities on a fork
    /// that the draft never reads, so a local trait is decided by the origin index, while an
    /// imported trait is never judged by its synthesised consumer-local path.
    pub(crate) fn classify(
        trait_id: TraitId,
        trait_environment: &TraitEnvironment,
    ) -> Result<Self, InfrastructureFailure> {
        if let Some(kind) = trait_environment.core_trait_kind(trait_id) {
            return Ok(Self::Core(kind));
        }

        if let Some(CanonicalTraitIdentity::Source(origin)) =
            trait_environment.canonical_identity_for_id(trait_id)
        {
            return Ok(Self::Imported(origin.clone()));
        }

        let Some(definition) = trait_environment.get(trait_id) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "trait source classification: TraitId({}) has no resolved trait definition and is not a core trait; a missing definition is an internal invariant violation",
                    trait_id.0
                ),
            ));
        };

        Ok(Self::Source(definition.canonical_path))
    }
}

/// Transient AST-owned table of resolved public type roots for the module.
///
/// WHAT: `roots` holds the named declaration roots in deterministic sorted-header order;
/// `receiver_methods` holds only the selected methods of published receivers,
/// including reached facades whose records must be projected here.
/// `trait_source_facts` resolves generic bounds on callable and nominal records without the
/// `TraitEnvironment`, including nominal definitions retained only for their representation.
/// WHY: the semantic orchestration consumes this immediately before HIR lowering.
/// Direct trait exports are built separately in [`super::resolved_public_trait_roots`].
/// Donor-local `TypeId`s and `TraitId`s must not cross the module result boundary.
/// `declared_constraints` holds a row only for a retained callable whose own head states a
/// guarantee, so an ordinary module allocates none.
#[derive(Clone, Default)]
pub(crate) struct ResolvedPublicTypeRootTable {
    pub(crate) resolved_struct_fields_by_path: Rc<FxHashMap<PathId, Vec<Declaration>>>,
    pub(crate) choice_variant_shells_by_path: Rc<FxHashMap<PathId, Vec<ChoiceVariant>>>,
    pub(crate) roots: Vec<ResolvedPublicTypeRoot>,
    /// Named owners supply the origin and inherited slots even when only an inline child
    /// is stored. Only the definitions actually reached through storage need shape records.
    pub(crate) representation_nominals: Vec<(PathId, TypeId, SourceId)>,
    pub(crate) stored_definitions: Vec<(PathId, TypeId)>,
    /// Public trait contracts reached through generic limits, with no binding on this facade.
    pub(crate) representation_traits: Vec<ResolvedPublicTraitRoot>,
    pub(crate) receiver_methods: Vec<ReceiverMethodEntry>,
    /// Exact-name diagnostic sites only. Never a signature or a callable seed.
    pub(crate) unselected_method_sites: FxHashMap<PathId, Vec<(StringId, SourceSpan)>>,
    pub(crate) declared_constraints: FxHashMap<PathId, ConstraintSet>,
    pub(crate) trait_source_facts: FxHashMap<TraitId, ResolvedTraitSourceFact>,
}

impl ResolvedPublicTypeRootTable {
    /// The guarantees one retained callable's own head states.
    pub(crate) fn declared_constraints_for(&self, path: &PathId) -> ConstraintSet {
        self.declared_constraints
            .get(path)
            .copied()
            .unwrap_or_default()
    }

    pub(crate) fn fields_for(&self, path: &PathId) -> &[Declaration] {
        self.resolved_struct_fields_by_path
            .get(path)
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn variants_for(&self, path: &PathId) -> &[ChoiceVariant] {
        self.choice_variant_shells_by_path
            .get(path)
            .map_or(&[], Vec::as_slice)
    }
}

/// Inputs required to build the resolved public type-root table.
///
/// WHAT: groups the resolved signature, nominal identity, alias, constant and receiver
/// side tables used while building the root table, plus the set of re-exported declaration
/// paths targeted by public export entries from the root's public export surface.
/// WHY: building the table sits at the join of completed AST environment facts; keeping the
/// inputs named makes that boundary easier to audit than a long positional list.
pub(crate) struct BuildResolvedPublicTypeRootsInput<'a> {
    pub sorted_headers: &'a [Header],
    pub resolved_struct_fields_by_path: &'a Rc<FxHashMap<PathId, Vec<Declaration>>>,
    pub choice_variant_shells_by_path: &'a Rc<FxHashMap<PathId, Vec<ChoiceVariant>>>,
    pub resolved_function_signatures_by_path: &'a FxHashMap<PathId, ResolvedFunctionSignature>,
    pub nominal_type_ids_by_path: &'a FxHashMap<PathId, TypeId>,
    pub resolved_type_aliases_by_path: &'a FxHashMap<PathId, ResolvedTypeAlias>,
    pub declaration_table: &'a TopLevelDeclarationTable,
    pub generic_function_templates_by_path: &'a FxHashMap<PathId, GenericFunctionTemplate>,
    pub receiver_methods: &'a ReceiverMethodCatalog,
    pub trait_environment: &'a TraitEnvironment,
    pub type_environment: &'a TypeEnvironment,
    pub const_values: &'a ConstValueStore,
    pub trait_roots: &'a [ResolvedPublicTraitRoot],
    pub trait_reexported_at_owner: &'a dyn Fn(&ResolvedTraitDefinition) -> bool,
    pub path_fork: &'a PathInternerFork,
    pub string_table: &'a StringTable,
    /// Source declaration paths re-exported through the root's public export surface from private
    /// files in the same module.
    pub reexport_target_paths: &'a FxHashSet<PathId>,
    pub selected_receiver_methods: &'a FxHashMap<PathId, SourceSpan>,
    pub reached_methods: &'a FxHashSet<PathId>,
    /// The selected root surface whose directly-authored public declarations belong to this table.
    pub active_root_file_id: SourceId,
}

/// Build the resolved public type-root table from completed AST environment facts.
///
/// WHAT: collect ordinary public roots, then join the facade's resolved selections to the
/// catalog and their authored guarantees. The selected method entries keep declaration order
/// regardless of list order. No selection is implied by publishing a type.
pub(crate) fn build_resolved_public_type_roots(
    input: BuildResolvedPublicTypeRootsInput<'_>,
) -> Result<ResolvedPublicTypeRootTable, InfrastructureFailure> {
    let BuildResolvedPublicTypeRootsInput {
        sorted_headers,
        resolved_struct_fields_by_path,
        choice_variant_shells_by_path,
        resolved_function_signatures_by_path,
        nominal_type_ids_by_path,
        resolved_type_aliases_by_path,
        declaration_table,
        generic_function_templates_by_path,
        receiver_methods,
        trait_environment,
        type_environment,
        const_values,
        trait_roots,
        trait_reexported_at_owner,
        path_fork,
        string_table,
        reexport_target_paths,
        selected_receiver_methods,
        reached_methods,
        active_root_file_id,
    } = input;

    let mut roots = Vec::new();
    let mut declared_constraints = FxHashMap::default();
    // Collect public nominal paths before joining methods, independent of declaration order.
    let mut public_nominal_paths: FxHashSet<PathId> = FxHashSet::default();

    // Pass 1: collect declaration roots and the complete public nominal path set.
    for header in sorted_headers {
        if !is_active_root_public_declaration(header)
            || header.tokens.source() != active_root_file_id
        {
            continue;
        }

        let path = &header.declaration_path;

        match &header.kind {
            HeaderKind::Function { .. } => {
                let Some(resolved) = resolved_function_signatures_by_path.get(path) else {
                    return Err(missing_public_root_fact(
                        "active-root function signature",
                        path,
                        string_table,
                    ));
                };

                // Receiver methods are not free export bindings. They are selected in the
                // separate method pass by receiver ownership, not here.
                if resolved.receiver.is_some() {
                    continue;
                }
                retain_declared_constraints(&mut declared_constraints, header);

                let generic_parameter_list_id = generic_function_templates_by_path
                    .get(path)
                    .map(|template| template.generic_parameter_list_id);

                roots.push(ResolvedPublicTypeRoot {
                    path: path.to_owned(),
                    kind: ResolvedPublicTypeRootKind::Function {
                        signature: resolved.signature.clone(),
                        generic_parameter_list_id,
                        evaluation: resolved.evaluation,
                    },
                });
            }

            HeaderKind::Custom { .. } => {
                let Some(&type_id) = nominal_type_ids_by_path.get(path) else {
                    return Err(missing_public_root_fact(
                        "active-root nominal type handle",
                        path,
                        string_table,
                    ));
                };
                if !resolved_struct_fields_by_path.contains_key(path) {
                    return Err(missing_public_root_fact(
                        "struct field declarations",
                        path,
                        string_table,
                    ));
                }
                public_nominal_paths.insert(path.to_owned());
                roots.push(ResolvedPublicTypeRoot {
                    path: path.to_owned(),
                    kind: ResolvedPublicTypeRootKind::Custom { type_id },
                });
            }

            HeaderKind::TypeAlias { .. } => {
                let Some(alias) = resolved_type_aliases_by_path.get(path) else {
                    return Err(missing_public_root_fact(
                        "active-root transparent alias",
                        path,
                        string_table,
                    ));
                };
                roots.push(ResolvedPublicTypeRoot {
                    path: path.to_owned(),
                    kind: ResolvedPublicTypeRootKind::TransparentAlias {
                        target_type_id: alias.target_type_id,
                    },
                });
            }

            HeaderKind::Constant { .. } => {
                let Some(declaration) = declaration_table.get_by_path(path) else {
                    return Err(missing_public_root_fact(
                        "active-root constant declaration",
                        path,
                        string_table,
                    ));
                };
                roots.push(ResolvedPublicTypeRoot {
                    path: path.to_owned(),
                    kind: ResolvedPublicTypeRootKind::Constant {
                        type_id: declaration.type_id,
                    },
                });
            }

            // Trait declarations are not type roots. Direct trait-root facts are built by
            // `build_resolved_public_trait_roots` in the dedicated trait-roots owner.
            HeaderKind::Trait { .. }
            | HeaderKind::ConstTemplate { .. }
            | HeaderKind::StartFunction { .. } => {}
        }
    }

    // Pass 1b: collect re-exported declaration roots from private files targeted by public export
    // entries. These declarations are not in the active root file, so Pass 1 excluded them. The
    // header-built public export maps already resolved the re-export target paths, so this pass
    // joins them into the root table using the same resolved AST environment facts.
    for header in sorted_headers {
        if !reexport_target_paths.contains(&header.declaration_path) {
            continue;
        }

        // Skip declarations already collected by Pass 1 (directly-defined active-root public
        // declarations). A re-export that targets a directly-defined declaration is already in the
        // table.
        if is_active_root_public_declaration(header) {
            continue;
        }

        let path = &header.declaration_path;

        match &header.kind {
            HeaderKind::Function { .. } => {
                let Some(resolved) = resolved_function_signatures_by_path.get(path) else {
                    return Err(missing_public_root_fact(
                        "re-exported function signature",
                        path,
                        string_table,
                    ));
                };

                // Receiver methods are not free export bindings. The separate selection pass
                // below joins them to their receiver surface.
                if resolved.receiver.is_some() {
                    continue;
                }
                retain_declared_constraints(&mut declared_constraints, header);

                let generic_parameter_list_id = generic_function_templates_by_path
                    .get(path)
                    .map(|template| template.generic_parameter_list_id);

                roots.push(ResolvedPublicTypeRoot {
                    path: path.to_owned(),
                    kind: ResolvedPublicTypeRootKind::Function {
                        signature: resolved.signature.clone(),
                        generic_parameter_list_id,
                        evaluation: resolved.evaluation,
                    },
                });
            }

            HeaderKind::Custom { .. } => {
                let Some(&type_id) = nominal_type_ids_by_path.get(path) else {
                    return Err(missing_public_root_fact(
                        "re-exported nominal type handle",
                        path,
                        string_table,
                    ));
                };
                if !resolved_struct_fields_by_path.contains_key(path) {
                    return Err(missing_public_root_fact(
                        "struct field declarations",
                        path,
                        string_table,
                    ));
                }
                public_nominal_paths.insert(path.to_owned());
                roots.push(ResolvedPublicTypeRoot {
                    path: path.to_owned(),
                    kind: ResolvedPublicTypeRootKind::Custom { type_id },
                });
            }

            HeaderKind::TypeAlias { .. } => {
                let Some(alias) = resolved_type_aliases_by_path.get(path) else {
                    return Err(missing_public_root_fact(
                        "re-exported transparent alias",
                        path,
                        string_table,
                    ));
                };
                roots.push(ResolvedPublicTypeRoot {
                    path: path.to_owned(),
                    kind: ResolvedPublicTypeRootKind::TransparentAlias {
                        target_type_id: alias.target_type_id,
                    },
                });
            }

            HeaderKind::Constant { .. } => {
                let Some(declaration) = declaration_table.get_by_path(path) else {
                    return Err(missing_public_root_fact(
                        "re-exported constant declaration",
                        path,
                        string_table,
                    ));
                };
                roots.push(ResolvedPublicTypeRoot {
                    path: path.to_owned(),
                    kind: ResolvedPublicTypeRootKind::Constant {
                        type_id: declaration.type_id,
                    },
                });
            }

            HeaderKind::Trait { .. }
            | HeaderKind::ConstTemplate { .. }
            | HeaderKind::StartFunction { .. } => {}
        }
    }

    let mut receiver_method_entries = Vec::with_capacity(selected_receiver_methods.len());
    let mut receiver_method_list_ids = Vec::new();
    let mut unselected_method_sites = FxHashMap::default();
    let mut reached_by_receiver = FxHashMap::default();
    if !selected_receiver_methods.is_empty()
        || !reached_methods.is_empty()
        || (!public_nominal_paths.is_empty() && !receiver_methods.by_function_path.is_empty())
    {
        for header in sorted_headers {
            let path = &header.declaration_path;
            if !selected_receiver_methods.contains_key(path) {
                if reached_methods.contains(path)
                    && let Some(entry) = receiver_methods.by_function_path.get(path)
                    && let ReceiverKey::Custom(receiver) = entry.receiver
                {
                    reached_by_receiver
                        .entry(receiver)
                        .or_insert_with(Vec::new)
                        .push((header, entry));
                    continue;
                }
                if let Some(entry) = receiver_methods.by_function_path.get(path)
                    && let ReceiverKey::Custom(receiver) = entry.receiver
                    && public_nominal_paths.contains(&receiver)
                    && let (Some(name), Some(span)) =
                        (path_fork.component(*path), entry.declaration_span)
                {
                    unselected_method_sites
                        .entry(receiver)
                        .or_insert_with(Vec::new)
                        .push((name, span));
                }
                continue;
            }
            let Some(entry) = receiver_methods.by_function_path.get(path) else {
                return Err(missing_public_root_fact(
                    "receiver method catalog entry",
                    path,
                    string_table,
                ));
            };
            if !matches!(&entry.receiver, ReceiverKey::Custom(receiver) if public_nominal_paths.contains(receiver))
            {
                return Err(missing_public_root_fact(
                    "selected method's public receiver",
                    path,
                    string_table,
                ));
            }

            // The method's own contract list carries its source generic names and limits.
            if let Some(template) = generic_function_templates_by_path.get(path) {
                receiver_method_list_ids.push(template.generic_parameter_list_id);
            }
            retain_declared_constraints(&mut declared_constraints, header);
            receiver_method_entries.push(entry.clone());
        }
        if receiver_method_entries.len() != selected_receiver_methods.len() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "A selected receiver method did not join exactly one module header.",
            ));
        }
    }

    let mut trait_source_facts = FxHashMap::default();
    let mut representation_traits = Vec::new();
    let direct_trait_paths: FxHashSet<_> =
        trait_roots.iter().map(|root| root.canonical_path).collect();
    let mut include_bound_traits = |list_id, representation: &mut RepresentationReachability| {
        for trait_id in bound_traits_from_list(type_environment, list_id)? {
            let std::collections::hash_map::Entry::Vacant(slot) =
                trait_source_facts.entry(trait_id)
            else {
                continue;
            };
            let fact = ResolvedTraitSourceFact::classify(trait_id, trait_environment)?;
            if let ResolvedTraitSourceFact::Source(path) = &fact
                && !direct_trait_paths.contains(path)
                && let Some(definition) = trait_environment.get(trait_id)
                && (matches!(
                    definition.visibility,
                    TraitVisibility::Source { exported: true }
                ) || trait_reexported_at_owner(definition))
            {
                // A reached facade has no draft of its own in a flattened compilation.
                // Retain the resolved contract and follow its types, not its source binding.
                representation.include_trait_requirements(&definition.requirements);
                representation_traits.push(ResolvedPublicTraitRoot::from_definition(definition));
            }
            slot.insert(fact);
        }
        Ok::<_, InfrastructureFailure>(())
    };

    let mut representation = RepresentationReachability::default();
    for root in &roots {
        match &root.kind {
            ResolvedPublicTypeRootKind::Custom { type_id }
            | ResolvedPublicTypeRootKind::TransparentAlias {
                target_type_id: type_id,
            } => representation.types.push(*type_id),
            ResolvedPublicTypeRootKind::Constant { type_id } => {
                representation.include_constant(root.path, *type_id, const_values);
            }
            ResolvedPublicTypeRootKind::Function {
                signature,
                generic_parameter_list_id,
                ..
            } => {
                representation.include_callable(&signature.parameters, &signature.return_contract);
                if let Some(list_id) = generic_parameter_list_id {
                    include_bound_traits(*list_id, &mut representation)?;
                }
            }
        }
    }
    for method in &receiver_method_entries {
        representation.include_callable(
            &method.signature.parameters,
            &method.signature.return_contract,
        );
    }
    for list_id in receiver_method_list_ids {
        include_bound_traits(list_id, &mut representation)?;
    }
    for trait_root in trait_roots {
        representation.include_trait_requirements(&trait_root.requirements);
    }
    let mut reachable = representation.collect(
        type_environment,
        path_fork,
        const_values,
        resolved_struct_fields_by_path,
        choice_variant_shells_by_path,
        |new_owner, path, representation| {
            if let Some(owner) = new_owner
                && let Some(list_id) = nominal_generic_parameter_list_id(type_environment, owner)?
            {
                include_bound_traits(list_id, representation)?;
            }
            // An isolated inline child inherits its owner's bounds, not its methods.
            if let Some(methods) = reached_by_receiver.remove(&path) {
                for (header, method) in methods {
                    representation.include_callable(
                        &method.signature.parameters,
                        &method.signature.return_contract,
                    );
                    if let Some(template) =
                        generic_function_templates_by_path.get(&method.function_path)
                    {
                        include_bound_traits(template.generic_parameter_list_id, representation)?;
                    }
                    retain_declared_constraints(&mut declared_constraints, header);
                    receiver_method_entries.push(method.clone());
                }
            }
            Ok(())
        },
    )?;
    // Join only named source headers. Inline definitions are projected by member route and
    // literal definitions by their canonical literal site, never as named dependencies.
    let mut representation_nominals = Vec::new();
    if !reachable.owners.is_empty() {
        for header in sorted_headers {
            let path = header.declaration_path;
            if matches!(&header.kind, HeaderKind::Custom { .. })
                && !public_nominal_paths.contains(&path)
                && let Some(&type_id) = nominal_type_ids_by_path.get(&path)
                && reachable.owners.remove(&type_id)
            {
                representation_nominals.push((path, type_id, header.tokens.source()));
            }
        }
    }

    let has_local_definitions =
        !public_nominal_paths.is_empty() || !representation_nominals.is_empty();

    Ok(ResolvedPublicTypeRootTable {
        resolved_struct_fields_by_path: if !has_local_definitions {
            Default::default()
        } else {
            Rc::clone(resolved_struct_fields_by_path)
        },
        choice_variant_shells_by_path: if !has_local_definitions {
            Default::default()
        } else {
            Rc::clone(choice_variant_shells_by_path)
        },
        roots,
        representation_nominals,
        stored_definitions: reachable.definitions,
        representation_traits,
        receiver_methods: receiver_method_entries,
        unselected_method_sites,
        declared_constraints,
        trait_source_facts,
    })
}

#[derive(Default)]
pub(super) struct StoredTypes {
    pub(super) owners: FxHashSet<TypeId>,
    definitions: Vec<(PathId, TypeId)>,
}

/// Follow complete shapes and folded values, regardless of source visibility.
#[derive(Default)]
pub(super) struct RepresentationReachability {
    pub(super) types: Vec<TypeId>,
    values: Vec<ConstValueId>,
}

impl RepresentationReachability {
    pub(super) fn include_constant(
        &mut self,
        path: PathId,
        type_id: TypeId,
        values: &ConstValueStore,
    ) {
        self.types.push(type_id);
        self.values.extend(values.value_for_path(&path));
    }

    fn include_callable(
        &mut self,
        parameters: &[FunctionParameter],
        contract: &FunctionReturnContract,
    ) {
        for parameter in parameters {
            self.types.push(parameter.type_id);
            self.values.extend(parameter.default);
            if let Some(callback) = &parameter.callback {
                self.include_callable(
                    &callback.signature.parameters,
                    &callback.signature.return_contract,
                );
            }
        }
        self.include_returns(contract);
    }

    fn include_trait_requirements(&mut self, requirements: &[ResolvedTraitRequirement]) {
        for requirement in requirements {
            match &requirement.kind {
                TraitRequirementKind::Field(type_id) => self.types.push(*type_id),
                TraitRequirementKind::Method(method) => {
                    self.include_callable(&method.parameters, &method.return_contract);
                }
            }
        }
    }

    fn include_returns(&mut self, contract: &FunctionReturnContract) {
        if let Some(returns) = contract.ordinary() {
            self.types.extend(returns.success());
            self.types.extend(returns.error());
        }
    }

    pub(super) fn collect(
        mut self,
        types: &TypeEnvironment,
        paths: &PathInternerFork,
        values: &ConstValueStore,
        fields: &FxHashMap<PathId, Vec<Declaration>>,
        variants: &FxHashMap<PathId, Vec<ChoiceVariant>>,
        mut include_dependencies: impl FnMut(
            Option<TypeId>,
            PathId,
            &mut Self,
        ) -> Result<(), InfrastructureFailure>,
    ) -> Result<StoredTypes, InfrastructureFailure> {
        let mut stored = StoredTypes::default();
        let mut seen_types = FxHashSet::default();
        let mut seen_values = FxHashSet::default();
        loop {
            while let Some(value) = self.values.pop() {
                if !seen_values.insert(value) {
                    continue;
                }
                let metadata = values.metadata(value).ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Representation dependency has no folded value metadata.",
                    )
                })?;
                self.types.push(metadata.type_id);
                self.values.extend(values.shared_allocation(value));
                match values.owned_payload(value) {
                    Some(ConstValuePayload::Template { template, .. }) => {
                        template
                            .pattern()
                            .visit_dependencies(&mut |leaf| match leaf {
                                TemplateDependency::Type(ty) => self.types.push(*ty),
                                TemplateDependency::Value(child) => self.values.push(*child),
                            });
                    }
                    Some(payload) => try_visit_payload_children(payload, |child| {
                        self.values.push(child);
                        Ok::<_, InfrastructureFailure>(())
                    })?,
                    None => {}
                }
            }

            let Some(type_id) = self.types.pop() else {
                return Ok(stored);
            };
            if !seen_types.insert(type_id) {
                continue;
            }
            let definition = types.get(type_id).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Representation dependency has no resolved type definition.",
                )
            })?;
            match definition {
                TypeDefinition::Custom(definition) => {
                    match types.canonical_identity_for_type_id(type_id) {
                        // Predefined records have declaration rows but no source owner.
                        Some(CanonicalTypeIdentity::Builtin(_)) => continue,
                        // A provider may supply an inline child without its parent.
                        Some(CanonicalTypeIdentity::SourceNominal(origin))
                            if origin.const_site().is_none() =>
                        {
                            continue;
                        }
                        _ => {}
                    }
                    if let Some(declarations) = fields.get(&definition.path)
                        && !types.is_const_site_type(type_id)
                    {
                        // Storing a projected child does not retain the parent's other fields.
                        let owner = if types.is_anonymous_custom_type(type_id) {
                            std::iter::successors(paths.parent(definition.path), |&path| {
                                paths.parent(path)
                            })
                            .filter_map(|path| types.nominal_id_for_path(&path))
                            .filter_map(|id| types.type_id_for_nominal_id(id))
                            .find(|&id| !types.is_anonymous_custom_type(id))
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(
                                    CompilerStage::AstConstruction,
                                    "Inline representation has no registered nominal owner.",
                                )
                            })?
                        } else {
                            type_id
                        };
                        let new_owner = stored.owners.insert(owner).then_some(owner);
                        include_dependencies(new_owner, definition.path, &mut self)?;
                        stored.definitions.push((definition.path, type_id));
                        // Declaration rows own defaults; the definition owns the field types.
                        let members = declarations.iter().chain(
                            variants
                                .get(&definition.path)
                                .into_iter()
                                .flatten()
                                .flat_map(|variant| variant.fields()),
                        );
                        self.values
                            .extend(members.filter_map(|member| member.value.default()));
                    }
                    self.types
                        .extend(types.all_custom_fields(type_id).map(|field| field.type_id));
                }
                TypeDefinition::GenericInstance(instance) => {
                    // The base owns its fields, including inline descendants and defaults.
                    // Substitution adds only information from these already-resolved arguments.
                    let base = types.type_id_for_nominal_id(instance.base).ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "Representation dependency has no resolved generic base.",
                        )
                    })?;
                    self.types.push(base);
                    self.types.extend(instance.arguments.iter().copied());
                }
                TypeDefinition::Constructed(container) => {
                    self.types.extend(container.arguments.iter().copied());
                }
                TypeDefinition::Function(function) => {
                    self.types.extend(
                        function
                            .parameters
                            .iter()
                            .map(|parameter| parameter.type_id),
                    );
                    self.include_returns(&function.return_contract);
                }
                TypeDefinition::Builtin(_)
                | TypeDefinition::External(_)
                | TypeDefinition::GenericParameter(_) => {}
            }
        }
    }
}

/// Retain the guarantees one public callable's own head states, if it states any.
fn retain_declared_constraints(
    declared_constraints: &mut FxHashMap<PathId, ConstraintSet>,
    header: &Header,
) {
    let required = header.required_constraints();
    if !required.is_empty() {
        declared_constraints.insert(header.declaration_path, required.set());
    }
}

/// Read bound traits in declared parameter order.
fn bound_traits_from_list(
    type_environment: &TypeEnvironment,
    list_id: GenericParameterListId,
) -> Result<impl Iterator<Item = TraitId> + '_, InfrastructureFailure> {
    let Some(list) = type_environment.generic_parameters(list_id) else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "resolved public type-root construction: GenericParameterListId({}) is missing from the TypeEnvironment while collecting bound trait IDs",
                list_id.0
            ),
        ));
    };

    Ok(list
        .parameters
        .iter()
        .flat_map(|parameter| parameter.limit.traits().iter().copied()))
}

/// Resolve the generic parameter list ID for a struct or choice root's nominal type.
///
/// Returns `Ok(None)` when the struct or choice definition has no generic parameter list
/// (a non-generic nominal). A `TypeId` that is not registered in the `TypeEnvironment`, or
/// that resolves to a definition that is neither a struct nor a choice, is an `InfrastructureFailure`:
/// the root was admitted as a nominal declaration, so a missing or wrong-category definition
/// is an internal invariant violation, not a silent skip.
fn nominal_generic_parameter_list_id(
    type_environment: &TypeEnvironment,
    type_id: TypeId,
) -> Result<Option<GenericParameterListId>, InfrastructureFailure> {
    let Some(definition) = type_environment.get(type_id) else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "resolved public type-root construction: a nominal root TypeId({}) is not registered in the TypeEnvironment while collecting bound trait IDs",
                type_id.0
            ),
        ));
    };

    Ok(match definition {
        TypeDefinition::Custom(def) => def.generic_parameters,
        _ => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "resolved public type-root construction: a nominal root TypeId({}) resolved to a non-nominal definition while collecting bound trait IDs",
                    type_id.0
                ),
            ));
        }
    })
}

/// Whether a header is a directly-defined active-root public authored declaration.
///
/// WHAT: only declarations in the active module root's public export surface, admitted by the
/// shared [`HeaderKind::is_authored_public_export_declaration`] gate, become roots. Imported
/// module roots, private declarations, builtin declarations and source-package-only facts
/// are excluded.
/// WHY: the retained table covers only roots directly defined by the module being compiled.
fn is_active_root_public_declaration(header: &Header) -> bool {
    header.file_role.is_active_module_root()
        && header.export_mode.is_public()
        && header.kind.is_authored_public_export_declaration()
}

/// Build an internal error for a public root fact that was never published.
///
/// These are AST invariant failures rather than user diagnostics, so they use the infrastructure
/// error lane without retaining source-location provenance.
fn missing_public_root_fact(
    description: &str,
    path: &PathId,
    _string_table: &StringTable,
) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        format!(
            "Public {description} '{path:?}' was not published before root-table construction.",
        ),
    )
}
