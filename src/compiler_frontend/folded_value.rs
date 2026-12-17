//! The one owned, backend-neutral folded-value vocabulary and converter shared by public
//! interface projection and the runtime-template handoff.
//!
//! WHAT: owns [`PublicFoldedValue`], [`PublicFoldedField`], the shared owned
//! string vocabulary and [`convert_const_value_to_folded_value_with_provenance`], which maps
//! the constant store through its iterative postorder visitor into an owned stable value with
//! no donor-local identity. Public constants and parameter/field defaults share this conversion.
//! The recursive vocabulary carries inline definitions and backreferences only for shared graphs.
//!
//! WHY: public interfaces and runtime template handoffs both outlive donor-local AST and TIR
//! storage. Keeping their portable string representation here prevents a second parallel piece
//! enum or duplicate conversion implementation at either boundary.

use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValueGraphVisit, ConstValueId, ConstValueMetadata,
    ConstValuePayload, ConstValueStore, ConstValueVisit,
};
use crate::compiler_frontend::ast::expressions::expression_store::MapEntry;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTypeIdentity, CanonicalTypeProjectionContext, ExportedGenericParameterIdentity,
    GenericParameterOriginResolver, project_type_id_to_canonical_identity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::definitions::CustomTypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{GenericParameterId, TypeId};
use crate::compiler_frontend::datatypes::number::NumberValue;
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::resource_identity::{
    StableResourceOriginId, StableResourceOwnerId,
};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use moth_lexical::numeric::fixed_scalar::FixedScalarValue;

// ===========================================================================
//  Owned folded-value vocabulary
// ===========================================================================

/// One owned field inside a const record or choice variant payload.
///
/// WHAT: preserves the authored field name as an owned stable string, the field value's
/// canonical [`CanonicalTypeIdentity`], and the recursively owned folded value. The name
/// derives from the declaration path's last component while the donor-local string table is
/// available, so the field survives after donor-local `StringId` and `PathId`
/// identities are unavailable. The type identity lets import materialize nested values
/// without donor field declarations: a nested anonymous const record projects to
/// `AnonymousConstRecord` and a nested named struct to its source nominal identity.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PublicFoldedField {
    pub(crate) name: String,
    pub(crate) type_identity: CanonicalTypeIdentity,
    pub(crate) value: PublicFoldedValue,
}

/// One owned structural piece of a folded string.
///
/// WHAT: keeps literal text, resource origins and the site root distinct while owned values cross
/// module boundaries. Resource pieces use [`StableResourceOriginId`] rather than the donor-local
/// [`crate::compiler_frontend::paths::module_resources::ResourceId`].
/// WHY: URL context is assigned by the consuming builder, so a resource-bearing string must not be
/// flattened to rendered text during any projection or runtime handoff.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum OwnedFoldedStringPiece {
    Text(String),
    Resource(StableResourceOriginId),
    SiteRoot,
}

/// One owned folded string.
///
/// WHAT: preserves the compact `Text` fast path for plain strings and stores ordered structural
/// pieces when a value contains a resource origin or site root.
/// WHY: every owned string consumer must confront unresolved resource structure instead of
/// accidentally treating only a separate structural variant as a complete vocabulary.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum OwnedFoldedString {
    Text(String),
    Pieces(Vec<OwnedFoldedStringPiece>),
}

impl OwnedFoldedString {
    /// Move the final text of this string when every piece of it is already known.
    ///
    /// WHAT: returns the owned text for the plain fast path and for a piece list that carries only
    /// text, concatenating those pieces in authored order. A `Resource` or `SiteRoot` piece has no
    /// text until the build assigns URL contexts, so any value containing one returns `None`.
    /// WHY: this is the same availability rule that `require_concrete_text` applies inside the
    /// compiler, so both sides of the module boundary answer one question identically.
    pub(crate) fn into_text(self) -> Option<String> {
        match self {
            Self::Text(text) => Some(text),
            Self::Pieces(pieces) => {
                let mut text = String::new();
                for piece in pieces {
                    match piece {
                        OwnedFoldedStringPiece::Text(part) => text.push_str(&part),
                        OwnedFoldedStringPiece::Resource(_) | OwnedFoldedStringPiece::SiteRoot => {
                            return None;
                        }
                    }
                }
                Some(text)
            }
        }
    }
}

