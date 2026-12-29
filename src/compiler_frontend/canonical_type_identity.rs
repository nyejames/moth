//! Canonical cross-module type identity vocabulary and projection from module-local `TypeId`.
//!
//! WHAT: owns the owned, hashable, cross-build identity values for the closed types and the
//! exported generic parameters that a `TypeEnvironment` can resolve, plus the narrow projection
//! owner that converts a module-local `TypeId` into one canonical identity.
//! WHY: cross-module interfaces must compare canonical type identities rather than donor-local
//! `TypeId` values. This module is the single owner of the canonical type identity vocabulary
//! and its projection, so later phases embed stable identities without leaking process-local IDs,
//! source locations, absolute paths or rendered display names.
//!
//! Boundary: this module does not own `PublicSemanticInterface` or the public semantic surface
//! projection. It owns the exported generic-parameter identity and the generic-parameter origin
//! resolver trait, but the production resolver implementation belongs to the public semantic
//! surface projection owner. Local type IDs never cross module boundaries.

use crate::compiler_frontend::builtins::casts::targets::{
    BuiltinCastFallibility, BuiltinCastTarget,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::FunctionReturnContract;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{
    BuiltinTypeConstructor, BuiltinTypeKey, FunctionTypeKey, GenericParameterId, NominalTypeId,
    TypeConstructor, TypeId,
};
use crate::compiler_frontend::declaration_syntax::custom_type::VARIANT_NAMESPACE;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::external_packages::ExternalSymbolPath;
use crate::compiler_frontend::semantic_identity::{
    CustomTypeMemberRouteSegment, FunctionOriginKind, OriginFunctionId, OriginTraitId,
    OriginTypeCategory, OriginTypeId, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use rustc_hash::FxHashMap;
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

// ---------------------------------------------------------------------------
//  Canonical type identity vocabulary
// ---------------------------------------------------------------------------

/// Owned, hashable, cross-build canonical identity for one closed type or exported generic
/// parameter that a `TypeEnvironment` can resolve.
///
/// WHAT: carries only stable, owned values. It never embeds `TypeId`, `NominalTypeId`,
/// `GenericParameterId`, `GenericParameterListId`, `PathId`, `StringId`,
/// `ExternalPackageId`, `ExternalTypeId`, source locations, absolute paths or rendered display
/// names.
/// WHY: this is the identity a cross-module consumer compares. Two types with the same canonical
/// identity are the same semantic type across module boundaries, checkout roots and build
/// invocations.
///
/// Transparent aliases are transparent by construction: the projection resolves an alias to its
/// target `TypeId` before producing a canonical identity, so there is no alias variant here.
/// Exported generic parameters project through the generic-parameter origin resolver so open
/// exported type shapes recurse through the same projection owner as closed types.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum CanonicalTypeIdentity {
    Builtin(CanonicalBuiltinType),
    SourceNominal(OriginTypeId),
    /// Artefact-scoped nominal identity used only by generated requests and sidecars.
    /// Public-interface projection never constructs this variant.
    ModulePrivateNominal(ModulePrivateNominalIdentity),
    ExternalOpaque(ExternalOpaqueTypeIdentity),
    /// Collection identity includes fixed capacity: `None` is growable `[T]`, while `Some(cap)`
    /// is fixed `[N T]`. Capacity is semantic identity, not an allocation hint.
    Collection {
        element: Box<CanonicalTypeIdentity>,
        fixed_capacity: Option<usize>,
    },
    /// Ordered-map identity stores key and value in their declared order.
    OrderedMap {
        key: Box<CanonicalTypeIdentity>,
        value: Box<CanonicalTypeIdentity>,
    },
    Option(Box<CanonicalTypeIdentity>),
    /// Generic identity is keyed by stable base origin plus recursively canonical arguments.
    GenericInstance {
        base: OriginTypeId,
        arguments: Box<[CanonicalTypeIdentity]>,
    },
    /// Artefact-scoped concrete instance of a private nominal, used only by generated requests
    /// and sidecars. Public-interface validation rejects this variant.
    ModulePrivateGenericInstance {
        base: ModulePrivateNominalIdentity,
        arguments: Box<[CanonicalTypeIdentity]>,
    },
    GenericParameter(ExportedGenericParameterIdentity),
    /// The type of a callback parameter. Names, access, defaults and guarantees belong to the
    /// parameter's own record, because two slots of one type can state them differently.
    Function(Box<CanonicalFunctionIdentity>),
}

/// The input and result types of one callback.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct CanonicalFunctionIdentity {
    pub(crate) parameters: Box<[CanonicalTypeIdentity]>,
    /// `None` when the callback never returns.
    pub(crate) returns: Option<CanonicalFunctionReturns>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct CanonicalFunctionReturns {
    pub(crate) success: Box<[CanonicalTypeIdentity]>,
    pub(crate) error: Option<CanonicalTypeIdentity>,
}

impl CanonicalFunctionIdentity {
    /// Name this type in one environment, interning each contained type through `intern`.
    pub(crate) fn intern_key<E>(
        &self,
        mut intern: impl FnMut(&CanonicalTypeIdentity) -> Result<TypeId, E>,
    ) -> Result<FunctionTypeKey, E> {
        let parameters = self
            .parameters
            .iter()
            .map(&mut intern)
            .collect::<Result<_, E>>()?;
        let return_contract = match &self.returns {
            None => FunctionReturnContract::Never,
            Some(returns) => {
                let success = returns
                    .success
                    .iter()
                    .map(&mut intern)
                    .collect::<Result<Vec<_>, E>>()?;
                let error = returns.error.as_ref().map(&mut intern).transpose()?;
                FunctionReturnContract::from_slots(success, error)
            }
        };
        Ok(FunctionTypeKey {
            parameters,
            return_contract,
        })
    }
}

impl CanonicalTypeIdentity {
    pub(crate) fn string() -> Self {
        Self::Collection {
            element: Box::new(Self::Builtin(CanonicalBuiltinType::Char)),
            fixed_capacity: None,
        }
    }

    pub(crate) fn is_string(&self) -> bool {
        matches!(
            self,
            Self::Collection { element, fixed_capacity: None }
                if **element == Self::Builtin(CanonicalBuiltinType::Char)
        )
    }

    pub(crate) fn node_count(&self) -> usize {
        let mut nodes = 0;
        self.visit(&mut |_| nodes += 1);
        nodes
    }

    /// Visit this identity and every recursively contained canonical type exactly once per
    /// structural occurrence.
    ///
    /// Canonical type consumers use this owner instead of each reimplementing the option,
    /// collection, map and generic-instance recursion rules.
    pub(crate) fn visit(&self, visitor: &mut impl FnMut(&CanonicalTypeIdentity)) {
        visitor(self);

        match self {
            Self::Collection { element, .. } => element.visit(visitor),
            Self::OrderedMap { key, value } => {
                key.visit(visitor);
                value.visit(visitor);
            }
            Self::Option(inner) => inner.visit(visitor),
            Self::GenericInstance { arguments, .. } => {
                for argument in arguments.iter() {
                    argument.visit(visitor);
                }
            }
            Self::ModulePrivateGenericInstance { arguments, .. } => {
                for argument in arguments.iter() {
                    argument.visit(visitor);
                }
            }
            Self::Function(function) => {
                let returns = function.returns.iter();
                for nested in function
                    .parameters
                    .iter()
                    .chain(returns.flat_map(|returns| returns.success.iter().chain(&returns.error)))
                {
                    nested.visit(visitor);
                }
            }
            Self::Builtin(_)
            | Self::SourceNominal(_)
            | Self::ModulePrivateNominal(_)
            | Self::ExternalOpaque(_)
            | Self::GenericParameter(_) => {}
        }
    }
}

/// Stable identity for a private nominal within one declaring module artefact.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ModulePrivateNominalIdentity {
    module_origin: std::sync::Arc<StableModuleOriginIdentity>,
    defining_path: String,
    category: OriginTypeCategory,
    member_route: Vec<CustomTypeMemberRouteSegment>,
}

