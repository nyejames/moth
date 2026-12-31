//! Module-local folded values.
//!
//! WHAT: owns the compact value graph and module-constant rows produced for one AST module after
//! constant evaluation. The graph is the only folded-value representation retained across the
//! AST finalisation boundary. Public projection and HIR use its borrowed postorder visitor.
//! WHY: stable scalar and aggregate facts belong in one indexed store so each consumer reads
//! the same resolved values without reconstructing declaration trees.
//!
//! The store is module-local. Its IDs and rows must never enter a cross-module
//! interface. Public projection converts them to [`PublicFoldedValue`] before publication.

use crate::compiler_frontend::ast::const_eval::{
    ConstBudgetCategory, ConstBudgetExhaustion, ConstBudgetUnit,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    CoercionOperation, ConstructorFieldView, ExprId, ExpressionOperationView, ExpressionView,
    MapEntry,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::module_ast::environment::declaration_table::{
    ResolvedConstantSet, TopLevelDeclarationTable,
};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{StoredTemplateKind, Template};
use crate::compiler_frontend::ast::templates::template_control_flow::BindingTest;
use crate::compiler_frontend::ast::templates::template_folding::TemplateWorkBudget;
use crate::compiler_frontend::ast::templates::tir::{ConstructionOutput, TirSlotSchema};
use crate::compiler_frontend::compiler_errors::{InfrastructureErrors, InfrastructureFailure};
use crate::compiler_frontend::compiler_messages::AstCapacityResource;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    templates, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{CompilerStage, InvalidTemplateStructureReason};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::number::NumberValue;
use crate::compiler_frontend::folded_template::{
    ConstTemplatePattern, LocalLeaves, LocalTemplateSites, SlotReceiver, TemplatePatternKind,
    TemplatePiece,
};
use crate::compiler_frontend::folded_value::FoldedSite;
use crate::compiler_frontend::module_compilation::ConstExecutionLimits;
use crate::compiler_frontend::paths::module_resources::ResourceId;
use crate::compiler_frontend::source::FrozenIdentityHandle;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::FixedScalarValue;
use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::{Rc, Weak};
use std::sync::Arc;

#[cfg(test)]
#[path = "tests/store_tests.rs"]
mod tests;

fn checked_const_value_index(
    prefix: usize,
    offset: usize,
    span: Option<SourceSpan>,
) -> Result<u32, DiagnosticDraft> {
    prefix
        .checked_add(offset)
        .and_then(|index| u32::try_from(index).ok())
        .ok_or_else(|| {
            token_lexical::compiler_capacity_exceeded(AstCapacityResource::ConstValues, span)
        })
}

/// Dense identity for one node in a module's folded-value graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ConstValueId(u32);

impl ConstValueId {
    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }
}

/// Compact authored module-constant row.
///
/// WHAT: pairs one module constant's defining path with the folded value the store owns for it,
/// in declaration-table order.  The declaration table remains the source declaration owner.
/// WHY: every consumer - config extraction, public projection, HIR, generated materialisation -
/// joins a module constant by its exact defining `PathId`, so the path is the row key.
#[derive(Clone, Debug)]
struct ConstValueRow {
    path: PathId,
    value: ConstValueId,
}

/// A template result supplied by the AST finalization owner.
///
/// WHAT: keeps exact TIR classification and folding in finalization while the store owns the
/// resulting neutral value.  The callback is invoked with the original template reference, so
/// callers cannot classify a template from a reconstructed or flattened shape.
pub(crate) enum ConstTemplateValue {
    /// A renderable template's fully folded string, plain text or structural pieces.
    ///
    /// WHAT: the same [`ConstStringValue`] an ordinary folded string stores, so a
    /// piece-bearing template fold stays structural exactly like a file-value constant.
    Folded {
        value: ConstStringValue,
        provenance: SyntheticInterfaceProvenance,
    },
    Local {
        output: ConstructionOutput,
        schema: Rc<TirSlotSchema>,
        kind: ConstValueKind,
        pattern: Box<ConstTemplatePattern<LocalLeaves>>,
        sites: Box<LocalTemplateSites>,
        check_charge: Option<ConstMemoryCharge>,
        /// What the published pattern depends on, which its authored expression may not.
        provenance: SyntheticInterfaceProvenance,
    },
    Portable {
        template: Box<ConstTemplatePattern<LocalLeaves>>,
        sites: Box<LocalTemplateSites>,
        check_charge: Option<ConstMemoryCharge>,
        kind: ConstValueKind,
        /// The template's folded string when finalization produced one; structural pieces
        /// stay intact until a consumer can represent them.
        folded: Option<ConstStringValue>,
        provenance: SyntheticInterfaceProvenance,
    },
}

/// The eager reducer may already have published a nested ordered value.
pub(crate) enum StagedTemplateValue {
    Template(ConstTemplateValue),
    Existing(ConstValueId),
}

/// User-facing or infrastructure failure while constructing the module store.
#[derive(Debug)]
pub(crate) enum ConstValueStoreError {
    Diagnostic(DiagnosticDraft),
    Infrastructure(Box<InfrastructureErrors>),
}

impl From<DiagnosticDraft> for ConstValueStoreError {
    fn from(diagnostic: DiagnosticDraft) -> Self {
        Self::Diagnostic(diagnostic)
    }
}

impl From<InfrastructureFailure> for ConstValueStoreError {
    fn from(error: InfrastructureFailure) -> Self {
        Self::Infrastructure(error.into())
    }
}

impl From<TemplateError> for ConstValueStoreError {
    fn from(error: TemplateError) -> Self {
        match error {
            TemplateError::Diagnostic(diagnostic)
            | TemplateError::NonConstantReferenceInConstant(diagnostic) => {
                Self::Diagnostic(diagnostic)
            }
            TemplateError::Diagnostics(_) => {
                TemplateError::unlowered_statement_diagnostics().into()
            }
            TemplateError::Budget(exhaustion) => Self::Diagnostic(exhaustion.into_diagnostic()),
            TemplateError::DeferredConstruction(_) | TemplateError::DirectiveOperand(_) => {
                TemplateError::unlowered_construction().into()
            }
            TemplateError::Infrastructure(error) => Self::Infrastructure(error),
        }
    }
}

/// Canonical content metadata used by owned projection and HIR.
///
/// Occurrence-specific failure and access facts remain on expression rows.
#[derive(Clone, Debug)]
pub(crate) struct ConstValueMetadata {
    pub(crate) type_id: TypeId,
    pub(crate) value_mode: ValueMode,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) contains_regular_division: bool,
    pub(crate) synthetic_interface_provenance: SyntheticInterfaceProvenance,
    pub(crate) value_kind: ConstValueKind,
}

impl ConstValueMetadata {
    pub(crate) fn resolved(
        type_id: TypeId,
        span: Option<SourceSpan>,
        value_mode: ValueMode,
    ) -> Self {
        Self {
            type_id,
            span,
            value_mode,
            contains_regular_division: false,
            synthetic_interface_provenance: SyntheticInterfaceProvenance::empty(),
            value_kind: ConstValueKind::Literal,
        }
    }

    /// Metadata for one use of a shared constant. Returns `None` when the use adds no provenance
    /// members, so the stored value is reused unchanged.
    ///
    /// WHY: one stored constant serves every use, but each use's synthetic provenance must still
    /// reach the value it resolves to, as a folded result did in the baseline.
    pub(crate) fn with_occurrence_provenance(
        &self,
        occurrence: &SyntheticInterfaceProvenance,
    ) -> Option<Self> {
        if occurrence.is_subset_of(&self.synthetic_interface_provenance) {
            return None;
        }
        Some(Self {
            synthetic_interface_provenance: self.synthetic_interface_provenance.union(occurrence),
            ..*self
        })
    }
}

/// A named field in a folded record or choice payload.
///
/// WHAT: keeps authored field order and the folded value id.
///
/// Public folded values remain location-free; exact source spans are retained on the value
/// metadata where they are available.
#[derive(Clone, Debug)]
pub(crate) struct ConstValueField {
    pub(crate) name: PathId,
    pub(crate) value: ConstValueId,
}

/// A folded `String` value: plain text or an ordered sequence of structural pieces.
///
/// WHAT: the value graph's representation of every folded `String`. Plain-text values keep the
/// compact fast path and never allocate a piece vector - authored slices and folds that emit
/// only text land there - while folds whose output carries structural pieces produce the
/// `Pieces` form, where resource origins and the site root stay structural instead of being
/// rendered to URL text at fold time.
/// WHY: a resource-bearing `String` is an ordinary `String` at the language level, so its
/// structure must survive folding until the builder resolves each piece's URL context.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ConstStringValue {
    Text(StringId),
    Pieces(Vec<ConstStringPiece>),
}

/// One structural piece of a folded `String`. An anchor's depth counts HTML text escapes
/// to apply once its URL is known, without changing the anchor's identity.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ConstStringPiece {
    /// A literal text run inside a piece-bearing value.
    ///
    /// WHAT: the compact interned form an ordinary folded string keeps for plain runs.
    /// WHY: each run's position among the structural pieces around it must survive fold,
    /// projection and handoff until the builder resolves every piece's URL context.
    Text(StringId),

    /// One resource origin interned in the module resource table.
    Resource(ResourceId, u32),

    /// A checked link to a generated output, as its canonical target such as `/blog::hello`.
    GeneratedLink(StringId, u32),

    /// The site root, rendered with the consuming artefact's project-origin policy.
    SiteRoot(u32),
}

/// Byte position in a compact text value. Resource pieces have no observable character width.
#[derive(Default)]
pub(crate) struct ConstTextCursor {
    piece: usize,
    offset: usize,
}

pub(crate) struct ConstTextScalar {
    pub(crate) piece: usize,
    pub(crate) text: StringId,
    pub(crate) offset: usize,
    pub(crate) character: char,
}

pub(crate) struct DeferredTextPiece;

impl ConstTextCursor {
    pub(crate) fn next(
        &mut self,
        value: &ConstStringValue,
        strings: &StringTable,
    ) -> Result<Option<ConstTextScalar>, DeferredTextPiece> {
        loop {
            let text = match value {
                ConstStringValue::Text(text) => *text,
                ConstStringValue::Pieces(parts) => match parts.get(self.piece) {
                    Some(ConstStringPiece::Text(text)) => *text,
                    Some(
                        ConstStringPiece::Resource(..)
                        | ConstStringPiece::SiteRoot(_)
                        | ConstStringPiece::GeneratedLink(..),
                    ) => {
                        return Err(DeferredTextPiece);
                    }
                    None => return Ok(None),
                },
            };
            if let Some(character) = strings.resolve(text)[self.offset..].chars().next() {
                let selected = ConstTextScalar {
                    piece: self.piece,
                    text,
                    offset: self.offset,
                    character,
                };
                self.offset += character.len_utf8();
                return Ok(Some(selected));
            }
            if matches!(value, ConstStringValue::Text(_)) {
                return Ok(None);
            }
            self.piece += 1;
            self.offset = 0;
        }
    }
}

/// Seek between scalar indices in a concrete UTF-8 string without rescanning from its start.
/// The cursor is relative to one immutable text snapshot.
#[derive(Default)]
pub(crate) struct PlainTextCursor {
    index: usize,
    offset: usize,
}

impl PlainTextCursor {
    pub(crate) fn distance_to(&self, index: usize) -> usize {
        self.index.abs_diff(index)
    }

    pub(crate) fn seek(&mut self, text: &str, index: usize) -> Option<char> {
        while self.index < index {
            self.offset += text[self.offset..].chars().next()?.len_utf8();
            self.index += 1;
        }
        while self.index > index {
            self.offset -= text[..self.offset].chars().next_back()?.len_utf8();
            self.index -= 1;
        }
        text[self.offset..].chars().next()
    }
}

/// Payload variants stored in the module-local value graph.
#[derive(Clone, Debug)]
pub(crate) enum ConstValuePayload {
    /// One exact arbitrary-precision decimal value, retaining its canonical scale.
    Number(NumberValue),
    /// One materialised fixed-width scalar or `Byte` value with exact-bit identity.
    FixedScalar(FixedScalarValue),
    Bool(bool),
    Char(char),
    String(ConstStringValue),
    Collection(Vec<ConstValueId>),
    /// Insertion-ordered entries. Source key validation has already rejected duplicate keys.
    Map(Vec<MapEntry<ConstValueId>>),
    Record(Vec<ConstValueField>),
    Choice {
        nominal_path: PathId,
        tag: usize,
        fields: Vec<ConstValueField>,
    },
    Range {
        start: ConstValueId,
        end: ConstValueId,
    },
    Coerced(ConstValueId),
    OptionSome(ConstValueId),
    OptionNone,
    Template {
        template: StoredConstTemplate,
        folded: Option<ConstStringValue>,
    },
}

/// Composition metadata stays in the template carrier.
///
/// WHAT: `Portable` keeps a pattern that every consumer rebuilds. `Local` also keeps the selected
///       authored construction and its completed schema for same-module application.
/// WHY: a same-module typed wrapper retains its declaration's proven TIR, while every module
///      boundary reads the one pattern shape.
#[derive(Clone, Debug)]
pub(crate) enum StoredConstTemplate {
    Portable {
        pattern: Box<ConstTemplatePattern<LocalLeaves>>,
        // A same-module insert still has typed interpolation boundaries.
        authored_insert: Option<ExprId>,
        /// `None` when no declaration site survives, as in a generated capture.
        sites: Option<Box<LocalTemplateSites>>,
    },
    Local {
        output: ConstructionOutput,
        schema: Rc<TirSlotSchema>,
        authored: ExprId,
        pattern: Box<ConstTemplatePattern<LocalLeaves>>,
        sites: Box<LocalTemplateSites>,
    },
}

impl StoredConstTemplate {
    /// The published pattern every module boundary reads.
    pub(crate) fn pattern(&self) -> &ConstTemplatePattern<LocalLeaves> {
        match self {
            Self::Portable { pattern, .. } => pattern,
            Self::Local { pattern, .. } => pattern,
        }
    }

    /// Where the pattern and its receivers were declared.
    pub(crate) fn sites(&self) -> Option<&LocalTemplateSites> {
        match self {
            Self::Portable { sites, .. } => sites.as_deref(),
            Self::Local { sites, .. } => Some(sites),
        }
    }

    pub(crate) fn kind(&self) -> StoredTemplateKind {
        match self.pattern().kind {
            TemplatePatternKind::Wrapper => StoredTemplateKind::OpenWrapper,
            TemplatePatternKind::SlotInsert(_) => StoredTemplateKind::Insert,
        }
    }
}

impl ConstValuePayload {
    pub(super) fn has_live_allocation(&self) -> bool {
        matches!(
            self,
            Self::String(_)
                | Self::Collection(_)
                | Self::Map(_)
                | Self::Record(_)
                | Self::Choice { .. }
                | Self::Coerced(_)
                | Self::OptionSome(_)
        )
    }
}

/// One value node and its preserved source/semantic metadata.
#[derive(Clone, Debug)]
pub(crate) struct ConstValue {
    pub(crate) metadata: ConstValueMetadata,
    payload: Option<ConstValuePayload>,
    shared_allocation: Option<ConstValueId>,
    structural: StoredTemplateVerdict,
    // One-based, local to the store. A local span can name the original row it was
    // copied from. Only a row without a local span can index the foreign site table.
    site_index: Option<NonZeroU32>,
}

