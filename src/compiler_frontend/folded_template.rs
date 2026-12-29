//! The one const-template pattern shape, generic over its leaf domain.
//!
//! WHAT: an open const template keeps its stable output, one receiving contract per slot key,
//! completed occurrence defaults, typed contributions and guard structure. [`LocalLeaves`]
//! names leaves by the owning module's type, constant, string and slot identities.
//! [`PublicLeaves`] owns canonical types, folded values, owned strings and owned keys.
//! WHY: the donor stores the local form while its constant store is live. Export and import map
//! the same shape across the boundary, so rebuild reads one representation and no donor-local
//! identity crosses a module. Sites for embedded values travel beside the folded graph, not in
//! these semantic leaves.

use std::fmt::Debug;
use std::hash::Hash;
use std::num::NonZeroI64;

use crate::compiler_frontend::ast::const_values::ConstValueId;
use crate::compiler_frontend::ast::const_values::store::{ConstStringPiece, ConstStringValue};
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template::SlotKey;
use crate::compiler_frontend::ast::templates::template_control_flow::{BindingTest, ChoiceTag};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, PublicFoldedValue, PublicTemplateSlotKey,
};
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;

/// The leaf identities one pattern domain uses.
pub(crate) trait TemplateLeaves: Clone + Debug + PartialEq + Eq + Hash {
    type Type: Clone + Debug + PartialEq + Eq + Hash;
    type Value: Clone + Debug + PartialEq + Eq + Hash;
    type Text: Clone + Debug + PartialEq + Eq + Hash;
    type Key: Clone + Debug + PartialEq + Eq + Hash;
    type Field: Clone + Debug + PartialEq + Eq + Hash;
    type Variant: Clone + Debug + PartialEq + Eq + Hash;
}

pub(crate) type StoredBindingTest<L> = BindingTest<
    <L as TemplateLeaves>::Type,
    SlotValue<L>,
    ChoiceTag<<L as TemplateLeaves>::Type, <L as TemplateLeaves>::Variant>,
>;

/// Leaves owned by the module whose constant store holds the pattern.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct LocalLeaves;

impl TemplateLeaves for LocalLeaves {
    type Type = TypeId;
    type Value = ConstValueId;
    type Text = ConstStringValue;
    type Key = SlotKey;
    type Field = LocalBindingField;
    type Variant = usize;
}

/// Owned leaves that cross a module boundary.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PublicLeaves;

impl TemplateLeaves for PublicLeaves {
    type Type = CanonicalTypeIdentity;
    type Value = PublicFoldedValue;
    type Text = OwnedFoldedString;
    type Key = PublicTemplateSlotKey;
    type Field = u32;
    type Variant = String;
}

/// What one construction produces: text, bounded characters or an ordered collection.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TemplateOutput<T> {
    Text,
    FixedText(T),
    Ordered { collection: T, element: T },
}

impl<T> TemplateOutput<T> {
    pub(crate) fn try_map<U, E>(
        &self,
        mut map: impl FnMut(&T) -> Result<U, E>,
    ) -> Result<TemplateOutput<U>, E> {
        Ok(match self {
            Self::Text => TemplateOutput::Text,
            Self::FixedText(collection) => TemplateOutput::FixedText(map(collection)?),
            Self::Ordered {
                collection,
                element,
            } => TemplateOutput::Ordered {
                collection: map(collection)?,
                element: map(element)?,
            },
        })
    }

    fn contract_type(&self) -> Option<&T> {
        match self {
            Self::Text => None,
            // The element is derived from the collection. A public alias may name
            // the whole collection without separately naming its element.
            Self::FixedText(collection) | Self::Ordered { collection, .. } => Some(collection),
        }
    }

