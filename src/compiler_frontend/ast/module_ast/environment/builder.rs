//! AST module environment builder.
//!
//! WHAT: consumes header-built dependency visibility and resolves declarations, constants, nominal
//! types, function signatures, and receiver catalog data into a stable semantic environment.
//! WHY: after this phase completes, AST emission can parse bodies against a stable environment
//! instead of depending on pass-order-specific accumulator fields.

use crate::compiler_frontend::ast::ast_nodes::ChoiceVariant;
use crate::compiler_frontend::ast::ast_nodes::{
    AstNode, Declaration, DeclarationShell, DeclarationValue,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::generic_functions::{
    GenericFunctionBody, GenericFunctionTemplate,
};
use crate::compiler_frontend::ast::module_ast::build_context::AstPhaseContext;
use crate::compiler_frontend::ast::module_ast::environment::{
    AstEnvironmentInput, AstModuleEnvironment, AstModuleLookups, BuildResolvedPublicTypeRootsInput,
    DeclarationId, PreparedConstFunctionBodies, ResolvedConstantSet, ResolvedPublicTraitRoot,
    ResolvedPublicTypeRootKind, ResolvedPublicTypeRootTable, TopLevelDeclarationTable,
    build_resolved_public_trait_roots, build_resolved_public_type_roots,
};
use crate::compiler_frontend::ast::module_ast::scope_context::{
    ConstFunctionExecutables, ContextKind, EarlyConstFunctionSignatures, PendingReceiverKey,
    ReceiverMethodCatalog, ScopeContext,
};
use crate::compiler_frontend::ast::statements::functions::{
    FunctionSignature, deferred_callback_slots, unsupported_callback_parameters,
};
use crate::compiler_frontend::ast::type_resolution::{
    GenericParameterScopeBuildInput, ResolvedFunctionSignature, ResolvedTypeAlias,
    TypeResolutionContext, TypeResolutionContextInputs, build_generic_parameter_scope,
};
use crate::compiler_frontend::ast::{
    AstChoiceDefinition, AstImportedFunctionContract, AstImportedStructDefinition,
};
use crate::compiler_frontend::builder_root_slots::PackageTypeExport;
use crate::compiler_frontend::builtins::error_type::builtin_error_type_path;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity, GenericDeclarationOrigin, intern_canonical_builtin,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidGenericParameterReason;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, PreparedFailure, PublicGenericOwnerKind,
};
use crate::compiler_frontend::datatypes::definitions::{CustomTypeDefinition, FieldDefinition};
use crate::compiler_frontend::datatypes::environment::{
    RegisteredGenericParameterList, TypeEnvironment,
};
use crate::compiler_frontend::datatypes::generic_parameters::{
    GenericParameterList, GenericParameterScope, TypeParameterId,
};
use crate::compiler_frontend::datatypes::ids::{
    GenericParameterId, GenericParameterListId, NominalTypeId, TypeId,
};
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::compiler_frontend::headers::RequiredDependency;
use crate::compiler_frontend::headers::binding_environment::{
    FileVisibility, HeaderBindingEnvironment,
};
use crate::compiler_frontend::headers::module_symbols::{
    GenericDeclarationKind, ModuleSymbols, OrderedSemanticDeclaration,
    OrderedSemanticDeclarationKind,
};
use crate::compiler_frontend::headers::parse_file_headers::{Header, HeaderKind};
use crate::compiler_frontend::public_call_summary::PublicCallParameterAccess;
use crate::compiler_frontend::public_interface::{
    PublicConstantSemantics, PublicCustomSemantics, PublicDeclarationSemantics,
    PublicFunctionCategory, PublicGenericParameterSurface, PublicParameterTypeSlot,
    PublicReceiverMethodCategory,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, OriginDeclarationId, OriginFunctionId, OriginTypeId,
};
use crate::compiler_frontend::source::SourceId;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::traits::evidence::{
    ConformanceConstraints, TraitEvidenceEnvironment, ValidateTraitEvidenceInput,
    validate_trait_evidence,
};
use crate::compiler_frontend::traits::ids::TraitId;
use crate::compiler_frontend::value_mode::ValueMode;
use crate::timing_scope_attributed;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

pub(in crate::compiler_frontend::ast) mod import_projection;

#[cfg(test)]
pub(crate) use import_projection::imported_nominal_path;

/// Collect the set of source declaration paths re-exported through the root's public export
/// surface from private files in the same module.
///
/// WHAT: iterates the header-built public export maps and collects every
/// `PublicExportTarget::SourceDeclaration`
/// path whose canonical source file belongs to the active module. These are declarations from
/// private files re-exported through the root's public surface.
/// WHY: the resolved public type-root table needs to include re-exported declarations so the
/// public-interface draft builder can project their semantic facts into the published interface.
fn collect_reexport_target_paths(
    active_root_source: &PathId,
    module_symbols: &ModuleSymbols,
) -> FxHashSet<PathId> {
    let mut paths = FxHashSet::default();

    let Some(module_root) = module_symbols
        .file_module_membership
        .get(active_root_source)
    else {
        return paths;
    };
    for entries in module_symbols
        .module_root_public_exports
        .get(active_root_source)
        .into_iter()
    {
        for entry in entries {
            let Some(path) = entry.target.source_path() else {
                continue;
            };
            let Some(target_source) = module_symbols.canonical_source_by_symbol_path.get(path)
            else {
                continue;
            };

            if module_symbols.file_module_membership.get(target_source) == Some(module_root) {
                paths.insert(*path);
            }
        }
    }

    paths
}

/// Combined transient resolved public-surface outputs built during environment construction.
///
/// WHAT: bundles the type-only root table and the direct trait-root vector so
/// `finish_environment` does not take them as separate positional arguments.
struct ResolvedPublicSurfaceOutputs {
    type_roots: ResolvedPublicTypeRootTable,
    trait_roots: Vec<ResolvedPublicTraitRoot>,
    /// The paired support surface when the primary root is normal.
    support_type_roots: Option<ResolvedPublicTypeRootTable>,
    support_trait_roots: Option<Vec<ResolvedPublicTraitRoot>>,
}

/// Dense Stage 3 declaration lanes consumed by ordered AST environment passes.
///
/// The lanes contain only stable IDs. Header indexes are one lookup table keyed by those IDs, so
/// pass order stays explicit without retaining a second set of header vectors.
pub(crate) struct DeclarationPassLanes {
    pub(super) const_declaration_prerequisites:
        Option<Rc<FxHashMap<PathId, Vec<RequiredDependency>>>>,
    header_index_by_id: Vec<Option<usize>>,
    pub(crate) ordered: Vec<DeclarationId>,
    pub(crate) aliases: Vec<DeclarationId>,
    pub(crate) nominals: Vec<DeclarationId>,
    pub(crate) constants: Vec<DeclarationId>,
    pub(crate) traits: Vec<DeclarationId>,
    pub(crate) functions: Vec<DeclarationId>,
}

