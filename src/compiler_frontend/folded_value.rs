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
    ConstValuePayload, ConstValueStore, ConstValueVisit, StoredConstTemplate,
};
use crate::compiler_frontend::ast::expressions::expression_store::MapEntry;
use crate::compiler_frontend::ast::templates::template_control_flow::{BindingTest, ChoiceTag};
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
use crate::compiler_frontend::folded_template::{
    BindingRead, ConstTemplatePattern, InsertCheck, LocalBindingField, LocalLeaves, PublicLeaves,
    PublicTemplateSites, SlotDefaultKind, SlotReceiver, SlotReceiverDefault, SlotReceiverValue,
    SlotValue, TemplateOccurrenceSite, TemplatePatternKind, TemplatePiece, TemplateReceiverSite,
    TemplateSites, TemplateSlot,
};
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::resource_identity::StableResourceOriginId;
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use moth_lexical::numeric::fixed_scalar::FixedScalarValue;
use rustc_hash::FxHashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

/// The donor is relative to the enclosing declaration until it crosses a package
/// boundary. A forwarded site keeps its first owner, not the forwarding module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FoldedSite {
    pub(crate) owner: Option<Arc<StablePackageIdentity>>,
    pub(crate) span: SourceSpan,
}

/// Diagnostic sidecar in physical postorder. A reference has its own site; the
/// definition wrapper and its payload are one occurrence. Not a semantic fact.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FoldedSites {
    pub(crate) occurrences: Vec<Option<FoldedSite>>,
    /// Template operands have independent allocation numbers. Keep their sites in import order
    /// without changing the occurrence ordinals visible in the surrounding graph.
    pub(crate) template_values: Vec<Option<FoldedSite>>,
}

impl FoldedSites {
    pub(crate) fn get(&self, index: usize) -> Option<(Option<&StablePackageIdentity>, SourceSpan)> {
        let site = self.occurrences.get(index)?.as_ref()?;
        Some((site.owner.as_deref(), site.span))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.occurrences.is_empty() && self.template_values.is_empty()
    }

    pub(crate) fn iter_sites_mut(&mut self) -> impl Iterator<Item = &mut FoldedSite> {
        self.occurrences
            .iter_mut()
            .chain(&mut self.template_values)
            .flatten()
    }
}

// ===========================================================================
//  Owned folded-value vocabulary
// ===========================================================================

