//! Compiler-owned builder root-slot contract.
//!
//! WHAT: the statically registered typed destinations a builder exposes for direct top-level
//!       const contributions, plus the destination vocabulary carried by the const-fragment
//!       handoff.
//! WHY: the frontend must type and validate direct root `[in name: ...]` and `[in name, value]`
//!      supplies without depending on a project builder, arbitrary callbacks or builder-specific
//!      names. A builder declares each destination once through its surface; the compiler treats
//!      the mapping as read-only input. The vocabulary names no root role, so other roots can
//!      reuse it.

use crate::builder_surface::PackageOrigin;
use crate::compiler_frontend::builtins::record_types::is_reserved_builtin_symbol;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::headers::parse_file_headers::TopLevelConstFragment;
use crate::compiler_frontend::semantic_identity::{PublicExportRoute, StablePackageIdentity};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, compiler_owned_name, naming_violation,
};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use moth_lexical::identifier::{is_identifier, is_reserved_user_name};
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use moth_lexical::words::classify_source_word;
use std::borrow::{Borrow, Cow};
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;
use std::sync::Arc;

/// One statically known named destination registered by the active builder.
///
/// WHAT: owns the authored destination name so it stays stable across module string-table merges.
/// WHY: fragment metadata outlives the module-local `StringTable`; a donor-local `StringId` would
///      name a different string after publication.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BuilderRootSlotName(Arc<str>);

impl BuilderRootSlotName {
    pub(crate) fn new(name: impl Into<Arc<str>>) -> Self {
        Self(name.into())
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for BuilderRootSlotName {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for BuilderRootSlotName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// One type exported by a source package which the builder ships.
///
/// WHAT: the stable package identity, the public route under its root facade and the export name.
/// WHY: a builder registers its surface before any package compiles, so it can name a receiving
///      type only by how the package publishes it. The module's provider binding supplies the
///      nominal or alias behind the name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageTypeExport {
    package: StablePackageIdentity,
    route: PublicExportRoute,
    name: Arc<str>,
}

impl PackageTypeExport {
    /// Names `name` under `route` of the package registered at `package_prefix`.
    ///
    /// An empty route is the package's root surface.
    pub(crate) fn new(
        origin: PackageOrigin,
        package_prefix: &str,
        route: &str,
        name: impl Into<Arc<str>>,
    ) -> Self {
        Self {
            package: StablePackageIdentity::source_package(origin, package_prefix),
            route: PublicExportRoute::from_canonical_spelling(route.to_owned()),
            name: name.into(),
        }
    }

    pub(crate) fn package(&self) -> &StablePackageIdentity {
        &self.package
    }

    /// The key under which the package registers and completes.
    pub(crate) fn package_prefix(&self) -> Cow<'_, str> {
        self.package.source_package_key()
    }

    pub(crate) fn route(&self) -> &PublicExportRoute {
        &self.route
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

/// The type a destination receives, described without any module's `TypeId`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RootSlotType {
    /// `String`.
    Text,
    Bool,
    Char,
    FixedScalar(FixedScalar),
    Decimal(NumberScale),
    Optional(Box<RootSlotType>),
    /// A growable collection `[T]`.
    Collection(Box<RootSlotType>),
    /// A record, choice or type alias exported by a builder-shipped source package.
    Exported(PackageTypeExport),
}

impl RootSlotType {
    /// The package export this shape is built from, if it names one.
    pub(crate) fn exported_type(&self) -> Option<&PackageTypeExport> {
        match self {
            Self::Exported(export) => Some(export),
            Self::Optional(inner) | Self::Collection(inner) => inner.exported_type(),
            _ => None,
        }
    }

    /// The canonical type of this shape inside one module's environment.
    ///
    /// `exported` holds the exports this module bound. A shape built from any other export has no
    /// type here, because the module never demanded its package.
    pub(crate) fn type_id(
        &self,
        destination: &BuilderRootSlotName,
        environment: &mut TypeEnvironment,
        exported: &[(PackageTypeExport, TypeId)],
    ) -> Result<Option<TypeId>, InfrastructureFailure> {
        Ok(Some(match self {
            Self::Text => builtin_type_ids::STRING,
            Self::Bool => environment.builtins().bool,
            Self::Char => environment.builtins().char,
            Self::FixedScalar(scalar) => builtin_type_ids::fixed_scalar(*scalar),
            Self::Decimal(scale) => environment.intern_number(*scale),
            Self::Optional(inner) => {
                let Some(inner) = inner.type_id(destination, environment, exported)? else {
                    return Ok(None);
                };
                // Surface validation can't see through an exported alias.
                if environment.is_option(inner) {
                    return Err(InfrastructureFailure::invalid_builder_definition(
                        CompilerStage::AstConstruction,
                        format!(
                            "Builder root slot '{destination}' declares an optional of an exported optional alias."
                        ),
                    ));
                }
                environment.intern_option(inner)
            }
            Self::Collection(element) => {
                let Some(element) = element.type_id(destination, environment, exported)? else {
                    return Ok(None);
                };
                environment.intern_collection(element, None)
            }
            Self::Exported(export) => {
                return Ok(exported
                    .iter()
                    .find(|(bound, _)| bound == export)
                    .map(|(_, type_id)| *type_id));
            }
        }))
    }

    fn has_nested_optional(&self) -> bool {
        match self {
            Self::Optional(inner) => {
                matches!(**inner, Self::Optional(_)) || inner.has_nested_optional()
            }
            Self::Collection(element) => element.has_nested_optional(),
            _ => false,
        }
    }
}

/// How one entry's supplies reach a destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootSlotSupply {
    /// Every supply adds its content, in source order.
    Collect,
    /// At most one supply per entry, which is the whole value.
    Value,
}

/// The complete typed contract of one destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootSlotContract {
    pub(crate) received: RootSlotType,
    pub(crate) supply: RootSlotSupply,
    /// Whether an entry selected for output must supply this destination.
    pub(crate) required: bool,
}

