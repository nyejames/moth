//! The one const-template pattern shape, generic over its leaf domain.
//!
//! WHAT: an open const template keeps its stable output, one receiving contract per slot key,
//! completed occurrence defaults, typed contributions and guard structure. [`LocalLeaves`]
//! names leaves by the owning module's type, constant, string and slot identities.
//! [`PublicLeaves`] owns canonical types, folded values, owned strings and owned keys.
//! WHY: the donor stores the local form while its constant store is live. Export and import map
//! the same shape across the boundary, so rebuild reads one representation and no donor-local
//! identity crosses a module.

use std::fmt::Debug;
use std::hash::Hash;

use crate::compiler_frontend::ast::const_values::ConstValueId;
use crate::compiler_frontend::ast::const_values::store::{ConstStringPiece, ConstStringValue};
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template::SlotKey;
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, PublicFoldedValue, PublicTemplateSlotKey,
};
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;

/// The leaf identities one pattern domain uses.
pub(crate) trait TemplateLeaves: Clone + Debug + PartialEq + Eq + Hash {
    type Type: Clone + Debug + PartialEq + Eq + Hash;
    type Value: Clone + Debug + PartialEq + Eq + Hash;
    type Text: Clone + Debug + PartialEq + Eq + Hash;
    type Key: Clone + Debug + PartialEq + Eq + Hash;
}

/// Leaves owned by the module whose constant store holds the pattern.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct LocalLeaves;

impl TemplateLeaves for LocalLeaves {
    type Type = TypeId;
    type Value = ConstValueId;
    type Text = ConstStringValue;
    type Key = SlotKey;
}

/// Owned leaves that cross a module boundary.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PublicLeaves;

impl TemplateLeaves for PublicLeaves {
    type Type = CanonicalTypeIdentity;
    type Value = PublicFoldedValue;
    type Text = OwnedFoldedString;
    type Key = PublicTemplateSlotKey;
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
    pub(crate) conditional_child_wrappers: Vec<ConstTemplatePattern<L>>,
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
///      local wrapper does, including when one wrapper composes a local declaration with an
///      imported decorator. Sites stay beside the pattern, outside its contract, so moving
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
}