/// One owned field inside a const record or choice variant payload.
///
/// WHAT: preserves the authored field name as an owned stable string, the field value's
/// canonical [`CanonicalTypeIdentity`], and the recursively owned folded value. The name
/// derives from the declaration path's last component while the donor-local string table is
/// available, so the field survives after donor-local `StringId` and `PathId`
/// identities are unavailable. The type identity lets import materialise nested values
/// without donor field declarations. Anonymous and named Custom Types retain their canonical
/// nominal identities, independently of the folded value's physical carrier.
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
    Resource(StableResourceOriginId, u32),
    SiteRoot(u32),
    /// The canonical target of a generated output, such as `/blog::hello`.
    GeneratedLink(String, u32),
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
    /// text, concatenating those pieces in authored order. Any other piece has no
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
                        OwnedFoldedStringPiece::Resource(..)
                        | OwnedFoldedStringPiece::SiteRoot(_)
                        | OwnedFoldedStringPiece::GeneratedLink(..) => {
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
            ConstStringPiece::Resource(resource, depth) => OwnedFoldedStringPiece::Resource(
                resources.try_origin(*resource)?.origin.clone(),
                *depth,
            ),
            ConstStringPiece::SiteRoot(depth) => OwnedFoldedStringPiece::SiteRoot(*depth),
            ConstStringPiece::GeneratedLink(target, depth) => {
                OwnedFoldedStringPiece::GeneratedLink(
                    string_table.resolve(*target).to_owned(),
                    *depth,
                )
            }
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
    /// The pattern is boxed to keep the recursive value enum small.
    ConstTemplate {
        template: Box<PublicConstTemplate>,
        folded: Option<OwnedFoldedString>,
    },
    /// An ordered homogeneous collection of folded values.
    Collection(Vec<PublicFoldedValue>),
    /// Insertion-ordered map entries. The declared map type supplies every key and value type.
    Map(Vec<MapEntry<PublicFoldedValue>>),
    /// A const record: ordered owned field names with recursively owned field values.
    Record(Vec<PublicFoldedField>),
    /// A choice variant with a stable variant name, the boxed choice type identity and
    /// ordered common fields followed by the selected variant's payload fields. The type identity
    /// is boxed to keep the recursive value enum small.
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
    /// Visit physical occurrences in the projection's postorder, without following
    /// references or entering templates' independent embedded value graphs.
    pub(crate) fn visit_occurrences<'a>(&'a self, visit: impl FnMut(&'a Self)) {
        self.walk_graph(|_| {}, visit);
    }

    pub(crate) fn allocation_definitions(&self) -> Vec<&FoldedAllocationDefinition> {
        let mut definitions = Vec::new();
        self.walk_graph(|definition| definitions.push(definition), |_| {});
        definitions
    }

    fn walk_graph<'a>(
        &'a self,
        mut define: impl FnMut(&'a FoldedAllocationDefinition),
        mut finish: impl FnMut(&'a Self),
    ) {
        let mut pending = vec![(self, false)];
        let mut next_definition = 0;
        while let Some((node, visited)) = pending.pop() {
            if visited {
                finish(node);
                continue;
            }
            let value = if let Self::AllocationDefinition { index, definition } = node {
                if *index != next_definition {
                    crate::compiler_bug!(
                        CompilerStage::ConstantEvaluation,
                        "folded allocation definitions are not in graph order"
                    );
                }
                next_definition += 1;
                define(definition);
                &definition.value
            } else {
                node
            };
            pending.push((node, true));
            match value {
                Self::AllocationCoercion { value, .. } | Self::OptionSome(value) => {
                    pending.push((value, false));
                }
                Self::Collection(items) => pending.extend(items.iter().rev().map(|v| (v, false))),
                Self::Map(entries) => pending.extend(
                    entries
                        .iter()
                        .rev()
                        .flat_map(|entry| [(&entry.value, false), (&entry.key, false)]),
                ),
                Self::Record(fields) | Self::Choice { fields, .. } => {
                    pending.extend(fields.iter().rev().map(|field| (&field.value, false)));
                }
                Self::Range { start, end } => {
                    pending.push((end, false));
                    pending.push((start, false));
                }
                Self::AllocationDefinition { .. } => unreachable!("a definition owns its payload"),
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
            Self::ConstTemplate { template, .. } => template.visit_type_identities(visitor),
            Self::Number(_)
            | Self::FixedScalar(_)
            | Self::Bool(_)
            | Self::Char(_)
            | Self::String(_)
            | Self::OptionNone
            | Self::AllocationReference { .. } => {}
        }
    }
}

/// An open const template in the owned public domain.
pub(crate) type PublicConstTemplate = ConstTemplatePattern<PublicLeaves>;
#[cfg(test)]
pub(crate) type PublicConstTemplateKind = TemplatePatternKind<PublicTemplateSlotKey>;
pub(crate) type PublicConstTemplatePiece = TemplatePiece<PublicLeaves>;
pub(crate) type PublicConstTemplateSlot = TemplateSlot<PublicLeaves>;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PublicTemplateSlotKey {
    Default,
    Named(String),
    Positional(usize),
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
    resolve_const_value_charged(const_values, value_id, |_| Ok(()))
}

pub(crate) fn resolve_const_value_charged<E: From<InfrastructureFailure>>(
    const_values: &ConstValueStore,
    value_id: ConstValueId,
    mut charge: impl FnMut(usize) -> Result<(), E>,
) -> Result<
    (
        ConstValueId,
        &ConstValuePayload,
        SyntheticInterfaceProvenance,
    ),
    E,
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
        let next = &metadata.synthetic_interface_provenance;
        if !next.is_subset_of(&provenance) {
            charge(provenance.union_allocation_bytes(next))?;
            provenance.merge(next);
        }

        match const_values.payload(current) {
            Some(ConstValuePayload::Coerced(inner)) => current = *inner,
            Some(value) => return Ok((current, value, provenance)),
            None => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "completed constant resolution found no stored payload.",
                )
                .into());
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
/// const-template publication instead retains provenance in each slot default because a rebuilt
/// default becomes a fresh local constant whose metadata must keep it.
pub(crate) fn owned_folded_string_from_const_value(
    const_values: &ConstValueStore,
    value_id: ConstValueId,
    resources: Option<&ModuleResourceTable>,
    string_table: &StringTable,
) -> Result<OwnedFoldedString, InfrastructureFailure> {
    let (value, _) = resolve_const_string_value(const_values, value_id)?;
    owned_folded_string_from_store_string(value, resources, string_table)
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
    project_folded_value(const_values, value_id, context, true, None)
}

/// Retain producer sites only at boundaries which publish authored data.
pub(crate) fn project_sited_value(
    const_values: &ConstValueStore,
    value_id: ConstValueId,
    context: &FoldedValueProjectionContext<'_>,
) -> Result<(PublicFoldedValue, FoldedSites), InfrastructureFailure> {
    let mut sites = FoldedSites::default();
    let (value, _) = project_folded_value(
        const_values,
        value_id,
        context,
        true,
        Some(SiteProjection {
            declarations: None,
            occurrences: &mut sites,
            embedded: false,
        }),
    )?;
    Ok((value, sites))
}

/// Convert one exported declaration value and collect the declaration sites of each template it
/// holds, in the order an import meets them.
pub(crate) fn convert_const_value_to_folded_value_with_sites(
    const_values: &ConstValueStore,
    value_id: ConstValueId,
    context: &FoldedValueProjectionContext<'_>,
    template_ranges: &mut PublicTemplateRangeProjection,
) -> Result<
    (
        PublicFoldedValue,
        SyntheticInterfaceProvenance,
        Vec<PublicTemplateSites>,
        FoldedSites,
    ),
    InfrastructureFailure,
> {
    let mut sites = Vec::new();
    let mut occurrences = FoldedSites::default();
    let (value, provenance) = project_folded_value(
        const_values,
        value_id,
        context,
        true,
        Some(SiteProjection {
            declarations: Some((&mut sites, template_ranges)),
            occurrences: &mut occurrences,
            embedded: false,
        }),
    )?;
    Ok((value, provenance, sites, occurrences))
}

/// Read-only configuration metadata consumes a value tree; it has no allocation semantics.
pub(crate) fn convert_const_value_to_folded_tree(
    const_values: &ConstValueStore,
    value_id: ConstValueId,
    context: &FoldedValueProjectionContext<'_>,
) -> Result<PublicFoldedValue, InfrastructureFailure> {
    project_folded_value(const_values, value_id, context, false, None).map(|(value, _)| value)
}

/// Shares projected ranges during a module's direct publication. The unchanged source store
/// keeps both allocations alive, so their addresses can identify them until projection ends.
#[derive(Default)]
pub(crate) struct PublicTemplateRangeProjection {
    checks: FxHashMap<*const InsertCheck<TypeId>, PublicInsertChecks>,
    check_sites: FxHashMap<CheckSiteSource, PublicInsertCheckSites>,
}

type PublicInsertChecks = Arc<[InsertCheck<CanonicalTypeIdentity>]>;
type PublicInsertCheckSites = Arc<[TemplateOccurrenceSite<Option<StablePackageIdentity>>]>;

/// Sites have independent backing and may differ even when their semantic checks are shared.
#[derive(PartialEq, Eq, Hash)]
enum CheckSiteSource {
    Authored(*const TemplateOccurrenceSite<Option<FrozenIdentityHandle>>),
    Missing(usize),
}

struct SiteProjection<'a> {
    declarations: Option<(
        &'a mut Vec<PublicTemplateSites>,
        &'a mut PublicTemplateRangeProjection,
    )>,
    occurrences: &'a mut FoldedSites,
    embedded: bool,
}