impl RootSlotContract {
    /// A destination which collects text and may be left empty.
    pub fn collected_text() -> Self {
        Self {
            received: RootSlotType::Text,
            supply: RootSlotSupply::Collect,
            required: false,
        }
    }

    /// Accepts at most one whole value per selected entry.
    pub fn value(received: RootSlotType) -> Self {
        Self {
            received,
            supply: RootSlotSupply::Value,
            required: false,
        }
    }

    /// Collects elements from successive inserts in source order.
    ///
    /// Unlike a single collection value, the sequence can have several contributors.
    pub fn sequence(element: RootSlotType) -> Self {
        Self {
            received: RootSlotType::Collection(Box::new(element)),
            supply: RootSlotSupply::Collect,
            required: false,
        }
    }

    /// Requires a supply in each entry selected for output, not in dormant entries.
    #[must_use]
    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }
}

/// Immutable destinations registered by the active builder.
///
/// WHAT: a compact ordered name-to-contract mapping. Registration happens while a builder defines
///       its surface; surface validation checks it once and compilation only reads it.
/// WHY: top-level named contributions are a deliberately shallow, builder-owned contract. The
///      ordered map gives deterministic diagnostics without a registry or callback engine.
#[derive(Clone, Debug, Default)]
pub struct BuilderRootSlotSchema {
    slots: BTreeMap<BuilderRootSlotName, RootSlotContract>,
    /// Repeated registrations, kept until surface validation rejects them.
    duplicates: Vec<BuilderRootSlotName>,
}

impl BuilderRootSlotSchema {
    pub(crate) fn register(&mut self, name: impl Into<Arc<str>>, contract: RootSlotContract) {
        match self.slots.entry(BuilderRootSlotName::new(name)) {
            Entry::Vacant(entry) => {
                entry.insert(contract);
            }
            Entry::Occupied(entry) => self.duplicates.push(entry.key().clone()),
        }
    }

