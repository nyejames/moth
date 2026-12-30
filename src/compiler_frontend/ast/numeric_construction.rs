//! Body-owned numeric construction state for the scalar inference path.
//!
//! WHAT: one dense origin/equality table per independent function root. It retains
//!       eligible pending numeric bindings, their exact receiving witnesses, their
//!       retained literal recipes and the narrow continuation records that resume
//!       numeric-dependent statement construction once, at the body root.
//! WHY: numeric receivers, copies and writes may appear anywhere in the body, so a
//!      binding's single static type is selected from every permitted use before any
//!      default applies. Construction state never enters canonical type identity,
//!      completed AST payloads, HIR, or public interfaces; the body-root completion
//!      materialises every retained literal once and releases the tables.
//!
//! Ownership: this module is construction-only. It must not mirror statements, and it
//! must not fabricate a `Declaration`, `Expression` or `TypeId` for an unresolved value.
//!
//! Expression recipes retain raw four-byte IDs. Completion attaches those IDs to the phase
//! builder only when they re-enter construction and strips transient owner handles before
//! retaining a completed result.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::MatchExhaustiveness;
use crate::compiler_frontend::ast::ast_nodes::{
    AstNode, Declaration, LoopBindings, MultiBindTarget, MultiBindTargetKind, RangeLoopSpec,
};
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::call_argument::{
    CallAccessMode, CallArgument, ParameterSlot,
};
use crate::compiler_frontend::ast::expressions::call_validation::ParameterExpectation;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::eval_expression::order_retained_expression_items;
use crate::compiler_frontend::ast::expressions::expression_kind::Operator;
use crate::compiler_frontend::ast::expressions::expression_rpn::{
    ExpressionRpnItem, single_operand,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::failure_facts::TypedErrorProducer;
use crate::compiler_frontend::ast::field_access::{RetainedOperandResult, retained_operand_result};
use crate::compiler_frontend::ast::generic_functions::numeric_origins::GenericErrorReturn;
use crate::compiler_frontend::ast::generic_functions::{
    GenericFunctionTemplate, GenericRequestTicket,
};
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeFrameId;
use crate::compiler_frontend::ast::numeric_known_shape::{
    KnownShape, KnownShapeBinding, KnownShapeBindingRange, KnownShapeId,
    register_ordered_shape_witness, union_shape_classes,
};
use crate::compiler_frontend::ast::statements::match_patterns::{
    MatchPattern, RelationalPatternOp,
};
use crate::compiler_frontend::ast::templates::tir::TemplateTirReference;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::type_mismatch;
use crate::compiler_frontend::compiler_messages::{InvalidBuiltinCallReason, TypeMismatchContext};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{GenericParameterId, TypeId, builtin_type_ids};
use crate::compiler_frontend::datatypes::numeric_operators::{
    binary_operation_domain, negation_domain,
};
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::instrumentation::ast_counters::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::type_coercion::parse_context::{
    ExpectedCollectionContext, ExpectedMapContext, ExpectedType,
};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarClass};
use moth_lexical::numeric::grammar::NumericLiteralKind;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Identity of one independent body-owned numeric construction domain.
///
/// WHAT: a process-unique key for the origin tables one body root owns.
/// WHY: module-wide stores retain records while several bodies parse (a nested function body
///      completes before its declaring body). A record keyed by its owning domain lets a body
///      take exactly its own work; no binding, recipe or continuation may cross domains, and a
///      dense ID from one domain must never be interpreted against another domain's tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct NumericConstructionDomainId(u64);

/// Distinguishes independently owned construction domains for the lifetime of the process.
static NEXT_NUMERIC_CONSTRUCTION_DOMAIN: AtomicU64 = AtomicU64::new(1);

impl NumericConstructionDomainId {
    fn fresh() -> Self {
        Self(NEXT_NUMERIC_CONSTRUCTION_DOMAIN.fetch_add(1, Ordering::Relaxed))
    }
}

/// Dense checked binding ID inside one body-owned construction domain.
///
/// Valid only with the `NumericConstructionState` that created it. It never substitutes
/// for a `TypeId`, `PathId` or `Declaration`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct NumericBindingId(u32);

impl NumericBindingId {
    pub(crate) fn as_usize(self) -> usize {
        self.0 as usize
    }

    /// Address one existing binding row by its dense table index.
    ///
    /// WHY: the completion driver walks a table by index; the compact ID must be rebuilt only
    ///      from a checked index, never from arbitrary arithmetic.
    pub(crate) fn from_dense_index(index: usize) -> Result<Self, InfrastructureFailure> {
        checked_dense_id(index, "binding").map(Self)
    }
}

/// Dense origin/equality node ID inside one body-owned construction domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct NumericClassId(u32);

impl NumericClassId {
    pub(crate) fn as_usize(self) -> usize {
        self.0 as usize
    }
}

/// Dense continuation ID for one retained numeric-dependent statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct NumericContinuationId(u32);

impl NumericContinuationId {
    pub(crate) fn as_usize(self) -> usize {
        self.0 as usize
    }
}

/// Dense forward-producer ID for one retained forward result awaiting its class.
///
/// WHAT: names one registry row that holds a forward fragment until its natural result is computed.
/// WHY: a forward result is fixed by its own operation, so it completes once, before a connected
///      class chooses a default, and every consumer reuses that single result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ForwardProducerId(u32);

impl ForwardProducerId {
    pub(crate) fn as_usize(self) -> usize {
        self.0 as usize
    }

    /// Address one existing registry row by its dense table index.
    pub(crate) fn from_dense_index(index: usize) -> Result<Self, InfrastructureFailure> {
        checked_dense_id(index, "forward producer").map(Self)
    }
}

/// One retained forward fragment and its lifecycle in the registry.
///
/// WHAT: the fragment's class and shape, plus its state: pending, resolving (its completion is on the
///       stack), completed (its natural expression is ready), taken, or abandoned.
/// WHY: each authored fragment completes exactly once; a demand that re-enters a resolving producer
///      skips it, so a genuine cycle falls back to its class's ordinary defaults.
#[derive(Debug)]
struct ForwardProducer {
    class: NumericClassId,
    shape: KnownShapeId,
    authored_order: u64,
    policy: NumericPolicy,
    state: ForwardProducerState,
}

#[derive(Debug)]
// Keep pending fragments inline in the dense registry rather than allocating per producer.
// Completed results retain only their committed identity until the one-shot take.
#[allow(clippy::large_enum_variant)]
enum ForwardProducerState {
    Pending(DeferredNumericExpression),
    Resolving,
    Completed(ExprId),
    Taken,
}

/// Authored literal family of a retained recipe.
///
/// WHAT: whether a raw literal recipe contains only whole-number tokens or at least one
///       decimal/exponent token. The family selects the I32/F64 default when no receiver
///       resolves the class and rejects an incompatible receiver during materialisation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NumericFamily {
    Whole,
    Decimal,
}

impl NumericFamily {
    /// Merge two authored families; any decimal token selects the floating family.
    pub(crate) fn merge(self, other: NumericFamily) -> NumericFamily {
        match (self, other) {
            (NumericFamily::Whole, NumericFamily::Whole) => NumericFamily::Whole,
            _ => NumericFamily::Decimal,
        }
    }

    /// The language default for an unconstrained binding in this family.
    pub(crate) fn default_type_id(self) -> TypeId {
        match self {
            NumericFamily::Whole => builtin_type_ids::fixed_scalar(FixedScalar::I32),
            NumericFamily::Decimal => builtin_type_ids::fixed_scalar(FixedScalar::F64),
        }
    }

    /// Derive the family of a retained recipe from its authored literal tokens.
    ///
    /// WHAT: one flat scan of the ordered fragment. Group markers carry no literal token.
    /// WHY: groups stay flat in the RPN stream, so a decimal token anywhere inside parentheses
    /// selects the floating family for the whole recipe.
    pub(crate) fn of_items(items: &[ExpressionRpnItem]) -> NumericFamily {
        let mut family = NumericFamily::Whole;
        for item in items {
            if let ExpressionRpnItem::PendingNumericLiteral { token, .. } = item
                && token.kind != NumericLiteralKind::WholeNumber
            {
                family = NumericFamily::Decimal;
            }
        }
        family
    }
}

/// One authored receiving site that requires an exact type for a class.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReceiverWitness {
    pub(crate) type_id: TypeId,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) authored_order: u64,
}

/// One real producer fact for a retained value-production slot.
///
/// WHAT: either a concrete authored `TypeId` or the exact `then` value whose numeric
///       recipe still determines the slot.
/// WHY: multi-bind targets must be declared at their source position without inventing a
///      type or copying a producer expression; pending records keep only stable continuation
///      and slot IDs.
#[derive(Debug, Clone)]
pub(crate) enum MultiBindProducerFact {
    Known(TypeId),
    Pending(PendingMultiBindProducer),
}

/// How one retained `then` value establishes a multi-bind slot.
#[derive(Debug, Clone, Copy)]
pub(crate) enum PendingMultiBindProducerKind {
    /// A direct reference shares the source binding's numeric equality class.
    Binding(NumericBindingId),
    /// A literal-only recipe is selected by the slot's receiver or its authored family default.
    Raw(NumericFamily),
    /// A directed result resolves from its operands and only then validates the slot receiver.
    Forward,
}

/// Routing to one retained `then` value that contributes to a multi-bind slot.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PendingMultiBindProducer {
    pub(crate) continuation: NumericContinuationId,
    pub(crate) value_index: usize,
    pub(crate) kind: PendingMultiBindProducerKind,
    pub(crate) span: Option<SourceSpan>,
    /// The literal shape this producer's fragment owns, when it is one retained collection or map.
    ///
    /// WHY: only a literal carries its own known shape; scalar arithmetic and other fragments
    ///      answer `None` so no shape is invented for them.
    pub(crate) shape: Option<KnownShapeId>,
}

/// What a pending numeric binding's initializer is.
#[derive(Debug, Clone)]
pub(crate) enum NumericRecipe {
    /// Literal-only recipe: a receiver may type its raw leaves directly.
    Raw {
        items: Vec<ExpressionRpnItem>,
        family: NumericFamily,
    },
    /// Recipe over named operands: forward-only, resolved from its operands.
    ///
    /// WHAT: `shape` is the directed value's known shape when its fragment is one retained literal
    /// or one operand with a known shape; `None` for named arithmetic.
    /// WHY: the binding relation reads this recipe alone, so the shape is decided once at
    /// registration.
    Directed {
        items: Vec<ExpressionRpnItem>,
        shape: Option<KnownShapeId>,
    },
    /// An inferred multi-bind target whose type comes from retained `then` producer slots.
    ///
    /// WHAT: compact producer routes plus their direct numeric origins, never cloned RPN.
    /// WHY: the target is visible to later statements before its value block completes; body-root
    ///      completion selects its type from the real producers and then completes the block once.
    MultiBindSlot {
        producers: Vec<PendingMultiBindProducer>,
        /// Explicit-typed `Forward` producers from earlier slots of the same multi-bind
        /// statement, completed before this inferred slot's `Forward` producers in authored order.
        preceding_explicit: Vec<(PendingMultiBindProducer, TypeId)>,
        /// The one known shape merged from every producer's known source, when any exists.
        ///
        /// WHY: the slot owns its merged shape once so receivers read it without re-querying each
        ///      source binding.
        shape: Option<KnownShapeId>,
    },
    /// Copy/equality relationship with another binding's origin class.
    ///
    /// WHAT: retains the source binding (creation order guarantees it is already declared) and
    ///      whether the author wrote `copy`, so completion can build the exact authored shape.
    /// WHY: a copy shares the source's numeric constraint set; remembering the authored form
    ///      keeps the completed declaration faithful without a second expression mirror.
    Alias {
        source: NumericBindingId,
        is_copy: bool,
    },
    /// One element of a pending collection source, typed from that source's element node.
    ///
    /// WHAT: names the element node of the source literal's known shape (a leaf, a concrete type or a
    ///       nested shape). A pending multi-bind target of a generic call's declared result names
    ///       that result's shape the same way.
    /// WHY: a loop item is a numeric position of its source literal. Sharing the node keeps its
    ///      witnesses on the same origin classes without naming a source binding, so inline literal
    ///      sources, projected nested shapes and generic results need no hidden binding.
    CollectionElement { element: KnownShapeId },
    /// A pending `catch` handler's error binding: type-only, with no initializer of its own.
    ///
    /// WHAT: names the generic error return shape of the protected call; the binding's type is that
    ///       shape materialised once its forward producers settle.
    /// WHY: `err` in a handler over a numeric-dependent generic error must read the same origin
    ///      classes as its producer, so the name carries the shape instead of a fabricated type;
    ///      the runtime payload stays the existing catch edge.
    CaughtError { shape: KnownShapeId },
    /// A pending `match` payload capture: its type is the payload field shape through the
    /// subject's bindings, materialised once its forward producers settle.
    ///
    /// WHAT: names the payload's envelope shape; covers a choice field of a retained generic
    ///       subject and the payload of a retained optional subject.
    /// WHY: a late read of the capture witnesses the origin's generic parameter, so the capture
    ///      must keep the origin classes of its constructor argument instead of a fixed type.
    PatternPayload { shape: KnownShapeId },
    /// A range loop counter: its type is the range iteration domain selected from this header's
    /// completed start and end bounds.
    ///
    /// WHAT: owns the retained header slots, completes the bounds and step once, selects the
    ///      counter domain from the bounds through the shared range policy and hands the finished
    ///      spec to the loop construct.
    /// WHY: the counter's type is a forward result of its operands' selected types, and the
    ///      operands belong to a loop construct the counter's own body cannot wait for; keeping
    ///      the slots here resolves the counter before any binding that reads it, so header
    ///      completion stays independent of loop-body resumption.
    RangeCounter { range: Box<DeferredRangeSpec> },
}

/// Lexical state that a body root must restore before completing an authored
/// fragment. A pending numeric type cannot make an inactive call executable.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct NumericPolicy {
    pub(crate) fast_math: bool,
    pub(crate) discarded: bool,
    pub(crate) staging_operands: bool,
    /// Resolve bindings in this handler only after its protected expression selects the producer.
    pub(crate) pending_catch: bool,
}

/// One construction-only pending numeric binding.
#[derive(Debug, Clone)]
pub(crate) struct PendingBindingRow {
    pub(crate) name: StringId,
    pub(crate) path: PathId,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) binding_span: Option<SourceSpan>,
    pub(crate) value_mode: ValueMode,
    pub(crate) mutable: bool,
    pub(crate) class: NumericClassId,
    /// The retained recipe, taken exactly once by body-root completion.
    ///
    /// WHY: the authored fragment belongs to completion; the row keeps it until the binding
    ///      resolves and hands it over by move (`None` afterwards) instead of cloning RPN per
    ///      probe or resolution.
    pub(crate) recipe: Option<NumericRecipe>,
    pub(crate) policy: NumericPolicy,
    pub(crate) origin: BindingOriginQueries,
    /// Scope frame that authored the binding, retained so completion upgrades the canonical
    /// name slot in place.
    pub(crate) frame: ScopeFrameId,
}

/// Birth-time origin facts shared by every binding-origin query.
///
/// WHAT: aliases inherit the source's fully registered declaration facts in one constant-time read.
///       The source is already declared, including its annotation and partial reference view.
///       A binding's own annotation or view then overrides the inherited counterpart.
/// WHY: these facts survive recipe removal at completion. Reading an alias must neither walk
///      flat source bindings nor lose a type boundary when completion moves its recipe. Equality
///      classes remain separate: joining a raw and a forward origin does not change eligibility.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct BindingOriginQueries {
    known_shape: Option<KnownShapeId>,
    annotation: Option<KnownShapeId>,
    reference_view: Option<KnownShapeId>,
    is_forward: bool,
}

/// How strongly a numeric origin pins its family against later exact peers.
///
/// WHAT: `Bound` is an origin fixed by a binding, shape or caught error. Its admitted receivers
///       come from its own merged family, so a bound whole keeps integer receivers and a bound
///       binary float keeps binary float receivers. `LoopItem` is a whole origin read as a
///       collection loop item, which admits only integer receivers. The stronger pin wins when
///       classes merge.
/// WHY: the family already lives on the row, so the pin records only that a binding fixed it.
///      Every pin shares the one receiver policy in `family_receives_recipe`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(crate) enum NumericPin {
    /// No binding pins this origin.
    #[default]
    Unpinned,
    /// A bound origin: its merged family is fixed at every nesting level, so peers may receive it
    /// but never reclassify it.
    Bound,
    /// A whole origin read as a collection loop item: every exact peer must be integer, and a
    /// later integer receiver still selects the width.
    LoopItem,
}

/// One origin/equality node. Non-root rows keep only the union-find link.
#[derive(Debug, Clone)]
struct ClassRow {
    parent: u32,
    rank: u8,
    /// Earliest exact receiver and earliest receiver with a different type, by authored key.
    /// An open class with no exact receiver may instead hold a provisional symbolic peer.
    first_receiver: Option<ReceiverWitness>,
    differing_receiver: Option<ReceiverWitness>,
    first_receiver_is_symbolic_peer: bool,
    /// Authored literal family merged from the leaves of this origin; `None` until a literal leaf
    /// or bound declaration notes one.
    family: Option<NumericFamily>,
    /// How strongly this origin pins its family against later peers.
    pin: NumericPin,
    /// Earliest non-integer receiver or refused peer, retained even before a loop pin.
    loop_ineligible_receiver: Option<ReceiverWitness>,
    /// Created for a named forward fragment: its natural result is established by completion
    /// before any default applies. Union ORs it into the surviving root, so every merged member
    /// reports the forward fact whichever row won.
    forward: bool,
    /// Pending producer candidates in registration order; union moves the loser's index here.
    forward_producers: BinaryHeap<Reverse<u32>>,
}

impl ClassRow {
    /// Exact evidence replaces a provisional peer. Among exact witnesses, if insertion changes
    /// the first type, the old first becomes the earliest differing witness.
    fn insert_receiver(&mut self, witness: ReceiverWitness) {
        if self.first_receiver_is_symbolic_peer {
            self.first_receiver_is_symbolic_peer = false;
            self.first_receiver = Some(witness);
            return;
        }
        let Some(first) = self.first_receiver else {
            self.first_receiver = Some(witness);
            return;
        };
        increment_ast_counter(AstCounter::NumericReceiverWitnessesInspected);
        let key = |witness: ReceiverWitness| (witness.authored_order, witness.type_id.0);
        if witness.type_id == first.type_id {
            if key(witness) < key(first) {
                self.first_receiver = Some(witness);
            }
        } else if key(witness) < key(first) {
            self.first_receiver = Some(witness);
            self.differing_receiver = Some(first);
        } else {
            retain_earliest_receiver(&mut self.differing_receiver, witness);
        }
    }

    fn insert_symbolic_peer(&mut self, witness: ReceiverWitness) {
        if self.first_receiver.is_none() || self.first_receiver_is_symbolic_peer {
            retain_earliest_receiver(&mut self.first_receiver, witness);
            self.first_receiver_is_symbolic_peer = true;
        }
    }

    fn symbolic_peer_type(&self) -> Option<TypeId> {
        if self.first_receiver_is_symbolic_peer {
            self.first_receiver.map(|witness| witness.type_id)
        } else {
            None
        }
    }

    fn refuses_symbolic_peer(&self, peer: TypeId) -> bool {
        match self.first_receiver {
            Some(existing) => existing.type_id != peer,
            None => self.pin != NumericPin::Unpinned || self.forward,
        }
    }