const _: () = assert!(
    std::mem::size_of::<ConstValue>() == 120,
    "the const memory budget charges this row per stored value; growing it needs a measured reason"
);

impl ConstValue {
    fn donor_site(&self) -> Option<NonZeroU32> {
        self.metadata
            .span
            .is_none()
            .then_some(self.site_index)
            .flatten()
    }

    /// A callee can add provenance to a caller's value without authoring its span.
    /// Always keep the original prefix row, not a chain of intermediate copies.
    fn copied_site_index(&self, source: ConstValueId) -> Option<NonZeroU32> {
        self.site_index.or_else(|| {
            self.metadata
                .span
                .map(|_| NonZeroU32::new(source.0 + 1).expect("a copy follows its source row"))
        })
    }

    fn authored_since(&self, first: usize) -> bool {
        self.metadata.span.is_some()
            && self
                .site_index
                .is_none_or(|index| index.get() as usize > first)
    }

    /// A published allocation's identity belongs to its owned payload row.
    /// Retained edges and provenance copies carry that identity without changing the definition.
    fn owned(
        id: ConstValueId,
        metadata: ConstValueMetadata,
        payload: ConstValuePayload,
        child: impl Fn(ConstValueId) -> StoredTemplateVerdict,
    ) -> Self {
        let structural = StoredTemplateVerdict::classify(&payload, child);
        Self {
            metadata,
            shared_allocation: payload.has_live_allocation().then_some(id),
            site_index: None,
            payload: Some(payload),
            structural,
        }
    }

    /// A new occurrence clones only an ordinary owned payload, not a shared allocation.
    pub(crate) fn payload_for_occurrence_copy(&self) -> Option<&ConstValuePayload> {
        if self.shared_allocation.is_some() {
            return None;
        }
        self.payload.as_ref()
    }
}

/// A projection may select a member of a structural record, but may not use a helper
/// itself as a receiver. Both queries use the child-before-parent value graph.
#[derive(Clone, Copy, Debug, Default)]
struct StoredTemplateVerdict {
    direct: Option<StoredTemplateKind>,
    contained: Option<StoredTemplateKind>,
}

impl StoredTemplateVerdict {
    fn classify(payload: &ConstValuePayload, child: impl Fn(ConstValueId) -> Self) -> Self {
        match payload {
            ConstValuePayload::Template { template, .. } => {
                let kind = template.kind();
                Self {
                    direct: Some(kind),
                    contained: Some(kind),
                }
            }
            ConstValuePayload::Coerced(inner) | ConstValuePayload::OptionSome(inner) => {
                child(*inner)
            }
            _ => {
                let mut verdict = Self::default();
                let _ = try_visit_payload_children(payload, |id| {
                    verdict.contained = verdict.contained.or(child(id).contained);
                    if verdict.contained.is_some() {
                        Err(())
                    } else {
                        Ok(())
                    }
                });
                verdict
            }
        }
    }
}

/// Borrowed postorder shape passed to public and HIR consumers.
///
/// The store owns recursion.  Consumers only map this already traversed shape to their own
/// boundary vocabulary, so they cannot independently walk and reinterpret AST expressions.
pub(crate) enum ConstValueVisit<'a, T> {
    /// Borrowed exact decimal leaf; visitors clone only when ownership crosses their boundary.
    Number(&'a NumberValue),
    FixedScalar(FixedScalarValue),
    Bool(bool),
    Char(char),
    String(&'a ConstStringValue),
    Collection(Vec<T>),
    Map(Vec<MapEntry<T>>),
    Record(Vec<ConstValueFieldVisit<'a, T>>),
    Choice {
        tag: usize,
        fields: Vec<ConstValueFieldVisit<'a, T>>,
    },
    Range {
        start: T,
        end: T,
    },
    Coerced(T),
    OptionSome(T),
    OptionNone,
    Template {
        template: &'a StoredConstTemplate,
        folded: Option<&'a ConstStringValue>,
    },
}

/// One authored occurrence in a graph fold. Indices are local to this fold.
pub(crate) enum ConstValueGraphVisit<'a, T> {
    Value {
        visit: ConstValueVisit<'a, T>,
        definition: Option<usize>,
        coerced_inner_type: Option<TypeId>,
    },
    Reference(usize),
}

enum AllocationFoldState {
    Once,
    Repeated,
    Visiting(usize),
    Complete(usize),
}

/// One module-constant row, borrowed together with the metadata it is guaranteed to have.
pub(crate) struct ConstValueRowView<'a> {
    pub(crate) path: &'a PathId,
    pub(crate) id: ConstValueId,
    pub(crate) metadata: &'a ConstValueMetadata,
}

/// One folded field visited with the semantic type of its value node.
///
/// WHAT: pairs the authored field name with the value's store metadata `TypeId` so public
/// projection can project each field's canonical identity without a second lookup.
pub(crate) struct ConstValueFieldVisit<'a, T> {
    pub(crate) name: &'a PathId,
    pub(crate) type_id: TypeId,
    pub(crate) value: T,
}

/// Compiler-owned aggregate work and allocation meter for const execution.
///
/// WHAT: one module-scoped accounting object shared by required const execution attempts.
/// WHY: per-attempt limits alone let a module with many call sites multiply the allowed work.
///      The store owns this meter so all evaluation entry points share one aggregate safeguard.
#[derive(Clone, Debug, Default)]
pub(crate) struct ConstExecutionMeter {
    #[cfg(test)]
    pub(crate) entered_calls: usize,
    /// Parser re-entries that resumed a retained directive frame while preparing this module.
    #[cfg(test)]
    pub(crate) declaration_wait_resumptions: usize,
    pub(crate) steps: usize,
    pub(crate) retained_values: usize,
    pub(crate) retained_memory_bytes: usize,
    pub(crate) limits: ConstExecutionLimits,
}

impl ConstExecutionMeter {
    /// Charge one bounded work step to an attempt and the module aggregate.
    ///
    /// WHAT: increments the attempt counter and the aggregate counter in that order, then checks
    ///       the attempt ceiling before the aggregate one.
    /// WHY: executor frames and bounded template-fold iterations are the same work. One primitive
    ///      keeps their counters, limits and refusal shape identical across both subsystems.
    pub(crate) fn charge_step(
        &mut self,
        attempt_steps: &Cell<usize>,
        span: Option<SourceSpan>,
    ) -> Result<(), ConstBudgetExhaustion> {
        self.charge_steps(attempt_steps, span, 1)
    }

    pub(crate) fn charge_steps(
        &mut self,
        attempt_steps: &Cell<usize>,
        span: Option<SourceSpan>,
        count: usize,
    ) -> Result<(), ConstBudgetExhaustion> {
        let steps = attempt_steps.get().saturating_add(count);
        attempt_steps.set(steps);
        self.steps = self.steps.saturating_add(count);
        if steps > self.limits.max_attempt_steps {
            return Err(Self::work_limit_exhaustion(
                self.limits.max_attempt_steps,
                span,
            ));
        }
        if self.steps > self.limits.max_total_steps {
            return Err(Self::work_limit_exhaustion(
                self.limits.max_total_steps,
                span,
            ));
        }
        Ok(())
    }

    fn work_limit_exhaustion(limit: usize, span: Option<SourceSpan>) -> ConstBudgetExhaustion {
        ConstBudgetExhaustion {
            category: ConstBudgetCategory::Work,
            unit: ConstBudgetUnit::Steps,
            limit: limit as u64,
            setting: Some("const_work_limit"),
            span,
            span_owner: None,
            call_chain: Vec::new(),
        }
    }
}

/// Shared by the executor, bounded template folds and owned scratch for one attempt.
#[derive(Debug, Default)]
pub(crate) struct ConstAttemptCounters {
    pub(crate) steps: Cell<usize>,
    pub(crate) memory_bytes: Cell<usize>,
}

/// Bytes already charged to the module and, while it lives, their originating attempt.
#[derive(Debug)]
pub(crate) struct ConstMemoryCharge {
    meter: Rc<RefCell<ConstExecutionMeter>>,
    attempt: Weak<ConstAttemptCounters>,
    bytes: usize,
}

impl ConstMemoryCharge {
    pub(crate) fn new(
        meter: &Rc<RefCell<ConstExecutionMeter>>,
        attempt: &Rc<ConstAttemptCounters>,
        bytes: usize,
    ) -> Self {
        Self {
            meter: Rc::clone(meter),
            attempt: Rc::downgrade(attempt),
            bytes,
        }
    }

    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    pub(crate) fn attempt_bytes(&self, attempt: &Rc<ConstAttemptCounters>) -> usize {
        if std::ptr::eq(self.attempt.as_ptr(), Rc::as_ptr(attempt)) {
            self.bytes
        } else {
            0
        }
    }

    pub(crate) fn set_bytes(&mut self, bytes: usize) {
        self.bytes = bytes;
    }

    pub(super) fn release_to(&mut self, bytes: usize) {
        let released = self.bytes - bytes;
        if released != 0 {
            if let Some(attempt) = self.attempt.upgrade() {
                attempt
                    .memory_bytes
                    .set(attempt.memory_bytes.get() - released);
            }
            self.meter.borrow_mut().retained_memory_bytes -= released;
            self.bytes = bytes;
        }
    }
}

impl Drop for ConstMemoryCharge {
    fn drop(&mut self) {
        self.release_to(0);
    }
}

#[derive(Clone, Copy, Debug)]
struct FoldedBinding {
    value: ConstValueId,
    /// Allocations below this index already existed when the local initialiser began.
    first_local_definition: Option<usize>,
}

/// The one module-local folded-value authority.
#[derive(Debug, Default)]
pub(crate) struct ConstValueStore {
    values: Vec<ConstValue>,
    donor_sites: Vec<FoldedSite>,
    rows: Vec<ConstValueRow>,
    values_by_path: FxHashMap<PathId, FoldedBinding>,
    execution_meter: Rc<RefCell<ConstExecutionMeter>>,
    // Only spare charged by budgeted publication; occupied rows are charged separately.
    row_spare: Option<ConstMemoryCharge>,
    donor_site_spare: Option<ConstMemoryCharge>,
}

impl Clone for ConstValueStore {
    fn clone(&self) -> Self {
        Self {
            values: self.values.clone(),
            donor_sites: self.donor_sites.clone(),
            rows: self.rows.clone(),
            values_by_path: self.values_by_path.clone(),
            execution_meter: Rc::clone(&self.execution_meter),
            // Cloning the vectors copies only their occupied rows.
            row_spare: None,
            donor_site_spare: None,
        }
    }
}

/// Producer-local content scratch. Its payload vocabulary is the ordinary constant graph.
///
/// Temporary IDs address this borrowed prefix plus staged suffix only inside `stage_values`.
/// No staged payload is installed in expressions, defaults or module bindings.
pub(crate) struct ConstValueCandidate<'a> {
    pub(in crate::compiler_frontend::ast) prefix: &'a ConstValueStore,
    values: Vec<ConstValue>,
    donor_sites: Vec<FoldedSite>,
}