/// Convert a module-local folded string to its owned boundary representation.
///
/// WHAT: resolves text IDs through the donor string table and resource IDs through the donor's
/// resource table, preserving each resource's portable stable origin and the authored piece order.
/// WHY: `ResourceId` is valid only inside the module that issued it. Owned folded values cross
/// module boundaries and therefore must carry `StableResourceOriginId` instead of a local handle.
pub(crate) fn owned_folded_string_from_const_string(
    value: &ConstStringValue,
    resources: &ModuleResourceTable,
    string_table: &StringTable,
) -> Result<OwnedFoldedString, InfrastructureFailure> {
    match value {
        ConstStringValue::Text(text) => Ok(OwnedFoldedString::Text(
            string_table.resolve(*text).to_owned(),
        )),
        ConstStringValue::Pieces(pieces) => {
            owned_folded_string_from_pieces(pieces, resources, string_table)
        }
    }
}

/// Project borrowed folded string pieces to the owned boundary representation.
///
/// WHAT: resolves text IDs through the donor string table and resource IDs through the donor's
/// resource table, preserving each resource's portable stable origin and the authored piece order.
/// WHY: both the module-store wrapper and direct expression projection share this one borrowed
/// projection so neither constructs a temporary owned `ConstStringValue`.
fn owned_folded_string_from_pieces(
    pieces: &[ConstStringPiece],
    resources: &ModuleResourceTable,
    string_table: &StringTable,
) -> Result<OwnedFoldedString, InfrastructureFailure> {
    let mut public_pieces = Vec::with_capacity(pieces.len());
    for piece in pieces {
        let public_piece = match piece {
            ConstStringPiece::Text(text) => {
                OwnedFoldedStringPiece::Text(string_table.resolve(*text).to_owned())
            }
            ConstStringPiece::Resource(resource) => {
                OwnedFoldedStringPiece::Resource(resources.try_origin(*resource)?.origin.clone())
            }
            ConstStringPiece::SiteRoot => OwnedFoldedStringPiece::SiteRoot,
        };
        public_pieces.push(public_piece);
    }
    Ok(OwnedFoldedString::Pieces(public_pieces))
}

/// The owned, backend-neutral, recursive folded value for one directly exported constant or
/// retained default.
///
/// WHAT: one explicit public-interface value vocabulary for the complete normalized
/// compile-time shapes that can legally reach the draft boundary after AST normalization:
/// directly exported constants and retained function-parameter, receiver-parameter or
/// struct-field defaults. Every leaf is an owned stable value: no `TypeId`,
/// `NominalTypeId`, `StringId`,
/// `PathId`, AST/TIR identity, HIR ID, local choice tag/index or
/// absolute path crosses this boundary. Choice variants carry a stable variant name
/// derived from the donor-local type environment while it is available, not a local tag
/// index. `OptionSome` and `OptionNone` describe option presence without a coercion. A retyping
/// wrapper in a shared graph keeps the inner type and value so import can rebuild that
/// allocation relationship.
///
/// WHY: the public interface must own its folded values so downstream provider binding and
/// cross-module consumers read one backend-neutral value shape instead of donor-local AST
/// expression identity. The vocabulary is recursive so nested const-record fields, choice
/// payloads, collection elements and option payloads all project through the same conversion.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PublicFoldedValue {
    /// An exact decimal coefficient paired with its canonical scale.
    ///
    /// `NumberValue` shares immutable coefficient storage, so cloning this owned interface value
    /// increments the backing reference count without copying arbitrary-precision limbs.
    Number(NumberValue),
    /// One materialised fixed-width scalar or `Byte` value with exact-bit identity.
    ///
    /// WHY: `FixedScalarValue` is `Copy` with exact-bit `Eq`/`Hash`, so `U64` maxima,
    ///      signed minima, `-0.0` and `F16` subnormals round-trip without lossy conversion.
    FixedScalar(FixedScalarValue),
    Bool(bool),
    Char(char),
    /// A folded template string or plain string literal, retaining structural pieces when
    /// resources or the site root cannot yet be rendered.
    String(OwnedFoldedString),
    /// A provider-folded template transducer that still contains unresolved composition slots.
    /// No donor-local TIR identity crosses this owned value. `folded` is the exporter's folded
    /// string when the template was foldable; `None` only when the exporter could not fold it.
    ConstTemplate {
        template: PublicConstTemplate,
        folded: Option<OwnedFoldedString>,
    },
    /// An ordered homogeneous collection of folded values.
    Collection(Vec<PublicFoldedValue>),
    /// Insertion-ordered map entries. The declared map type supplies every key and value type.
    Map(Vec<MapEntry<PublicFoldedValue>>),
    /// A const record: ordered owned field names with recursively owned field values.
    Record(Vec<PublicFoldedField>),
    /// A choice variant with a stable variant name, the boxed choice type identity and
    /// ordered owned payload fields. The type identity is boxed to keep the recursive value
    /// enum small.
    Choice {
        type_identity: Box<CanonicalTypeIdentity>,
        variant_name: String,
        fields: Vec<PublicFoldedField>,
    },
    /// An inclusive range with folded start and end values.
    Range {
        start: Box<PublicFoldedValue>,
        end: Box<PublicFoldedValue>,
    },
    /// A present option value wrapping a recursively folded inner value. Nested options
    /// recurse through the same conversion, so `Option<Option<T>>` produces
    /// `OptionSome(OptionSome(...))`.
    OptionSome(Box<PublicFoldedValue>),
    /// An absent option value.
    OptionNone,
    /// The first authored occurrence of an allocation reached more than once in this root.
    AllocationDefinition {
        index: usize,
        definition: Box<FoldedAllocationDefinition>,
    },
    /// An occurrence of a completed definition in the same root, not a provider row ID.
    AllocationReference {
        index: usize,
        provenance: SyntheticInterfaceProvenance,
    },
    /// A normally transparent retyping wrapper around a graph-bearing occurrence, or itself
    /// shared. Retain the inner type so the receiver can reconstruct separate allocation nodes.
    AllocationCoercion {
        inner_type: Box<CanonicalTypeIdentity>,
        value: Box<PublicFoldedValue>,
        provenance: SyntheticInterfaceProvenance,
    },
}