impl DeclarationPassLanes {
    pub(crate) fn from_stage3_order(
        sorted_headers: &[Header],
        ordered_declarations: &[OrderedSemanticDeclaration],
    ) -> Result<Self, InfrastructureFailure> {
        let mut lanes = Self {
            const_declaration_prerequisites: None,
            header_index_by_id: vec![None; ordered_declarations.len()],
            ordered: Vec::new(),
            aliases: Vec::new(),
            nominals: Vec::new(),
            constants: Vec::new(),
            traits: Vec::new(),
            functions: Vec::new(),
        };
        let mut covered_headers = vec![false; sorted_headers.len()];

        for (expected_index, ordered) in ordered_declarations.iter().enumerate() {
            if ordered.declaration_id.index() != expected_index {
                return Err(missing_declaration_id());
            }
            let header = sorted_headers
                .get(ordered.header_index)
                .ok_or_else(missing_declaration_id)?;
            if header.declaration_path != ordered.path
                || !header_matches_ordered_kind(&header.kind, ordered.kind)
                || covered_headers[ordered.header_index]
            {
                return Err(missing_declaration_id());
            }
            covered_headers[ordered.header_index] = true;
            let declaration_id = ordered.declaration_id;
            let lane = match ordered.kind {
                OrderedSemanticDeclarationKind::TypeAlias => &mut lanes.aliases,
                OrderedSemanticDeclarationKind::Custom => &mut lanes.nominals,
                OrderedSemanticDeclarationKind::Constant => &mut lanes.constants,
                OrderedSemanticDeclarationKind::Trait => &mut lanes.traits,
                OrderedSemanticDeclarationKind::Function => &mut lanes.functions,
            };

            lane.push(declaration_id);
            lanes.ordered.push(declaration_id);
            lanes.header_index_by_id[declaration_id.index()] = Some(ordered.header_index);
        }

        for (header_index, header) in sorted_headers.iter().enumerate() {
            if header_is_semantic(&header.kind) && !covered_headers[header_index] {
                return Err(missing_declaration_id());
            }
        }

        Ok(lanes)
    }

    pub(crate) fn header<'a>(
        &self,
        declaration_id: DeclarationId,
        sorted_headers: &'a [Header],
    ) -> Result<&'a Header, InfrastructureFailure> {
        let header_index = self
            .header_index_by_id
            .get(declaration_id.index())
            .copied()
            .flatten()
            .ok_or_else(missing_declaration_id)?;
        sorted_headers
            .get(header_index)
            .ok_or_else(missing_declaration_id)
    }
}

fn header_matches_ordered_kind(
    header_kind: &HeaderKind,
    ordered_kind: OrderedSemanticDeclarationKind,
) -> bool {
    matches!(
        (header_kind, ordered_kind),
        (
            HeaderKind::TypeAlias { .. },
            OrderedSemanticDeclarationKind::TypeAlias
        ) | (
            HeaderKind::Custom { .. },
            OrderedSemanticDeclarationKind::Custom
        ) | (
            HeaderKind::Constant { .. },
            OrderedSemanticDeclarationKind::Constant
        ) | (
            HeaderKind::Trait { .. },
            OrderedSemanticDeclarationKind::Trait
        ) | (
            HeaderKind::Function { .. },
            OrderedSemanticDeclarationKind::Function
        )
    )
}

fn header_is_semantic(header_kind: &HeaderKind) -> bool {
    matches!(
        header_kind,
        HeaderKind::TypeAlias { .. }
            | HeaderKind::Custom { .. }
            | HeaderKind::Constant { .. }
            | HeaderKind::Trait { .. }
            | HeaderKind::Function { .. }
    )
}

fn missing_declaration_id() -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        "Stage 3 semantic declaration order did not match the AST declaration table.",
    )
}

/// One imported generic list, registered before provider trait identities receive local handles.
#[derive(Clone)]
struct ImportedGenericParameterRegistration {
    surfaces: Vec<PublicGenericParameterSurface>,
    list_id: crate::compiler_frontend::datatypes::ids::GenericParameterListId,
    canonical_by_local: FxHashMap<TypeParameterId, GenericParameterId>,
}

/// One imported generic receiver method, whose contract registers once its bounds resolve.
///
/// WHY: its bounds name provider traits, which only resolve to trait ids in
/// `resolve_dependencyed_generic_parameter_bounds`.
struct PendingImportedGenericMethod {
    method_path: PathId,
    declaration_identity: GeneratedDeclarationIdentity,
    generic_parameter_owner: GenericDeclarationOrigin,
    signature: FunctionSignature,
    owner_list_id: GenericParameterListId,
    parameter_names: Vec<(TypeParameterId, StringId)>,
    surfaces: Vec<PublicGenericParameterSurface>,
}

/// Receiver catalogue cached for const-body preparation.
///
/// WHAT: pairs the catalogue with the count of resolved receiver signatures that produced it.
/// WHY: a receiver signature is the only input that can add a catalogue row after it is built, so
///      that count is the complete invalidation key; naming the pair keeps the cache entry from
///      degrading into an unlabelled `(usize, Rc<...>)` tuple.
pub(super) struct CachedReceiverCatalog {
    pub(super) receiver_signature_count: usize,
    pub(super) catalog: Rc<ReceiverMethodCatalog>,
}

/// One receiver-method signature probe still waiting for declaration prerequisites.
#[derive(Clone, Debug)]
pub(super) struct DeferredReceiverProbe {
    pub(super) declaration_id: DeclarationId,
    pub(super) pending_key: Option<PendingReceiverKey>,
}

pub(crate) struct AstModuleEnvironmentBuilder<'context, 'services> {
    pub(crate) context: &'context mut AstPhaseContext<'services>,
    pub(crate) path_fork: &'context mut PathInternerFork,
    // Header-owned module symbol package from the header/dependency-sort phase.
    pub(crate) module_symbols: ModuleSymbols,

    // Header-built dependency visibility is consumed directly; AST does not rebuild dependency bindings.
    pub(crate) binding_environment: HeaderBindingEnvironment,
    /// One canonical token owner per source, used for bounded parser adapters.
    pub(crate) source_token_owners: crate::compiler_frontend::headers::SourceTokenOwners,

    // Mutable environment-building state.
    pub(crate) warnings: DiagnosticBag,
    pub(crate) declaration_table: Rc<TopLevelDeclarationTable>,
    /// Paths of every module constant resolved so far, shared with environment-time scopes.
    ///
    /// WHY: constant-header, nominal-member and function-signature parsing all need to know
    /// which visible declarations are explicit compile-time constants. Sharing one set means
    /// none of those passes copies it per declaration.
    pub(crate) resolved_module_constants: Rc<ResolvedConstantSet>,
    pub(crate) builtin_struct_ast_nodes: Vec<AstNode>,

    // Copy-on-write side tables shared with every environment-time `ScopeContext`.
    //
    // WHY: nominal member and constant parsing build one `ScopeContext` per header, and each one
    // needs to read these tables. Owning them behind `Rc` makes taking a handle free, so the cost
    // of the member passes follows the number of headers instead of headers times module size.
    // Writers go through `Rc::make_mut`: the scope that borrowed a handle is always dropped before
    // the next write, so the builder is the sole owner at write time and no copy is made.
    pub(crate) resolved_struct_fields_by_path: Rc<FxHashMap<PathId, Vec<Declaration>>>,
    pub(crate) choice_variant_shells_by_path: Rc<FxHashMap<PathId, Vec<ChoiceVariant>>>,
    pub(crate) resolved_type_aliases_by_path: Rc<FxHashMap<PathId, ResolvedTypeAlias>>,
    /// Generic declaration kinds, moved out of `module_symbols` when the builder starts.
    ///
    /// Import projection adds imported nominal kinds before the environment passes consume the
    /// shared map, avoiding a separate copy for each header.
    pub(crate) generic_declarations_by_path: Rc<FxHashMap<PathId, GenericDeclarationKind>>,