/// Visit the value graph in physical postorder. At each template, publish the declaration sites
/// before folding its independently rooted operands, as the import meets those sites in preorder.
fn project_folded_value(
    const_values: &ConstValueStore,
    value_id: ConstValueId,
    context: &FoldedValueProjectionContext<'_>,
    preserve_sharing: bool,
    mut sites: Option<SiteProjection<'_>>,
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
                       event: ConstValueGraphVisit<'_, PublicFoldedValue>,
                       mut sites: Option<&mut SiteProjection<'_>>| {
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
            ConstValueVisit::Choice { tag, fields } => {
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
            ConstValueVisit::Template { template, folded } => {
                if let Some((declarations, ranges)) =
                    sites.as_mut().and_then(|sites| sites.declarations.as_mut())
                {
                    declarations.push(public_template_sites(template, ranges));
                }
                Ok(PublicFoldedValue::ConstTemplate {
                    template: Box::new(export_template_pattern(
                        template.pattern(),
                        const_values,
                        context,
                        sites,
                    )?),
                    folded: folded.map(owned_string).transpose()?,
                })
            }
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
        const_values.fold_value_graph(value_id, &mut |row, event| {
            let coercion = matches!(
                &event,
                ConstValueGraphVisit::Value {
                    visit: ConstValueVisit::Coerced(_),
                    ..
                }
            );
            let value = visitor(&row.metadata, event, sites.as_mut())?;
            if let Some(sites) = &mut sites
                && (!coercion
                    || matches!(
                        &value,
                        PublicFoldedValue::AllocationCoercion { .. }
                            | PublicFoldedValue::AllocationDefinition { .. }
                    ))
            {
                let occurrences = if sites.embedded {
                    &mut sites.occurrences.template_values
                } else {
                    &mut sites.occurrences.occurrences
                };
                occurrences.push(const_values.occurrence_site(row));
            }
            Ok::<_, InfrastructureFailure>(value)
        })?
    } else {
        const_values.fold_value(value_id, &mut |metadata, visit| {
            visitor(
                metadata,
                ConstValueGraphVisit::Value {
                    visit,
                    definition: None,
                    coerced_inner_type: None,
                },
                None,
            )
        })?
    };

    Ok((value, provenance))
}