impl ModulePrivateNominalIdentity {
    pub(crate) fn new(
        module_origin: StableModuleOriginIdentity,
        defining_path: String,
        category: OriginTypeCategory,
    ) -> Self {
        Self {
            module_origin: module_origin.into(),
            defining_path,
            category,
            member_route: Vec::new(),
        }
    }

    pub(crate) fn with_member(&self, member: CustomTypeMemberRouteSegment) -> Self {
        let mut identity = self.clone();
        identity.member_route.push(member);
        identity
    }

    pub(crate) fn member_route(&self) -> &[CustomTypeMemberRouteSegment] {
        &self.member_route
    }

    pub(crate) fn category(&self) -> OriginTypeCategory {
        self.category
    }

    pub(crate) fn module_origin(&self) -> &StableModuleOriginIdentity {
        &self.module_origin
    }

    pub(crate) fn defining_path(&self) -> &str {
        &self.defining_path
    }
}

/// Builtin canonical type identity, including seeded scalar, `None` and predefined record identities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum CanonicalBuiltinType {
    Bool,
    Char,
    Range,
    None,
    Error,
    /// The predefined compile-time file value.
    File,
    /// The anonymous record declared by `File.metadata`.
    FileMetadata,
    /// Explicit-width builtin scalar or the `Byte` octet type.
    ///
    /// The width is part of the identity.
    FixedScalar(FixedScalar),
    /// Arbitrary-precision decimal identity at one canonical scale.
    ///
    /// `Dec` means scale zero and `Dec0` shares that identity; `Dec1`..`Dec256`
    /// carry their scale. Unlike the seeded scalars there is no per-scale seeded `TypeId`:
    /// consumers intern the scale lazily into their local environment.
    Number(NumberScale),
}

/// Binding-backed opaque external type identity.
///
/// WHAT: owned stable package origin/path and structured external symbol path. Never
/// `ExternalPackageId` or `ExternalTypeId` alone.
/// WHY: a binding-backed type is identified by both the package provenance and where it lives in
/// that package namespace, not by a build-local ID or path spelling alone. Two independently
/// built registries may use the same package and symbol paths for packages from different origins.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ExternalOpaqueTypeIdentity {
    package: StablePackageIdentity,
    symbol_path: ExternalSymbolPath,
}

impl ExternalOpaqueTypeIdentity {
    /// Construct the owned stable identity from a package identity and structured symbol path.
    ///
    /// Compiler-internal: only the projection owner builds these from a registry reverse lookup.
    pub(crate) fn new(package: StablePackageIdentity, symbol_path: ExternalSymbolPath) -> Self {
        Self {
            package,
            symbol_path,
        }
    }

    pub(crate) fn package(&self) -> &StablePackageIdentity {
        &self.package
    }

    pub(crate) fn symbol_path(&self) -> &ExternalSymbolPath {
        &self.symbol_path
    }
}

