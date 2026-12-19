//! Slot-layout owner for one TIR wrapper tree.
//!
//! A cycle-guarded walk over the wrapper root records unique structural schema
//! targets and every placeholder occurrence. Schema discovery additionally
//! recurses into slot-attached decorator wrappers and inherited child-edge
//! overlays through their wrapper references, so collection is not a single
//! flat TIR traversal.
//!
//! A placeholder's attached `$before`/`$after` decorator wrappers contribute their named slots
//! to the same schema: the wrapper application created for that placeholder's
//! contributions is the occurrence that consumes them. A child reference's inherited
//! wrapper-context overlay contributes the same way: those decorators keep their named
//! occurrences outside the referenced template's structural root, and the enclosing
//! application's named content is resolved into that overlay.
//!
//! Inherited overlay wrappers contribute only named targets. Their default and
//! positional slots stay owned by the fixed child they decorate, so exposing those
//! would accept content the overlay can never consume.
//!
//! A child template with a runtime slot plan is an opaque boundary: the plan owns
//! every occurrence under it. Constant composition instead fixes the individual
//! placeholders it consumed: defaulted ones stay closed and fallback-less ones are
//! removed. Those fixed occurrences are skipped, while contribution-authored slots
//! inside the same tree stay open for the enclosing application.

use std::cell::RefCell;
use std::hash::Hash;
use std::rc::Rc;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::store::ConstValueId;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::parse_expression_input::OrderedLiteralReceiver;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template::SlotKey;
use crate::compiler_frontend::ast::templates::template_renderability::validate_text_body_value;
use crate::compiler_frontend::ast::templates::tir::construction_output::ConstructionOutput;
use crate::compiler_frontend::ast::templates::tir::ids::{
    SlotOccurrenceId, TemplateIrId, TemplateIrNodeId, TemplateWrapperSetId,
};
use crate::compiler_frontend::ast::templates::tir::node::{TemplateIr, TemplateIrNodeKind};
use crate::compiler_frontend::ast::templates::tir::overlays::TemplateViewContext;
use crate::compiler_frontend::ast::templates::tir::refs::TemplateWrapperReference;
use crate::compiler_frontend::ast::templates::tir::store::TemplateIrStore;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    templates, types_borrows_targets,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{CompilerStage, InvalidTemplateSlotReason};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