    fn visit(&self, visit: &mut impl FnMut(&T)) {
        match self {
            Self::Text => {}
            Self::FixedText(collection) => visit(collection),
            Self::Ordered {
                collection,
                element,
            } => {
                visit(collection);
                visit(element);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TemplatePatternKind<K> {
    Wrapper,
    SlotInsert(K),
}

/// One open const template.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ConstTemplatePattern<L: TemplateLeaves> {
    pub(crate) kind: TemplatePatternKind<L::Key>,
    pub(crate) output: TemplateOutput<L::Type>,
    /// One receiving contract per key, including a key whose only occurrence sat in a body the
    /// declaration selected away.
    pub(crate) receivers: Vec<SlotReceiver<L>>,
    pub(crate) pieces: Vec<TemplatePiece<L>>,
    /// A formatted insert body: `pieces` hold its formatter's text rather than its authored
    /// operands, so only a text receiver can take them.
    pub(crate) formatted_insert: bool,
    /// Dependencies of the companion folded String, excluding guards retained only for reuse.
    pub(crate) folded_provenance: SyntheticInterfaceProvenance,
}

/// Where one pattern and its receivers were declared, for diagnostics only.
///
/// WHAT: the declaration site and one site per receiver in the pattern's receiver order. Each
///       site carries the source domain that owns it. A local owner is a frozen identity handle,
///       `None` for the holding module. A public owner is the donor package, `None` for the
///       exporting one.
/// WHY: an imported wrapper's diagnostics label its donor declaration and slots exactly as a
///      local wrapper does. Sites stay beside the pattern, outside its contract, so moving
///      source never changes what a consumer receives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TemplateSites<O> {
    pub(crate) declaration: Option<SourceSpan>,
    pub(crate) receivers: Box<[TemplateReceiverSite<O>]>,
    pub(crate) owner: O,
}

/// One receiver's declaration site and the source domain that owns it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TemplateReceiverSite<O> {
    pub(crate) span: Option<SourceSpan>,
    pub(crate) owner: O,
}

/// Sites as the holding module's constant store keeps them.
pub(crate) type LocalTemplateSites = TemplateSites<Option<FrozenIdentityHandle>>;

/// Sites as a public interface publishes them.
pub(crate) type PublicTemplateSites = TemplateSites<Option<StablePackageIdentity>>;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SlotReceiver<L: TemplateLeaves> {
    pub(crate) key: L::Key,
    pub(crate) output: TemplateOutput<L::Type>,
    /// A guard-only key decides presence and renders no payload.
    pub(crate) consumes_value: bool,
    /// Guard-key chains under which a value occurrence replays, outermost guard first.
    /// `None` means an unconditional occurrence consumes the value.
    pub(crate) replay_condition: Option<Vec<Vec<L::Key>>>,
    /// Present when the key takes one typed value. `output` is then the lane its reads replay.
    pub(crate) value: Option<SlotReceiverValue<L::Type>>,
}

/// The contract shared by every read of one typed value.
///
/// WHY: the default's value stays in the pieces, on the first remaining read of the key. A
///      template can select away every read, and its applications must still know whether they
///      may omit the value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SlotReceiverValue<T> {
    pub(crate) type_id: T,
    /// What an insert body builds. Without one, its single expression is the value.
    pub(crate) body: Option<TemplateOutput<T>>,
    pub(crate) default: SlotReceiverDefault,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SlotReceiverDefault {
    /// Every application supplies the value.
    Required,
    /// An optional type without an authored default falls back to `none`.
    Implied,
    Authored,
}

impl<T> SlotReceiverValue<T> {
    pub(crate) fn try_map<U, E>(
        &self,
        mut map: impl FnMut(&T) -> Result<U, E>,
    ) -> Result<SlotReceiverValue<U>, E> {
        Ok(SlotReceiverValue {
            type_id: map(&self.type_id)?,
            body: self
                .body
                .as_ref()
                .map(|body| body.try_map(&mut map))
                .transpose()?,
            default: self.default,
        })
    }
}

/// Which lexical bindings a published slot loop introduces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TemplateLoopBindings {
    pub(crate) item: bool,
    pub(crate) index: bool,
}

/// An open slot loop can be validated before a generic receiver has storage. Only
/// concrete slots can leave the owner's local template store.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum LocalBindingField {
    Common(u32),
    Promised { name: StringId, type_id: TypeId },
}

/// A read of the lexical slot binding at `level`, counted from the outermost.
/// The field chain runs from the outermost owner to the final value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BindingRead<L: TemplateLeaves> {
    pub(crate) level: u32,
    pub(crate) fields: Box<[L::Field]>,
    pub(crate) coerced: Option<L::Type>,
}

impl<L: TemplateLeaves> BindingRead<L> {
    pub(crate) fn try_map<U: TemplateLeaves, E>(
        &self,
        map: impl FnOnce(&L::Type) -> Result<U::Type, E>,
        field: impl FnMut(&L::Field) -> Result<U::Field, E>,
    ) -> Result<BindingRead<U>, E> {
        Ok(BindingRead {
            level: self.level,
            fields: self.fields.iter().map(field).collect::<Result<_, _>>()?,
            coerced: self.coerced.as_ref().map(map).transpose()?,
        })
    }
}