    fn pinned_family(&self) -> Option<NumericFamily> {
        match self.pin {
            NumericPin::Unpinned => None,
            NumericPin::Bound => self.family,
            NumericPin::LoopItem => Some(NumericFamily::Whole),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ByteWriteWidth {
    member: StringId,
    span: Option<SourceSpan>,
}

impl ByteWriteWidth {
    fn missing_width(self) -> ExpressionParseError {
        calls_data::invalid_builtin_call(
            InvalidBuiltinCallReason::ByteWriteTypeRequired,
            Some(self.member),
            self.span,
        )
        .into()
    }
}

fn retain_earliest_receiver(summary: &mut Option<ReceiverWitness>, witness: ReceiverWitness) {
    if let Some(existing) = *summary {
        increment_ast_counter(AstCounter::NumericReceiverWitnessesInspected);
        if (existing.authored_order, existing.type_id.0)
            <= (witness.authored_order, witness.type_id.0)
        {
            return;
        }
    }
    *summary = Some(witness);
}

/// One retained expression whose construction needs resolved numeric origins.
///
/// WHAT: the ordered RPN fragment (still containing pending literal/binding/cast items),
///       the receiving expectation and the authored scope that owned the position.
/// WHY: numeric-dependent positions must resume the existing concrete constructor and
///      validation once, in their original body position, without re-parsing tokens.
#[derive(Debug, Clone)]
pub(crate) struct DeferredNumericExpression {
    pub(crate) items: Vec<ExpressionRpnItem>,
    pub(crate) expected: ExpectedType,
    pub(crate) value_mode: ValueMode,
    pub(crate) span: Option<SourceSpan>,
    /// Authored trailing handling already consumed at the deferral point.
    ///
    /// WHY: `!` propagation is decided from the token stream before numeric resolution, so the
    ///      resumed expression must apply the exact authored suffix instead of re-reading tokens.
    pub(crate) suffix: DeferredExpressionSuffix,
}

/// Build the retained-expression record for one raised numeric deferral.
pub(crate) fn deferred_numeric_expression(
    items: Vec<ExpressionRpnItem>,
    expected: ExpectedType,
    value_mode: ValueMode,
    span: Option<SourceSpan>,
    suffix: DeferredExpressionSuffix,
) -> DeferredNumericExpression {
    DeferredNumericExpression {
        items,
        expected,
        value_mode,
        span,
        suffix,
    }
}

/// What followed a deferred expression at its receiving position.
#[derive(Debug, Clone, Copy)]
pub(crate) enum DeferredExpressionSuffix {
    /// Nothing followed the expression.
    None,
    /// Authored postfix `!` propagation, with its exact span.
    Propagate { span: Option<SourceSpan> },
    /// Authored postfix optional propagation (`?`), with its exact span.
    OptionalPropagate { span: Option<SourceSpan> },
}

/// Routing and authored metadata of one call argument, retained without its value.
#[derive(Debug, Clone)]
pub(crate) struct DeferredCallArgumentShape {
    pub(crate) target_param: Option<StringId>,
    pub(crate) access_mode: CallAccessMode,
    pub(crate) marker_span: Option<SourceSpan>,
    pub(crate) value_span: Option<SourceSpan>,
    pub(crate) target_span: Option<SourceSpan>,
    pub(crate) parameter_slot: Option<ParameterSlot>,
    pub(crate) following_separator_span: Option<SourceSpan>,
    /// Incomplete calls and empty literals have no numeric origin.
    pub(crate) origin_shape: Option<KnownShapeId>,
    /// The receiving use, not the shared origin, determines witness order.
    pub(crate) order: u64,
    /// Only this argument's forward producers can receive its literal destination.
    pub(crate) producers: std::ops::Range<usize>,
}

/// A typed-error producer as a fragment summary records it before its numeric origins settle.
///
/// WHAT: a completed producer carries its concrete error type; a pending producer is a retained
///       generic call whose error type a numeric origin decides at completion.
/// WHY: a pending producer is still an actual typed error for eligibility, so forward metadata
///      must not drop it or default its error type when the fragment summary is captured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TypedErrorFact {
    Completed(TypedErrorProducer),
    Pending {
        span: Option<SourceSpan>,
        error_return: KnownShapeId,
    },
}

/// The earliest postfix occurrence in catch-classification order.
#[derive(Clone, Copy, Debug)]
pub(crate) enum RetainedPostfix {
    /// A call's authored propagation was validated when its suffix was parsed.
    Validated(Option<SourceSpan>),
    /// A completed expression owns its exact exit kind and source site.
    Ready(ExprId),
    /// A deferred suffix must validate its operand before it can become an exit.
    Pending,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RetainedFailures {
    pub(crate) first: Option<TypedErrorFact>,
    pub(crate) conflicting: Option<TypedErrorFact>,
    pub(crate) postfix: Option<RetainedPostfix>,
    /// Unresolved members cannot be counted as typed producers until their contracts are selected.
    pub(crate) members: Option<Rc<Vec<PendingCaptureMemberRef>>>,
}

impl RetainedFailures {
    pub(crate) fn record_suffix(&mut self, suffix: DeferredExpressionSuffix) {
        // Even an earlier validated exit must wait for mandatory operand checks.
        if !matches!(suffix, DeferredExpressionSuffix::None) {
            self.postfix = Some(RetainedPostfix::Pending);
        }
    }
}

/// One call argument: completed, or retained until numeric resolution.
#[derive(Debug, Clone)]
// `Ready` moves a completed argument into its retained argument list once. Boxing it would add
// one heap allocation per ready argument joining such a list.
#[allow(clippy::large_enum_variant)]
pub(crate) enum DeferredCallArgument<E = ExprId> {
    Ready(CallArgument<E>),
    Retained {
        shape: DeferredCallArgumentShape,
        expression: DeferredNumericExpression,
    },
    /// A forward fragment held by the registry; its class completes it at the first demand.
    Forward {
        shape: DeferredCallArgumentShape,
        producer: ForwardProducerId,
        /// The fragment's first and conflicting typed-error producers, captured at registration
        /// because its items do not travel with the argument.
        typed_errors: RetainedFailures,
    },
}

impl<E> DeferredCallArgument<E> {
    /// Change ready edges without changing retained numeric recipes.
    pub(crate) fn map_value<T>(self, map: impl FnOnce(E) -> T) -> DeferredCallArgument<T> {
        match self {
            Self::Ready(argument) => DeferredCallArgument::Ready(argument.map_value(map)),
            Self::Retained { shape, expression } => {
                DeferredCallArgument::Retained { shape, expression }
            }
            Self::Forward {
                shape,
                producer,
                typed_errors,
            } => DeferredCallArgument::Forward {
                shape,
                producer,
                typed_errors,
            },
        }
    }
}

/// Authored handling consumed at a call's receiving site.
///
/// WHAT: whether anything followed the call when it was retained, and the exact span of an
///       authored postfix `!`.
/// WHY: `!` is decided from the token stream at retention time, so a retained call must carry the
///      authored decision; resuming an authored `!` as an unhandled value would silently drop the
///      propagation, and re-reading tokens at the body root is forbidden.
#[derive(Debug, Clone, Copy)]
pub(crate) enum DeferredCallHandling {
    /// Nothing followed the call at its receiving site.
    Unhandled,
    /// Authored postfix `!` propagation, with its operator span.
    Propagate { span: Option<SourceSpan> },
}

/// A non-generic source function call retained until its numeric arguments resolve.
///
/// WHAT: stable callee identity, the ordered success result types and optional error type, the
///       contract-derived completion kind, the expectations used at argument intake, and the
///       ordered arguments, each completed or retained.
/// WHY: compatibility cannot run before argument types are selected; retaining the unchanged
///      expectations and only the result and contract facts completion reads avoids rebuilding
///      parameter views or cloning the complete signature when the call resumes.
#[derive(Debug, Clone)]
pub(crate) struct DeferredSourceCall {
    pub(crate) function_path: PathId,
    /// The callee's required-vs-optional evaluation classification settled at call typing.
    pub(crate) evaluation: CallableEvaluation,
    pub(crate) success_result_type_ids: Vec<TypeId>,
    pub(crate) error_return_type_id: Option<TypeId>,
    /// Whether the callee's settled return contract completes as a value or terminates.
    ///
    /// This is the contract fact, settled from the resolved signature at retention; completion
    /// reads it back instead of accepting a caller's preference. Zero success slots are also valid
    /// for ordinary no-value completion, so the slots alone cannot distinguish the two.
    pub(crate) completion: CallCompletion,
    pub(crate) expectations: Vec<ParameterExpectation>,
    pub(crate) arguments: Vec<DeferredCallArgument>,
    pub(crate) call_span: Option<SourceSpan>,
    /// The authored handling consumed at the call's receiving site.
    pub(crate) authored_handling: DeferredCallHandling,
}

/// A generic free-function call retained until its numeric-dependent arguments resolve.
///
/// WHAT: the parsed callee template, the ordered argument list (each completed or retained), the
///       declared success slots as known shapes linked to their numeric origins, and the reserved
///       instantiation-request ticket.
/// WHY: the concrete signature cannot be matched before the origins it links to are selected. The
///      parse keeps argument routing and exact spans so completion never parses arguments again,
///      and the request publishes at completion through its ticket in source order.
#[derive(Debug, Clone)]
pub(crate) struct DeferredGenericCall {
    pub(crate) template: Arc<GenericFunctionTemplate>,
    /// Intake expectations stay valid through numeric completion; retaining them avoids projecting
    /// the same template parameter view again before inference.
    pub(crate) parameter_expectations: Vec<ParameterExpectation>,
    pub(crate) arguments: Vec<DeferredCallArgument>,
    pub(crate) call_span: Option<SourceSpan>,
    /// The authored handling consumed at the call's receiving site.
    pub(crate) authored_handling: DeferredCallHandling,
    /// Exists only inside an unfinished argument list. A waiting call contributes
    /// no shape and cannot enter body completion before the parent supplies one.
    pub(crate) waiting:
        Option<Box<crate::compiler_frontend::ast::generic_functions::waiting::WaitingArgument>>,
    /// One known shape per declared success slot once the signature is linked.
    pub(crate) result_shapes: Vec<KnownShapeId>,
    /// The owned immediate expected-result types; completion runs after the receiving site.
    pub(crate) expected_result_type_ids: Option<Box<[TypeId]>>,
    /// The callee's declared error slot as linked from its numeric origins at parse time.
    ///
    /// WHAT: `Retained` names a generic error whose type a numeric origin still decides; it stays
    ///       pending until completion. `None` means the callee declares no error slot.
    /// WHY: a pending error is never collapsed into `None`, so the parse-time link can be checked
    ///      exactly against the completed signature.
    pub(crate) error_return: Option<GenericErrorReturn>,
    /// Only executable source calls reserve a source-order instantiation slot.
    /// Template validation and external binding completion publish no source instance.
    pub(crate) ticket: Option<GenericRequestTicket>,
}

/// The outcome of completing one retained expression fragment or call.
///
/// WHAT: either an ordinary value expression, or a standalone terminating call that only
///       statement position may accept.
/// WHY: a `-> !` call has no value, so completion must carry the call payload itself instead of
///      fabricating an empty result; every value consumer rejects it through one diagnostic.
#[derive(Debug)]
pub(crate) enum CompletedExpression {
    Value(OwnedExpr),
    NeverCall(Box<crate::compiler_frontend::ast::statements::never_call::NeverCall>),
}

impl CompletedExpression {
    /// Requires an ordinary value; a terminating call cannot be used here.
    pub(crate) fn into_value(self) -> Result<OwnedExpr, ExpressionParseError> {
        match self {
            Self::Value(value) => Ok(value),
            Self::NeverCall(never_call) => Err(never_call.used_as_value_diagnostic().into()),
        }
    }
}

/// The result kind of one retained callable, settled from its return contract.
///
/// WHAT: distinguishes an ordinary completion, which yields a value expression, from a `-> !`
///       contract, which completes only as a statement-terminating `NeverCall`.
/// WHY: zero success slots are also valid for an ordinary no-value completion, so the contract
///      itself, settled once at retention, must travel with the retained call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallCompletion {
    Value,
    Never,
}

/// A call-shaped expression retained in one RPN operand position.
#[derive(Debug, Clone)]
pub(crate) enum DeferredCall {
    /// A free (non-receiver) source function call.
    Source(Box<DeferredSourceCall>),
    /// A source method call whose receiver is already an ordinary concrete value.
    ///
    /// WHY: argument compatibility for a known concrete receiver cannot run before the
    ///      arguments' numeric origins are selected, while the callee, receiver expression and
    ///      slot routing are already concrete; the payload keeps those facts with the producer
    ///      that parsed them, and completion resumes the ordinary method constructor once.
    Receiver(Box<crate::compiler_frontend::ast::field_access::DeferredReceiverCall>),
    /// An external-package function call whose numeric-dependent arguments need resolution.
    ///
    /// WHY: the external ABI's parameter slots are already concrete, while an argument that
    ///      references a pending numeric origin has no value yet; the producer keeps the callee
    ///      identity and argument routing, and completion resumes the ordinary host constructor
    ///      exactly once.
    External(Box<crate::compiler_frontend::ast::expressions::function_calls::DeferredExternalCall>),
    /// A concrete Custom Type constructor with retained arguments in authored order.
    Custom(
        Box<
            crate::compiler_frontend::ast::expressions::custom_type_constructor::DeferredCustomCall,
        >,
    ),
    /// A generic free-function call retained until its numeric-dependent arguments resolve.
    ///
    /// WHY: the concrete signature is selected only after the linked origins resolve; the producer
    ///      keeps the template, argument routing and reserved ticket, and completion runs the
    ///      shared generic resolver exactly once.
    Generic(Box<DeferredGenericCall>),
}

impl DeferredCall {
    /// Whether this retained call's published contract completes as a value or terminates.
    ///
    /// WHAT: the one owner of the value-versus-Never decision, read from the retained record's
    ///       contract-derived fact rather than from an outer marker.
    /// WHY: completion, statement lifting and value-position rejection must agree. A second
    ///      wrapper could disagree with the inner record and silently produce a value from a
    ///      call whose contract never returns.
    pub(crate) fn completion(&self) -> CallCompletion {
        match self {
            DeferredCall::Source(deferred) => deferred.completion,
            DeferredCall::Receiver(deferred) => deferred.completion(),
            DeferredCall::External(deferred) => deferred.completion,
            DeferredCall::Generic(deferred) => {
                if deferred.template.signature.return_contract.is_never() {
                    CallCompletion::Never
                } else {
                    CallCompletion::Value
                }
            }
            DeferredCall::Custom(_) => CallCompletion::Value,
        }
    }

    /// Whether the call never returns to its caller.
    pub(crate) fn is_never(&self) -> bool {
        self.completion() == CallCompletion::Never
    }

    /// The shared value-position diagnostic for a retained Never call, when this call is one.
    ///
    /// WHAT: resolves the visible callee name and returns the same
    ///       `invalid_call_shape.never_call_used_as_value` diagnostic a completed `NeverCall`
    ///       reports.
    /// WHY: a retained call is rejected before its argument list completes, so the placement
    ///      owner must diagnose it from the retained callee identity instead of projecting an
    ///      empty success-slot list into a different error.
    pub(crate) fn never_value_diagnostic(
        &self,
        path_fork: &PathInternerFork,
    ) -> Option<DiagnosticDraft> {
        if !self.is_never() {
            return None;
        }
        let name = match self {
            DeferredCall::Source(deferred) => path_fork.component(deferred.function_path),
            DeferredCall::Receiver(deferred) => Some(deferred.method_name),
            DeferredCall::External(deferred) => Some(deferred.callee_name),
            DeferredCall::Generic(deferred) => path_fork.component(deferred.template.function_path),
            DeferredCall::Custom(_) => None,
        }
        .unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "a retained Never call has no terminal path component"
            )
        });
        Some(
            crate::compiler_frontend::ast::statements::never_call::NeverCall::used_as_value_diagnostic_for(
                name,
                self.call_span(),
            ),
        )
    }

    /// The ordered success-slot types of this retained call's parsed signature.
    ///
    /// WHAT: the concrete result slots the authored callee declares, read without completing the
    ///       call. A generic call has none until its numeric origins resolve, so it reports `None`
    ///       instead of a declared slot list that still names generic parameters. A Never call has
    ///       no success value, so it reports `None` instead of an empty list a consumer could
    ///       mistake for a real zero-slot result.
    /// WHY: multi-bind targets and catch sites need exact slot types while the value is pending;
    ///      the external lane supplies its own host-signature projection.
    pub(crate) fn success_types(&self) -> Option<&[TypeId]> {
        if self.is_never() {
            return None;
        }
        Some(match self {
            DeferredCall::Source(deferred) => &deferred.success_result_type_ids,
            DeferredCall::Receiver(deferred) => deferred
                .concrete_signature()?
                .return_contract
                .ordinary()
                .map(CallableReturnShape::success)?,
            DeferredCall::External(deferred) => &deferred.result_type_ids,
            DeferredCall::Custom(deferred) => std::slice::from_ref(deferred.type_id.as_ref()?),
            DeferredCall::Generic(_) => return None,
        })
    }

    /// The declared success-slot count, read without completing the call or allocating a list.
    ///
    /// WHAT: counts every success slot of a resolved signature, and of a generic template whose
    ///       generic parameters stay unbound until completion.
    /// WHY: the authored `!` decision needs only whether the call declares a value, and a generic
    ///      call declares one before its numeric origins resolve.
    pub(crate) fn declared_success_slot_count(&self) -> usize {
        match self {
            DeferredCall::Source(deferred) => deferred.success_result_type_ids.len(),
            DeferredCall::Receiver(deferred) => deferred
                .declared_signature()
                .return_contract
                .ordinary()
                .map_or(0, |shape| shape.success().len()),
            DeferredCall::External(deferred) => deferred.result_type_ids.len(),
            DeferredCall::Custom(_) => 1,
            DeferredCall::Generic(deferred) => deferred
                .template
                .signature
                .return_contract
                .ordinary()
                .map_or(0, |shape| shape.success().len()),
        }
    }

    /// The single declared success-slot type, read only for the optional-operand decision.
    ///
    /// WHAT: a generic call reports its template's declared slot, whose generic parameters stay
    ///       unbound until completion.
    /// WHY: the `!` wording asks only whether that slot is an `Option`, which the declared type
    ///      answers exactly; the generic type never reaches a value or a diagnostic.
    pub(crate) fn declared_single_success_return_type_id(&self) -> Option<TypeId> {
        match self {
            DeferredCall::Generic(deferred) => deferred
                .template
                .signature
                .return_contract
                .ordinary()
                .and_then(CallableReturnShape::single_success_slot),
            DeferredCall::Receiver(deferred) => deferred
                .declared_signature()
                .return_contract
                .ordinary()
                .and_then(CallableReturnShape::single_success_slot),
            other => other.single_success_return_type_id(),
        }
    }

    /// The exact result type of a retained single-success-slot call, without allocating a slot list.
    ///
    /// WHAT: delegates source and receiver signatures to their shared scalar projection and reads
    ///       already-stored result types for the other call variants.
    /// WHY: producer discovery needs only the scalar result shape and must not turn absent or
    ///      multi-slot results into a fabricated type.
    pub(crate) fn single_success_return_type_id(&self) -> Option<TypeId> {
        match self {
            DeferredCall::Source(deferred) => match deferred.success_result_type_ids.as_slice() {
                [type_id] => Some(*type_id),
                _ => None,
            },
            DeferredCall::Receiver(deferred) => deferred.single_success_return_type_id(),
            DeferredCall::External(deferred) => match deferred.result_type_ids.as_slice() {
                [type_id] => Some(*type_id),
                _ => None,
            },
            DeferredCall::Custom(deferred) => deferred.type_id,
            DeferredCall::Generic(_) => None,
        }
    }

    /// The single result shape of a retained generic call with one declared success slot.
    ///
    /// WHAT: the shape the call's declared result links to, read without completing the call.
    /// WHY: a generic result has no exact type until completion, so a consumer that needs an
    ///      operand before then takes the shape and never a fabricated type.
    pub(crate) fn single_success_result_shape(&self) -> Option<KnownShapeId> {
        match self {
            DeferredCall::Generic(deferred) => match deferred.result_shapes.as_slice() {
                [shape] => Some(*shape),
                _ => None,
            },
            DeferredCall::Receiver(deferred) => deferred.single_success_result_shape(),
            _ => None,
        }
    }

    /// The ordered result shapes of a retained generic call, one per declared success slot.
    ///
    /// WHAT: the shapes the declared results link to, read without completing the call. `None` for
    ///       every other call kind, whose results carry exact types.
    /// WHY: a multi-bind over a generic call binds each target to its declared slot's shape, so the
    ///      targets join the call's numeric origins before completion.
    pub(crate) fn generic_result_shapes(&self) -> Option<&[KnownShapeId]> {
        match self {
            DeferredCall::Generic(deferred) => deferred
                .waiting
                .is_none()
                .then_some(deferred.result_shapes.as_slice()),
            DeferredCall::Receiver(deferred) => deferred.generic_result_shapes(),
            _ => None,
        }
    }

    /// The fallible error return of the call's signature, when it declares one.
    ///
    /// WHAT: `Concrete` for a resolved error type; `Retained` for a generic call whose error type
    ///       depends on a numeric origin that completes later. `None` means no declared error slot.
    /// WHY: a pending error must stay distinct from an absent error, so consumers that need the
    ///      exact type match `Retained` explicitly and never read it as `None`.
    pub(crate) fn error_return(&self) -> Option<GenericErrorReturn> {
        match self {
            DeferredCall::Source(deferred) => deferred
                .error_return_type_id
                .map(GenericErrorReturn::Concrete),
            DeferredCall::Receiver(deferred) => deferred.error_return(),
            DeferredCall::External(deferred) => deferred
                .error_return_type_id
                .map(GenericErrorReturn::Concrete),
            // A constructor's own construction is infallible; a retained argument's typed error
            // still reaches the fragment's handler contract through its own failure facts.
            DeferredCall::Custom(_) => None,
            DeferredCall::Generic(deferred) => deferred.error_return,
        }
    }

    /// The authored span of this retained call, used by statement-level diagnostics.
    pub(crate) fn call_span(&self) -> Option<SourceSpan> {
        match self {
            DeferredCall::Source(deferred) => deferred.call_span,
            DeferredCall::Receiver(deferred) => deferred.call_span,
            DeferredCall::External(deferred) => deferred.call_span,
            DeferredCall::Custom(deferred) => deferred.span,
            DeferredCall::Generic(deferred) => deferred.call_span,
        }
    }
}

/// An expression whose construction must resume after its dependencies are available.
///
/// The constructor inputs stay with the owning module. Completion uses the ordinary
/// constructor once its nested work or exact receiving type is available.
#[derive(Debug, Clone)]
pub(crate) enum DeferredExpression {
    /// A retained value-producing block (`if`/`match` at a closed receiving site).
    ValueBlock(
        Box<crate::compiler_frontend::ast::statements::value_production::DeferredValueBlock>,
    ),
    /// A retained handled fallible expression whose catch handler body holds continuations.
    CatchHandler(
        Box<crate::compiler_frontend::ast::statements::fallible_handling::DeferredCatchHandler>,
    ),
    /// A retained postfix operand continuation owned by the field-access module.
    OperandContinuation(
        Box<crate::compiler_frontend::ast::field_access::RetainedOperandContinuation>,
    ),
    /// A retained collection literal whose element values may still hold numeric fragments.
    Collection(Box<DeferredCollectionLiteral>),
    /// A retained map literal whose key and value values may still hold numeric fragments.
    Map(Box<DeferredMapLiteral>),
    /// A whole field literal whose slot must resolve before the literal is typed.
    WaitingFieldLiteral(crate::compiler_frontend::ast::statements::collections::WaitingFieldLiteral),
    Template(std::rc::Rc<crate::compiler_frontend::ast::templates::create_template_node::DeferredTemplateConstruction>),
}

