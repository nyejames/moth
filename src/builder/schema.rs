//! Logical types reachable through a typed contribution, never the module's private inventory.
//!
//! The declared shape and a selected value answer different questions. In particular a choice
//! lists all alternatives even if only one is present in this build. A declaration site uses its
//! own source domain, not the source that contributed a value of that type.

use super::static_content::ValueGraph;
use super::{CompiledProject, Error, FixedScalar, NumberScale, StaticValue};
use crate::compiler_frontend::builtins::casts::traits::{
    builtin_cast_trait_name, core_cast_trait_for_target_and_fallibility,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalCoreTraitIdentity, CanonicalTraitIdentity, CanonicalTypeIdentity,
};
use crate::compiler_frontend::datatypes::generic_parameters::GenericLimit;
use crate::compiler_frontend::public_interface::{
    PublicChoiceVariantSurface, PublicCustomSemantics, PublicFieldTypeSlot,
    PublicGenericParameterSurface,
};
use crate::compiler_frontend::semantic_identity::{OriginTypeId, StablePackageIdentity};
use crate::compiler_frontend::source::{SourceDatabase, SourceSpan};
use std::ops::Range;
use std::path::Path;
use std::ptr;

/// A location in the compilation's original source snapshot. Byte offsets are zero based;
/// the end is exclusive. Paths are for diagnostics, not durable application IDs.
#[derive(Clone, Copy)]
pub struct SourceSite<'project> {
    project: &'project CompiledProject,
    sources: &'project SourceDatabase,
    span: SourceSpan,
}

impl<'project> SourceSite<'project> {
    pub(super) fn new(
        project: &'project CompiledProject,
        owner: Option<&StablePackageIdentity>,
        span: Option<SourceSpan>,
    ) -> Option<Self> {
        let span = span?;
        let sources = project.compilation.content_sources(owner)?;
        sources.get(span.source())?;
        Some(Self {
            project,
            sources,
            span,
        })
    }

    /// Synthetic sources need not have a physical file.
    pub fn path(self) -> Option<&'project Path> {
        self.sources
            .get(self.span.source())?
            .canonical_os_path
            .as_deref()
    }

    pub fn byte_range(self) -> Range<usize> {
        let range = self.span.byte_range(self.sources);
        range.start() as usize..range.end() as usize
    }

    pub(super) fn require_owner(self, other: Self) -> Result<(), Error> {
        self.project.require_owner(other.project)
    }

    /// Distinct source domains can issue the same local span.
    pub fn same_site(self, other: Self) -> Result<bool, Error> {
        self.require_owner(other)?;
        Ok(ptr::eq(self.sources, other.sources) && self.span == other.span)
    }
}

/// A logical type, including collection capacities and concrete generic arguments. Type
/// equality is meaningful inside one compilation and never serves as a persisted key.
#[derive(Clone, Copy)]
pub struct StaticType<'project> {
    project: &'project CompiledProject,
    identity: &'project CanonicalTypeIdentity,
}