/// The stable origin of the generic declaration that owns one exported generic parameter.
///
/// WHAT: narrows the owning generic declaration to the legal exported generic-declaration
/// owners: free functions and nominal types (structs and choices). Constants, traits,
/// transparent aliases, receiver methods and synthetic trait `This` are not valid exported
/// generic declaration owners and are unrepresentable.
/// WHY: a generic parameter's cross-module identity must derive from its owning declaration's
/// stable origin, not from a donor-local `GenericParameterId`. Keeping the owner domain narrow
/// prevents a transparent alias, receiver method or constant from being mistaken for a generic
/// declaration. The two-case internal shape is the narrowest representation consistent with the
/// existing origin vocabulary: `OriginFunctionId` for free functions and `OriginTypeId` for
/// nominal types. The inner enum is private so no crate caller can bypass the validating
/// constructors.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct GenericDeclarationOrigin {
    inner: GenericDeclarationOriginInner,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum GenericDeclarationOriginInner {
    FreeFunction(OriginFunctionId),
    NominalType(OriginTypeId),
}

impl GenericDeclarationOrigin {
    /// Construct a nominal-type generic declaration origin, rejecting transparent aliases.
    ///
    /// Compiler-internal: only structs and choices declare generic parameters. A transparent
    /// alias is not a generic declaration owner and must not appear as one.
    pub(crate) fn nominal_type(origin: OriginTypeId) -> Result<Self, InfrastructureFailure> {
        match origin.category() {
            OriginTypeCategory::Custom
                if origin.member_route().is_empty() && origin.const_site().is_none() =>
            {
                Ok(Self {
                    inner: GenericDeclarationOriginInner::NominalType(origin),
                })
            }
            OriginTypeCategory::Custom => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a hidden Custom Type inherits generic parameters from its named declaration",
            )),
            OriginTypeCategory::TransparentAlias => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a transparent alias is not a valid exported generic declaration owner; only Custom Types declare generic parameters",
            )),
        }
    }

    /// Construct a free-function generic declaration origin, rejecting receiver methods.
    ///
    /// Compiler-internal: only free functions declare standalone exported generic parameters.
    /// A receiver method lives on its receiver type's surface and is not an independent generic
    /// declaration owner, so a `FunctionOriginKind::Receiver` origin must not appear here.
    pub(crate) fn free_function(origin: OriginFunctionId) -> Result<Self, InfrastructureFailure> {
        match origin.kind() {
            FunctionOriginKind::Free => Ok(Self {
                inner: GenericDeclarationOriginInner::FreeFunction(origin),
            }),
            FunctionOriginKind::Receiver(_) => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a receiver method is not a valid exported generic declaration owner; only free \
                 functions declare standalone generic parameters",
            )),
        }
    }

    /// Return the nominal declaration that owns this generic parameter list, when present.
    ///
    /// Generic receiver methods reuse the enclosing nominal's local parameter handles during
    /// generated materialisation. Free-function templates keep their own declaration-local
    /// parameter list instead.
    pub(crate) fn nominal_type_origin(&self) -> Option<&OriginTypeId> {
        match &self.inner {
            GenericDeclarationOriginInner::FreeFunction(_) => None,
            GenericDeclarationOriginInner::NominalType(origin) => Some(origin),
        }
    }
}

/// Owned, hashable, cross-build canonical identity for one exported generic parameter.
///
/// The owning declaration and its parameter position identify the slot. The authored spelling
/// travels with it for diagnostics only, including the trait spelling for a direct input.
#[derive(Clone, Debug)]
pub(crate) struct ExportedGenericParameterIdentity {
    declaration_origin: GenericDeclarationOrigin,
    position: u32,
    authored_name: String,
}

impl ExportedGenericParameterIdentity {
    /// Construct the stable identity for one exported generic parameter.
    ///
    /// The declaration origin excludes transparent aliases and receiver methods.
    pub(crate) fn new(
        declaration_origin: GenericDeclarationOrigin,
        position: u32,
        authored_name: String,
    ) -> Self {
        Self {
            declaration_origin,
            position,
            authored_name,
        }
    }

    /// The stable origin of the owning generic declaration.
    pub(crate) fn declaration_origin(&self) -> &GenericDeclarationOrigin {
        &self.declaration_origin
    }

    pub(crate) fn position(&self) -> u32 {
        self.position
    }

    pub(crate) fn authored_name(&self) -> &str {
        &self.authored_name
    }

    fn semantic_key(&self) -> (&GenericDeclarationOrigin, u32) {
        (&self.declaration_origin, self.position)
    }
}

impl PartialEq for ExportedGenericParameterIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.semantic_key() == other.semantic_key()
    }
}

impl Eq for ExportedGenericParameterIdentity {}

impl Hash for ExportedGenericParameterIdentity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.semantic_key().hash(state);
    }
}

impl PartialOrd for ExportedGenericParameterIdentity {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ExportedGenericParameterIdentity {
    fn cmp(&self, other: &Self) -> Ordering {
        self.semantic_key().cmp(&other.semantic_key())
    }
}

// ---------------------------------------------------------------------------
//  Canonical trait identity vocabulary
// ---------------------------------------------------------------------------

/// Owned, hashable, cross-build canonical identity for one trait.
///
/// WHAT: carries only stable, owned values. It distinguishes source-declared traits
/// (`Source(OriginTraitId)`) from compiler-owned core traits
/// (`Core(CanonicalCoreTraitIdentity)`). It never embeds `TraitId`, `StringId`,
/// `PathId`, `SourceId`, source location, rendered display name or a
/// `CoreTraitKind` registry handle.
/// WHY: cross-module generic bound surfaces must compare trait identities rather than
/// donor-local `TraitId` values. A source trait and a core trait with the same source
/// spelling are semantically distinct: the source trait's identity derives from its
/// owning module origin, while the core trait's identity is a stable compiler-owned
/// semantic classifier.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum CanonicalTraitIdentity {
    Source(OriginTraitId),
    Core(CanonicalCoreTraitIdentity),
    /// Artefact-scoped trait identity used only by generated requests and sidecars.
    /// Public-interface projection never constructs this variant.
    ModulePrivate(ModulePrivateTraitIdentity),
}