/// One element, key or value of a retained collection or map literal.
///
/// WHAT: a completed value keeps its type; a retained numeric fragment still needs its leaf type.
/// WHY: a numeric element cannot pick its leaf type until every constraint across the literal and
///      its peers is known, so it stays a fragment until body-root completion resolves it.
#[derive(Debug, Clone)]
// `Ready` is a completed literal element moved into its entry list once. Boxing it would add
// one heap allocation per completed element.
#[allow(clippy::large_enum_variant)]
pub(crate) enum DeferredLiteralValue {
    /// A completed value whose type is already fixed.
    Ready(ExprId),
    /// A bracket literal whose empty descendants need type evidence from the enclosing side.
    Incomplete(IncompleteBracketLiteral),
    /// A retained numeric fragment whose shape has not joined its side yet.
    Fragment(DeferredNumericExpression),
    /// A literal entry whose constructor will supply its exact receiver.
    WaitingFieldFragment {
        fragment: DeferredNumericExpression,
        authored_order: u64,
        producers: std::ops::Range<usize>,
    },
    /// A constant element whose result defaults to F64. Only an actual sibling
    /// witness on this shape may supply a destination for the whole operands.
    WholeDivision {
        fragment: DeferredNumericExpression,
        shape: KnownShapeId,
    },
    /// A retained numeric fragment joined to its side; `shape` is the fragment's own entry shape.
    /// `forward` records whether that shape held a forward leaf before it joined, because joining
    /// ORs a forward peer's flag into the shared root and must not make a raw literal look forward.
    Joined {
        fragment: DeferredNumericExpression,
        shape: KnownShapeId,
        forward: bool,
    },
    /// A forward numeric fragment joined to its side; the forward-producer registry holds it.
    Forward {
        producer: ForwardProducerId,
        typed_errors: RetainedFailures,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct IncompleteBracketLiteral {
    pub(crate) span: SourceSpan,
    pub(crate) missing_element_span: SourceSpan,
    pub(crate) completion: IncompleteLiteralCompletion,
    pub(crate) entries: IncompleteBracketEntries,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IncompleteLiteralCompletion {
    Local,
    Numeric,
    WaitingField,
}

#[derive(Debug, Clone)]
pub(crate) enum IncompleteBracketEntries {
    Collection {
        elements: Vec<DeferredLiteralValue>,
        /// Only an outermost empty operand may consume this fallback.
        pending_splice: Option<KnownShapeId>,
    },
    Map {
        /// Inferred literals may give sibling maps a key shape; waiting fields give no evidence.
        key_shape: Option<KnownShapeId>,
        entries: Vec<DeferredMapEntry>,
    },
}

/// A fresh literal has at most one source of ordered entry context.
#[derive(Debug, Clone, Copy)]
pub(crate) enum DeferredCollectionReceiver {
    Exact(ExpectedCollectionContext),
    StoreOrSplice([ExpectedCollectionContext; 2]),
    PendingMember(KnownShapeId),
}

/// A retained collection literal in source order.
///
/// WHAT: owns its element shape, its element values and the explicit context when one was authored.
/// WHY: completion materialises the element type once every leaf constraint across the literal is known.
#[derive(Debug, Clone)]
pub(crate) struct DeferredCollectionLiteral {
    /// Shape contributed to peers. Empty rows borrow an element at completion
    /// but supply no shape of their own to inference.
    pub(crate) shape: Option<KnownShapeId>,
    pub(crate) element_shape: KnownShapeId,
    pub(crate) elements: Vec<DeferredLiteralValue>,
    pub(crate) receiver: Option<DeferredCollectionReceiver>,
    /// The receiving boundary that owned this literal when it was parsed.
    pub(crate) mismatch_context: TypeMismatchContext,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) value_mode: ValueMode,
}

/// A retained map literal in source order.
#[derive(Debug, Clone)]
pub(crate) struct DeferredMapLiteral {
    pub(crate) shape: KnownShapeId,
    pub(crate) key_shape: KnownShapeId,
    pub(crate) value_shape: KnownShapeId,
    pub(crate) entries: Vec<DeferredMapEntry>,
    pub(crate) map_context: Option<ExpectedMapContext>,
    /// The receiving boundary that owned this literal when it was parsed.
    pub(crate) mismatch_context: TypeMismatchContext,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) value_mode: ValueMode,
}

/// One retained map entry: a key and its value, either possibly a fragment.
#[derive(Debug, Clone)]
pub(crate) struct DeferredMapEntry {
    pub(crate) key: DeferredLiteralValue,
    pub(crate) value: DeferredLiteralValue,
}

/// Body-root completion services for one retained expression constructor.
///
/// WHAT: the exact services a retained value block or catch handler needs to resume inside the
///       body-root completion session: nested-body splicing, retained-operand completion and the
///       session's interning state.
/// WHY: rebuilding must reuse the owning module's constructor and the session's single
///      construction state. No second parser, no duplicated inference, and no borrowed session
///      copy exists; the retained data moves through these calls exactly once.
pub(crate) trait DeferredExpressionCompletion<'env> {
    /// The session's interning services as one disjoint borrow.
    ///
    /// Hold these while calling a constructor; they must be dropped before any `resolve_*` call.
    fn session_services(&mut self) -> DeferredExpressionServices<'_, 'env>;

    /// The exact receiving type that a numeric shape's class merges to, when one is selected.
    ///
    /// WHAT: reads the class's receiving witnesses through the same merge the body-root completion
    ///       applies to every class, so a protected fragment takes its receiver from its class.
    /// WHY: a catch handler's protected fragment must receive one width from every reachable
    ///      fallback and every later use before its literal recipe resolves. Only the completion
    ///      session holds the numeric state and the type interner together, so the class is read
    ///      there.
    fn shape_receiver(
        &mut self,
        shape: KnownShapeId,
    ) -> Result<Option<TypeId>, ExpressionParseError>;

    /// Splice one retained nested body in authored order, resuming any continuation on demand.
    fn resume_deferred_body(&mut self) -> Result<Vec<AstNode>, ExpressionParseError>;
    fn resolve_deferred_body(
        &mut self,
        body: DeferredBody,
    ) -> Result<Vec<AstNode>, ExpressionParseError>;

    /// Splice one retained nested body under the given produced-value expectations.
    ///
    /// WHAT: runs `resolve_deferred_body` with `expectations` installed for the duration of the
    ///       call and the previous state restored afterwards.
    /// WHY: the enclosing catch handler derives the success slots at completion, so the retained
    ///      fallback values must see them before they materialise — never be coerced after. A
    ///      nested block whose own receiver differs installs its own contract: `Some(slots)` for a
    ///      known or mixed block, `None` for an inferred one, which must mask an enclosing
    ///      override instead of inheriting it.
    ///
    /// REQUIRED: every implementer must make the expectations visible to value-production
    /// completion, so a retained fallback materialises at the enclosing site's slot.
    fn resolve_deferred_body_with_expectations(
        &mut self,
        body: DeferredBody,
        expectations: Option<&[TypeId]>,
    ) -> Result<Vec<AstNode>, ExpressionParseError>;

    /// Resolve one retained continuation by ID under the enclosing site's expectations and take its
    /// completed statement nodes.
    ///
    /// WHAT: makes `expectations` visible to value-production completion, resolves the continuation,
    ///       takes the nodes it published, then restores the previous expectations.
    /// WHY: a retained handler body resumes at a receiving site that only became known at
    ///      completion, so its values must materialise at those slots — never at a parse-time
    ///      default.
    fn resolve_continuation_nodes(
        &mut self,
        id: NumericContinuationId,
        expectations: &[TypeId],
    ) -> Result<Vec<AstNode>, ExpressionParseError>;

    fn resolve_template_operand(
        &mut self,
        expression: DeferredNumericExpression,
        policy: NumericPolicy,
    ) -> Result<OwnedExpr, ExpressionParseError>;

    /// Continue the already claimed operand under its captured policy.
    fn resume_template_operand(&mut self) -> Result<OwnedExpr, ExpressionParseError>;

    /// Install the remaining numeric intake positions before a deferred template becomes a value.
    fn resolve_template_intake_positions(
        &mut self,
        nodes: &[crate::compiler_frontend::ast::templates::tir::TemplateIrNodeId],
    ) -> Result<(), ExpressionParseError>;

    /// Complete one retained statement expression (condition, scrutinee, guard, produced value).
    fn resolve_statement_expression(
        &mut self,
        expression: StatementExpression,
    ) -> Result<OwnedExpr, ExpressionParseError>;

    /// Complete one retained statement expression that an enclosing catch protects.
    ///
    /// WHAT: completes the fragment's construction exactly like `resolve_statement_expression`,
    ///       but never closes its typed-error boundary validation.
    /// WHY: a catch-protected value's unresolved typed-error producer is recovered by the catch
    ///      the caller attaches afterwards; validating the protected fragment on its own would
    ///      report the authored catch as unhandled before it exists. The recovered expression is
    ///      validated at the enclosing position instead, with no global suppression.
    fn resolve_protected_statement_expression(
        &mut self,
        expression: StatementExpression,
    ) -> Result<OwnedExpr, ExpressionParseError>;

    /// Resume the interrupted child of a retained constructor. No original
    /// operands are accepted here: their owners already consumed them.
    fn resume_continuation_nodes(
        &mut self,
        id: NumericContinuationId,
        expectations: &[TypeId],
    ) -> Result<Vec<AstNode>, ExpressionParseError>;
    fn resume_deferred_body_with_expectations(
        &mut self,
        expectations: Option<&[TypeId]>,
    ) -> Result<Vec<AstNode>, ExpressionParseError>;
    fn resume_fragment(&mut self) -> Result<OwnedExpr, ExpressionParseError>;
    fn resume_forward_producer(&mut self) -> Result<OwnedExpr, ExpressionParseError>;
    fn resume_protected_statement_expression(&mut self) -> Result<OwnedExpr, ExpressionParseError>;
    fn resume_call_argument(&mut self) -> Result<CallArgument<OwnedExpr>, ExpressionParseError>;
    fn resume_settle_forward_producers(
        &mut self,
        shape: KnownShapeId,
    ) -> Result<(), ExpressionParseError>;

    /// Complete one retained ordered fragment against its authored expectation.
    fn resolve_fragment(
        &mut self,
        items: Vec<ExpressionRpnItem>,
        expected: ExpectedType,
        value_mode: &ValueMode,
    ) -> Result<OwnedExpr, ExpressionParseError>;

    /// Complete one retained call argument against its authored receiving shape.
    ///
    /// WHAT: a built argument passes through; a retained argument's fragment completes and is
    ///       re-wrapped with its recorded routing (parameter name, access mode, slot and spans).
    /// WHY: a call whose arguments hold numeric origins resumes its ordinary constructor at the
    ///      body root, so call-owning producers share this one argument-placement path instead of
    ///      rebuilding routing or re-defaulting an origin.
    fn complete_call_argument(
        &mut self,
        argument: DeferredCallArgument,
    ) -> Result<CallArgument<OwnedExpr>, ExpressionParseError>;

    /// Whether an enclosing catch protects the typed-error producers of the subtree being completed.
    ///
    /// WHAT: reports the session's protection state, which is set while a catch-protected statement
    ///       expression completes and restored afterwards.
    /// WHY: a closed typed-error boundary validates only when no enclosing catch recovers the
    ///      producer; consumers read this query instead of tracking the state themselves.
    ///
    /// REQUIRED: no default. Every implementer answers from its own protection state.
    fn typed_errors_are_protected(&self) -> bool;

    /// Complete every pending forward producer whose class is connected to `shape`.
    ///
    /// WHAT: pulls each connected producer's natural result exactly once, so its witness reaches
    ///       the shape before any class of `shape` materialises. Producers already resolving are skipped.
    /// WHY: a forward result is fixed by its operation; a default chosen first would retype it.
    fn settle_forward_producers(&mut self, shape: KnownShapeId)
    -> Result<(), ExpressionParseError>;

    /// Read a final receiver only after all connected forward results reach it.
    fn materialise_shape(&mut self, shape: KnownShapeId) -> Result<TypeId, ExpressionParseError>;

    /// Take one forward producer's natural result, completing it first while still pending.
    ///
    /// WHAT: returns the completed expression exactly once. A pending producer completes against
    ///       `expected` when a consumer supplies it, otherwise against its class's exact receiver.
    /// WHY: a consumer must receive the single evaluation a connected class may already have pulled.
    fn take_forward_producer(
        &mut self,
        producer: ForwardProducerId,
        expected: Option<ExpectedType>,
    ) -> Result<OwnedExpr, ExpressionParseError>;
}

/// One disjoint borrow of the completion session's interning services.
pub(crate) struct DeferredExpressionServices<'session, 'env> {
    pub(crate) context: &'session ScopeContext,
    pub(crate) type_interner: &'session mut AstTypeInterner<'env>,
    pub(crate) expression_builder: &'session mut AstExpressionBuilder,
    pub(crate) const_values: &'session mut ConstValueStore,
    pub(crate) string_table: &'session mut StringTable,
    pub(crate) path_fork: &'session mut PathInternerFork,
}

/// One nested statement body retained while its numeric continuations are unresolved.
///
/// WHY: nested blocks share the enclosing function's inference boundary, so their statements
///      must survive in authored order until the body root completes.
#[derive(Debug, Clone)]
pub(crate) struct DeferredBody {
    pub(crate) draft: BodyDraft,
    pub(crate) scope: PathId,
}

/// A nested construct retained until its retained bodies complete.
#[derive(Debug)]
pub(crate) enum DeferredConstruct {
    Scope {
        body: DeferredBody,
        span: SourceSpan,
    },
    If(Box<DeferredIf>),
    Match(Box<DeferredMatch>),
    Loop(Box<DeferredLoop>),
}

/// One retained `if`/`else` statement.
#[derive(Debug)]
pub(crate) struct DeferredIf {
    pub(crate) condition: StatementExpression,
    pub(crate) then_body: DeferredBody,
    pub(crate) else_body: Option<DeferredBody>,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) scope: PathId,
    pub(crate) then_scope: PathId,
    pub(crate) else_scope: Option<PathId>,
    pub(crate) generic_request_start: usize,
    pub(crate) then_request_end: usize,
    pub(crate) else_request_end: usize,
}

/// One match pattern whose numeric value could not materialise before the subject was known.
///
/// WHAT: the authored relational operator (when the pattern is relational) plus the retained
///       value fragment.
/// WHY: pattern values are typed by the match subject; when the subject is a pending numeric
///      origin the pattern keeps its authored fragment here and body completion materialises it
///      at the selected subject type instead of fabricating a typed pattern early.
#[derive(Debug, Clone)]
pub(crate) struct RetainedPattern {
    pub(crate) relational: Option<RelationalPatternOp>,
    pub(crate) value: DeferredNumericExpression,
}

/// The authored pattern of one retained match arm.
///
/// WHAT: exactly one of a fully built pattern, a retained numeric pattern value, or a pending choice
///       pattern whose capture types resolve from the subject's concrete instance.
/// WHY: a numeric literal/relational pattern over a pending subject has no typed `Expression` to
///      build at parse time, and a typed sentinel is forbidden; making the forms exclusive
///      removes the unreachable combinations instead of encoding them as options.
#[derive(Debug, Clone)]
// `Ready` is a fully built arm pattern moved into its arm once. Boxing it would add one heap
// allocation per arm.
#[allow(clippy::large_enum_variant)]
pub(crate) enum DeferredArmPattern {
    Ready(MatchPattern),
    Retained(RetainedPattern),
    PendingChoice(PendingChoicePattern),
    PendingOption(PendingOptionPattern),
}

impl DeferredArmPattern {
    /// True only when the resolved Custom Type pattern matches every value of its subject
    /// (common-field capture with no variant tag restriction).
    pub(crate) fn is_irrefutable_common(&self) -> bool {
        matches!(
            self,
            Self::Ready(MatchPattern::Custom { tag: None, .. })
                | Self::PendingChoice(PendingChoicePattern { tag: None, .. })
        )
    }
}

/// The declaration fixes selectors and any tag. Only body completion knows the instance
/// whose substitutions determine the common and payload field types.
#[derive(Debug, Clone)]
pub(crate) struct PendingChoicePattern {
    pub(crate) tag: Option<usize>,
    pub(crate) captures: Vec<PendingChoiceCapture>,
    pub(crate) span: Option<SourceSpan>,
}

/// A common or payload selector and its arm-local binding, before field type resolution.
#[derive(Debug, Clone)]
pub(crate) struct PendingChoiceCapture {
    pub(crate) selector: crate::compiler_frontend::ast::statements::match_patterns::CaptureSelector,
    pub(crate) mutable: bool,
    pub(crate) binding_path: PathId,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) binding_span: Option<SourceSpan>,
}

/// A pending optional arm pattern: the payload shape is known at parse time, and the optional
/// subject's concrete inner type is read when the arm is finished.
///
/// WHAT: a present arm either captures the payload or compares it with a value; `none` needs no
///       payload and stays a materialised `DeferredArmPattern::Ready` pattern.
/// WHY: a retained optional's inner shape is fixed by its declaration, but the arm's concrete
///      type waits for the body root, as a retained choice's payload fields do.
#[derive(Debug, Clone)]
// `PresentValue` and `RetainedValue` own an arm value moved into its arm once. Boxing either
// would add one heap allocation per arm.
#[allow(clippy::large_enum_variant)]
pub(crate) enum PendingOptionPattern {
    PresentCapture(PendingOptionCapture),
    /// A built value pattern whose literal needs only the inner type to check equality.
    PresentValue(MatchPattern),
    /// A retained numeric value or relational pattern resolved at the body root.
    RetainedValue(RetainedPattern),
}

/// One present capture of a pending optional arm, before its payload type is resolved.
///
/// WHAT: the arm-local binding name and its path; the binding's type is the optional's inner
///       shape, materialised at body completion.
#[derive(Debug, Clone)]
pub(crate) struct PendingOptionCapture {
    pub(crate) binding_path: PathId,
    pub(crate) mutable: bool,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) binding_span: Option<SourceSpan>,
}

impl PendingOptionPattern {
    /// The source span of the pending arm pattern, for diagnostics about unreachable arms.
    pub(crate) fn span(&self) -> Option<SourceSpan> {
        match self {
            Self::PresentCapture(capture) => capture.span,
            Self::PresentValue(pattern) => pattern.span(),
            Self::RetainedValue(retained) => retained.value.span,
        }
    }
}

/// One retained match arm.
#[derive(Debug, Clone)]
pub(crate) struct DeferredMatchArm {
    pub(crate) pattern: DeferredArmPattern,
    pub(crate) guard: Option<StatementExpression>,
    pub(crate) body: DeferredBody,
}

/// One retained `if <subject> is:` match statement.
#[derive(Debug, Clone)]
pub(crate) struct DeferredMatch {
    pub(crate) scrutinee: StatementExpression,
    pub(crate) arms: Vec<DeferredMatchArm>,
    pub(crate) default: Option<DeferredBody>,
    pub(crate) exhaustiveness: MatchExhaustiveness,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) scope: PathId,
}

/// One loop header's range operands before their numeric origins resolve.
///
/// WHAT: the authored start/end/step positions, each already completed or retained, plus the
///       authored end kind and header span.
/// WHY: a range operand may reference a pending numeric origin whose single static type is only
///      selected at the body root; the header must keep the authored positions (including an
///      omitted start and an omitted step) so completion materialises the bounds once at the
///      bounds-selected counter domain and the step at its own independent type. The shared range
///      policy still selects the counter and validates the step.
#[derive(Debug, Clone)]
pub(crate) struct DeferredRangeSpec {
    pub(crate) start: Option<StatementExpression>,
    pub(crate) end: StatementExpression,
    pub(crate) end_kind: crate::compiler_frontend::ast::ast_nodes::RangeEndKind,
    pub(crate) step: Option<StatementExpression>,
    pub(crate) span: Option<SourceSpan>,
}

/// One deferred range loop header's declared bindings.
///
/// WHAT: the retained counter plus the positional index binding.
/// WHY: a deferred range header's counter can never be `Ready` — the header defers exactly
///      because an operand references a pending origin, and the counter's type is a forward
///      result of the bounds' selected domains. The row keeps the authored name/path/span/mode
///      in one place, so the body sees the counter without a fabricated `TypeId`.
#[derive(Debug, Clone)]
pub(crate) struct RetainedRangeCounter {
    /// Construction row that owns the authored counter name/path/span/mode; its `RangeCounter`
    /// recipe owns the header's operand slots.
    pub(crate) counter: NumericBindingId,
    /// The positional index binding: always the concrete `I32` declaration.
    pub(crate) index: Option<Declaration>,
}

/// One deferred range loop header.
///
/// WHAT: the operand owner plus (when the header authored bindings) the retained counter.
/// WHY: exclusive metadata, mirroring `DeferredArmPattern`: a bound header's operands belong to
///      its counter row, which resolves before any binding that reads the counter; an unbound
///      header has no counter and completes its own operands when the loop finishes.
#[derive(Debug, Clone)]
pub(crate) enum DeferredRangeHeader {
    /// Ready = the header is final; only the loop body forced the loop to stay retained.
    ///
    /// WHAT: the concrete parse-time bindings and range spec exactly as the ordinary header
    ///       constructor built and checked them.
    /// WHY: a concrete range header (`loop 0..10 |i|:` over a body that holds numeric
    ///      continuations) must not be re-completed at the body root: the shared range policy
    ///      already ran once at parse time, and the counter/index declarations are real
    ///      authored AST values, never placeholders.
    Ready {
        bindings: Box<LoopBindings>,
        range: Box<RangeLoopSpec>,
    },
    /// The loop binds a counter; the counter row owns the operands and computes the domain.
    Bound(Box<RetainedRangeCounter>),
    /// No bindings authored; the loop construct completes its own operand slots.
    Unbound(Box<DeferredRangeSpec>),
}