/// An inline, graph-local definition. Its provenance belongs to this first occurrence only.
/// Physical source spans stay with their module, outside this semantic equality/hash domain.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FoldedAllocationDefinition {
    pub(crate) type_identity: CanonicalTypeIdentity,
    pub(crate) value: PublicFoldedValue,
    pub(crate) provenance: SyntheticInterfaceProvenance,
}

impl PublicFoldedValue {
    /// Visit every canonical type identity retained by this folded value.
    ///
    /// Most folded leaves are intrinsically typed by their enclosing declaration. Choice values
    /// additionally retain their nominal identity, and every record/choice payload field
    /// retains the canonical identity projected from its value's store metadata, so nested
    /// anonymous const records and named structs stay visible to closure and validation
    /// walks, including when nested in records or options.
    pub(crate) fn visit_type_identities(&self, visitor: &mut impl FnMut(&CanonicalTypeIdentity)) {
        match self {
            Self::Collection(values) => {
                for value in values {
                    value.visit_type_identities(visitor);
                }
            }
            Self::Map(entries) => {
                for entry in entries {
                    entry.key.visit_type_identities(visitor);
                    entry.value.visit_type_identities(visitor);
                }
            }
            Self::Record(fields) => {
                for field in fields {
                    field.type_identity.visit(visitor);
                    field.value.visit_type_identities(visitor);
                }
            }
            Self::Choice {
                type_identity,
                fields,
                ..
            } => {
                type_identity.visit(visitor);
                for field in fields {
                    field.type_identity.visit(visitor);
                    field.value.visit_type_identities(visitor);
                }
            }
            Self::Range { start, end } => {
                start.visit_type_identities(visitor);
                end.visit_type_identities(visitor);
            }
            Self::OptionSome(value) => value.visit_type_identities(visitor),
            Self::AllocationDefinition { definition, .. } => {
                definition.type_identity.visit(visitor);
                definition.value.visit_type_identities(visitor);
            }
            Self::AllocationCoercion {
                inner_type, value, ..
            } => {
                inner_type.visit(visitor);
                value.visit_type_identities(visitor);
            }
            Self::Number(_)
            | Self::FixedScalar(_)
            | Self::Bool(_)
            | Self::Char(_)
            | Self::String(_)
            | Self::ConstTemplate { .. }
            | Self::OptionNone
            | Self::AllocationReference { .. } => {}
        }
    }
}

/// Owned value for a const template whose unresolved slots remain composable.
///
/// WHAT: retains authored text and structural string runs alongside unresolved slot payloads.
/// WHY: a template's text runs use the same portable owned string vocabulary as ordinary folded
/// strings, so resource and site-root pieces cannot be flattened while slots cross a module
/// boundary.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PublicConstTemplate {
    pub(crate) kind: PublicConstTemplateKind,
    pub(crate) pieces: Vec<PublicConstTemplatePiece>,
    pub(crate) conditional_child_wrappers: Vec<PublicConstTemplate>,
    /// Dependencies of the companion folded String, excluding guards retained only for reuse.
    pub(crate) folded_provenance: SyntheticInterfaceProvenance,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PublicConstTemplateKind {
    Wrapper,
    SlotInsert(PublicTemplateSlotKey),
}