impl ConstValueCandidate<'_> {
    /// Only decoded import rows receive a new donor site. Both the rows and
    /// their sidecar stay private until the import's admission succeeds.
    pub(crate) fn set_donor_site<E: From<ConstValueStoreError>>(
        &mut self,
        id: ConstValueId,
        site: FoldedSite,
        budget: &mut impl StagedValueBudget<E>,
    ) -> Result<(), E> {
        let index = checked_const_value_index(
            self.prefix.donor_sites.len(),
            self.donor_sites.len() + 1,
            None,
        )
        .map_err(ConstValueStoreError::from)?;
        reserve_staged_item(&mut self.donor_sites, budget)?;
        let value = &mut self.values[id.index() - self.prefix.values.len()];
        debug_assert!(value.metadata.span.is_none());
        value.site_index = NonZeroU32::new(index);
        self.donor_sites.push(site);
        Ok(())
    }

    /// A staged source and its copy belong to the same call. A source already in
    /// the committed prefix can predate the call; only prefix IDs survive promotion.
    pub(super) fn inherit_site(&mut self, target: ConstValueId, source: ConstValueId) {
        let value = self
            .value(source)
            .expect("a rebuilt occurrence has a source row");
        let index = if source.index() < self.prefix.values.len() {
            value.copied_site_index(source)
        } else {
            value.site_index
        };
        self.values[target.index() - self.prefix.values.len()].site_index = index;
    }

    pub(crate) fn value(&self, id: ConstValueId) -> Option<&ConstValue> {
        if id.index() < self.prefix.values.len() {
            self.prefix.value(id)
        } else {
            self.values.get(id.index() - self.prefix.values.len())
        }
    }

    pub(crate) fn metadata(&self, id: ConstValueId) -> Option<&ConstValueMetadata> {
        self.value(id).map(|value| &value.metadata)
    }

    pub(crate) fn require_owned_allocation(
        &self,
        id: ConstValueId,
    ) -> Result<(), ConstValueStoreError> {
        let value = self
            .value(id)
            .ok_or_else(|| ingest_invariant("Owned allocation definition is missing."))?;
        if value.shared_allocation != Some(id) || value.payload.is_none() {
            return Err(ingest_invariant(
                "Allocation definition must own a fresh payload.",
            ));
        }
        Ok(())
    }

    pub(crate) fn insert_imported_allocation_reference<E: From<ConstValueStoreError>>(
        &mut self,
        definition: ConstValueId,
        type_id: TypeId,
        span: Option<SourceSpan>,
        site: Option<FoldedSite>,
        provenance: SyntheticInterfaceProvenance,
        budget: &mut impl StagedValueBudget<E>,
    ) -> Result<ConstValueId, E> {
        let value = self
            .value(definition)
            .filter(|value| {
                value.shared_allocation == Some(definition)
                    && value.payload.is_some()
                    && value.metadata.type_id == type_id
            })
            .ok_or_else(|| {
                ingest_invariant("Imported reference has no same-type allocation definition.")
            })?;
        let original = value.donor_site().map(|id| {
            let index = id.get() as usize - 1;
            let prefix = &self.prefix.donor_sites;
            prefix
                .get(index)
                .unwrap_or_else(|| &self.donor_sites[index - prefix.len()])
        });
        if value.metadata.span == span
            && original == site.as_ref()
            && value.metadata.synthetic_interface_provenance == provenance
        {
            return Ok(definition);
        }
        let metadata = ConstValueMetadata {
            type_id,
            value_mode: value.metadata.value_mode,
            span,
            contains_regular_division: value.metadata.contains_regular_division,
            synthetic_interface_provenance: provenance,
            value_kind: value.metadata.value_kind,
        };
        self.reserve_staged_row(budget)?;
        let id = self.insert_shared_occurrence(metadata, definition)?;
        if let Some(site) = site {
            self.set_donor_site(id, site, budget)?;
        }
        Ok(id)
    }

    pub(crate) fn shared_allocation(&self, id: ConstValueId) -> Option<ConstValueId> {
        self.value(id)?.shared_allocation
    }

    pub(crate) fn allocation_definition(&self, id: ConstValueId) -> Option<ConstValueId> {
        self.value(id)
            .map(|value| value.shared_allocation.unwrap_or(id))
    }

    pub(crate) fn comparison_budget(
        &self,
        span: Option<SourceSpan>,
        work: Option<&TemplateWorkBudget>,
    ) -> super::const_execution::EagerOrderedPublication {
        match work {
            Some(work) => super::const_execution::EagerOrderedPublication::new(work, span),
            None => {
                let (_, work) =
                    super::const_execution::standalone_template_budget(self.prefix, span);
                super::const_execution::EagerOrderedPublication::new(&work, span)
            }
        }
    }

    fn clone_default_graph(
        &mut self,
        root: ConstValueId,
        target: Option<(TypeId, &TypeEnvironment)>,
        initial_depth: usize,
        span: Option<SourceSpan>,
        budget: &mut super::const_execution::EagerOrderedPublication,
    ) -> Result<ConstValueId, TemplateError> {
        let prefix = self.prefix;
        // Height is cached with each remapped row, including non-allocation leaves. This checks
        // the longest path even when a shared subtree was first reached by a shorter path.
        let mut remapped: FxHashMap<ConstValueId, (ConstValueId, usize)> = FxHashMap::default();
        let mut map_bytes = 0;
        let mut work = Vec::new();
        budget.push(&mut work, (root, target.map(|(id, _)| id), false))?;
        while let Some((id, target_type, children_ready)) = work.pop() {
            budget.step()?;
            let value = &prefix.values[id.index()];
            if remapped.contains_key(&id) {
                continue;
            }
            let rebound_type = target_type.filter(|target_type| {
                target.is_some_and(|(_, environment)| {
                    environment
                        .nominal_path(value.metadata.type_id)
                        .is_some_and(|path| environment.nominal_path(*target_type) == Some(path))
                })
            });
            if !children_ready {
                budget.push(&mut work, (id, rebound_type, true))?;
                if let Some(ConstValuePayload::Record(fields)) = &value.payload
                    && let Some((_, environment)) = target
                    && let Some(target_fields) =
                        rebound_type.and_then(|id| environment.fields_for(id))
                {
                    for (index, field) in fields.iter().enumerate() {
                        let child_type = target_fields
                            .get(index)
                            .filter(|candidate| candidate.name == field.name)
                            .map(|candidate| candidate.type_id);
                        budget.push(&mut work, (field.value, child_type, false))?;
                    }
                } else if let Some(payload) = &value.payload {
                    try_visit_payload_children(payload, |child| {
                        budget.push(&mut work, (child, None, false))
                    })?;
                } else if let Some(definition) = value.shared_allocation {
                    budget.push(&mut work, (definition, rebound_type, false))?;
                }
                continue;
            }

            let mut changed_children = false;
            let height = if let Some(payload) = &value.payload {
                try_visit_payload_children(payload, |child| {
                    changed_children |= remapped[&child].0 != child;
                    Ok::<_, TemplateError>(())
                })?;
                const_payload_graph_height(payload, budget, |child| remapped[&child].1)?
            } else if let Some(definition) = value.shared_allocation {
                // An occurrence and its definition denote the same allocation, not another edge.
                remapped[&definition].1
            } else {
                0
            };
            check_const_graph_height(initial_depth, height, span)?;
            budget.reserve_map(&mut remapped, &mut map_bytes)?;
            if value.shared_allocation.is_none() && !changed_children {
                remapped.insert(id, (id, height));
                continue;
            }
            budget.charge_scratch(
                value
                    .metadata
                    .synthetic_interface_provenance
                    .cloned_allocation_bytes(),
            )?;
            let (bytes, edges) = value.payload.as_ref().map_or(
                (0, 0),
                super::const_execution::occurrence_payload_allocation,
            );
            budget.reserve_default_slots(edges)?;
            budget.charge_scratch(bytes)?;
            self.reserve_staged_row(budget)?;
            let mut metadata = value.metadata.clone();
            if let Some(type_id) = rebound_type {
                metadata.type_id = type_id;
            }
            let replacement = if let Some(payload) = &value.payload {
                let mut payload = payload.clone();
                remap_payload_children(&mut payload, |child| {
                    if let Some(&(replacement, _)) = remapped.get(child) {
                        *child = replacement;
                    }
                });
                self.insert_value(metadata, payload)?
            } else {
                let definition = value
                    .shared_allocation
                    .expect("shared occurrence has a definition");
                self.insert_shared_occurrence(metadata, remapped[&definition].0)?
            };
            self.inherit_site(replacement, id);
            remapped.insert(id, (replacement, height));
        }
        let result = remapped[&root].0;
        let work_bytes =
            work.capacity() * std::mem::size_of::<(ConstValueId, Option<TypeId>, bool)>();
        drop(work);
        drop(remapped);
        budget.release_scratch(work_bytes + map_bytes);
        Ok(result)
    }

    /// Precharge suffix backing before appending a budgeted row. The producer accounts for
    /// the logical destination row and owned payload separately.
    pub(crate) fn reserve_staged_row<E>(
        &mut self,
        budget: &mut (impl StagedValueBudget<E> + ?Sized),
    ) -> Result<(), E> {
        reserve_staged_item(&mut self.values, budget)
    }

    pub(crate) fn payload(&self, id: ConstValueId) -> Option<&ConstValuePayload> {
        let value = self.value(id)?;
        value
            .payload
            .as_ref()
            .or_else(|| self.value(value.shared_allocation?)?.payload.as_ref())
    }

    pub(crate) fn insert_value(
        &mut self,
        metadata: ConstValueMetadata,
        payload: ConstValuePayload,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        validate_payload_children(&payload, |id| self.value(id).is_some())?;
        let index =
            checked_const_value_index(self.prefix.values.len(), self.values.len(), metadata.span)?;
        let id = ConstValueId(index);
        let row = ConstValue::owned(id, metadata, payload, |child| {
            self.value(child)
                .map_or_else(StoredTemplateVerdict::default, |row| row.structural)
        });
        self.values.push(row);
        Ok(id)
    }

    /// Preserve occurrence metadata without copying the shared definition's payload.
    pub(crate) fn insert_shared_occurrence(
        &mut self,
        metadata: ConstValueMetadata,
        definition: ConstValueId,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        let value = self
            .value(definition)
            .ok_or_else(|| ingest_invariant("Shared allocation definition is missing."))?;
        if value.shared_allocation != Some(definition) || value.payload.is_none() {
            return Err(ingest_invariant(
                "Shared allocation has no owned definition.",
            ));
        }
        let index =
            checked_const_value_index(self.prefix.values.len(), self.values.len(), metadata.span)?;
        let id = ConstValueId(index);
        let structural = value.structural;
        self.values.push(ConstValue {
            metadata,
            payload: None,
            shared_allocation: Some(definition),
            structural,
            site_index: None,
        });
        Ok(id)
    }

    /// Attach one use's occurrence provenance to a staged shared constant. See
    /// [`ConstValueStore::with_occurrence_provenance`].
    pub(crate) fn with_occurrence_provenance(
        &mut self,
        expression: ExpressionView<'_>,
        id: ConstValueId,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        self.with_value_provenance(
            id,
            expression.occurrence_facts().map(|facts| &facts.provenance),
        )
    }

    fn with_value_provenance(
        &mut self,
        id: ConstValueId,
        provenance: Option<&SyntheticInterfaceProvenance>,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        let Some(stored) = self.value(id) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Shared constant lacks a stored value.",
            )
            .into());
        };
        let Some(metadata) = occurrence_copy(stored, provenance) else {
            return Ok(id);
        };
        let occurrence = if let Some(definition) = stored.shared_allocation {
            self.insert_shared_occurrence(metadata, definition)?
        } else {
            let payload = stored
                .payload
                .as_ref()
                .expect("ordinary value owns its payload")
                .clone();
            self.insert_value(metadata, payload)?
        };
        self.inherit_site(occurrence, id);
        Ok(occurrence)
    }

    /// Attach provenance to a completed root, which is the only consumer of its staged row.
    pub(crate) fn with_completed_root_provenance(
        &mut self,
        id: ConstValueId,
        provenance: &SyntheticInterfaceProvenance,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        if self
            .value(id)
            .is_some_and(|value| value.shared_allocation.is_some())
        {
            return self.with_value_provenance(id, Some(provenance));
        }
        if let Some(index) = id.index().checked_sub(self.prefix.values.len()) {
            let value = self.values.get_mut(index).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Completed constant root lacks a staged value.",
                )
            })?;
            value
                .metadata
                .synthetic_interface_provenance
                .merge(provenance);
            return Ok(id);
        }
        self.with_value_provenance(id, Some(provenance))
    }
}

/// Stage the copy one use of a shared constant needs, or `None` when the use adds no provenance.
///
/// WHAT: the copy carries the use's provenance and the shared payload. The stored value itself is
/// never mutated.
/// WHY: one stored constant serves every use, but each use's synthetic provenance must still reach
/// the value it resolves to, as a folded result did in the baseline.
fn occurrence_copy(
    stored: &ConstValue,
    provenance: Option<&SyntheticInterfaceProvenance>,
) -> Option<ConstValueMetadata> {
    stored.metadata.with_occurrence_provenance(provenance?)
}

/// Height is measured in value and template-piece-list edges. Shared occurrences have the
/// height of their definition, while even an empty piece list contributes a level.
fn const_payload_graph_height(
    payload: &ConstValuePayload,
    budget: &mut super::const_execution::EagerOrderedPublication,
    mut child_height: impl FnMut(ConstValueId) -> usize,
) -> Result<usize, TemplateError> {
    let ConstValuePayload::Template { template, .. } = payload else {
        let mut height = 0usize;
        try_visit_payload_children(payload, |child| {
            height = height.max(child_height(child).saturating_add(1));
            Ok::<_, TemplateError>(())
        })?;
        return Ok(height);
    };

    let pattern = template.pattern();
    let mut height = 0usize;
    // Typed defaults live on their receivers rather than a surviving read. Each is counted at
    // the former top-level Slot depth and visited before the pattern pieces.
    let slot_depth = 1usize;
    for receiver in &pattern.receivers {
        budget.step()?;
        if let Some(default) = receiver
            .value
            .as_ref()
            .and_then(|value| value.default.as_deref())
        {
            height = height.max(
                slot_depth
                    .saturating_add(1)
                    .saturating_add(child_height(default.value)),
            );
        }
    }
    let mut lists = Vec::new();
    budget.push(&mut lists, (pattern.pieces.as_slice(), 1usize))?;
    while let Some((pieces, depth)) = lists.pop() {
        height = height.max(depth);
        for piece in pieces {
            budget.step()?;
            match piece {
                TemplatePiece::Slot(slot) => {
                    if let Some(default) = &slot.default {
                        height = height.max(
                            depth
                                .saturating_add(1)
                                .saturating_add(child_height(default.value)),
                        );
                    }
                }
                TemplatePiece::InsertValue { value, .. } => {
                    height = height.max(
                        depth
                            .saturating_add(1)
                            .saturating_add(child_height(value.value)),
                    );
                }
                TemplatePiece::BindingTest { test, body, .. } => {
                    if let Some(constant) = test.constant() {
                        height = height.max(
                            depth
                                .saturating_add(1)
                                .saturating_add(child_height(constant.value)),
                        );
                    }
                    budget.push(&mut lists, (body.as_slice(), depth.saturating_add(1)))?;
                }
                TemplatePiece::Splice(child) => {
                    height =
                        height.max(depth.saturating_add(1).saturating_add(child_height(*child)));
                }
                TemplatePiece::InsertChild { body }
                | TemplatePiece::InsertControl { body }
                | TemplatePiece::SuppliedGuard { body, .. }
                | TemplatePiece::Member { body, .. }
                | TemplatePiece::Group { body, .. } => {
                    budget.push(&mut lists, (body.as_slice(), depth.saturating_add(1)))?;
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
                } => {
                    budget.push(&mut lists, (first.as_slice(), depth.saturating_add(1)))?;
                    budget.push(&mut lists, (second.as_slice(), depth.saturating_add(1)))?;
                }
                _ => {}
            }
        }
    }
    let bytes = lists.capacity() * std::mem::size_of::<(&[TemplatePiece<LocalLeaves>], usize)>();
    drop(lists);
    budget.release_scratch(bytes);
    Ok(height)
}

/// Check the combined prefix and cached subtree height at every graph occurrence.
pub(crate) fn check_const_graph_height(
    initial_depth: usize,
    height: usize,
    span: Option<SourceSpan>,
) -> Result<(), TemplateError> {
    if initial_depth.saturating_add(height) > super::const_execution::MAX_PROJECTION_DEPTH {
        return Err(TemplateError::Budget(ConstBudgetExhaustion {
            category: ConstBudgetCategory::Work,
            unit: ConstBudgetUnit::ProjectionLevels,
            limit: super::const_execution::MAX_PROJECTION_DEPTH as u64,
            setting: None,
            span,
            span_owner: None,
            call_chain: Vec::new(),
        }));
    }
    Ok(())
}

pub(crate) fn try_visit_payload_children<E>(
    payload: &ConstValuePayload,
    mut visitor: impl FnMut(ConstValueId) -> Result<(), E>,
) -> Result<(), E> {
    match payload {
        ConstValuePayload::Collection(values) => {
            for &value in values {
                visitor(value)?;
            }
        }
        ConstValuePayload::Map(entries) => {
            for entry in entries {
                visitor(entry.key)?;
                visitor(entry.value)?;
            }
        }
        ConstValuePayload::Record(fields) | ConstValuePayload::Choice { fields, .. } => {
            for field in fields {
                visitor(field.value)?;
            }
        }
        ConstValuePayload::Range { start, end } => {
            visitor(*start)?;
            visitor(*end)?;
        }
        ConstValuePayload::Coerced(value) | ConstValuePayload::OptionSome(value) => {
            visitor(*value)?
        }
        ConstValuePayload::Template { template, .. } => {
            let pattern = template.pattern();
            try_visit_template_receiver_defaults(&pattern.receivers, &mut visitor)?;
            try_visit_template_values(&pattern.pieces, &mut visitor)?;
        }
        _ => {}
    }
    Ok(())
}

fn validate_payload_children(
    payload: &ConstValuePayload,
    exists: impl Fn(ConstValueId) -> bool,
) -> Result<(), InfrastructureFailure> {
    try_visit_payload_children(payload, |id| {
        if !exists(id) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Constant child is outside its content owner.",
            ));
        }
        Ok(())
    })?;
    if let ConstValuePayload::Record(fields) | ConstValuePayload::Choice { fields, .. } = payload {
        let mut names = rustc_hash::FxHashSet::default();
        for field in fields {
            if !names.insert(field.name) {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Duplicate folded record field.",
                ));
            }
        }
    }
    Ok(())
}

fn try_visit_template_receiver_defaults<E>(
    receivers: &[SlotReceiver<LocalLeaves>],
    visitor: &mut impl FnMut(ConstValueId) -> Result<(), E>,
) -> Result<(), E> {
    for receiver in receivers {
        if let Some(default) = receiver
            .value
            .as_ref()
            .and_then(|value| value.default.as_deref())
        {
            visitor(default.value)?;
        }
    }
    Ok(())
}