    /// Reject unaddressable names, repeated registrations and shapes no root can receive.
    pub(crate) fn validate(&self) -> Result<(), String> {
        if let Some(name) = self.duplicates.first() {
            return Err(format!(
                "Builder root slot {:?} is registered more than once.",
                name.as_str()
            ));
        }
        for (name, contract) in &self.slots {
            let name = name.as_str();
            // `_` is a wildcard token. `in` accepts symbols even when declaration naming policy
            // reserves their spelling, so use exact source-word classification rather than that
            // policy.
            let is_symbol = |name: &str| {
                name != "_" && is_identifier(name) && classify_source_word(name).is_none()
            };
            if !is_symbol(name) {
                return Err(format!(
                    "Builder root slot {name:?} is not an addressable source symbol."
                ));
            }
            if let Some(export) = contract.received.exported_type()
                && (naming_violation(export.name(), IdentifierNamingKind::TypeLike).is_some()
                    || is_reserved_user_name(export.name())
                    || is_reserved_builtin_symbol(export.name())
                    || compiler_owned_name(export.name()).is_some())
            {
                return Err(format!(
                    "Builder root slot {name:?} names an invalid type export {:?}.",
                    export.name()
                ));
            }
            let collects = contract.supply == RootSlotSupply::Collect;
            if collects
                && !matches!(
                    contract.received,
                    RootSlotType::Text | RootSlotType::Collection(_)
                )
            {
                return Err(format!(
                    "Builder root slot {name:?} collects content, so it must receive text or a collection."
                ));
            }
            if contract.received.has_nested_optional() {
                return Err(format!(
                    "Builder root slot {name:?} declares an optional of an optional."
                ));
            }
        }
        Ok(())
    }

    /// The package exports which one module's direct root inserts receive.
    ///
    /// Each export appears once, at the first key which needs it.
    pub(crate) fn demanded_exports<'slots>(
        &'slots self,
        fragments: &[TopLevelConstFragment],
        strings: &StringTable,
    ) -> Vec<(&'slots PackageTypeExport, SourceSpan)> {
        let mut demanded: Vec<(&PackageTypeExport, SourceSpan)> = Vec::new();
        for insert in fragments.iter().filter_map(|fragment| fragment.root_insert) {
            let Some(export) = self.exported_type(strings.resolve(insert.name)) else {
                continue;
            };
            if !demanded.iter().any(|(bound, _)| *bound == export) {
                demanded.push((export, insert.span));
            }
        }
        demanded
    }

    /// Whether the destination `name` receives a package export.
    pub(crate) fn receives_export(&self, name: &str) -> bool {
        self.exported_type(name).is_some()
    }

    fn exported_type(&self, destination: &str) -> Option<&PackageTypeExport> {
        self.slots.get(destination)?.received.exported_type()
    }

    /// Required destinations which none of one entry's fragments supply, in name order.
    pub(crate) fn missing_required<'a>(
        &self,
        supplied: impl Iterator<Item = &'a ConstFragmentDestination> + Clone,
    ) -> Vec<BuilderRootSlotName> {
        self.slots
            .iter()
            .filter(|(name, contract)| {
                contract.required
                    && !supplied.clone().any(|destination| {
                        matches!(destination, ConstFragmentDestination::Named(supplied) if supplied == *name)
                    })
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Resolve an authored destination to its stable name and receiving contract.
    pub(crate) fn resolve(&self, name: &str) -> Option<(&BuilderRootSlotName, &RootSlotContract)> {
        self.slots.get_key_value(name)
    }

    /// Registered destinations in deterministic order.
    pub(crate) fn iter(
        &self,
    ) -> impl Iterator<Item = (&BuilderRootSlotName, &RootSlotContract)> + '_ {
        self.slots.iter()
    }
}

/// Destination of one ordered top-level const fragment.
///
/// WHAT: distinguishes the default body lane from a builder-registered named destination.
/// WHY: builders merge body fragments into rendered output, while named fragments must stay in
///      the module artefact for builder interpretation without appearing in the body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConstFragmentDestination {
    /// The ordinary default body destination.
    Body,
    /// One named destination registered by the active builder.
    Named(BuilderRootSlotName),
}

impl ConstFragmentDestination {
    pub(crate) fn is_body(&self) -> bool {
        matches!(self, Self::Body)
    }
}