/// One authored text, structural run or unresolved composition boundary in an owned
/// const-template projection.
///
/// WHAT: carries text runs, direct insert children, slots and unresolved
/// `$supplied` guards in authored order.
/// WHY: grouping non-slot pieces lets plain text keep its fast path while structural runs reuse
/// the one portable string vocabulary shared with public constants and runtime handoff. A guard
/// keeps its authored body so a consumer that applies the wrapper again can resolve presence
/// against its own routed contributions.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PublicConstTemplatePiece {
    Text(OwnedFoldedString),
    /// A dependency of this output position. It contributes no text or output presence.
    Provenance(SyntheticInterfaceProvenance),
    Slot(PublicConstTemplateSlot),
    /// A direct character insert child, after its own decoration but before
    /// the receiving occurrence applies its edges.
    InsertChild {
        skip_parent_child_wrappers: bool,
        body: Vec<PublicConstTemplatePiece>,
    },
    SuppliedGuard {
        key: PublicTemplateSlotKey,
        body: Vec<PublicConstTemplatePiece>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PublicTemplateSlotKey {
    Default,
    Named(String),
    Positional(usize),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PublicConstTemplateSlot {
    pub(crate) key: PublicTemplateSlotKey,
    /// Occurrence-owned compile-time fallback in the portable owned string vocabulary.
    ///
    /// WHAT: retains the exact text or structural resource pieces without a donor-local
    /// `ConstValueId`. `Some` of an empty string is an authored empty fallback; `None` is an
    /// occurrence with no fallback.
    /// WHY: imported and rebuilt templates must fall back to the author's value when the
    /// receiving composition routes no contribution to this occurrence.
    pub(crate) default: Option<OwnedFoldedString>,
    /// Synthetic-interface provenance of the constant [`PublicConstTemplateSlot::default`] was
    /// resolved from.
    ///
    /// WHAT: the canonical union of every `ConstValueMetadata` provenance in the resolved
    /// constant chain (the fallback itself and any transparent coercion wrappers), captured
    /// while the donor constant store is available. Empty means the fallback is portable. The
    /// invariant is empty when `default` is `None`; a present default may still have empty
    /// provenance.
    /// WHY: the public projection cannot export a donor-local `ConstValueId`, and rebuilding
    /// the fallback in a consumer creates a fresh local constant. Carrying the stable member
    /// identities lets that rebuilt constant retain the donor's dependency set instead of
    /// starting empty.
    pub(crate) default_provenance: SyntheticInterfaceProvenance,
    pub(crate) applied_child_wrappers: Vec<PublicConstTemplate>,
    pub(crate) child_wrappers: Vec<PublicConstTemplate>,
    pub(crate) skip_parent_child_wrappers: bool,
}

impl PublicConstTemplate {
    /// Heap copied when an occurrence retains an independent projection of this template.
    pub(crate) fn cloned_allocation_bytes(&self) -> usize {
        let kind_bytes = match &self.kind {
            PublicConstTemplateKind::Wrapper => 0,
            PublicConstTemplateKind::SlotInsert(key) => slot_key_bytes(key),
        };
        kind_bytes
            .saturating_add(cloned_slice_bytes(&self.pieces, template_piece_bytes))
            .saturating_add(self.folded_provenance.cloned_allocation_bytes())
            .saturating_add(cloned_slice_bytes(
                &self.conditional_child_wrappers,
                Self::cloned_allocation_bytes,
            ))
    }
}

fn cloned_slice_bytes<T>(items: &[T], allocation: impl Fn(&T) -> usize) -> usize {
    items
        .iter()
        .fold(std::mem::size_of_val(items), |bytes, item| {
            bytes.saturating_add(allocation(item))
        })
}

fn slot_key_bytes(key: &PublicTemplateSlotKey) -> usize {
    match key {
        PublicTemplateSlotKey::Named(name) => name.len(),
        PublicTemplateSlotKey::Default | PublicTemplateSlotKey::Positional(_) => 0,
    }
}

fn template_piece_bytes(piece: &PublicConstTemplatePiece) -> usize {
    match piece {
        PublicConstTemplatePiece::Text(string) => folded_string_bytes(string),
        PublicConstTemplatePiece::Provenance(provenance) => provenance.cloned_allocation_bytes(),
        PublicConstTemplatePiece::InsertChild { body, .. } => {
            cloned_slice_bytes(body, template_piece_bytes)
        }
        PublicConstTemplatePiece::SuppliedGuard { key, body } => {
            slot_key_bytes(key).saturating_add(cloned_slice_bytes(body, template_piece_bytes))
        }
        PublicConstTemplatePiece::Slot(slot) => slot_key_bytes(&slot.key)
            .saturating_add(slot.default.as_ref().map_or(0, folded_string_bytes))
            .saturating_add(slot.default_provenance.cloned_allocation_bytes())
            .saturating_add(cloned_slice_bytes(
                &slot.applied_child_wrappers,
                PublicConstTemplate::cloned_allocation_bytes,
            ))
            .saturating_add(cloned_slice_bytes(
                &slot.child_wrappers,
                PublicConstTemplate::cloned_allocation_bytes,
            )),
    }
}

fn folded_string_bytes(string: &OwnedFoldedString) -> usize {
    match string {
        OwnedFoldedString::Text(text) => text.len(),
        OwnedFoldedString::Pieces(pieces) => cloned_slice_bytes(pieces, |piece| match piece {
            OwnedFoldedStringPiece::Text(text) => text.len(),
            OwnedFoldedStringPiece::SiteRoot => 0,
            OwnedFoldedStringPiece::Resource(origin) => {
                let (package, owner_path) = match origin.owner() {
                    StableResourceOwnerId::Module(module) => {
                        (module.package(), module.logical_module_path())
                    }
                    StableResourceOwnerId::Provider(provider) => {
                        (provider.package(), provider.provider_kind())
                    }
                };
                let build_bytes = package
                    .exact_build()
                    .map_or(0, |build| build.as_str().len());
                package
                    .name()
                    .len()
                    .saturating_add(build_bytes)
                    .saturating_add(owner_path.len())
                    .saturating_add(origin.logical_path().as_str().len())
            }
        }),
    }
}

// ===========================================================================
//  Folded-value conversion
// ===========================================================================

/// A generic-parameter resolver that rejects every request.
///
/// WHAT: folded constant values are concrete, so a `GenericParameterId` reaching
/// the canonical type projection during folded-value conversion is an internal invariant
/// violation. This resolver returns a precise `InfrastructureFailure` instead of inventing an
/// identity. Default projection supplies its declaration-aware generic resolver separately.
pub(crate) struct FoldedValueGenericParameterResolver;

impl GenericParameterOriginResolver for FoldedValueGenericParameterResolver {
    fn resolve_generic_parameter_origin(
        &self,
        parameter_id: GenericParameterId,
    ) -> Result<ExportedGenericParameterIdentity, InfrastructureFailure> {
        Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            format!(
                "public-interface draft folded-value projection: GenericParameterId({}) reached \
             canonical projection inside a folded constant value; folded constants are concrete \
             so a generic parameter is an internal invariant violation",
                parameter_id.0
            ),
        ))
    }
}

