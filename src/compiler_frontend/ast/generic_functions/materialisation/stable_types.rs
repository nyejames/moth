//! Stable capture types shared by generated materialisation lanes.
//!
//! These mirror types own stable names and semantic identities. Retained paths travel with the
//! tables that issued them or are remapped before entering another domain.
use super::frozen_syntax::StableBodySyntax;
use super::nominal_blueprints::{
    MaterialisationTypeBlueprint, NominalMaterialisationBlueprint, intern_generated_canonical_type,
};
use super::preparation_freeze::{ModuleMaterialisationCapture, ModuleMaterialisationPreparation};
use super::semantic_closure::{StableLocalAlias, StableLocalConstant};
use super::visibility::StableFileVisibility;
use crate::compiler_frontend::ast::const_values::store::{ConstValueStore, ConstValueStoreError};
use crate::compiler_frontend::ast::module_ast::environment::RetainedConstCallable;
use crate::compiler_frontend::ast::module_ast::environment::builder::import_projection::values::FoldedValueMaterialiser;
use crate::compiler_frontend::ast::module_ast::scope_context::{
    FileValueResolutionServices, Stage0ResolutionFacts,
};
use crate::compiler_frontend::ast::receiver_methods::ConversionProbeResolution;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTraitIdentity, CanonicalTypeIdentity, ExportedGenericParameterIdentity,
    GenericDeclarationOrigin, NominalOriginResolver,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::{CompilerStage, DiagnosticBag, PreparedFailure};
use crate::compiler_frontend::datatypes::ReceiverKey;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::generic_parameters::GenericLimit;
use crate::compiler_frontend::datatypes::ids::{NominalTypeId, TypeId};
use crate::compiler_frontend::execution_constraints::{
    ConstraintObligations, ConstraintSet, RequiredConstraints,
};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, GeneratedFunctionIdentity, ModulePrivateExecutableIdentity,
    OriginDeclarationId, OriginFunctionId, OriginTypeId, StableModuleOriginIdentity,
};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathIdRemap, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
#[derive(Clone)]
pub(super) struct GenericTemplateArtefact {
    pub(super) declaration_identity: GeneratedDeclarationIdentity,
    pub(super) generic_parameter_owner: Option<GenericDeclarationOrigin>,
    pub(super) receiver: Option<StableReceiverKey>,
    pub(super) function_path: PathId,
    pub(super) source_file: PathId,
    /// Authored provider declaration span, retained for consuming instantiation diagnostics.
    ///
    /// WHY: the materialised requester environment installs a `GenericFunctionTemplate` per
    ///      selected row, including the root row, carrying this span. The emitter then labels
    ///      `GenericInstantiationDeclarationSite` from it, so a failing instance points at the
    ///      provider declaration.
    pub(super) declaration_span: Option<SourceSpan>,
    /// Whether the provider's generic declaration selects `$fast_math`.
    ///
    /// WHY: a consumer materialises this body through the artefact. The frozen template must
    ///      build every instance body under the declaration's arithmetic mode, not the caller's.
    pub(super) fast_math: bool,
    /// A reached facade closes the implicit failure lane without changing this artefact's origin.
    pub(super) closes_failure_boundary: bool,
    /// Constraints every instance must prove: the provider head's own and those the provider's
    /// conformances add.
    ///
    /// WHY: the instance body is materialised in another module. Only the artefact carries the
    ///      provider's constraints and their label spans into that compilation.
    pub(super) required_constraints: ConstraintObligations,
    pub(super) body: StableBodySyntax,
    pub(super) signature: StableFunctionSignature,
    pub(super) generic_parameters: Box<[StableGenericParameter]>,
    /// Conditional conversion limits, independent of executable trait evidence.
    pub(super) conversion_probes: Box<[StableConversionProbe]>,
    pub(super) visibility: StableFileVisibility,
    pub(super) receiver_methods: Box<[StableReceiverMethod]>,
    pub(super) declarations: Box<[StableDeclarationBinding]>,
    /// Selected provider receivers that the declaring file did not bind by name.
    pub(super) unnamed_receiver_roots: Box<[OriginTypeId]>,
    /// Concrete public receiver contracts reachable from this artefact's declaration roots.
    pub(super) receiver_summary_origins: Box<[OriginFunctionId]>,
    pub(super) local_declarations: Box<[PathId]>,
    /// Dense rows of the declaring semantic closure reached by this template.
    pub(super) private_trait_rows: Box<[usize]>,
    pub(super) evidence_rows: Box<[usize]>,
    pub(super) const_callable_rows: Box<[RetainedConstCallable]>,
    pub(super) callables: Box<[StableCallableBinding]>,
    pub(super) nominals: Box<[StableNominalBinding]>,
    pub(super) nominal_blueprints:
        FxHashMap<CanonicalTypeIdentity, NominalMaterialisationBlueprint>,
}