/// Publish a template's sites under the package that owns each one. A template without sites
/// keeps its place with empty ones.
fn public_template_sites(
    template: &StoredConstTemplate,
    ranges: &mut PublicTemplateRangeProjection,
) -> PublicTemplateSites {
    let package = |owner: &Option<FrozenIdentityHandle>| {
        owner.as_ref().and_then(|owner| owner.domain().cloned())
    };
    let empty_occurrence = || TemplateOccurrenceSite {
        span: None,
        owner: None,
    };
    let sites = template.sites();
    let checks = match sites {
        Some(sites) if !sites.checks.is_empty() => {
            let source = CheckSiteSource::Authored(sites.checks.as_ptr());
            let projected = ranges.check_sites.entry(source).or_insert_with(|| {
                sites
                    .checks
                    .iter()
                    .map(|site| site.map_owner(package))
                    .collect()
            });
            Arc::clone(projected)
        }
        None if !template.pattern().checks.is_empty() => {
            let count = template.pattern().checks.len();
            Arc::clone(
                ranges
                    .check_sites
                    .entry(CheckSiteSource::Missing(count))
                    .or_insert_with(|| (0..count).map(|_| empty_occurrence()).collect()),
            )
        }
        _ => Arc::default(),
    };
    match sites {
        Some(sites) => TemplateSites {
            declaration: sites.declaration,
            declarations: sites
                .declarations
                .iter()
                .map(|site| site.map_owner(package))
                .collect(),
            checks,
            receivers: sites
                .receivers
                .iter()
                .map(|site| TemplateReceiverSite {
                    default: site.default.as_ref().map(|site| site.map_owner(package)),
                    span: site.span,
                    owner: package(&site.owner),
                })
                .collect(),
            owner: package(&sites.owner),
        },
        None => TemplateSites {
            declaration: None,
            declarations: (0..template.pattern().declarations.len())
                .map(|_| empty_occurrence())
                .collect(),
            checks,
            receivers: template
                .pattern()
                .receivers
                .iter()
                .map(|_| TemplateReceiverSite {
                    default: None,
                    span: None,
                    owner: None,
                })
                .collect(),
            owner: None,
        },
    }
}