/// Retained loop header of one loop statement.
#[derive(Debug)]
pub(crate) enum DeferredLoopHeader {
    Conditional {
        condition: StatementExpression,
    },
    Range(Box<DeferredRangeHeader>),
    Collection {
        bindings: Box<crate::compiler_frontend::ast::ast_nodes::LoopBindings>,
        iterable: StatementExpression,
        /// The optional authored step, retained until its numeric origin resolves.
        ///
        /// WHY: the step is evaluated after the source and keeps its own signed integer type, so
        ///      the header keeps its exact position instead of reconstructing it from the source.
        step: Option<StatementExpression>,
        /// The authored `by` marker span, present exactly when the header parsed a step.
        ///
        /// WHY: a retained source classifies itself at the body root, and a completed `Bool` there
        ///      is the conditional loop whose step diagnostic belongs at the marker.
        step_marker_span: Option<SourceSpan>,
        /// The item binding declared before the body, when its element type is still pending.
        ///
        /// WHY: a pending item completes with the header, so the body sees one resolved declaration.
        pending_item: Option<NumericBindingId>,
    },
}

/// One retained loop statement.
#[derive(Debug)]
pub(crate) struct DeferredLoop {
    pub(crate) header: DeferredLoopHeader,
    pub(crate) body: DeferredBody,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) scope: PathId,
}

/// A statement target that is a pending numeric binding.
#[derive(Debug, Clone)]
pub(crate) struct PendingPlaceTarget {
    pub(crate) binding: NumericBindingId,
    pub(crate) span: Option<SourceSpan>,
}

/// Continuation for `name = <pending>` / `name ~= <pending>` declarations.
///
/// Covers both an unannotated binding whose single static type is still being collected and an
/// annotated declaration whose initializer references pending origins: the annotation registers
/// as an exact receiver, so one completion path materialises either shape at its selected type.
#[derive(Debug)]
pub(crate) struct BindingContinuation {
    pub(crate) binding: NumericBindingId,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) scope: PathId,
}

/// One retained assignment target: a pending binding, projected place or already-resolved place.
///
/// WHAT: each target carries only the facts its resumption needs.
/// WHY: a ready target exists only because its right-hand side deferred, so the mutation must
///      still resume with the authored place, declaration value mode and declaration span —
///      never a fabricated declaration, and never a second lookup rule beside the pending arm.
#[derive(Debug, Clone)]
pub(crate) enum DeferredAssignmentTarget {
    /// The target is a pending numeric binding whose place is only known at completion.
    Pending(PendingPlaceTarget),
    /// The target is an already-resolved place; only the statement's value deferred.
    Ready {
        target: crate::compiler_frontend::ast::expressions::expression_store::PlaceId,
        /// The authored declaration's value mode, used by the promoted compound arithmetic.
        declaration_value_mode: ValueMode,
        /// The authored declaration's binding span, for the immutable-target diagnostic.
        declaration_span: Option<SourceSpan>,
    },
    /// A parsed field/index projection whose root's numeric leaves are still pending.
    ///
    /// WHY: a projection preserves its authored operand and resolves to the ordinary place once
    /// the root's one static type is complete; no source is parsed again.
    Retained {
        target: DeferredNumericExpression,
        declaration_value_mode: ValueMode,
        declaration_span: Option<SourceSpan>,
    },
}

/// Continuation for a simple assignment whose target or value needs resolution.
#[derive(Debug, Clone)]
pub(crate) struct AssignmentContinuation {
    pub(crate) target: DeferredAssignmentTarget,
    /// The authored right-hand side: already built, or retained until the target's type is known.
    ///
    /// WHY: a raw-literal right-hand side must materialise at the target's selected type, so a
    ///      retained value records its authored fragment rather than an early default.
    pub(crate) value: StatementExpression,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) scope: PathId,
}

/// Continuation for a compound update whose target or value needs resolution.
#[derive(Debug, Clone)]
pub(crate) struct CompoundAssignmentContinuation {
    pub(crate) target: DeferredAssignmentTarget,
    pub(crate) operator: Operator,
    /// The authored right-hand side: already built, or retained until the target's type is known.
    pub(crate) value: StatementExpression,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) scope: PathId,
}

/// Continuation for a statement-position expression.
#[derive(Debug, Clone)]
// Retained fragments stay inline; completed positions carry only their committed identity.
#[allow(clippy::large_enum_variant)]
pub(crate) enum StatementExpression {
    /// The expression is already completed in the phase owner.
    Built(ExprId),
    /// The expression could not be built; its ordered fragment is retained.
    Retained(DeferredNumericExpression),
}

/// Continuation for an expression statement.
///
/// `in_statement_match_arm` is kept so resume can emit the statement-match body diagnostic
/// at the expression instead of the generic standalone-expression rule.
#[derive(Debug, Clone)]
pub(crate) struct ExpressionStatementContinuation {
    pub(crate) expression: StatementExpression,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) scope: PathId,
    pub(crate) in_statement_match_arm: bool,
}

/// Continuation for `return` / `return!` with pending slots.
#[derive(Debug, Clone)]
pub(crate) struct ReturnContinuation {
    pub(crate) slots: Vec<StatementExpression>,
    pub(crate) is_error_return: bool,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) scope: PathId,
}

/// The value of one retained multi-bind statement.
///
/// WHAT: exactly one of the two source-call shapes the multi-bind gate accepts, never both.
/// WHY: a catch-protected multi-slot call emits a single `CatchHandler` item instead of the bare
///      call item, so the continuation must distinguish the shapes without inferring anything
///      from a general expression; the ordered target slots always come from the already parsed
///      source signature captured at retention.
#[derive(Debug)]
pub(crate) enum DeferredMultiBindValue {
    /// A completed producer whose targets still require numeric resolution.
    Ready(ExprId),
    /// A bare call or terminal const method chain; its signature supplies the ordered result slots.
    Call(Box<DeferredNumericExpression>),
    /// A retained catch-protected source call, rebuilt by the ordinary handler completion.
    ///
    /// `success_slot_count` is the authored callee's success-slot count captured from the parsed
    /// signature at retention, so completion checks the target arity without inspecting the
    /// rebuilt expression tree.
    Catch {
        handler:
            Box<crate::compiler_frontend::ast::statements::fallible_handling::DeferredCatchHandler>,
        success_slot_count: usize,
    },
    /// A retained value block (or other retained value-producing expression).
    ///
    /// WHAT: the whole block's authored receiving contract plus the deferred record it completes
    ///       with, completed exactly once at the body root.
    /// WHY: an ordinary concrete value block whose produced values still hold numeric origins must
    ///      be owned by this statement rather than escaping as a hard parse error, and its targets
    ///      resolve from the block's own authored slots, never from a fabricated type.
    RetainedExpression {
        /// One entry per produced value: the authored target slots the block was parsed with.
        slot_expected_types: Vec<Option<TypeId>>,
        deferred: Box<DeferredNumericExpression>,
    },
}

/// One multi-bind target whose concrete type may resolve at body-root completion.
#[derive(Debug)]
pub(crate) enum DeferredMultiBindTarget {
    Ready(MultiBindTarget),
    Pending {
        binding: NumericBindingId,
        kind: MultiBindTargetKind,
        span: Option<SourceSpan>,
        /// Whether this new target's own recipe resolves from retained producer routes.
        producer_resolves_type: bool,
    },
}

/// Continuation for a multi-bind statement whose value still needs resolution.
///
/// WHAT: ordered targets, per-slot raw/forward producer routes and the retained value whose
///       producer expressions resolve at the body root.
/// WHY: inferred numeric targets are visible through the ordinary pending frame owner at parse
///      time; completion routes only eligible producers, preserves the block's inference contract,
///      and emits the `MultiBind` exactly once.
#[derive(Debug)]
pub(crate) struct MultiBindContinuation {
    pub(crate) targets: Vec<DeferredMultiBindTarget>,
    /// Raw/forward producers that may receive a numeric hint after their target resolves.
    pub(crate) producer_routes: Vec<(usize, PendingMultiBindProducer)>,
    /// The retained value (bare call, catch-protected call or value block).
    pub(crate) value: DeferredMultiBindValue,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) scope: PathId,
}

/// One retained numeric-dependent statement.
#[derive(Debug)]
pub(crate) enum NumericContinuation {
    Binding(BindingContinuation),
    Assignment(AssignmentContinuation),
    CompoundAssignment(CompoundAssignmentContinuation),
    ExpressionStatement(ExpressionStatementContinuation),
    Return(ReturnContinuation),
    /// A `then` statement whose fallback values still hold numeric origins.
    ///
    /// WHAT: the authored values in slot order with the authored receiver kind, span and scope.
    /// WHY: the receiving site may not be resolved when the fallback is authored, so each value
    ///      resumes where the resolved slot decides its type instead of materialising at the
    ///      language default first; the payload and its finisher are owned by value-production.
    ThenValue(crate::compiler_frontend::ast::statements::value_production::ThenValueContinuation),
    /// A multi-bind statement whose retained call arguments still hold numeric origins.
    MultiBind(MultiBindContinuation),
    /// An `assert` statement whose condition/message arguments still hold numeric origins.
    ///
    /// WHY: the payload belongs to the assertion statement contract (its expectations and
    ///      finisher live in `statements::asserts`), so the shared core carries the record
    ///      without owning its shape. It is boxed so the inline record does not size every
    ///      numeric continuation row.
    Assertion(Box<crate::compiler_frontend::ast::statements::asserts::AssertionContinuation>),
    /// A nested construct whose retained bodies still hold numeric continuations.
    Construct(Box<DeferredConstruct>),
}

/// One body position: a completed node or a retained numeric continuation.
#[derive(Debug, Clone)]
// `Node` is one completed statement pushed into the body's ordered list once. Boxing it would
// add one heap allocation per body statement.
#[allow(clippy::large_enum_variant)]
pub(crate) enum BodyEntry {
    Node(AstNode),
    Pending(NumericContinuationId),
}

/// Ordered statement list of one body scope before numeric completion.
///
/// WHAT: keeps the authored order and lexical position of every statement while some
///       statements are still numeric-dependent continuations.
/// WHY: completing at the owning function root must insert each resumed statement at its
///      original position, preserving evaluation order and single evaluation.
#[derive(Debug, Clone, Default)]
pub(crate) struct BodyDraft {
    pub(crate) entries: Vec<BodyEntry>,
}

impl BodyDraft {
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub(crate) fn push_node(&mut self, node: AstNode) {
        self.entries.push(BodyEntry::Node(node));
    }

    pub(crate) fn extend_nodes(&mut self, nodes: Vec<AstNode>) {
        self.entries.extend(nodes.into_iter().map(BodyEntry::Node));
    }

    pub(crate) fn push_pending(&mut self, id: NumericContinuationId) {
        self.entries.push(BodyEntry::Pending(id));
    }

    /// True when at least one entry still needs numeric completion.
    pub(crate) fn has_pending(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| matches!(entry, BodyEntry::Pending(_)))
    }

    /// Convert one nested body that retained no numeric-dependent position.
    ///
    /// WHAT: returns the authored nodes when every entry completed where it was parsed, and a
    ///       precise infrastructure failure naming the host position when any entry is still a
    ///       pending continuation.
    /// WHY: a host without a deferred-construct lane (an expression-level value block or handler
    ///      body) must never silently drop a retained statement, fabricate a node, or default an
    ///      origin early; the explicit failure names the unsupported position instead.
    pub(crate) fn into_nodes_for_host(
        self,
        position: &str,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        if self.has_pending() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "a numeric-dependent statement was retained inside {position}, which has no \
                 body-root numeric resumption lane"
                ),
            )
            .into());
        }
        Ok(self
            .entries
            .into_iter()
            .map(|entry| match entry {
                BodyEntry::Node(node) => node,
                BodyEntry::Pending(_) => {
                    crate::compiler_bug!(
                        CompilerStage::AstConstruction,
                        "a body draft proven free of pending continuations still held one"
                    )
                }
            })
            .collect())
    }
}

/// A read view of the retained continuation table, detached while one read-only walk runs.
///
/// WHAT: the table's dense entries, reachable only through
///       `NumericConstructionState::with_detached_continuations`, which keeps the state's own table
///       empty for the span of the walk.
/// WHY: the walk reads retained `then` bodies while it merges receiver classes in the same state.
///      Continuations are read by reference, so no body is copied or collected.
pub(crate) struct DetachedContinuations {
    entries: Vec<Option<RetainedContinuation>>,
}

/// One retained continuation together with the numeric mode it was authored under.
///
/// WHAT: the statement payload plus whether fast mode was active at registration.
/// WHY: body-root completion resumes the statement long after the statement parser restored the
///      enclosing mode. Resolution re-activates the captured mode so numeric work still sees the
///      mode of the statement that authored it, not a sibling's or the enclosing body's mode.
#[derive(Debug)]
pub(crate) struct RetainedContinuation {
    pub(crate) continuation: NumericContinuation,
    pub(crate) policy: NumericPolicy,
}

impl DetachedContinuations {
    /// Read one detached continuation without taking ownership of its authored payload.
    pub(crate) fn get(&self, id: NumericContinuationId) -> Option<&NumericContinuation> {
        self.entries
            .get(id.as_usize())
            .and_then(Option::as_ref)
            .map(|retained| &retained.continuation)
    }
}

#[derive(Debug)]
enum TemplateLiteralConstraint {
    Hint(KnownShapeId, TypeId, Option<SourceSpan>),
    Peers(KnownShapeId, KnownShapeId),
    // A selected member constrains its direct entry, never the reverse.
    EntryReference {
        member: NumericClassId,
        entry: NumericBindingId,
        span: Option<SourceSpan>,
        authored_order: u64,
    },
}

pub(crate) type PendingCaptureMemberRef =
    Rc<RefCell<crate::compiler_frontend::ast::field_access::PendingCaptureMember>>;

/// Authored operations that can publish exact capture facts before numeric bindings settle.
#[derive(Debug)]
pub(crate) enum CapturePreflight {
    Member(PendingCaptureMemberRef),
    Catch {
        shape: KnownShapeId,
        members: Rc<Vec<PendingCaptureMemberRef>>,
        first: Option<TypedErrorFact>,
    },
}

/// One independent body-owned numeric construction domain.
#[derive(Debug)]
pub(crate) struct NumericConstructionState {
    /// Process-unique key of the body root that owns these tables.
    domain: NumericConstructionDomainId,
    classes: Vec<ClassRow>,
    /// Body-owned known-shape nodes, addressed by dense `KnownShapeId`.
    shapes: Vec<KnownShape>,
    /// Reused traversal-local marks prevent declaration pins expanding shared shape edges.
    shape_pin_marks: Vec<u32>,
    shape_pin_epoch: u32,
    /// Authored provenance reused when concrete peers project into other shapes.
    shape_authored_order: Vec<u64>,
    bindings: Vec<PendingBindingRow>,
    /// WHAT: parse-time receivers and binding declarations share one authored-order counter.
    /// WHY: completion reuses a declaration's saved key, so late storage seeds and union-root
    ///      choices cannot move an earlier authored witness behind a later receiver.
    next_authored_order: u64,
    binding_authored_order: Vec<u64>,
    /// Retained continuations, taken by dense ID exactly once at body-root completion.
    continuations: Vec<Option<RetainedContinuation>>,
    /// Forward results held until their first consumer or a connected class completes them.
    forward_producers: Vec<ForwardProducer>,
    /// Byte arguments' initial demands, before alias and signature links have all settled.
    byte_width_origins: Vec<(NumericClassId, ByteWriteWidth)>,
    /// Edges of declared-substitution nodes, addressed by the ranges those nodes hold.
    declared_bindings: Vec<KnownShapeBinding>,
    template_literal_constraints: Vec<TemplateLiteralConstraint>,
    capture_preflight: Vec<CapturePreflight>,
    /// Constructions waiting for numeric operands or selected calls, in
    /// diagnostic order. A growable root can still contain fixed receivers.
    capacity_proof_order: Vec<TemplateTirReference>,
    /// Only bodies that retire superseded views need keyed membership.
    pending_capacity_views: Option<FxHashSet<TemplateTirReference>>,
    /// True once the owning body has completed and released its construction tables.
    released: bool,
}

impl Default for NumericConstructionState {
    fn default() -> Self {
        Self::new()
    }
}

impl NumericConstructionState {
    pub(crate) fn new() -> Self {
        Self {
            domain: NumericConstructionDomainId::fresh(),
            classes: Vec::new(),
            shapes: Vec::new(),
            shape_pin_marks: Vec::new(),
            shape_pin_epoch: 0,
            shape_authored_order: Vec::new(),
            bindings: Vec::new(),
            next_authored_order: 0,
            binding_authored_order: Vec::new(),
            continuations: Vec::new(),
            forward_producers: Vec::new(),
            byte_width_origins: Vec::new(),
            declared_bindings: Vec::new(),
            template_literal_constraints: Vec::new(),
            capture_preflight: Vec::new(),
            capacity_proof_order: Vec::new(),
            pending_capacity_views: None,
            released: false,
        }
    }

    pub(crate) fn defer_capture_preflight(&mut self, work: CapturePreflight) {
        self.capture_preflight.push(work);
    }

    pub(crate) fn take_capture_preflight(&mut self) -> Vec<CapturePreflight> {
        std::mem::take(&mut self.capture_preflight)
    }

    pub(crate) fn defer_capacity_proof(&mut self, view: TemplateTirReference) {
        self.capacity_proof_order.push(view);
        if let Some(pending) = &mut self.pending_capacity_views {
            pending.insert(view);
        }
    }

    pub(crate) fn retire_capacity_proof(&mut self, view: TemplateTirReference) {
        if self.capacity_proof_order.is_empty() {
            return;
        }
        self.pending_capacity_views
            .get_or_insert_with(|| self.capacity_proof_order.iter().copied().collect())
            .remove(&view);
    }

    pub(crate) fn take_capacity_proofs(
        &mut self,
    ) -> impl Iterator<Item = TemplateTirReference> + use<> {
        let pending = self.pending_capacity_views.take();
        std::mem::take(&mut self.capacity_proof_order)
            .into_iter()
            .filter(move |view| pending.as_ref().is_none_or(|set| set.contains(view)))
    }

    pub(crate) fn defer_template_literal_hint(
        &mut self,
        shape: KnownShapeId,
        type_id: TypeId,
        span: Option<SourceSpan>,
    ) {
        self.template_literal_constraints
            .push(TemplateLiteralConstraint::Hint(shape, type_id, span));
    }

    pub(crate) fn defer_template_literal_peers(&mut self, left: KnownShapeId, right: KnownShapeId) {
        self.template_literal_constraints
            .push(TemplateLiteralConstraint::Peers(left, right));
    }

    /// Capture eligibility on the binding, before its class can join a forward origin.
    /// A stored collection is a sequence, not a direct use of its element binding.
    pub(crate) fn defer_template_entry_reference(
        &mut self,
        member: KnownShapeId,
        reference: DirectPendingReference,
    ) {
        let KnownShape::Numeric(member) = self.shape(member) else {
            return;
        };
        if !direct_reference_eligible(self, reference.binding) {
            return;
        }
        let authored_order = self.take_authored_order();
        self.template_literal_constraints
            .push(TemplateLiteralConstraint::EntryReference {
                member,
                entry: reference.binding,
                span: reference.span,
                authored_order,
            });
    }

    pub(crate) fn apply_template_literal_constraints(
        &mut self,
        environment: &crate::compiler_frontend::datatypes::environment::TypeEnvironment,
    ) {
        use crate::compiler_frontend::ast::numeric_known_shape::{
            join_open_template_literal_peers, register_open_literal_shape_hint,
        };
        // Finish ordinary joins before using a class root as a worklist key.
        let mut constraints = std::mem::take(&mut self.template_literal_constraints);
        constraints.retain(|constraint| {
            match *constraint {
                TemplateLiteralConstraint::Hint(shape, type_id, span) => {
                    register_open_literal_shape_hint(self, environment, shape, type_id, span)
                }
                TemplateLiteralConstraint::Peers(left, right) => {
                    join_open_template_literal_peers(self, environment, left, right)
                }
                TemplateLiteralConstraint::EntryReference { .. } => return true,
            }
            false
        });

        // Reuse the capture buffer. Each link waits at most once, even in a
        // cycle. A cycle with no independent witness cannot choose a width.
        let mut waiting: FxHashMap<_, Vec<_>> = FxHashMap::default();
        while let Some(
            link @ TemplateLiteralConstraint::EntryReference {
                member,
                entry,
                span,
                authored_order,
            },
        ) = constraints.pop()
        {
            let source = self.find_root(member);
            let entry_class = match binding_known_shape(self, entry) {
                Some(shape) => match self.shape(shape) {
                    KnownShape::Numeric(class) => class,
                    _ => continue,
                },
                None => binding_class(self, entry),
            };
            let target = self.find_root(entry_class);
            if source == target {
                continue;
            }
            let Some((type_id, _)) = self.template_literal_peer_type(source) else {
                if self.classes[source.as_usize()].first_receiver.is_none() {
                    waiting.entry(source).or_default().push(link);
                }
                continue;
            };
            // A pinned generic result may refuse a different numeric family.
            // Only a witness admitted by the binding can wake its own entries.
            register_ordered_binding_witness(
                self,
                environment,
                entry,
                type_id,
                span,
                authored_order,
            );
            if !waiting.is_empty()
                && self.template_literal_peer_type(target).is_some()
                && let Some(mut ready) = waiting.remove(&target)
            {
                constraints.append(&mut ready);
            }
        }
    }