/// A method contract retained by a template, never a file-local binding.
///
/// A body can only select the method anew if it was value-carried in its original scope.
/// A path retained to replay exact evidence is not itself authority to look the method up.
#[derive(Clone)]
pub(super) struct StableReceiverMethod {
    pub(super) evaluation: crate::compiler_frontend::datatypes::CallableEvaluation,
    pub(super) local_path: PathId,
    pub(super) source_file: PathId,
    pub(super) target: StableFunctionTarget,
    pub(super) receiver: StableReceiverKey,
    pub(super) signature: StableFunctionSignature,
    pub(super) summary: Option<PublicCallSummary>,
    pub(super) generic_parameters: Box<[StableGenericParameter]>,
    pub(super) declaration: Option<(SourceSpan, FrozenIdentityHandle)>,
    pub(super) value_carried: bool,
}

#[derive(Clone)]
pub(super) struct StableConversionProbe {
    pub(super) target: MaterialisationTypeBlueprint,
    pub(super) bound: CanonicalTraitIdentity,
    pub(super) resolution: ConversionProbeResolution,
}

/// One retained const function body published for cross-module execution.
///
/// WHAT: a provider-local const function's retained source syntax plus the stable signature,
///       visibility and declaration closure its body needs when a consumer materialises it.
/// WHY: const calls fold before HIR exists, so a consumer must parse the provider body through its
///      own expression store. Carrying only source syntax and stable semantic facts keeps provider
///      `ExprId`, `ConstValueId` and local HIR out of publication.
#[derive(Clone)]
pub(crate) struct ConstFunctionArtefact {
    /// Public origin for an exported entry; `None` for a private transitive helper.
    pub(crate) origin: Option<OriginFunctionId>,
    /// A flattened provider can retain bodies from several structural modules.
    pub(super) author: Option<Arc<StableModuleOriginIdentity>>,
    /// Provider-local declaration path, rebased to the consumer domain on materialisation.
    pub(crate) function_path: PathId,
    pub(super) source_file: PathId,
    /// Donor body preparation order, independent of the path-sorted publication index.
    pub(super) preparation_order: usize,
    /// Whether parameter zero supplies the nominal receiver when this signature is materialised.
    pub(super) has_receiver: bool,
    pub(super) body: StableBodySyntax,
    pub(super) signature: StableFunctionSignature,
    pub(super) visibility: StableFileVisibility,
    pub(super) constants: Box<[StableLocalConstant]>,
    pub(super) aliases: Box<[StableLocalAlias]>,
    pub(super) callees: Box<[StableConstCallee]>,
    pub(super) nominals: Box<[StableNominalBinding]>,
    pub(super) nominal_blueprints:
        FxHashMap<CanonicalTypeIdentity, NominalMaterialisationBlueprint>,
}

/// Local callees retain their source on their own row. Foreign calls keep the projection
/// binding, not the source file of the provider body behind that binding.
#[derive(Clone)]
pub(super) struct StableConstCallee {
    pub(super) local_path: PathId,
    pub(super) imported: Option<StableImportedConstCallee>,
}

#[derive(Clone)]
pub(super) struct StableImportedConstCallee {
    pub(super) origin: OriginFunctionId,
    pub(super) receiver_binding: Option<PathId>,
}