/// A single level of a logical type. A consumer chooses which member kinds can be persisted.
#[derive(Clone, Copy)]
pub enum StaticTypeKind<'project> {
    Bool,
    Char,
    Text,
    FixedScalar(FixedScalar),
    Decimal(NumberScale),
    Range,
    None,
    Error,
    File,
    FileMetadata,
    Optional(StaticType<'project>),
    Collection {
        element: StaticType<'project>,
        capacity: Option<usize>,
    },
    Map {
        key: StaticType<'project>,
        value: StaticType<'project>,
    },
    Custom(Schema<'project>),
    Parameter(&'project str),
    Callback,
    /// No public declaration can be traversed for this type.
    Opaque,
}

impl<'project> StaticType<'project> {
    pub(super) fn new(
        project: &'project CompiledProject,
        identity: &'project CanonicalTypeIdentity,
    ) -> Self {
        Self { project, identity }
    }

    pub fn same_type(self, other: Self) -> Result<bool, Error> {
        self.project.require_owner(other.project)?;
        Ok(self.identity == other.identity)
    }

    /// Declaration parameters remain symbolic. [`Schema::arguments`] supplies the concrete
    /// arguments of this occurrence in the same order as [`Schema::parameters`].
    pub fn kind(self) -> StaticTypeKind<'project> {
        use CanonicalBuiltinType as Builtin;
        use CanonicalTypeIdentity as Type;
        use StaticTypeKind as Kind;
        let child = |ty| Self::new(self.project, ty);
        match self.identity {
            Type::Builtin(builtin) => match builtin {
                Builtin::Bool => Kind::Bool,
                Builtin::Char => Kind::Char,
                Builtin::Range => Kind::Range,
                Builtin::None => Kind::None,
                Builtin::Error => Kind::Error,
                Builtin::File => Kind::File,
                Builtin::FileMetadata => Kind::FileMetadata,
                Builtin::FixedScalar(scalar) => Kind::FixedScalar(*scalar),
                Builtin::Number(scale) => Kind::Decimal(*scale),
            },
            Type::Collection { .. } if self.identity.is_string() => Kind::Text,
            Type::Collection {
                element,
                fixed_capacity,
            } => Kind::Collection {
                element: child(element),
                capacity: *fixed_capacity,
            },
            Type::OrderedMap { key, value } => Kind::Map {
                key: child(key),
                value: child(value),
            },
            Type::Option(inner) => Kind::Optional(child(inner)),
            Type::SourceNominal(origin) => self.custom(origin, &[]),
            Type::GenericInstance { base, arguments } => self.custom(base, arguments),
            Type::GenericParameter(parameter) => Kind::Parameter(parameter.authored_name()),
            Type::Function(_) => Kind::Callback,
            Type::ExternalOpaque(_)
            | Type::ModulePrivateNominal(_)
            | Type::ModulePrivateGenericInstance { .. } => Kind::Opaque,
        }
    }

    fn custom(
        self,
        origin: &'project OriginTypeId,
        arguments: &'project [CanonicalTypeIdentity],
    ) -> StaticTypeKind<'project> {
        let Some((declaration, owner)) = self.project.compilation.static_schema(origin) else {
            return StaticTypeKind::Opaque;
        };
        StaticTypeKind::Custom(Schema {
            project: self.project,
            origin,
            declaration,
            owner,
            arguments,
        })
    }
}

/// One reachable public declaration, resolved by its defining origin even across re-exports.
#[derive(Clone, Copy)]
pub struct Schema<'project> {
    project: &'project CompiledProject,
    origin: &'project OriginTypeId,
    declaration: &'project PublicCustomSemantics,
    owner: Option<&'project StablePackageIdentity>,
    arguments: &'project [CanonicalTypeIdentity],
}

impl<'project> Schema<'project> {
    /// The defining name, not a local alias. Inline types have no independent name.
    pub fn name(self) -> Option<&'project str> {
        (self.origin.member_route().is_empty() && self.origin.const_site().is_none())
            .then(|| self.origin.defining_name())
    }

    pub fn package_name(self) -> &'project str {
        self.origin.module_origin().package().name()
    }

    pub fn module_path(self) -> &'project str {
        self.origin.module_origin().logical_module_path()
    }

    /// Common fields only. Each variant exposes its own payload separately.
    pub fn fields(self) -> impl ExactSizeIterator<Item = SchemaField<'project>> {
        self.declaration
            .fields
            .iter()
            .map(move |field| self.field(field))
    }

    fn field(self, field: &'project PublicFieldTypeSlot) -> SchemaField<'project> {
        SchemaField {
            project: self.project,
            owner: self.owner,
            field,
            default: field.folded_default.as_ref().map(|value| {
                ValueGraph::new(self.project, value, &field.default_sites, self.owner)
            }),
        }
    }

    pub fn variants(self) -> impl ExactSizeIterator<Item = SchemaVariant<'project>> {
        self.declaration
            .variants
            .iter()
            .map(move |variant| SchemaVariant {
                schema: self,
                variant,
            })
    }

    pub fn arguments(self) -> impl ExactSizeIterator<Item = StaticType<'project>> {
        self.arguments
            .iter()
            .map(move |ty| StaticType::new(self.project, ty))
    }

    pub fn parameters(self) -> impl ExactSizeIterator<Item = SchemaParameter<'project>> {
        self.declaration
            .generic_parameters
            .iter()
            .map(move |parameter| SchemaParameter {
                project: self.project,
                parameter,
            })
    }

    /// Only the method's own declared guarantees, never a promise inferred from its body.
    pub fn method_constraints(self) -> impl Iterator<Item = (&'project str, &'static str)> {
        self.declaration.receiver_methods.iter().flat_map(|method| {
            method
                .constraints
                .iter()
                .map(move |constraint| (method.method_origin.defining_name(), constraint.name()))
        })
    }
}

