//! Completed AST environment lookup contracts.
//!
//! WHAT: holds the immutable lookup bundle produced after AST environment construction finishes.
//! WHY: AST emission, finalization, and `ScopeContext` all read from one shared
//! `Rc<AstModuleEnvironment>` instead of depending on pass-order-specific builder state.
//! Builder state lives in `builder.rs`; this file owns only the finished data contracts.

use crate::compiler_frontend::ast::ast_nodes::{AstNode, Declaration, NodeKind};
use crate::compiler_frontend::ast::const_values::ConstValueId;
use crate::compiler_frontend::ast::generic_functions::{
    GenericFunctionBody, GenericFunctionTemplate,
};
use crate::compiler_frontend::ast::module_ast::environment::{
    ResolvedConstantSet, TopLevelDeclarationTable,
};
use crate::compiler_frontend::ast::module_ast::scope_context::{
    ConstFunctionExecutables, ReceiverMethodCatalog,
};
use crate::compiler_frontend::ast::type_resolution::{
    ResolvedFunctionSignature, ResolvedTypeAlias,
};
use crate::compiler_frontend::builder_root_slots::PackageTypeExport;
use crate::compiler_frontend::compiler_messages::DiagnosticDraft;

use super::resolved_public_trait_roots::ResolvedPublicTraitRoot;
use super::resolved_public_type_roots::ResolvedPublicTypeRootTable;
use crate::compiler_frontend::ast::ast_nodes::ChoiceVariant;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::binding_environment::HeaderBindingEnvironment;
use crate::compiler_frontend::headers::module_symbols::{GenericDeclarationKind, ModuleSymbols};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};

use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::traits::evidence::TraitEvidenceEnvironment;
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;
use std::sync::Arc;

/// Constructor omissions retain the canonical field path, never its source spelling.
/// Preparation, interpreter replay and final validation must resolve the same prototype.
pub(in crate::compiler_frontend::ast) fn constructor_field<'a>(
    path: PathId,
    paths: &PathInternerFork,
    common: &'a FxHashMap<PathId, Vec<Declaration>>,
    choices: Option<&'a FxHashMap<PathId, Vec<ChoiceVariant>>>,
) -> Option<&'a Declaration> {
    let parent = paths.try_parent(path)?;
    let fields = if let Some(fields) = common.get(&parent) {
        fields.as_slice()
    } else {
        // Payload paths are owner / :: / variant / field, including on inline types.
        let name = paths.component(parent)?;
        let namespace = paths.parent(parent)?;
        choices?
            .get(&paths.parent(namespace)?)?
            .iter()
            .find(|variant| variant.id == name)?
            .fields()
    };
    fields.iter().find(|field| field.id == path)
}

/// Locally prepared const bodies, retained in executable preparation order.
#[derive(Default)]
pub(crate) struct PreparedConstFunctionBodies {
    pub(crate) nodes: Vec<AstNode>,
}

impl PreparedConstFunctionBodies {
    pub(crate) fn local_prepared_const_body_index(
        &self,
        path: PathId,
        executables: &ConstFunctionExecutables,
    ) -> Option<usize> {
        let index = executables.borrow().get(&path)?.preparation_order;
        // Imported donor executables share the registry but their indices are donor-local.
        match self.nodes.get(index) {
            Some(AstNode {
                kind: NodeKind::Function(body_path, ..),
                ..
            }) if *body_path == path => Some(index),
            _ => None,
        }
    }
}

/// Immutable resolved lookups shared by AST body emission and downstream stages.
///
/// WHAT: one flat struct that carries every side table produced during environment construction.
/// WHY: `ScopeContext` and AST finalization need random access to declarations, signatures, type
/// aliases, and receiver methods without re-traversing headers or re-resolving paths.
pub(crate) struct AstModuleLookups {
    // Header-stage source data.
    // WHY: these are moved straight from the header/dependency-sort phase; AST does not rebuild them.
    pub(crate) module_symbols: ModuleSymbols,
    // Shared immutable header bindings; wrapped once at environment finish so generated
    // sidecars and materialisation preparations reuse one owner instead of deep-cloning.
    pub(crate) binding_environment: Rc<HeaderBindingEnvironment>,
    pub(crate) warnings: Vec<DiagnosticDraft>,

    // Declaration tables and resolved constant artifacts.
    // WHY: body emission and type resolution share one indexed declaration source.
    pub(crate) declaration_table: Rc<TopLevelDeclarationTable>,
    pub(crate) imported_functions_by_local_path:
        FxHashMap<PathId, crate::compiler_frontend::ast::AstImportedFunctionContract>,
    /// Exact exported callable paths projected by the resolved public-root owner before emission.
    /// Source parsing excludes these closed contracts from the same-module private failure lane.
    pub(crate) exported_callable_paths: FxHashSet<PathId>,
    pub(crate) imported_struct_definitions:
        Vec<crate::compiler_frontend::ast::AstImportedStructDefinition>,
    pub(crate) imported_choice_definitions: Vec<crate::compiler_frontend::ast::AstChoiceDefinition>,
    /// Stable IDs of every authored module constant.
    ///
    /// WHY: fixed-capacity type syntax asks whether a visible declaration is an explicit
    /// compile-time constant declaration, once per capacity expression. Answering from a set
    /// makes that a hash lookup instead of retaining a second declaration vector beside the
    /// indexed declaration table.
    pub(crate) resolved_module_constants: Rc<ResolvedConstantSet>,