impl ConstFunctionArtefact {
    pub(super) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.function_path = remap.get(self.function_path);
        self.source_file = remap.get(self.source_file);
        self.body.remap_path_ids(remap);
        self.visibility.remap_path_ids(remap);
        for constant in &mut self.constants {
            constant.local_path = remap.get(constant.local_path);
        }
        for alias in &mut self.aliases {
            alias.local_path = remap.get(alias.local_path);
        }
        for callee in &mut self.callees {
            callee.local_path = remap.get(callee.local_path);
            if let Some(imported) = &mut callee.imported {
                imported.receiver_binding = imported.receiver_binding.map(|path| remap.get(path));
            }
        }
        for nominal in &mut self.nominals {
            nominal.remap_path_ids(remap);
        }
    }
}

/// Canonical callable input for generic inference, including imported templates without bodies.
#[derive(Clone)]
pub(super) struct StableGenericCallableContract {
    pub(super) declaration_identity: GeneratedDeclarationIdentity,
    pub(super) generic_parameter_owner: Option<GenericDeclarationOrigin>,
    pub(super) receiver: Option<StableReceiverKey>,
    pub(super) function_path: PathId,
    pub(super) source_file: PathId,
    pub(super) declaration_span: Option<SourceSpan>,
    pub(super) signature: StableFunctionSignature,
    pub(super) generic_parameters: Box<[StableGenericParameter]>,
}

impl GenericTemplateArtefact {
    pub(super) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.function_path = remap.get(self.function_path);
        self.source_file = remap.get(self.source_file);
        if let Some(receiver) = &mut self.receiver {
            receiver.remap_path_ids(remap);
        }
        self.body.remap_path_ids(remap);
        self.visibility.remap_path_ids(remap);
        for method in &mut self.receiver_methods {
            method.local_path = remap.get(method.local_path);
            method.source_file = remap.get(method.source_file);
            method.receiver.remap_path_ids(remap);
        }
        for declaration in &mut self.declarations {
            declaration.remap_path_ids(remap);
        }
        for callable in &mut self.const_callable_rows {
            callable.local_path = remap.get(callable.local_path);
            callable.source_file = remap.get(callable.source_file);
        }
        for path in &mut self.local_declarations {
            *path = remap.get(*path);
        }
        for callable in &mut self.callables {
            callable.remap_path_ids(remap);
        }
        for nominal in &mut self.nominals {
            nominal.remap_path_ids(remap);
        }
    }
}

#[derive(Clone)]
pub(super) struct StableGenericParameter {
    pub(super) name: String,
    pub(super) exported_identity: Option<ExportedGenericParameterIdentity>,
    pub(super) limit: GenericLimit<CanonicalTraitIdentity>,
}

impl PartialEq for StableGenericParameter {
    fn eq(&self, other: &Self) -> bool {
        // The enclosing list supplies the position. The name is diagnostic provenance.
        self.exported_identity == other.exported_identity && self.limit == other.limit
    }
}

impl Eq for StableGenericParameter {}

#[derive(Clone)]
pub(super) struct StableFunctionSignature {
    pub(super) parameters: Box<[StableFunctionParameter]>,
    pub(super) return_contract: StableFunctionReturnContract,
}

impl StableFunctionSignature {
    /// A generic receiver's first slot retains its canonical base, even for a private nominal.
    pub(super) fn generic_receiver_base(
        &self,
    ) -> Result<&CanonicalTypeIdentity, InfrastructureFailure> {
        if let Some(StableParameterType::Value(MaterialisationTypeBlueprint::GenericInstance {
            base,
            ..
        })) = self
            .parameters
            .first()
            .map(|parameter| &parameter.parameter_type)
        {
            return Ok(base);
        }
        Err(InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            "Retained generic receiver has no applied nominal type",
        ))
    }
}

/// Frozen whole return contract of one materialised function signature.
///
/// WHAT: either the ordinary success/error blueprints or a declared Never contract.
/// WHY: a generated concrete function must retain the template's exact contract; flattening
///      Never into an empty ordinary shape would let a non-returning instance be called as a
///      value after materialisation.
#[derive(Clone)]
pub(super) enum StableFunctionReturnContract {
    Returns(StableReturns),
    Never,
}

impl StableFunctionReturnContract {
    pub(super) fn ordinary(&self) -> Option<&StableReturns> {
        match self {
            Self::Returns(returns) => Some(returns),
            Self::Never => None,
        }
    }
}