/// A declared field and its own independently numbered folded default, if present.
pub struct SchemaField<'project> {
    project: &'project CompiledProject,
    owner: Option<&'project StablePackageIdentity>,
    field: &'project PublicFieldTypeSlot,
    default: Option<ValueGraph<'project>>,
}

impl<'project> SchemaField<'project> {
    pub fn name(&self) -> &'project str {
        &self.field.name
    }
    pub fn field_type(&self) -> StaticType<'project> {
        StaticType::new(self.project, &self.field.type_identity)
    }
    pub fn declaration_site(&self) -> Option<SourceSite<'project>> {
        SourceSite::new(self.project, self.owner, self.field.binding_span)
    }
    pub fn default_value(&self) -> Option<StaticValue<'_>> {
        self.default.as_ref().map(ValueGraph::root)
    }
}

/// A declared alternative, including unit variants and ones absent from the selected values.
#[derive(Clone, Copy)]
pub struct SchemaVariant<'project> {
    schema: Schema<'project>,
    variant: &'project PublicChoiceVariantSurface,
}

impl<'project> SchemaVariant<'project> {
    pub fn name(self) -> &'project str {
        &self.variant.name
    }
    pub fn fields(self) -> impl ExactSizeIterator<Item = SchemaField<'project>> {
        self.variant
            .payload_fields
            .iter()
            .map(move |field| self.schema.field(field))
    }
}

/// A declared type parameter, before substituting the occurrence's concrete arguments.
#[derive(Clone, Copy)]
pub struct SchemaParameter<'project> {
    project: &'project CompiledProject,
    parameter: &'project PublicGenericParameterSurface,
}

impl<'project> SchemaParameter<'project> {
    pub fn name(self) -> &'project str {
        self.parameter.identity.authored_name()
    }

    pub fn bounds(self) -> impl ExactSizeIterator<Item = SchemaBound<'project>> {
        let limit = &self.parameter.limit;
        (!matches!(limit, GenericLimit::Unrestricted))
            .then_some(SchemaBound {
                project: self.project,
                limit,
            })
            .into_iter()
    }
}

/// A numeric family, compiler-owned trait or public source trait. Display spellings alone do not identify a bound.
#[derive(Clone, Copy)]
pub struct SchemaBound<'project> {
    project: &'project CompiledProject,
    limit: &'project GenericLimit<CanonicalTraitIdentity>,
}

impl<'project> SchemaBound<'project> {
    pub fn same_bound(self, other: Self) -> Result<bool, Error> {
        self.project.require_owner(other.project)?;
        Ok(self.limit == other.limit)
    }

    pub fn package_name(self) -> Option<&'project str> {
        let [CanonicalTraitIdentity::Source(origin)] = self.limit.traits() else {
            return None;
        };
        Some(origin.module_origin().package().name())
    }

    pub fn module_path(self) -> Option<&'project str> {
        let [CanonicalTraitIdentity::Source(origin)] = self.limit.traits() else {
            return None;
        };
        Some(origin.module_origin().logical_module_path())
    }

    pub fn name(self) -> Option<&'project str> {
        let identity = match self.limit {
            GenericLimit::Unrestricted => return None,
            GenericLimit::Numeric(family) => return Some(family.name()),
            GenericLimit::Trait { identity, .. } => identity,
        };
        match identity {
            CanonicalTraitIdentity::Source(origin) => Some(origin.defining_name()),
            CanonicalTraitIdentity::Core(CanonicalCoreTraitIdentity::Displayable) => {
                Some("DISPLAYABLE")
            }
            CanonicalTraitIdentity::Core(CanonicalCoreTraitIdentity::Castable {
                target,
                fallibility,
            }) => core_cast_trait_for_target_and_fallibility(*target, *fallibility)
                .map(builtin_cast_trait_name),
            CanonicalTraitIdentity::ModulePrivate(_) => None,
        }
    }
}