/// Shared inputs for converting one folded value into public owned form.
///
/// WHAT: carries the type, string and canonical-projection authorities used by both direct
/// expression projection and module-store projection. `resources` is present for ordinary module
/// projection and absent for generated generic materialisation, which must reject structural
/// strings because it has no consuming module's table to resolve them against.
/// WHY: resource identity is module-local while this converter emits portable public values, so
///      only the consuming module's table can resolve it.
pub(crate) struct FoldedValueProjectionContext<'a> {
    pub(crate) type_environment: &'a TypeEnvironment,
    pub(crate) string_table: &'a StringTable,
    pub(crate) projection_context: &'a CanonicalTypeProjectionContext<'a>,
    pub(crate) resources: Option<&'a ModuleResourceTable>,
    pub(crate) path_fork: &'a PathInternerFork,
}

fn project_number_value(
    value: &NumberValue,
    type_id: TypeId,
    type_environment: &TypeEnvironment,
) -> Result<PublicFoldedValue, InfrastructureFailure> {
    if type_environment.number_scale(type_id) != Some(value.scale()) {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            format!(
                "folded Dec value at scale {} disagrees with its semantic type",
                value.scale()
            ),
        ));
    }
    Ok(PublicFoldedValue::Number(value.clone()))
}

/// Own one module-store string for the public interface.
///
/// WHAT: text is copied directly. Structural pieces need the donor module's resource table so
/// their resource identities become stable origins; the caller supplies `None` only when no
/// resource table exists, which is an error for structural strings.
pub(crate) fn owned_folded_string_from_store_string(
    value: &ConstStringValue,
    resources: Option<&ModuleResourceTable>,
    string_table: &StringTable,
) -> Result<OwnedFoldedString, InfrastructureFailure> {
    match value {
        ConstStringValue::Text(text) => Ok(OwnedFoldedString::Text(
            string_table.resolve(*text).to_owned(),
        )),
        ConstStringValue::Pieces(_) => {
            let resources = resources.ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "public-interface folded store projection: a structural string reached \
                     a projection context without its module resource table",
                )
            })?;
            owned_folded_string_from_const_string(value, resources, string_table)
        }
    }
}