fn try_visit_template_values<E>(
    pieces: &[TemplatePiece<LocalLeaves>],
    visitor: &mut impl FnMut(ConstValueId) -> Result<(), E>,
) -> Result<(), E> {
    for piece in pieces {
        match piece {
            TemplatePiece::Slot(slot) => {
                if let Some(default) = &slot.default {
                    visitor(default.value)?;
                }
            }
            TemplatePiece::InsertValue { value, .. } => visitor(value.value)?,
            TemplatePiece::Splice(value) => visitor(*value)?,
            TemplatePiece::BindingTest { test, body, .. } => {
                if let Some(constant) = test.constant() {
                    visitor(constant.value)?;
                }
                try_visit_template_values(body, visitor)?;
            }
            TemplatePiece::InsertChild { body }
            | TemplatePiece::InsertControl { body }
            | TemplatePiece::SuppliedGuard { body, .. }
            | TemplatePiece::Member { body, .. }
            | TemplatePiece::Group { body, .. } => try_visit_template_values(body, visitor)?,
            TemplatePiece::SlotLoop {
                source: first,
                body: second,
                ..
            }
            | TemplatePiece::LoopHead {
                aggregate: first,
                wrapper: second,
                ..
            } => {
                try_visit_template_values(first, visitor)?;
                try_visit_template_values(second, visitor)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn remap_template_receiver_defaults(
    receivers: &mut [SlotReceiver<LocalLeaves>],
    remap: &mut impl FnMut(&mut ConstValueId),
) {
    for receiver in receivers {
        if let Some(default) = receiver
            .value
            .as_mut()
            .and_then(|value| value.default.as_deref_mut())
        {
            remap(&mut default.value);
        }
    }
}

fn remap_template_values(
    pieces: &mut [TemplatePiece<LocalLeaves>],
    remap: &mut impl FnMut(&mut ConstValueId),
) {
    for piece in pieces {
        match piece {
            TemplatePiece::Slot(slot) => {
                if let Some(default) = &mut slot.default {
                    remap(&mut default.value);
                }
            }
            TemplatePiece::InsertValue { value, .. } => remap(&mut value.value),
            TemplatePiece::Splice(value) => remap(value),
            TemplatePiece::BindingTest { test, body, .. } => {
                if let BindingTest::Equals { value, .. } = test {
                    remap(&mut value.value);
                }
                remap_template_values(body, remap);
            }
            TemplatePiece::InsertChild { body }
            | TemplatePiece::InsertControl { body }
            | TemplatePiece::SuppliedGuard { body, .. }
            | TemplatePiece::Member { body, .. }
            | TemplatePiece::Group { body, .. } => remap_template_values(body, remap),
            TemplatePiece::SlotLoop {
                source: first,
                body: second,
                ..
            }
            | TemplatePiece::LoopHead {
                aggregate: first,
                wrapper: second,
                ..
            } => {
                remap_template_values(first, remap);
                remap_template_values(second, remap);
            }
            _ => {}
        }
    }
}

pub(crate) fn remap_payload_children(
    payload: &mut ConstValuePayload,
    mut remap: impl FnMut(&mut ConstValueId),
) {
    match payload {
        ConstValuePayload::Collection(values) => {
            for value in values {
                remap(value);
            }
        }
        ConstValuePayload::Map(entries) => {
            for entry in entries {
                remap(&mut entry.key);
                remap(&mut entry.value);
            }
        }
        ConstValuePayload::Record(fields) | ConstValuePayload::Choice { fields, .. } => {
            for field in fields {
                remap(&mut field.value);
            }
        }
        ConstValuePayload::Range { start, end } => {
            remap(start);
            remap(end);
        }
        ConstValuePayload::Coerced(value) | ConstValuePayload::OptionSome(value) => remap(value),
        ConstValuePayload::Template { template, .. } => {
            let pattern = match template {
                StoredConstTemplate::Portable { pattern, .. }
                | StoredConstTemplate::Local { pattern, .. } => pattern,
            };
            remap_template_receiver_defaults(&mut pattern.receivers, &mut remap);
            remap_template_values(&mut pattern.pieces, &mut remap);
        }
        _ => {}
    }
}

/// Depth-dependent work for the postorder value visitor.
///
/// Finishes borrow their immutable node rather than copying payload or type facts. Field
/// boundaries defer validation until earlier siblings have completed their callbacks.
enum FoldFrame<'a> {
    Visit(ConstValueId),
    Field(ConstValueId),
    Finish {
        value: &'a ConstValue,
        payload: &'a ConstValuePayload,
        result_start: usize,
    },
}

struct FoldScratch<'a, T> {
    work: Vec<FoldFrame<'a>>,
    results: Vec<T>,
}

impl<T> FoldScratch<'_, T> {
    fn new() -> Self {
        Self {
            work: Vec::new(),
            results: Vec::new(),
        }
    }
}

struct GraphFold<'a> {
    roots: &'a [ConstValueId],
    allocations: Option<FxHashMap<ConstValueId, AllocationFoldState>>,
    next_definition: usize,
}

/// The missing-id error every folded-value lookup queue reports.
fn fold_value_missing_error<E>(id: ConstValueId) -> E
where
    E: From<InfrastructureFailure>,
{
    E::from(InfrastructureFailure::internal(
        CompilerStage::ConstantEvaluation,
        format!(
            "ConstValueStore value id {:?} is outside the module value graph.",
            id
        ),
    ))
}

fn fold_stack_error<E: From<InfrastructureFailure>>() -> E {
    InfrastructureFailure::internal(
        CompilerStage::ConstantEvaluation,
        "Folded-value traversal lost a child result.",
    )
    .into()
}

/// Work item for the iterative constant ingestion walk.
enum IngestFrame<'a> {
    /// Ingest one expression node. Leaves complete at once. Composites queue `Finish` first.
    Visit(ExpressionView<'a>),
    /// Build one composite row once its children are complete on the result stack.
    Finish {
        expression: ExpressionView<'a>,
        pending: IngestPending,
    },
}

/// Node data captured before its children run and consumed once they are complete.
enum IngestPending {
    Collection,
    Map,
    Record,
    Choice { nominal_path: PathId, tag: u32 },
    Range,
    Coerce { target: TypeId, inner_type: TypeId },
}

/// Both ingestion lanes use the same walk and payload builders.
enum IngestDestination<'a, 'store> {
    Direct(&'a mut ConstValueStore),
    Staged {
        candidate: &'a mut ConstValueCandidate<'store>,
        budget: &'a mut dyn StagedValueBudget<TemplateError>,
    },
}

impl IngestDestination<'_, '_> {
    fn store(&self) -> &ConstValueStore {
        match self {
            Self::Direct(store) => store,
            Self::Staged { candidate, .. } => candidate.prefix,
        }
    }

    fn step(&mut self) -> Result<(), TemplateError> {
        if let Self::Staged { budget, .. } = self {
            budget.step()?;
        }
        Ok(())
    }

    fn charge(&mut self, bytes: usize) -> Result<(), TemplateError> {
        if let Self::Staged { budget, .. } = self {
            budget.charge_scratch(bytes)?;
        }
        Ok(())
    }

    fn release(&mut self, bytes: usize) {
        if let Self::Staged { budget, .. } = self {
            budget.release_scratch(bytes);
        }
    }

    fn reserve<T>(&mut self, values: &mut Vec<T>, additional: usize) -> Result<(), TemplateError> {
        if let Self::Staged { budget, .. } = self
            && values.capacity() - values.len() < additional
        {
            let old = values.capacity();
            let new = staged_row_capacity(old, values.len() + additional);
            let size = std::mem::size_of::<T>();
            budget.charge_scratch(new.saturating_mul(size))?;
            values.reserve_exact(new - values.len());
            budget.release_scratch(old * size);
        }
        Ok(())
    }

    fn occurrence(
        &mut self,
        expression: ExpressionView<'_>,
        id: ConstValueId,
    ) -> Result<ConstValueId, TemplateError> {
        match self {
            Self::Direct(store) => Ok(store.with_occurrence_provenance(expression, id)?),
            Self::Staged { candidate, budget } => {
                let Some(provenance) = expression.occurrence_facts().map(|facts| &facts.provenance)
                else {
                    return Ok(id);
                };
                let value = candidate
                    .value(id)
                    .ok_or_else(|| ingest_invariant("Missing folded operand."))?;
                let stored = &value.metadata.synthetic_interface_provenance;
                if provenance.is_subset_of(stored) {
                    return Ok(id);
                }
                let bytes = value.payload.as_ref().map_or(0, |payload| {
                    super::const_execution::occurrence_payload_allocation(payload).0
                });
                budget.charge_scratch(
                    bytes
                        .saturating_add(stored.owned_allocation_bytes())
                        .saturating_add(provenance.owned_allocation_bytes()),
                )?;
                candidate.reserve_staged_row(*budget)?;
                Ok(candidate.with_occurrence_provenance(expression, id)?)
            }
        }
    }

    fn insert(
        &mut self,
        metadata: ConstValueMetadata,
        payload: ConstValuePayload,
    ) -> Result<ConstValueId, TemplateError> {
        match self {
            Self::Direct(store) => Ok(store.insert_value(metadata, payload)?),
            Self::Staged { candidate, budget } => {
                candidate.reserve_staged_row(*budget)?;
                Ok(candidate.insert_value(metadata, payload)?)
            }
        }
    }

    fn queue_children<'a>(
        &mut self,
        work: &mut Vec<IngestFrame<'a>>,
        finish: IngestFrame<'a>,
        children: impl ExactSizeIterator<Item = ExpressionView<'a>>,
    ) -> Result<(), TemplateError> {
        self.reserve(work, children.len() + 1)?;
        let start = work.len();
        work.push(finish);
        work.extend(children.map(IngestFrame::Visit));
        work[start + 1..].reverse();
        Ok(())
    }
}

fn ingest_invariant(message: &'static str) -> ConstValueStoreError {
    InfrastructureFailure::internal(CompilerStage::ConstantEvaluation, message).into()
}

/// Index of the first of the `count` completed child values at the top of `results`.
fn child_start(results: &[ConstValueId], count: usize) -> Result<usize, ConstValueStoreError> {
    results
        .len()
        .checked_sub(count)
        .ok_or_else(|| ingest_invariant("Constant ingestion lost a child value."))
}

/// Pair completed children that were visited in key, value order.
fn drain_map_entries<T>(results: &mut Vec<T>, start: usize) -> Vec<MapEntry<T>> {
    let mut values = results.drain(start..);
    let mut entries = Vec::with_capacity(values.len() / 2);
    while let (Some(key), Some(value)) = (values.next(), values.next()) {
        entries.push(MapEntry { key, value });
    }
    entries
}

fn pop_child(results: &mut Vec<ConstValueId>) -> Result<ConstValueId, ConstValueStoreError> {
    results
        .pop()
        .ok_or_else(|| ingest_invariant("Constant ingestion lost a child value."))
}

/// Build named fields from the top `fields.len()` completed child values, in source order.
fn take_fields<'a>(
    results: &mut Vec<ConstValueId>,
    fields: impl ExactSizeIterator<Item = ConstructorFieldView<'a>>,
) -> Result<Vec<ConstValueField>, ConstValueStoreError> {
    let start = child_start(results, fields.len())?;
    Ok(results
        .drain(start..)
        .zip(fields)
        .map(|(value, field)| ConstValueField {
            name: field.name(),
            value,
        })
        .collect())
}

/// Roots a staged candidate hands back. Staging rewrites each root in place to its committed id,
/// so a single root and a multi-root result share one commit path.
pub(crate) trait StagedRoots {
    fn roots(&self) -> &[ConstValueId];
    fn roots_mut(&mut self) -> &mut [ConstValueId];
}

impl StagedRoots for ConstValueId {
    fn roots(&self) -> &[ConstValueId] {
        std::slice::from_ref(self)
    }

    fn roots_mut(&mut self) -> &mut [ConstValueId] {
        std::slice::from_mut(self)
    }
}

impl StagedRoots for Vec<ConstValueId> {
    fn roots(&self) -> &[ConstValueId] {
        self.as_slice()
    }

    fn roots_mut(&mut self) -> &mut [ConstValueId] {
        self.as_mut_slice()
    }
}

/// The roots retained by an ordered operand. Splicing never publishes the
/// temporary collection itself; its staged result stack is the member buffer.
pub(crate) enum IngestedOrderedOperand {
    Value(ConstValueId),
    Members(Vec<ConstValueId>),
}

impl IngestedOrderedOperand {
    pub(crate) fn temporary_bytes(&self) -> usize {
        match self {
            Self::Value(_) => 0,
            Self::Members(members) => members.capacity() * std::mem::size_of::<ConstValueId>(),
        }
    }
}

impl StagedRoots for IngestedOrderedOperand {
    fn roots(&self) -> &[ConstValueId] {
        match self {
            Self::Value(value) => std::slice::from_ref(value),
            Self::Members(members) => members,
        }
    }

    fn roots_mut(&mut self) -> &mut [ConstValueId] {
        match self {
            Self::Value(value) => std::slice::from_mut(value),
            Self::Members(members) => members,
        }
    }
}

/// Supplies scratch and destination accounting for const evaluation and eager folds.
/// On refusal, the caller releases scratch only after all staged buffers have dropped.
pub(crate) trait StagedValueBudget<E> {
    fn step(&mut self) -> Result<(), E>;
    fn charge_scratch(&mut self, bytes: usize) -> Result<(), E>;
    fn release_scratch(&mut self, bytes: usize);