/// Stable identity for a private trait within one declaring module artefact.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ModulePrivateTraitIdentity {
    module_origin: StableModuleOriginIdentity,
    defining_path: String,
}

impl ModulePrivateTraitIdentity {
    pub(crate) fn new(module_origin: StableModuleOriginIdentity, defining_path: String) -> Self {
        Self {
            module_origin,
            defining_path,
        }
    }
}

/// Compiler-owned core trait canonical identity.
///
/// WHAT: models `Displayable` and cast traits exactly from the existing `CoreTraitKind`
/// facts, reusing `BuiltinCastTarget` and `BuiltinCastFallibility` from the builtins
/// cast-target owner rather than introducing a second core catalogue. It stores no
/// `TraitId`, `StringId`, path, source location or rendered name.
/// WHY: core traits are identified by their stable semantic classification, not by a
/// module-local `TraitId` or a source spelling. Two builds that register the same core
/// cast trait produce the same canonical identity regardless of `TraitId` allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum CanonicalCoreTraitIdentity {
    Displayable,
    Castable {
        target: BuiltinCastTarget,
        fallibility: BuiltinCastFallibility,
    },
}

/// A requester's applied type and demanded trait. This pair is part of the
/// generated instance key; the corresponding member selections stay in the
/// requester's preparation, not the provider's public interface.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct CanonicalEvidenceIdentity {
    target_type_identity: CanonicalTypeIdentity,
    trait_identity: CanonicalTraitIdentity,
}

impl CanonicalEvidenceIdentity {
    pub(crate) fn new(
        target_type_identity: CanonicalTypeIdentity,
        trait_identity: CanonicalTraitIdentity,
    ) -> Self {
        Self {
            target_type_identity,
            trait_identity,
        }
    }

    /// The canonical identity of the conformed trait.
    pub(crate) fn trait_identity(&self) -> &CanonicalTraitIdentity {
        &self.trait_identity
    }

    /// The canonical identity of the conforming target type.
    pub(crate) fn target_type_identity(&self) -> &CanonicalTypeIdentity {
        &self.target_type_identity
    }
}

// ---------------------------------------------------------------------------
//  Projection context
// ---------------------------------------------------------------------------

/// Find the named nominal owner and semantic member route of a registered hidden nominal.
///
/// Hidden paths are interned at the field path; variant payloads use a reserved variant
/// namespace and their variant name. Walk registered nominal ancestors, not rendered paths or
/// source positions. A named root has no member route and returns `None`.
pub(crate) fn custom_member_route(
    nominal_id: NominalTypeId,
    type_environment: &TypeEnvironment,
    paths: &PathInternerFork,
    strings: &StringTable,
) -> Option<(NominalTypeId, Vec<CustomTypeMemberRouteSegment>)> {
    let mut current = nominal_id;
    let mut segments = Vec::new();
    loop {
        let path = *type_environment.nominal_path_by_id(current)?;
        let field = paths.component(path)?;
        let parent = paths.parent(path)?;
        if let Some(owner) = type_environment.nominal_id_for_path(&parent) {
            segments.push(CustomTypeMemberRouteSegment::CommonField(
                strings.resolve(field).to_owned(),
            ));
            current = owner;
            continue;
        }
        let Some(namespace) = paths.parent(parent) else {
            break;
        };
        let Some(namespace_component) = paths.component(namespace) else {
            break;
        };
        if strings.resolve(namespace_component) != VARIANT_NAMESPACE {
            break;
        }
        let Some(owner_path) = paths.parent(namespace) else {
            break;
        };
        let Some(owner) = type_environment.nominal_id_for_path(&owner_path) else {
            break;
        };
        let variant = paths.component(parent)?;
        segments.push(CustomTypeMemberRouteSegment::VariantField {
            variant: strings.resolve(variant).to_owned(),
            field: strings.resolve(field).to_owned(),
        });
        current = owner;
    }
    if segments.is_empty() {
        return None;
    }
    segments.reverse();
    Some((current, segments))
}

/// Resolves a module-local `NominalTypeId` to its stable source-nominal `OriginTypeId`.
///
/// WHAT: the projection receives this resolver so it can map source nominal struct/choice types
/// to their stable cross-module origin without embedding donor-local `NominalTypeId` values in
/// the canonical identity.
/// WHY: a missing source nominal origin is an `InfrastructureFailure`, never a silently omitted fact. The
/// resolver is supplied by the public semantic surface projection owner, not by the projection
/// itself. For focused tests a simple map-backed implementation is sufficient.
pub(crate) trait NominalOriginResolver {
    /// Returns the stable origin identity for a module-local nominal, or an `InfrastructureFailure` when
    /// the nominal has no exported origin.
    fn resolve_nominal_origin(
        &self,
        nominal_id: NominalTypeId,
    ) -> Result<OriginTypeId, InfrastructureFailure>;
}