    pub(crate) fn class_accepts_template_literal_hint(&mut self, class: NumericClassId) -> bool {
        let root = self.find_root(class).as_usize();
        let row = &self.classes[root];
        !row.forward && row.family.is_some() && row.first_receiver.is_none()
    }

    pub(crate) fn template_literal_peer_type(
        &mut self,
        class: NumericClassId,
    ) -> Option<(TypeId, Option<SourceSpan>)> {
        let root = self.find_root(class).as_usize();
        let row = &self.classes[root];
        if row.differing_receiver.is_some() {
            return None;
        }
        row.first_receiver
            .map(|witness| (witness.type_id, witness.span))
    }

    /// Intern one known-shape node and return its dense ID.
    ///
    /// WHAT: appends to the body-owned shape table and fails rather than wrap when the table
    ///       exhausts the 32-bit ID space.
    /// WHY: IDs are the only shared handle to a shape, so the table alone owns its structure and no
    ///      descriptor graph is cloned per binding or use.
    pub(crate) fn intern_shape(&mut self, shape: KnownShape) -> ConstructionResult<KnownShapeId> {
        let authored_order = self.take_authored_order();
        self.intern_ordered_shape(shape, authored_order)
    }

    pub(crate) fn intern_ordered_shape(
        &mut self,
        shape: KnownShape,
        authored_order: u64,
    ) -> ConstructionResult<KnownShapeId> {
        self.ensure_live("a known shape")?;
        let id = KnownShapeId::from_dense_index(self.shapes.len())?;
        self.shapes.push(shape);
        self.shape_authored_order.push(authored_order);
        Ok(id)
    }

    pub(crate) fn shape_authored_order(&self, shape: KnownShapeId) -> u64 {
        self.shape_authored_order[shape.as_usize()]
    }

    /// Intern one declared-substitution node and return its dense ID.
    ///
    /// WHAT: appends `edges` in canonical parameter-identity order to the body-owned binding
    ///       table, then records their range. Every ID is checked before either table grows.
    /// WHY: a node holds only a `Copy` range, so a declared envelope never owns a graph of its
    ///      edges and reads stay allocation-free.
    pub(crate) fn intern_declared_substitution(
        &mut self,
        declared_type_id: TypeId,
        edges: &[KnownShapeBinding],
    ) -> ConstructionResult<KnownShapeId> {
        self.ensure_live("a declared substitution")?;
        let id = KnownShapeId::from_dense_index(self.shapes.len())?;
        let start = checked_dense_id(self.declared_bindings.len(), "declared binding")?;
        let end_len = self
            .declared_bindings
            .len()
            .checked_add(edges.len())
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "numeric construction declared binding table length overflowed",
                )
            })?;
        let end = checked_dense_id(end_len, "declared binding")?;
        self.declared_bindings.extend_from_slice(edges);
        // Producers supply one edge per parameter. Canonical identity order lets readers
        // binary-search individual edges and merge envelopes without allocating a lookup map.
        self.declared_bindings[start as usize..end as usize]
            .sort_unstable_by_key(|edge| edge.parameter.0);
        self.shapes.push(KnownShape::DeclaredSubstitution {
            declared_type_id,
            bindings: KnownShapeBindingRange::new(start, end),
        });
        let authored_order = edges
            .iter()
            .map(|edge| self.shape_authored_order(edge.shape))
            .min()
            .unwrap_or(0);
        self.shape_authored_order.push(authored_order);
        Ok(id)
    }

    /// The declared-substitution edge at `index` in the body-owned binding table.
    ///
    /// WHY: a range is only built by `intern_declared_substitution`, so an out-of-range index is
    ///      an internal invariant break, not a user error.
    pub(crate) fn declared_binding(&self, index: usize) -> KnownShapeBinding {
        self.declared_bindings[index]
    }

    /// The shape bound to `parameter` inside a declared-substitution range, if the range names it.
    ///
    /// WHAT: binary-searches the canonical range by parameter identity, never declaration position.
    /// WHY: signature projection reads individual parameters without rescanning the envelope.
    pub(crate) fn declared_binding_shape(
        &self,
        range: KnownShapeBindingRange,
        parameter: GenericParameterId,
    ) -> Option<KnownShapeId> {
        let edges = &self.declared_bindings[range.indices()];
        let index = edges
            .binary_search_by(|edge| {
                increment_ast_counter(AstCounter::NumericDeclaredBindingComparisons);
                edge.parameter.0.cmp(&parameter.0)
            })
            .ok()?;
        Some(edges[index].shape)
    }

    /// The shape node for an ID, copied out of the table.
    ///
    /// WHY: nodes are `Copy`, so a caller reads one without holding a borrow of the table.
    pub(crate) fn shape(&self, shape: KnownShapeId) -> KnownShape {
        self.shapes[shape.as_usize()]
    }

    /// Publish the exact capture or member result to earlier retained reads. Ordinary
    /// shapes are immutable; only the owner of this opaque node can replace it.
    pub(crate) fn resolve_waiting_error_shape(
        &mut self,
        pending: KnownShapeId,
        resolved: KnownShape,
    ) {
        debug_assert!(matches!(self.shape(pending), KnownShape::WaitingError));
        debug_assert!(!matches!(resolved, KnownShape::WaitingError));
        self.shapes[pending.as_usize()] = resolved;
    }

    /// Start a pin walk without allocating a visited set for each declaration.
    ///
    /// WHY: shape identities stay dense for the body's lifetime. Epochs invalidate earlier walks
    ///      while retaining their scratch capacity, so later stronger pins still reach every leaf.
    pub(crate) fn begin_shape_pin_walk(&mut self) -> u32 {
        self.shape_pin_marks.resize(self.shapes.len(), 0);
        if self.shape_pin_epoch == u32::MAX {
            self.shape_pin_marks.fill(0);
            self.shape_pin_epoch = 0;
        }
        self.shape_pin_epoch += 1;
        self.shape_pin_epoch
    }

    pub(crate) fn visit_shape_pin_node(&mut self, shape: KnownShapeId, epoch: u32) -> bool {
        let mark = &mut self.shape_pin_marks[shape.as_usize()];
        if *mark == epoch {
            return false;
        }
        *mark = epoch;
        true
    }

    /// The numeric class a collection element's loop item shares with its source literal.
    ///
    /// WHAT: a numeric element returns its own class, so the item and the literal share one leaf.
    ///       Any other element gets a fresh class that the item's recipe, not its class default,
    ///       resolves.
    /// WHY: a numeric loop item must constrain the source literal's leaves directly, not a copy.
    pub(crate) fn collection_element_class(
        &mut self,
        element: KnownShapeId,
    ) -> ConstructionResult<NumericClassId> {
        match self.shape(element) {
            KnownShape::Numeric(class) => Ok(class),
            KnownShape::Concrete { .. }
            | KnownShape::WaitingError
            | KnownShape::Collection { .. }
            | KnownShape::Map { .. }
            | KnownShape::DeclaredSubstitution { .. }
            | KnownShape::Optional { .. } => Ok(self.create_class()?),
        }
    }

    /// The element node of a collection shape a loop item draws its descriptor from.
    ///
    /// WHAT: reads the `element` of a `Collection` node. Every other shape answers a compiler error.
    /// WHY: a pending loop source names its collection node, while the item's class and recipe are
    ///      defined over the element node.
    pub(crate) fn collection_element_shape(
        &self,
        collection: KnownShapeId,
    ) -> ConstructionResult<KnownShapeId> {
        match self.shape(collection) {
            KnownShape::Collection { element, .. } => Ok(element),
            KnownShape::Concrete { .. }
            | KnownShape::WaitingError
            | KnownShape::Numeric(_)
            | KnownShape::Map { .. }
            | KnownShape::DeclaredSubstitution { .. }
            | KnownShape::Optional { .. } => crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "a collection loop item was declared over a known shape that is not a collection",
            ),
        }
    }

    /// The identity of this construction domain.
    ///
    /// WHAT: stable for the whole lifetime of the body root that owns these tables.
    /// WHY: module-wide pending records must select their owning body's work without guessing a
    ///      frame or reusing a dense ID from another domain.
    pub(crate) fn domain_id(&self) -> NumericConstructionDomainId {
        self.domain
    }

    /// Reject new construction work after the owning body released its domain.
    ///
    /// WHAT: the single lifetime guard every registering entry point consults.
    /// WHY: a body root must complete and release exactly once; a registration arriving after
    ///      release belongs to no completion pass and would otherwise never resolve.
    fn ensure_live(&self, registration: &str) -> Result<(), InfrastructureFailure> {
        if self.released {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "{registration} was registered after its body root released the numeric \
                 construction domain"
                ),
            ));
        }
        Ok(())
    }

    /// The authored value mode of a live pending binding row.
    ///
    /// WHAT: bounds-checked row lookup; a foreign or released binding ID returns `None`.
    /// WHY: template heads must read the declared mode without defaulting the binding, and an
    ///      unresolvable row must surface as a broken compiler invariant, never as a value.
    pub(crate) fn binding_value_mode(&self, id: NumericBindingId) -> Option<ValueMode> {
        self.bindings.get(id.as_usize()).map(|row| row.value_mode)
    }

    // --------------------------
    //  Origins and equalities
    // --------------------------

    pub(crate) fn create_class(&mut self) -> Result<NumericClassId, InfrastructureFailure> {
        self.ensure_live("a numeric origin")?;
        let id = NumericClassId(checked_dense_id(self.classes.len(), "origin")?);
        self.classes.push(ClassRow {
            parent: id.0,
            rank: 0,
            first_receiver: None,
            differing_receiver: None,
            first_receiver_is_symbolic_peer: false,
            family: None,
            pin: NumericPin::Unpinned,
            loop_ineligible_receiver: None,
            forward: false,
            forward_producers: BinaryHeap::new(),
        });
        Ok(id)
    }

    pub(crate) fn classes_share_root(
        &mut self,
        left: NumericClassId,
        right: NumericClassId,
    ) -> bool {
        self.find_root(left) == self.find_root(right)
    }

    /// Canonical class identity until the next equality merge.
    pub(super) fn find_root(&mut self, class: NumericClassId) -> NumericClassId {
        let mut current = class.0 as usize;
        loop {
            let parent = self.classes[current].parent as usize;
            if parent == current {
                return NumericClassId(current as u32);
            }
            let grandparent = self.classes[parent].parent as usize;
            self.classes[current].parent = grandparent as u32;
            current = grandparent;
        }
    }

    /// A join must not reclassify a pinned whole origin or transfer a provisional
    /// symbolic peer into an independently bound, forward or differently typed leaf.
    pub(crate) fn numeric_classes_join_refused(
        &mut self,
        left: NumericClassId,
        right: NumericClassId,
    ) -> bool {
        let left = self.find_root(left).as_usize();
        let right = self.find_root(right).as_usize();
        if left == right {
            return false;
        }
        let left = &self.classes[left];
        let right = &self.classes[right];
        (left.pinned_family() == Some(NumericFamily::Whole)
            && right.family == Some(NumericFamily::Decimal))
            || (right.pinned_family() == Some(NumericFamily::Whole)
                && left.family == Some(NumericFamily::Decimal))
            || left
                .symbolic_peer_type()
                .is_some_and(|peer| right.refuses_symbolic_peer(peer))
            || right
                .symbolic_peer_type()
                .is_some_and(|peer| left.refuses_symbolic_peer(peer))
    }

    /// Merge two classes into one equality class, keeping their receiving witnesses.
    pub(crate) fn union_classes(
        &mut self,
        left: NumericClassId,
        right: NumericClassId,
    ) -> NumericClassId {
        let left_root = self.find_root(left);
        let right_root = self.find_root(right);
        if left_root == right_root {
            return left_root;
        }
        let (winner, loser) = if self.classes[left_root.as_usize()].rank
            >= self.classes[right_root.as_usize()].rank
        {
            (left_root, right_root)
        } else {
            (right_root, left_root)
        };
        let loser_row = &mut self.classes[loser.as_usize()];
        let first = loser_row.first_receiver.take();
        let differing = loser_row.differing_receiver.take();
        if loser_row.first_receiver_is_symbolic_peer {
            if let Some(witness) = first {
                self.classes[winner.as_usize()].insert_symbolic_peer(witness);
            }
        } else {
            // These two witnesses preserve every merged exact conflict.
            for witness in [first, differing].into_iter().flatten() {
                self.classes[winner.as_usize()].insert_receiver(witness);
            }
        }
        let loser_family = self.classes[loser.as_usize()].family;
        let winner_family = self.classes[winner.as_usize()].family;
        self.classes[winner.as_usize()].family = match (winner_family, loser_family) {
            (Some(winner_family), Some(loser_family)) => Some(winner_family.merge(loser_family)),
            (family, None) | (None, family) => family,
        };
        let loser_pin = self.classes[loser.as_usize()].pin;
        self.classes[winner.as_usize()].pin = self.classes[winner.as_usize()].pin.max(loser_pin);
        if let Some(witness) = self.classes[loser.as_usize()]
            .loop_ineligible_receiver
            .take()
        {
            retain_earliest_receiver(
                &mut self.classes[winner.as_usize()].loop_ineligible_receiver,
                witness,
            );
        }
        let loser_forward = self.classes[loser.as_usize()].forward;
        self.classes[winner.as_usize()].forward |= loser_forward;
        let mut loser_producers =
            std::mem::take(&mut self.classes[loser.as_usize()].forward_producers);
        self.classes[winner.as_usize()]
            .forward_producers
            .append(&mut loser_producers);
        self.classes[loser.as_usize()].parent = winner.0;
        if self.classes[winner.as_usize()].rank == self.classes[loser.as_usize()].rank {
            self.classes[winner.as_usize()].rank += 1;
        }
        winner
    }

    pub(crate) fn take_authored_order(&mut self) -> u64 {
        let order = self.next_authored_order;
        self.next_authored_order += 1;
        order
    }

    pub(crate) fn binding_authored_order(&self, binding: NumericBindingId) -> u64 {
        self.binding_authored_order[binding.as_usize()]
    }

    pub(crate) fn add_ordered_receiver_witness(
        &mut self,
        class: NumericClassId,
        type_id: TypeId,
        span: Option<SourceSpan>,
        authored_order: u64,
        environment: &TypeEnvironment,
    ) {
        let root = self.find_root(class);
        let witness = ReceiverWitness {
            type_id,
            span,
            authored_order,
        };
        let row = &mut self.classes[root.as_usize()];
        row.insert_receiver(witness);
        // Record the shared policy before a pin exists, so a later loop pin needs no replay.
        if !family_receives_recipe(Some(NumericFamily::Whole), type_id, environment) {
            retain_earliest_receiver(&mut row.loop_ineligible_receiver, witness);
        }
    }

    /// An exact witness, named binding or forward computation keeps its natural type
    /// even when it shares a root with the receiving raw literal.
    pub(crate) fn register_symbolic_literal_receiver(
        &mut self,
        class: NumericClassId,
        witness: ReceiverWitness,
        environment: &TypeEnvironment,
    ) {
        let root = self.find_root(class);
        let row = &self.classes[root.as_usize()];
        if row.pin == NumericPin::Unpinned && !row.forward && row.first_receiver.is_none() {
            self.add_ordered_receiver_witness(
                root,
                witness.type_id,
                witness.span,
                witness.authored_order,
                environment,
            );
        }
    }

    /// Admit a signature's symbolic peer only to a still-open literal. Retain its
    /// provenance so a later outer call cannot use a class join to bypass this guard.
    pub(crate) fn register_symbolic_peer_receiver(
        &mut self,
        class: NumericClassId,
        witness: ReceiverWitness,
    ) {
        let root = self.find_root(class);
        let row = &mut self.classes[root.as_usize()];
        if row.pin == NumericPin::Unpinned && !row.forward {
            row.insert_symbolic_peer(witness);
        }
    }

    fn class_root(&self, mut class: NumericClassId) -> NumericClassId {
        while self.classes[class.as_usize()].parent != class.0 {
            class = NumericClassId(self.classes[class.as_usize()].parent);
        }
        class
    }

    /// The leading exact or provisional symbolic receiver, read through a shared borrow.
    ///
    /// WHAT: follows parent links to the class root without path compression and returns the
    ///       earliest authored witness type registered there.
    /// WHY: handler discovery reads numeric state while it is borrowed immutably, whereas
    ///      `first_receiver_witness` compresses paths through `&mut self`.
    pub(crate) fn first_receiver_type(&self, class: NumericClassId) -> Option<TypeId> {
        self.classes[self.class_root(class).as_usize()]
            .first_receiver
            .map(|witness| {
                increment_ast_counter(AstCounter::NumericReceiverWitnessesInspected);
                witness.type_id
            })
    }

    /// The leading receiver, including its span and parse-time provenance.
    ///
    /// WHY: projected concrete leaves and completion errors share the retained authored witness.
    pub(crate) fn first_receiver_witness(
        &mut self,
        class: NumericClassId,
    ) -> Option<ReceiverWitness> {
        let root = self.find_root(class);
        self.classes[root.as_usize()].first_receiver.inspect(|_| {
            increment_ast_counter(AstCounter::NumericReceiverWitnessesInspected);
        })
    }

    /// Record the authored family of one literal leaf on its origin class.
    pub(crate) fn note_class_family(&mut self, class: NumericClassId, family: NumericFamily) {
        let root = self.find_root(class);
        let row = &mut self.classes[root.as_usize()];
        row.family = Some(match row.family {
            Some(existing) => existing.merge(family),
            None => family,
        });
    }

    /// The merged authored family of one origin class (`Whole` when no leaf noted one).
    pub(crate) fn class_family(&mut self, class: NumericClassId) -> NumericFamily {
        let root = self.find_root(class);
        self.classes[root.as_usize()]
            .family
            .unwrap_or(NumericFamily::Whole)
    }

    /// Pin a numeric origin so peers cannot reclassify its family.
    ///
    /// WHAT: a bound origin keeps its noted whole or binary-float family. A whole loop item takes
    ///       the stronger integer-only pin; a binary-float loop item keeps the ordinary bound pin.
    ///       A stronger pin replaces a weaker one and is never weakened by a later bound.
    /// WHY: a loop introduces a named item without changing its source family. Both families
    ///      remain fixed, while only whole items need the integer-only receiver replay.
    pub(crate) fn pin_numeric_origin(&mut self, class: NumericClassId, pin: NumericPin) {
        let root = self.find_root(class);
        let row = &mut self.classes[root.as_usize()];
        let pin = match (pin, row.family) {
            (NumericPin::Bound, Some(_)) | (NumericPin::LoopItem, Some(NumericFamily::Decimal)) => {
                NumericPin::Bound
            }
            (NumericPin::LoopItem, Some(NumericFamily::Whole)) => NumericPin::LoopItem,
            _ => return,
        };
        row.pin = row.pin.max(pin);
    }

    /// The family a pinned origin admits from its receivers, or `None` when the origin is unpinned.
    ///
    /// WHAT: a loop item admits only integer receivers and reports `Whole`. A bound origin reports
    ///       its own merged family.
    /// WHY: every pin reads the one receiver policy in `family_receives_recipe`, so no second table
    ///      decides which receivers a pin admits.
    pub(crate) fn class_pinned_family(&mut self, class: NumericClassId) -> Option<NumericFamily> {
        let root = self.find_root(class);
        self.classes[root.as_usize()].pinned_family()
    }

    /// Record an exact peer that a pin refused at registration, without typing the class.
    ///
    /// WHY: a bound pin ignores refused incompatible peers, but a later loop item pin must
    /// still reject them, whichever traversal order registered the peer.
    pub(crate) fn refuse_ordered_pinned_peer(
        &mut self,
        class: NumericClassId,
        type_id: TypeId,
        span: Option<SourceSpan>,
        authored_order: u64,
    ) {
        let root = self.find_root(class);
        // Every refused peer remains a loop offender, regardless of its scalar family.
        retain_earliest_receiver(
            &mut self.classes[root.as_usize()].loop_ineligible_receiver,
            ReceiverWitness {
                type_id,
                span,
                authored_order,
            },
        );
    }

    /// Mark the class created for one named forward fragment.
    pub(crate) fn mark_forward(&mut self, class: NumericClassId) {
        self.classes[class.as_usize()].forward = true;
    }

    /// Whether a merged class carries a named forward fragment's natural result. Walks to the root
    /// without path compression, so every member of a union reports the same fact.
    pub(crate) fn class_is_forward(&self, class: NumericClassId) -> bool {
        self.classes[self.class_root(class).as_usize()].forward
    }

    // --------------------------
    //  Pending bindings
    // --------------------------

    pub(crate) fn register_binding(
        &mut self,
        mut row: PendingBindingRow,
    ) -> Result<NumericBindingId, InfrastructureFailure> {
        self.ensure_live("a pending numeric binding")?;
        let id = NumericBindingId(checked_dense_id(self.bindings.len(), "pending binding")?);
        row.origin = self.recipe_origin_queries(row.recipe.as_ref());
        let authored_order = self.take_authored_order();
        self.binding_authored_order.push(authored_order);
        self.bindings.push(row);
        Ok(id)
    }

    pub(crate) fn binding(&self, id: NumericBindingId) -> &PendingBindingRow {
        &self.bindings[id.as_usize()]
    }

    /// Read one binding's stable origin facts without following its alias recipe.
    fn binding_origin_queries(&self, binding: NumericBindingId) -> BindingOriginQueries {
        increment_ast_counter(AstCounter::NumericAliasOriginSteps);
        self.binding(binding).origin
    }

    /// Capture the recipe's origin once, before this binding becomes available to later aliases.
    ///
    /// WHY: producer lists and shape IDs are fixed at declaration birth. Class unions can change
    ///      their numeric leaves later, but cannot replace these shape or reference boundaries.
    fn recipe_origin_queries(&self, recipe: Option<&NumericRecipe>) -> BindingOriginQueries {
        let mut origin = BindingOriginQueries::default();
        match recipe {
            Some(NumericRecipe::Alias { source, .. }) => {
                origin = self.binding_origin_queries(*source);
            }
            Some(NumericRecipe::Directed { shape, .. }) => {
                origin.known_shape = *shape;
                origin.is_forward = shape.is_none();
            }
            Some(NumericRecipe::MultiBindSlot {
                producers, shape, ..
            }) => {
                origin.known_shape = *shape;
                origin.is_forward = producers.iter().any(|producer| match producer.kind {
                    PendingMultiBindProducerKind::Binding(source) => {
                        self.binding_origin_queries(source).is_forward
                    }
                    PendingMultiBindProducerKind::Forward => true,
                    PendingMultiBindProducerKind::Raw(_) => false,
                });
            }
            Some(NumericRecipe::CollectionElement { element }) => {
                origin.known_shape = Some(*element);
            }
            Some(
                NumericRecipe::CaughtError { shape } | NumericRecipe::PatternPayload { shape },
            ) => {
                origin.known_shape = Some(*shape);
            }
            Some(NumericRecipe::Raw { .. } | NumericRecipe::RangeCounter { .. }) | None => {}
        }
        origin
    }

    /// Take one binding's retained recipe for its single completion pass.
    ///
    /// WHAT: moves the authored fragment out of the row, leaving `None`. The birth-time origin
    ///       facts remain available to completion and later reference reads.
    /// WHY: the recipe must reach completion exactly once and be materialised by move, never
    ///      cloned for a probe or a second resolution attempt.
    pub(crate) fn take_binding_recipe(
        &mut self,
        id: NumericBindingId,
    ) -> Result<NumericRecipe, InfrastructureFailure> {
        let row = &mut self.bindings[id.as_usize()];
        let recipe = row.recipe.take().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a pending numeric binding's recipe was taken twice by body-root completion",
            )
        })?;
        Ok(recipe)
    }

    /// All pending bindings in creation order.
    pub(crate) fn bindings(&self) -> &[PendingBindingRow] {
        &self.bindings
    }

    // --------------------------
    //  Continuations
    // --------------------------

    pub(crate) fn register_continuation(
        &mut self,
        continuation: NumericContinuation,
        policy: NumericPolicy,
    ) -> Result<NumericContinuationId, InfrastructureFailure> {
        self.ensure_live("a numeric-dependent statement")?;
        let id = NumericContinuationId(checked_dense_id(self.continuations.len(), "continuation")?);
        self.continuations.push(Some(RetainedContinuation {
            continuation,
            policy,
        }));
        Ok(id)
    }

    /// The number of registered continuations, in dense ID order.
    pub(crate) fn continuation_count(&self) -> usize {
        self.continuations.len()
    }

    /// Read one live continuation without taking ownership of its authored payload.
    pub(crate) fn continuation(&self, id: NumericContinuationId) -> Option<&NumericContinuation> {
        self.continuations
            .get(id.as_usize())
            .and_then(Option::as_ref)
            .map(|retained| &retained.continuation)
    }

    /// Direct multi-bind forward completion bypasses ordinary continuation
    /// resumption, but still needs its producer's lexical policy.
    pub(crate) fn continuation_policy(
        &self,
        id: NumericContinuationId,
    ) -> Result<NumericPolicy, InfrastructureFailure> {
        self.continuations
            .get(id.as_usize())
            .and_then(Option::as_ref)
            .map(|retained| retained.policy)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "constraint lookup read a numeric continuation that is not live",
                )
            })
    }

    /// Run one read-only walk over the retained continuations while they are detached.
    ///
    /// WHAT: moves the continuation table out, hands the walk a read view of it together with this
    ///       state for receiver merges, then restores the table before returning.
    /// WHY: a fallback walk reads retained bodies and merges receiver classes in the same state.
    ///      Moving the table out lets both borrows coexist without collecting or copying bodies.
    pub(crate) fn with_detached_continuations<Output>(
        &mut self,
        walk: impl FnOnce(&DetachedContinuations, &mut Self) -> Output,
    ) -> Output {
        let detached = DetachedContinuations {
            entries: std::mem::take(&mut self.continuations),
        };
        let output = walk(&detached, self);
        self.continuations = detached.entries;
        output
    }

    /// Move one retained `then` value to body-root completion.
    ///
    /// WHAT: marks exactly one producer slot as taken while its expression is completed.
    /// WHY: an inferred multi-bind slot may need a forward producer's real result type before its
    ///      enclosing value block resumes; the completed expression is put back in this slot and
    ///      reused by the authored `then` node.
    pub(crate) fn take_then_value(
        &mut self,
        id: NumericContinuationId,
        value_index: usize,
    ) -> Result<StatementExpression, InfrastructureFailure> {
        let Some(Some(RetainedContinuation {
            continuation: NumericContinuation::ThenValue(continuation),
            ..
        })) = self.continuations.get_mut(id.as_usize())
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "multi-bind producer routing addressed a continuation that is not a live `then`",
            ));
        };
        let Some(slot) = continuation.values.get_mut(value_index) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "multi-bind producer routing addressed a `then` value outside its slot list",
            ));
        };
        match std::mem::replace(
            slot,
            crate::compiler_frontend::ast::statements::value_production::ThenValueSlot::Taken,
        ) {
            crate::compiler_frontend::ast::statements::value_production::ThenValueSlot::Pending(
                value,
            ) => Ok(value),
            other => {
                *slot = other;
                Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "multi-bind producer routing tried to complete a `then` value more than once",
                ))
            }
        }
    }

    /// Whether a `then` producer slot has already been completed and returned its expression.
    pub(crate) fn is_then_value_completed(
        &self,
        id: NumericContinuationId,
        value_index: usize,
    ) -> bool {
        let Some(Some(RetainedContinuation {
            continuation: NumericContinuation::ThenValue(continuation),
            ..
        })) = self.continuations.get(id.as_usize())
        else {
            return false;
        };
        matches!(
            continuation.values.get(value_index),
            Some(crate::compiler_frontend::ast::statements::value_production::ThenValueSlot::Completed(_))
        )
    }

    /// Return one completed forward producer to its authored `then` slot.
    pub(crate) fn complete_then_value(
        &mut self,
        id: NumericContinuationId,
        value_index: usize,
        expression: ExprId,
    ) -> Result<(), InfrastructureFailure> {
        let Some(Some(RetainedContinuation {
            continuation: NumericContinuation::ThenValue(continuation),
            ..
        })) = self.continuations.get_mut(id.as_usize())
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "multi-bind producer completion addressed a continuation that is not a live `then`",
            ));
        };
        let Some(slot) = continuation.values.get_mut(value_index) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "multi-bind producer completion addressed a `then` value outside its slot list",
            ));
        };
        match std::mem::replace(
            slot,
            crate::compiler_frontend::ast::statements::value_production::ThenValueSlot::Completed(
                expression,
            ),
        ) {
            crate::compiler_frontend::ast::statements::value_production::ThenValueSlot::Taken => {
                Ok(())
            }
            other => {
                *slot = other;
                Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "multi-bind producer completion had no matching taken `then` value",
                ))
            }
        }
    }

    /// The authored produced values of a retained `then` continuation, when the record is live.
    ///
    /// WHAT: read-only access to the per-slot parsed values of one `then` statement.
    /// WHY: a multi-bind target resolves from the real producer per slot — a materialised value's
    ///      `TypeId` or a retained value's own numeric recipe/expectation — without re-parsing the
    ///      block or completing it first.
    pub(crate) fn continuation_then_values(
        &self,
        id: NumericContinuationId,
    ) -> Option<&crate::compiler_frontend::ast::statements::value_production::ThenValueContinuation>
    {
        match self
            .continuations
            .get(id.as_usize())
            .and_then(Option::as_ref)
            .map(|retained| &retained.continuation)
        {
            Some(NumericContinuation::ThenValue(continuation)) => Some(continuation),
            _ => None,
        }
    }
    /// Add a resolved multi-bind receiver to one still-inferred raw `then` slot.
    ///
    /// WHAT: fills only an absent per-slot expectation on the authored continuation.
    /// WHY: raw literals need the final target type before body completion, while the enclosing
    ///      value block must retain its original inferred-slot contract to diagnose conflicts.
    pub(crate) fn set_then_value_expected_type(
        &mut self,
        id: NumericContinuationId,
        value_index: usize,
        type_id: TypeId,
    ) -> Result<(), InfrastructureFailure> {
        let Some(Some(RetainedContinuation {
            continuation: NumericContinuation::ThenValue(continuation),
            ..
        })) = self.continuations.get_mut(id.as_usize())
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "multi-bind raw producer routing addressed a continuation that is not a live `then`",
            ));
        };
        let Some(expected_type) = continuation.slot_expected_types.get_mut(value_index) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "multi-bind raw producer routing addressed a `then` slot outside its receiver contract",
            ));
        };
        if expected_type.is_none() {
            *expected_type = Some(type_id);
        }
        Ok(())
    }

    /// Take one retained continuation for resumption.
    ///
    /// WHAT: moves the continuation out of its dense slot, leaving `None`.
    /// WHY: resumption consumes the retained fragment exactly once; a memoized second read is an
    ///      invariant failure, never a replay.
    pub(crate) fn take_continuation(
        &mut self,
        id: NumericContinuationId,
    ) -> Option<RetainedContinuation> {
        self.continuations
            .get_mut(id.as_usize())
            .and_then(Option::take)
    }

    // --------------------------
    //  Completion support
    // --------------------------

    /// Release every construction table after the body completed.
    ///
    /// WHAT: drops pending bindings, equality state and continuation records once the
    ///       completed AST does not need them.
    /// WHY: no numeric origin, recipe or suspended check may outlive the body boundary.
    pub(crate) fn release(&mut self) {
        self.classes = Vec::new();
        self.shapes = Vec::new();
        self.shape_pin_marks = Vec::new();
        self.shape_pin_epoch = 0;
        self.shape_authored_order = Vec::new();
        self.bindings = Vec::new();
        self.binding_authored_order = Vec::new();
        self.continuations = Vec::new();
        self.forward_producers = Vec::new();
        self.byte_width_origins = Vec::new();
        self.declared_bindings = Vec::new();
        self.template_literal_constraints = Vec::new();
        self.capture_preflight = Vec::new();
        self.capacity_proof_order = Vec::new();
        self.pending_capacity_views = None;
        self.released = true;
    }

    // --------------------------
    //  Forward producer registry
    // --------------------------

    /// Register one forward fragment as a pending producer of its numeric class.
    ///
    /// WHAT: moves the fragment into the body-owned registry and returns its dense ID.
    /// WHY: the fragment completes once, when its first consumer or a connected class demands it,
    ///      rather than at its enclosing statement.
    pub(crate) fn register_forward_producer(
        &mut self,
        class: NumericClassId,
        shape: KnownShapeId,
        fragment: DeferredNumericExpression,
        policy: NumericPolicy,
    ) -> Result<ForwardProducerId, InfrastructureFailure> {
        self.ensure_live("a forward producer")?;
        let id = ForwardProducerId::from_dense_index(self.forward_producers.len())?;
        let authored_order = self.take_authored_order();
        self.forward_producers.push(ForwardProducer {
            class,
            shape,
            authored_order,
            policy,
            state: ForwardProducerState::Pending(fragment),
        });
        let root = self.find_root(class);
        self.classes[root.as_usize()]
            .forward_producers
            .push(Reverse(id.0));
        Ok(id)
    }

    pub(crate) fn forward_producer_authored_order(&self, producer: ForwardProducerId) -> u64 {
        self.forward_producers[producer.as_usize()].authored_order
    }

    pub(crate) fn forward_producer_policy(&self, producer: ForwardProducerId) -> NumericPolicy {
        self.forward_producers[producer.as_usize()].policy
    }

    pub(crate) fn pending_forward_producer_fragment(
        &self,
        producer: ForwardProducerId,
    ) -> Option<&DeferredNumericExpression> {
        match &self.forward_producers[producer.as_usize()].state {
            ForwardProducerState::Pending(fragment) => Some(fragment),
            _ => None,
        }
    }

    /// Give live producers in one argument's range the literal context selected for their roots.
    /// Settled producers and those outside the range keep their natural result.
    pub(crate) fn set_pending_forward_destinations(
        &mut self,
        owned: &std::ops::Range<usize>,
        mut destination_for_root: impl FnMut(&mut Self, NumericClassId) -> Option<TypeId>,
    ) {
        for index in owned.clone() {
            increment_ast_counter(AstCounter::NumericForwardDestinationProducersInspected);
            let Some(ForwardProducer {
                class,
                state: ForwardProducerState::Pending(_),
                ..
            }) = self.forward_producers.get(index)
            else {
                continue;
            };
            let root = self.find_root(*class);
            if let Some(destination) = destination_for_root(self, root)
                && let ForwardProducerState::Pending(fragment) =
                    &mut self.forward_producers[index].state
            {
                fragment.expected = ExpectedType::NumericLiteral(destination);
            }
        }
    }

    /// The numeric class of `shape` when that class carries a forward witness, else `None`.
    ///
    /// WHAT: reads only the shape's own numeric class; compound and concrete shapes report `None`.
    /// WHY: only a forward class defers its producer to registration, so every other shape keeps
    ///      the existing joined path and never reaches the registry.
    pub(crate) fn forward_numeric_class(&self, shape: KnownShapeId) -> Option<NumericClassId> {
        match self.shape(shape) {
            KnownShape::Numeric(class) if self.class_is_forward(class) => Some(class),
            _ => None,
        }
    }

    /// The first pending producer connected to a numeric leaf of `shape`.
    ///
    /// WHAT: each equality root indexes its producers by registration ID. The earliest pending
    ///       head across the shape's leaves is the same producer a registry-wide scan would select.
    /// WHY: completed, resolving and abandoned rows leave the index once, rather than being
    ///      rescanned from zero after every pull. Union transfers the index with the class facts.
    pub(crate) fn next_pending_forward_producer(
        &mut self,
        shape: KnownShapeId,
    ) -> Result<Option<ForwardProducerId>, InfrastructureFailure> {
        match self.shape(shape) {
            KnownShape::Concrete { .. } | KnownShape::WaitingError => return Ok(None),
            KnownShape::Numeric(class) => {
                return Ok(self.pending_forward_producer_for_class(class));
            }
            _ => {}
        }
        self.next_pending_forward_producer_inner(shape, &mut FxHashMap::default())
    }

    fn pending_forward_producer_for_class(
        &mut self,
        class: NumericClassId,
    ) -> Option<ForwardProducerId> {
        let root = self.find_root(class).as_usize();
        loop {
            let Some(&Reverse(index)) = self.classes[root].forward_producers.peek() else {
                break None;
            };
            if matches!(
                self.forward_producers[index as usize].state,
                ForwardProducerState::Pending(_)
            ) {
                break Some(ForwardProducerId(index));
            }
            self.classes[root].forward_producers.pop();
        }
    }

    /// Memoise only this demand: claiming a producer invalidates the next invocation's answers.
    fn next_pending_forward_producer_inner(
        &mut self,
        shape: KnownShapeId,
        memo: &mut FxHashMap<KnownShapeId, Option<ForwardProducerId>>,
    ) -> Result<Option<ForwardProducerId>, InfrastructureFailure> {
        if let Some(next) = memo.get(&shape) {
            return Ok(*next);
        }
        let next = match self.shape(shape) {
            KnownShape::Concrete { .. } | KnownShape::WaitingError => None,
            KnownShape::Numeric(class) => self.pending_forward_producer_for_class(class),
            KnownShape::Collection { element, .. } => {
                self.next_pending_forward_producer_inner(element, memo)?
            }
            KnownShape::Map { key, value } => {
                let key = self.next_pending_forward_producer_inner(key, memo)?;
                let value = self.next_pending_forward_producer_inner(value, memo)?;
                match (key, value) {
                    (Some(key), Some(value)) => Some(if key.0 <= value.0 { key } else { value }),
                    (key, value) => key.or(value),
                }
            }
            KnownShape::Optional { inner } => {
                self.next_pending_forward_producer_inner(inner, memo)?
            }
            KnownShape::DeclaredSubstitution { bindings, .. } => {
                let mut first: Option<ForwardProducerId> = None;
                for index in bindings.indices() {
                    let edge = self.declared_binding(index);
                    if let Some(next) =
                        self.next_pending_forward_producer_inner(edge.shape, memo)?
                        && first.is_none_or(|first| next.0 < first.0)
                    {
                        first = Some(next);
                    }
                }
                first
            }
        };
        memo.insert(shape, next);
        Ok(next)
    }

    /// Claim one pending forward fragment for completion, marking its producer as resolving.
    ///
    /// Returns `None` when the producer is not pending: it is already resolving, completed or taken.
    pub(crate) fn claim_pending_forward_producer(
        &mut self,
        producer: ForwardProducerId,
    ) -> Result<Option<(KnownShapeId, DeferredNumericExpression)>, InfrastructureFailure> {
        let row = self.forward_producer_mut(producer)?;
        if !matches!(row.state, ForwardProducerState::Pending(_)) {
            return Ok(None);
        }
        let ForwardProducerState::Pending(fragment) =
            std::mem::replace(&mut row.state, ForwardProducerState::Resolving)
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a pending forward producer changed state while it was claimed",
            ));
        };
        Ok(Some((row.shape, fragment)))
    }

    /// Record the natural result of a producer claimed by `claim_pending_forward_producer`.
    pub(crate) fn complete_forward_producer(
        &mut self,
        producer: ForwardProducerId,
        expression: ExprId,
    ) -> Result<(), InfrastructureFailure> {
        let row = self.forward_producer_mut(producer)?;
        if !matches!(row.state, ForwardProducerState::Resolving) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a forward producer completed without being claimed for resolution",
            ));
        }
        row.state = ForwardProducerState::Completed(expression);
        Ok(())
    }

    /// Take a completed producer's natural result exactly once.
    ///
    /// Returns `None` while the producer is pending or resolving; a taken producer fails at its caller.
    pub(crate) fn take_completed_forward_producer(
        &mut self,
        producer: ForwardProducerId,
    ) -> Result<Option<ExprId>, InfrastructureFailure> {
        let row = self.forward_producer_mut(producer)?;
        if !matches!(row.state, ForwardProducerState::Completed(_)) {
            return Ok(None);
        }
        let ForwardProducerState::Completed(expression) =
            std::mem::replace(&mut row.state, ForwardProducerState::Taken)
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a completed forward producer changed state while it was taken",
            ));
        };
        Ok(Some(expression))
    }

    /// Mark the registry's current length so a speculative parse can roll back its producers.
    ///
    /// WHAT: returns the dense row count; every row at or after it was registered by the probe.
    /// WHY: a dropped probe leaves its pending producers connected to their classes, so the
    ///      rollback needs a boundary that covers only the rows the probe registered.
    pub(crate) fn forward_producer_checkpoint(&self) -> usize {
        self.forward_producers.len()
    }

    fn forward_producer_mut(
        &mut self,
        producer: ForwardProducerId,
    ) -> Result<&mut ForwardProducer, InfrastructureFailure> {
        self.forward_producers
            .get_mut(producer.as_usize())
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "a forward producer ID named no registered row",
                )
            })
    }
}