/// One authored text run, contribution or unresolved composition boundary.
///
/// WHAT: carries text runs, completed splices, grouped members, slots, direct insert children
/// and unresolved `if from` guards in authored order.
/// WHY: a guard keeps its authored body so a consumer that applies the wrapper again resolves
/// presence against its own routed contributions. A group keeps its own fixed capacity, and a
/// member stays one element even when it contains open slots.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TemplatePiece<L: TemplateLeaves> {
    Text(L::Text),
    /// A dependency of this output position. It contributes no text or output presence.
    Provenance(SyntheticInterfaceProvenance),
    Slot(TemplateSlot<L>),
    /// A direct character insert child. It stays one contribution until the receiving
    /// occurrence routes it.
    InsertChild {
        body: Vec<TemplatePiece<L>>,
    },
    /// What an authored branch or loop of an insert selected. A receiver routes its members
    /// one by one, and refuses it where it takes one value.
    InsertControl {
        body: Vec<TemplatePiece<L>>,
    },
    /// The one completed expression an insert supplies.
    InsertValue {
        /// Whether `[in key, value]` supplies it as a whole argument, rather than as the
        /// only child of a body.
        whole: bool,
        value: SlotValue<L>,
    },
    SuppliedGuard {
        key: L::Key,
        body: Vec<TemplatePiece<L>>,
    },
    /// A selected ordered run of completed elements, including an empty one. Its collection has
    /// the enclosing construction's type.
    Splice(L::Value),
    /// One element of the enclosing ordered construction.
    Member {
        output: TemplateOutput<L::Type>,
        inline: bool,
        body: Vec<TemplatePiece<L>>,
    },
    /// A boundary that keeps its own fixed capacity or escapes its composed text.
    Group {
        output: TemplateOutput<L::Type>,
        escape_html: bool,
        body: Vec<TemplatePiece<L>>,
    },
    /// A structural slot loop retaining its source construction and one loop body.
    SlotLoop {
        key: L::Key,
        output: TemplateOutput<L::Type>,
        source: Vec<TemplatePiece<L>>,
        bindings: TemplateLoopBindings,
        /// See [`TirSlotLoopSource::value_lane`](crate::compiler_frontend::ast::templates::tir::TirSlotLoopSource).
        value_lane: bool,
        /// See [`TirSlotLoopSource::step`](crate::compiler_frontend::ast::templates::tir::TirSlotLoopSource).
        step: NonZeroI64,
        body: Vec<TemplatePiece<L>>,
    },
    /// A loop head around iterations whose output only an application decides.
    ///
    /// WHAT: `aggregate` holds what the iterations contribute and `wrapper` the applied head,
    ///       reading the completed aggregate through its [`Self::LoopAggregate`] markers.
    /// WHY: the head renders once, and only if some iteration emits output.
    LoopHead {
        /// What the iterations build. The head builds the enclosing construction's output.
        output: TemplateOutput<L::Type>,
        aggregate: Vec<TemplatePiece<L>>,
        wrapper: Vec<TemplatePiece<L>>,
    },
    /// The completed aggregate of the loop head whose `wrapper` most closely encloses it.
    LoopAggregate,
    /// A selection on a read of a lexical binding. A present capture binds the payload one
    /// level deeper than every enclosing binding.
    BindingTest {
        read: BindingRead<L>,
        test: StoredBindingTest<L>,
        body: Vec<TemplatePiece<L>>,
    },
    /// Item read of an enclosing slot loop, whole or through its common fields.
    LoopItem {
        role: Option<OrderedContributionRole>,
        read: BindingRead<L>,
    },
    /// Index read of the enclosing slot loop at `level`, counted from the outermost loop.
    LoopIndex {
        role: Option<OrderedContributionRole>,
        level: u32,
        /// The type this read is coerced to, when it isn't the binding's own.
        coerced: Option<L::Type>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TemplateSlot<L: TemplateLeaves> {
    pub(crate) key: L::Key,
    /// `None` is an occurrence with no fallback. An empty value is an authored empty fallback.
    pub(crate) default: Option<SlotValue<L>>,
}

/// One completed typed value: an occurrence's own fallback or an insert's whole operand.
///
/// WHAT: the value with its type and the provenance of every constant its donor resolved through.
/// WHY: a rebuilt value in another module is a fresh constant, so it must keep the donor's
///      dependency set instead of starting empty.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SlotValue<L: TemplateLeaves> {
    pub(crate) type_id: L::Type,
    pub(crate) value: L::Value,
    pub(crate) provenance: SyntheticInterfaceProvenance,
}

impl<L: TemplateLeaves> ConstTemplatePattern<L> {
    /// Whether a reference must apply this template rather than read its folded String.
    ///
    /// WHAT: an insert helper or any declared receiver.
    /// WHY: the receiver list is the authored schema, so a key whose only occurrence sat in a
    ///      selected-away body still opens the template.
    pub(crate) fn needs_application(&self) -> bool {
        matches!(self.kind, TemplatePatternKind::SlotInsert(_)) || !self.receivers.is_empty()
    }
}