    pub(crate) nominal_source_by_path: Rc<FxHashMap<PathId, PathId>>,
    pub(crate) resolved_function_signatures_by_path: FxHashMap<PathId, ResolvedFunctionSignature>,
    /// Receiver-carrying signatures resolved so far.
    ///
    /// WHY: const-body preparation needs a receiver catalogue, and each new receiver signature
    ///      can add a row. Counting them keys the catalogue cache without rescanning every
    ///      resolved signature before each const body.
    pub(super) resolved_receiver_signature_count: usize,
    /// Receiver catalogue reused across const-body preparations, keyed by the receiver-signature
    /// count it was built from.
    pub(super) const_body_receiver_catalog: Option<CachedReceiverCatalog>,
    /// Whether the Stage 3 walk has scanned the function lane for receiver methods.
    pub(super) receiver_methods_scanned: bool,
    /// Receiver methods whose signature resolution was deferred to a later constant.
    pub(super) deferred_receiver_methods: Vec<DeferredReceiverProbe>,
    /// Const callables prepared before the whole-module signature pass.
    ///
    /// WHY: constant initializers and const bodies parse during the Stage 3 walk, before
    ///      `resolved_function_signatures_by_path` is complete. These rows give those scopes the
    ///      canonical callable typing without exposing an incomplete module lookup table.
    pub(crate) early_const_function_signatures: EarlyConstFunctionSignatures,
    /// Fully parsed const bodies retained for compiler execution, in Stage 3 order.
    pub(crate) prepared_const_function_bodies: PreparedConstFunctionBodies,
    /// Retained canonical source view of every prepared const function body.
    ///
    /// WHY: a downstream module that folds a call to this provider needs the body syntax, while
    ///      provider HIR and expression IDs stay module-local. One canonical token owner per
    ///      source means this map adds no token copy.
    pub(crate) const_function_body_tokens: FxHashMap<PathId, GenericFunctionBody>,
    /// Whether this module declared any const function, even if no executable was prepared.
    pub(crate) has_const_functions: bool,
    /// Directly executable const bodies shared with the constant-resolution session.
    pub(crate) const_function_executables: ConstFunctionExecutables,
    /// Provider origins whose const closure was already materialised into this environment,
    /// mapped to the consumer-domain entry path that owns the prepared executable.
    pub(crate) materialised_const_provider_origins: FxHashMap<OriginFunctionId, PathId>,
    /// Provider function paths already parsed into this environment's executor store.
    pub(crate) materialised_const_function_paths: FxHashSet<PathId>,
    /// Provider constant paths already installed into this environment's const store.
    pub(crate) materialised_const_constant_paths: FxHashSet<PathId>,
    pub(crate) generic_function_templates_by_path: FxHashMap<PathId, GenericFunctionTemplate>,
    pub(crate) generic_parameter_lists_by_path: FxHashMap<PathId, RegisteredGenericParameterList>,

    // Frontend semantic type identity built during environment construction.
    // WHY: parsed types are resolved into canonical TypeIds as declarations are processed.
    pub(crate) type_environment: TypeEnvironment,

    // Canonical TypeId for each nominal struct/choice registered in type_environment.
    // Copy-on-write for the same reason as the side tables above.
    pub(crate) nominal_type_ids_by_path: Rc<FxHashMap<PathId, TypeId>>,
    pub(super) imported_type_ids_by_origin: FxHashMap<OriginTypeId, TypeId>,
    /// Filled once imported nominals and aliases are projected.
    pub(super) root_receiver_types: Vec<(PackageTypeExport, TypeId)>,
    pub(super) imported_nominal_consumer_spans:
        FxHashMap<OriginTypeId, crate::compiler_frontend::source::SourceSpan>,
    imported_generic_parameter_type_ids: FxHashMap<
        crate::compiler_frontend::canonical_type_identity::ExportedGenericParameterIdentity,
        TypeId,
    >,
    imported_generic_parameter_registrations: Vec<ImportedGenericParameterRegistration>,
    // Imported receiver methods register their contracts in the bounds drain, where their
    // bounds resolve to trait ids.
    pending_imported_generic_methods: Vec<PendingImportedGenericMethod>,
    pub(super) projected_imported_functions_by_local_path:
        FxHashMap<PathId, AstImportedFunctionContract>,
    /// Every imported receiver-method path, including generic methods without a concrete
    /// summary. The category-neutral table feeds the receiver catalog; the origin index below
    /// gives imported evidence one deterministic path without scanning concrete contracts.
    pub(super) projected_imported_receiver_methods_by_local_path:
        FxHashMap<PathId, crate::compiler_frontend::semantic_identity::OriginFunctionId>,
    pub(super) imported_receiver_method_paths_by_origin:
        FxHashMap<crate::compiler_frontend::semantic_identity::OriginFunctionId, PathId>,
    imported_struct_definitions: Vec<AstImportedStructDefinition>,
    imported_choice_definitions: Vec<AstChoiceDefinition>,
}

impl<'context, 'services> AstModuleEnvironmentBuilder<'context, 'services> {
    pub(crate) fn new(
        context: &'context mut AstPhaseContext<'services>,
        path_fork: &'context mut PathInternerFork,
    ) -> Self {
        Self {
            context,
            path_fork,
            module_symbols: ModuleSymbols::empty(),
            binding_environment: HeaderBindingEnvironment::default(),
            source_token_owners: FxHashMap::default(),
            warnings: DiagnosticBag::new(),
            declaration_table: Rc::new(TopLevelDeclarationTable::empty()),
            resolved_module_constants: Rc::new(ResolvedConstantSet::default()),
            builtin_struct_ast_nodes: Vec::new(),
            resolved_struct_fields_by_path: Rc::new(FxHashMap::default()),
            choice_variant_shells_by_path: Rc::new(FxHashMap::default()),
            resolved_type_aliases_by_path: Rc::new(FxHashMap::default()),
            generic_declarations_by_path: Rc::new(FxHashMap::default()),
            nominal_source_by_path: Rc::new(FxHashMap::default()),
            resolved_function_signatures_by_path: FxHashMap::default(),
            resolved_receiver_signature_count: 0,
            const_body_receiver_catalog: None,
            receiver_methods_scanned: false,
            deferred_receiver_methods: Vec::new(),
            early_const_function_signatures: Default::default(),
            prepared_const_function_bodies: PreparedConstFunctionBodies::default(),
            const_function_body_tokens: FxHashMap::default(),
            const_function_executables: Rc::new(RefCell::new(FxHashMap::default())),
            materialised_const_provider_origins: FxHashMap::default(),
            materialised_const_function_paths: FxHashSet::default(),
            materialised_const_constant_paths: FxHashSet::default(),
            has_const_functions: false,
            generic_function_templates_by_path: FxHashMap::default(),
            generic_parameter_lists_by_path: FxHashMap::default(),
            type_environment: TypeEnvironment::new(),
            nominal_type_ids_by_path: Rc::new(FxHashMap::default()),
            imported_type_ids_by_origin: FxHashMap::default(),
            root_receiver_types: Vec::new(),
            imported_nominal_consumer_spans: FxHashMap::default(),
            imported_generic_parameter_type_ids: FxHashMap::default(),
            imported_generic_parameter_registrations: Vec::new(),
            pending_imported_generic_methods: Vec::new(),
            projected_imported_functions_by_local_path: FxHashMap::default(),
            projected_imported_receiver_methods_by_local_path: FxHashMap::default(),
            imported_receiver_method_paths_by_origin: FxHashMap::default(),
            imported_struct_definitions: Vec::new(),
            imported_choice_definitions: Vec::new(),
        }
    }

