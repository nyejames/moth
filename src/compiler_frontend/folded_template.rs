//! The one const-template pattern shape, generic over its leaf domain.
//!
//! WHAT: an open const template keeps its stable output, one receiving contract per slot key,
//! shared typed defaults, collecting occurrence defaults, contributions and the ordered guard/read
//! declarations. [`LocalLeaves`]
//! names leaves by the owning module's type, constant, string and slot identities.
//! [`PublicLeaves`] owns canonical types, folded values, owned strings and owned keys.
//! WHY: the donor stores the local form while its constant store is live. Export and import map
//! the same shape across the boundary, so rebuild reads one representation and no donor-local
//! identity crosses a module. Sites for embedded values travel beside the folded graph, not in
//! these semantic leaves.

use std::fmt::Debug;
use std::hash::Hash;
use std::num::NonZeroI64;
use std::sync::Arc;

use crate::compiler_frontend::ast::const_values::ConstValueId;
use crate::compiler_frontend::ast::const_values::store::{ConstStringPiece, ConstStringValue};
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template::SlotKey;
use crate::compiler_frontend::ast::templates::template_control_flow::{BindingTest, ChoiceTag};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::compiler_messages::OrderedConstructionRestriction;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, PublicFoldedValue, PublicTemplateSlotKey,
};
use crate::compiler_frontend::semantic_identity::{ConstSiteOrigin, StablePackageIdentity};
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

/// One authored declaration event in a template's ordered slot stream.
///
/// WHAT: a guard occurrence, a value read, or the end of the innermost guard body. `receiver`
///       indexes [`ConstTemplatePattern::receivers`] in its checked order.
/// WHY: selection can drop pieces, but the declaration order still owns which occurrence first
///      declares a key, its fixed or inherited receiving output, and where conflicts and
///      diagnostics point. Source positions stay in [`TemplateSites`], outside this contract.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SlotDeclaration<T> {
    /// An `if from` guard occurrence. `fixed` is its own receiving output; `None` inherits
    /// the output in force where the guard is applied.
    Guard {
        receiver: usize,
        fixed: Option<TemplateOutput<T>>,
    },
    /// A value read of the key. A fixed read uses the checked receiver's output; a typed
    /// read is always fixed. `inherited` marks a read whose output was inherited.
    Read {
        receiver: usize,
        inherited: bool,
        /// Only this position introduces the key's checked default during agreement.
        declares_default: bool,
        /// A collecting default is checked only on omission, never shared by key.
        fallback: Option<TemplateOutput<T>>,
    },
    /// Closes the innermost open guard.
    EndGuard,
}

impl<T> SlotDeclaration<T> {
    pub(crate) fn try_map<U, E>(
        &self,
        output: impl FnOnce(&TemplateOutput<T>) -> Result<TemplateOutput<U>, E>,
    ) -> Result<SlotDeclaration<U>, E> {
        Ok(match *self {
            Self::Guard {
                receiver,
                ref fixed,
            } => SlotDeclaration::Guard {
                receiver,
                fixed: fixed.as_ref().map(output).transpose()?,
            },
            Self::Read {
                receiver,
                inherited,
                declares_default,
                ref fallback,
            } => SlotDeclaration::Read {
                fallback: fallback.as_ref().map(output).transpose()?,
                receiver,
                inherited,
                declares_default,
            },
            Self::EndGuard => SlotDeclaration::EndGuard,
        })
    }
}

/// Receiver compatibility that a stored colon insert leaves for its immediate supply.
/// This stream retains authored order independently of whether any operand produced output.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum InsertCheck<T> {
    Control,
    Raw,
    Restricted {
        restriction: OrderedConstructionRestriction,
        guard_body: bool,
    },
    Member {
        ty: T,
        read: bool,
        present: bool,
    },
    Collecting,
    Stream(TemplateOutput<T>),
}

