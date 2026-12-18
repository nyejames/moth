//! Type definition shapes stored in `TypeEnvironment`.
//!
//! WHAT: describes the payload stored for each canonical type.
//! WHY: nominal Custom Type definitions live here instead of being cloned into every expression node.

use crate::compiler_frontend::external_packages::ExternalTypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringId;

use super::callable_returns::FunctionReturnContract;
use super::ids::{
    BuiltinTypeKey, GenericParameterId, GenericParameterListId, NominalTypeId, TypeConstructor,
    TypeId,
};

// -----------------------------------------------------------
//  Type Definitions
// -----------------------------------------------------------

/// The full definition of a type in the environment.
#[derive(Debug, Clone)]
pub enum TypeDefinition {
    Builtin(BuiltinTypeDefinition),
    Custom(CustomTypeDefinition),
    Constructed(ConstructedTypeDefinition),
    Function(FunctionTypeDefinition),
    External(ExternalTypeDefinition),
    GenericParameter(GenericParameterDefinition),
    /// Compile-time-only marker for one complete anonymous const record.
    ///
    /// WHAT: a fieldless, module-local type identity interned once per
    /// `TypeEnvironment::new`. It is not a struct, has no fields or methods, is not
    /// source-writable, and is never lowered to a runtime type. Semantic field facts live on
    /// the folded `ConstValuePayload::Record` values, not on this marker.
    /// WHY: a complete anonymous const record is a compile-time member group, so field access
    /// needs one module-local `TypeId` for store metadata and canonical projection without
    /// manufacturing a runtime nominal type or unifying literal sites by shape.
    AnonymousConstRecordMarker,
    GenericInstance(GenericInstanceDefinition),
}

/// Builtin scalar type definition.
#[derive(Debug, Clone, Copy)]
pub struct BuiltinTypeDefinition {
    pub key: BuiltinTypeKey,
}

/// One nominal Custom Type: ordered common fields and an optional closed variant set.
///
/// Empty `variants` is field-only. An empty variant payload is a bare variant. Variants have no
/// `TypeId`, and constness is not a type flag. A shell carries its variant names and tags from
/// registration, while payloads and common fields stay unpublished until strict completion. The
/// nominal registration owns that completion state, read through `fields_for`, `variants_for` and
/// `custom_members_published`.
#[derive(Debug, Clone)]
pub struct CustomTypeDefinition {
    pub id: NominalTypeId,
    pub path: PathId,
    pub generic_parameters: Option<GenericParameterListId>,
    /// Declaration-order common fields. Empty for a variant-only declaration.
    pub fields: Box<[FieldDefinition]>,
    /// Closed variants in declaration order. Empty for a field-only declaration.
    pub variants: Box<[CustomVariantDefinition]>,
}

impl CustomTypeDefinition {
    /// Field-only when the closed variant set is absent.
    pub fn is_field_only(&self) -> bool {
        self.variants.is_empty()
    }

    /// Variant-bearing when the closed variant set is present.
    pub fn has_variants(&self) -> bool {
        !self.variants.is_empty()
    }
}

/// Field inside a Custom Type, either a common field or a variant payload field.
#[derive(Debug, Clone)]
pub struct FieldDefinition {
    pub name: PathId,
    pub type_id: TypeId,
    /// Exact authored field/member span, when the owning source identity is available.
    ///
    /// Imported, materialized, and synthetic fields intentionally leave this unset.
    pub span: Option<SourceSpan>,
}

/// One closed variant of a Custom Type. The tag is the declaration index.
#[derive(Debug, Clone)]
pub struct CustomVariantDefinition {
    pub name: StringId,
    pub tag: usize,
    /// Payload fields in declaration order. Empty means a bare variant.
    pub payload: Box<[FieldDefinition]>,
    /// Exact authored variant-name span, when the owning source identity is available.
    ///
    /// Imported, materialized, and synthetic variants intentionally leave this unset.
    pub span: Option<SourceSpan>,
}

/// Constructed type definition (collection, option, result, nominal generic instance).
#[derive(Debug, Clone)]
pub struct ConstructedTypeDefinition {
    pub constructor: TypeConstructor,
    pub arguments: Box<[TypeId]>,
}

/// Function type definition.
#[derive(Debug, Clone)]
pub struct FunctionTypeDefinition {
    pub parameters: Box<[FunctionParameterDefinition]>,
    /// Whole return contract; `Never` carries no type identity.
    pub return_contract: FunctionReturnContract,
}

/// Parameter inside a function type definition.
#[derive(Debug, Clone)]
pub struct FunctionParameterDefinition {
    pub name: Option<StringId>,
    pub type_id: TypeId,
}

/// External opaque type definition.
#[derive(Debug, Clone, Copy)]
pub struct ExternalTypeDefinition {
    pub type_id: ExternalTypeId,
}

/// Generic parameter definition.
#[derive(Debug, Clone, Copy)]
pub struct GenericParameterDefinition {
    pub id: GenericParameterId,
    pub name: StringId,
}

/// A concrete generic instance (e.g. `Box of I32`).
#[derive(Debug, Clone)]
pub struct GenericInstanceDefinition {
    pub base: NominalTypeId,
    pub arguments: Box<[TypeId]>,
}