    pub(crate) fn build(
        mut self,
        sorted_headers: &[Header],
        input: AstEnvironmentInput<'_>,
        string_table: &mut StringTable,
    ) -> Result<AstModuleEnvironment, PreparedFailure> {
        // Callback shells take part in dependency preparation. Only a function or a trait requirement
        // can receive one.
        let mut callbacks = DiagnosticBag::new();
        for header in sorted_headers {
            match &header.kind {
                HeaderKind::Function { signature, .. } => {
                    unsupported_callback_parameters(&signature.parameters, &mut callbacks);
                    continue;
                }
                HeaderKind::Trait { declaration } => {
                    for requirement in &declaration.requirements {
                        unsupported_callback_parameters(
                            &requirement.signature.parameters,
                            &mut callbacks,
                        );
                    }
                    continue;
                }
                _ => {}
            }
            header
                .kind
                .visit_member_lists(|members| {
                    deferred_callback_slots(members, &mut callbacks);
                    Ok::<_, std::convert::Infallible>(())
                })
                .unwrap_or_else(|never| match never {});
        }
        if callbacks.has_errors() {
            return Err(self.capture_diagnostics(callbacks, string_table));
        }

        macro_rules! prepare {
            ($result:expr) => {{
                let result = $result;
                result.map_err(|failure| self.capture_failure(failure, string_table))
            }};
        }
        let AstEnvironmentInput {
            declaring_const_callables,
            mut module_symbols,
            binding_environment,
            source_token_owners,
        } = input;
        // Move header-owned data into the builder state.
        self.source_token_owners = source_token_owners;
        let ordered_semantic_declarations =
            std::mem::take(&mut module_symbols.ordered_semantic_declarations);
        let compiler_owned_declarations =
            std::mem::take(&mut module_symbols.compiler_owned_declarations);
        let builtin_struct_ast_nodes = std::mem::take(&mut module_symbols.builtin_struct_ast_nodes);
        let resolved_struct_fields_by_path =
            std::mem::take(&mut module_symbols.resolved_struct_fields_by_path);
        let nominal_source_by_path = std::mem::take(&mut module_symbols.nominal_source_by_path);
        let folded_defaults_by_field_path =
            std::mem::take(&mut module_symbols.folded_defaults_by_field_path);
        // Generic declaration kinds have one owner from here on. Import projection adds imported
        // generic nominals to it and every environment pass reads it, so taking it now keeps one
        // map behind one handle: the per-header scopes borrow it instead of copying it, and no
        // writer is left holding a different map from the readers.
        let generic_declarations_by_path =
            std::mem::take(&mut module_symbols.generic_declarations_by_path);

        self.module_symbols = module_symbols;
        self.binding_environment = binding_environment;
        let mut declaration_lanes = prepare!(DeclarationPassLanes::from_stage3_order(
            sorted_headers,
            &ordered_semantic_declarations
        ))?;
        declaration_lanes.const_declaration_prerequisites = self
            .module_symbols
            .const_declaration_prerequisites
            .take()
            .map(Rc::new);
        let declaration_table = prepare!(TopLevelDeclarationTable::from_stage3_order(
            ordered_semantic_declarations,
            compiler_owned_declarations,
            self.path_fork,
        ))?;
        self.declaration_table = Rc::new(declaration_table);
        self.builtin_struct_ast_nodes = builtin_struct_ast_nodes;
        self.resolved_struct_fields_by_path = Rc::new(resolved_struct_fields_by_path);
        self.generic_declarations_by_path = Rc::new(generic_declarations_by_path);
        self.nominal_source_by_path = Rc::new(nominal_source_by_path);

        timing_scope_attributed!(
            timing_guard,
            self.context.timing_metric_family.environment(),
            self.context.timing_context
        );

        // ------------------------------------
        //  Register builtin semantic types
        // ------------------------------------
        prepare!(self.register_builtin_structs_in_type_environment(
            &folded_defaults_by_field_path,
            string_table,
        ))?;
        prepare!(self.project_imported_nominal_declarations(string_table))?;
        prepare!(self.project_imported_alias_declarations())?;
        prepare!(self.resolve_root_receiver_types())?;
        prepare!(self.project_imported_constant_declarations(string_table))?;
        prepare!(self.project_imported_function_declarations(string_table))?;
        prepare!(self.project_imported_receiver_method_declarations(string_table))?;
        if let Some((declaring, callables)) = declaring_const_callables {
            prepare!(self.materialise_declaring_const_callables(
                declaring,
                callables,
                string_table
            ))?;
        }

        // -------------------------------------
        //  Register local nominal identities
        // -------------------------------------
        // WHAT: give every local struct and choice a canonical TypeId before aliases resolve.
        // WHY: local aliases may target those nominals (`TaskList as {Task}`), while nominal
        // members may still use aliases (`id TaskId`). Identity must precede aliases; member
        // shells must follow them.
        //
        // ```text
        // nominal identity -> local aliases may target the nominal
        // resolved aliases -> nominal members may use aliases
        // ```
        prepare!(self.register_nominal_identities(&declaration_lanes, sorted_headers,))?;
        self.early_const_function_signatures
            .borrow_mut()
            .nominal_source_by_path = Some(Rc::clone(&self.nominal_source_by_path));

        // A signature or member default can be the consumer's first required call, including
        // when its only receiver methods are carried by an imported nominal value.
        if self.has_const_functions
            && !self
                .projected_imported_receiver_methods_by_local_path
                .is_empty()
        {
            prepare!(self.const_body_receiver_catalog(sorted_headers, string_table))?;
        }

        // ----------------------
        //  Resolve type aliases
        // ----------------------
        // Aliases whose targets fold a capacity constant (and aliases naming those) wait for
        // the constant pass, which publishes them at their own Stage 3 position. No consumer ever
        // observes a provisional alias target.
        let aliases_waiting_for_constants =
            prepare!(self.aliases_waiting_for_constants(&declaration_lanes, sorted_headers,))?;
        prepare!(self.resolve_type_aliases(
            &declaration_lanes,
            sorted_headers,
            &aliases_waiting_for_constants,
            string_table,
        ))?;

        // -----------------------------------
        //  Prepare nominal member shells
        // -----------------------------------
        prepare!(self.prepare_nominal_member_shells(
            &declaration_lanes,
            sorted_headers,
            string_table,
        ))?;

        // ----------------------------------------------
        //  Publish constant-dependent alias targets
        // ----------------------------------------------
        // Trait requirements may name an alias whose target folds a capacity constant, so the
        // Stage 3 walk runs as far as the last waiting alias before user traits are resolved. The
        // main constant pass below continues the same sequence with full trait metadata. Core
        // traits are registered first so member shells reached by this prefix keep rejecting
        // trait names in ordinary type positions.
        let core_traits = prepare!(self.register_core_traits(string_table))?;
        prepare!(self.resolve_constant_dependent_aliases(
            &declaration_lanes,
            sorted_headers,
            &core_traits,
            &aliases_waiting_for_constants,
            string_table,
        ))?;

        // Every alias-lane declaration has a published target, either from the alias pass or from
        // the bounded prefix walk above. Establish that here, before trait resolution reads the
        // first alias, so every consumer reads a local alias row as a fact.
        prepare!(self.validate_resolved_alias_completeness(
            &declaration_lanes,
            sorted_headers,
            string_table,
        ))?;

        // --------------------------
        //  Resolve trait metadata
        // --------------------------
        // Trait definitions are needed before function signatures so declaration-site
        // generic bounds can be resolved into canonical TraitIds. They are also needed
        // before struct fields, choice payloads, and constants so trait names in ordinary
        // type positions can be rejected with the trait-specific diagnostic.
        // Evidence validation stays after receiver catalog construction because it needs
        // resolved receiver methods.
        let trait_environment = prepare!(self.resolve_trait_definitions(
            &declaration_lanes,
            sorted_headers,
            core_traits,
            string_table,
        ))?;
        prepare!(self.resolve_dependencyed_generic_parameter_bounds(&trait_environment))?;

        // -------------------------------------------
        //  Resolve nominal members and constants
        // -------------------------------------------
        // WHAT: resolves constructor shells, constants, struct fields, and choice
        // payload types with trait-aware type resolution.
        // WHY: static trait metadata must be available so ordinary type annotations can
        // reject trait names without falling through to an unknown-type diagnostic.
        prepare!(self.resolve_nominal_members_and_constants(
            &declaration_lanes,
            sorted_headers,
            &trait_environment,
            &aliases_waiting_for_constants,
            string_table,
        ))?;

        prepare!(self.check_trait_requirement_defaults(sorted_headers, string_table))?;

        // --------------------------------------
        //  Resolve nominal generic bound traits
        // --------------------------------------
        prepare!(self.resolve_nominal_generic_bounds(
            &declaration_lanes,
            sorted_headers,
            &trait_environment,
            string_table,
        ))?;
        prepare!(self.resolve_function_signatures(
            &declaration_lanes,
            sorted_headers,
            &trait_environment,
            string_table,
        ))?;

        // ------------------------
        //  Build receiver catalog
        // ------------------------
        let receiver_methods =
            prepare!(self.build_receiver_catalog(sorted_headers, string_table, true))?;
        prepare!(self.validate_receiver_method_visibility_invariants(&receiver_methods))?;

        // Register compiler-owned builtin evidence rows for the complete cast plan. Must run
        // before `validate_trait_evidence` so user-declared conformances that would override
        // builtin evidence or conflict with incompatible builtin evidence are rejected while
        // trait ids are already stable.
        let mut trait_evidence_environment = TraitEvidenceEnvironment::new();
        prepare!(Self::register_builtin_cast_evidence(
            &trait_environment,
            &mut trait_evidence_environment,
            &self.type_environment,
            string_table,
            self.path_fork,
        ))?;
        prepare!(self.project_imported_trait_evidence(
            &trait_environment,
            &mut trait_evidence_environment,
            string_table,
        ))?;

        // ---------------------------
        //  Validate trait evidence
        // ---------------------------
        let mut conformance_constraints = prepare!(validate_trait_evidence(
            ValidateTraitEvidenceInput {
                sorted_headers,
                trait_environment: &trait_environment,
                receiver_methods: receiver_methods.as_ref(),
                type_environment: &self.type_environment,
                binding_environment: &self.binding_environment,
                nominal_type_ids_by_path: &self.nominal_type_ids_by_path,
                nominal_source_by_path: &self.nominal_source_by_path,
                source_paths_by_source_id: &self.module_symbols.source_paths_by_source_id,
                string_table,
            },
            &mut trait_evidence_environment,
        ))?;
        // A generic method carries its guarantees on its template, so every instance proves them
        // wherever it is materialised. The rest wait for their concrete body.
        conformance_constraints.retain(|method_path, constraints| {
            let Some(template) = self.generic_function_templates_by_path.get_mut(method_path)
            else {
                return true;
            };
            template
                .required_constraints
                .add_conformance_obligations(constraints);
            false
        });

        // -----------------------------------------
        //  Validate bounded nominal instantiations
        // -----------------------------------------
        prepare!(self.validate_nominal_generic_bound_surfaces(
            &declaration_lanes,
            sorted_headers,
            &trait_environment,
            &trait_evidence_environment,
        ))?;
        prepare!(self.validate_public_export_surfaces(
            sorted_headers,
            &trait_environment,
            string_table,
        ))?;

        // ---------------------------------------------
        //  Build resolved public type-root handoff
        // ---------------------------------------------
        // WHAT: retains one transient AST-owned table of directly-defined active-root public
        // type roots and their attached receiver methods from the same already-resolved facts
        // used by public-surface validation. Re-exported declarations from private files targeted
        // by public export entries are also included. Donor-local TypeIds stay inside the Ast
        // handoff and never enter a cross-module artefact.

        // Build the set of re-exported source declaration paths targeted by public export entries.
        // These are declarations from private files re-exported through the root's public
        // export surface. They are not in the active root file, so the directly-defined pass excludes them.
        let reexport_target_paths =
            collect_reexport_target_paths(&self.context.entry_dir, &self.module_symbols);
        let active_root_file_id = self
            .module_symbols
            .source_ids_by_source
            .get(&self.context.entry_dir)
            .copied()
            .or_else(|| {
                self.module_symbols
                    .file_roles_by_source
                    .iter()
                    .find_map(|(source, role)| {
                        role.is_active_module_root()
                            .then(|| {
                                self.module_symbols
                                    .source_ids_by_source
                                    .get(source)
                                    .copied()
                            })
                            .flatten()
                    })
            })
            .unwrap_or(crate::compiler_frontend::source::SourceId::COMPILATION_ROOT);

        // Assert no pending signatures, defaults, constants, or active schedule entries leak into
        // public projection or downstream HIR construction.
        prepare!(self.validate_environment_finalisation())?;

        let resolved_public_type_roots = prepare!(build_resolved_public_type_roots(
            BuildResolvedPublicTypeRootsInput {
                sorted_headers,
                resolved_struct_fields_by_path: &self.resolved_struct_fields_by_path,
                choice_variant_shells_by_path: &self.choice_variant_shells_by_path,
                resolved_function_signatures_by_path: &self.resolved_function_signatures_by_path,
                nominal_type_ids_by_path: &self.nominal_type_ids_by_path,
                resolved_type_aliases_by_path: &self.resolved_type_aliases_by_path,
                declaration_table: self.declaration_table.as_ref(),
                generic_function_templates_by_path: &self.generic_function_templates_by_path,
                receiver_methods: receiver_methods.as_ref(),
                trait_environment: &trait_environment,
                type_environment: &self.type_environment,
                string_table,
                reexport_target_paths: &reexport_target_paths,
                active_root_file_id,
            }
        ))?;

        // Build the transient direct public trait-root vector from the same sorted headers.
        // The type-root table stays type-only; trait-root facts live in their own owner.
        let resolved_public_trait_roots = prepare!(build_resolved_public_trait_roots(
            sorted_headers,
            &reexport_target_paths,
            active_root_file_id,
            &trait_environment,
            string_table,
        ))?;

        // A paired module has a second active API-only root. Project its re-export targets and
        // public roots independently from the normal surface so neither root can leak the other's
        // private declarations into its interface.
        let support_root_source =
            self.module_symbols
                .file_roles_by_source
                .iter()
                .find_map(|(source, role)| {
                    (role.active_surface()
                        == Some(
                            crate::compiler_frontend::semantic_identity::ModuleRootRole::Support,
                        ))
                    .then_some(*source)
                });
        let (support_type_roots, support_trait_roots) = match support_root_source {
            Some(support_root_source) if support_root_source != self.context.entry_dir => {
                let support_reexport_target_paths =
                    collect_reexport_target_paths(&support_root_source, &self.module_symbols);
                let support_root_file_id = self
                    .module_symbols
                    .source_ids_by_source
                    .get(&support_root_source)
                    .copied()
                    .unwrap_or(crate::compiler_frontend::source::SourceId::COMPILATION_ROOT);
                let support_type_roots = prepare!(build_resolved_public_type_roots(
                    BuildResolvedPublicTypeRootsInput {
                        sorted_headers,
                        resolved_struct_fields_by_path: &self.resolved_struct_fields_by_path,
                        choice_variant_shells_by_path: &self.choice_variant_shells_by_path,
                        resolved_function_signatures_by_path: &self
                            .resolved_function_signatures_by_path,
                        nominal_type_ids_by_path: &self.nominal_type_ids_by_path,
                        resolved_type_aliases_by_path: &self.resolved_type_aliases_by_path,
                        declaration_table: self.declaration_table.as_ref(),
                        generic_function_templates_by_path: &self
                            .generic_function_templates_by_path,
                        receiver_methods: receiver_methods.as_ref(),
                        trait_environment: &trait_environment,
                        type_environment: &self.type_environment,
                        string_table,
                        reexport_target_paths: &support_reexport_target_paths,
                        active_root_file_id: support_root_file_id,
                    }
                ))?;
                let support_trait_roots = prepare!(build_resolved_public_trait_roots(
                    sorted_headers,
                    &support_reexport_target_paths,
                    support_root_file_id,
                    &trait_environment,
                    string_table,
                ))?;
                (Some(support_type_roots), Some(support_trait_roots))
            }
            _ => (None, None),
        };

        Ok(self.finish_environment(
            receiver_methods,
            trait_environment,
            trait_evidence_environment,
            conformance_constraints,
            ResolvedPublicSurfaceOutputs {
                type_roots: resolved_public_type_roots,
                trait_roots: resolved_public_trait_roots,
                support_type_roots,
                support_trait_roots,
            },
        ))
    }