/// Resolves a module-local `GenericParameterId` to its stable exported generic-parameter
/// identity.
///
/// WHAT: the projection receives this resolver so it can map an exported generic parameter to
/// its stable cross-module identity without embedding donor-local `GenericParameterId` values
/// in the canonical identity.
/// WHY: a missing exported generic-parameter identity is an `InfrastructureFailure`, never a silently
/// omitted fact or a guess from the parameter name alone. The resolver is supplied by the
/// public semantic surface projection owner, not by the projection itself. For focused tests a
/// simple map-backed implementation is sufficient.
pub(crate) trait GenericParameterOriginResolver {
    /// Returns the stable exported identity for a module-local generic parameter, or a
    /// `InfrastructureFailure` when the parameter has no exported origin.
    fn resolve_generic_parameter_origin(
        &self,
        parameter_id: GenericParameterId,
    ) -> Result<ExportedGenericParameterIdentity, InfrastructureFailure>;
}

/// Explicit context for projecting a `TypeId` into a canonical identity.
///
/// WHAT: carries the source-nominal origin resolver, the generic-parameter origin resolver and
/// the external package registry. All three are borrowed for the duration of the projection.
/// WHY: keeps the projection function's signature narrow and explicit about its three external
/// dependencies. The projection itself owns no state.
#[derive(Clone, Copy)]
pub(crate) struct CanonicalTypeProjectionContext<'a> {
    nominal_origins: &'a dyn NominalOriginResolver,
    generic_parameter_origins: &'a dyn GenericParameterOriginResolver,
    external_registry: &'a ExternalPackageRegistry,
    registered_types: Option<&'a TypeEnvironment>,
}

impl<'a> CanonicalTypeProjectionContext<'a> {
    /// Construct the projection context from its three borrowed dependencies.
    ///
    /// Compiler-internal: the public semantic surface projection owner builds this once per
    /// module compilation. Focused tests build it directly.
    pub(crate) fn new(
        nominal_origins: &'a dyn NominalOriginResolver,
        generic_parameter_origins: &'a dyn GenericParameterOriginResolver,
        external_registry: &'a ExternalPackageRegistry,
    ) -> Self {
        Self {
            nominal_origins,
            generic_parameter_origins,
            external_registry,
            registered_types: None,
        }
    }

    /// Borrow the stable registrations from an earlier snapshot of the same type arena.
    pub(crate) fn with_registered_types(mut self, types: &'a TypeEnvironment) -> Self {
        self.registered_types = Some(types);
        self
    }

    fn registered_identity<'types>(
        &'types self,
        types: &'types TypeEnvironment,
        id: TypeId,
    ) -> Option<&'types CanonicalTypeIdentity> {
        types
            .canonical_identity_for_type_id(id)
            .or_else(|| self.registered_types?.canonical_identity_for_type_id(id))
    }

    /// The nominal origin resolver used to map `NominalTypeId` to stable `OriginTypeId`.
    pub(crate) fn nominal_origins(&self) -> &dyn NominalOriginResolver {
        self.nominal_origins
    }

    /// The generic-parameter origin resolver used to map `GenericParameterId` to stable
    /// `ExportedGenericParameterIdentity`.
    ///
    /// WHAT: lets the public type-surface projection owner project each exported generic
    /// parameter list entry in declaration-local order through the same total resolver that
    /// already backs open-parameter canonical type projection, without reconstructing identity
    /// from name or position a second time.
    pub(crate) fn generic_parameter_origins(&self) -> &dyn GenericParameterOriginResolver {
        self.generic_parameter_origins
    }
}

// ---------------------------------------------------------------------------
//  Projection
// ---------------------------------------------------------------------------

/// Measures the expanded tree for a local type DAG without building that tree. The memo counts
/// each repeated edge but examines the underlying type only once per requester environment.
pub(crate) struct CanonicalTypeProjectionSizes<'a> {
    types: &'a TypeEnvironment,
    context: CanonicalTypeProjectionContext<'a>,
    measured: FxHashMap<TypeId, usize>,
    pending: Vec<ProjectionSizeFrame<'a>>,
}

struct ProjectionSizeFrame<'a> {
    type_id: TypeId,
    definition: &'a TypeDefinition,
    next_child: usize,
    nodes: usize,
}

impl<'a> CanonicalTypeProjectionSizes<'a> {
    pub(crate) fn new(
        types: &'a TypeEnvironment,
        context: CanonicalTypeProjectionContext<'a>,
    ) -> Self {
        Self {
            types,
            context,
            measured: Default::default(),
            pending: Vec::new(),
        }
    }

    pub(crate) fn measure(
        &mut self,
        type_id: TypeId,
        limit: usize,
    ) -> Result<Option<usize>, InfrastructureFailure> {
        self.pending.clear();
        let mut next = Some(type_id);
        let mut nodes = 0;
        loop {
            if let Some(type_id) = next {
                // Every suspended ancestor and the current node need at least one slot.
                if self.pending.len() >= limit {
                    return Ok(None);
                }
                nodes = if let Some(&nodes) = self.measured.get(&type_id) {
                    nodes
                } else if let Some(identity) = self.context.registered_identity(self.types, type_id)
                {
                    let nodes = identity.node_count();
                    if nodes > 1 {
                        self.measured.insert(type_id, nodes);
                    }
                    nodes
                } else {
                    let definition = projection_definition(self.types, type_id)?;
                    if let Some(child) = projection_child(definition, 0) {
                        self.pending.push(ProjectionSizeFrame {
                            type_id,
                            definition,
                            next_child: 1,
                            nodes: 1,
                        });
                        next = Some(child);
                        continue;
                    }
                    1
                };
            }

            let Some(parent) = self.pending.last_mut() else {
                return Ok((nodes <= limit).then_some(nodes));
            };
            parent.nodes = parent.nodes.saturating_add(nodes);
            if parent.nodes > limit {
                return Ok(None);
            }
            if let Some(child) = projection_child(parent.definition, parent.next_child) {
                parent.next_child += 1;
                next = Some(child);
            } else {
                nodes = parent.nodes;
                self.measured.insert(parent.type_id, nodes);
                self.pending.pop();
                next = None;
            }
        }
    }