    /// Preflight all affected backing before replacing any capacity or spare charge.
    fn prepare_destinations(&mut self, destinations: &mut [StagedDestination<'_>])
    -> Result<(), E>;
}

impl<E> StagedValueBudget<E> for () {
    fn step(&mut self) -> Result<(), E> {
        Ok(())
    }

    fn charge_scratch(&mut self, _bytes: usize) -> Result<(), E> {
        Ok(())
    }

    fn release_scratch(&mut self, _bytes: usize) {}

    fn prepare_destinations(
        &mut self,
        destinations: &mut [StagedDestination<'_>],
    ) -> Result<(), E> {
        for destination in destinations {
            let preserved = destination.preserved_spare();
            if destination.geometry.grows {
                *destination.previous_spare = None;
            } else if let Some(spare) = destination.previous_spare.as_mut() {
                spare.release_to(preserved);
            }
        }
        Ok(())
    }
}

fn staged_row_capacity(capacity: usize, required: usize) -> usize {
    required.max(capacity.saturating_mul(2)).max(4)
}

fn staged_site_index(site: NonZeroU32, prefix_len: usize) -> Option<usize> {
    (site.get() as usize - 1).checked_sub(prefix_len)
}

fn reserve_staged_item<T, E>(
    values: &mut Vec<T>,
    budget: &mut (impl StagedValueBudget<E> + ?Sized),
) -> Result<(), E> {
    let destination = ConstRowDestination::for_append(values, 1);
    if destination.grows {
        budget.charge_scratch(destination.target.saturating_mul(std::mem::size_of::<T>()))?;
        destination.reserve(values);
        budget.release_scratch(destination.overlap_bytes);
    }
    Ok(())
}

/// Destination geometry shared by staged publication and a metered direct append.
#[derive(Clone, Copy)]
pub(crate) struct ConstRowDestination {
    target: usize,
    pub(crate) grows: bool,
    pub(crate) spare_bytes: usize,
    pub(crate) overlap_bytes: usize,
}

impl ConstRowDestination {
    fn for_append<T>(values: &Vec<T>, additional: usize) -> Self {
        let required = values.len() + additional;
        let capacity = values.capacity();
        let grows = required > capacity;
        let target = if grows {
            staged_row_capacity(capacity, required)
        } else {
            capacity
        };
        let row_bytes = std::mem::size_of::<T>();
        Self {
            target,
            grows,
            spare_bytes: (target - required) * row_bytes,
            overlap_bytes: if grows { capacity * row_bytes } else { 0 },
        }
    }

    fn reserve<T>(self, values: &mut Vec<T>) {
        if self.grows {
            values.reserve_exact(self.target - values.len());
            debug_assert_eq!(values.capacity(), self.target);
        }
    }
}

pub(crate) struct StagedDestination<'a> {
    pub(super) geometry: ConstRowDestination,
    pub(super) live_bytes: usize,
    pub(super) previous_spare: &'a mut Option<ConstMemoryCharge>,
}

impl StagedDestination<'_> {
    pub(super) fn preserved_spare(&self) -> usize {
        if self.geometry.grows {
            return 0;
        }
        self.previous_spare
            .as_ref()
            .map_or(0, |spare| spare.bytes().min(self.geometry.spare_bytes))
    }
}

impl ConstValueStore {
    /// Install the configured work and memory allowances for this module.
    pub(crate) fn set_const_execution_limits(&mut self, limits: ConstExecutionLimits) {
        self.execution_meter.borrow_mut().limits = limits;
    }

    /// Clone the shared aggregate const-execution meter handle.
    pub(crate) fn execution_meter(&self) -> Rc<RefCell<ConstExecutionMeter>> {
        Rc::clone(&self.execution_meter)
    }

    /// Create a store that charges an existing aggregate meter from its first fold.
    ///
    /// WHY: a generated sidecar evaluates required const calls in its own value store, but those
    ///      attempts belong to the requester module's aggregate allowance. Taking the meter as a
    ///      construction input keeps the join explicit and never allocates a fresh meter only to
    ///      replace it.
    pub(crate) fn with_execution_meter(execution_meter: Rc<RefCell<ConstExecutionMeter>>) -> Self {
        Self {
            values: Vec::new(),
            donor_sites: Vec::new(),
            rows: Vec::new(),
            values_by_path: FxHashMap::default(),
            execution_meter,
            row_spare: None,
            donor_site_spare: None,
        }
    }

    /// Stage ordinary content and move only the selected roots' reachable suffix on acceptance.
    ///
    /// WHY: a multi-root result (one constant row per result slot) commits as one unit. Every
    /// check runs before the first row is pushed, so a refused or invalid candidate leaves no
    /// orphan rows behind.
    pub(crate) fn stage_values<R, E>(
        &mut self,
        produce: impl FnOnce(&mut ConstValueCandidate<'_>) -> Result<Option<R>, E>,
    ) -> Result<Option<R>, E>
    where
        R: StagedRoots,
        E: From<ConstValueStoreError>,
    {
        self.stage_values_with_budget(&mut (), |candidate, _| produce(candidate))
    }

    pub(crate) fn stage_values_with_budget<R, E, B: StagedValueBudget<E>>(
        &mut self,
        budget: &mut B,
        produce: impl FnOnce(&mut ConstValueCandidate<'_>, &mut B) -> Result<Option<R>, E>,
    ) -> Result<Option<R>, E>
    where
        R: StagedRoots,
        E: From<ConstValueStoreError>,
    {
        let prefix_len = self.values.len();
        let (mut roots, values, donor_sites, anchor) = {
            let mut candidate = ConstValueCandidate {
                prefix: self,
                values: Vec::new(),
                donor_sites: Vec::new(),
            };
            let roots = produce(&mut candidate, budget)?;
            let mut anchor = None;
            for &root in roots.iter().flat_map(|roots| roots.roots()) {
                budget.step()?;
                let value = candidate.value(root).ok_or_else(|| {
                    E::from(ingest_invariant(
                        "Selected constant root is outside its candidate.",
                    ))
                })?;
                if root.index() >= prefix_len {
                    anchor.get_or_insert(value.metadata.span);
                }
            }
            let Some(anchor) = anchor else {
                let staged_bytes = candidate.values.capacity() * std::mem::size_of::<ConstValue>()
                    + candidate.donor_sites.capacity() * std::mem::size_of::<FoldedSite>();
                drop(candidate);
                budget.release_scratch(staged_bytes);
                return Ok(roots);
            };
            let roots = roots.expect("the staged anchor came from a selected root");
            (roots, candidate.values, candidate.donor_sites, anchor)
        };

        // All staged edges go backwards, so a reverse pass marks every reachable row. Reuse
        // the marks for remapping: the commit length check excludes the dead sentinel from
        // promoted IDs. Each traversal step covers both marking and its subsequent remap.
        const DEAD: ConstValueId = ConstValueId(u32::MAX);
        const LIVE: ConstValueId = ConstValueId(0);
        let remap_bytes = values
            .len()
            .saturating_mul(std::mem::size_of::<ConstValueId>());
        budget.charge_scratch(remap_bytes)?;
        let mut remapped = vec![DEAD; values.len()];
        let site_prefix = self.donor_sites.len();
        let site_remap_bytes = donor_sites.len() * std::mem::size_of::<Option<NonZeroU32>>();
        if site_remap_bytes != 0 {
            budget.charge_scratch(site_remap_bytes)?;
        }
        let mut remapped_sites = vec![None; donor_sites.len()];
        let mark = |remapped: &mut [ConstValueId], id: ConstValueId| {
            if let Some(index) = id.index().checked_sub(prefix_len) {
                remapped[index] = LIVE;
            }
        };
        for &root in roots.roots() {
            budget.step()?;
            mark(&mut remapped, root);
        }
        let mut live_count = 0;
        let mut live_sites = 0;
        for (index, value) in values.iter().enumerate().rev() {
            budget.step()?;
            if remapped[index] == DEAD {
                continue;
            }
            live_count += 1;
            if let Some(index) = value
                .donor_site()
                .and_then(|site| staged_site_index(site, site_prefix))
                && remapped_sites[index].replace(NonZeroU32::MIN).is_none()
            {
                live_sites += 1;
            }
            if let Some(payload) = &value.payload {
                try_visit_payload_children(payload, |child| {
                    budget.step()?;
                    mark(&mut remapped, child);
                    Ok::<_, E>(())
                })?;
            } else if let Some(definition) = value.shared_allocation {
                // Only an occurrence points to another row. A definition's identity is not an edge.
                budget.step()?;
                mark(&mut remapped, definition);
            }
        }
        checked_const_value_index(prefix_len, live_count, anchor)
            .map_err(ConstValueStoreError::from)?;
        self.prepare_destinations(live_count, live_sites, budget)?;

        // A live row may inherit another staged row's site even when that row is not promoted.
        let staged_site_bytes = donor_sites.capacity() * std::mem::size_of::<FoldedSite>();
        for (site, remapped) in donor_sites.into_iter().zip(&mut remapped_sites) {
            if remapped.is_some() {
                self.donor_sites.push(site);
                *remapped = NonZeroU32::new(self.donor_sites.len() as u32);
            }
        }
        if staged_site_bytes != 0 {
            budget.release_scratch(staged_site_bytes);
        }
        let staged_bytes = values.capacity() * std::mem::size_of::<ConstValue>();
        for (index, mut value) in values.into_iter().enumerate() {
            if remapped[index] == DEAD {
                continue;
            }
            if let Some(index) = value
                .donor_site()
                .and_then(|site| staged_site_index(site, site_prefix))
            {
                value.site_index = remapped_sites[index];
            }
            if let Some(payload) = &mut value.payload {
                remap_payload_children(payload, |child| {
                    if child.index() >= prefix_len {
                        *child = remapped[child.index() - prefix_len];
                    }
                });
            }
            let id = ConstValueId(self.values.len() as u32);
            if let Some(definition) = &mut value.shared_allocation
                && definition.index() >= prefix_len
            {
                *definition = if definition.index() - prefix_len == index {
                    id
                } else {
                    remapped[definition.index() - prefix_len]
                };
            }
            self.values.push(value);
            remapped[index] = id;
        }
        budget.release_scratch(staged_bytes);
        for root in roots.roots_mut() {
            if root.index() >= prefix_len {
                *root = remapped[root.index() - prefix_len];
            }
        }
        drop(remapped);
        drop(remapped_sites);
        budget.release_scratch(remap_bytes + site_remap_bytes);
        Ok(Some(roots))
    }

    /// Bind every resolved module constant to its header-bound value and record its row.
    ///
    /// WHY: header resolution already folded each module constant into this graph, so
    /// finalization only assigns declaration-order rows. A missing binding is an invariant
    /// violation, never a reason to fold the initializer again.
    pub(crate) fn populate_from_declaration_table(
        &mut self,
        declaration_table: &TopLevelDeclarationTable,
        resolved_module_constants: &ResolvedConstantSet,
    ) -> Result<(), ConstValueStoreError> {
        for declaration_id in resolved_module_constants.iter() {
            let declaration = declaration_table.get_by_id(declaration_id).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Resolved constant has no declaration row.",
                )
            })?;
            let value = self.value_for_path(&declaration.id).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Resolved constant has no header-bound value.",
                )
            })?;
            self.bind_module_constant(declaration.id, value)?;
        }
        Ok(())
    }

    pub(crate) fn bind_module_constant(
        &mut self,
        path: PathId,
        value: ConstValueId,
    ) -> Result<(), ConstValueStoreError> {
        self.bind_folded_path(path, value, None)?;
        if let Some(row) = self.rows.iter().find(|row| row.path == path) {
            if row.value != value {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Constant binding changed content.",
                )
                .into());
            }
        } else {
            self.rows.push(ConstValueRow { path, value });
        }
        Ok(())
    }

    pub(crate) fn bind_body_local(
        &mut self,
        path: PathId,
        value: ConstValueId,
        first_local_definition: usize,
    ) -> Result<(), ConstValueStoreError> {
        self.bind_folded_path(path, value, Some(first_local_definition))
    }

    fn bind_folded_path(
        &mut self,
        path: PathId,
        value: ConstValueId,
        first_local_definition: Option<usize>,
    ) -> Result<(), ConstValueStoreError> {
        self.require_value(value)?;
        if let Some(previous) = self.values_by_path.get(&path) {
            if previous.value != value || previous.first_local_definition != first_local_definition
            {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Duplicate constant path binding.",
                )
                .into());
            }
        } else {
            self.values_by_path.insert(
                path,
                FoldedBinding {
                    value,
                    first_local_definition,
                },
            );
        }
        Ok(())
    }

    fn require_value(&self, value: ConstValueId) -> Result<(), InfrastructureFailure> {
        if self.value(value).is_none() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Constant child is outside its content owner.",
            ));
        }
        Ok(())
    }

    pub(crate) fn next_row_growth(&self) -> Option<ConstRowDestination> {
        (self.values.len() == self.values.capacity())
            .then(|| ConstRowDestination::for_append(&self.values, 1))
    }

    fn prepare_destinations<E>(
        &mut self,
        rows: usize,
        sites: usize,
        budget: &mut impl StagedValueBudget<E>,
    ) -> Result<(), E> {
        let row_geometry = ConstRowDestination::for_append(&self.values, rows);
        let site_geometry = ConstRowDestination::for_append(&self.donor_sites, sites);
        let mut destinations = [
            StagedDestination {
                geometry: row_geometry,
                live_bytes: rows * std::mem::size_of::<ConstValue>(),
                previous_spare: &mut self.row_spare,
            },
            StagedDestination {
                geometry: site_geometry,
                live_bytes: sites * std::mem::size_of::<FoldedSite>(),
                previous_spare: &mut self.donor_site_spare,
            },
        ];
        let start = usize::from(rows == 0);
        let end = destinations.len() - usize::from(sites == 0);
        budget.prepare_destinations(&mut destinations[start..end])?;
        row_geometry.reserve(&mut self.values);
        site_geometry.reserve(&mut self.donor_sites);
        Ok(())
    }

    /// Give newly grown spare capacity the same owning ledger as staged promotion.
    pub(crate) fn track_row_spare(&mut self, charge: ConstMemoryCharge) {
        debug_assert!(
            self.row_spare
                .as_ref()
                .is_none_or(|spare| spare.bytes() == 0)
        );
        self.row_spare = Some(charge);
    }

    fn spare_bytes_after_push(values: &Vec<ConstValue>, spare: &ConstMemoryCharge) -> usize {
        let remaining = values.capacity().saturating_sub(values.len() + 1);
        spare
            .bytes()
            .min(remaining * std::mem::size_of::<ConstValue>())
    }

    /// Already charged bytes the next direct append will release (attempt, aggregate).
    pub(crate) fn next_row_spare_credit(
        &self,
        attempt: &Rc<ConstAttemptCounters>,
    ) -> (usize, usize) {
        self.row_spare.as_ref().map_or((0, 0), |spare| {
            let total = spare.bytes() - Self::spare_bytes_after_push(&self.values, spare);
            (total.min(spare.attempt_bytes(attempt)), total)
        })
    }

    fn push_value(&mut self, value: ConstValue) {
        if let Some(spare) = &mut self.row_spare {
            spare.release_to(Self::spare_bytes_after_push(&self.values, spare));
        }
        self.values.push(value);
    }

    /// Instantiate an omitted field or parameter in its own allocation scope. The stored
    /// declaration default is a prototype; sharing within its graph survives, but the new
    /// allocations must not alias any other application or an explicit named constant.
    pub(crate) fn instantiate_default(
        &mut self,
        root: ConstValueId,
        target: Option<(TypeId, &TypeEnvironment)>,
        span: Option<SourceSpan>,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        let (_, work) = super::const_execution::standalone_template_budget(self, span);
        let mut budget = super::const_execution::EagerOrderedPublication::new(&work, span);
        let result = self.instantiate_default_with_budget(root, target, span, &mut budget)?;
        budget.commit();
        Ok(result)
    }

    /// Instantiate within an existing execution attempt when a rewrite owns the application.
    pub(crate) fn instantiate_default_with_budget(
        &mut self,
        root: ConstValueId,
        target: Option<(TypeId, &TypeEnvironment)>,
        span: Option<SourceSpan>,
        budget: &mut super::const_execution::EagerOrderedPublication,
    ) -> Result<ConstValueId, TemplateError> {
        let value = self
            .value(root)
            .ok_or_else(|| ingest_invariant("Default constant is outside its content owner."))?;
        if value.shared_allocation.is_none()
            && matches!(
                value.payload,
                Some(
                    ConstValuePayload::Number(_)
                        | ConstValuePayload::FixedScalar(_)
                        | ConstValuePayload::Bool(_)
                        | ConstValuePayload::Char(_)
                        | ConstValuePayload::OptionNone
                )
            )
        {
            return Ok(root);
        }
        let result = self
            .stage_values_with_budget(budget, |candidate, budget| {
                candidate
                    .clone_default_graph(root, target, 0, span, budget)
                    .map(Some)
            })?
            .ok_or_else(|| ingest_invariant("Default graph has no staged root."))?;
        Ok(result)
    }

    /// Compose independent applications of child defaults in one atomic, bounded publication.
    pub(crate) fn derive_record_default(
        &mut self,
        metadata: ConstValueMetadata,
        children: impl IntoIterator<Item = ConstValueField>,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        let (_, work) = super::const_execution::standalone_template_budget(self, metadata.span);
        let mut budget = super::const_execution::EagerOrderedPublication::new(&work, metadata.span);
        let result = self
            .stage_values_with_budget(&mut budget, |candidate, budget| {
                let mut fields = Vec::new();
                for field in children {
                    let value = candidate.clone_default_graph(
                        field.value,
                        None,
                        1,
                        metadata.span,
                        budget,
                    )?;
                    budget.push(
                        &mut fields,
                        ConstValueField {
                            name: field.name,
                            value,
                        },
                    )?;
                }
                budget.reserve_default_slots(fields.len())?;
                candidate.reserve_staged_row(budget)?;
                Ok::<_, TemplateError>(Some(
                    candidate.insert_value(metadata, ConstValuePayload::Record(fields))?,
                ))
            })?
            .ok_or_else(|| ingest_invariant("Derived default graph has no staged root."))?;
        budget.commit();
        Ok(result)
    }

    /// Insert resolved content. Children must already belong to this content graph.
    pub(crate) fn insert_value(
        &mut self,
        metadata: ConstValueMetadata,
        payload: ConstValuePayload,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        validate_payload_children(&payload, |id| self.value(id).is_some())?;
        let index = checked_const_value_index(self.values.len(), 0, metadata.span)?;
        let id = ConstValueId(index);
        self.push_value(self.owned_row(id, metadata, payload));
        Ok(id)
    }

    /// Publish one completed row whose payload is already charged to the caller.
    /// Row geometry is preflighted by the same owner as staged promotion.
    pub(crate) fn insert_budgeted_value<E: From<ConstValueStoreError>>(
        &mut self,
        metadata: ConstValueMetadata,
        payload: ConstValuePayload,
        budget: &mut impl StagedValueBudget<E>,
    ) -> Result<ConstValueId, E> {
        validate_payload_children(&payload, |id| self.value(id).is_some())
            .map_err(ConstValueStoreError::from)?;
        let index = checked_const_value_index(self.values.len(), 0, metadata.span)
            .map_err(ConstValueStoreError::from)?;
        self.prepare_destinations(1, 0, budget)?;
        let id = ConstValueId(index);
        self.values.push(self.owned_row(id, metadata, payload));
        Ok(id)
    }

    fn owned_row(
        &self,
        id: ConstValueId,
        metadata: ConstValueMetadata,
        payload: ConstValuePayload,
    ) -> ConstValue {
        ConstValue::owned(id, metadata, payload, |child| {
            self.value(child)
                .map_or_else(StoredTemplateVerdict::default, |row| row.structural)
        })
    }

    /// Qualify newly authored spans before returning to a different source domain.
    /// A nested callee has already detached its own spans.
    pub(crate) fn detach_imported_spans<E: From<ConstValueStoreError>>(
        &mut self,
        first: usize,
        donor: &FrozenIdentityHandle,
        budget: &mut impl StagedValueBudget<E>,
    ) -> Result<(), E> {
        let Some(owner) = donor.shared_domain() else {
            self.clear_imported_spans(first);
            return Ok(());
        };
        let count = self.values[first..]
            .iter()
            .filter(|value| value.authored_since(first))
            .count();
        if count != 0 {
            checked_const_value_index(self.donor_sites.len(), count, None)
                .map_err(ConstValueStoreError::from)?;
            self.prepare_destinations(0, count, budget)?;
        }
        for value in &mut self.values[first..] {
            if value.authored_since(first) {
                self.donor_sites.push(FoldedSite {
                    owner: Some(Arc::clone(owner)),
                    span: value.metadata.span.take().expect("authored span"),
                });
                value.site_index = NonZeroU32::new(self.donor_sites.len() as u32);
            }
        }
        Ok(())
    }

    /// A failed foreign execution publishes no donor sites. Rows already referenced by
    /// prepared expressions must not keep spans that look local to the consumer.
    pub(crate) fn clear_imported_spans(&mut self, first: usize) {
        for value in &mut self.values[first..] {
            if value.authored_since(first) {
                value.metadata.span = None;
                value.site_index = None;
            }
        }
    }

    pub(crate) fn occurrence_site(&self, value: &ConstValue) -> Option<FoldedSite> {
        if let Some(index) = value.donor_site() {
            return Some(self.donor_sites[index.get() as usize - 1].clone());
        }
        value
            .metadata
            .span
            .map(|span| FoldedSite { owner: None, span })
    }

    /// Number of values visible in this store.
    pub(crate) fn value_count(&self) -> usize {
        self.values.len()
    }

    /// Resolve one visible dense index back to its value identity.
    pub(crate) fn value_id_at(&self, index: usize) -> Option<ConstValueId> {
        let index = u32::try_from(index).ok()?;
        let id = ConstValueId(index);
        self.value(id).map(|_| id)
    }

    pub(crate) fn insert_resolved(
        &mut self,
        type_id: TypeId,
        payload: ConstValuePayload,
        span: Option<SourceSpan>,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        let value_kind = match &payload {
            ConstValuePayload::Collection(_)
            | ConstValuePayload::Map(_)
            | ConstValuePayload::Record(_)
            | ConstValuePayload::Choice { .. }
            | ConstValuePayload::Range { .. }
            | ConstValuePayload::Coerced(_)
            | ConstValuePayload::OptionSome(_) => ConstValueKind::Composite,
            _ => ConstValueKind::Literal,
        };
        self.insert_value(
            ConstValueMetadata {
                type_id,
                value_mode: ValueMode::ImmutableOwned,
                span,
                contains_regular_division: false,
                synthetic_interface_provenance: SyntheticInterfaceProvenance::default(),
                value_kind,
            },
            payload,
        )
    }

    /// Attach one use's occurrence provenance to a shared constant. Stages a copy only when the
    /// occurrence adds members, so the stored value itself is never mutated.
    pub(crate) fn with_occurrence_provenance(
        &mut self,
        expression: ExpressionView<'_>,
        id: ConstValueId,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        self.with_value_provenance(
            id,
            expression.occurrence_facts().map(|facts| &facts.provenance),
            None,
        )
    }

    /// Carry combined occurrence dependencies on a result with no replacement expression.
    #[cfg(test)]
    pub(crate) fn with_synthetic_interface_provenance(
        &mut self,
        id: ConstValueId,
        provenance: &SyntheticInterfaceProvenance,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        self.with_value_provenance(id, Some(provenance), None)
    }

    /// Publish the checked direct occurrence, with destination growth already budgeted.
    pub(crate) fn append_checked_occurrence(
        &mut self,
        id: ConstValueId,
        provenance: &SyntheticInterfaceProvenance,
        destination: Option<ConstRowDestination>,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        self.with_value_provenance(id, Some(provenance), destination)
    }

    fn with_value_provenance(
        &mut self,
        id: ConstValueId,
        provenance: Option<&SyntheticInterfaceProvenance>,
        destination: Option<ConstRowDestination>,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        let Some(stored) = self.value(id) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Shared constant lacks a stored value.",
            )
            .into());
        };
        let Some(metadata) = occurrence_copy(stored, provenance) else {
            return Ok(id);
        };
        let index = checked_const_value_index(self.values.len(), 0, metadata.span)?;
        let payload = stored.payload_for_occurrence_copy();
        if let Some(payload) = payload {
            validate_payload_children(payload, |child| self.value(child).is_some())?;
        }
        let row = ConstValue {
            metadata,
            payload: payload.cloned(),
            shared_allocation: stored.shared_allocation,
            structural: stored.structural,
            site_index: stored.copied_site_index(id),
        };
        if let Some(destination) = destination {
            destination.reserve(&mut self.values);
        }
        self.push_value(row);
        Ok(ConstValueId(index))
    }

    /// Finalisation reads bound edges directly. Ordinary constant occurrences reuse content.
    ///
    /// WHY: composite nodes queue their children on an explicit stack, so ingestion depth is
    /// bounded by the heap rather than the thread stack. Children complete in source order, so
    /// rows are inserted in child-before-parent order.
    pub(crate) fn ingest_view(
        &mut self,
        expression: ExpressionView<'_>,
        type_environment: &TypeEnvironment,
        strings: &mut StringTable,
        template_builder: &mut impl FnMut(&Template) -> Result<ConstTemplateValue, ConstValueStoreError>,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        match IngestDestination::Direct(self).ingest(
            expression,
            type_environment,
            strings,
            &mut |template| template_builder(template).map(StagedTemplateValue::Template),
            false,
        )? {
            IngestedOrderedOperand::Value(value) => Ok(value),
            IngestedOrderedOperand::Members(_) => {
                unreachable!("ordinary ingestion selects one value")
            }
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "staged template ingestion borrows the type and text owners independently of its transaction"
    )]
    pub(crate) fn ingest_staged_view(
        &mut self,
        expression: ExpressionView<'_>,
        types: &TypeEnvironment,
        strings: &mut StringTable,
        template_builder: &mut impl FnMut(
            &Template,
        ) -> Result<StagedTemplateValue, ConstValueStoreError>,
        budget: &mut impl StagedValueBudget<TemplateError>,
        splice: bool,
        before_publish: impl FnOnce(usize) -> Result<(), TemplateError>,
    ) -> Result<IngestedOrderedOperand, TemplateError> {
        self.stage_values_with_budget(budget, |candidate, budget| {
            let root = IngestDestination::Staged { candidate, budget }.ingest(
                expression,
                types,
                strings,
                template_builder,
                splice,
            )?;
            before_publish(root.roots().len())?;
            Ok(Some(root))
        })?
        .ok_or_else(|| ingest_invariant("Selected aggregate has no staged result.").into())
    }

    pub(crate) fn insert_template_value(
        &mut self,
        expression: ExpressionView<'_>,
        result: ConstTemplateValue,
    ) -> Result<ConstValueId, ConstValueStoreError> {
        let (metadata, payload, check_charge) = const_template_content(expression, result)?;
        let value = self.insert_value(metadata, payload)?;
        if let Some(mut charge) = check_charge {
            // Only the inserted row can make the charge non-refundable.
            charge.set_bytes(0);
        }
        Ok(value)
    }
}