    /// Assert that environment preparation left no pending, provisional, or active scheduler state.
    ///
    /// Runs before public-surface projection so incomplete facts can never enter module interfaces
    /// or downstream HIR construction.
    fn validate_environment_finalisation(&self) -> Result<(), InfrastructureFailure> {
        {
            let early = self.early_const_function_signatures.borrow();
            if !early.pending_defaults.is_empty() {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "environment finalisation saw unfinished const parameter defaults",
                ));
            }
            if !early.pending_receivers.is_empty() {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "environment finalisation saw unresolved pending receiver contracts",
                ));
            }
            if early.declaration_schedule.is_some() {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "environment finalisation saw an active declaration schedule",
                ));
            }
        }
        for declaration in self.declaration_table.iter() {
            if matches!(declaration.value, DeclarationValue::PendingConstant) {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "environment finalisation saw an unresolved pending constant",
                ));
            }
        }
        for fields in self.resolved_struct_fields_by_path.values() {
            if fields.iter().any(|field| {
                matches!(
                    field.value,
                    DeclarationValue::PendingDefault | DeclarationValue::Initializer(_)
                )
            }) {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "environment finalisation saw an unfinished struct field default",
                ));
            }
        }
        for variants in self.choice_variant_shells_by_path.values() {
            if variants.iter().flat_map(|v| v.fields()).any(|field| {
                matches!(
                    field.value,
                    DeclarationValue::PendingDefault | DeclarationValue::Initializer(_)
                )
            }) {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "environment finalisation saw an unfinished choice payload default",
                ));
            }
        }
        Ok(())
    }

    /// Assemble the completed immutable environment package consumed by body emission.
    ///
    /// WHAT: moves the builder's resolved side tables into `AstModuleLookups`
    /// and pairs them with the canonical `TypeEnvironment`.
    /// WHY: keeping final assembly in one helper makes `build` read as the
    /// semantic phase pipeline instead of ending with a large structural move.
    fn finish_environment(
        self,
        receiver_methods: Rc<ReceiverMethodCatalog>,
        trait_environment: TraitEnvironment,
        trait_evidence_environment: TraitEvidenceEnvironment,
        conformance_constraints: ConformanceConstraints,
        resolved_public_surface_outputs: ResolvedPublicSurfaceOutputs,
    ) -> AstModuleEnvironment {
        let source_nominal_paths = self.nominal_source_by_path.keys().cloned().collect();
        // Reuse the completed public-surface owner, including methods exported with their nominal
        // receiver. Calls need this closed-contract gate before body parsing begins.
        let public_roots = &resolved_public_surface_outputs.type_roots;
        let mut exported_callable_paths = FxHashSet::default();
        for root in &public_roots.roots {
            if matches!(&root.kind, ResolvedPublicTypeRootKind::Function { .. }) {
                exported_callable_paths.insert(root.path);
            }
        }
        for method in &public_roots.receiver_methods {
            exported_callable_paths.insert(method.function_path);
        }

        AstModuleEnvironment {
            root_receiver_types: self.root_receiver_types,
            lookups: Rc::new(AstModuleLookups {
                module_symbols: self.module_symbols,
                binding_environment: Rc::new(self.binding_environment),
                warnings: self.warnings.into_diagnostics(),
                declaration_table: self.declaration_table,
                imported_functions_by_local_path: self.projected_imported_functions_by_local_path,
                exported_callable_paths,
                imported_struct_definitions: self.imported_struct_definitions,
                imported_choice_definitions: self.imported_choice_definitions,
                resolved_module_constants: self.resolved_module_constants,
                builtin_struct_ast_nodes: self.builtin_struct_ast_nodes,

                resolved_struct_fields_by_path: self.resolved_struct_fields_by_path,
                resolved_function_signatures_by_path: Rc::new(
                    self.resolved_function_signatures_by_path,
                ),
                prepared_const_function_bodies: self.prepared_const_function_bodies,
                const_function_body_tokens: self.const_function_body_tokens,
                const_function_executables: self.const_function_executables,
                has_const_functions: self.has_const_functions,
                generic_function_templates_by_path: self.generic_function_templates_by_path,
                resolved_type_aliases_by_path: self.resolved_type_aliases_by_path,
                choice_variant_shells_by_path: self.choice_variant_shells_by_path,

                receiver_methods,
                trait_environment: Rc::new(trait_environment),
                trait_evidence_environment: Rc::new(trait_evidence_environment),
                conformance_constraints,
                generic_declarations_by_path: self.generic_declarations_by_path,
                nominal_type_ids_by_path: self.nominal_type_ids_by_path,
                source_nominal_paths: Rc::new(source_nominal_paths),

                external_package_registry: Arc::clone(&self.context.external_package_registry),
                style_directives: self.context.style_directives.clone(),
            }),
            resolved_public_type_roots: resolved_public_surface_outputs.type_roots,
            resolved_public_trait_roots: resolved_public_surface_outputs.trait_roots,
            support_public_type_roots: resolved_public_surface_outputs.support_type_roots,
            support_public_trait_roots: resolved_public_surface_outputs.support_trait_roots,

            type_environment: self.type_environment,
        }
    }

    /// The header-built file visibility package for one header's source file.
    ///
    /// WHAT: one shared handle to the visibility the header/binding phase already computed.
    /// WHY: every environment pass opens by fetching this, and the fetch is a fallible lookup with
    /// a diagnostic conversion, so spelling it out per pass put five lines of error plumbing in
    /// front of the work each pass actually does.
    pub(super) fn custom_fields(&self, path: &PathId) -> impl Iterator<Item = &Declaration> {
        self.resolved_struct_fields_by_path
            .get(path)
            .into_iter()
            .flatten()
            .chain(
                self.choice_variant_shells_by_path
                    .get(path)
                    .into_iter()
                    .flatten()
                    .flat_map(ChoiceVariant::fields),
            )
    }

    pub(crate) fn header_visibility(
        &self,
        header: &Header,
    ) -> Result<Arc<FileVisibility>, InfrastructureFailure> {
        let source_path = self
            .module_symbols
            .source_path_for_header(header)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "header body range has no prepared source-path identity",
                )
            })?;
        self.binding_environment
            .visibility_for(&source_path)
            .map(Arc::clone)
    }
    pub(crate) fn header_source_path(&self, header: &Header) -> PathId {
        self.module_symbols
            .source_path_for_header(header)
            .expect("header body range has no prepared source-path identity")
    }
    pub(crate) fn token_owner(
        &self,
        source: SourceId,
    ) -> Option<Arc<crate::compiler_frontend::tokenizer::tokens::SourceTokens>> {
        self.source_token_owners
            .get(&source)
            .map(|owner| Arc::clone(owner.tokens()))
    }
    /// Resolve the declaration-site generic parameter scope for one declaration.
    ///
    /// WHAT: names every generic parameter the declaration introduces, gated by the file's
    /// visibility so a parameter cannot shadow a visible declaration.
    /// WHY: six environment passes were spelling out the same nine-field input, differing only in
    /// which parameter list and canonical map they pass. The five fields they always agree on -
    /// the three visibility maps, the declaration table and the generic declaration kinds - belong
    /// to the builder, so it supplies them.
    pub(crate) fn generic_parameter_scope(
        &self,
        generic_parameters: &GenericParameterList,
        canonical_by_local: Option<&FxHashMap<TypeParameterId, GenericParameterId>>,
        source_id: Option<SourceId>,
        visibility: &FileVisibility,
        string_table: &StringTable,
    ) -> Result<Option<GenericParameterScope>, ExpressionParseError> {
        build_generic_parameter_scope(GenericParameterScopeBuildInput {
            generic_parameters,
            canonical_by_local,
            source_id,
            visible_source_bindings: &visibility.visible_source_names,
            visible_type_aliases: &visibility.visible_type_alias_names,
            visible_external_symbols: &visibility.visible_external_symbols,
            declaration_table: self.declaration_table.as_ref(),
            generic_declarations_by_path: &self.generic_declarations_by_path,
            type_environment: &self.type_environment,
            string_table,
        })
        .map_err(ExpressionParseError::from)
    }

    /// The same scope, taking the canonical parameter map from the header's registered list.
    ///
    /// Nominal passes register a canonical generic parameter list per header before they resolve
    /// members, so they look the map up by path rather than carrying it.
    pub(crate) fn generic_parameter_scope_for_header(
        &self,
        header: &Header,
        generic_parameters: &GenericParameterList,
        visibility: &FileVisibility,
        string_table: &StringTable,
    ) -> Result<Option<GenericParameterScope>, ExpressionParseError> {
        self.generic_parameter_scope(
            generic_parameters,
            self.generic_parameter_lists_by_path
                .get(&header.declaration_path)
                .map(|registered| &registered.canonical_by_local),
            Some(header.tokens.source()),
            visibility,
            string_table,
        )
    }

    /// Build the scope base every environment-time pass parses one header in.
    ///
    /// WHAT: a `ConstantHeader` scope carrying the module services and the four side tables that
    /// nominal member shells, trait requirement signatures and function signatures all read.
    /// WHY: those three passes were each assembling this by hand, and the copies were identical
    /// down to the setter order. What they genuinely differ on - file visibility, the resolved
    /// constant set, choice variant shells - the caller adds on top, so a divergence has to be
    /// written at the call site rather than hiding inside a copied chain.
    ///
    /// MUST NOT: copy the side tables. This runs once per header per pass, so a copy here costs
    /// the whole module per header and makes the environment passes quadratic in module size.
    /// Every table below is taken as a shared handle; the builder writes through `Rc::make_mut`
    /// once the scope has been dropped.
    pub(crate) fn environment_header_scope(
        &self,
        header: &Header,
        _string_table: &mut StringTable,
    ) -> ScopeContext {
        let source_file_scope = self
            .module_symbols
            .source_path_for_header(header)
            .expect("header body range has no prepared source-path identity");

        let mut context = ScopeContext::new(
            ContextKind::ConstantHeader,
            header.declaration_path.to_owned(),
            Rc::clone(&self.declaration_table),
            Arc::clone(&self.context.external_package_registry),
            0,
            Rc::clone(&self.context.template_ir_store),
        )
        .with_style_directives(self.context.style_directives)
        .with_resolved_type_aliases(Rc::clone(&self.resolved_type_aliases_by_path))
        .with_generic_declarations(Rc::clone(&self.generic_declarations_by_path))
        .with_resolved_struct_fields_by_path(Rc::clone(&self.resolved_struct_fields_by_path))
        .with_const_function_executables(Rc::clone(&self.const_function_executables))
        .with_early_const_function_signatures(Rc::clone(&self.early_const_function_signatures))
        .with_has_const_functions(self.has_const_functions)
        .with_nominal_type_ids_by_path(Rc::clone(&self.nominal_type_ids_by_path))
        .with_source_file_scope(source_file_scope)
        .with_declaring_file_id(header.tokens.source());
        if let Some(cached) = &self.const_body_receiver_catalog {
            context = context.with_receiver_methods(Rc::clone(&cached.catalog));
        }
        if let Some(services) = &self.context.file_value_resolution {
            context = context.with_file_value_resolution(Rc::clone(services));
        }
        context
    }

    pub(crate) fn replace_declaration(
        &mut self,
        declaration_id: DeclarationId,
        declaration: Declaration,
    ) -> Result<(), InfrastructureFailure> {
        if !Self::unique_declaration_table_mut(&mut self.declaration_table)?
            .replace_by_id(declaration_id, declaration)
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Resolved top-level declaration was not registered before AST resolution.",
            ));
        }

        Ok(())
    }

    /// Publish one dependency-ordered module constant to later environment passes.
    pub(crate) fn publish_resolved_module_constant(&mut self, declaration_id: DeclarationId) {
        Rc::make_mut(&mut self.resolved_module_constants).insert(declaration_id);
    }

    pub(crate) fn unique_declaration_table_mut(
        declaration_table: &mut Rc<TopLevelDeclarationTable>,
    ) -> Result<&mut TopLevelDeclarationTable, InfrastructureFailure> {
        Rc::get_mut(declaration_table).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "AST declaration table was still shared while environment construction tried to mutate it.",
            )
        })
    }

    /// Register builtin struct definitions in the TypeEnvironment and update their
    /// declaration-table entries with real TypeIds.
    ///
    /// WHAT: builtin structs are created programmatically during header parsing with
    /// `TypeId(0)` placeholders. They must be canonicalised in `TypeEnvironment` before
    /// any expression parsing that touches their fields (e.g. `error.message`).
    /// WHY: body parsing queries `TypeEnvironment` via the `ScopeContext` environment;
    /// unregistered builtins return empty field lists and break field access.
    pub(crate) fn register_builtin_structs_in_type_environment(
        &mut self,
        folded_defaults_by_field_path: &FxHashMap<PathId, PublicFoldedValue>,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let builtin_paths = [builtin_error_type_path(self.path_fork, string_table)];

        for path in &builtin_paths {
            let Some(mut fields) = self.resolved_struct_fields_by_path.get(path).cloned() else {
                continue;
            };

            // Folded field defaults are materialised into this build's const store here, so
            // body parsing sees the same `DeclarationValue::Default` as imported struct fields.
            for field in &mut fields {
                if let Some(folded) = folded_defaults_by_field_path.get(&field.id) {
                    let default_id = self.project_imported_folded_value(
                        folded,
                        field.type_id,
                        string_table,
                        field.binding_span,
                    )?;
                    field.value = DeclarationValue::Default(default_id);
                }
            }

            let field_definitions = field_definitions_from_declarations(&fields);
            Rc::make_mut(&mut self.resolved_struct_fields_by_path).insert(*path, fields);

            let (_, struct_type_id) =
                self.type_environment
                    .register_nominal_custom(CustomTypeDefinition {
                        id: NominalTypeId(0),
                        path: *path,
                        generic_parameters: None,
                        fields: field_definitions,
                        variants: Box::new([]),
                    });
            self.type_environment.register_canonical_identity(
                CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Error),
                struct_type_id,
            )?;
            Rc::make_mut(&mut self.nominal_type_ids_by_path).insert(*path, struct_type_id);

            // Build a synthetic placeholder declaration so the builtin struct is reachable
            // through the declaration table during body parsing.

            let declaration_id = self
                .declaration_table
                .declaration_id_by_path(path)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Builtin declaration was not registered before type resolution.",
                    )
                })?;
            self.replace_declaration(
                declaration_id,
                Declaration {
                    id: *path,
                    type_id: struct_type_id,
                    type_syntax: None,
                    value_mode: ValueMode::ImmutableReference,
                    value: DeclarationValue::Shell(DeclarationShell::Custom),
                    binding_span: None,
                    config_contract: None,
                },
            )?;
        }

        Ok(())
    }

    /// Build a `TypeResolutionContext` from the current environment state and file visibility.
    ///
    /// WHAT: centralizes the repeated `TypeResolutionContext::from_inputs(...)` construction
    /// across type alias, struct field, choice variant, and function signature resolution.
    /// WHY: avoids duplicating the same context initialization in four different files.
    pub(crate) fn type_resolution_context_for<'a>(
        &'a mut self,
        visibility: &'a FileVisibility,
        generic_parameters: Option<&'a GenericParameterScope>,
    ) -> TypeResolutionContext<'a> {
        self.type_resolution_context_for_with_traits(visibility, generic_parameters, None)
    }

    pub(crate) fn type_resolution_context_for_with_traits<'a>(
        &'a mut self,
        visibility: &'a FileVisibility,
        generic_parameters: Option<&'a GenericParameterScope>,
        trait_environment: Option<&'a TraitEnvironment>,
    ) -> TypeResolutionContext<'a> {
        let (context, _) = self.type_resolution_context_with_path_fork(
            visibility,
            generic_parameters,
            trait_environment,
        );
        context
    }

    /// Build a type-resolution context beside the immutable path reader it must be paired with.
    ///
    /// Callers that resolve declarations needing path names pair these borrows; the disjoint
    /// field split happens inside this method, so no caller needs a raw pointer.
    pub(super) fn type_resolution_context_with_path_fork<'a>(
        &'a mut self,
        visibility: &'a FileVisibility,
        generic_parameters: Option<&'a GenericParameterScope>,
        trait_environment: Option<&'a TraitEnvironment>,
    ) -> (TypeResolutionContext<'a>, &'a PathInternerFork) {
        let mut context = TypeResolutionContext::from_inputs(TypeResolutionContextInputs {
            declaration_table: &self.declaration_table,
            visible_declaration_ids: Some(&visibility.visible_declaration_paths),
            visible_external_symbols: Some(&visibility.visible_external_symbols),
            visible_source_bindings: Some(&visibility.visible_source_names),
            visible_type_aliases: Some(&visibility.visible_type_alias_names),
            resolved_type_aliases: Some(&self.resolved_type_aliases_by_path),
            generic_declarations_by_path: Some(&self.generic_declarations_by_path),
            type_environment: &mut self.type_environment,
            const_values: &self.context.const_values,
            visible_namespace_records: Some(&visibility.visible_namespace_records),
            trait_environment,
            trait_evidence_environment: None,
            visible_trait_names: Some(&visibility.visible_trait_names),
        });
        if let Some(gp) = generic_parameters {
            context = context.with_generic_parameters(Some(gp));
        }
        (context, &*self.path_fork)
    }

    pub(in crate::compiler_frontend::ast) fn resolve_generic_parameter_bounds(
        &self,
        generic_parameters: &GenericParameterList,
        visibility: &FileVisibility,
        trait_environment: &TraitEnvironment,
        string_table: &mut StringTable,
    ) -> Result<FxHashMap<TypeParameterId, Vec<TraitId>>, ExpressionParseError> {
        let mut resolved_bounds_by_local = FxHashMap::default();

        for parameter in &generic_parameters.parameters {
            if parameter.trait_bounds.is_empty() {
                continue;
            }

            let mut resolved_bounds = Vec::with_capacity(parameter.trait_bounds.len());
            for trait_bound in &parameter.trait_bounds {
                let trait_id = trait_environment.resolve_visible_trait(
                    trait_bound.trait_name,
                    trait_bound.span,
                    visibility,
                    string_table,
                )?;
                resolved_bounds.push(trait_id);
            }

            resolved_bounds_by_local.insert(parameter.id, resolved_bounds);
        }

        Ok(resolved_bounds_by_local)
    }

    /// Names a public generic declaration by its source-path component, for bound diagnostics.
    ///
    /// WHY: every public generic owner (function, receiver method, struct, choice) reports an
    /// unnameable bound under this name, so all of them resolve it the same way.
    fn public_generic_declaration_name(
        &self,
        header: &Header,
    ) -> Result<StringId, InfrastructureFailure> {
        self.path_fork
            .component(header.declaration_path)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Public generic declaration header had no source-path name.",
                )
            })
    }

    pub(in crate::compiler_frontend::ast) fn validate_public_generic_bounds(
        &self,
        header: &Header,
        public_root_file: &PathId,
        owner_kind: PublicGenericOwnerKind,
        generic_parameters: &GenericParameterList,
        resolved_bounds_by_local: &FxHashMap<TypeParameterId, Vec<TraitId>>,
        trait_environment: &TraitEnvironment,
    ) -> Result<(), ExpressionParseError> {
        for parameter in &generic_parameters.parameters {
            let Some(resolved_bounds) = resolved_bounds_by_local.get(&parameter.id) else {
                continue;
            };

            for (index, (trait_bound, trait_id)) in parameter
                .trait_bounds
                .iter()
                .zip(resolved_bounds)
                .enumerate()
            {
                // WHY: the exported generic surface stores each bound identity once, so a repeated
                // bound is reported here at the later bound token rather than during projection.
                if resolved_bounds[..index].contains(trait_id) {
                    return Err(generics_traits_api::invalid_generic_parameter(
                        InvalidGenericParameterReason::DuplicateTraitBound,
                        trait_bound.span,
                    )
                    .into());
                }
                let Some(trait_definition) = trait_environment.get(*trait_id) else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Generic bound resolved to missing trait definition.",
                    )
                    .into());
                };

                // WHY: consumers of a public generic must be able to satisfy its bounds, so each
                // bound trait must be public at its owner. The trait need not be re-exported here.
                if self.public_trait_definition_is_nameable(
                    trait_definition,
                    public_root_file,
                    trait_environment,
                ) {
                    continue;
                }

                // The owner name is only rendered on this failure path, so resolve it here
                // instead of on every call.
                let owner_name = self.public_generic_declaration_name(header)?;
                return Err(generics_traits_api::generic_bound_private_surface_leak(
                    owner_kind,
                    owner_name,
                    trait_definition.name,
                    trait_bound.span,
                )
                .into());
            }
        }

        Ok(())
    }

    fn capture_diagnostics(
        &self,
        mut diagnostics: DiagnosticBag,
        strings: &StringTable,
    ) -> PreparedFailure {
        let stops = diagnostics
            .retain_within_error_allowance(self.context.recovery_policy.module_error_allowance);
        let mut failure = PreparedFailure::capture_diagnosed(
            diagnostics,
            strings.clone_preserving_inherited_prefix(),
            Some(&self.type_environment),
            Some(Arc::new(self.path_fork.shared_table())),
        );
        if let PreparedFailure::Diagnosed(batch) = &mut failure {
            batch.set_discovery_stops(stops);
        }
        failure
    }

    /// Capture one failure at the AST-lane edge.
    fn capture_failure(
        &self,
        failure: impl Into<ExpressionParseError>,
        string_table: &StringTable,
    ) -> PreparedFailure {
        let failure: ExpressionParseError = failure.into();
        match failure.at_boundary_without_numeric_retention("the module environment builder") {
            Ok(diagnostic) => {
                self.capture_diagnostics(DiagnosticBag::from(diagnostic), string_table)
            }
            Err(ExpressionParseError::Diagnostics(diagnostics)) => {
                self.capture_diagnostics(diagnostics, string_table)
            }
            Err(ExpressionParseError::Infrastructure(errors)) => {
                PreparedFailure::Infrastructure(errors)
            }
            Err(ExpressionParseError::Diagnostic(_))
            | Err(ExpressionParseError::NonConstantReferenceInConstant(_))
            | Err(ExpressionParseError::DirectiveOperand(_))
            | Err(ExpressionParseError::NumericDeferral(_)) => {
                crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "boundary conversion must resolve single diagnostics and reject numeric deferrals"
                )
            }
        }
    }
}

/// Convert resolved AST member declarations into canonical type-environment fields.
///
/// WHAT: struct fields and choice payload fields are resolved as AST `Declaration`s first,
///       then converted into the compact semantic member definitions the `TypeEnvironment`
///       stores.
/// WHY: member resolution already interned every field's canonical type, so this conversion
///      is a plain read of that identity that cannot fail.
pub(crate) fn field_definitions_from_declarations(
    fields: &[Declaration],
) -> Box<[FieldDefinition]> {
    let mut definitions = Vec::with_capacity(fields.len());

    for field in fields {
        definitions.push(FieldDefinition {
            name: field.id,
            type_id: field.type_id,
            span: field.binding_span,
        });
    }

    definitions.into_boxed_slice()
}