    // Resolved nominal-type side tables.
    // WHY: these are populated as declarations are processed and are then frozen for body emission.
    pub(crate) resolved_struct_fields_by_path: Rc<FxHashMap<PathId, Vec<Declaration>>>,
    pub(crate) resolved_function_signatures_by_path:
        Rc<FxHashMap<PathId, ResolvedFunctionSignature>>,
    /// Const function bodies prepared in Stage 3 dependency order before runtime emission.
    ///
    /// WHY: a const call must be executable when its dependent constant folds. Emission later
    ///      moves these nodes into the compiler-only const owner instead of reparsing them.
    pub(crate) prepared_const_function_bodies: PreparedConstFunctionBodies,
    /// Canonical source views of every prepared const function body.
    ///
    /// WHY: cross-module const publication retains body syntax instead of provider expression
    ///      IDs, so a consumer can reparse the body into its own expression store.
    pub(crate) const_function_body_tokens: FxHashMap<PathId, GenericFunctionBody>,
    /// Whether any required source const callable was declared in this module.
    pub(crate) has_const_functions: bool,
    /// Prepared required-call executables for every later expression parse.
    pub(crate) const_function_executables: ConstFunctionExecutables,
    // Owned directly: this map is only borrowed (never cloned as an `Rc`) during emission, so
    // AST finalization can move it straight into the `AstBuildResult` generic-template side
    // result without an `Rc::try_unwrap` dance.
    pub(crate) generic_function_templates_by_path: FxHashMap<PathId, GenericFunctionTemplate>,
    pub(crate) resolved_type_aliases_by_path: Rc<FxHashMap<PathId, ResolvedTypeAlias>>,
    pub(crate) choice_variant_shells_by_path: Rc<FxHashMap<PathId, Vec<ChoiceVariant>>>,

    pub(crate) generic_declarations_by_path: Rc<FxHashMap<PathId, GenericDeclarationKind>>,

    // Canonical TypeId for each nominal struct/choice registered in type_environment.
    // WHY: parsed type resolution and downstream consumers need fast path-to-TypeId lookup.
    pub(crate) nominal_type_ids_by_path: Rc<FxHashMap<PathId, TypeId>>,
    /// Canonical paths of source-authored nominal declarations.
    ///
    /// Synthetic namespace structs and compiler-owned builtin shells also appear in the broad
    /// nominal lookup table. Generated materialisation uses this set to assign artefact-private
    /// identity only to source declarations that can be concrete type arguments.
    pub(crate) source_nominal_paths: Rc<FxHashSet<PathId>>,

    // Receiver method catalog built from visible declarations and dependencies.
    pub(crate) receiver_methods: Rc<ReceiverMethodCatalog>,

    pub(crate) trait_environment: Rc<TraitEnvironment>,
    /// Intrinsic casts and exact requester selections installed for generated bodies.
    pub(crate) trait_evidence_environment: Rc<TraitEvidenceEnvironment>,

    // Environment-wide immutable services copied from AstPhaseContext so ScopeShared can
    // reference everything through one Rc<AstModuleEnvironment>.
    pub(crate) external_package_registry: Arc<ExternalPackageRegistry>,
    pub(crate) style_directives: StyleDirectiveRegistry,
}

impl AstModuleLookups {
    pub(crate) fn published_field_default(
        &self,
        path: PathId,
        paths: &PathInternerFork,
    ) -> Option<ConstValueId> {
        constructor_field(
            path,
            paths,
            &self.resolved_struct_fields_by_path,
            Some(&self.choice_variant_shells_by_path),
        )?
        .value
        .default()
    }
}

/// Final AST module environment paired with its canonical TypeEnvironment.
///
/// WHAT: the complete semantic context consumed by AST body emission.
/// WHY: body emission needs both the lookup side tables and the canonical type identity table
/// that assigns every semantic TypeId.
pub(crate) struct AstModuleEnvironment {
    pub(crate) lookups: Rc<AstModuleLookups>,

    // Frontend semantic type identity owned by this module.
    // WHY: AST nodes carry compact TypeIds; the environment carries the canonical table.
    pub(crate) type_environment: TypeEnvironment,

    /// Exported types which direct root inserts receive, as this module's own types.
    pub(crate) root_receiver_types: Vec<(PackageTypeExport, TypeId)>,

    // Transient AST-owned resolved public type-root table (type-only).
    // WHY: carried immediately before HIR lowering so semantic orchestration can project
    // canonical roots without reconstructing public semantics from HIR or source.
    pub(crate) resolved_public_type_roots: ResolvedPublicTypeRootTable,

    // Transient AST-owned resolved public trait-root vector.
    // WHY: carried immediately before HIR lowering so the public-interface draft projection
    // can build trait surfaces without reconstructing trait semantics from HIR or source.
    // The type-root table stays type-only; trait-root facts live in their own owner.
    pub(crate) resolved_public_trait_roots: Vec<ResolvedPublicTraitRoot>,

    /// The paired support surface projection input, when this module owns a support root.
    pub(crate) support_public_type_roots: Option<ResolvedPublicTypeRootTable>,
    pub(crate) support_public_trait_roots: Option<Vec<ResolvedPublicTraitRoot>>,
}