/// Unique slot targets addressable from one wrapper tree.
///
/// Structural placeholders and slot-attached wrapper sets contribute their named
/// targets. Inherited wrapper-context overlays contribute only named targets:
/// their default and positional slots belong to the fixed child they decorate.
#[derive(Debug, Clone)]
pub(crate) struct TirSlotSchema<T = ConstructionOutput> {
    pub(crate) has_default_slot: bool,
    pub(crate) named_slots: FxHashSet<StringId>,
    pub(crate) positional_slots: Vec<usize>,
    /// Child overlays and conditional child edges need named content resolved
    /// before handoff. Structural slots and slot-owned wrappers use plan sites.
    pub(crate) has_child_wrapper_contexts: bool,
    /// Whether the layout saw an unresolved `$supplied` guard in this wrapper tree.
    ///
    /// WHAT: set by the same structural walk that records slot targets, including guards
    ///       nested in child templates, conditionals, loops and other guard bodies.
    /// WHY: runtime slot planning must fix guard presence before it copies the tree, but the
    ///      common application declares no guard and should not pay for a whole-tree guard
    ///      walk. The layout the planner already collected owns the fact, so deciding whether
    ///      the walk has work never needs a second scan. Inherited child-edge decorator
    ///      overlays are excluded here because their guards are resolved by named wrapper
    ///      fill, not by the runtime guard pass.
    pub(crate) has_supplied_guards: bool,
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
            has_child_wrapper_contexts: false,
            has_supplied_guards: false,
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
        message: LabelDraftMessage,
    ) -> DiagnosticDraft {
        let (Some(donor), Some(span)) = (self.donor, self.span) else {
            return draft.with_local_label_cover(self.span.into(), message);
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
}

impl TirSlotReceivingType<ConstructionOutput> {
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
            match key {
                SlotKey::Named(name) => Some(*name),
                _ => None,
            },
            None,
            Some(self.output.result_type()),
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
}

impl RoutedSlotArgument {
    pub(crate) fn output(self) -> ConstructionOutput {
        self.receiving.output
    }

    pub(in crate::compiler_frontend::ast::templates) fn consumes_value(self) -> bool {
        self.receiving.consumes_value
    }

    pub(crate) fn literal_receiver(
        self,
        environment: &mut TypeEnvironment,
    ) -> Option<OrderedLiteralReceiver> {
        let (store, splice) = match self.output() {
            output @ ConstructionOutput::Ordered { element_type, .. } => {
                (element_type, output.unbounded(environment).result_type())
            }
            ConstructionOutput::FixedText(_) => {
                let chars = environment.intern_collection(environment.builtins().char, None);
                (chars, chars)
            }
            ConstructionOutput::Text => return None,
        };
        Some(OrderedLiteralReceiver {
            store,
            splice,
            named_slot: matches!(self.key, SlotKey::Named(_)),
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

    pub(crate) fn contribution_role(
        self,
        contributed: TypeId,
        environment: &TypeEnvironment,
        scope: &ScopeContext,
        span: Option<SourceSpan>,
    ) -> Result<Option<OrderedContributionRole>, TemplateError> {
        if self.output().is_ordered() {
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
    pub(crate) earlier: TirSlotReceivingType<T>,
    pub(crate) later: TirSlotReceivingType<T>,
}

impl<T> TirSlotSchema<T> {
    pub(crate) fn has_any_slots(&self) -> bool {
        self.has_default_slot || !self.named_slots.is_empty() || !self.positional_slots.is_empty()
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

    /// Smallest positional slot, otherwise the default slot.
    pub(crate) fn loose_fill_target_key(&self) -> Option<SlotKey> {
        self.loose_target_at(0)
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

    /// Retains only the routing facts a wrapper fold consumes per direct child.
    ///
    /// WHAT: records whether the wrapper declares any slots and which occurrence is
    ///       its loose-fill target.
    /// WHY: folding applies one wrapper edge around every direct child that inherits
    ///      it. Caching this compact view preserves the exact insertion decision
    ///      without retaining the schema's name and position collections.
    pub(crate) fn wrapper_slot_routing(&self) -> WrapperSlotRouting {
        WrapperSlotRouting {
            has_any_slots: self.has_any_slots(),
            loose_fill_target_key: self.loose_fill_target_key(),
        }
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
        self.record_key_at(
            key,
            output,
            TemplateSite { span, owner: None },
            consumes_value,
        );
    }

    /// Records one occurrence with its diagnostic site.
    pub(crate) fn record_key_at(
        &mut self,
        key: &SlotKey,
        output: T,
        site: TemplateSite,
        consumes_value: bool,
    ) {
        let occurrence = TirSlotReceivingType {
            output,
            span: site.span,
            owner: site.owner,
            consumes_value,
        };
        if let Some(first) = self.keys.get_mut(key) {
            if first.consumes_value == consumes_value && first.output != output {
                let conflict = SlotTypeConflict {
                    earlier: *first,
                    later: occurrence,
                };
                if consumes_value {
                    self.value_conflict.get_or_insert(conflict);
                } else {
                    self.guard_conflicts.entry(*key).or_insert(conflict);
                }
            } else if consumes_value && !first.consumes_value {
                *first = occurrence;
                self.guard_conflicts.remove(key);
            }
            return;
        }
        self.insert_key(*key, occurrence);
    }

    /// Restores an authored receiver contract into a schema rebuilt from selected pieces.
    ///
    /// WHAT: inserts a missing key exactly as [`Self::record_key`] does; otherwise overwrites the
    ///       existing key's output, value-consumer flag and site; then replaces the key's guard
    ///       ancestry with the authored replay condition, which `None` makes unconditional.
    /// WHY: selected-away occurrences can leave the rebuilt key guard-only or with another output,
    ///      and the published declaration decides its contract, diagnostics and replay ancestry.
    pub(crate) fn restore_receiver(
        &mut self,
        key: &SlotKey,
        output: T,
        consumes_value: bool,
        replay_condition: Option<&[Vec<SlotKey>]>,
        site: TemplateSite,
    ) {
        let receiver = TirSlotReceivingType {
            output,
            span: site.span,
            owner: site.owner,
            consumes_value,
        };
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
    /// A key declared only by `$supplied` guards has no value consumer: routing decides
    /// its presence, but no occurrence renders its payload.
    pub(crate) fn has_value_consumer(&self, key: &SlotKey) -> bool {
        self.receiving_type(key)
            .is_some_and(|entry| entry.consumes_value)
    }
}

impl TirSlotSchema<ConstructionOutput> {
    pub(crate) fn routed_argument(&self, key: SlotKey) -> Option<RoutedSlotArgument> {
        let receiving = self.receiving_type(&key)?;
        Some(RoutedSlotArgument { key, receiving })
    }

    pub(crate) fn is_portable_text(&self) -> bool {
        self.keys
            .values()
            .all(|key| key.output == ConstructionOutput::Text)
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
            receiving: TirSlotReceivingType {
                output,
                span: receiving.span,
                owner: receiving.owner,
                consumes_value: receiving.consumes_value,
            },
        })
    }
}

/// Slot-routing facts one fold needs to place a child at a wrapper edge.
///
/// WHAT: keeps whether the wrapper declares any slots together with its loose-fill
///       target.
/// WHY: a fold applies one inherited wrapper edge around every direct child, and
///      only these two facts steer where the child is spliced. Keeping them
///      separate from [`TirSlotSchema`] avoids retaining schema name and position
///      collections for the whole fold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WrapperSlotRouting {
    pub(crate) has_any_slots: bool,
    pub(crate) loose_fill_target_key: Option<SlotKey>,
}

/// Occurrence facts needed by routing and runtime sites.
///
/// Wrapper-set IDs and the slot node's source span are enough. Callers must not
/// clone a complete `TirSlotPlaceholder` just to carry these fields.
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
    pub(crate) child_wrapper_set: Option<TemplateWrapperSetId>,
    pub(crate) applied_child_wrapper_set: Option<TemplateWrapperSetId>,
    pub(crate) skip_parent_child_wrappers: bool,
    pub(crate) span: Option<SourceSpan>,
}

/// Complete slot layout for one wrapper tree.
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
/// This form carries no value context, so it sees only the template's
/// structural tree and the wrapper sets stored on its own placeholders. Use
/// [`collect_tir_slot_layout_with_context`] when a reference to the template
/// also carries inherited wrapper-context overlays.
#[cfg(test)]
pub(crate) fn collect_tir_slot_layout(
    store: &TemplateIrStore,
    template_id: TemplateIrId,
) -> Result<TirSlotLayout, InfrastructureFailure> {
    collect_tir_slot_layout_with_context(store, template_id, TemplateViewContext::default())
}

/// Collects the slot layout of a published template under one exact reference context.
///
/// WHAT: additionally records the named targets of wrapper sets inherited by the
///       reference's fixed-child overlay contexts.
/// WHY: a composite `$before`/`$after` value can carry nested component decorators
///      whose named slots exist only in the value reference's wrapper-context
///      overlay, not in the referenced template's structural root. Those decorators
///      replay the receiving application's named content, so the enclosing
///      application must be able to address them.
///
/// Closed placeholders are skipped: the application that composed them already fixed
/// their fallbacks, so an enclosing application cannot address them. A runtime-plan
/// template yields an empty layout because its plan owns every occurrence.
#[cfg(test)]
pub(crate) fn collect_tir_slot_layout_with_context(
    store: &TemplateIrStore,
    template_id: TemplateIrId,
    context: TemplateViewContext,
) -> Result<TirSlotLayout, InfrastructureFailure> {
    collect_layout_with_context(store, template_id, context, true)
}

fn collect_layout_with_context(
    store: &TemplateIrStore,
    template_id: TemplateIrId,
    context: TemplateViewContext,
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
        context,
        true,
        collect_placeholders,
        template.conditional_child_wrapper_set,
    )
}

/// Collects the slot layout of a node tree.
///
/// A bare node tree has no reference identity, so this form carries no inherited
/// wrapper context. Nested child references still contribute their own contexts.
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
        TemplateViewContext::default(),
        true,
        true,
        None,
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
        TemplateViewContext::default(),
        false,
        true,
        None,
    )
    .map(|layout| layout.placeholders)
}
/// Schema-only convenience over the shared layout collection.
#[cfg(test)]
pub(crate) fn collect_tir_slot_schema(
    store: &TemplateIrStore,
    template_id: TemplateIrId,
) -> Result<TirSlotSchema, InfrastructureFailure> {
    Ok(collect_tir_slot_layout(store, template_id)?.schema)
}

/// Schema-only convenience over the context-aware layout collection.
pub(crate) fn collect_tir_slot_schema_with_context(
    store: &TemplateIrStore,
    template_id: TemplateIrId,
    context: TemplateViewContext,
) -> Result<TirSlotSchema, InfrastructureFailure> {
    Ok(collect_layout_with_context(store, template_id, context, false)?.schema)
}

#[derive(Clone, Copy, Debug)]
pub(super) enum IntakeRoot {
    Node(TemplateIrNodeId),
    Wrapper(TemplateWrapperReference),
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
    Ok(collect_layout_from_roots(
        store,
        roots,
        TemplateViewContext::default(),
        true,
        false,
        None,
    )?
    .schema)
}

fn collect_layout_from_roots<T>(
    store: &TemplateIrStore,
    roots: impl IntoIterator<Item = IntakeRootEntry<T>>,
    reference_context: TemplateViewContext,
    collect_schema: bool,
    collect_placeholders: bool,
    conditional_wrappers: Option<TemplateWrapperSetId>,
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
        visited: FxHashSet::default(),
        active_guarded: FxHashSet::default(),
        guard: None,
        consumers: GuardedConsumers::default(),
        site_frames: Vec::new(),
    };

    if collect_schema {
        collect_reference_context_named_slots(
            store,
            reference_context,
            &mut layout.schema,
            &mut walk,
        )?;
        collect_wrapper_named_slots(store, conditional_wrappers, &mut layout.schema, &mut walk)?;
    }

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
            IntakeRoot::Wrapper(reference) => {
                collect_wrapper_reference_named_slots(
                    store,
                    reference,
                    None,
                    &mut layout.schema,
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

/// The two layout walks share the current guard ancestry and exact wrapper identities.
/// Paths reference earlier indices so nested guards need no copied chains.
struct LayoutWalk<T> {
    visited: FxHashSet<(TemplateWrapperReference, T, Option<usize>)>,
    active_guarded: FxHashSet<(TemplateWrapperReference, T)>,
    guard: Option<usize>,
    consumers: GuardedConsumers,
    /// Completed wrapper contracts currently being harvested, innermost last.
    ///
    /// WHAT: keeps each active wrapper's authoritative receiver sites and declaration
    ///       fallback available to its reconstructed tree.
    /// WHY: a nested wrapper rebuilt without published sites still belongs to its
    ///      enclosing wrapper's receiver contract, so its named occurrences must label
    ///      the enclosing donor receiver rather than the rebuilt consumer reference.
    site_frames: Vec<SiteFrame>,
}

/// One wrapper's published contract while its reconstructed tree is harvested.
#[derive(Clone)]
struct SiteFrame {
    completed: Option<Rc<TirSlotSchema>>,
    declaration_site: Option<TemplateSite>,
}

impl<T> LayoutWalk<T> {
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

    fn current_guard_chain(&self) -> Option<Vec<SlotKey>> {
        let mut path = self.guard?;
        let mut chain = Vec::new();
        loop {
            let node = &self.consumers.paths[path];
            chain.push(node.key);
            match node.parent {
                Some(parent) => path = parent,
                None => break,
            }
        }
        chain.reverse();
        Some(chain)
    }

    fn record_consumer(&mut self, schema: &TirSlotSchema<T>, key: SlotKey) {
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

    /// The authoritative receiver of a named key from the nearest active wrapper contract.
    ///
    /// WHAT: returns the innermost active completed receiver for `key`.
    /// WHY: structural occurrences inside a rebuilt wrapper can carry a different output
    ///      than the wrapper's published receiver, so recording the reconstructed output
    ///      would conflict with the wrapper's own contract.
    fn authoritative_receiver(&self, key: &SlotKey) -> Option<TirSlotReceivingType> {
        self.site_frames.iter().rev().find_map(|frame| {
            frame
                .completed
                .as_deref()
                .and_then(|schema| schema.receiving_type(key))
        })
    }

    /// Resolves the diagnostic site of a named occurrence from the active wrapper contracts.
    ///
    /// WHAT: prefers the nearest receiver site with source information, then that wrapper's
    ///       declaration site, and finally the occurrence's own fallback site.
    /// WHY: a nested wrapper rebuilt without published sites still labels the enclosing wrapper's
    ///      donor receiver, never the rebuilt consumer reference span.
    fn named_site(&self, key: &SlotKey, fallback: TemplateSite) -> TemplateSite {
        for frame in self.site_frames.iter().rev() {
            if let Some(completed) = frame.completed.as_deref()
                && let Some(receiving) = completed.receiving_type(key)
            {
                let site = receiving.site();
                if site.span.is_some() || site.owner.is_some() {
                    return site;
                }
            }
            if let Some(site) = frame.declaration_site
                && (site.span.is_some() || site.owner.is_some())
            {
                return site;
            }
        }
        fallback
    }
}

/// Records one harvested named occurrence, using the active wrapper contract when it owns the key.
///
/// WHAT: records the occurrence with its structural consumer flag, taking the output from the
///       active wrapper contract that owns the key, else from the structure, and the resolved
///       donor site.
/// WHY: structural occurrences reconstructed from a rebuilt wrapper can carry another output;
///      recording that output would conflict with the wrapper's own authoritative contract.
///      The flag stays structural: a guard is never a value occurrence, and treating it as one
///      would hide the guard ancestry of later guarded consumers. Value consumers selected away
///      by rebuild are merged from the completed contract afterwards.
fn record_harvested_named_key<T>(
    schema: &mut TirSlotSchema<T>,
    walk: &LayoutWalk<T>,
    key: &SlotKey,
    structural_output: T,
    node_span: Option<SourceSpan>,
    consumes_value: bool,
) where
    T: Copy + Eq + Hash + From<ConstructionOutput>,
{
    let fallback_site = TemplateSite {
        span: node_span,
        owner: None,
    };
    let output = walk
        .authoritative_receiver(key)
        .map_or(structural_output, |authoritative| {
            authoritative.output.into()
        });
    schema.record_key_at(
        key,
        output,
        walk.named_site(key, fallback_site),
        consumes_value,
    );
}

/// A typed loop head receives the body into its aggregate. Its wrapper
/// still contributes to the enclosing output, in both layout walks.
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
    walk: &mut LayoutWalk<T>,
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
                    layout
                        .schema
                        .record_key(&placeholder.key, output, node.span, true);

                    // A wrapper set applied at this placeholder is part of the slot's receiving
                    // interface. Its named slots are addressable by the enclosing application and
                    // every wrapper occurrence replays the routed named content; its default and
                    // positional slots stay owned by the wrapper's own loose fill.
                    collect_wrapper_named_slots(
                        store,
                        placeholder.child_wrapper_set,
                        &mut layout.schema,
                        walk,
                    )?;
                    collect_wrapper_named_slots(
                        store,
                        placeholder.applied_child_wrapper_set,
                        &mut layout.schema,
                        walk,
                    )?;
                }

                if layout.collect_placeholders {
                    layout.placeholders.push(TirSlotPlaceholderRef {
                        occurrence_id: placeholder.occurrence_id,
                        key: placeholder.key,
                        output,
                        default: placeholder.default,
                        child_wrapper_set: placeholder.child_wrapper_set,
                        applied_child_wrapper_set: placeholder.applied_child_wrapper_set,
                        skip_parent_child_wrappers: placeholder.skip_parent_child_wrappers,
                        span: node.span,
                    });
                }
            }
            Ok(())
        }

        TemplateIrNodeKind::ChildTemplate { reference, .. } => {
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

            // A fixed child occurrence keeps inherited decorators in its reference
            // context rather than in the child's structural root. Those decorators
            // receive the enclosing application's named content, so their named
            // occurrences are part of this tree's receiving interface.
            if layout.collect_schema {
                collect_reference_context_named_slots(
                    store,
                    reference.context,
                    &mut layout.schema,
                    walk,
                )?;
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
    walk: &mut LayoutWalk<T>,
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

    if layout.collect_schema {
        layout.schema.has_child_wrapper_contexts |=
            child_template.conditional_child_wrapper_set.is_some();
        collect_wrapper_named_slots(
            store,
            child_template.conditional_child_wrapper_set,
            &mut layout.schema,
            walk,
        )?;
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

/// Records the named slot targets declared by a wrapper set attached to a placeholder.
///
/// WHAT: for every wrapper reference in the set, adds the named slots reachable from
///       that reference's exact tree and inherited overlay contexts, including named
///       slots of wrappers attached to its own placeholders.
/// WHY: routing accepts a name only when some receiving occurrence can consume it.
///      The wrapper application created for this placeholder's contributions is that
///      occurrence, so excluding its names would reject an insert the composition can
///      deliver. Default and positional slots are deliberately excluded: the wrapper's
///      loose fill already supplies them and the enclosing application cannot address
///      them without duplicating child content.
fn collect_wrapper_named_slots<T>(
    store: &TemplateIrStore,
    wrapper_set_id: Option<TemplateWrapperSetId>,
    schema: &mut TirSlotSchema<T>,
    walk: &mut LayoutWalk<T>,
) -> Result<(), InfrastructureFailure>
where
    T: Copy + Eq + Hash + From<ConstructionOutput>,
{
    let Some(wrapper_set_id) = wrapper_set_id else {
        return Ok(());
    };
    let wrapper_set = store.get_wrapper_set(wrapper_set_id).ok_or_else(|| {
        layout_error(format!(
            "TIR slot layout found a missing wrapper set {wrapper_set_id}."
        ))
    })?;

    for wrapper in &wrapper_set.wrappers {
        collect_wrapper_reference_named_slots(store, *wrapper, None, schema, walk)?;
    }

    Ok(())
}

/// Records the named slots reachable through one exact wrapper reference.
///
/// The identity includes the reference's overlay context and effective receiving output.
fn collect_wrapper_reference_named_slots<T>(
    store: &TemplateIrStore,
    reference: TemplateWrapperReference,
    inherited_output: Option<T>,
    schema: &mut TirSlotSchema<T>,
    walk: &mut LayoutWalk<T>,
) -> Result<(), InfrastructureFailure>
where
    T: Copy + Eq + Hash + From<ConstructionOutput>,
{
    let Some(wrapper) = store.get_template(reference.root) else {
        return Err(layout_error(format!(
            "TIR slot layout found wrapper template {} missing from the store.",
            reference.root
        )));
    };
    let output = inherited_output.unwrap_or(wrapper.output.into());

    if template_has_runtime_slot_plan(wrapper) {
        return Ok(());
    }
    // An unguarded visit covers every stricter path. Record the exact
    // visit before testing recursion: sibling guards have distinct paths.
    if walk.guard.is_some() && walk.visited.contains(&(reference, output, None)) {
        return Ok(());
    }
    if !walk.visited.insert((reference, output, walk.guard)) {
        return Ok(());
    }
    if walk.guard.is_some() && !walk.active_guarded.insert((reference, output)) {
        return Ok(());
    }

    let own_completed = store
        .completed_slot_schema(reference.root, reference.context)
        .cloned();
    walk.site_frames.push(SiteFrame {
        completed: own_completed.clone(),
        declaration_site: wrapper.declaration_site,
    });
    let result = collect_harvested_wrapper(
        store,
        reference,
        wrapper,
        output,
        schema,
        walk,
        own_completed.as_deref(),
    );
    walk.site_frames.pop();
    if walk.guard.is_some() {
        walk.active_guarded.remove(&(reference, output));
    }
    result
}

/// Harvests one wrapper's reference context, conditional wrappers and structural named slots.
///
/// WHAT: runs the structural collection and then merges the wrapper's complete named contract.
/// WHY: the caller owns the active site frame so every nested harvest sees the wrapper's
///      authoritative receiver sites even when the wrapper's tree was rebuilt without its own.
fn collect_harvested_wrapper<T>(
    store: &TemplateIrStore,
    reference: TemplateWrapperReference,
    wrapper: &TemplateIr,
    output: T,
    schema: &mut TirSlotSchema<T>,
    walk: &mut LayoutWalk<T>,
    completed: Option<&TirSlotSchema>,
) -> Result<(), InfrastructureFailure>
where
    T: Copy + Eq + Hash + From<ConstructionOutput>,
{
    collect_reference_context_named_slots(store, reference.context, schema, walk)?;
    collect_wrapper_named_slots(store, wrapper.conditional_child_wrapper_set, schema, walk)?;
    let mut visiting_nodes = FxHashSet::default();
    collect_named_slots_from_node(
        store,
        wrapper.root,
        output,
        schema,
        &mut visiting_nodes,
        walk,
    )?;
    if let Some(completed) = completed {
        merge_completed_named_receivers(schema, completed, walk);
    }
    Ok(())
}

/// Merges a harvested wrapper's completed named receiver contracts into the enclosing schema.
///
/// WHAT: records each named receiver's output, value-consumer flag and resolved donor site as an
///       occurrence in the enclosing harvest, then folds its authored replay condition into the
///       enclosing guard ancestry under the active guard chain. Conflicts stay checked against
///       existing occurrences.
/// WHY: selected-away value occurrences and guard-only rebuilt nodes can hide a receiver's
///      published contract, replay ancestry or donor site; an enclosing application must still
///      consume, replay and label that named slot as the local twin does. Sites missing from a
///      nested wrapper's own rebuilt contract fall back to the enclosing wrapper's published
///      receiver site.
fn merge_completed_named_receivers<T>(
    schema: &mut TirSlotSchema<T>,
    completed: &TirSlotSchema,
    walk: &mut LayoutWalk<T>,
) where
    T: Copy + Eq + Hash + From<ConstructionOutput>,
{
    let mut receivers = completed
        .keys
        .iter()
        .filter(|(key, _)| matches!(key, SlotKey::Named(_)))
        .map(|(key, receiving)| (key, *receiving))
        .collect::<Vec<_>>();
    receivers.sort_unstable_by_key(|(key, _)| match key {
        SlotKey::Named(name) => name.index(),
        _ => 0,
    });
    let enclosing_guard = walk.current_guard_chain();
    for (key, receiving) in receivers {
        if receiving.consumes_value {
            let receiver_condition = completed.receiver_replay_condition(key);
            merge_receiver_replay_condition(
                schema,
                &mut walk.consumers,
                *key,
                enclosing_guard.as_deref(),
                receiver_condition.as_deref(),
            );
        }
        schema.record_key_at(
            key,
            receiving.output.into(),
            walk.named_site(key, receiving.site()),
            receiving.consumes_value,
        );
    }
}

/// Folds one wrapper receiver's replay condition into the enclosing walk's guard ancestry.
///
/// WHAT: prefixes the active enclosing guard chain onto every authored receiver chain, or records
///       the enclosing guard chain alone for an unconditional receiver. An unconditional
///       occurrence in the enclosing schema wins over guarded ones, matching structural walk
///       order. An already guarded value consumer keeps its chains and gains the new ones.
/// WHY: the merged receiver stands for occurrences the rebuilt wrapper no longer contains, so
///      the enclosing schema must replay under the same combined guard presences as a local twin.
fn merge_receiver_replay_condition<T>(
    schema: &TirSlotSchema<T>,
    consumers: &mut GuardedConsumers,
    key: SlotKey,
    enclosing_guard: Option<&[SlotKey]>,
    receiver_condition: Option<&[Vec<SlotKey>]>,
) {
    let condition = match (enclosing_guard, receiver_condition) {
        (None, None) => None,
        (Some(guard), None) => Some(vec![guard.to_vec()]),
        (None, Some(chains)) => Some(chains.to_vec()),
        (Some(guard), Some(chains)) => Some(
            chains
                .iter()
                .map(|chain| guard.iter().chain(chain).copied().collect())
                .collect(),
        ),
    };
    match condition {
        None => {
            consumers.by_key.remove(&key);
        }
        Some(chains) => {
            let unconditional = schema
                .keys
                .get(&key)
                .is_some_and(|entry| entry.consumes_value)
                && !consumers.by_key.contains_key(&key);
            if unconditional {
                return;
            }
            let indices = chains
                .iter()
                .filter_map(|chain| consumers.push_chain(chain))
                .collect::<Vec<_>>();
            consumers.by_key.entry(key).or_default().extend(indices);
        }
    }
}

/// Records named slots of wrapper sets inherited at a reference's fixed-child occurrences.
///
/// WHAT: reads the reference's wrapper-context overlay, records that an applicable
///       inherited set exists, and adds the named schema of every inherited set that
///       still applies at its occurrence.
/// WHY: nested `$before`/`$after` values keep their decorators in these overlays.
///      The enclosing named fill resolves into the same sets, so their named
///      occurrences are addressable even though no structural node in the referenced
///      template declares them. Only named targets are collected: the fixed child owns
///      the inherited wrappers' default and positional insertion points. The recorded
///      presence lets runtime slot planning skip marker construction and context
///      fills when no occurrence can consume them.
fn collect_reference_context_named_slots<T>(
    store: &TemplateIrStore,
    context: TemplateViewContext,
    schema: &mut TirSlotSchema<T>,
    walk: &mut LayoutWalk<T>,
) -> Result<(), InfrastructureFailure>
where
    T: Copy + Eq + Hash + From<ConstructionOutput>,
{
    let Some(overlay_id) = context.wrapper_context else {
        return Ok(());
    };
    let overlay = store.wrapper_context_overlay(overlay_id).ok_or_else(|| {
        layout_error(format!(
            "TIR slot layout found a missing wrapper-context overlay {overlay_id:?}."
        ))
    })?;

    for (_, wrapper_context) in &overlay.contexts {
        // `$fresh` suppresses the inherited set at this occurrence, so its names are
        // not addressable through this reference even if a stale set id is present.
        if wrapper_context.skip_parent_child_wrappers {
            continue;
        }

        // An applicable inherited set means this reference has decorator state that
        // only an overlay fill can resolve. Record the fact even when the set's
        // wrappers declare no names: a named contribution can still be replayed by a
        // nested wrapper in the same reference tree, and the planner cannot inspect
        // that tree again after handoff.
        if wrapper_context.inherited_wrapper_set.is_some() {
            schema.has_child_wrapper_contexts = true;
        }

        collect_wrapper_named_slots(store, wrapper_context.inherited_wrapper_set, schema, walk)?;
    }

    Ok(())
}

fn collect_named_slots_from_node<T>(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
    output: T,
    schema: &mut TirSlotSchema<T>,
    visiting_nodes: &mut FxHashSet<TemplateIrNodeId>,
    walk: &mut LayoutWalk<T>,
) -> Result<(), InfrastructureFailure>
where
    T: Copy + Eq + Hash + From<ConstructionOutput>,
{
    if !visiting_nodes.insert(node_id) {
        return Err(layout_error(format!(
            "TIR slot layout encountered a node cycle at {node_id:?} while collecting wrapper named slots."
        )));
    }

    let Some(node) = store.get_node(node_id) else {
        visiting_nodes.remove(&node_id);
        return Err(layout_error(format!(
            "TIR slot layout requested missing node {node_id} while collecting wrapper named slots."
        )));
    };

    let result = match &node.kind {
        TemplateIrNodeKind::Sequence { children } => {
            for child_id in children {
                collect_named_slots_from_node(
                    store,
                    *child_id,
                    output,
                    schema,
                    visiting_nodes,
                    walk,
                )?;
            }
            Ok(())
        }

        TemplateIrNodeKind::SuppliedGuard { key, body } => {
            // Named-only expansion leaves loose guards to the decorated child.
            let named = matches!(key, SlotKey::Named(_));
            if named {
                record_harvested_named_key(schema, walk, key, output, node.span, false);
                walk.enter_guard(*key);
            }
            collect_named_slots_from_node(store, *body, output, schema, visiting_nodes, walk)?;
            if named {
                walk.leave_guard()?;
            }
            Ok(())
        }

        TemplateIrNodeKind::Slot { placeholder } => {
            if !placeholder.closed {
                if matches!(placeholder.key, SlotKey::Named(_)) {
                    walk.record_consumer(schema, placeholder.key);
                    record_harvested_named_key(
                        schema,
                        walk,
                        &placeholder.key,
                        output,
                        node.span,
                        true,
                    );
                }
                collect_wrapper_named_slots(store, placeholder.child_wrapper_set, schema, walk)?;
                collect_wrapper_named_slots(
                    store,
                    placeholder.applied_child_wrapper_set,
                    schema,
                    walk,
                )?;
            }
            Ok(())
        }

        TemplateIrNodeKind::ChildTemplate { reference, .. } => {
            collect_wrapper_reference_named_slots(
                store,
                TemplateWrapperReference::new(reference.root, reference.phase, reference.context),
                node.inherits_slot_contract.then_some(output),
                schema,
                walk,
            )
        }
        TemplateIrNodeKind::Conditional { .. }
        | TemplateIrNodeKind::Loop { .. }
        | TemplateIrNodeKind::RetainedNumericIntake(_) => {
            for (root, receiving) in control_slot_roots(store, &node.kind, output) {
                collect_named_slots_from_node(
                    store,
                    root,
                    receiving,
                    schema,
                    visiting_nodes,
                    walk,
                )?;
            }
            Ok(())
        }

        _ => Ok(()),
    };

    visiting_nodes.remove(&node_id);
    result
}
