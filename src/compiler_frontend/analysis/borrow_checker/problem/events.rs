//! Normalized borrow events, uses, loans and call effects.

use super::ids::{
    BindingId, BlockId, CallId, EventId, LoanId, PlaceId, PointId, UseId, ValueOriginId,
};
use super::places::ProjectionElem;
use crate::compiler_frontend::hir::ids::HirNodeId;
use crate::compiler_frontend::source::SourceSpan;

/// Optional exact span mapping retained for diagnostics and inspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EventSource {
    pub(crate) hir_node: Option<HirNodeId>,
    pub(crate) span: Option<SourceSpan>,
}

/// The control-flow meaning attached to a terminator event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TerminatorEventKind {
    Jump {
        target: BlockId,
        arguments: Box<[JumpArgument]>,
    },
    Branch {
        targets: Box<[BlockId]>,
    },
    Return,
    ReturnError,
    Break {
        target: BlockId,
    },
    Continue {
        target: BlockId,
    },
    RuntimeFailure,
    AssertFailure,
    /// A declared `-> !` call whose arguments and call effect precede this terminal event.
    ///
    /// WHAT: ends the block without a successor or result.
    /// WHY: divergence is not a normal function return and must stay distinguishable from
    ///      ordinary zero-success completion in the normalized problem.
    NeverCall,
}

/// One value captured from the predecessor and installed as a new edge definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct JumpArgument {
    pub(crate) source: PlaceId,
    pub(crate) destination: BindingDestination,
}

/// Whether a normalized write creates a binding generation or updates the current place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BindingDestination {
    Define(PlaceId),
    Update(PlaceId),
}

impl BindingDestination {
    pub(crate) const fn place(self) -> PlaceId {
        match self {
            Self::Define(place) | Self::Update(place) => place,
        }
    }

    pub(crate) const fn defines(self) -> bool {
        matches!(self, Self::Define(_))
    }
}

impl EventSource {
    pub(crate) const fn none() -> Self {
        Self {
            hir_node: None,
            span: None,
        }
    }
}

/// One normalized event anchored at a semantic program point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Event {
    pub(crate) id: EventId,
    pub(crate) point: PointId,
    pub(crate) source: EventSource,
    pub(crate) kind: EventKind,
}

impl Event {
    pub(crate) fn new(id: EventId, point: PointId, kind: EventKind, source: EventSource) -> Self {
        Self {
            id,
            point,
            source,
            kind,
        }
    }
}

/// An access or observation recorded independently from the event that owns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Use {
    pub(crate) id: UseId,
    pub(crate) point: PointId,
    pub(crate) place: PlaceId,
    pub(crate) kind: UseKind,
    /// True when the access replaces the value generation at this place.
    pub(crate) definition: bool,
}

/// The source-semantic reason a place is observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UseKind {
    Read,
    /// A write access paired with an explicit HIR local definition or place update.
    BindingWrite(BindingDestination),
    Write,
    // HIR extraction emits Read, Write and BindingWrite uses; the model retains explicit loan observations.
    #[allow(dead_code)]
    LoanObservation,
}

impl UseKind {
    pub(crate) const fn access_kind(self) -> AccessKind {
        match self {
            Self::Read => AccessKind::Shared,
            Self::LoanObservation => AccessKind::Shared,
            Self::Write | Self::BindingWrite(_) => AccessKind::Exclusive,
        }
    }

    pub(crate) const fn is_write(self) -> bool {
        matches!(self, Self::Write | Self::BindingWrite(_))
    }

    pub(crate) const fn binding_destination(self) -> Option<BindingDestination> {
        match self {
            Self::BindingWrite(destination) => Some(destination),
            Self::Read | Self::Write | Self::LoanObservation => None,
        }
    }
}

/// Shared and mutation-capable access kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccessKind {
    Shared,
    Exclusive,
}

/// One source-semantic loan declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Loan {
    pub(crate) id: LoanId,
    pub(crate) kind: AccessKind,
    pub(crate) issued_at: PointId,
    pub(crate) place: PlaceId,
    pub(crate) origins: Box<[ValueOriginId]>,
    pub(crate) holders: Box<[PlaceId]>,
    pub(crate) uses: Box<[UseId]>,
    pub(crate) kills: Box<[PointId]>,
}