fn const_template_content(
    expression: ExpressionView<'_>,
    result: ConstTemplateValue,
) -> Result<
    (
        ConstValueMetadata,
        ConstValuePayload,
        Option<ConstMemoryCharge>,
    ),
    ConstValueStoreError,
> {
    let (payload, kind, provenance, check_charge) = match result {
        ConstTemplateValue::Folded { value, provenance } => (
            ConstValuePayload::String(value),
            ConstValueKind::RenderableTemplate,
            provenance,
            None,
        ),
        ConstTemplateValue::Portable {
            template,
            sites,
            check_charge,
            kind,
            folded,
            provenance,
        } => (
            ConstValuePayload::Template {
                template: StoredConstTemplate::Portable {
                    pattern: template,
                    authored_insert: matches!(kind, ConstValueKind::SlotInsertTemplate)
                        .then(|| expression.id()),
                    sites: Some(sites),
                },
                folded,
            },
            kind,
            provenance,
            check_charge,
        ),
        ConstTemplateValue::Local {
            output,
            schema,
            kind,
            pattern,
            sites,
            check_charge,
            provenance,
        } => (
            ConstValuePayload::Template {
                template: StoredConstTemplate::Local {
                    output,
                    schema,
                    authored: expression.id(),
                    pattern,
                    sites,
                },
                folded: None,
            },
            kind,
            provenance,
            check_charge,
        ),
    };
    let mut metadata = ConstValueStore::metadata_from_view(expression, kind)?;
    metadata.synthetic_interface_provenance =
        metadata.synthetic_interface_provenance.union(&provenance);
    Ok((metadata, payload, check_charge))
}

impl IngestDestination<'_, '_> {
    fn ingest(
        &mut self,
        expression: ExpressionView<'_>,
        type_environment: &TypeEnvironment,
        strings: &mut StringTable,
        template_builder: &mut impl FnMut(
            &Template,
        ) -> Result<StagedTemplateValue, ConstValueStoreError>,
        splice: bool,
    ) -> Result<IngestedOrderedOperand, TemplateError> {
        let mut work = Vec::new();
        if splice {
            let ExpressionOperationView::Collection(items) = expression.operation() else {
                return Err(self.unfolded(
                    expression.span(),
                    "Splice source did not fold to a collection.",
                ));
            };
            self.step()?;
            self.reserve(&mut work, items.len())?;
            work.extend(items.iter().map(IngestFrame::Visit));
            work.reverse();
        } else if let Some(id) =
            self.ingest_visit(expression, type_environment, template_builder, &mut work)?
        {
            return Ok(IngestedOrderedOperand::Value(id));
        }
        let mut results = Vec::new();
        while let Some(frame) = work.pop() {
            let id = match frame {
                IngestFrame::Visit(expression) => match self.ingest_visit(
                    expression,
                    type_environment,
                    template_builder,
                    &mut work,
                )? {
                    Some(id) => id,
                    None => continue,
                },
                IngestFrame::Finish {
                    expression,
                    pending,
                } => self.ingest_finish(
                    expression,
                    pending,
                    type_environment,
                    strings,
                    &mut results,
                )?,
            };
            self.reserve(&mut results, 1)?;
            results.push(id);
        }
        let work_bytes = work.capacity() * std::mem::size_of::<IngestFrame<'_>>();
        drop(work);
        self.release(work_bytes);
        if splice {
            return Ok(IngestedOrderedOperand::Members(results));
        }
        let [root] = results.as_slice() else {
            return Err(
                ingest_invariant("Constant ingestion did not produce one root value.").into(),
            );
        };
        let root = *root;
        let bytes = results.capacity() * std::mem::size_of::<ConstValueId>();
        drop(results);
        self.release(bytes);
        Ok(IngestedOrderedOperand::Value(root))
    }

    fn unfolded(&self, span: Option<SourceSpan>, invariant: &'static str) -> TemplateError {
        match self {
            Self::Direct(_) => ingest_invariant(invariant).into(),
            Self::Staged { .. } => templates::invalid_template_structure(
                InvalidTemplateStructureReason::NonFoldableConstTemplate,
                span,
            )
            .into(),
        }
    }