impl ConstTemplatePattern<LocalLeaves> {
    /// Heap copied when an occurrence retains an independent copy of this pattern.
    pub(crate) fn cloned_allocation_bytes(&self) -> usize {
        cloned_slice_bytes(&self.receivers, |receiver| {
            receiver.replay_condition.as_ref().map_or(0, |chains| {
                cloned_slice_bytes(chains, |chain| std::mem::size_of_val(chain.as_slice()))
            })
        })
        .saturating_add(cloned_slice_bytes(&self.pieces, local_piece_bytes))
        .saturating_add(self.folded_provenance.cloned_allocation_bytes())
    }
}

fn cloned_slice_bytes<T>(items: &[T], allocation: impl Fn(&T) -> usize) -> usize {
    items
        .iter()
        .fold(std::mem::size_of_val(items), |bytes, item| {
            bytes.saturating_add(allocation(item))
        })
}

fn local_piece_bytes(piece: &TemplatePiece<LocalLeaves>) -> usize {
    match piece {
        TemplatePiece::Text(ConstStringValue::Pieces(pieces)) => {
            std::mem::size_of_val::<[ConstStringPiece]>(pieces)
        }
        TemplatePiece::Text(ConstStringValue::Text(_)) | TemplatePiece::Splice(_) => 0,
        TemplatePiece::Provenance(provenance) => provenance.cloned_allocation_bytes(),
        TemplatePiece::InsertChild { body }
        | TemplatePiece::InsertControl { body }
        | TemplatePiece::SuppliedGuard { body, .. }
        | TemplatePiece::Member { body, .. }
        | TemplatePiece::Group { body, .. } => cloned_slice_bytes(body, local_piece_bytes),
        TemplatePiece::BindingTest { read, body, .. } => {
            std::mem::size_of_val::<[LocalBindingField]>(&read.fields)
                .saturating_add(cloned_slice_bytes(body, local_piece_bytes))
        }
        TemplatePiece::SlotLoop {
            source: first,
            body: second,
            ..
        }
        | TemplatePiece::LoopHead {
            aggregate: first,
            wrapper: second,
            ..
        } => cloned_slice_bytes(first, local_piece_bytes)
            .saturating_add(cloned_slice_bytes(second, local_piece_bytes)),
        TemplatePiece::LoopItem { read, .. } => {
            std::mem::size_of_val::<[LocalBindingField]>(&read.fields)
        }
        TemplatePiece::LoopIndex { .. } | TemplatePiece::LoopAggregate => 0,
        TemplatePiece::Slot(slot) => slot
            .default
            .as_ref()
            .map_or(0, |default| default.provenance.cloned_allocation_bytes()),
        TemplatePiece::InsertValue { value, .. } => value.provenance.cloned_allocation_bytes(),
    }
}

impl ConstTemplatePattern<PublicLeaves> {
    /// Visit every canonical type reachable through outputs, receivers, contributions and
    /// defaults, so a private type that only a slot mentions still enters interface closure.
    pub(crate) fn visit_type_identities(&self, visitor: &mut impl FnMut(&CanonicalTypeIdentity)) {
        self.visit_dependencies(&mut |leaf| match leaf {
            TemplateDependency::Type(ty) => ty.visit(visitor),
            TemplateDependency::Value(value) => value.visit_type_identities(visitor),
        });
    }
}