/// Convert one table length into the compact 32-bit dense ID domain.
///
/// WHAT: rejects a table that cannot be addressed by a compact ID with a structured compiler
///       error instead of truncating or wrapping.
/// WHY: dense IDs are the only identity in the body-owned construction tables; a wrapped ID
///      would alias an existing row, so an exhausted table is an internal resource failure.
fn checked_dense_id(len: usize, table: &'static str) -> Result<u32, InfrastructureFailure> {
    u32::try_from(len).map_err(|_| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!("numeric construction {table} table exhausted its compact 32-bit ID capacity"),
        )
    })
}

/// True when an ordered fragment still contains construction-only numeric items.
///
/// WHAT: group markers are structural and never pending, so a group that holds only completed
///       operands is not retained on its own account.
pub(crate) fn items_contain_pending(items: &[ExpressionRpnItem]) -> bool {
    items.iter().any(|item| {
        matches!(
            item,
            ExpressionRpnItem::PendingNumericLiteral { .. }
                | ExpressionRpnItem::PendingNumericBinding { .. }
                | ExpressionRpnItem::PendingNumericCast { .. }
                | ExpressionRpnItem::PendingNumericCall { .. }
                | ExpressionRpnItem::PendingNumericExpression { .. }
        )
    })
}

/// True when an ordered fragment contains items the evaluator cannot resolve itself.
///
/// WHAT: pending numeric literals resolve during ordinary evaluation; a binding reference, retained
///       cast or retained call needs body-root completion before the expression can be evaluated.
/// WHY: only the unresolvable numeric items force a position to defer. Group markers are structural,
///      so one flat scan reaches every item inside a group at its own operand position. A standalone
///      Never call is not a numeric deferral: the evaluator owns its value-position rejection, so
///      deferring it would hide the placement diagnostic behind numeric completion.
pub(crate) fn items_contain_unresolvable_numeric(items: &[ExpressionRpnItem]) -> bool {
    items.iter().any(|item| match item {
        ExpressionRpnItem::PendingNumericBinding { .. }
        | ExpressionRpnItem::PendingNumericCast { .. }
        | ExpressionRpnItem::PendingNumericCall { .. }
        | ExpressionRpnItem::PendingNumericExpression { .. } => true,
        ExpressionRpnItem::NeverCall(_)
        | ExpressionRpnItem::PendingNumericLiteral { .. }
        | ExpressionRpnItem::GroupOpen { .. }
        | ExpressionRpnItem::GroupClose { .. }
        | ExpressionRpnItem::Operand(_)
        | ExpressionRpnItem::Operator { .. }
        | ExpressionRpnItem::ResolvedOperator(_) => false,
    })
}