/// Frozen ordinary success and error blueprints inside a whole return contract.
///
/// WHAT: the ordered success blueprints and the independent error blueprint. Stored locally
/// because the slot type is a materialisation blueprint, not a shared `TypeId`.
#[derive(Clone)]
pub(super) struct StableReturns {
    pub(super) success: Box<[MaterialisationTypeBlueprint]>,
    pub(super) error: Option<MaterialisationTypeBlueprint>,
}

#[derive(Clone)]
pub(super) struct StableFunctionParameter {
    pub(super) default_sites: crate::compiler_frontend::folded_value::FoldedSites,
    pub(super) name: String,
    pub(super) value_mode: ValueMode,
    pub(super) folded_default: Option<PublicFoldedValue>,
    pub(super) parameter_type: StableParameterType,
    pub(super) span: Option<SourceSpan>,
}

/// What one frozen parameter receives.
///
/// A callback keeps its whole contract, because its function type alone would lose the slot's
/// names, access, defaults and guarantees.
#[derive(Clone)]
pub(super) enum StableParameterType {
    Value(MaterialisationTypeBlueprint),
    Callback {
        signature: Box<StableFunctionSignature>,
        constraints: ConstraintSet,
        constraint_sites: RequiredConstraints,
    },
}

#[derive(Clone)]
pub(super) struct StableDeclarationBinding {
    pub(super) local_path: PathId,
    pub(super) origin: OriginDeclarationId,
}

#[derive(Clone)]
pub(crate) struct StableCallableBinding {
    pub(crate) local_path: PathId,
    pub(crate) target: StableFunctionTarget,
    pub(super) signature: Arc<StableFunctionSignature>,
    pub(crate) summary: PublicCallSummary,
}

#[derive(Clone)]
pub(super) struct StableNominalBinding {
    pub(super) local_path: PathId,
    pub(super) identity: CanonicalTypeIdentity,
}
impl StableDeclarationBinding {
    fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.local_path = remap.get(self.local_path);
    }
}

impl StableCallableBinding {
    pub(super) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.local_path = remap.get(self.local_path);
    }
}

impl StableNominalBinding {
    fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.local_path = remap.get(self.local_path);
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum StableFunctionTarget {
    Imported(OriginFunctionId),
    Generated(GeneratedFunctionIdentity),
    ModulePrivate(ModulePrivateExecutableIdentity),
}

#[derive(Clone)]
pub(super) enum StableReceiverKey {
    Custom(PathId),
}

impl StableReceiverKey {
    pub(super) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        let Self::Custom(path) = self;
        *path = remap.get(*path);
    }

    pub(super) fn capture(
        receiver: &ReceiverKey,
        _string_table: &StringTable,
    ) -> Result<Self, InfrastructureFailure> {
        match receiver {
            ReceiverKey::Custom(path) => Ok(Self::Custom(*path)),
            ReceiverKey::External(_) | ReceiverKey::BuiltinScalar(_) => {
                Err(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Retained receiver method has a non-source receiver key",
                ))
            }
        }
    }

    pub(super) fn materialise(&self, _string_table: &mut StringTable) -> ReceiverKey {
        let Self::Custom(path) = self;
        ReceiverKey::Custom(*path)
    }
}
pub(super) trait MaterialisationNominalSource {
    const SOURCE_LABEL: &'static str;

    fn nominal_blueprint(
        &self,
        identity: &CanonicalTypeIdentity,
    ) -> Option<&NominalMaterialisationBlueprint>;

    fn nominal_blueprints(
        &self,
    ) -> impl Iterator<Item = (&CanonicalTypeIdentity, &NominalMaterialisationBlueprint)> + '_;
}

impl MaterialisationNominalSource for ModuleMaterialisationPreparation {
    const SOURCE_LABEL: &'static str = "contexts";

    fn nominal_blueprint(
        &self,
        identity: &CanonicalTypeIdentity,
    ) -> Option<&NominalMaterialisationBlueprint> {
        self.nominal_blueprints.get(identity)
    }

    fn nominal_blueprints(
        &self,
    ) -> impl Iterator<Item = (&CanonicalTypeIdentity, &NominalMaterialisationBlueprint)> + '_ {
        self.nominal_blueprints.iter()
    }
}

impl MaterialisationNominalSource for ModuleMaterialisationCapture {
    const SOURCE_LABEL: &'static str = "capture";