/// Resolve a completed constant and retain provenance across transparent coercions.
pub(crate) fn resolve_const_value(
    const_values: &ConstValueStore,
    value_id: ConstValueId,
) -> Result<
    (
        ConstValueId,
        &ConstValuePayload,
        SyntheticInterfaceProvenance,
    ),
    InfrastructureFailure,
> {
    let mut provenance = SyntheticInterfaceProvenance::empty();
    let mut current = value_id;

    loop {
        let metadata = const_values.metadata(current).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "constant resolution reached a value outside its content owner.",
            )
        })?;
        provenance.merge(&metadata.synthetic_interface_provenance);

        match const_values.payload(current) {
            Some(ConstValuePayload::Coerced(inner)) => current = *inner,
            Some(value) => return Ok((current, value, provenance)),
            None => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "completed constant resolution found no stored payload.",
                ));
            }
        }
    }
}

/// Read the text-only representation used by portable template patterns.
pub(crate) fn resolve_const_string_value(
    const_values: &ConstValueStore,
    value_id: ConstValueId,
) -> Result<(&ConstStringValue, SyntheticInterfaceProvenance), InfrastructureFailure> {
    let (_, value, provenance) = resolve_const_value(const_values, value_id)?;
    let ConstValuePayload::String(value) = value else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "validated compile-time String resolved to a non-String constant payload.",
        ));
    };
    Ok((value, provenance))
}

/// Own one compile-time `String` constant for the runtime template handoff.
///
/// WHAT: resolves coercion wrappers and projects the resulting text/pieces through the
/// shared owned string vocabulary, preserving structural resource identity while discarding
/// provenance that the rendered runtime node does not consume.
/// WHY: the runtime handoff reads a local `ConstValueId` fallback after folding; public
/// const-template projection instead retains provenance through
/// [`PublicConstTemplateSlot::default_provenance`] because a rebuilt default becomes a fresh
/// local constant whose metadata must keep it.
pub(crate) fn owned_folded_string_from_const_value(
    const_values: &ConstValueStore,
    value_id: ConstValueId,
    resources: Option<&ModuleResourceTable>,
    string_table: &StringTable,
) -> Result<OwnedFoldedString, InfrastructureFailure> {
    let (value, _) = resolve_const_string_value(const_values, value_id)?;
    owned_folded_string_from_store_string(value, resources, string_table)
}

/// Project one occurrence-owned compile-time `String` fallback into the public slot vocabulary.
///
/// WHAT: resolves transparent coercion wrappers and returns the owned value together with the
/// provenance of every resolved node.
/// WHY: [`PublicConstTemplateSlot`] pairs the value with its provenance, so its single projection
/// site must capture both from the same resolved constant rather than re-resolving the fallback.
pub(crate) fn project_const_template_default(
    const_values: &ConstValueStore,
    value_id: ConstValueId,
    resources: Option<&ModuleResourceTable>,
    string_table: &StringTable,
) -> Result<(OwnedFoldedString, SyntheticInterfaceProvenance), InfrastructureFailure> {
    let (value, provenance) = resolve_const_string_value(const_values, value_id)?;
    Ok((
        owned_folded_string_from_store_string(value, resources, string_table)?,
        provenance,
    ))
}

/// Convert one module-store value to the owned public folded-value vocabulary.
///
/// This compatibility wrapper discards the aggregate provenance returned by
/// [`convert_const_value_to_folded_value_with_provenance`]. Callers that publish a declaration
/// record should use the provenance-aware variant so nested folded nodes remain represented in the
/// declaration's aggregate fact.
pub(crate) fn convert_const_value_to_folded_value(
    const_values: &ConstValueStore,
    value_id: ConstValueId,
    context: &FoldedValueProjectionContext<'_>,
) -> Result<PublicFoldedValue, InfrastructureFailure> {
    convert_const_value_to_folded_value_with_provenance(const_values, value_id, context)
        .map(|(value, _)| value)
}