impl<T> InsertCheck<T> {
    pub(crate) fn try_map<U, E>(
        &self,
        mut map: impl FnMut(&T) -> Result<U, E>,
    ) -> Result<InsertCheck<U>, E> {
        Ok(match self {
            Self::Control => InsertCheck::Control,
            Self::Raw => InsertCheck::Raw,
            Self::Restricted {
                restriction,
                guard_body,
            } => InsertCheck::Restricted {
                restriction: *restriction,
                guard_body: *guard_body,
            },
            Self::Member { ty, read, present } => InsertCheck::Member {
                ty: map(ty)?,
                read: *read,
                present: *present,
            },
            Self::Collecting => InsertCheck::Collecting,
            Self::Stream(output) => InsertCheck::Stream(output.try_map(map)?),
        })
    }

    fn contract_type(&self) -> Option<&T> {
        match self {
            Self::Member { ty, .. } => Some(ty),
            Self::Stream(output) => output.contract_type(),
            Self::Control | Self::Raw | Self::Restricted { .. } | Self::Collecting => None,
        }
    }

    fn visit_types(&self, visit: &mut impl FnMut(&T)) {
        match self {
            Self::Member { ty, .. } => visit(ty),
            Self::Stream(output) => output.visit(visit),
            Self::Control | Self::Raw | Self::Restricted { .. } | Self::Collecting => {}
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
    /// Authored guard and read events in source order, independent of the selected pieces.
    pub(crate) declarations: Vec<SlotDeclaration<L::Type>>,
    /// Immutable: aliases and rebuilt occurrences share the original backing.
    pub(crate) checks: Arc<[InsertCheck<L::Type>]>,
    pub(crate) pieces: Vec<TemplatePiece<L>>,
    /// A formatted insert body: `pieces` hold its formatter's text rather than its authored
    /// operands, so only a text receiver can take them.
    pub(crate) formatted_insert: bool,
    /// Dependencies of the companion folded String, excluding guards retained only for reuse.
    pub(crate) folded_provenance: SyntheticInterfaceProvenance,
}

/// Where a pattern, its operand checks and its receivers were authored, for diagnostics only.
///
/// WHAT: the pattern site and parallel sites for declaration events, operand checks and receivers.
///       Each site carries the source domain that owns it. A local owner is a frozen identity handle,
///       `None` for the holding module. A public owner is the donor package, `None` for the
///       exporting one.
/// WHY: an imported wrapper's diagnostics label its donor declaration and slots exactly as a
///      local wrapper does. Sites stay beside the pattern, outside its contract, so moving
///      source never changes what a consumer receives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TemplateSites<O> {
    pub(crate) declaration: Option<SourceSpan>,
    /// One site per declaration event in the pattern, in the same order. An `EndGuard` event
    /// has an empty site.
    pub(crate) declarations: Box<[TemplateOccurrenceSite<O>]>,
    pub(crate) checks: Arc<[TemplateOccurrenceSite<O>]>,
    pub(crate) receivers: Box<[TemplateReceiverSite<O>]>,
    pub(crate) owner: O,
}

/// One receiver's declaration site and the source domain that owns it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TemplateReceiverSite<O> {
    /// The author can be a later read, even one composed from another package.
    pub(crate) default: Option<TemplateOccurrenceSite<O>>,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) owner: O,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TemplateOccurrenceSite<O> {
    pub(crate) span: Option<SourceSpan>,
    pub(crate) owner: O,
}

impl<O> TemplateOccurrenceSite<O> {
    pub(crate) fn map_owner<P>(&self, map: impl FnOnce(&O) -> P) -> TemplateOccurrenceSite<P> {
        TemplateOccurrenceSite {
            span: self.span,
            owner: map(&self.owner),
        }
    }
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
    pub(crate) value: Option<SlotReceiverValue<L>>,
}