    /// Ingest one expression node. Leaves and templates complete here and return their id.
    /// Composite nodes queue a `Finish` frame ahead of their children and return `None`.
    fn ingest_visit<'a>(
        &mut self,
        expression: ExpressionView<'a>,
        type_environment: &TypeEnvironment,
        template_builder: &mut impl FnMut(
            &Template,
        ) -> Result<StagedTemplateValue, ConstValueStoreError>,
        work: &mut Vec<IngestFrame<'a>>,
    ) -> Result<Option<ConstValueId>, TemplateError> {
        self.step()?;
        let type_id = expression.value_type_id()?;
        match expression.operation() {
            ExpressionOperationView::Constant(id) => {
                self.store().require_value(id)?;
                if self.store().metadata(id).map(|metadata| metadata.type_id) != Some(type_id) {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "Constant occurrence has a foreign type.",
                    )
                    .into());
                }
                self.occurrence(expression, id).map(Some)
            }
            ExpressionOperationView::Reference(path) => {
                let Some(id) = self.store().value_for_path(&path) else {
                    return Err(self.unfolded(
                        expression.span(),
                        "Constant reference has no folded binding.",
                    ));
                };
                self.occurrence(expression, id).map(Some)
            }
            ExpressionOperationView::Collection(items) => {
                self.queue_children(
                    work,
                    IngestFrame::Finish {
                        expression,
                        pending: IngestPending::Collection,
                    },
                    items.iter(),
                )?;
                Ok(None)
            }
            ExpressionOperationView::Map(entries) => {
                self.queue_children(
                    work,
                    IngestFrame::Finish {
                        expression,
                        pending: IngestPending::Map,
                    },
                    entries.keys_and_values(),
                )?;
                Ok(None)
            }
            ExpressionOperationView::Struct { fields } => {
                self.queue_children(
                    work,
                    IngestFrame::Finish {
                        expression,
                        pending: IngestPending::Record,
                    },
                    fields.iter().map(|field| field.value()),
                )?;
                Ok(None)
            }
            ExpressionOperationView::Choice { tag, fields } => {
                let nominal_path = *type_environment.nominal_path(type_id).ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "Folded choice has no canonical nominal identity.",
                    )
                })?;
                self.queue_children(
                    work,
                    IngestFrame::Finish {
                        expression,
                        pending: IngestPending::Choice { nominal_path, tag },
                    },
                    fields.iter().map(|field| field.value()),
                )?;
                Ok(None)
            }
            ExpressionOperationView::Range { start, end, .. } => {
                self.queue_children(
                    work,
                    IngestFrame::Finish {
                        expression,
                        pending: IngestPending::Range,
                    },
                    [start, end].into_iter(),
                )?;
                Ok(None)
            }
            ExpressionOperationView::Coerce {
                value,
                operation: CoercionOperation::ToType(target),
            } => {
                let inner_type = value.value_type_id()?;
                self.queue_children(
                    work,
                    IngestFrame::Finish {
                        expression,
                        pending: IngestPending::Coerce { target, inner_type },
                    },
                    [value].into_iter(),
                )?;
                Ok(None)
            }
            ExpressionOperationView::Template(template) => {
                let result = match template_builder(template)? {
                    StagedTemplateValue::Template(template) => template,
                    StagedTemplateValue::Existing(id) => {
                        return self.occurrence(expression, id).map(Some);
                    }
                };
                if let Self::Direct(store) = self {
                    return Ok(Some(store.insert_template_value(expression, result)?));
                }
                let bytes = expression
                    .occurrence_facts()
                    .map_or(0, |facts| facts.provenance.owned_allocation_bytes());
                self.charge(bytes)?;
                let (metadata, payload, check_charge) = const_template_content(expression, result)?;
                debug_assert!(
                    check_charge.is_none(),
                    "staged insertion only receives folded text"
                );
                self.insert(metadata, payload).map(Some)
            }
            _ => Err(self.unfolded(
                expression.span(),
                "Unfolded operation reached constant ingestion.",
            )),
        }
    }

    /// Build one composite row once its children are complete on top of `results`.
    fn ingest_finish(
        &mut self,
        expression: ExpressionView<'_>,
        pending: IngestPending,
        type_environment: &TypeEnvironment,
        strings: &mut StringTable,
        results: &mut Vec<ConstValueId>,
    ) -> Result<ConstValueId, TemplateError> {
        self.step()?;
        self.charge(
            expression
                .occurrence_facts()
                .map_or(0, |facts| facts.provenance.owned_allocation_bytes()),
        )?;
        let payload = match pending {
            IngestPending::Collection => {
                let ExpressionOperationView::Collection(items) = expression.operation() else {
                    return Err(ingest_invariant("Collection row lost its expression.").into());
                };
                let start = child_start(results, items.len())?;
                if expression.value_type_id()? == type_environment.builtins().string {
                    let bytes = results[start..].iter().try_fold(0usize, |bytes, &id| {
                        let payload = match self {
                            Self::Direct(store) => store.payload(id),
                            Self::Staged { candidate, .. } => candidate.payload(id),
                        };
                        match payload {
                            Some(ConstValuePayload::Char(scalar)) => {
                                Ok(bytes.saturating_add(scalar.len_utf8()))
                            }
                            _ => Err(ingest_invariant(
                                "Text construction retained a non-character member.",
                            )),
                        }
                    })?;
                    self.charge(bytes)?;
                    let mut text = String::with_capacity(bytes);
                    for id in results.drain(start..) {
                        self.step()?;
                        let payload = match self {
                            Self::Direct(store) => store.payload(id),
                            Self::Staged { candidate, .. } => candidate.payload(id),
                        };
                        let Some(ConstValuePayload::Char(scalar)) = payload else {
                            return Err(ingest_invariant(
                                "Text construction retained a non-character member.",
                            )
                            .into());
                        };
                        text.push(*scalar);
                    }
                    ConstValuePayload::String(ConstStringValue::Text(strings.get_or_intern(text)))
                } else {
                    self.charge(items.len() * std::mem::size_of::<ConstValueId>())?;
                    ConstValuePayload::Collection(results.drain(start..).collect())
                }
            }
            IngestPending::Map => {
                let ExpressionOperationView::Map(entries) = expression.operation() else {
                    return Err(ingest_invariant("Map row lost its expression.").into());
                };
                let start = child_start(results, entries.len() * 2)?;
                self.charge(entries.len() * std::mem::size_of::<MapEntry<ConstValueId>>())?;
                ConstValuePayload::Map(drain_map_entries(results, start))
            }
            IngestPending::Record => {
                let ExpressionOperationView::Struct { fields } = expression.operation() else {
                    return Err(ingest_invariant("Record row lost its expression.").into());
                };
                self.charge(fields.len() * std::mem::size_of::<ConstValueField>())?;
                ConstValuePayload::Record(take_fields(results, fields.iter())?)
            }
            IngestPending::Choice { nominal_path, tag } => {
                let ExpressionOperationView::Choice { fields, .. } = expression.operation() else {
                    return Err(ingest_invariant("Choice row lost its expression.").into());
                };
                self.charge(fields.len() * std::mem::size_of::<ConstValueField>())?;
                ConstValuePayload::Choice {
                    nominal_path,
                    tag: tag as usize,
                    fields: take_fields(results, fields.iter())?,
                }
            }
            IngestPending::Range => {
                let end = pop_child(results)?;
                let start = pop_child(results)?;
                ConstValuePayload::Range { start, end }
            }
            IngestPending::Coerce { target, inner_type } => {
                let value = pop_child(results)?;
                if type_environment.option_inner_type(target) == Some(inner_type) {
                    ConstValuePayload::OptionSome(value)
                } else {
                    ConstValuePayload::Coerced(value)
                }
            }
        };
        self.insert(
            ConstValueStore::metadata_from_view(expression, ConstValueKind::Composite)?,
            payload,
        )
    }
}

impl ConstValueStore {
    /// Builds metadata whose type the caller supplies. Multi-slot results have no single value
    /// type, so the slot materialiser passes each slot's builtin or optional type explicitly.
    pub(crate) fn metadata_for_type(
        expression: ExpressionView<'_>,
        type_id: TypeId,
        value_kind: ConstValueKind,
    ) -> ConstValueMetadata {
        ConstValueMetadata {
            type_id,
            value_mode: expression.value_mode(),
            span: expression.span(),
            contains_regular_division: expression.classification().contains_regular_division,
            synthetic_interface_provenance: expression
                .occurrence_facts()
                .map(|facts| facts.provenance.clone())
                .unwrap_or_default(),
            value_kind,
        }
    }

    pub(crate) fn metadata_from_view(
        expression: ExpressionView<'_>,
        value_kind: ConstValueKind,
    ) -> Result<ConstValueMetadata, InfrastructureFailure> {
        Ok(Self::metadata_for_type(
            expression,
            expression.value_type_id()?,
            value_kind,
        ))
    }

    pub(crate) fn value(&self, id: ConstValueId) -> Option<&ConstValue> {
        self.values.get(id.index())
    }

    pub(crate) fn metadata(&self, id: ConstValueId) -> Option<&ConstValueMetadata> {
        self.value(id).map(|value| &value.metadata)
    }

    pub(crate) fn payload(&self, id: ConstValueId) -> Option<&ConstValuePayload> {
        let value = self.value(id)?;
        value
            .payload
            .as_ref()
            .or_else(|| self.value(value.shared_allocation?)?.payload.as_ref())
    }

    /// Payload owned by this row, excluding any shared definition it references.
    pub(crate) fn owned_payload(&self, id: ConstValueId) -> Option<&ConstValuePayload> {
        self.value(id)?.payload.as_ref()
    }

    /// Identity of the allocation definition shared by this row, if any.
    pub(crate) fn shared_allocation(&self, id: ConstValueId) -> Option<ConstValueId> {
        self.value(id)?.shared_allocation
    }

    /// A field projection need not materialise the other members of its record.
    pub(crate) fn stored_template_escape(
        &self,
        id: ConstValueId,
        include_record_members: bool,
    ) -> Option<InvalidTemplateStructureReason> {
        let verdict = self.value(id)?.structural;
        let kind = if include_record_members {
            verdict.contained
        } else {
            verdict.direct
        };
        kind.map(StoredTemplateKind::escape_reason)
    }

    pub(crate) fn structural_template_kind(&self, id: ConstValueId) -> Option<StoredTemplateKind> {
        self.value(id)?.structural.direct
    }

    pub(crate) fn value_for_path(&self, path: &PathId) -> Option<ConstValueId> {
        self.values_by_path.get(path).map(|binding| binding.value)
    }

    pub(super) fn first_local_definition(
        &self,
        path: PathId,
        value: ConstValueId,
    ) -> Option<usize> {
        let binding = self.values_by_path.get(&path)?;
        if binding.value == value {
            binding.first_local_definition
        } else {
            None
        }
    }

    pub(crate) fn bound_string_for_path(&self, path: &PathId) -> Option<ConstValueId> {
        self.value_for_path(path)
            .filter(|id| matches!(self.payload(*id), Some(ConstValuePayload::String(_))))
    }

    /// Collect the already classified values that cannot materialise in an executable body.
    pub(in crate::compiler_frontend::ast) fn stored_template_artifacts(
        &self,
    ) -> FxHashMap<ConstValueId, InvalidTemplateStructureReason> {
        self.values
            .iter()
            .enumerate()
            .filter_map(|(index, value)| {
                Some((
                    ConstValueId(index as u32),
                    value.structural.contained?.escape_reason(),
                ))
            })
            .collect()
    }

    /// Select the member of a folded const record that a field expression reads as a value.
    pub(in crate::compiler_frontend::ast) fn selected_const_record_field(
        &self,
        mut expression: ExpressionView<'_>,
        path_fork: &PathInternerFork,
    ) -> Option<ConstValueId> {
        let ExpressionOperationView::FieldAccess { base, field, .. } = expression.operation()
        else {
            return None;
        };
        let mut fields = vec![field];
        expression = base;
        while let ExpressionOperationView::FieldAccess { base, field, .. } = expression.operation()
        {
            fields.push(field);
            expression = base;
        }
        let mut selected = match expression.operation() {
            ExpressionOperationView::Constant(id) => id,
            ExpressionOperationView::Reference(path) => self.value_for_path(&path)?,
            _ => return None,
        };
        for field in fields.into_iter().rev() {
            selected = self.field_value(selected, field, path_fork)?;
        }
        Some(selected)
    }

    /// Dependencies of the selected folded String, excluding unresolved composition content.
    pub(crate) fn folded_string_provenance(
        &self,
        mut id: ConstValueId,
    ) -> Option<Cow<'_, SyntheticInterfaceProvenance>> {
        let mut selected = id;
        let mut provenance = loop {
            match self.payload(selected)? {
                ConstValuePayload::String(_) => {
                    break Cow::Borrowed(&self.metadata(selected)?.synthetic_interface_provenance);
                }
                ConstValuePayload::Template {
                    template,
                    folded: Some(_),
                } => break Cow::Borrowed(&template.pattern().folded_provenance),
                ConstValuePayload::Coerced(inner) => selected = *inner,
                _ => return None,
            }
        };