/// Convert one module-store value to the owned public folded-value vocabulary and collect the
/// synthetic-interface provenance of every visited value node.
///
/// Walk authored edges in order, publishing one definition for each shared allocation and
/// backreferences thereafter. The aggregate provenance includes both definitions and occurrences.
pub(crate) fn convert_const_value_to_folded_value_with_provenance(
    const_values: &ConstValueStore,
    value_id: ConstValueId,
    context: &FoldedValueProjectionContext<'_>,
) -> Result<(PublicFoldedValue, SyntheticInterfaceProvenance), InfrastructureFailure> {
    project_folded_value(const_values, value_id, context, true)
}

/// Read-only configuration metadata consumes a value tree; it has no allocation semantics.
pub(crate) fn convert_const_value_to_folded_tree(
    const_values: &ConstValueStore,
    value_id: ConstValueId,
    context: &FoldedValueProjectionContext<'_>,
) -> Result<PublicFoldedValue, InfrastructureFailure> {
    project_folded_value(const_values, value_id, context, false).map(|(value, _)| value)
}

fn project_folded_value(
    const_values: &ConstValueStore,
    value_id: ConstValueId,
    context: &FoldedValueProjectionContext<'_>,
    preserve_sharing: bool,
) -> Result<(PublicFoldedValue, SyntheticInterfaceProvenance), InfrastructureFailure> {
    let type_environment = context.type_environment;
    let string_table = context.string_table;
    let projection_context = context.projection_context;
    let mut provenance = SyntheticInterfaceProvenance::empty();

    let owned_string = |value: &ConstStringValue| {
        owned_folded_string_from_store_string(value, context.resources, string_table)
    };

    let project_type = |type_id| {
        project_type_id_to_canonical_identity(type_id, type_environment, projection_context)
    };
    let mut visitor = |metadata: &ConstValueMetadata,
                       event: ConstValueGraphVisit<'_, PublicFoldedValue>| {
        provenance.merge(&metadata.synthetic_interface_provenance);
        increment_frontend_counter(FrontendCounter::PublicFoldedValueConversions);

        let (visit, definition, coerced_inner_type) = match event {
            ConstValueGraphVisit::Value {
                visit,
                definition,
                coerced_inner_type,
            } => (visit, definition, coerced_inner_type),
            ConstValueGraphVisit::Reference(index) => {
                return Ok(PublicFoldedValue::AllocationReference {
                    index,
                    provenance: metadata.synthetic_interface_provenance.clone(),
                });
            }
        };
        let value = match visit {
            ConstValueVisit::Number(value) => {
                project_number_value(value, metadata.type_id, type_environment)
            }
            ConstValueVisit::FixedScalar(value) => Ok(PublicFoldedValue::FixedScalar(value)),
            ConstValueVisit::Bool(value) => Ok(PublicFoldedValue::Bool(value)),
            ConstValueVisit::Char(value) => Ok(PublicFoldedValue::Char(value)),
            ConstValueVisit::String(value) => Ok(PublicFoldedValue::String(owned_string(value)?)),
            ConstValueVisit::Collection(values) => Ok(PublicFoldedValue::Collection(values)),
            ConstValueVisit::Map(entries) => Ok(PublicFoldedValue::Map(entries)),
            ConstValueVisit::Record(fields) => Ok(PublicFoldedValue::Record(
                fields
                    .into_iter()
                    .map(|field| {
                        let name = context
                            .path_fork
                            .component(*field.name)
                            .map(|name| string_table.resolve(name))
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(CompilerStage::ConstantEvaluation,
                                    "public-interface folded store record field has no resolvable name",
                                )
                            })?;
                        let type_identity = project_type_id_to_canonical_identity(
                            field.type_id,
                            type_environment,
                            projection_context,
                        )?;
                        Ok(PublicFoldedField {
                            name: name.to_owned(),
                            type_identity,
                            value: field.value,
                        })
                    })
                    .collect::<Result<Vec<_>, InfrastructureFailure>>()?,
            )),
            ConstValueVisit::Choice { tag, fields, .. } => {
                let type_identity = project_type_id_to_canonical_identity(
                    metadata.type_id,
                    type_environment,
                    projection_context,
                )?;
                let variant_name = resolve_choice_variant_name(
                    metadata.type_id,
                    tag,
                    type_environment,
                    string_table,
                )?;
                let fields = fields
                    .into_iter()
                    .map(|field| {
                        let name = context
                            .path_fork
                            .component(*field.name)
                            .map(|name| string_table.resolve(name))
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(CompilerStage::ConstantEvaluation,
                                    "public-interface folded store choice field has no resolvable name",
                                )
                            })?;
                        let field_type_identity = project_type_id_to_canonical_identity(
                            field.type_id,
                            type_environment,
                            projection_context,
                        )?;
                        Ok(PublicFoldedField {
                            name: name.to_owned(),
                            type_identity: field_type_identity,
                            value: field.value,
                        })
                    })
                    .collect::<Result<Vec<_>, InfrastructureFailure>>()?;
                Ok(PublicFoldedValue::Choice {
                    type_identity: Box::new(type_identity),
                    variant_name,
                    fields,
                })
            }
            ConstValueVisit::Range { start, end } => Ok(PublicFoldedValue::Range {
                start: Box::new(start),
                end: Box::new(end),
            }),
            ConstValueVisit::Coerced(value) => {
                if let Some(inner_type) = coerced_inner_type
                    && (definition.is_some()
                        || matches!(
                            value,
                            PublicFoldedValue::AllocationDefinition { .. }
                                | PublicFoldedValue::AllocationReference { .. }
                                | PublicFoldedValue::AllocationCoercion { .. }
                        ))
                {
                    Ok(PublicFoldedValue::AllocationCoercion {
                        inner_type: Box::new(project_type(inner_type)?),
                        value: Box::new(value),
                        provenance: if definition.is_some() {
                            SyntheticInterfaceProvenance::empty()
                        } else {
                            metadata.synthetic_interface_provenance.clone()
                        },
                    })
                } else {
                    Ok(value)
                }
            }
            ConstValueVisit::OptionSome(value) => {
                Ok(PublicFoldedValue::OptionSome(Box::new(value)))
            }
            ConstValueVisit::OptionNone => Ok(PublicFoldedValue::OptionNone),
            ConstValueVisit::Template { template, folded } => Ok(PublicFoldedValue::ConstTemplate {
                template: template.portable().ok_or_else(|| InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Public value projection bypassed the typed-wrapper publication check.",
                ))?.clone(),
                folded: folded.map(owned_string).transpose()?,
            }),
        }?;
        Ok(match definition {
            Some(index) => PublicFoldedValue::AllocationDefinition {
                index,
                definition: Box::new(FoldedAllocationDefinition {
                    type_identity: project_type(metadata.type_id)?,
                    value,
                    provenance: metadata.synthetic_interface_provenance.clone(),
                }),
            },
            None => value,
        })
    };
    let value = if preserve_sharing {
        const_values.fold_value_graph(value_id, &mut visitor)?
    } else {
        const_values.fold_value(value_id, &mut |metadata, visit| {
            visitor(
                metadata,
                ConstValueGraphVisit::Value {
                    visit,
                    definition: None,
                    coerced_inner_type: None,
                },
            )
        })?
    };

    Ok((value, provenance))
}