/// Build the diagnostic for a receiver whose completed numeric value disagrees.
///
/// WHAT: primary label at the receiving site, secondary label at the retained recipe.
/// WHY: the authored receiver and the forward-only operand facts are both useful, and the
///      report must be deterministic regardless of traversal order.
pub(crate) fn numeric_receiver_conflict(
    expected: TypeId,
    found: TypeId,
    receiver_span: Option<SourceSpan>,
    recipe_span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let diagnostic = type_mismatch(expected, found, TypeMismatchContext::General, receiver_span);
    match recipe_span {
        Some(recipe_span) => diagnostic.with_label(Some(recipe_span), None),
        None => diagnostic,
    }
}

/// Build the deterministic conflict diagnostic for two exact receivers.
pub(crate) fn conflicting_receiver_diagnostic(
    first: ReceiverWitness,
    second: ReceiverWitness,
) -> DiagnosticDraft {
    let diagnostic = type_mismatch(
        first.type_id,
        second.type_id,
        TypeMismatchContext::General,
        second.span,
    );
    match first.span {
        Some(first_span) => diagnostic.with_label(Some(first_span), None),
        None => diagnostic,
    }
}

/// Validate that a resolved class type can receive the class's authored family.
///
/// WHAT: rejects a receiver that cannot receive a raw recipe's authored family before any
///       literal is materialised at the wrong destination. A whole-number bound origin accepts
///       only integer destinations; a decimal/exponent bound origin accepts only binary floats.
/// WHY: the receivers that reach a raw recipe are constraints on an *established* binding origin
///      (a later direct use, or a mutation's concrete value). The immediate authored receiver of
///      an annotated raw initializer is not one of these: the declaration boundary materialises
///      its whole literal directly in F32/Byte/Dec through the evaluator's destination rules, so
///      whole-to-float/Dec/Byte stays legal exactly where the author wrote it. Family selection is
///      a receiving decision on the established origin, never an implicit conversion: a bound
///      whole origin stays integer and a bound decimal/exponent origin stays binary-float.
pub(crate) fn family_receives_recipe(
    family: Option<NumericFamily>,
    type_id: TypeId,
    environment: &crate::compiler_frontend::datatypes::environment::TypeEnvironment,
) -> bool {
    let Some(family) = family else {
        return true;
    };
    let Some(scalar) = environment.fixed_scalar(type_id) else {
        // A number-scale destination (Dec/Dec2) is neither a bound integer origin's destination
        // nor a bound binary-float origin's destination, so no family reaches it here.
        return false;
    };
    match family {
        // A bound whole-number origin retains the integer family; the later receiver may select
        // any signed or unsigned integer width, but never `Byte`.
        NumericFamily::Whole => matches!(
            scalar.class(),
            FixedScalarClass::SignedInteger | FixedScalarClass::UnsignedInteger
        ),
        // A decimal-family recipe materialises at a binary float, never at a bounded integer or a
        // number-scale destination.
        NumericFamily::Decimal => matches!(scalar.class(), FixedScalarClass::BinaryFloat),
    }
}

/// Result of one construction-table operation.
///
/// WHAT: reuses the expression parser's existing failure lane: an authored numeric conflict is a
///       `DiagnosticDraft` and a broken construction invariant is a typed `InfrastructureFailure`.
///      resumes, so no second error envelope exists.
pub(crate) type ConstructionResult<T> = Result<T, ExpressionParseError>;

/// Resolve a class from its exact witnesses or, if none, its provisional symbolic peer.
///
/// WHAT: a loop-item pinned class admits only exact integer receivers, recorded or refused.
///       Two differing exact receivers are a deterministic two-site conflict, regardless of the
///       order in which the uses were parsed.
/// WHY: the first use in source order is not the winner; every permitted use participates
///      before any default or forward computation consumes the binding. The loop-item check runs
///      here rather than at registration, so a receiver before or after the loop declaration
///      gets the same result.
pub(crate) fn merged_receiver_type(
    state: &mut NumericConstructionState,
    class: NumericClassId,
) -> ConstructionResult<Option<TypeId>> {
    let root = state.find_root(class).as_usize();
    class_receiver_type(&state.classes[root])
}

fn class_receiver_type(row: &ClassRow) -> ConstructionResult<Option<TypeId>> {
    if row.pin == NumericPin::LoopItem
        && let Some(offender) = row.loop_ineligible_receiver
    {
        increment_ast_counter(AstCounter::NumericReceiverWitnessesInspected);
        return Err(numeric_receiver_conflict(
            NumericFamily::Whole.default_type_id(),
            offender.type_id,
            offender.span,
            None,
        )
        .into());
    }
    let Some(first) = row.first_receiver else {
        return Ok(None);
    };
    increment_ast_counter(AstCounter::NumericReceiverWitnessesInspected);
    if let Some(witness) = row.differing_receiver {
        increment_ast_counter(AstCounter::NumericReceiverWitnessesInspected);
        return Err(conflicting_receiver_diagnostic(first, witness).into());
    }
    Ok(Some(first.type_id))
}

/// The class of one pending binding.
pub(crate) fn binding_class(
    state: &NumericConstructionState,
    binding: NumericBindingId,
) -> NumericClassId {
    state.binding(binding).class
}

/// One authored direct use of a pending numeric origin.
///
/// WHAT: the binding ID plus the authored span, mode and copy spelling of a fragment whose whole
///       syntax is that one reference (parentheses allowed).
/// WHY: a receiving boundary constrains an origin directly only when the authored use *is* that
///      origin. Inside a computation the boundary types literal leaves and the result, and must
///      not push a constraint back onto a named operand.
#[derive(Debug, Clone)]
pub(crate) struct DirectPendingReference {
    pub(crate) binding: NumericBindingId,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) is_copy: bool,
}

/// Read the single direct pending binding reference of a fragment, through any enclosing groups.
pub(crate) fn single_direct_pending_reference(
    items: &[ExpressionRpnItem],
) -> Option<DirectPendingReference> {
    match single_operand(items)? {
        ExpressionRpnItem::PendingNumericBinding {
            binding,
            span,
            value_mode: _,
            is_copy,
        } => Some(DirectPendingReference {
            binding: *binding,
            span: *span,
            is_copy: *is_copy,
        }),
        _ => None,
    }
}