/// One checked lane value per typed key, independent of which reads survived selection.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SlotReceiverValue<L: TemplateLeaves> {
    pub(crate) type_id: L::Type,
    pub(crate) body: Option<TemplateOutput<L::Type>>,
    pub(crate) default: Option<Box<SlotReceiverDefault<L>>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SlotReceiverDefault<L: TemplateLeaves> {
    /// The checked value already has the receiver output's result type.
    pub(crate) value: L::Value,
    pub(crate) provenance: SyntheticInterfaceProvenance,
    pub(crate) kind: SlotDefaultKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SlotDefaultKind {
    Implied,
    Authored(Arc<ConstSiteOrigin>),
    /// A body-local declaration outside a publishable constant domain.
    Local,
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
    /// Only a collecting occurrence carries a fallback here. Typed reads use their receiver.
    pub(crate) default: Option<SlotValue<L>>,
}

/// One completed value: a shared or occurrence default, predicate operand or whole insert.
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
            let default = receiver.value.as_ref().and_then(|v| v.default.as_deref());
            let bytes = default.map_or(0, |d| {
                std::mem::size_of_val(d).saturating_add(d.provenance.cloned_allocation_bytes())
            });
            bytes.saturating_add(receiver.replay_condition.as_ref().map_or(0, |chains| {
                cloned_slice_bytes(chains, |chain| std::mem::size_of_val(chain.as_slice()))
            }))
        })
        .saturating_add(std::mem::size_of_val(self.declarations.as_slice()))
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
    /// Visit canonical type dependencies of outputs, receivers, contributions, checks and defaults.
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

/// Which site owns a visible type used by the template contract.
pub(crate) enum TemplateContractSite {
    Template,
    Receiver(usize),
    Declaration(usize),
    Check(usize),
}

impl<L: TemplateLeaves> ConstTemplatePattern<L> {
    /// Inspect source contracts in diagnostic order. Completed defaults and predicate operands
    /// are not inputs.
    pub(crate) fn find_contract_type<R>(
        &self,
        mut check: impl FnMut(&L::Type) -> Option<R>,
    ) -> Option<(R, TemplateContractSite)> {
        for (index, receiver) in self.receivers.iter().enumerate() {
            let value_match = receiver.value.as_ref().and_then(|value| {
                check(&value.type_id)
                    .or_else(|| value.body.as_ref()?.contract_type().and_then(&mut check))
            });
            if let Some(found) =
                value_match.or_else(|| receiver.output.contract_type().and_then(&mut check))
            {
                return Some((found, TemplateContractSite::Receiver(index)));
            }
        }
        for (index, declaration) in self.declarations.iter().enumerate() {
            if let SlotDeclaration::Guard {
                fixed: Some(output),
                ..
            }
            | SlotDeclaration::Read {
                fallback: Some(output),
                ..
            } = declaration
                && let Some(found) = output.contract_type().and_then(&mut check)
            {
                // A consuming read of this key can own the merged receiver site instead.
                return Some((found, TemplateContractSite::Declaration(index)));
            }
        }
        if let Some(found) = self.output.contract_type().and_then(&mut check) {
            return Some((found, TemplateContractSite::Template));
        }
        for (index, operand) in self.checks.iter().enumerate() {
            if let Some(found) = operand.contract_type().and_then(&mut check) {
                return Some((found, TemplateContractSite::Check(index)));
            }
        }
        find_piece_contract(&self.pieces, &mut check)
            .map(|found| (found, TemplateContractSite::Template))
    }

    pub(crate) fn visit_dependencies(&self, visitor: &mut impl FnMut(TemplateDependency<'_, L>)) {
        use TemplateDependency::{Type, Value};
        self.output.visit(&mut |ty| visitor(Type(ty)));
        for receiver in &self.receivers {
            receiver.output.visit(&mut |ty| visitor(Type(ty)));
            if let Some(value) = &receiver.value {
                visitor(Type(&value.type_id));
                if let Some(body) = &value.body {
                    body.visit(&mut |ty| visitor(Type(ty)));
                }
                if let Some(default) = &value.default {
                    visitor(Value(&default.value));
                }
            }
        }
        for declaration in &self.declarations {
            if let SlotDeclaration::Guard {
                fixed: Some(output),
                ..
            }
            | SlotDeclaration::Read {
                fallback: Some(output),
                ..
            } = declaration
            {
                output.visit(&mut |ty| visitor(Type(ty)));
            }
        }
        for check in self.checks.iter() {
            check.visit_types(&mut |ty| visitor(Type(ty)));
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