/// Map one stored template pattern to the owned public domain.
///
/// WHAT: projects outputs, operand checks and default types to canonical identities, fallbacks
///       and splices to folded values, text to owned strings and keys to owned names.
/// WHY: canonical projection needs the public surface's origin resolvers, which exist only at
///      export. Direct exports share the projection of immutable check ranges.
///      Contribution provenance is already part of `folded_provenance` and each fallback keeps
///      its own, so nested conversions do not widen the declaration's aggregate.
fn export_template_pattern(
    pattern: &ConstTemplatePattern<LocalLeaves>,
    const_values: &ConstValueStore,
    context: &FoldedValueProjectionContext<'_>,
    sites: Option<&mut SiteProjection<'_>>,
) -> Result<PublicConstTemplate, InfrastructureFailure> {
    TemplateExport {
        const_values,
        context,
        sites,
    }
    .pattern(pattern)
}

struct TemplateExport<'a, 'c, 's> {
    const_values: &'a ConstValueStore,
    context: &'a FoldedValueProjectionContext<'c>,
    sites: Option<&'a mut SiteProjection<'s>>,
}

impl TemplateExport<'_, '_, '_> {
    fn pattern(
        &mut self,
        pattern: &ConstTemplatePattern<LocalLeaves>,
    ) -> Result<PublicConstTemplate, InfrastructureFailure> {
        Ok(ConstTemplatePattern {
            kind: match &pattern.kind {
                TemplatePatternKind::Wrapper => TemplatePatternKind::Wrapper,
                TemplatePatternKind::SlotInsert(key) => {
                    TemplatePatternKind::SlotInsert(self.key(key))
                }
            },
            output: pattern
                .output
                .try_map(|type_id| self.type_identity(*type_id))?,
            declarations: pattern
                .declarations
                .iter()
                .map(|event| event.try_map(|output| output.try_map(|ty| self.type_identity(*ty))))
                .collect::<Result<_, _>>()?,
            receivers: pattern
                .receivers
                .iter()
                .map(|receiver| {
                    Ok(SlotReceiver {
                        key: self.key(&receiver.key),
                        output: receiver
                            .output
                            .try_map(|type_id| self.type_identity(*type_id))?,
                        consumes_value: receiver.consumes_value,
                        value: receiver
                            .value
                            .as_ref()
                            .map(|value| self.receiver_value(value))
                            .transpose()?,
                        replay_condition: receiver.replay_condition.as_ref().map(|chains| {
                            chains
                                .iter()
                                .map(|chain| chain.iter().map(|key| self.key(key)).collect())
                                .collect()
                        }),
                    })
                })
                .collect::<Result<_, InfrastructureFailure>>()?,
            checks: self.checks(&pattern.checks)?,
            pieces: self.pieces(&pattern.pieces)?,
            formatted_insert: pattern.formatted_insert,
            folded_provenance: pattern.folded_provenance.clone(),
        })
    }

    fn checks(
        &mut self,
        checks: &[InsertCheck<TypeId>],
    ) -> Result<PublicInsertChecks, InfrastructureFailure> {
        let context = self.context;
        let project = || {
            checks
                .iter()
                .map(|check| {
                    check.try_map(|type_id| {
                        project_type_id_to_canonical_identity(
                            *type_id,
                            context.type_environment,
                            context.projection_context,
                        )
                    })
                })
                .collect()
        };
        let Some((_, ranges)) = self
            .sites
            .as_mut()
            .and_then(|sites| sites.declarations.as_mut())
        else {
            return project();
        };
        if checks.is_empty() {
            return Ok(Arc::default());
        }
        match ranges.checks.entry(checks.as_ptr()) {
            Entry::Occupied(entry) => Ok(Arc::clone(entry.get())),
            Entry::Vacant(entry) => Ok(Arc::clone(entry.insert(project()?))),
        }
    }

    fn pieces(
        &mut self,
        pieces: &[TemplatePiece<LocalLeaves>],
    ) -> Result<Vec<PublicConstTemplatePiece>, InfrastructureFailure> {
        pieces.iter().map(|piece| self.piece(piece)).collect()
    }

    fn binding_read(
        &self,
        read: &BindingRead<LocalLeaves>,
    ) -> Result<BindingRead<PublicLeaves>, InfrastructureFailure> {
        read.try_map(
            |id| self.type_identity(*id),
            |field| match field {
                LocalBindingField::Common(index) => Ok(*index),
                LocalBindingField::Promised { .. } => Err(InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "A symbolic field reached template publication",
                )),
            },
        )
    }

    fn piece(
        &mut self,
        piece: &TemplatePiece<LocalLeaves>,
    ) -> Result<PublicConstTemplatePiece, InfrastructureFailure> {
        Ok(match piece {
            TemplatePiece::Text(value) => {
                TemplatePiece::Text(owned_folded_string_from_store_string(
                    value,
                    self.context.resources,
                    self.context.string_table,
                )?)
            }
            TemplatePiece::Provenance(provenance) => TemplatePiece::Provenance(provenance.clone()),
            TemplatePiece::Slot(slot) => TemplatePiece::Slot(TemplateSlot {
                key: self.key(&slot.key),
                default: slot
                    .default
                    .as_ref()
                    .map(|default| self.slot_value(default))
                    .transpose()?,
            }),
            TemplatePiece::InsertValue { whole, value } => TemplatePiece::InsertValue {
                whole: *whole,
                value: self.slot_value(value)?,
            },
            TemplatePiece::InsertChild { body } => TemplatePiece::InsertChild {
                body: self.pieces(body)?,
            },
            TemplatePiece::InsertControl { body } => TemplatePiece::InsertControl {
                body: self.pieces(body)?,
            },
            TemplatePiece::SuppliedGuard { key, body } => TemplatePiece::SuppliedGuard {
                key: self.key(key),
                body: self.pieces(body)?,
            },
            TemplatePiece::Splice(value) => TemplatePiece::Splice(self.value(*value)?),
            TemplatePiece::Member {
                output,
                inline,
                body,
            } => TemplatePiece::Member {
                output: output.try_map(|type_id| self.type_identity(*type_id))?,
                inline: *inline,
                body: self.pieces(body)?,
            },
            TemplatePiece::Group {
                output,
                escape_html,
                body,
            } => TemplatePiece::Group {
                output: output.try_map(|type_id| self.type_identity(*type_id))?,
                escape_html: *escape_html,
                body: self.pieces(body)?,
            },
            TemplatePiece::SlotLoop {
                key,
                output,
                source,
                bindings,
                value_lane,
                step,
                body,
            } => TemplatePiece::SlotLoop {
                key: self.key(key),
                output: output.try_map(|type_id| self.type_identity(*type_id))?,
                source: self.pieces(source)?,
                bindings: *bindings,
                value_lane: *value_lane,
                step: *step,
                body: self.pieces(body)?,
            },
            TemplatePiece::LoopHead {
                output,
                aggregate,
                wrapper,
            } => TemplatePiece::LoopHead {
                output: output.try_map(|type_id| self.type_identity(*type_id))?,
                aggregate: self.pieces(aggregate)?,
                wrapper: self.pieces(wrapper)?,
            },
            TemplatePiece::LoopAggregate => TemplatePiece::LoopAggregate,
            TemplatePiece::BindingTest { read, test, body } => TemplatePiece::BindingTest {
                read: self.binding_read(read)?,
                test: match test {
                    BindingTest::Is(value) => BindingTest::Is(*value),
                    BindingTest::Present(type_id) => {
                        BindingTest::Present(self.type_identity(*type_id)?)
                    }
                    BindingTest::ChoiceTag(ChoiceTag { type_id, variant }) => {
                        BindingTest::ChoiceTag(ChoiceTag {
                            type_id: self.type_identity(*type_id)?,
                            variant: resolve_choice_variant_name(
                                *type_id,
                                *variant,
                                self.context.type_environment,
                                self.context.string_table,
                            )?,
                        })
                    }
                    BindingTest::Equals { value, negated } => BindingTest::Equals {
                        value: self.slot_value(value)?,
                        negated: *negated,
                    },
                },
                body: self.pieces(body)?,
            },
            TemplatePiece::LoopItem { role, read } => TemplatePiece::LoopItem {
                role: *role,
                read: self.binding_read(read)?,
            },
            TemplatePiece::LoopIndex {
                role,
                level,
                coerced,
            } => TemplatePiece::LoopIndex {
                role: *role,
                level: *level,
                coerced: coerced
                    .map(|type_id| self.type_identity(type_id))
                    .transpose()?,
            },
        })
    }

    fn receiver_value(
        &mut self,
        value: &SlotReceiverValue<LocalLeaves>,
    ) -> Result<SlotReceiverValue<PublicLeaves>, InfrastructureFailure> {
        let default = if let Some(default) = &value.default {
            if default.kind == SlotDefaultKind::Local {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "A published typed default lacks its defining constant",
                ));
            }
            Some(Box::new(SlotReceiverDefault {
                kind: default.kind.clone(),
                value: self.value(default.value)?,
                provenance: default.provenance.clone(),
            }))
        } else {
            None
        };
        Ok(SlotReceiverValue {
            type_id: self.type_identity(value.type_id)?,
            body: value
                .body
                .as_ref()
                .map(|body| body.try_map(|ty| self.type_identity(*ty)))
                .transpose()?,
            default,
        })
    }

    fn slot_value(
        &mut self,
        value: &SlotValue<LocalLeaves>,
    ) -> Result<SlotValue<PublicLeaves>, InfrastructureFailure> {
        Ok(SlotValue {
            type_id: self.type_identity(value.type_id)?,
            value: self.value(value.value)?,
            provenance: value.provenance.clone(),
        })
    }

    fn value(&mut self, value: ConstValueId) -> Result<PublicFoldedValue, InfrastructureFailure> {
        let sites = self.sites.as_deref_mut().map(|sites| SiteProjection {
            declarations: sites
                .declarations
                .as_mut()
                .map(|(declarations, ranges)| (&mut **declarations, &mut **ranges)),
            occurrences: &mut *sites.occurrences,
            embedded: true,
        });
        project_folded_value(self.const_values, value, self.context, true, sites)
            .map(|(value, _)| value)
    }

    fn type_identity(
        &self,
        type_id: TypeId,
    ) -> Result<CanonicalTypeIdentity, InfrastructureFailure> {
        project_type_id_to_canonical_identity(
            type_id,
            self.context.type_environment,
            self.context.projection_context,
        )
    }

    fn key(
        &self,
        key: &crate::compiler_frontend::ast::templates::template::SlotKey,
    ) -> PublicTemplateSlotKey {
        use crate::compiler_frontend::ast::templates::template::SlotKey;
        match key {
            SlotKey::Default => PublicTemplateSlotKey::Default,
            SlotKey::Named(name) => {
                PublicTemplateSlotKey::Named(self.context.string_table.resolve(*name).to_owned())
            }
            SlotKey::Positional(position) => PublicTemplateSlotKey::Positional(*position),
        }
    }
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