/// Local and published templates have the same dependencies. Only the local
/// store can follow a value ID; the published graph already owns its children.
pub(crate) enum TemplateDependency<'a, L: TemplateLeaves> {
    Type(&'a L::Type),
    Value(&'a L::Value),
}

impl<L: TemplateLeaves> ConstTemplatePattern<L> {
    /// Inspect source contracts in diagnostic order. The receiver index identifies the
    /// issuing slot, if any. Completed defaults and predicate operands are not inputs.
    pub(crate) fn find_contract_type<R>(
        &self,
        mut check: impl FnMut(&L::Type) -> Option<R>,
    ) -> Option<(R, Option<usize>)> {
        for (index, receiver) in self.receivers.iter().enumerate() {
            let value_match = receiver.value.as_ref().and_then(|value| {
                check(&value.type_id)
                    .or_else(|| value.body.as_ref()?.contract_type().and_then(&mut check))
            });
            if let Some(found) =
                value_match.or_else(|| receiver.output.contract_type().and_then(&mut check))
            {
                return Some((found, Some(index)));
            }
        }
        self.output
            .contract_type()
            .and_then(&mut check)
            .or_else(|| find_piece_contract(&self.pieces, &mut check))
            .map(|found| (found, None))
    }

    pub(crate) fn visit_dependencies(&self, visitor: &mut impl FnMut(TemplateDependency<'_, L>)) {
        let mut visit_type = |identity: &L::Type| visitor(TemplateDependency::Type(identity));
        self.output.visit(&mut visit_type);
        for receiver in &self.receivers {
            receiver.output.visit(&mut visit_type);
            if let Some(value) = &receiver.value {
                visit_type(&value.type_id);
                if let Some(body) = &value.body {
                    body.visit(&mut visit_type);
                }
            }
        }
        visit_piece_types(&self.pieces, visitor);
    }
}

fn find_piece_contract<L: TemplateLeaves, R>(
    pieces: &[TemplatePiece<L>],
    check: &mut impl FnMut(&L::Type) -> Option<R>,
) -> Option<R> {
    pieces.iter().find_map(|piece| match piece {
        TemplatePiece::SlotLoop {
            output,
            source: first,
            body: second,
            ..
        }
        | TemplatePiece::LoopHead {
            output,
            aggregate: first,
            wrapper: second,
        } => output
            .contract_type()
            .and_then(&mut *check)
            .or_else(|| find_piece_contract(first, check))
            .or_else(|| find_piece_contract(second, check)),
        TemplatePiece::Member { output, body, .. } | TemplatePiece::Group { output, body, .. } => {
            output
                .contract_type()
                .and_then(&mut *check)
                .or_else(|| find_piece_contract(body, check))
        }
        TemplatePiece::InsertChild { body }
        | TemplatePiece::InsertControl { body }
        | TemplatePiece::SuppliedGuard { body, .. }
        | TemplatePiece::BindingTest { body, .. } => find_piece_contract(body, check),
        TemplatePiece::InsertValue { value, .. } => check(&value.type_id),
        TemplatePiece::Slot(_)
        | TemplatePiece::Splice(_)
        | TemplatePiece::Text(_)
        | TemplatePiece::Provenance(_)
        | TemplatePiece::LoopItem { .. }
        | TemplatePiece::LoopIndex { .. }
        | TemplatePiece::LoopAggregate => None,
    })
}

fn visit_piece_types<L: TemplateLeaves>(
    pieces: &[TemplatePiece<L>],
    visitor: &mut impl FnMut(TemplateDependency<'_, L>),
) {
    use TemplateDependency::{Type, Value};
    for piece in pieces {
        match piece {
            TemplatePiece::Text(_)
            | TemplatePiece::Provenance(_)
            | TemplatePiece::LoopAggregate => {}
            TemplatePiece::LoopItem {
                read: BindingRead { coerced, .. },
                ..
            }
            | TemplatePiece::LoopIndex { coerced, .. } => {
                if let Some(type_id) = coerced {
                    visitor(Type(type_id));
                }
            }
            TemplatePiece::Splice(value) => visitor(Value(value)),
            TemplatePiece::Slot(slot) => {
                if let Some(default) = &slot.default {
                    visitor(Type(&default.type_id));
                    visitor(Value(&default.value));
                }
            }
            TemplatePiece::InsertValue { value, .. } => {
                visitor(Type(&value.type_id));
                visitor(Value(&value.value));
            }
            TemplatePiece::InsertChild { body }
            | TemplatePiece::InsertControl { body }
            | TemplatePiece::SuppliedGuard { body, .. } => {
                visit_piece_types(body, visitor);
            }
            TemplatePiece::Member { output, body, .. }
            | TemplatePiece::Group { output, body, .. } => {
                output.visit(&mut |identity| visitor(Type(identity)));
                visit_piece_types(body, visitor);
            }
            TemplatePiece::BindingTest { read, test, body } => {
                if let Some(type_id) = &read.coerced {
                    visitor(Type(type_id));
                }
                if let BindingTest::Present(type_id)
                | BindingTest::ChoiceTag(ChoiceTag { type_id, .. }) = test
                {
                    visitor(Type(type_id));
                }
                if let Some(constant) = test.constant() {
                    visitor(Type(&constant.type_id));
                    visitor(Value(&constant.value));
                }
                visit_piece_types(body, visitor);
            }
            TemplatePiece::SlotLoop {
                output,
                source: first,
                body: second,
                ..
            }
            | TemplatePiece::LoopHead {
                output,
                aggregate: first,
                wrapper: second,
            } => {
                output.visit(&mut |identity| visitor(Type(identity)));
                visit_piece_types(first, visitor);
                visit_piece_types(second, visitor);
            }
        }
    }
}