        // Occurrence facts on transparent wrappers belong to this read. Find the String first so
        // unrelated values never allocate, and keep the selected template fact separate from its
        // declaration's aggregate metadata.
        while id != selected {
            let wrapper = &self.metadata(id)?.synthetic_interface_provenance;
            if !wrapper.is_subset_of(provenance.as_ref()) {
                provenance = if provenance.is_subset_of(wrapper) {
                    Cow::Borrowed(wrapper)
                } else {
                    Cow::Owned(provenance.union(wrapper))
                };
            }
            let ConstValuePayload::Coerced(inner) = self.payload(id)? else {
                return None;
            };
            id = *inner;
        }
        Some(provenance)
    }

    /// Reads one expression's folded payload from the authoritative constant graph.
    ///
    /// WHAT: resolves a folded constant and a named constant reference to the same payload row.
    /// WHY: decided conditions, assertion messages and known map keys must treat a named constant
    /// and its literal equivalent identically, without literal-only classifiers in consumers.
    pub(crate) fn folded_payload(
        &self,
        expression: ExpressionView<'_>,
    ) -> Option<&ConstValuePayload> {
        let value_id = match expression.operation() {
            ExpressionOperationView::Constant(id) => id,
            ExpressionOperationView::Reference(path) => self.value_for_path(&path)?,
            _ => return None,
        };
        self.payload(value_id)
    }

    /// Reads one expression's folded `Bool` value. Exit analysis and assertion-message
    /// validation share this one "is this Bool expression already decided" fact.
    pub(crate) fn folded_bool_value(&self, expression: ExpressionView<'_>) -> Option<bool> {
        match self.folded_payload(expression) {
            Some(ConstValuePayload::Bool(value)) => Some(*value),
            _ => None,
        }
    }

    /// Iterate module-constant rows as complete borrowed views.
    ///
    /// WHAT: yields each row's path, id and metadata together.
    /// WHY: a row's id was minted by this store and its value node was pushed before the row,
    /// so the metadata always exists. Handing out a bare id forces every consumer to look the
    /// metadata up again and invent a meaning for a miss that cannot happen. Yielding the view
    /// removes the lookup and those branches with it.
    pub(crate) fn iter_module_constant_views(&self) -> impl Iterator<Item = ConstValueRowView<'_>> {
        self.rows.iter().map(|row| ConstValueRowView {
            path: &row.path,
            id: row.value,
            metadata: &self.values[row.value.index()].metadata,
        })
    }

    pub(crate) fn module_constant_paths(&self) -> impl Iterator<Item = &PathId> {
        self.rows.iter().map(|row| &row.path)
    }

    pub(crate) fn field_value(
        &self,
        id: ConstValueId,
        field: StringId,
        path_fork: &PathInternerFork,
    ) -> Option<ConstValueId> {
        let fields = match self.payload(id)? {
            ConstValuePayload::Record(fields) | ConstValuePayload::Choice { fields, .. } => fields,
            ConstValuePayload::Coerced(inner) => return self.field_value(*inner, field, path_fork),
            _ => return None,
        };
        fields
            .iter()
            .find(|entry| path_fork.component(entry.name) == Some(field))
            .map(|entry| entry.value)
    }

    /// The text-only string accessor.
    ///
    /// Piece-bearing strings have no final text until the builder resolves each piece's URL
    /// context, so the accessor reports none instead of flattening structure.
    #[cfg(test)]
    pub(crate) fn string_value(&self, id: ConstValueId) -> Option<StringId> {
        match self.payload(id)? {
            ConstValuePayload::String(ConstStringValue::Text(value)) => Some(*value),
            ConstValuePayload::Template {
                folded: Some(ConstStringValue::Text(value)),
                ..
            } => Some(*value),
            ConstValuePayload::Coerced(value) => self.string_value(*value),
            _ => None,
        }
    }

    /// Descend into each marked allocation once; ordinary row identity is not allocation identity.
    fn scan_allocations(
        &self,
        roots: &[ConstValueId],
        allocations: &mut FxHashMap<ConstValueId, AllocationFoldState>,
    ) -> Result<(), InfrastructureFailure> {
        use std::collections::hash_map::Entry;

        let mut pending = Vec::new();
        for &root in roots {
            let mut next = Some(root);
            while let Some(id) = next.take().or_else(|| pending.pop()) {
                let value = self
                    .value(id)
                    .ok_or_else(|| fold_value_missing_error::<InfrastructureFailure>(id))?;
                let payload = if let Some(definition) = value.shared_allocation {
                    let payload = self
                        .value(definition)
                        .filter(|target| {
                            target.shared_allocation == Some(definition)
                                && target.metadata.type_id == value.metadata.type_id
                                && (definition == id
                                    || (definition.index() < id.index() && value.payload.is_none()))
                        })
                        .and_then(|target| target.payload.as_ref())
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::ConstantEvaluation,
                                "Folded reference has no same-type allocation definition.",
                            )
                        })?;
                    match allocations.entry(definition) {
                        Entry::Vacant(entry) => {
                            entry.insert(AllocationFoldState::Once);
                        }
                        Entry::Occupied(mut entry) => {
                            *entry.get_mut() = AllocationFoldState::Repeated;
                            continue;
                        }
                    }
                    payload
                } else {
                    value
                        .payload
                        .as_ref()
                        .ok_or_else(|| fold_value_missing_error::<InfrastructureFailure>(id))?
                };
                // Template pieces and receiver defaults are independent fold roots, so their
                // allocations must not count towards the enclosing graph.
                if !matches!(payload, ConstValuePayload::Template { .. }) {
                    try_visit_payload_children(payload, |child| {
                        pending.push(child);
                        Ok::<_, InfrastructureFailure>(())
                    })?;
                }
            }
        }
        Ok(())
    }

    /// Map one value graph through the common postorder visitor.
    ///
    /// Depth-dependent work stays on the heap. Each edge produces its own `T`, including
    /// repeated children, and callbacks and field validation retain authored depth-first order.
    /// Leaf roots reach the callback before either scratch vector allocates.
    pub(crate) fn fold_value<T, E>(
        &self,
        id: ConstValueId,
        visitor: &mut impl FnMut(&ConstValueMetadata, ConstValueVisit<'_, T>) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<InfrastructureFailure>,
    {
        self.fold_value_impl(
            id,
            &mut FoldScratch::new(),
            None,
            &mut |value, event| match event {
                ConstValueGraphVisit::Value { visit, .. } => visitor(&value.metadata, visit),
                ConstValueGraphVisit::Reference(_) => {
                    unreachable!("tree fold expands every occurrence")
                }
            },
        )
    }

    /// Map one authored graph, emitting only genuinely shared allocations as definitions/refs.
    pub(crate) fn fold_value_graph<T, E>(
        &self,
        id: ConstValueId,
        visitor: &mut impl FnMut(&ConstValue, ConstValueGraphVisit<'_, T>) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<InfrastructureFailure>,
    {
        self.fold_value_graph_roots(std::slice::from_ref(&id), visitor)
            .next()
            .ok_or_else(fold_stack_error::<E>)?
    }

    /// Fold roots in slot order, numbering repeated definitions at their first authored
    /// occurrence and completing them after their dependencies. Scratch and definition
    /// indices are shared only by these roots. Leaf roots need neither a stack nor a table.
    pub(crate) fn fold_value_graph_roots<T, E>(
        &self,
        roots: &[ConstValueId],
        mut visitor: impl FnMut(&ConstValue, ConstValueGraphVisit<'_, T>) -> Result<T, E>,
    ) -> impl Iterator<Item = Result<T, E>>
    where
        E: From<InfrastructureFailure>,
    {
        let mut scratch = FoldScratch::new();
        let mut graph = GraphFold {
            roots,
            allocations: None,
            next_definition: 0,
        };
        let mut remaining = roots;
        std::iter::from_fn(move || {
            let (&root, tail) = remaining.split_first()?;
            let result = self.fold_value_impl(root, &mut scratch, Some(&mut graph), &mut visitor);
            remaining = if result.is_ok() { tail } else { &[] };
            Some(result)
        })
    }

    fn fold_value_impl<'a, T, E>(
        &'a self,
        root: ConstValueId,
        scratch: &mut FoldScratch<'a, T>,
        mut graph: Option<&mut GraphFold<'_>>,
        visitor: &mut impl FnMut(&ConstValue, ConstValueGraphVisit<'_, T>) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<InfrastructureFailure>,
    {
        let FoldScratch { work, results } = scratch;
        let mut next = Some(FoldFrame::Visit(root));

        while let Some(frame) = next {
            let mut coerced_inner_type = None;
            let (value, visit) = match frame {
                FoldFrame::Finish {
                    value,
                    payload,
                    result_start,
                } => {
                    let visit = match payload {
                        ConstValuePayload::Collection(items) => {
                            if results.len().checked_sub(result_start) != Some(items.len()) {
                                return Err(fold_stack_error::<E>());
                            }
                            ConstValueVisit::Collection(results.drain(result_start..).collect())
                        }
                        ConstValuePayload::Map(entries) => {
                            if results.len().checked_sub(result_start) != Some(entries.len() * 2) {
                                return Err(fold_stack_error::<E>());
                            }
                            ConstValueVisit::Map(drain_map_entries(results, result_start))
                        }
                        ConstValuePayload::Record(fields) => ConstValueVisit::Record(
                            self.drain_fold_fields::<T, E>(fields, results, result_start)?,
                        ),
                        ConstValuePayload::Choice { tag, fields, .. } => ConstValueVisit::Choice {
                            tag: *tag,
                            fields: self.drain_fold_fields::<T, E>(
                                fields,
                                results,
                                result_start,
                            )?,
                        },
                        ConstValuePayload::Range { .. } => {
                            if results.len().checked_sub(result_start) != Some(2) {
                                return Err(fold_stack_error::<E>());
                            }
                            let end = results.pop().ok_or_else(fold_stack_error::<E>)?;
                            let start = results.pop().ok_or_else(fold_stack_error::<E>)?;
                            ConstValueVisit::Range { start, end }
                        }
                        ConstValuePayload::Coerced(inner) => {
                            if results.len().checked_sub(result_start) != Some(1) {
                                return Err(fold_stack_error::<E>());
                            }
                            if graph
                                .as_ref()
                                .and_then(|graph| graph.allocations.as_ref())
                                .is_some_and(|allocations| !allocations.is_empty())
                            {
                                let metadata = self
                                    .metadata(*inner)
                                    .ok_or_else(|| fold_value_missing_error::<E>(*inner))?;
                                coerced_inner_type = Some(metadata.type_id);
                            }
                            ConstValueVisit::Coerced(
                                results.pop().ok_or_else(fold_stack_error::<E>)?,
                            )
                        }
                        ConstValuePayload::OptionSome(_) => {
                            if results.len().checked_sub(result_start) != Some(1) {
                                return Err(fold_stack_error::<E>());
                            }
                            ConstValueVisit::OptionSome(
                                results.pop().ok_or_else(fold_stack_error::<E>)?,
                            )
                        }
                        ConstValuePayload::Number(_)
                        | ConstValuePayload::FixedScalar(_)
                        | ConstValuePayload::Bool(_)
                        | ConstValuePayload::Char(_)
                        | ConstValuePayload::String(_)
                        | ConstValuePayload::OptionNone
                        | ConstValuePayload::Template { .. } => {
                            return Err(fold_stack_error::<E>());
                        }
                    };
                    (value, visit)
                }
                FoldFrame::Visit(id) | FoldFrame::Field(id) => {
                    let value = self.value(id).ok_or_else(|| match frame {
                        FoldFrame::Field(_) => E::from(InfrastructureFailure::internal(CompilerStage::ConstantEvaluation, format!(
                            "ConstValueStore field value id {:?} is outside the module value graph.",
                            id
                        ))),
                        _ => fold_value_missing_error::<E>(id),
                    })?;
                    let reference = if let (Some(definition), Some(graph)) =
                        (value.shared_allocation, graph.as_deref_mut())
                    {
                        if graph.allocations.is_none() {
                            let mut allocations = FxHashMap::default();
                            self.scan_allocations(graph.roots, &mut allocations)?;
                            allocations
                                .retain(|_, state| matches!(state, AllocationFoldState::Repeated));
                            graph.allocations = Some(allocations);
                        }
                        match graph
                            .allocations
                            .as_mut()
                            .and_then(|allocations| allocations.get_mut(&definition))
                        {
                            Some(AllocationFoldState::Complete(index)) => Some(*index),
                            Some(AllocationFoldState::Visiting(_)) => {
                                return Err(InfrastructureFailure::internal(
                                    CompilerStage::ConstantEvaluation,
                                    "Folded reference targets an incomplete allocation definition.",
                                )
                                .into());
                            }
                            Some(state) => {
                                *state = AllocationFoldState::Visiting(graph.next_definition);
                                graph.next_definition += 1;
                                None
                            }
                            None => None,
                        }
                    } else {
                        None
                    };
                    if let Some(index) = reference {
                        let mapped = visitor(value, ConstValueGraphVisit::Reference(index))?;
                        if work.is_empty() {
                            return Ok(mapped);
                        }
                        results.push(mapped);
                        next = work.pop();
                        continue;
                    }
                    let result_start = results.len();
                    let payload = self
                        .payload(id)
                        .ok_or_else(|| fold_value_missing_error::<E>(id))?;
                    let visit = match payload {
                        ConstValuePayload::Number(number) => ConstValueVisit::Number(number),
                        ConstValuePayload::FixedScalar(scalar) => {
                            ConstValueVisit::FixedScalar(*scalar)
                        }
                        ConstValuePayload::Bool(boolean) => ConstValueVisit::Bool(*boolean),
                        ConstValuePayload::Char(character) => ConstValueVisit::Char(*character),
                        ConstValuePayload::String(string) => ConstValueVisit::String(string),
                        ConstValuePayload::OptionNone => ConstValueVisit::OptionNone,
                        ConstValuePayload::Template { template, folded } => {
                            ConstValueVisit::Template {
                                template,
                                folded: folded.as_ref(),
                            }
                        }
                        ConstValuePayload::Collection(items) => {
                            work.push(FoldFrame::Finish {
                                value,
                                payload,
                                result_start,
                            });
                            work.extend(items.iter().rev().copied().map(FoldFrame::Visit));
                            next = work.pop();
                            continue;
                        }
                        ConstValuePayload::Map(entries) => {
                            work.push(FoldFrame::Finish {
                                value,
                                payload,
                                result_start,
                            });
                            work.extend(entries.iter().rev().flat_map(|entry| {
                                [FoldFrame::Visit(entry.value), FoldFrame::Visit(entry.key)]
                            }));
                            next = work.pop();
                            continue;
                        }
                        ConstValuePayload::Record(fields)
                        | ConstValuePayload::Choice { fields, .. } => {
                            work.push(FoldFrame::Finish {
                                value,
                                payload,
                                result_start,
                            });
                            work.extend(
                                fields
                                    .iter()
                                    .rev()
                                    .map(|field| FoldFrame::Field(field.value)),
                            );
                            next = work.pop();
                            continue;
                        }
                        ConstValuePayload::Range { start, end } => {
                            work.push(FoldFrame::Finish {
                                value,
                                payload,
                                result_start,
                            });
                            work.push(FoldFrame::Visit(*end));
                            work.push(FoldFrame::Visit(*start));
                            next = work.pop();
                            continue;
                        }
                        ConstValuePayload::Coerced(child)
                        | ConstValuePayload::OptionSome(child) => {
                            work.push(FoldFrame::Finish {
                                value,
                                payload,
                                result_start,
                            });
                            work.push(FoldFrame::Visit(*child));
                            next = work.pop();
                            continue;
                        }
                    };
                    (value, visit)
                }
            };

            let definition = value.shared_allocation.and_then(|id| {
                let state = graph.as_deref_mut()?.allocations.as_mut()?.get_mut(&id)?;
                if let AllocationFoldState::Visiting(index) = *state {
                    *state = AllocationFoldState::Complete(index);
                    Some(index)
                } else {
                    None
                }
            });
            let mapped = visitor(
                value,
                ConstValueGraphVisit::Value {
                    visit,
                    definition,
                    coerced_inner_type,
                },
            )?;
            if work.is_empty() {
                return Ok(mapped);
            }
            results.push(mapped);
            next = work.pop();
        }
        Err(fold_stack_error::<E>())
    }

    /// Drain directly into the field vector required by the callback, without an intermediate
    /// child vector. Each field's immutable metadata was validated when its `Field` frame ran.
    fn drain_fold_fields<'a, T, E>(
        &self,
        fields: &'a [ConstValueField],
        results: &mut Vec<T>,
        result_start: usize,
    ) -> Result<Vec<ConstValueFieldVisit<'a, T>>, E>
    where
        E: From<InfrastructureFailure>,
    {
        if results.len().checked_sub(result_start) != Some(fields.len()) {
            return Err(fold_stack_error::<E>());
        }
        Ok(results
            .drain(result_start..)
            .zip(fields)
            .map(|(value, field)| ConstValueFieldVisit {
                name: &field.name,
                type_id: self.values[field.value.index()].metadata.type_id,
                value,
            })
            .collect())
    }

    /// Validate every stored node's semantic type against the final module environment.
    pub(crate) fn validate_type_ids(
        &self,
        type_environment: &TypeEnvironment,
    ) -> Result<(), InfrastructureFailure> {
        for value in &self.values {
            if type_environment.get(value.metadata.type_id).is_none() {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    format!(
                        "ConstValueStore contains unresolved TypeId({}).",
                        value.metadata.type_id.0
                    ),
                ));
            }
        }
        Ok(())
    }
}