    fn nominal_blueprint(
        &self,
        identity: &CanonicalTypeIdentity,
    ) -> Option<&NominalMaterialisationBlueprint> {
        self.nominal_blueprints.get(identity)
    }

    fn nominal_blueprints(
        &self,
    ) -> impl Iterator<Item = (&CanonicalTypeIdentity, &NominalMaterialisationBlueprint)> + '_ {
        self.nominal_blueprints.iter()
    }
}

impl MaterialisationNominalSource for GenericTemplateArtefact {
    const SOURCE_LABEL: &'static str = "artefact";

    fn nominal_blueprint(
        &self,
        identity: &CanonicalTypeIdentity,
    ) -> Option<&NominalMaterialisationBlueprint> {
        self.nominal_blueprints.get(identity)
    }

    fn nominal_blueprints(
        &self,
    ) -> impl Iterator<Item = (&CanonicalTypeIdentity, &NominalMaterialisationBlueprint)> + '_ {
        self.nominal_blueprints.iter()
    }
}

impl MaterialisationNominalSource for ConstFunctionArtefact {
    const SOURCE_LABEL: &'static str = "const artefact";

    fn nominal_blueprint(
        &self,
        identity: &CanonicalTypeIdentity,
    ) -> Option<&NominalMaterialisationBlueprint> {
        self.nominal_blueprints.get(identity)
    }

    fn nominal_blueprints(
        &self,
    ) -> impl Iterator<Item = (&CanonicalTypeIdentity, &NominalMaterialisationBlueprint)> + '_ {
        self.nominal_blueprints.iter()
    }
}

/// Borrowed composition of two nominal blueprint authorities.
///
/// The declaring source is preferred so authored provenance remains authoritative; requester
/// blueprints fill only identities not retained by that source. The composition owns neither map,
/// which keeps source lifetime and publication ownership unchanged.
impl<P, R> MaterialisationNominalSource for (&P, &R)
where
    P: MaterialisationNominalSource,
    R: MaterialisationNominalSource,
{
    const SOURCE_LABEL: &'static str = "declaring and requester blueprint sources";

    fn nominal_blueprint(
        &self,
        identity: &CanonicalTypeIdentity,
    ) -> Option<&NominalMaterialisationBlueprint> {
        self.0
            .nominal_blueprint(identity)
            .or_else(|| self.1.nominal_blueprint(identity))
    }

    fn nominal_blueprints(
        &self,
    ) -> impl Iterator<Item = (&CanonicalTypeIdentity, &NominalMaterialisationBlueprint)> + '_ {
        let primary = self.0;
        primary.nominal_blueprints().chain(
            self.1
                .nominal_blueprints()
                .filter(move |(identity, _)| primary.nominal_blueprint(identity).is_none()),
        )
    }
}

pub(super) struct GeneratedFoldedValueMaterialiser<'a, 'b, N: MaterialisationNominalSource> {
    pub(super) type_environment: &'a mut TypeEnvironment,
    pub(super) external_registry: &'b ExternalPackageRegistry,
    pub(super) nominal_source: &'b N,
    pub(super) module_resources: Rc<RefCell<ModuleResourceTable>>,
    pub(super) path_fork: &'a mut PathInternerFork,
}

impl<N: MaterialisationNominalSource> FoldedValueMaterialiser
    for GeneratedFoldedValueMaterialiser<'_, '_, N>
{
    const IMPORT_STAGE: CompilerStage = CompilerStage::GenericMaterialisation;

    fn intern_resource_origin(
        &mut self,
        origin: &crate::compiler_frontend::paths::resource_identity::StableResourceOriginId,
        span: Option<SourceSpan>,
    ) -> Result<crate::compiler_frontend::paths::module_resources::ResourceId, InfrastructureFailure>
    {
        // WHY: `intern_origin` is idempotent within one sidecar table, so repeated projections
        // during one materialisation reuse one local handle and one row. A handle is valid only in
        // the table that issued it.
        Ok(self
            .module_resources
            .borrow_mut()
            .intern_origin(origin.clone(), span))
    }

    fn intern_canonical_type(
        &mut self,
        identity: &CanonicalTypeIdentity,
        string_table: &mut StringTable,
    ) -> Result<TypeId, ConstValueStoreError> {
        intern_generated_canonical_type(
            identity,
            self.type_environment,
            self.external_registry,
            self.nominal_source,
            string_table,
            self.path_fork,
        )
    }

    fn path_fork(&mut self) -> &mut PathInternerFork {
        self.path_fork
    }

    fn type_environment(&self) -> &TypeEnvironment {
        self.type_environment
    }
}
/// Shared services for projecting stable values into one generated AST environment.
///
/// WHAT: keeps the authorities needed by nominal field-default projection together while the
///       generated environment owns its mutable type table.
/// WHY: one service bundle prevents the helper's resource-table handoff from becoming an
///       unreviewable argument list as generated value projection grows.
pub(super) struct GeneratedValueMaterialisationServices<'a> {
    pub(super) external_registry: &'a ExternalPackageRegistry,
    pub(super) module_resources: Rc<RefCell<ModuleResourceTable>>,
    pub(super) const_values: &'a mut ConstValueStore,
    pub(super) budget_span: Option<SourceSpan>,
    pub(super) budget_owner: Option<FrozenIdentityHandle>,
}