/// Why a normalized loan stops being usable.
// HIR extraction does not emit loan-kill events; bounded oracle generation supplies explicit kills.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KillReason {
    FinalUse,
    Rebind,
    ScopeExit,
    UnreachableContinuation,
    Explicit,
}

/// A stored child relationship inside an aggregate value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AggregateField {
    pub(crate) projection: ProjectionElem,
    pub(crate) source: PlaceId,
}

/// One ordered call argument access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CallArgument {
    pub(crate) place: PlaceId,
    pub(crate) access: AccessKind,
    /// A whole mutable operand reserves against mutation first, then activates at its effect.
    pub(crate) reserve_then_activate: bool,
    pub(crate) use_id: UseId,
}

/// One result place and its preliminary origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CallResult {
    pub(crate) destination: BindingDestination,
    pub(crate) origin: ValueOriginId,
}

/// Resolved call effects consumed by the reference model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CallEffect {
    pub(crate) call: CallId,
    pub(crate) arguments: Box<[CallArgument]>,
    pub(crate) results: Box<[CallResult]>,
}

/// A stable call-summary handle. The label is opaque to the problem and deterministic in fixtures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Call {
    pub(crate) id: CallId,
    pub(crate) label: String,
    /// The selected lane can retain values in existing storage, which this model cannot apply.
    pub(crate) opaque_stores: bool,
}

/// A rebinding preserves an explicit value meaning instead of mutating an old origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RebindValue {
    // Bounded oracle generation uses this rebind form; HIR extraction currently emits AliasFromPlace.
    #[allow(dead_code)]
    Fresh(ValueOriginId),
    // The normalized solver accepts this form; HIR extraction currently emits AliasFromPlace.
    #[allow(dead_code)]
    Alias(Box<[ValueOriginId]>),
    // HIR extraction uses this when an rvalue rebind preserves a source place's provenance.
    #[allow(dead_code)]
    AliasFromPlace(PlaceId),
}

/// The normalized semantic event vocabulary owned by BorrowProblem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EventKind {
    Fresh {
        destination: BindingDestination,
        origin: ValueOriginId,
    },
    // Explicit-origin alias events are supported by normalized inputs; HIR extraction emits FromPlace variants.
    #[allow(dead_code)]
    Alias {
        source: PlaceId,
        destination: BindingDestination,
        origins: Box<[ValueOriginId]>,
    },
    AliasFromPlace {
        source: PlaceId,
        destination: BindingDestination,
    },
    // Explicit-origin exclusive aliases are supported by normalized inputs; HIR extraction emits FromPlace variants.
    #[allow(dead_code)]
    ExclusiveAlias {
        source: PlaceId,
        destination: BindingDestination,
        origins: Box<[ValueOriginId]>,
    },
    ExclusiveAliasFromPlace {
        source: PlaceId,
        destination: BindingDestination,
    },
    Copy {
        source: PlaceId,
        destination: BindingDestination,
        origin: ValueOriginId,
    },
    Projection {
        source: PlaceId,
        destination: BindingDestination,
        origin: ValueOriginId,
    },
    // HIR extraction emits this event to preserve explicit value provenance across a rebind.
    #[allow(dead_code)]
    Rebind {
        destination: BindingDestination,
        value: RebindValue,
    },
    Aggregate {
        destination: BindingDestination,
        origin: ValueOriginId,
        fields: Box<[AggregateField]>,
    },
    ScopeExit {
        bindings: Box<[BindingId]>,
    },
    /// One ordered argument access belonging to a call effect.
    ///
    /// The complete [`CallEffect`] remains the result-provenance boundary. Keeping each
    /// argument as its own event gives last-use and conflict witnesses an exact evaluation
    /// boundary without duplicating the call's result metadata.
    /// A whole reservation activates exclusively immediately before that effect.
    CallArgument {
        call: CallId,
        index: u32,
        argument: CallArgument,
    },
    Terminator {
        kind: TerminatorEventKind,
    },
    CallEffect(CallEffect),
    Access {
        use_id: UseId,
    },
    // HIR extraction does not emit loan-issue events; bounded oracle generation does.
    #[allow(dead_code)]
    LoanIssue {
        loan: LoanId,
    },
    // HIR extraction does not emit loan-kill events; bounded oracle generation does.
    #[allow(dead_code)]
    LoanKill {
        loan: LoanId,
        reason: KillReason,
    },
}
