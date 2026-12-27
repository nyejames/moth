//! Slot-layout owner for one template tree.
//!
//! A cycle-guarded walk over the structural root records unique schema targets
//! and every open placeholder occurrence, including child template references
//! under their effective receiving output.
//!
//! A child template with a runtime slot plan is an opaque boundary: the plan owns
//! every occurrence under it. Constant composition instead fixes the individual
//! placeholders it consumed: defaulted ones stay closed and fallback-less ones are
//! removed. Those fixed occurrences are skipped, while contribution-authored slots
//! inside the same tree stay open for the enclosing application.

use std::cell::RefCell;
use std::hash::Hash;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::store::ConstValueId;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::parse_expression_input::OrderedLiteralReceiver;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template::{SlotKey, SlotParameter};
use crate::compiler_frontend::ast::templates::template_renderability::validate_text_body_value;
use crate::compiler_frontend::ast::templates::tir::construction_output::{
    ConstructionOutput, MemberEvidence, reject_const_map,
};
use crate::compiler_frontend::ast::templates::tir::ids::{
    SlotOccurrenceId, TemplateIrId, TemplateIrNodeId,
};
use crate::compiler_frontend::ast::templates::tir::node::{TemplateIr, TemplateIrNodeKind};
use crate::compiler_frontend::ast::templates::tir::store::TemplateIrStore;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    templates, types_borrows_targets,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{CompilerStage, InvalidTemplateSlotReason};
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::folded_template::{SlotReceiverDefault, SlotReceiverValue};
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::type_coercion::contextual::should_wrap_in_option;
use crate::compiler_frontend::type_coercion::parse_context::{
    CastTargetContext, ExpectedType, cast_target_context_for_type_id, parse_expectation_for_type_id,
};

/// Unique slot targets addressable from one template tree.
#[derive(Debug, Clone)]
pub(crate) struct TirSlotSchema<T = ConstructionOutput> {
    pub(crate) has_default_slot: bool,
    pub(crate) named_slots: FxHashSet<StringId>,
    pub(crate) positional_slots: Vec<usize>,
    /// Whether the layout saw an unresolved `if from` guard in this template tree.
    ///
    /// WHAT: set by the same structural walk that records slot targets, including guards
    ///       nested in child templates, conditionals, loops and other guard bodies.
    /// WHY: runtime slot planning must fix guard presence before it copies the tree, but the
    ///      common application declares no guard and should not pay for a whole-tree guard
    ///      walk. The layout the planner already collected owns the fact, so deciding whether
    ///      the walk has work never needs a second scan.
    pub(crate) has_supplied_guards: bool,
    /// Lane loops whose lone predicate implied `Bool?`, with their keys.
    implied_predicates: Vec<(SlotKey, TemplateIrNodeId)>,
    keys: FxHashMap<SlotKey, TirSlotReceivingType<T>>,
    value_conflict: Option<SlotTypeConflict<T>>,
    guard_conflicts: FxHashMap<SlotKey, SlotTypeConflict<T>>,
    /// Guard ancestry for value-consuming occurrences, kept out of line so layouts
    /// without guarded consumers add at most one pointer to the schema.
    guarded_consumers: Option<Box<GuardedConsumers>>,
}

impl<T> Default for TirSlotSchema<T> {
    fn default() -> Self {
        Self {
            has_default_slot: false,
            named_slots: FxHashSet::default(),
            positional_slots: Vec::new(),
            has_supplied_guards: false,
            implied_predicates: Vec::new(),
            keys: FxHashMap::default(),
            value_conflict: None,
            guard_conflicts: FxHashMap::default(),
            guarded_consumers: None,
        }
    }
}

/// Value-consumer guard ancestry stored by a schema only when a guarded consumer exists.
#[derive(Debug, Clone, Default)]
struct GuardedConsumers {
    /// Nested guard paths share prefixes through parent indices.
    paths: Vec<GuardedPath>,
    /// Only consumers without an unconditional occurrence need a path check.
    by_key: FxHashMap<SlotKey, Vec<usize>>,
}

#[derive(Debug, Clone)]
struct GuardedPath {
    key: SlotKey,
    parent: Option<usize>,
}

impl GuardedConsumers {
    fn path_is_present(&self, path: usize, present: &impl Fn(SlotKey) -> bool) -> bool {
        let mut next = Some(path);
        while let Some(index) = next {
            let node = &self.paths[index];
            if !present(node.key) {
                return false;
            }
            next = node.parent;
        }
        true
    }

    /// Rebuilds one path's guard keys from outermost to innermost.
    fn path_keys(&self, path: usize) -> Vec<SlotKey> {
        let mut keys = Vec::new();
        let mut next = Some(path);
        while let Some(index) = next {
            let node = &self.paths[index];
            keys.push(node.key);
            next = node.parent;
        }
        keys.reverse();
        keys
    }

    /// Appends one full guard chain and returns its innermost path index.
    fn push_chain(&mut self, chain: &[SlotKey]) -> Option<usize> {
        let mut parent = None;
        for &key in chain {
            let index = self.paths.len();
            self.paths.push(GuardedPath { key, parent });
            parent = Some(index);
        }
        parent
    }

    fn replace_condition(&mut self, key: SlotKey, chains: &[Vec<SlotKey>]) {
        let indices = chains
            .iter()
            .filter_map(|chain| self.push_chain(chain))
            .collect();
        self.by_key.insert(key, indices);
    }
}

/// The source domain of an imported template site, as an index into [`TemplateSiteOwners`].
///
/// WHY: receiving types are `Copy` TIR facts, so they name their donor by index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TemplateSiteOwner(u32);

/// The donor domains of imported template sites in one module's TIR.
///
/// WHAT: one handle per distinct donor package, shared by every context on the module's store.
/// WHY: an imported wrapper's diagnostic label must resolve in its donor's source identity.
#[derive(Debug, Default)]
pub(crate) struct TemplateSiteOwners(RefCell<Vec<FrozenIdentityHandle>>);

impl TemplateSiteOwners {
    pub(crate) fn register(&self, handle: &FrozenIdentityHandle) -> TemplateSiteOwner {
        let mut owners = self.0.borrow_mut();
        let index = match owners
            .iter()
            .position(|owner| owner.domain() == handle.domain())
        {
            Some(index) => index,
            None => {
                owners.push(handle.clone());
                owners.len() - 1
            }
        };
        TemplateSiteOwner(index as u32)
    }

    pub(crate) fn handle(
        &self,
        TemplateSiteOwner(index): TemplateSiteOwner,
    ) -> FrozenIdentityHandle {
        self.0.borrow()[index as usize].clone()
    }