    pub(crate) fn project(
        &self,
        type_id: TypeId,
    ) -> Result<CanonicalTypeIdentity, InfrastructureFailure> {
        project_type_id_to_canonical_identity(type_id, self.types, &self.context)
    }
}

/// These are the same structural edges the projector owns. Nominal definitions are leaves:
/// only an applied type's ordered arguments, not the nominal's fields, enter a canonical tree.
fn projection_child(definition: &TypeDefinition, index: usize) -> Option<TypeId> {
    match definition {
        TypeDefinition::Constructed(constructed) => constructed.arguments.get(index).copied(),
        TypeDefinition::GenericInstance(instance) => instance.arguments.get(index).copied(),
        TypeDefinition::Function(function) => {
            if let Some(parameter) = function.parameters.get(index) {
                return Some(parameter.type_id);
            }
            let returns = function.return_contract.ordinary()?;
            let index = index - function.parameters.len();
            if index == returns.success().len() {
                returns.error()
            } else {
                returns.success().get(index).copied()
            }
        }
        TypeDefinition::Builtin(_)
        | TypeDefinition::Custom(_)
        | TypeDefinition::External(_)
        | TypeDefinition::GenericParameter(_) => None,
    }
}

fn projection_definition(
    types: &TypeEnvironment,
    type_id: TypeId,
) -> Result<&TypeDefinition, InfrastructureFailure> {
    types.get(type_id).ok_or_else(|| {
        InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
            "canonical type projection received an unregistered TypeId({}); the TypeEnvironment \
             has no definition for it, so this is an internal invariant violation",
            type_id.0
        ))
    })
}

/// Projects a module-local `TypeId` into a canonical cross-module type identity.
///
/// WHAT: reads the `TypeDefinition` for `type_id` from `type_environment`, resolves source
/// nominal origins through the context, resolves exported generic parameters through the
/// generic-parameter origin resolver, resolves binding-backed opaque types through the external
/// registry, and recursively projects constructed and generic-instance arguments.
/// WHY: this is the single owner of the `TypeId -> CanonicalTypeIdentity` conversion. It
/// returns `InfrastructureFailure` for every incomplete or unsupported state instead of returning
/// `None`, using a sentinel, guessing from rendered names or panicking.
///
/// The following states return `InfrastructureFailure` with precise invariant context:
/// - missing source nominal origin (the nominal has no exported `OriginTypeId`)
/// - missing exported generic-parameter identity (the `GenericParameterId` has no resolver entry)
/// - missing external stable identity (the `ExternalTypeId` was never registered)
/// - tuple and other internal-only constructed shapes
/// - malformed arity (wrong argument count for a builtin constructor or a generic instance)
///
/// Transparent aliases are transparent: if the `TypeEnvironment` ever stores an alias, the
/// projection follows its resolved target `TypeId` and does not manufacture an alias variant.
/// Exported generic parameters project through the generic-parameter origin resolver so open
/// exported type shapes recurse through the same single projection path as closed types.
pub(crate) fn project_type_id_to_canonical_identity(
    type_id: TypeId,
    type_environment: &TypeEnvironment,
    context: &CanonicalTypeProjectionContext,
) -> Result<CanonicalTypeIdentity, InfrastructureFailure> {
    if let Some(identity) = context.registered_identity(type_environment, type_id) {
        return Ok(identity.clone());
    }

    match projection_definition(type_environment, type_id)? {
        TypeDefinition::Builtin(builtin) => Ok(CanonicalTypeIdentity::Builtin(
            canonical_builtin_for_key(builtin.key),
        )),
        TypeDefinition::Custom(def) => {
            let origin = context
                .nominal_origins
                .resolve_nominal_origin(def.id)
                .map_err(|error| {
                    let kind = if def.has_variants() { "choice" } else { "struct" };
                    InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                        "canonical type projection could not resolve a source-nominal origin for \
                         {kind} NominalTypeId({}): {error_msg}",
                        def.id.0,
                        error_msg = error.message
                    ))
                })?;
            Ok(CanonicalTypeIdentity::SourceNominal(origin))
        }
        TypeDefinition::External(def) => {
            let (package, symbol_path) = context
                .external_registry
                .resolve_type_package_and_symbol_path(def.type_id)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        format!(
                            "canonical type projection could not resolve a stable package/symbol \
                         identity for ExternalTypeId({}); the type was not registered through \
                         the single registration path, so this is an inconsistent-registry \
                         invariant",
                            def.type_id.0
                        ),
                    )
                })?;
            Ok(CanonicalTypeIdentity::ExternalOpaque(
                ExternalOpaqueTypeIdentity::new(package, symbol_path.clone()),
            ))
        }
        TypeDefinition::Constructed(constructed) => {
            project_constructed(constructed, type_environment, context)
        }
        TypeDefinition::GenericInstance(instance) => {
            project_generic_instance(instance, type_environment, context)
        }
        TypeDefinition::Function(function) => {
            let project =
                |type_id| project_type_id_to_canonical_identity(type_id, type_environment, context);
            let parameters = function
                .parameters
                .iter()
                .map(|parameter| project(parameter.type_id))
                .collect::<Result<_, _>>()?;
            let returns = function
                .return_contract
                .ordinary()
                .map(|returns| {
                    Ok::<_, InfrastructureFailure>(CanonicalFunctionReturns {
                        success: returns
                            .success()
                            .iter()
                            .map(|&type_id| project(type_id))
                            .collect::<Result<_, _>>()?,
                        error: returns.error().map(project).transpose()?,
                    })
                })
                .transpose()?;
            Ok(CanonicalTypeIdentity::Function(Box::new(
                CanonicalFunctionIdentity {
                    parameters,
                    returns,
                },
            )))
        }
        TypeDefinition::GenericParameter(parameter) => {
            let identity = context
                .generic_parameter_origins
                .resolve_generic_parameter_origin(parameter.id)
                .map_err(|error| {
                    InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                        "canonical type projection could not resolve an exported generic-parameter identity for GenericParameterId({}): {error_msg}",
                        parameter.id.0,
                        error_msg = error.message
                    ))
                })?;
            Ok(CanonicalTypeIdentity::GenericParameter(identity))
        }
    }
}