/// A write takes the existing result type, not a type chosen for the encoding operation.
pub(crate) fn require_byte_write_width(
    expression: &DeferredNumericExpression,
    member: StringId,
    context: &ScopeContext,
    environment: &TypeEnvironment,
    expression_builder: &AstExpressionBuilder,
) -> ConstructionResult<()> {
    let write = ByteWriteWidth {
        member,
        span: expression.span,
    };
    let mut origins = Vec::new();
    byte_write_fragment_origins(
        &expression.items,
        expression.suffix,
        context,
        environment,
        expression_builder,
        &mut origins,
    )?;
    if origins.is_empty()
        && matches!(expression.suffix, DeferredExpressionSuffix::None)
        && expression.items.iter().all(item_is_literal_recipe_shape)
        && items_contain_pending(&expression.items)
        && !raw_fragment_result_is_independently_fixed(
            &expression.items,
            NumericFamily::of_items(&expression.items),
        )
    {
        // An inline literal recipe has no other use that could supply its width.
        return Err(write.missing_width());
    }
    if !origins.is_empty() {
        context
            .numeric_state_mut()
            .byte_width_origins
            .extend(origins.into_iter().map(|origin| (origin, write)));
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) enum ByteWidthPreflight {
    Binding(NumericBindingId),
    Producer(ForwardProducerId),
}

/// A shared generic slot needs ONE independent result. A computation needs ALL of
/// its width-determining inputs. Propagate readiness over the reachable classes
/// before materialising anything: an earlier fallback-only sibling must neither
/// reject a later witness nor get a chance to default before that witness.
pub(crate) fn prepare_byte_write_widths(
    context: &ScopeContext,
    environment: &TypeEnvironment,
    expression_builder: &AstExpressionBuilder,
) -> ConstructionResult<Vec<ByteWidthPreflight>> {
    let mut origins = std::mem::take(&mut context.numeric_state_mut().byte_width_origins);
    if origins.is_empty() {
        return Ok(Vec::new());
    }
    let state = context.numeric_state();
    let mut pending = Vec::new();
    for (class, _) in &mut origins {
        *class = state.class_root(*class);
        if class_receiver_type(&state.classes[class.as_usize()])?.is_none() {
            pending.push(*class);
        }
    }
    if pending.is_empty() {
        return Ok(Vec::new());
    }

    // Raw bindings are consumers, not witnesses. Aliases already share their source root.
    let mut bindings = FxHashMap::<NumericClassId, Vec<NumericBindingId>>::default();
    for (index, row) in state.bindings.iter().enumerate() {
        let natural = match &row.recipe {
            Some(
                NumericRecipe::Directed { shape: None, .. } | NumericRecipe::RangeCounter { .. },
            ) => true,
            Some(NumericRecipe::Raw { items, family }) => {
                raw_fragment_result_is_independently_fixed(items, *family)
            }
            Some(NumericRecipe::MultiBindSlot { producers, .. }) => producers
                .iter()
                .any(|p| matches!(p.kind, PendingMultiBindProducerKind::Forward)),
            _ => false,
        };
        if natural && !row.policy.pending_catch {
            bindings
                .entry(state.class_root(row.class))
                .or_default()
                .push(NumericBindingId::from_dense_index(index)?);
        }
    }

    struct Candidate {
        root: NumericClassId,
        source: ByteWidthPreflight,
        remaining: usize,
    }
    let mut candidates = Vec::new();
    let mut waiting = FxHashMap::<NumericClassId, Vec<usize>>::default();
    let mut ready = Vec::new();
    let mut visited = FxHashSet::default();
    let mut inputs = Vec::new();
    let mut producers = Vec::new();
    while let Some(root) = pending.pop() {
        if !visited.insert(root) {
            continue;
        }
        producers.extend(
            state.classes[root.as_usize()]
                .forward_producers
                .iter()
                .map(|id| id.0),
        );
        producers.sort_unstable();
        let named = bindings
            .get(&root)
            .into_iter()
            .flatten()
            .copied()
            .map(ByteWidthPreflight::Binding);
        let inline = producers
            .drain(..)
            .map(|index| ByteWidthPreflight::Producer(ForwardProducerId(index)));
        for source in named.chain(inline) {
            let mut collect = |items: &[ExpressionRpnItem], suffix| {
                byte_write_fragment_origins(
                    items,
                    suffix,
                    context,
                    environment,
                    expression_builder,
                    &mut inputs,
                )
            };
            match source {
                ByteWidthPreflight::Producer(id) => {
                    let Some(fragment) = state.pending_forward_producer_fragment(id) else {
                        continue;
                    };
                    collect(&fragment.items, fragment.suffix)?;
                }
                ByteWidthPreflight::Binding(id) => match &state.binding(id).recipe {
                    Some(NumericRecipe::Directed { items, .. }) => {
                        collect(items, DeferredExpressionSuffix::None)?
                    }
                    Some(NumericRecipe::RangeCounter { range }) => {
                        // Only the bounds select the promoted counter type, not the step.
                        for bound in range.start.iter().chain(std::iter::once(&range.end)) {
                            if let StatementExpression::Retained(fragment) = bound {
                                collect(&fragment.items, fragment.suffix)?;
                            }
                        }
                    }
                    Some(NumericRecipe::MultiBindSlot { producers, .. }) => {
                        use crate::compiler_frontend::ast::statements::value_production::ThenValueSlot;
                        for producer in producers {
                            if matches!(producer.kind, PendingMultiBindProducerKind::Forward)
                                && let Some(ThenValueSlot::Pending(StatementExpression::Retained(
                                    fragment,
                                ))) = state
                                    .continuation_then_values(producer.continuation)
                                    .and_then(|values| values.values.get(producer.value_index))
                            {
                                collect(&fragment.items, fragment.suffix)?;
                            }
                        }
                    }
                    _ => {}
                },
            }
            let mut remaining = 0;
            for input in inputs.drain(..) {
                let input = state.class_root(input);
                if class_receiver_type(&state.classes[input.as_usize()])?.is_none() {
                    pending.push(input);
                    waiting.entry(input).or_default().push(candidates.len());
                    remaining += 1;
                }
            }
            if remaining == 0 {
                ready.push(candidates.len());
            }
            candidates.push(Candidate {
                root,
                source,
                remaining,
            });
        }
    }

    // Select the first independent provider per root. Other producers still
    // complete at their normal sites and must match the selected type.
    let mut ordered = Vec::new();
    let mut next = 0;
    while let Some(&index) = ready.get(next) {
        next += 1;
        let provider = &candidates[index];
        if !visited.remove(&provider.root) {
            continue;
        }
        ordered.push(provider.source);
        if let Some(consumers) = waiting.remove(&provider.root) {
            for consumer in consumers {
                candidates[consumer].remaining -= 1;
                if candidates[consumer].remaining == 0 {
                    ready.push(consumer);
                }
            }
        }
    }
    for (root, write) in origins {
        if visited.contains(&root) {
            return Err(write.missing_width());
        }
    }
    Ok(ordered)
}

fn byte_write_fragment_origins(
    mut items: &[ExpressionRpnItem],
    mut suffix: DeferredExpressionSuffix,
    context: &ScopeContext,
    environment: &TypeEnvironment,
    expression_builder: &AstExpressionBuilder,
    origins: &mut Vec<NumericClassId>,
) -> ConstructionResult<()> {
    // Recovery doesn't choose a width. A protected literal already owns a
    // shape, but retained arithmetic still needs its ordinary input walk.
    while let Some(ExpressionRpnItem::PendingNumericExpression { expression, .. }) =
        single_operand(items)
        && let DeferredExpression::CatchHandler(handler) = expression.as_ref()
        && handler.protected_shape.is_none()
        && let StatementExpression::Retained(protected) = &handler.handled
    {
        items = &protected.items;
        suffix = protected.suffix;
    }
    let state = context.numeric_state();
    let operand_origin = |item| {
        byte_write_operand_origin(
            item,
            suffix,
            context,
            environment,
            expression_builder,
            &state,
        )
    };
    if let Some(item) = single_operand(items) {
        origins.extend(operand_origin(item));
        return Ok(());
    }

    // A comparison or logical result fixes Bool without using its operand widths.
    if raw_fragment_result_is_independently_fixed(items, NumericFamily::Decimal) {
        return Ok(());
    }
    if !raw_fragment_result_is_independently_fixed(items, NumericFamily::Whole) {
        origins.extend(items.iter().filter_map(operand_origin));
        return Ok(());
    }

    struct WidthOperand {
        first_origin: usize,
        whole: bool,
    }

    let mut operands = Vec::<WidthOperand>::new();
    for item in order_retained_expression_items(items)? {
        if let ExpressionRpnItem::Operator { operator, .. } = item {
            let Some(start) = operands.len().checked_sub(operator.required_values()) else {
                // Ordinary expression typing diagnoses the malformed operator.
                continue;
            };
            let inputs = &operands[start..];
            let first_origin = inputs[0].first_origin;
            let domain = if inputs.iter().all(|operand| operand.whole) {
                whole_operation_domain(operator)
            } else {
                None
            };
            if domain.is_some_and(NumericScalar::is_binary_float) {
                // This division's result width ignores its input widths. Width evidence
                // from other subexpressions, including outer arithmetic, still matters.
                origins.truncate(first_origin);
            }
            operands.truncate(start);
            operands.push(WidthOperand {
                first_origin,
                whole: domain.is_some_and(NumericScalar::is_integer),
            });
        } else {
            let first_origin = origins.len();
            origins.extend(operand_origin(item));
            operands.push(WidthOperand {
                first_origin,
                whole: byte_write_operand_is_whole(
                    item,
                    context,
                    &state,
                    environment,
                    expression_builder,
                )?,
            });
        }
    }
    Ok(())
}

// Every valid fixed-integer pair agrees on whether an operator preserves the
// integer domain. The exemplar never supplies an origin's width or default.
fn whole_operation_domain(operator: &Operator) -> Option<NumericScalar> {
    const WHOLE: NumericScalar = NumericScalar::Fixed(FixedScalar::I8);
    let operator = operator.numeric_operator()?;
    if operator.is_unary() {
        negation_domain(WHOLE)
    } else {
        binary_operation_domain(operator, WHOLE, WHOLE)
    }
}

/// A named integer expression and its inline spelling provide the same domain
/// evidence. Walk each contributing binding once, without resolving its width.
fn byte_write_operand_is_whole(
    item: &ExpressionRpnItem,
    context: &ScopeContext,
    state: &NumericConstructionState,
    environment: &TypeEnvironment,
    expression_builder: &AstExpressionBuilder,
) -> ConstructionResult<bool> {
    let whole_type = |type_id| {
        environment.fixed_scalar(type_id).is_some_and(|scalar| {
            matches!(
                scalar.class(),
                FixedScalarClass::SignedInteger | FixedScalarClass::UnsignedInteger
            )
        })
    };
    let check = |item: &ExpressionRpnItem,
                 pending: &mut Vec<NumericBindingId>|
     -> ConstructionResult<bool> {
        Ok(match item {
            ExpressionRpnItem::PendingNumericLiteral { token, .. } => {
                token.kind == NumericLiteralKind::WholeNumber
            }
            ExpressionRpnItem::PendingNumericBinding { binding, .. } => {
                pending.push(*binding);
                true
            }
            ExpressionRpnItem::GroupOpen { .. } | ExpressionRpnItem::GroupClose { .. } => true,
            ExpressionRpnItem::Operator { operator, .. } => {
                whole_operation_domain(operator).is_some_and(NumericScalar::is_integer)
            }
            ExpressionRpnItem::Operand(id) => {
                matches!(expression_builder.view(*id)?.success_types(), [type_id] if whole_type(*type_id))
            }
            _ => {
                // As for width origins, inspect the protected success even
                // when the enclosing expression handles the error.
                match retained_operand_result(item, context, environment, true, expression_builder)
                {
                    Some(RetainedOperandResult::Type(type_id)) => whole_type(type_id),
                    Some(RetainedOperandResult::Shape(shape)) => match state.shape(shape) {
                        KnownShape::Concrete { type_id, .. } => whole_type(type_id),
                        KnownShape::Numeric(class) => {
                            // A generic result can forward a bound integer origin
                            // without fixing its width. An unpinned literal cannot.
                            let root = &state.classes[state.class_root(class).as_usize()];
                            match root.first_receiver {
                                Some(receiver) => whole_type(receiver.type_id),
                                None => root.pinned_family() == Some(NumericFamily::Whole),
                            }
                        }
                        _ => false,
                    },
                    None => false,
                }
            }
        })
    };
    let mut pending = Vec::new();
    if !check(item, &mut pending)? {
        return Ok(false);
    }
    let mut visited = FxHashSet::default();
    while let Some(binding) = pending.pop() {
        if !visited.insert(binding) {
            continue;
        }
        let row = state.binding(binding);
        let class = &state.classes[state.class_root(row.class).as_usize()];
        if let Some(id) = binding_annotation_type(state, binding)
            .or(class.first_receiver.map(|receiver| receiver.type_id))
        {
            if !whole_type(id) {
                return Ok(false);
            }
            continue;
        }
        match &row.recipe {
            Some(NumericRecipe::Alias { source, .. }) => pending.push(*source),
            Some(NumericRecipe::Directed { items, .. } | NumericRecipe::Raw { items, .. }) => {
                for item in items {
                    if !check(item, &mut pending)? {
                        return Ok(false);
                    }
                }
            }
            _ if class.family == Some(NumericFamily::Whole) => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

fn byte_write_operand_origin(
    item: &ExpressionRpnItem,
    suffix: DeferredExpressionSuffix,
    context: &ScopeContext,
    environment: &TypeEnvironment,
    expression_builder: &AstExpressionBuilder,
    state: &NumericConstructionState,
) -> Option<NumericClassId> {
    let optional_propagation = matches!(suffix, DeferredExpressionSuffix::OptionalPropagate { .. });
    if let ExpressionRpnItem::PendingNumericBinding { binding, .. } = item {
        return match binding_reference_shape(state, *binding) {
            Some(shape) => byte_write_shape_class(state, shape, optional_propagation),
            None if matches!(suffix, DeferredExpressionSuffix::None) => {
                Some(binding_class(state, *binding))
            }
            None => None,
        };
    }
    if item_is_literal_recipe_shape(item) {
        return None;
    }
    let shape =
        retained_known_shape(std::slice::from_ref(item)).or_else(
            || match retained_operand_result(
                item,
                context,
                environment,
                // Inspect the success type even when an enclosing catch
                // handles this operand. Error discharge is checked separately.
                true,
                expression_builder,
            )? {
                RetainedOperandResult::Shape(shape) => Some(shape),
                RetainedOperandResult::Type(_) => None,
            },
        )?;
    byte_write_shape_class(state, shape, optional_propagation)
}

fn byte_write_shape_class(
    state: &NumericConstructionState,
    shape: KnownShapeId,
    optional_propagation: bool,
) -> Option<NumericClassId> {
    let shape = if optional_propagation {
        let KnownShape::Optional { inner } = state.shape(shape) else {
            return None;
        };
        inner
    } else {
        shape
    };
    match state.shape(shape) {
        KnownShape::Numeric(class) => Some(class),
        _ => None,
    }
}

/// Register the exact receiving witness of a direct pending origin reference.
///
/// WHAT: a binding with a known collection or map shape constrains its eligible numeric leaves
///       through that shape; a scalar binding adds the receiver to its own origin class.
/// WHY: a direct use is a receiving constraint; a mention inside a computation is not.
///
/// An annotated binding is already exact, so its direct use adds no witness.
/// A reference to a forward origin, directly or through an alias, adds no witness, because a later
/// consumer resolves only literal-only initializers. Eligibility follows the referenced recipe, not
/// the merged class, so a raw origin joined to a forward class keeps its exact receiver.
pub(crate) fn register_direct_reference_witness(
    state: &mut NumericConstructionState,
    environment: &TypeEnvironment,
    reference: &DirectPendingReference,
    type_id: TypeId,
) {
    if direct_reference_eligible(state, reference.binding) {
        register_binding_witness(
            state,
            environment,
            reference.binding,
            type_id,
            reference.span,
        );
    }
}

/// Apply the same direct-reference policy when its field receiver arrives after intake.
pub(crate) fn register_ordered_direct_reference_witness(
    state: &mut NumericConstructionState,
    environment: &TypeEnvironment,
    reference: &DirectPendingReference,
    type_id: TypeId,
    authored_order: u64,
) {
    if direct_reference_eligible(state, reference.binding) {
        register_ordered_binding_witness(
            state,
            environment,
            reference.binding,
            type_id,
            reference.span,
            authored_order,
        );
    }
}

/// An annotation fixes the binding; a forward result is determined by its recipe.
fn direct_reference_eligible(state: &NumericConstructionState, binding: NumericBindingId) -> bool {
    let origin = state.binding_origin_queries(binding);
    origin.annotation.is_none() && !origin.is_forward
}

/// Register one exact receiving witness for a pending binding.
///
/// WHAT: a binding with a known shape projects the receiver through that shape, so each numeric
///       leaf receives its own exact witness. Any other binding receives the witness on its class,
///       and only when the receiver is an exact scalar numeric type.
/// WHY: the receiver is the binding's single static type source, so both paths must agree. A scalar
///      class never receives a non-numeric type, so a collection or option receiver cannot widen it.
pub(crate) fn register_binding_witness(
    state: &mut NumericConstructionState,
    environment: &TypeEnvironment,
    binding: NumericBindingId,
    type_id: TypeId,
    span: Option<SourceSpan>,
) {
    let order = state.take_authored_order();
    register_ordered_binding_witness(state, environment, binding, type_id, span, order);
}

/// Preserve the original use site when a receiver reaches the binding after parsing.
fn register_ordered_binding_witness(
    state: &mut NumericConstructionState,
    environment: &TypeEnvironment,
    binding: NumericBindingId,
    type_id: TypeId,
    span: Option<SourceSpan>,
    order: u64,
) {
    if let Some(shape) = binding_known_shape(state, binding) {
        register_ordered_shape_witness(state, environment, shape, type_id, span, order);
    } else if let Some(scalar) = numeric_witness_type(type_id, environment) {
        let class = binding_class(state, binding);
        state.add_ordered_receiver_witness(class, scalar, span, order, environment);
    }
}

/// Join a pending binding with the generic result shape of a call it is linked to.
///
/// WHAT: a binding with a known shape joins that shape with the slot. A numeric-only binding joins
///       its class with the slot's numeric class unless the shape join rule refuses the pair, in
///       which case it stays separate. A concrete slot type registers as an exact witness on a
///       shapeless binding and never joins a class, so a projected source cannot pull the binding
///       back through its origin. Non-numeric concrete types are skipped by the witness helper, so
///       ordinary slot validation reports them.
/// WHY: the slot's numeric origins must reach an existing pending binding before the call
///      completes, without the slot supplying a type it does not yet have. Multi-bind targets and
///      catch `then` values that name a binding share this one link.
pub(crate) fn union_pending_binding_with_generic_slot(
    state: &mut NumericConstructionState,
    environment: &TypeEnvironment,
    binding: NumericBindingId,
    slot_shape: KnownShapeId,
) {
    if let Some(target_shape) = binding_reference_shape(state, binding) {
        union_shape_classes(state, environment, target_shape, slot_shape);
        return;
    }
    match state.shape(slot_shape) {
        KnownShape::Numeric(slot_class) => {
            let target_class = binding_class(state, binding);
            if !state.numeric_classes_join_refused(target_class, slot_class) {
                state.union_classes(target_class, slot_class);
            }
        }
        KnownShape::Concrete { type_id, span } => {
            let order = state.shape_authored_order(slot_shape);
            register_ordered_binding_witness(state, environment, binding, type_id, span, order);
        }
        _ => {}
    }
}

/// Join a catch-protected binding's class with the class of its protected literal.
///
/// WHAT: a binding declared from a retained catch fragment joins the class of that fragment's
///       protected literal, unless the shape join rule refuses the pair. Any other declaration
///       shape is left alone.
/// WHY: the protected literal and the binding it initialises are one value, so every later receiver
///      of the binding must reach the literal before its default applies.
pub(crate) fn join_protected_catch_class(
    state: &mut NumericConstructionState,
    class: NumericClassId,
    items: &[ExpressionRpnItem],
) {
    let Some(ExpressionRpnItem::PendingNumericExpression { expression, .. }) =
        single_operand(items)
    else {
        return;
    };
    let DeferredExpression::CatchHandler(payload) = expression.as_ref() else {
        return;
    };
    let Some(protected_shape) = payload.protected_shape else {
        return;
    };
    let KnownShape::Numeric(protected_class) = state.shape(protected_shape) else {
        return;
    };
    if !state.numeric_classes_join_refused(class, protected_class) {
        state.union_classes(class, protected_class);
    }
}

/// Register one declaration annotation on a pending binding.
///
/// WHAT: an exact concrete numeric witness constrains the binding's class. The annotation also
///       records the type exposed by reference reads. A numeric parameter remains an exact
///       receiving boundary for its own initializer, even though it supplies no concrete witness.
/// WHY: reads must neither pin nor widen the recipe's origin. Shape-bearing bindings project
///      their own optional layer; shapeless bindings take a witness from the payload.
pub(crate) fn register_binding_annotation(
    state: &mut NumericConstructionState,
    environment: &TypeEnvironment,
    binding: NumericBindingId,
    type_id: TypeId,
    span: Option<SourceSpan>,
) -> ConstructionResult<()> {
    let witness_type = annotation_witness_type(state, environment, binding, type_id);
    register_binding_witness(state, environment, binding, witness_type, span);
    let payload = environment.option_inner_type(type_id).unwrap_or(type_id);
    if environment.contains_generic_parameter(type_id)
        && environment.numeric_parameter_family(payload).is_none()
    {
        return Ok(());
    }
    let annotation = state.intern_shape(KnownShape::Concrete { type_id, span })?;
    state.bindings[binding.as_usize()].origin.annotation = Some(annotation);
    Ok(())
}

/// Record the partly solved reference view of a pending declaration.
///
/// WHAT: stores the projected shape that reads see in place of the binding's open recipe shape.
///       The declaration installs this view at birth, before later aliases can name it.
/// WHY: the view is a read boundary only, never an authored annotation, so witnesses keep reaching
///      the recipe shape and the unsolved leaves still complete against their own origin.
pub(crate) fn register_pending_reference_view(
    state: &mut NumericConstructionState,
    binding: NumericBindingId,
    view: KnownShapeId,
) {
    state.bindings[binding.as_usize()].origin.reference_view = Some(view);
}

/// The known shape node a pending binding's value has, when one is recorded.
///
/// WHAT: a directed literal recipe records its shape at birth; an alias inherits its source's
///       value shape; a loop item records its element node; a multi-bind slot records the shape
///       merged from its producers. Scalar and other recipes have no shape.
/// WHY: completion, cyclic demand and recipe witnesses need the original value shape, which a
///      resolved row keeps after its recipe moves out. Reference reads use
///      `binding_reference_shape` instead so exact annotations remain a type boundary.
pub(crate) fn binding_known_shape(
    state: &NumericConstructionState,
    binding: NumericBindingId,
) -> Option<KnownShapeId> {
    state.binding_origin_queries(binding).known_shape
}

/// The exact annotation a pending binding's reference reads carry, when one is recorded.
///
/// WHAT: a recorded declaration annotation is installed at birth; an alias inherits that boundary
///       unless its own declaration records another annotation.
/// WHY: an annotated value is exact, so reads through its name must see the annotated type, not the
///      open origin shape its recipe still completes against.
fn binding_annotation(
    state: &NumericConstructionState,
    binding: NumericBindingId,
) -> Option<KnownShapeId> {
    state.binding_origin_queries(binding).annotation
}

/// The exact annotated type a pending binding's completed value must have, when one is recorded.
///
/// WHAT: the binding's recorded annotation, including an inherited alias boundary.
/// WHY: completion coerces the initializer to the type that reads already present, and a cyclic
///      demand seeds the same storage type, so both agree on one annotated type.
pub(crate) fn binding_annotation_type(
    state: &NumericConstructionState,
    binding: NumericBindingId,
) -> Option<TypeId> {
    // Annotations are only ever recorded as concrete shapes, so any other shape has no type.
    let KnownShape::Concrete { type_id, .. } = state.shape(binding_annotation(state, binding)?)
    else {
        return None;
    };
    Some(type_id)
}

/// The numeric destination a directed initializer's raw leaves take from its own annotation.
///
/// WHY: an initializer's own annotation is its only immediate receiver. Its symbolic type can
///      materialise the raw leaves even though it cannot constrain a concrete inference class.
///      Later class witnesses only validate the completed value.
pub(crate) fn directed_annotation_destination(
    state: &NumericConstructionState,
    environment: &TypeEnvironment,
    binding: NumericBindingId,
) -> Option<TypeId> {
    let annotated = binding_annotation_type(state, binding)?;
    let destination = annotation_witness_type(state, environment, binding, annotated);
    numeric_witness_type(destination, environment).or_else(|| {
        environment
            .numeric_parameter_family(destination)
            .map(|_| destination)
    })
}

/// The type a declaration annotation contributes as a witness to its pending binding.
///
/// WHAT: a shape-bearing binding keeps the full annotation; a shapeless binding peels an optional
///       wrapper.
/// WHY: an optional wrapper is storage, so a scalar binding is typed by its payload. A shape
///      projects its own option layer, so it receives the full annotation.
fn annotation_witness_type(
    state: &NumericConstructionState,
    environment: &TypeEnvironment,
    binding: NumericBindingId,
    type_id: TypeId,
) -> TypeId {
    match binding_known_shape(state, binding) {
        Some(_) => type_id,
        None => environment.option_inner_type(type_id).unwrap_or(type_id),
    }
}

/// The shape a reference read of a pending binding sees: its annotation, else its partial view,
/// else its recipe shape.
///
/// WHAT: loop headers, receivers, and operand results read through this query.
/// WHY: an annotated binding presents its exact declared type, a partly solved one presents its
///      solved leaves, and completion and mutation witnesses keep the recipe shape from
///      `binding_known_shape`.
pub(crate) fn binding_reference_shape(
    state: &NumericConstructionState,
    binding: NumericBindingId,
) -> Option<KnownShapeId> {
    let origin = state.binding_origin_queries(binding);
    origin
        .annotation
        .or(origin.reference_view)
        .or(origin.known_shape)
}

/// The collection node of a pending binding, for a loop source or item declaration.
///
/// WHY: only a collection can be iterated; maps and scalars answer `None` so the caller keeps the
///      ordinary non-iterable diagnostic.
pub(crate) fn pending_collection_shape(
    state: &NumericConstructionState,
    binding: NumericBindingId,
) -> Option<KnownShapeId> {
    binding_reference_shape(state, binding).filter(|shape| is_collection_node(state, *shape))
}

fn is_collection_node(state: &NumericConstructionState, shape: KnownShapeId) -> bool {
    matches!(state.shape(shape), KnownShape::Collection { .. })
}

/// The known shape node an inline retained fragment's value has, when it is exactly one literal or
/// one retained generic call with one declared result.
///
/// WHAT: a retained collection or map literal, looking through any enclosing groups, answers its
///       node ID; a retained catch handler answers the protected shape its fragment recorded at
///       retention; a retained generic call answers the shape its declared result links to. Any
///       other fragment answers `None`.
/// WHY: looking through enclosing groups is the same projection the retained operand path uses;
///      no lookup or reparse is needed, and a generic result keeps its numeric link across a join.
pub(crate) fn retained_known_shape(items: &[ExpressionRpnItem]) -> Option<KnownShapeId> {
    match single_operand(items)? {
        ExpressionRpnItem::PendingNumericExpression { expression, .. } => {
            match expression.as_ref() {
                DeferredExpression::Collection(literal) => literal.shape,
                DeferredExpression::Map(literal) => Some(literal.shape),
                DeferredExpression::Template(template) => Some(template.shape),
                DeferredExpression::CatchHandler(payload) => payload.protected_shape,
                DeferredExpression::ValueBlock(_)
                | DeferredExpression::OperandContinuation(_)
                | DeferredExpression::WaitingFieldLiteral(_) => None,
            }
        }
        ExpressionRpnItem::PendingNumericCall { call, .. } => call.single_success_result_shape(),
        _ => None,
    }
}

/// The exact numeric witness a completed value contributes to a pending destination.
///
/// WHAT: returns the type only when it is one of the exact bounded numeric identities that can
///       receive or feed another numeric value. Non-numeric values keep their ordinary assignment
///       compatibility check instead of becoming a witness.
pub(crate) fn numeric_witness_type(
    type_id: TypeId,
    environment: &crate::compiler_frontend::datatypes::environment::TypeEnvironment,
) -> Option<TypeId> {
    if environment.fixed_scalar(type_id).is_some() || environment.number_scale(type_id).is_some() {
        Some(type_id)
    } else {
        None
    }
}

/// Classify one retained initializer fragment into its construction recipe.
///
/// WHAT: a fragment that is exactly one pending reference is an alias (copy/equality); a fragment
///       built only from literal tokens, groups and operators is a raw literal recipe; anything
///       else is a directed recipe over named operands and other completed values. A directed
///       recipe keeps the `directed_shape` its caller derived from the same fragment.
/// WHY: raw literal recipes may materialise at an exact receiver; directed recipes resolve
///      forward from their operands and only *validate* an exact receiver afterwards.
pub(crate) fn classify_recipe(
    items: Vec<ExpressionRpnItem>,
    directed_shape: Option<KnownShapeId>,
) -> NumericRecipe {
    if let Some(reference) = single_direct_pending_reference(&items) {
        return NumericRecipe::Alias {
            source: reference.binding,
            is_copy: reference.is_copy,
        };
    }
    if items.iter().all(item_is_literal_recipe_shape) {
        let family = NumericFamily::of_items(&items);
        return NumericRecipe::Raw { items, family };
    }
    NumericRecipe::Directed {
        items,
        shape: directed_shape,
    }
}

/// True when an item can materialise at a selected destination without a completed operand.
///
/// WHAT: group markers are neutral, so a group of literal leaves is a raw recipe,
///       like its bare leaves.
pub(crate) fn item_is_literal_recipe_shape(item: &ExpressionRpnItem) -> bool {
    match item {
        ExpressionRpnItem::PendingNumericLiteral { .. }
        | ExpressionRpnItem::Operator { .. }
        | ExpressionRpnItem::GroupOpen { .. }
        | ExpressionRpnItem::GroupClose { .. } => true,
        ExpressionRpnItem::Operand(_)
        | ExpressionRpnItem::ResolvedOperator(_)
        | ExpressionRpnItem::PendingNumericBinding { .. }
        | ExpressionRpnItem::PendingNumericCast { .. }
        | ExpressionRpnItem::PendingNumericCall { .. }
        | ExpressionRpnItem::PendingNumericExpression { .. } => false,
        ExpressionRpnItem::NeverCall(_) => false,
    }
}

/// Classify one retained `then` value without cloning or evaluating its RPN.
///
/// WHAT: links an exact pending binding, records an eligible raw-literal recipe, or keeps a
///       directed expression forward-only.
/// WHY: raw leaves may be selected by the multi-bind target, but a named operand establishes its
///      arithmetic result before the target can validate it; a receiver must not rewrite that
///      authored computation.
pub(crate) fn pending_multi_bind_producer_kind(
    items: &[ExpressionRpnItem],
) -> PendingMultiBindProducerKind {
    if let Some(reference) = single_direct_pending_reference(items) {
        return PendingMultiBindProducerKind::Binding(reference.binding);
    }
    let family = NumericFamily::of_items(items);
    if items.iter().all(item_is_literal_recipe_shape)
        && !raw_fragment_result_is_independently_fixed(items, family)
    {
        return PendingMultiBindProducerKind::Raw(family);
    }
    PendingMultiBindProducerKind::Forward
}

/// Whether one retained raw fragment's result domain is independent of its literal destination.
///
/// WHAT: true when the fragment's own operators fix its result independently of the receiving
///       type: a comparison resolves to the non-numeric `Bool` boundary, and an all-whole
///       fragment containing real division resolves through the integer default leaf domain to
///       an `F64` result (carried forward through any further whole arithmetic).
/// WHY: for such a fragment the receiving type constrains the completed result, never the literal
///      leaves: the leaves keep their authored default domain and the completed result is
///      validated against the receiver afterwards. A decimal or binary-float fragment stays
///      receiver-driven — `1.0 / 2.0` under an accepted decimal-family receiver materialises its
///      leaves and result at that receiver's domain — so only the whole-integer division and the
///      comparison boundary change the rule. Detection scans the flat retained items, where group
///      markers carry no operator, and classifies through the existing operator policy, never by
///      counting operators.
pub(crate) fn raw_fragment_result_is_independently_fixed(
    items: &[ExpressionRpnItem],
    family: NumericFamily,
) -> bool {
    let mut has_comparison = false;
    let mut has_division = false;
    for item in items {
        if let ExpressionRpnItem::Operator { operator, .. } = item {
            has_comparison |= matches!(
                operator,
                Operator::Equality
                    | Operator::NotEqual
                    | Operator::GreaterThan
                    | Operator::GreaterThanOrEqual
                    | Operator::LessThan
                    | Operator::LessThanOrEqual
                    | Operator::And
                    | Operator::Or
            );
            has_division |= matches!(operator, Operator::Divide);
        }
    }
    if has_comparison {
        return true;
    }
    matches!(family, NumericFamily::Whole) && has_division
}

/// Merge one alias binding into the class of the binding it copies.
///
/// WHAT: a copy shares the source's numeric constraint set, so every receiver registered for
///       either name participates in one selection.
/// WHY: copies connect the same numeric unknown rather than creating a second origin.
pub(crate) fn union_alias_classes(
    state: &mut NumericConstructionState,
    alias: NumericBindingId,
    source: NumericBindingId,
) {
    let alias_class = state.binding(alias).class;
    let source_class = state.binding(source).class;
    state.union_classes(alias_class, source_class);
}

/// Select a raw recipe's literal destination from its exact receivers or its family default.
///
/// WHAT: returns the numeric receiver that types the recipe's raw leaves, or `None` when the
///       family default or the evaluator's own destination rules must choose. A receiver that
///       cannot receive the established origin's family is a deterministic receiving conflict;
///       a non-numeric receiver does not type the leaves and is validated against the completed
///       result by `accept_forward_binding_result`.
/// WHY: receiving context precedes the language default, and the default is a language policy,
///      never a value-based width guess. The recipe itself is already owned by completion, so
///      only its family and first authored span cross this boundary.
pub(crate) fn resolve_raw_binding(
    state: &mut NumericConstructionState,
    binding: NumericBindingId,
    family: NumericFamily,
    recipe_span: Option<SourceSpan>,
    environment: &crate::compiler_frontend::datatypes::environment::TypeEnvironment,
    fixed_result: bool,
) -> ConstructionResult<Option<TypeId>> {
    let class = binding_class(state, binding);
    // The fragment's own operator fixes the result domain (comparison -> Bool, real division ->
    // F64): the receiver constrains that completed result, never the literal leaves, so the
    // leaf-family acceptance check does not run and the leaves keep their authored family default.
    // The receiver is validated against the computed result by `accept_forward_binding_result`.
    if fixed_result {
        return merged_receiver_type(state, class).map(|_| None);
    }
    let Some(type_id) = merged_receiver_type(state, class)? else {
        return Ok(None);
    };
    // A non-numeric receiver (for example an explicit `Bool` annotation on a comparison) must
    // never become the literal destination of the numeric leaves and must never be reported as a
    // family rejection: the completed result decides, one step later.
    if numeric_witness_type(type_id, environment).is_none() {
        return Ok(None);
    }
    if !family_receives_recipe(Some(family), type_id, environment) {
        let receiver_span = state
            .first_receiver_witness(class)
            .and_then(|witness| witness.span);
        return Err(numeric_receiver_conflict(
            type_id,
            family.default_type_id(),
            receiver_span,
            recipe_span,
        )
        .into());
    }
    Ok(Some(type_id))
}

/// Validate a forward-computed binding result against its registered receivers.
///
/// WHAT: a directed recipe's result is computed from its resolved operands; an exact receiver
///       that disagrees is a two-site conflict. The computed type itself lives in the completion
///       session, so this check owns no table write.
/// WHY: named operands stay forward-only, so a result-side receiver can validate the completed
///      operation but can never retype its operands.
pub(crate) fn accept_forward_binding_result(
    state: &mut NumericConstructionState,
    binding: NumericBindingId,
    computed: TypeId,
    recipe_span: Option<SourceSpan>,
) -> ConstructionResult<()> {
    let class = binding_class(state, binding);
    if let Some(witness_type) = merged_receiver_type(state, class)?
        && witness_type != computed
    {
        let receiver_span = state
            .first_receiver_witness(class)
            .and_then(|witness| witness.span);
        return Err(
            numeric_receiver_conflict(witness_type, computed, receiver_span, recipe_span).into(),
        );
    }
    Ok(())
}