/// Resolve a choice variant's stable name from the donor-local tag index.
///
/// WHAT: looks up the choice definition for the expression's `type_id` through the type
/// environment, finds the variant with the matching tag, and resolves its `StringId` name to
/// an owned `String`. This replaces the donor-local tag index with a stable variant name
/// while the local type environment and string table are available.
pub(crate) fn resolve_choice_variant_name(
    type_id: TypeId,
    tag: usize,
    type_environment: &TypeEnvironment,
    string_table: &StringTable,
) -> Result<String, InfrastructureFailure> {
    let variants = if type_environment
        .custom_type_for(type_id)
        .is_some_and(CustomTypeDefinition::has_variants)
    {
        type_environment.variants_for(type_id)
    } else {
        None
    }
    .ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            format!(
                "public-interface draft folded-value projection: the choice construct TypeId({}) \
             has no choice definition in the TypeEnvironment; a ChoiceConstruct must \
             resolve to a choice or generic choice instance",
                type_id.0
            ),
        )
    })?;

    let variant = variants.iter().find(|v| v.tag == tag).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            format!(
                "public-interface draft folded-value projection: the choice construct TypeId({}) \
             has no variant with tag {}; the tag is out of range",
                type_id.0, tag
            ),
        )
    })?;

    Ok(string_table.resolve(variant.name).to_owned())
}