/// Maps a builtin scalar key to its canonical builtin identity.
///
/// WHAT: the single owner of `BuiltinTypeKey -> CanonicalBuiltinType`.
/// WHY: generated blueprints, sidecar publication and import projection all need this mapping and
///      must agree, so they call this function instead of keeping private copies.
pub(crate) fn canonical_builtin_for_key(key: BuiltinTypeKey) -> CanonicalBuiltinType {
    match key {
        BuiltinTypeKey::Bool => CanonicalBuiltinType::Bool,
        BuiltinTypeKey::Char => CanonicalBuiltinType::Char,
        BuiltinTypeKey::Range => CanonicalBuiltinType::Range,
        BuiltinTypeKey::None => CanonicalBuiltinType::None,
        BuiltinTypeKey::Number(scale) => CanonicalBuiltinType::Number(scale),
        BuiltinTypeKey::FixedScalar(scalar) => CanonicalBuiltinType::FixedScalar(scalar),
    }
}

/// Maps a canonical builtin identity back to its `BuiltinTypeKey` shape.
///
/// WHAT: the pure inverse of [`canonical_builtin_for_key`], the one owner of
///       `CanonicalBuiltinType -> BuiltinTypeKey`.
/// WHY: environments resolve canonical builtin identities through their `builtin_ids` key map
///      instead of a second identity-to-seeded-id table. Seeded scalars always have an entry;
///      `Dec` scales appear once a consumer interned that scale.
///
/// Returns `None` for a predefined record, which is an ordinary nominal rather than a keyed builtin.
pub(crate) fn builtin_key_for_canonical_builtin(
    builtin: CanonicalBuiltinType,
) -> Option<BuiltinTypeKey> {
    Some(match builtin {
        CanonicalBuiltinType::Bool => BuiltinTypeKey::Bool,
        CanonicalBuiltinType::Char => BuiltinTypeKey::Char,
        CanonicalBuiltinType::Range => BuiltinTypeKey::Range,
        CanonicalBuiltinType::None => BuiltinTypeKey::None,
        CanonicalBuiltinType::Number(scale) => BuiltinTypeKey::Number(scale),
        CanonicalBuiltinType::FixedScalar(scalar) => BuiltinTypeKey::FixedScalar(scalar),
        CanonicalBuiltinType::Error
        | CanonicalBuiltinType::File
        | CanonicalBuiltinType::FileMetadata => return None,
    })
}

/// Interns a canonical builtin identity into the consumer environment.
///
/// WHAT: the one mutating owner of `CanonicalBuiltinType -> consumer-local TypeId`.
/// WHY: import projection and generated materialisation interning each have to name the
///      consumer-local `TypeId` again; seeded identities resolve through the deterministic
///      seeded layout, while `Dec` scales intern lazily into the given environment so
///      every consumer share of one scale keeps one local `TypeId`.
///
/// Returns `None` for a predefined record, which is an ordinary nominal materialised by a real
/// compilation, so its `TypeId` must come from the declaring environment.
pub(crate) fn intern_canonical_builtin(
    builtin: CanonicalBuiltinType,
    type_environment: &mut TypeEnvironment,
) -> Option<TypeId> {
    let key = builtin_key_for_canonical_builtin(builtin)?;
    Some(type_environment.intern_builtin_key(key))
}