pub(super) fn const_store_error_into_prepared_failure(
    error: ConstValueStoreError,
    string_table: &StringTable,
    type_environment: Option<&TypeEnvironment>,
) -> PreparedFailure {
    match error {
        ConstValueStoreError::Infrastructure(errors) => PreparedFailure::Infrastructure(errors),
        ConstValueStoreError::Diagnostic(diagnostic) => PreparedFailure::capture_diagnosed(
            DiagnosticBag::from(diagnostic),
            string_table.clone(),
            type_environment,
            None,
        ),
    }
}

pub(super) fn generated_file_value_resolution_services(
    module_resources: Rc<RefCell<ModuleResourceTable>>,
    module_origin: Option<StableModuleOriginIdentity>,
    stage0_resolution_facts: Arc<Stage0ResolutionFacts>,
    qualified_reference_targets: Arc<
        crate::compiler_frontend::headers::binding_environment::QualifiedReferenceTargets,
    >,
) -> Rc<FileValueResolutionServices> {
    let frozen_identity_handle = module_origin
        .as_ref()
        .map(|origin| FrozenIdentityHandle::for_domain(origin.package().clone()))
        .unwrap_or_else(FrozenIdentityHandle::new);
    Rc::new(FileValueResolutionServices {
        stage0_resolution_facts: Some(stage0_resolution_facts),
        module_resources,
        qualified_reference_targets,
        module_origin,
        literal_domain: None,
        public_source_trait_origins: Arc::default(),
        frozen_identity_handle,
    })
}

impl NominalOriginResolver for TypeEnvironment {
    fn resolve_nominal_origin(
        &self,
        nominal_id: NominalTypeId,
    ) -> Result<OriginTypeId, InfrastructureFailure> {
        let type_id = self.type_id_for_nominal_id(nominal_id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Materialisation folded-value projection has an unknown nominal type",
            )
        })?;
        match self.canonical_identity_for_type_id(type_id) {
            Some(CanonicalTypeIdentity::SourceNominal(origin)) => Ok(origin.clone()),
            _ => Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Materialisation folded-value projection has no source nominal origin",
            )),
        }
    }
}

impl StableFunctionTarget {
    pub(super) fn capture(target: &SourceFunctionTarget) -> Option<Self> {
        match target {
            SourceFunctionTarget::Imported { origin, .. } => Some(Self::Imported(origin.clone())),
            SourceFunctionTarget::Generated { identity, .. } => {
                Some(Self::Generated(identity.clone()))
            }
            SourceFunctionTarget::ModulePrivate { identity, .. } => {
                Some(Self::ModulePrivate(identity.clone()))
            }
            SourceFunctionTarget::Local(_) => None,
        }
    }

    pub(super) fn materialise(&self, local_path: PathId) -> SourceFunctionTarget {
        match self {
            Self::Imported(origin) => SourceFunctionTarget::Imported {
                origin: origin.clone(),
                local_path,
            },
            Self::Generated(identity) => SourceFunctionTarget::Generated {
                identity: identity.clone(),
                local_path,
            },
            Self::ModulePrivate(identity) => SourceFunctionTarget::ModulePrivate {
                identity: identity.clone(),
                local_path,
            },
        }
    }
}