/// One authored text run, contribution or unresolved composition boundary.
///
/// WHAT: carries text runs, completed splices, grouped members, slots, direct insert children
/// and unresolved `$supplied` guards in authored order.
/// WHY: a guard keeps its authored body so a consumer that applies the wrapper again resolves
/// presence against its own routed contributions. A group keeps its decoration and its own fixed
/// capacity, and a member stays one element even when it contains open slots.
/// Which lexical bindings a published slot loop introduces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TemplateLoopBindings {
    pub(crate) item: bool,
    pub(crate) index: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TemplatePiece<L: TemplateLeaves> {
    Text(L::Text),
    /// A dependency of this output position. It contributes no text or output presence.
    Provenance(SyntheticInterfaceProvenance),
    Slot(TemplateSlot<L>),
    /// A direct character insert child, after its own decoration but before the receiving
    /// occurrence applies its edges.
    InsertChild {
        skip_parent_child_wrappers: bool,
        body: Vec<TemplatePiece<L>>,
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
    /// A splice boundary that keeps its decoration or its own fixed capacity.
    Group {
        output: TemplateOutput<L::Type>,
        wrappers: Vec<ConstTemplatePattern<L>>,
        body: Vec<TemplatePiece<L>>,
    },
    /// A structural slot loop retaining its source construction and one loop body.
    SlotLoop {
        key: L::Key,
        output: TemplateOutput<L::Type>,
        source: Vec<TemplatePiece<L>>,
        bindings: TemplateLoopBindings,
        body: Vec<TemplatePiece<L>>,
    },
    /// Item read of the enclosing slot loop at `level`, counted from the outermost loop.
    LoopItem {
        role: Option<OrderedContributionRole>,
        level: u32,
    },
    /// Index read of the enclosing slot loop at `level`, counted from the outermost loop.
    LoopIndex {
        role: Option<OrderedContributionRole>,
        level: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TemplateSlot<L: TemplateLeaves> {
    pub(crate) key: L::Key,
    /// `None` is an occurrence with no fallback. An empty value is an authored empty fallback.
    pub(crate) default: Option<SlotDefault<L>>,
    pub(crate) applied_child_wrappers: Vec<ConstTemplatePattern<L>>,
    pub(crate) child_wrappers: Vec<ConstTemplatePattern<L>>,
    pub(crate) skip_parent_child_wrappers: bool,
}

/// One occurrence-owned completed fallback of the receiving type.
///
/// WHAT: the value with its type and the provenance of every constant its donor resolved through.
/// WHY: a rebuilt fallback in another module is a fresh constant, so it must keep the donor's
/// dependency set instead of starting empty.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SlotDefault<L: TemplateLeaves> {
    pub(crate) type_id: L::Type,
    pub(crate) value: L::Value,
    pub(crate) provenance: SyntheticInterfaceProvenance,
}

impl<L: TemplateLeaves> ConstTemplatePattern<L> {
    /// Whether a reference must apply this template rather than read its folded String.
    ///
    /// WHAT: an insert helper, any declared receiver or a conditional child wrapper that itself
    ///       needs application.
    /// WHY: the receiver list is the authored schema, so a key whose only occurrence sat in a
    ///      selected-away body still opens the template.
    pub(crate) fn needs_application(&self) -> bool {
        matches!(self.kind, TemplatePatternKind::SlotInsert(_))
            || !self.receivers.is_empty()
            || self
                .conditional_child_wrappers
                .iter()
                .any(Self::needs_application)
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

fn local_piece_bytes(piece: &TemplatePiece<LocalLeaves>) -> usize {
    match piece {
        TemplatePiece::Text(ConstStringValue::Pieces(pieces)) => {
            std::mem::size_of_val::<[ConstStringPiece]>(pieces)
        }
        TemplatePiece::Text(ConstStringValue::Text(_)) | TemplatePiece::Splice(_) => 0,
        TemplatePiece::Provenance(provenance) => provenance.cloned_allocation_bytes(),
        TemplatePiece::InsertChild { body, .. }
        | TemplatePiece::SuppliedGuard { body, .. }
        | TemplatePiece::Member { body, .. } => cloned_slice_bytes(body, local_piece_bytes),
        TemplatePiece::SlotLoop { source, body, .. } => {
            cloned_slice_bytes(source, local_piece_bytes)
                .saturating_add(cloned_slice_bytes(body, local_piece_bytes))
        }
        TemplatePiece::LoopItem { .. } | TemplatePiece::LoopIndex { .. } => 0,
        TemplatePiece::Group { wrappers, body, .. } => cloned_slice_bytes(body, local_piece_bytes)
            .saturating_add(cloned_slice_bytes(
                wrappers,
                ConstTemplatePattern::cloned_allocation_bytes,
            )),
        TemplatePiece::Slot(slot) => slot
            .default
            .as_ref()
            .map_or(0, |default| default.provenance.cloned_allocation_bytes())
            .saturating_add(cloned_slice_bytes(
                &slot.applied_child_wrappers,
                ConstTemplatePattern::cloned_allocation_bytes,
            ))
            .saturating_add(cloned_slice_bytes(
                &slot.child_wrappers,
                ConstTemplatePattern::cloned_allocation_bytes,
            )),
    }
}

impl ConstTemplatePattern<PublicLeaves> {
    /// Visit every canonical type reachable through outputs, receivers, contributions and
    /// defaults, so a private type that only a slot mentions still enters interface closure.
    pub(crate) fn visit_type_identities(&self, visitor: &mut impl FnMut(&CanonicalTypeIdentity)) {
        self.output.visit(&mut |identity| identity.visit(visitor));
        for receiver in &self.receivers {
            receiver
                .output
                .visit(&mut |identity| identity.visit(visitor));
        }
        visit_piece_types(&self.pieces, visitor);
        for wrapper in &self.conditional_child_wrappers {
            wrapper.visit_type_identities(visitor);
        }
    }
}

fn visit_piece_types(
    pieces: &[TemplatePiece<PublicLeaves>],
    visitor: &mut impl FnMut(&CanonicalTypeIdentity),
) {
    for piece in pieces {
        match piece {
            TemplatePiece::Text(_)
            | TemplatePiece::Provenance(_)
            | TemplatePiece::LoopItem { .. }
            | TemplatePiece::LoopIndex { .. } => {}
            TemplatePiece::Splice(value) => value.visit_type_identities(visitor),
            TemplatePiece::Slot(slot) => {
                if let Some(default) = &slot.default {
                    default.type_id.visit(visitor);
                    default.value.visit_type_identities(visitor);
                }
                for wrapper in slot
                    .applied_child_wrappers
                    .iter()
                    .chain(&slot.child_wrappers)
                {
                    wrapper.visit_type_identities(visitor);
                }
            }
            TemplatePiece::InsertChild { body, .. } | TemplatePiece::SuppliedGuard { body, .. } => {
                visit_piece_types(body, visitor);
            }
            TemplatePiece::Member { output, body, .. } => {
                output.visit(&mut |identity| identity.visit(visitor));
                visit_piece_types(body, visitor);
            }
            TemplatePiece::Group {
                output,
                wrappers,
                body,
            } => {
                output.visit(&mut |identity| identity.visit(visitor));
                for wrapper in wrappers {
                    wrapper.visit_type_identities(visitor);
                }
                visit_piece_types(body, visitor);
            }
            TemplatePiece::SlotLoop {
                output,
                source,
                body,
                ..
            } => {
                output.visit(&mut |identity| identity.visit(visitor));
                visit_piece_types(source, visitor);
                visit_piece_types(body, visitor);
            }
        }
    }
}