/// Projects a constructed type, validating exact arity for each builtin constructor.
fn project_constructed(
    constructed: &crate::compiler_frontend::datatypes::definitions::ConstructedTypeDefinition,
    type_environment: &TypeEnvironment,
    context: &CanonicalTypeProjectionContext,
) -> Result<CanonicalTypeIdentity, InfrastructureFailure> {
    let arguments = constructed.arguments.as_ref();
    match &constructed.constructor {
        TypeConstructor::Builtin(BuiltinTypeConstructor::Collection { fixed_capacity }) => {
            let [element_id] = arguments else {
                return Err(malformed_arity_error("collection", 1, arguments.len()));
            };
            let element =
                project_type_id_to_canonical_identity(*element_id, type_environment, context)?;
            Ok(CanonicalTypeIdentity::Collection {
                element: Box::new(element),
                fixed_capacity: *fixed_capacity,
            })
        }
        TypeConstructor::Builtin(BuiltinTypeConstructor::Option) => {
            let [inner_id] = arguments else {
                return Err(malformed_arity_error("option", 1, arguments.len()));
            };
            let inner =
                project_type_id_to_canonical_identity(*inner_id, type_environment, context)?;
            Ok(CanonicalTypeIdentity::Option(Box::new(inner)))
        }
        TypeConstructor::Builtin(BuiltinTypeConstructor::OrderedMap) => {
            let [key_id, value_id] = arguments else {
                return Err(malformed_arity_error("ordered map", 2, arguments.len()));
            };
            let key = project_type_id_to_canonical_identity(*key_id, type_environment, context)?;
            let value =
                project_type_id_to_canonical_identity(*value_id, type_environment, context)?;
            Ok(CanonicalTypeIdentity::OrderedMap {
                key: Box::new(key),
                value: Box::new(value),
            })
        }
    }
}

/// Projects a generic instance, validating that the argument count matches the base nominal's
/// declared generic parameter count.
fn project_generic_instance(
    instance: &crate::compiler_frontend::datatypes::definitions::GenericInstanceDefinition,
    type_environment: &TypeEnvironment,
    context: &CanonicalTypeProjectionContext,
) -> Result<CanonicalTypeIdentity, InfrastructureFailure> {
    let expected_arity = validate_generic_instance_base_arity(instance.base, type_environment)?;
    let base_type_id = type_environment
        .type_id_for_nominal_id(instance.base)
        .ok_or_else(|| {
            InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                "canonical type projection could not resolve a TypeId for generic-instance base NominalTypeId({})",
                instance.base.0,
            ))
        })?;
    let private_base = match context.registered_identity(type_environment, base_type_id) {
        Some(CanonicalTypeIdentity::SourceNominal(origin)) => Some(Ok(origin.clone())),
        Some(CanonicalTypeIdentity::ModulePrivateNominal(_)) => None,
        Some(identity) => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("canonical generic-instance base has non-nominal identity {identity:?}",),
            ));
        }
        None => Some(
            context
                .nominal_origins
                .resolve_nominal_origin(instance.base),
        ),
    };

    if instance.arguments.len() != expected_arity {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "canonical type projection found a malformed generic-instance arity: \
             NominalTypeId({}) declares {expected_arity} generic parameters but the instance \
             carries {} concrete arguments",
                instance.base.0,
                instance.arguments.len()
            ),
        ));
    }

    let mut projected_arguments = Vec::with_capacity(instance.arguments.len());
    for argument_id in instance.arguments.iter() {
        let projected =
            project_type_id_to_canonical_identity(*argument_id, type_environment, context)?;
        projected_arguments.push(projected);
    }

    let arguments = projected_arguments.into_boxed_slice();
    if let Some(base_origin) = private_base {
        return Ok(CanonicalTypeIdentity::GenericInstance {
            base: base_origin.map_err(|error| {
                InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                    "canonical type projection could not resolve a source-nominal origin for generic-instance base NominalTypeId({}): {error_msg}",
                    instance.base.0,
                    error_msg = error.message,
                ))
            })?,
            arguments,
        });
    }
    let Some(CanonicalTypeIdentity::ModulePrivateNominal(base)) =
        context.registered_identity(type_environment, base_type_id)
    else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "canonical private generic-instance base lost its private nominal identity",
        ));
    };
    Ok(CanonicalTypeIdentity::ModulePrivateGenericInstance {
        base: base.clone(),
        arguments,
    })
}

/// Validates the generic-instance base and returns its declared generic parameter count.
///
/// WHAT: rejects an unknown/missing nominal base, a struct or choice base whose
/// `generic_parameters` is `None` (even when the instance carries zero arguments), and a
/// referenced generic parameter list missing from `TypeEnvironment`.
/// WHY: a generic instance must be built from a nominal that actually declares a complete
/// generic parameter list. The previous silent `0` fallback let a zero-argument instance of a
/// non-generic nominal project as if it were a legal concrete instance.
fn validate_generic_instance_base_arity(
    nominal_id: NominalTypeId,
    type_environment: &TypeEnvironment,
) -> Result<usize, InfrastructureFailure> {
    let Some(definition) = type_environment.custom_type_definition(nominal_id) else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "canonical type projection found a generic-instance base NominalTypeId({}) that \
                 is neither a registered struct nor a choice; a generic instance must be built \
                 from a known nominal base",
                nominal_id.0
            ),
        ));
    };
    let kind = if definition.has_variants() {
        "choice"
    } else {
        "struct"
    };
    let list_id = definition.generic_parameters.ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "canonical type projection found a generic instance of {kind} \
             NominalTypeId({}) whose generic parameter list is absent; a generic instance \
             requires a base that actually declares generic parameters",
                nominal_id.0
            ),
        )
    })?;

    let list = type_environment
        .generic_parameters(list_id)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "canonical type projection found a generic instance of {kind} \
             NominalTypeId({}) whose declared generic parameter list \
             GenericParameterListId({}) is missing from the TypeEnvironment",
                    nominal_id.0, list_id.0
                ),
            )
        })?;

    Ok(list.parameters.len())
}

/// Constructs an `InfrastructureFailure` for a malformed constructed-type arity.
fn malformed_arity_error(
    constructor_name: &str,
    expected: usize,
    actual: usize,
) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        format!(
            "canonical type projection found a malformed {constructor_name} arity: expected \
         {expected} argument(s) but the constructed type carries {actual}"
        ),
    )
}