    /// Resolves a site's donor so a label can outlive this table's borrow.
    pub(crate) fn resolve(&self, site: TemplateSite) -> SiteLabel {
        SiteLabel {
            span: site.span,
            donor: site.owner.map(|owner| self.handle(owner)),
        }
    }
}

/// A declaration site in this module, or in the donor `owner` names.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TemplateSite {
    pub(crate) span: Option<SourceSpan>,
    pub(crate) owner: Option<TemplateSiteOwner>,
}

/// A resolved [`TemplateSite`], ready to label a diagnostic.
pub(crate) struct SiteLabel {
    span: Option<SourceSpan>,
    donor: Option<FrozenIdentityHandle>,
}

impl SiteLabel {
    pub(crate) fn local(span: Option<SourceSpan>) -> Self {
        Self { span, donor: None }
    }

    /// Marks a draft whose primary span is already this site as donor-owned when it has an owner.
    pub(crate) fn apply_primary(self, draft: DiagnosticDraft) -> DiagnosticDraft {
        match (self.donor, self.span) {
            (Some(donor), Some(_)) => draft.with_primary_frozen_identity_handle(donor),
            _ => draft,
        }
    }

    pub(crate) fn apply(
        self,
        draft: DiagnosticDraft,
        message: LabelDraftMessage<'_>,
    ) -> DiagnosticDraft {
        // A builder destination has no authored site to point at.
        let Some(span) = self.span else {
            return draft;
        };
        let Some(donor) = self.donor else {
            return draft.with_local_label_cover(Some(span).into(), message);
        };
        let label = draft.label_count();
        draft
            .with_label(Some(span), Some(message))
            .with_label_frozen_identity_handle(label, donor)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TirSlotReceivingType<T = ConstructionOutput> {
    pub(crate) output: T,
    pub(crate) span: Option<SourceSpan>,
    /// `None` when `span` belongs to this module.
    owner: Option<TemplateSiteOwner>,
    consumes_value: bool,
    /// Present when the key takes one typed value. `output` is then its lane.
    value: Option<SlotValueContract>,
}

/// What every read of one value key shares.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SlotValueContract {
    pub(crate) type_id: TypeId,
    /// See [`SlotParameter::body`].
    pub(crate) body: Option<ConstructionOutput>,
    /// See [`SlotParameter::implied_type`].
    implied_type: bool,
    /// The value an application without a supply uses. Absent makes a supply required.
    pub(crate) default: Option<SlotValueDefault>,
}

impl SlotValueContract {
    pub(crate) fn published(&self) -> SlotReceiverValue<TypeId> {
        SlotReceiverValue {
            type_id: self.type_id,
            body: self.body.map(ConstructionOutput::pattern_output),
            default: match self.default {
                None => SlotReceiverDefault::Required,
                Some(default) if default.implied => SlotReceiverDefault::Implied,
                Some(_) => SlotReceiverDefault::Authored,
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SlotValueDefault {
    /// `None` when the template selected away every read, so nothing can render it.
    pub(crate) value: Option<ConstValueId>,
    /// The `none` of an optional type, which any authored default replaces.
    pub(crate) implied: bool,
    site: TemplateSite,
}

impl TirSlotReceivingType<ConstructionOutput> {
    /// The type a complete supply must have.
    pub(super) fn value_type(self) -> TypeId {
        self.value
            .map_or(self.output.result_type(), |value| value.type_id)
    }

    pub(crate) fn argument_mismatch(
        self,
        key: &SlotKey,
        contributed: TypeId,
        text_spread_repair: bool,
        span: Option<SourceSpan>,
        owners: &TemplateSiteOwners,
    ) -> DiagnosticDraft {
        let draft = templates::invalid_template_slot_with_types(
            if text_spread_repair {
                InvalidTemplateSlotReason::TextCollectionArgumentMismatch
            } else {
                InvalidTemplateSlotReason::ArgumentTypeMismatch
            },
            key.name(),
            None,
            Some(self.value_type()),
            Some(contributed),
            span,
        );
        owners
            .resolve(TemplateSite {
                span: self.span,
                owner: self.owner,
            })
            .apply(draft, LabelDraftMessage::PreviousDeclaration)
    }
}

/// The selected receiving key and its store-or-splice (or text) contribution contract.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RoutedSlotArgument {
    pub(crate) key: SlotKey,
    receiving: TirSlotReceivingType<ConstructionOutput>,
    /// One complete argument rather than one child of an insert body.
    whole: bool,
}

impl RoutedSlotArgument {
    pub(crate) fn output(self) -> ConstructionOutput {
        match self.receiving.value {
            Some(SlotValueContract {
                body: Some(body), ..
            }) if !self.whole => body,
            _ => self.receiving.output,
        }
    }

    /// The construction one loop completes as this argument. A value slot owns its bound.
    /// Loose content only adds to its receiver, which counts what it keeps.
    pub(in crate::compiler_frontend::ast::templates) fn loop_output(
        self,
        environment: &mut TypeEnvironment,
    ) -> ConstructionOutput {
        if self.is_value() {
            self.output()
        } else {
            self.output().unbounded(environment)
        }
    }

    pub(crate) fn as_whole(self, whole: bool) -> Self {
        Self { whole, ..self }
    }

    /// Carry a whole collection through a root fold instead of replaying its contents.
    pub(super) fn capture_whole_collection(
        mut self,
        environment: &mut TypeEnvironment,
    ) -> Option<Self> {
        let element_type = self.exact_type()?;
        let output = self.output();
        if !self.whole || !output.constructs_collection() || output.result_type() != element_type {
            return None;
        }
        self.receiving.output = ConstructionOutput::Ordered {
            collection_type: environment.intern_collection(element_type, None),
            element_type,
        };
        Some(self)
    }

    pub(super) fn stores_whole_collection(self, environment: &TypeEnvironment) -> bool {
        self.whole
            && self.exact_type().is_some_and(|exact| {
                self.output().result_type() != exact
                    && environment.collection_shape(exact).is_some()
            })
    }

    /// The contract raw body text supplies. It builds an optional or fixed-size text value, as
    /// an insert body does.
    pub(super) fn for_raw_text(self) -> Self {
        let body = self.as_whole(false);
        if body.constructs_text_value() {
            body
        } else {
            self
        }
    }

    /// Whether a text body becomes this key's value in a step of its own. Plain `String`
    /// output is already the value.
    pub(super) fn constructs_text_value(self) -> bool {
        self.constructs_value()
            && self.output().is_text()
            && self.receiving.output != ConstructionOutput::Text
    }

    /// The type this argument must have by itself, when no per-child rule applies.
    pub(in crate::compiler_frontend::ast) fn exact_type(self) -> Option<TypeId> {
        let value = self.receiving.value?;
        (self.whole || value.body.is_none()).then_some(value.type_id)
    }

    /// Whether the key takes a value which no template body can build.
    pub(in crate::compiler_frontend::ast::templates) fn takes_one_expression(self) -> bool {
        self.receiving
            .value
            .is_some_and(|value| value.body.is_none())
    }

    /// Whether an insert body is refused because a map or record needs a whole argument.
    pub(in crate::compiler_frontend::ast::templates) fn body_needs_whole_argument(
        self,
        environment: &TypeEnvironment,
    ) -> bool {
        self.receiving.value.is_some_and(|value| {
            let inner = environment
                .option_inner_type(value.type_id)
                .unwrap_or(value.type_id);
            !self.whole
                && value.body.is_none()
                && (environment.is_map_type(inner)
                    || environment.fields_for(inner).is_some()
                        && environment.variants_for(inner).is_none_or(<[_]>::is_empty))
        })
    }

    /// Whether an aggregate built inside the lane is already the value. An optional value
    /// still needs its completed construction wrapped.
    pub(in crate::compiler_frontend::ast::templates) fn accepts_aggregate(self) -> bool {
        self.receiving
            .value
            .is_none_or(|value| value.body == Some(self.receiving.output))
    }

    /// Whether an insert body constructs this key's one value.
    pub(in crate::compiler_frontend::ast::templates) fn constructs_value(self) -> bool {
        !self.whole
            && self
                .receiving
                .value
                .is_some_and(|value| value.body.is_some())
    }

    /// The type an insert body's finished construction is wrapped into, for an optional value.
    pub(in crate::compiler_frontend::ast::templates) fn present_body_type(self) -> Option<TypeId> {
        let value = self.receiving.value.filter(|_| !self.whole)?;
        (value.body? != self.receiving.output).then_some(value.type_id)
    }

    /// Reports a supply that breaks the one-value contract, with the declaration labelled.
    pub(in crate::compiler_frontend::ast::templates) fn value_error(
        self,
        reason: InvalidTemplateSlotReason,
        span: Option<SourceSpan>,
        owners: &TemplateSiteOwners,
    ) -> DiagnosticDraft {
        owners.resolve(self.receiving.site()).apply(
            templates::invalid_template_slot(reason, self.key.name(), None, span),
            LabelDraftMessage::PreviousDeclaration,
        )
    }

    pub(in crate::compiler_frontend::ast::templates) fn is_required(self) -> bool {
        self.receiving
            .value
            .is_some_and(|value| value.default.is_none())
    }

    pub(in crate::compiler_frontend::ast::templates) fn is_value(self) -> bool {
        self.receiving.value.is_some()
    }

    pub(in crate::compiler_frontend::ast::templates) fn consumes_value(self) -> bool {
        self.receiving.consumes_value
    }

    pub(crate) fn literal_receiver(
        self,
        environment: &mut TypeEnvironment,
    ) -> Option<OrderedLiteralReceiver> {
        if self.exact_type().is_some() {
            return None;
        }
        self.output()
            .literal_receiver(matches!(self.key, SlotKey::Named(_)), environment)
    }

    /// Literal hint for an operand which supplies this argument or one of its body's children.
    pub(in crate::compiler_frontend::ast::templates) fn expected_type(
        self,
        environment: &TypeEnvironment,
    ) -> ExpectedType {
        match self.exact_type() {
            Some(exact) => parse_expectation_for_type_id(exact, environment),
            None => self.output().interpolation_expected_type(environment),
        }
    }

    /// The target an operand's `cast` takes. Only an exact value names one before routing.
    pub(in crate::compiler_frontend::ast::templates) fn cast_target(
        self,
        environment: &TypeEnvironment,
        strings: &StringTable,
        paths: &PathInternerFork,
    ) -> CastTargetContext {
        self.exact_type().map_or(CastTargetContext::None, |exact| {
            cast_target_context_for_type_id(exact, environment, strings, paths)
        })
    }

    /// Give a routed literal's entry mismatch the receiving declaration label
    /// without losing the exact operand span.
    pub(in crate::compiler_frontend::ast::templates) fn translate_literal_mismatch(
        routed: Option<Self>,
        error: ExpressionParseError,
        scope: &ScopeContext,
    ) -> ExpressionParseError {
        if let Some(argument) = routed.filter(|argument| matches!(argument.key, SlotKey::Named(_)))
            && let ExpressionParseError::Diagnostic(draft) = &error
            && let Some(found) = types_borrows_targets::draft_routed_slot_literal_mismatch(draft)
        {
            return argument
                .argument_mismatch(found, false, draft.primary_span(), scope)
                .into();
        }
        error
    }

    pub(in crate::compiler_frontend::ast::templates) fn argument_mismatch(
        self,
        contributed: TypeId,
        text_spread_repair: bool,
        span: Option<SourceSpan>,
        scope: &ScopeContext,
    ) -> DiagnosticDraft {
        self.receiving.argument_mismatch(
            &self.key,
            contributed,
            text_spread_repair,
            span,
            &scope.template_site_owners,
        )
    }

    /// The body-content counterpart of [`super::ConstructionOutput::present_payload`]. An
    /// argument with an exact type is one whole value, which never suppresses absence.
    pub(in crate::compiler_frontend::ast) fn present_payload(
        self,
        contributed: TypeId,
        environment: &TypeEnvironment,
    ) -> Option<TypeId> {
        match self.exact_type() {
            Some(_) => None,
            None => self.output().present_payload(contributed, environment),
        }
    }

    pub(crate) fn contribution_role(
        self,
        contributed: TypeId,
        environment: &TypeEnvironment,
        scope: &ScopeContext,
        span: Option<SourceSpan>,
    ) -> Result<Option<OrderedContributionRole>, TemplateError> {
        self.member_role(contributed, MemberEvidence::Value, environment, scope, span)
    }

    pub(in crate::compiler_frontend::ast::templates) fn member_role(
        self,
        contributed: TypeId,
        evidence: MemberEvidence,
        environment: &TypeEnvironment,
        scope: &ScopeContext,
        span: Option<SourceSpan>,
    ) -> Result<Option<OrderedContributionRole>, TemplateError> {
        let mut contributed = contributed;
        if let Some(exact) = self.exact_type() {
            if contributed != exact && !should_wrap_in_option(contributed, exact, environment) {
                return Err(self
                    .argument_mismatch(contributed, false, span, scope)
                    .into());
            }
            let lane = self.output();
            if lane.is_ordered() {
                if evidence == MemberEvidence::Value {
                    reject_const_map(exact, environment, scope, span)?;
                }
                // The lane already says how it holds one value. A generic body must not
                // keep that role, because its type argument can change the lane.
                return Ok(Some(if lane.result_type() == exact {
                    OrderedContributionRole::SpliceElements
                } else {
                    OrderedContributionRole::StoreOne
                }));
            }
            contributed = exact;
        }
        if self.output().is_ordered() {
            if evidence == MemberEvidence::Value {
                reject_const_map(contributed, environment, scope, span)?;
            }
            return self
                .output()
                .contribution_role_with_mismatch(
                    contributed,
                    super::ContributionPosition::Body,
                    environment,
                    scope,
                    span,
                    |_| {
                        self.argument_mismatch(contributed, false, span, scope)
                            .into()
                    },
                )
                .map(Some);
        }
        validate_text_body_value(contributed, span, environment).map_err(|_| {
            let text_spread_repair = environment
                .collection_shape(contributed)
                .is_some_and(|shape| shape.element_type == environment.builtins().string);
            self.argument_mismatch(contributed, text_spread_repair, span, scope)
        })?;
        Ok(None)
    }
}

impl<T> TirSlotReceivingType<T> {
    pub(crate) fn new(output: T, site: TemplateSite, consumes_value: bool) -> Self {
        Self {
            output,
            span: site.span,
            owner: site.owner,
            consumes_value,
            value: None,
        }
    }

    /// Reads one typed value through the lane `output`.
    pub(crate) fn for_value(
        output: T,
        parameter: SlotParameter,
        default: Option<ConstValueId>,
        site: TemplateSite,
    ) -> Self {
        Self {
            value: Some(SlotValueContract {
                type_id: parameter.type_id,
                body: parameter.body,
                implied_type: parameter.implied_type,
                default: default.map(|value| SlotValueDefault {
                    value: Some(value),
                    implied: parameter.implied_default,
                    site,
                }),
            }),
            ..Self::new(output, site, true)
        }
    }

    pub(super) fn map_output<U>(self, output: impl FnOnce(T) -> U) -> TirSlotReceivingType<U> {
        TirSlotReceivingType {
            output: output(self.output),
            span: self.span,
            owner: self.owner,
            consumes_value: self.consumes_value,
            value: self.value,
        }
    }

    /// Restores a published value contract around the default its rebuilt reads carry.
    pub(super) fn with_published_value(
        self,
        published: &SlotReceiverValue<TypeId>,
        default: Option<ConstValueId>,
    ) -> Self {
        let site = self.site();
        Self {
            value: Some(SlotValueContract {
                type_id: published.type_id,
                body: published
                    .body
                    .as_ref()
                    .map(ConstructionOutput::from_pattern_output),
                implied_type: false,
                default: (published.default != SlotReceiverDefault::Required).then_some(
                    SlotValueDefault {
                        value: default,
                        implied: published.default == SlotReceiverDefault::Implied,
                        site,
                    },
                ),
            }),
            ..self
        }
    }

    pub(crate) fn value(&self) -> Option<&SlotValueContract> {
        self.value.as_ref()
    }

    /// A guard-only key decides presence and renders no payload.
    pub(crate) fn consumes_value(&self) -> bool {
        self.consumes_value
    }

    pub(crate) fn site(&self) -> TemplateSite {
        TemplateSite {
            span: self.span,
            owner: self.owner,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SlotTypeConflict<T = ConstructionOutput> {
    pub(crate) key: SlotKey,
    pub(crate) reason: InvalidTemplateSlotReason,
    pub(crate) earlier: TirSlotReceivingType<T>,
    pub(crate) later: TirSlotReceivingType<T>,
}

/// Merges a later value-consuming occurrence into the first, or says why they disagree.
///
/// Reads of one value may meet in any order, so the one authored default replaces an
/// implied one whichever comes first.
fn agree<T: Copy + Eq>(
    first: &mut TirSlotReceivingType<T>,
    later: &TirSlotReceivingType<T>,
) -> Result<(), InvalidTemplateSlotReason> {
    let (first_value, later_value) = match (&mut first.value, &later.value) {
        (Some(first), Some(later)) => (first, later),
        (None, None) if first.output == later.output => return Ok(()),
        (None, None) => return Err(InvalidTemplateSlotReason::ConflictingReceivingTypes),
        _ => return Err(InvalidTemplateSlotReason::ConflictingSlotModes),
    };
    if first_value.type_id != later_value.type_id {
        // A lone predicate only implies `Bool?`, so an explicit `Bool` in either order wins.
        if later_value.implied_type && first_value.type_id == builtin_type_ids::BOOL {
            return Ok(());
        }
        if first_value.implied_type && later_value.type_id == builtin_type_ids::BOOL {
            let consumes_value = first.consumes_value || later.consumes_value;
            *first = TirSlotReceivingType {
                consumes_value,
                ..*later
            };
            return Ok(());
        }
        return Err(InvalidTemplateSlotReason::ConflictingReceivingTypes);
    }
    first_value.implied_type &= later_value.implied_type;
    match (first_value.default, later_value.default) {
        (Some(first), Some(later))
            if !first.implied && !later.implied && first.value != later.value =>
        {
            return Err(InvalidTemplateSlotReason::DuplicateValueDefault);
        }
        (None | Some(SlotValueDefault { implied: true, .. }), Some(later)) => {
            first_value.default = Some(later);
        }
        _ => {}
    }
    Ok(())
}

impl<T> TirSlotSchema<T> {
    /// Predicate loops which implied `Bool?` for a key the wrapper declares as `Bool`.
    pub(in crate::compiler_frontend::ast::templates) fn narrowed_predicates(
        &self,
    ) -> impl Iterator<Item = TemplateIrNodeId> + '_ {
        self.implied_predicates
            .iter()
            .filter(|(key, _)| {
                self.keys
                    .get(key)
                    .and_then(|receiving| receiving.value)
                    .is_some_and(|value| value.type_id == builtin_type_ids::BOOL)
            })
            .map(|&(_, node_id)| node_id)
    }

    pub(crate) fn has_any_slots(&self) -> bool {
        self.has_default_slot || !self.named_slots.is_empty() || !self.positional_slots.is_empty()
    }

    /// Whether every key's argument reaches the output unconditionally.
    pub(in crate::compiler_frontend::ast) fn keeps_every_argument(&self) -> bool {
        self.guarded_consumers.is_none() && self.keys.values().all(|key| key.consumes_value)
    }

    /// Whether any slot depends on guard presence for every value occurrence.
    pub(in crate::compiler_frontend::ast::templates) fn has_guarded_consumers(&self) -> bool {
        self.guarded_consumers.is_some()
    }
    /// The authored guard-key chains under which a value consumer replays, outermost first.
    /// Returns `None` when an unconditional occurrence consumes the value and no chain when
    /// the key has no guarded ancestry.
    pub(crate) fn receiver_replay_condition(&self, key: &SlotKey) -> Option<Vec<Vec<SlotKey>>> {
        let guarded = self.guarded_consumers.as_deref()?;
        let paths = guarded.by_key.get(key)?;
        let mut chains = Vec::new();
        for &path in paths {
            let chain = guarded.path_keys(path);
            if !chains.contains(&chain) {
                chains.push(chain);
            }
        }
        Some(chains)
    }

    /// A hidden value still consumes its argument, but cannot forward that argument's slots.
    pub(in crate::compiler_frontend::ast::templates) fn replays_slot(
        &self,
        key: SlotKey,
        present: impl Fn(SlotKey) -> bool,
    ) -> bool {
        if !self
            .keys
            .get(&key)
            .is_some_and(|entry| entry.consumes_value)
        {
            return false;
        }
        let Some(guarded) = &self.guarded_consumers else {
            return true;
        };
        guarded.by_key.get(&key).is_none_or(|paths| {
            paths
                .iter()
                .any(|&path| guarded.path_is_present(path, &present))
        })
    }

    pub(crate) fn loose_target_at(&self, position: usize) -> Option<SlotKey> {
        self.positional_slots
            .get(position)
            .copied()
            .map(SlotKey::Positional)
            .or_else(|| self.has_default_slot.then_some(SlotKey::Default))
    }

    pub(crate) fn ordered_named_slots(&self, string_table: &StringTable) -> Vec<StringId> {
        let mut names = self.named_slots.iter().copied().collect::<Vec<_>>();

        names.sort_by(|left, right| {
            string_table
                .resolve(*left)
                .cmp(string_table.resolve(*right))
        });

        names
    }

    /// Default, then positional slots in numeric order, then named slots by spelling.
    pub(crate) fn ordered_slot_keys(&self, string_table: &StringTable) -> Vec<SlotKey> {
        let mut keys = Vec::new();

        if self.has_default_slot {
            keys.push(SlotKey::Default);
        }

        for &index in &self.positional_slots {
            keys.push(SlotKey::Positional(index));
        }

        for name in self.ordered_named_slots(string_table) {
            keys.push(SlotKey::Named(name));
        }

        keys
    }
}

impl<T: Copy + Eq> TirSlotSchema<T> {
    /// A value consumer defines the contract. Guard outputs only need to agree for guard-only keys.
    pub(crate) fn record_key(
        &mut self,
        key: &SlotKey,
        output: T,
        span: Option<SourceSpan>,
        consumes_value: bool,
    ) {
        self.record_receiver(
            key,
            TirSlotReceivingType::new(output, TemplateSite { span, owner: None }, consumes_value),
        );
    }

    /// Records one occurrence with its complete contract and diagnostic site.
    pub(crate) fn record_receiver(&mut self, key: &SlotKey, occurrence: TirSlotReceivingType<T>) {
        let Some(first) = self.keys.get_mut(key) else {
            self.insert_key(*key, occurrence);
            return;
        };
        if first.consumes_value != occurrence.consumes_value {
            if occurrence.consumes_value {
                *first = occurrence;
                self.guard_conflicts.remove(key);
            }
            return;
        }
        let Err(reason) = agree(first, &occurrence) else {
            return;
        };
        let mut earlier = *first;
        if reason == InvalidTemplateSlotReason::DuplicateValueDefault
            && let Some(default) = earlier.value.and_then(|value| value.default)
        {
            // An earlier read without a default says nothing about this conflict.
            earlier.span = default.site.span;
            earlier.owner = default.site.owner;
        }
        let conflict = SlotTypeConflict {
            key: *key,
            reason,
            earlier,
            later: occurrence,
        };
        if occurrence.consumes_value {
            self.value_conflict.get_or_insert(conflict);
        } else {
            self.guard_conflicts.entry(*key).or_insert(conflict);
        }
    }

    /// Restores an authored receiver contract into a schema rebuilt from selected pieces.
    ///
    /// WHAT: inserts a missing key exactly as [`Self::record_key`] does; otherwise overwrites the
    ///       existing key's contract and site; then replaces the key's guard
    ///       ancestry with the authored replay condition, which `None` makes unconditional.
    /// WHY: selected-away occurrences can leave the rebuilt key guard-only or with another output,
    ///      and the published declaration decides its contract, diagnostics and replay ancestry.
    pub(crate) fn restore_receiver(
        &mut self,
        key: &SlotKey,
        receiver: TirSlotReceivingType<T>,
        replay_condition: Option<&[Vec<SlotKey>]>,
    ) {
        if let Some(existing) = self.keys.get_mut(key) {
            *existing = receiver;
            self.guard_conflicts.remove(key);
        } else {
            self.insert_key(*key, receiver);
        }
        self.restore_replay_condition(*key, replay_condition);
    }

    fn restore_replay_condition(
        &mut self,
        key: SlotKey,
        replay_condition: Option<&[Vec<SlotKey>]>,
    ) {
        match replay_condition {
            None => {
                let remove = if let Some(guarded) = self.guarded_consumers.as_deref_mut() {
                    guarded.by_key.remove(&key);
                    guarded.by_key.is_empty()
                } else {
                    false
                };
                if remove {
                    self.guarded_consumers = None;
                }
            }
            Some(chains) => {
                let guarded = self
                    .guarded_consumers
                    .get_or_insert_with(|| Box::new(GuardedConsumers::default()));
                guarded.replace_condition(key, chains);
            }
        }
    }

    fn insert_key(&mut self, key: SlotKey, receiver: TirSlotReceivingType<T>) {
        self.keys.insert(key, receiver);
        match key {
            SlotKey::Default => {
                self.has_default_slot = true;
            }

            SlotKey::Named(name) => {
                self.named_slots.insert(name);
            }

            SlotKey::Positional(index) => {
                if let Err(insertion) = self.positional_slots.binary_search(&index) {
                    self.positional_slots.insert(insertion, index);
                }
            }
        }
    }

    pub(crate) fn conflict(&self) -> Option<SlotTypeConflict<T>> {
        self.value_conflict
            .or_else(|| self.guard_conflicts.values().next().copied())
    }

    pub(crate) fn receiving_type(&self, key: &SlotKey) -> Option<TirSlotReceivingType<T>> {
        self.keys.get(key).copied()
    }

    /// Every authored key with its receiving contract, in [`Self::ordered_slot_keys`] order.
    pub(crate) fn ordered_receivers(
        &self,
        string_table: &StringTable,
    ) -> Vec<(SlotKey, TirSlotReceivingType<T>)> {
        self.ordered_slot_keys(string_table)
            .into_iter()
            .map(|key| (key, self.keys[&key]))
            .collect()
    }

    /// Returns whether some non-guard occurrence consumes this key's value.
    ///
    /// A key declared only by `if from` guards has no value consumer: routing decides
    /// its presence, but no occurrence renders its payload.
    pub(crate) fn has_value_consumer(&self, key: &SlotKey) -> bool {
        self.receiving_type(key)
            .is_some_and(|entry| entry.consumes_value)
    }
}

impl TirSlotSchema<ConstructionOutput> {
    pub(crate) fn routed_argument(&self, key: SlotKey) -> Option<RoutedSlotArgument> {
        let receiving = self.receiving_type(&key)?;
        Some(RoutedSlotArgument {
            key,
            receiving,
            whole: false,
        })
    }

    /// The default an unrouted occurrence uses. Every read of a value shares one.
    pub(crate) fn fallback(
        &self,
        key: &SlotKey,
        occurrence: Option<ConstValueId>,
    ) -> Option<ConstValueId> {
        match self.keys.get(key).and_then(|receiving| receiving.value) {
            Some(value) => value.default.and_then(|default| default.value),
            None => occurrence,
        }
    }

    pub(crate) fn takes_loose_value(&self) -> bool {
        self.keys
            .iter()
            .any(|(key, receiving)| receiving.value.is_some() && key.name().is_none())
    }

    /// A text result can still contain an ordered receiver. Its default must
    /// remain replaceable when the pattern is applied, just like a collection root.
    pub(crate) fn needs_local_pattern(&self, output: ConstructionOutput) -> bool {
        output.constructs_collection() || !self.is_portable_text()
    }

    pub(crate) fn is_portable_text(&self) -> bool {
        self.keys
            .values()
            .all(|key| key.output == ConstructionOutput::Text && key.value.is_none())
    }
}

impl TirSlotSchema<Option<ConstructionOutput>> {
    /// Projects an existing occurrence that already has a concrete receiving output.
    ///
    /// A pending local contract (`None`) has no settled concrete contract to project,
    /// so it yields no argument. Keep the original key, span and value-consumer flag.
    pub(in crate::compiler_frontend::ast::templates) fn settled_argument(
        &self,
        key: SlotKey,
    ) -> Option<RoutedSlotArgument> {
        let receiving = self.receiving_type(&key)?;
        let output = receiving.output?;
        Some(RoutedSlotArgument {
            key,
            receiving: receiving.map_output(|_| output),
            whole: false,
        })
    }
}

/// Occurrence facts needed by routing and runtime sites.
///
/// The slot occurrence identity, key, output, fallback and source span are enough.
/// Callers must not clone a complete `TirSlotPlaceholder` just to carry these fields.
#[derive(Debug, Clone)]
pub(crate) struct TirSlotPlaceholderRef<T = ConstructionOutput> {
    #[allow(
        dead_code,
        reason = "slot occurrence identity remains part of the layout contract for exact-view consumers"
    )]
    pub(crate) occurrence_id: SlotOccurrenceId,
    pub(crate) key: SlotKey,
    pub(crate) output: T,
    /// Occurrence-owned compile-time fallback. Runtime site planning materialises it
    /// only when no routed contribution source targets this occurrence.
    pub(crate) default: Option<ConstValueId>,
    pub(crate) span: Option<SourceSpan>,
}

/// Complete slot layout for one template tree.
#[derive(Debug, Clone)]
pub(crate) struct TirSlotLayout<T = ConstructionOutput> {
    pub(crate) schema: TirSlotSchema<T>,
    pub(crate) placeholders: Vec<TirSlotPlaceholderRef<T>>,
    collect_schema: bool,
    collect_placeholders: bool,
}

impl<T> Default for TirSlotLayout<T> {
    fn default() -> Self {
        Self {
            schema: TirSlotSchema::<T>::default(),
            placeholders: Vec::new(),
            collect_schema: false,
            collect_placeholders: false,
        }
    }
}

/// Whether a template carries a runtime slot plan that owns every occurrence.
///
/// WHAT: true only for templates published by runtime slot-plan materialization.
/// WHY: a runtime plan resolves or fixes every occurrence under the template, so the
///      whole edge is a leaf for an enclosing application. Constant composition
///      instead fixes the individual placeholders it consumed, marking defaulted
///      ones closed and removing fallback-less ones.
pub(crate) fn template_has_runtime_slot_plan(template: &TemplateIr) -> bool {
    template.runtime_slot_plan.is_some()
}

/// Collects the slot layout of a published template.
///
/// Closed placeholders are skipped: the application that composed them already fixed
/// their fallbacks, so an enclosing application cannot address them. A runtime-plan
/// template yields an empty layout because its plan owns every occurrence.
#[cfg(test)]
pub(crate) fn collect_tir_slot_layout(
    store: &TemplateIrStore,
    template_id: TemplateIrId,
) -> Result<TirSlotLayout, InfrastructureFailure> {
    collect_layout(store, template_id, true)
}

fn collect_layout(
    store: &TemplateIrStore,
    template_id: TemplateIrId,
    collect_placeholders: bool,
) -> Result<TirSlotLayout, InfrastructureFailure> {
    let Some(template) = store.get_template(template_id) else {
        return Err(layout_error(format!(
            "TIR slot layout: template {template_id} was not present in the store."
        )));
    };

    if template_has_runtime_slot_plan(template) {
        return Ok(TirSlotLayout::<ConstructionOutput>::default());
    }

    increment_ast_counter(AstCounter::TirSlotSchemaWalks);
    collect_layout_from_roots(
        store,
        [IntakeRootEntry {
            root: IntakeRoot::Node(template.root),
            target: template.output,
        }],
        true,
        collect_placeholders,
    )
}

/// Collects the slot layout of a node tree.
///
/// Closed placeholders are skipped; a child reference to a runtime-plan template is
/// a leaf because its plan owns every occurrence under it.
#[cfg(test)]
pub(crate) fn collect_tir_slot_layout_from_root(
    store: &TemplateIrStore,
    root_node_id: TemplateIrNodeId,
    output: ConstructionOutput,
) -> Result<TirSlotLayout, InfrastructureFailure> {
    increment_ast_counter(AstCounter::TirSlotSchemaWalks);
    collect_layout_from_roots(
        store,
        [IntakeRootEntry {
            root: IntakeRoot::Node(root_node_id),
            target: output,
        }],
        true,
        true,
    )
}

pub(crate) fn collect_tir_slot_placeholders(
    store: &TemplateIrStore,
    root_node_id: TemplateIrNodeId,
    output: ConstructionOutput,
) -> Result<Vec<TirSlotPlaceholderRef>, InfrastructureFailure> {
    collect_layout_from_roots(
        store,
        [IntakeRootEntry {
            root: IntakeRoot::Node(root_node_id),
            target: output,
        }],
        false,
        true,
    )
    .map(|layout| layout.placeholders)
}

/// Collects the slot schema of a published template.
///
/// Closed placeholders are skipped: the application that composed them already fixed
/// their fallbacks, so an enclosing application cannot address them. A runtime-plan
/// template yields an empty schema because its plan owns every occurrence.
pub(crate) fn collect_tir_slot_schema(
    store: &TemplateIrStore,
    template_id: TemplateIrId,
) -> Result<TirSlotSchema, InfrastructureFailure> {
    Ok(collect_layout(store, template_id, false)?.schema)
}

#[derive(Clone, Copy, Debug)]
pub(super) enum IntakeRoot {
    Node(TemplateIrNodeId),
    Insert(TemplateIrId),
    /// Opens the guard ancestry of a flattened unresolved guard body. The guard
    /// declaration already has a node, so this marker records no key or span.
    EnterGuard(SlotKey),
    /// Closes the guard ancestry opened by [`IntakeRoot::EnterGuard`].
    LeaveGuard,
}

/// One intake root with the receiving output selected for it.
///
/// `target` is the selected output contract when one exists and `None` for a
/// pending local contract.
#[derive(Clone, Copy, Debug)]
pub(super) struct IntakeRootEntry<T> {
    pub(super) root: IntakeRoot,
    pub(super) target: T,
}

/// Only surviving authored occurrences participate in intake. The enclosing
/// application has not yet installed defaults or composed its receiver.
///
/// `T` records the receiving output per key. Concrete output means resolved;
/// caller code with a pending local contract supplies `Option<ConstructionOutput>`
/// and projects settled occurrences through [`TirSlotSchema::settled_argument`].
pub(super) fn collect_intake_schema<T>(
    store: &TemplateIrStore,
    roots: impl IntoIterator<Item = IntakeRootEntry<T>>,
) -> Result<TirSlotSchema<T>, InfrastructureFailure>
where
    T: Copy + Eq + Hash + From<ConstructionOutput>,
{
    increment_ast_counter(AstCounter::TirSlotSchemaWalks);
    Ok(collect_layout_from_roots(store, roots, true, false)?.schema)
}

fn collect_layout_from_roots<T>(
    store: &TemplateIrStore,
    roots: impl IntoIterator<Item = IntakeRootEntry<T>>,
    collect_schema: bool,
    collect_placeholders: bool,
) -> Result<TirSlotLayout<T>, InfrastructureFailure>
where
    T: Copy + Eq + Hash + From<ConstructionOutput>,
{
    let mut layout: TirSlotLayout<T> = TirSlotLayout {
        collect_schema,
        collect_placeholders,
        ..TirSlotLayout::<T>::default()
    };
    let mut visiting_nodes = FxHashSet::default();
    let mut visiting_templates = FxHashSet::default();
    let mut walk = LayoutWalk {
        guard: None,
        consumers: GuardedConsumers::default(),
    };

    for IntakeRootEntry { root, target } in roots {
        match root {
            IntakeRoot::EnterGuard(key) => walk.enter_guard(key),
            IntakeRoot::LeaveGuard => walk.leave_guard()?,
            IntakeRoot::Node(root_node_id) => {
                collect_from_node(
                    store,
                    root_node_id,
                    target,
                    &mut layout,
                    &mut visiting_nodes,
                    &mut visiting_templates,
                    &mut walk,
                )?;
            }
            IntakeRoot::Insert(id) => {
                let insert = store
                    .get_template(id)
                    .ok_or_else(|| layout_error("TIR slot intake: missing insert helper."))?;
                collect_from_child_template(
                    store,
                    id,
                    insert,
                    target,
                    &mut layout,
                    &mut visiting_templates,
                    &mut walk,
                )?;
            }
        }
    }
    if walk.guard.is_some() {
        return Err(layout_error("Slot intake left a guard open."));
    }
    if !walk.consumers.by_key.is_empty() {
        layout.schema.guarded_consumers = Some(Box::new(walk.consumers));
    }
    Ok(layout)
}

/// Shared guard ancestry for one layout collection.
/// Paths reference earlier indices so nested guards need no copied chains.
struct LayoutWalk {
    guard: Option<usize>,
    consumers: GuardedConsumers,
}

impl LayoutWalk {
    fn enter_guard(&mut self, key: SlotKey) {
        let parent = self.guard.replace(self.consumers.paths.len());
        self.consumers.paths.push(GuardedPath { key, parent });
    }

    fn leave_guard(&mut self) -> Result<(), InfrastructureFailure> {
        let path = self
            .guard
            .ok_or_else(|| layout_error("Slot intake closed an absent guard."))?;
        self.guard = self.consumers.paths[path].parent;
        Ok(())
    }

    fn record_consumer<U>(&mut self, schema: &TirSlotSchema<U>, key: SlotKey) {
        // One unconditional occurrence is enough, before or after any guarded siblings.
        let paths = &mut self.consumers.by_key;
        if let Some(guard) = self.guard {
            if !schema
                .keys
                .get(&key)
                .is_some_and(|entry| entry.consumes_value)
                || paths.contains_key(&key)
            {
                paths.entry(key).or_default().push(guard);
            }
        } else if !paths.is_empty() {
            paths.remove(&key);
        }
    }
}

/// A typed loop head receives the body into its aggregate. Its aggregate
/// wrapper still contributes to the enclosing output.
fn control_slot_roots<T: Copy + From<ConstructionOutput>>(
    store: &TemplateIrStore,
    kind: &TemplateIrNodeKind,
    output: T,
) -> impl Iterator<Item = (TemplateIrNodeId, T)> {
    let source = match kind {
        TemplateIrNodeKind::Loop {
            slot_source: Some(slot_source),
            ..
        } => Some((
            slot_source.source,
            ConstructionOutput::Ordered {
                collection_type: slot_source.collection_type,
                element_type: slot_source.element_type,
            }
            .into(),
        )),
        _ => None,
    };
    source.into_iter().chain(
        kind.control_roots()
            .into_iter()
            .flat_map(move |(body, wrapper)| {
                let body_output = wrapper
                    .and_then(|root| store.loop_head(root))
                    .map_or(output, |head| head.aggregate.into());
                std::iter::once((body, body_output)).chain(wrapper.map(|root| (root, output)))
            }),
    )
}

fn collect_from_node<T>(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
    output: T,
    layout: &mut TirSlotLayout<T>,
    visiting_nodes: &mut FxHashSet<TemplateIrNodeId>,
    visiting_templates: &mut FxHashSet<TemplateIrId>,
    walk: &mut LayoutWalk,
) -> Result<(), InfrastructureFailure>
where
    T: Copy + Eq + Hash + From<ConstructionOutput>,
{
    if !visiting_nodes.insert(node_id) {
        return Err(layout_error(format!(
            "TIR slot layout encountered a node cycle at {node_id:?}"
        )));
    }

    let Some(node) = store.get_node(node_id) else {
        visiting_nodes.remove(&node_id);
        return Err(layout_error(format!(
            "TIR slot layout requested missing node {node_id}."
        )));
    };

    let result = match &node.kind {
        TemplateIrNodeKind::Sequence { children } => {
            for child_id in children {
                collect_from_node(
                    store,
                    *child_id,
                    output,
                    layout,
                    visiting_nodes,
                    visiting_templates,
                    walk,
                )?;
            }
            Ok(())
        }

        TemplateIrNodeKind::SuppliedGuard { key, body } => {
            if layout.collect_schema {
                layout.schema.has_supplied_guards = true;
                layout.schema.record_key(key, output, node.span, false);
                walk.enter_guard(*key);
            }
            collect_from_node(
                store,
                *body,
                output,
                layout,
                visiting_nodes,
                visiting_templates,
                walk,
            )?;
            if layout.collect_schema {
                walk.leave_guard()?;
            }
            Ok(())
        }

        TemplateIrNodeKind::Slot { placeholder } => {
            if !placeholder.closed {
                if layout.collect_schema {
                    walk.record_consumer(&layout.schema, placeholder.key);
                    layout.schema.record_receiver(
                        &placeholder.key,
                        placeholder.receiver(store, output, node.span),
                    );
                }

                if layout.collect_placeholders {
                    layout.placeholders.push(TirSlotPlaceholderRef {
                        occurrence_id: placeholder.occurrence_id,
                        key: placeholder.key,
                        output,
                        default: placeholder.default,
                        span: node.span,
                    });
                }
            }
            Ok(())
        }

        TemplateIrNodeKind::ChildTemplate { reference } => {
            let Some(child_template) = store.get_template(reference.root) else {
                visiting_nodes.remove(&node_id);
                return Err(layout_error(format!(
                    "TIR slot layout referenced missing child template {}.",
                    reference.root
                )));
            };

            // A runtime plan owns every occurrence under its template; the edge is a
            // whole-template leaf. Constant composition marks only the placeholders it
            // fixed closed, so the child's open contribution slots remain part of this
            // interface.
            if template_has_runtime_slot_plan(child_template) {
                visiting_nodes.remove(&node_id);
                return Ok(());
            }

            collect_from_child_template(
                store,
                reference.root,
                child_template,
                if node.inherits_slot_contract {
                    output
                } else {
                    child_template.output.into()
                },
                layout,
                visiting_templates,
                walk,
            )
        }

        TemplateIrNodeKind::Conditional { .. }
        | TemplateIrNodeKind::Loop { .. }
        | TemplateIrNodeKind::RetainedNumericIntake(_) => {
            if layout.collect_schema
                && let TemplateIrNodeKind::Loop {
                    slot_source: Some(source),
                    ..
                } = &node.kind
                && store.implies_predicate_type(source)
            {
                layout.schema.implied_predicates.push((source.key, node_id));
            }
            for (root, receiving) in control_slot_roots(store, &node.kind, output) {
                collect_from_node(
                    store,
                    root,
                    receiving,
                    layout,
                    visiting_nodes,
                    visiting_templates,
                    walk,
                )?;
            }
            Ok(())
        }

        TemplateIrNodeKind::InsertContribution { template } if layout.collect_schema => {
            let child = store
                .get_template(*template)
                .ok_or_else(|| layout_error("TIR slot layout: missing insert helper."))?;
            collect_from_child_template(
                store,
                *template,
                child,
                child.output.into(),
                layout,
                visiting_templates,
                walk,
            )
        }

        TemplateIrNodeKind::Text { .. }
        | TemplateIrNodeKind::DynamicExpression { .. }
        | TemplateIrNodeKind::InsertContribution { .. }
        | TemplateIrNodeKind::AggregateOutput
        | TemplateIrNodeKind::RuntimeSlotSite { .. }
        | TemplateIrNodeKind::RuntimeSlotContributionSource { .. } => Ok(()),
        TemplateIrNodeKind::Provenance(_) => Ok(()),
    };

    visiting_nodes.remove(&node_id);
    result
}

fn collect_from_child_template<T>(
    store: &TemplateIrStore,
    child_template_id: TemplateIrId,
    child_template: &TemplateIr,
    output: T,
    layout: &mut TirSlotLayout<T>,
    visiting_templates: &mut FxHashSet<TemplateIrId>,
    walk: &mut LayoutWalk,
) -> Result<(), InfrastructureFailure>
where
    T: Copy + Eq + Hash + From<ConstructionOutput>,
{
    if store.get_node(child_template.root).is_none() {
        return Err(layout_error(format!(
            "TIR slot layout found child template {child_template_id} with missing root node {}.",
            child_template.root
        )));
    }

    if !visiting_templates.insert(child_template_id) {
        return Err(layout_error(format!(
            "TIR slot layout encountered a template cycle at {child_template_id:?}"
        )));
    }

    let child_root = child_template.root;
    let mut child_nodes = FxHashSet::default();
    let result = collect_from_node(
        store,
        child_root,
        output,
        layout,
        &mut child_nodes,
        visiting_templates,
        walk,
    );
    visiting_templates.remove(&child_template_id);
    result
}

fn layout_error(message: impl Into<Box<str>>) -> InfrastructureFailure {
    InfrastructureFailure::internal(CompilerStage::AstConstruction, message)
}
