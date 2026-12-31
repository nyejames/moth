//! Core template data types and the durable `Template` handle.
//!
//! WHAT: defines slot keys, directive kinds, template node classifications, the
//!       durable `Template` handle, and shared formatter/style vocabulary consumed
//!       throughout AST template processing.
//! WHY: templates are a first-class Moth construct; this module owns the
//!      durable `Template` value and the shared vocabulary used by parsing,
//!      folding, slot routing, and runtime-handoff preparation.

use crate::compiler_frontend::ast::const_values::store::ConstValueId;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::formatter_contract::{
    FormatterAnchorId, FormatterInput, FormatterOutput,
};
use crate::compiler_frontend::ast::templates::styles::whitespace::TemplateWhitespacePassProfile;
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionOutput, TemplateIrStore, TemplateTirPhase, TemplateTirReference,
};
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, OrderedConstructionRestriction};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::{SourceSpan, SourceSpanCover};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

use std::sync::Arc;

// -------------------------
//  Slot Keys
// -------------------------

/// Unique identifier for a template slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SlotKey {
    /// The default unnamed slot (`from`).
    Default,
    /// A named slot (`from name`).
    Named(StringId),
    /// A positional slot used in composition.
    Positional(usize),
}

impl SlotKey {
    pub fn named(name: StringId) -> Self {
        Self::Named(name)
    }

    pub(crate) fn name(self) -> Option<StringId> {
        match self {
            Self::Named(name) => Some(name),
            Self::Default | Self::Positional(_) => None,
        }
    }
}

/// One parsed `from` declaration.
///
/// WHAT: keeps the routing key apart from the compile-time default authored on
///       this specific slot occurrence.
/// WHY: defaults belong to occurrences, not keys. Repeated occurrences of the
///      same named key consume the same routed contributions but may fall back
///      to different values. The default stays a module-local constant id here;
///      TIR and public projection own its later materialisation.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SlotDeclaration {
    pub(crate) key: SlotKey,
    pub(crate) default: Option<ConstValueId>,
    pub(crate) collecting_fallback: Option<ConstructionOutput>,
    /// Present when the declaration names a type, so the key takes one value.
    pub(crate) parameter: Option<SlotParameter>,
}

impl SlotDeclaration {
    pub(crate) fn new(key: SlotKey, default: Option<ConstValueId>) -> Self {
        Self {
            key,
            default,
            collecting_fallback: None,
            parameter: None,
        }
    }
}

/// The contract of a `from` read which declares one typed value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SlotParameter {
    pub(crate) type_id: TypeId,
    /// How the supply is captured and replayed. Text and collections use their own
    /// construction. Every other type uses a collection of exactly one member, which
    /// stays internal because a read contributes the member, never the collection.
    /// A default is stored in this shape too.
    pub(crate) lane: ConstructionOutput,
    /// What an `[in key: ...]` body builds. Without one, its single expression is the value.
    /// An `[in key, value]` operand is always the value itself.
    pub(crate) body: Option<ConstructionOutput>,
    /// The `none` an optional type falls back to when its author gave no default.
    pub(crate) implied_default: bool,
    /// Interned original author of a publishable typed default, independent of its value.
    pub(crate) default_author: Option<super::tir::DefaultAuthor>,
    /// The `Bool?` of a lone `is true` or `is false`, which an explicit `Bool` replaces.
    pub(crate) implied_type: bool,
}

// -------------------------
//  Directive Kinds
// -------------------------

/// High-level classification of a template node.
#[derive(Clone, Debug, PartialEq)]
pub enum TemplateType {
    /// A template that produces a string at runtime.
    StringFunction,

    /// Fully compile-time-resolved template content. This can still contain unresolved
    /// slots, which makes it a compile-time wrapper rather than a direct string value.
    String,

    /// `[from]`, `[from name]` and `[from 1]` parse as dedicated template
    /// nodes, then become structural slot placeholders in the parent parser TIR.
    SlotDefinition(SlotDeclaration),

    /// `[if from key: ...]` parses as a dedicated conditional child template.
    ///
    /// WHAT: carries the receiving slot key from the head parser to the parent body
    /// recorder, which pairs it with the guard's own template as a TIR `SuppliedGuard`.
    /// WHY: the kind exists only while the guard is a child template awaiting its parent
    /// body. The parent rewrites the guard's own template kind to an ordinary template kind,
    /// so no kind-based consumer sees `Supplied` past parsing.
    Supplied(SlotKey),

    /// `[in name: ...]` and `[in name, value]` helpers carry a contribution that only an
    /// immediate parent template can consume during slot composition.
    SlotInsert(SlotKey),
}

/// Classifies how "constant" a template value is during AST evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateConstValueKind {
    /// Fully resolved final string value. Safe to materialize as a string slice before HIR.
    RenderableString,

    /// A template that wraps other content, such as unresolved slot placeholders.
    /// This is not automatically a backend-facing constant string in runtime paths.
    WrapperTemplate,

    /// AST composition helper (e.g., `in name: ...`) that must not escape as a
    /// backend-facing runtime value. Helper identity alone is not sufficient to
    /// prove validity when nested under a wrapper-owned final template value.
    SlotInsertHelper,

    /// Final template value still depends on runtime expressions.
    NonConst,
}

/// A template that is still a composition operand, not a storable value.
#[derive(Clone, Copy, Debug)]
pub(crate) enum StoredTemplateKind {
    OpenWrapper,
    Insert,
}

impl StoredTemplateKind {
    pub(crate) fn escape_reason(
        self,
    ) -> crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason {
        use crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason::*;
        match self {
            Self::OpenWrapper => OpenHeadWrapperNotApplied,
            Self::Insert => HelperOutsideWrapperSlot,
        }
    }
}

// -------------------------
//  Template Segment Origin
// -------------------------

/// Identifies where a template segment originated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateSegmentOrigin {
    /// Head segments are values/configuration injected before the body starts.
    /// They must never be reformatted by the current template style.
    Head,
    /// Body segments are literal body content, so they are eligible for style
    /// formatters such as markdown when they are compile-time-known strings.
    Body,
}

// -------------------------
//  Formatting Traits & Types
// -------------------------

/// Trait for directive-owned output formatters (e.g. `$md`).
///
/// Formatter factories are stored in the frontend style directive registry, which is shared
/// read-only across parallel tokenization/header parsing workers. A factory's produced
/// `Formatter` is stored on the parsed template's `Style`.
pub(crate) trait TemplateFormatter: Send + Sync {
    /// Whether this formatter reports source diagnostics against text after pre-format
    /// whitespace. When true, the adapter retains each text piece's authored span through
    /// that pass so diagnostics keep exact source locations.
    fn requires_authored_text_spans(&self) -> bool {
        false
    }

    /// Whether unresolved slots can remain opaque within one formatting run.
    fn accepts_slot_anchors(&self) -> bool {
        false
    }

    /// Return the unchanged IDs of `SlotBoundary` anchors that join their run.
    /// These are neither input positions nor the dense IDs of final formatting.
    fn inline_slot_anchors(
        &self,
        _input: FormatterInput,
        _string_table: &StringTable,
    ) -> Result<Vec<FormatterAnchorId>, TemplateError> {
        Ok(Vec::new())
    }

    fn format(
        &self,
        input: FormatterInput,
        diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
    ) -> Result<FormatterResult, TemplateError>;
}

impl std::fmt::Debug for dyn TemplateFormatter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TemplateFormatter")
    }
}

/// Run formatters see authored text and opaque children. Escaping instead consumes
/// the body after its children, slot reads and control flow have rendered.
#[derive(Clone, Debug)]
pub enum Formatter {
    Runs(RunFormatter),
    EscapeHtml,
}

#[derive(Clone, Debug)]
pub struct RunFormatter {
    /// Pre-format whitespace passes are run before parser-specific formatting.
    /// This allows directive-owned formatters (for example, `$md`) to opt into
    /// shared dedent/trim behavior while still operating over raw template body text.
    pub(crate) pre_format_whitespace_passes: Vec<TemplateWhitespacePassProfile>,

    /// Shared ownership keeps formatters cheap to clone when template styles are
    /// copied or explicitly inherited during AST construction.
    pub(crate) formatter: Arc<dyn TemplateFormatter>,

    /// Post-format passes run after formatter output is generated.
    pub(crate) post_format_whitespace_passes: Vec<TemplateWhitespacePassProfile>,
}

/// Controls how whitespace in the template body is handled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyWhitespacePolicy {
    /// Plain templates (no style directive) keep the historical default dedent/trim flow.
    DefaultTemplateBehavior,
    /// Style directives own body whitespace behavior and receive raw body text unless
    /// their formatter explicitly opts into shared whitespace passes.
    StyleDirectiveControlled,
}

/// Result of a successful formatting pass.
#[derive(Debug)]
pub(crate) struct FormatterResult {
    pub output: FormatterOutput,
    pub warnings: DiagnosticBag,
}

// -------------------------
//  Template Style Configuration
// -------------------------

pub(super) const RAW_STYLE_ID: &str = "raw";

/// Configuration passed into a template head to define how it should be parsed and rendered.
///
/// WHAT: non-recursive style metadata for a template: formatter, style ID,
///       whitespace policy, and suppress-child-template behavior.
/// WHY: `Style` remains a non-recursive config shape that can be stored on TIR
///      entries without recursive wrapper payloads.
#[derive(Clone, Debug)]
pub struct Style {
    /// Semantic style label set by `StyleDirectiveHandlerSpec.style_id` or core directives.
    pub id: &'static str,

    /// A callback function for how the string content of the template should be parsed
    /// If at all. Compiler will determine if this can be run at compile-time, or need a runtime call.
    pub(crate) formatter: Option<Formatter>,

    /// The authored directive that disallows ordered output, retained through copying.
    pub(crate) ordered_directive_site: Option<(OrderedConstructionRestriction, SourceSpan)>,

    pub body_whitespace_policy: BodyWhitespacePolicy,

    /// When true, `[...]` brackets in the template body are treated as balanced
    /// literal text rather than parsed as nested child templates.
    pub suppress_child_templates: bool,
}

impl Style {
    pub fn default() -> Style {
        Style {
            id: "",
            formatter: None,
            ordered_directive_site: None,
            body_whitespace_policy: BodyWhitespacePolicy::DefaultTemplateBehavior,
            suppress_child_templates: false,
        }
    }

    /// Character-only styles cannot be committed as ordered element bodies.
    pub(crate) fn ordered_output_restriction(&self) -> Option<OrderedConstructionRestriction> {
        if self.formatter.is_some() {
            Some(OrderedConstructionRestriction::Formatter)
        } else if self.id == RAW_STYLE_ID {
            Some(OrderedConstructionRestriction::RawFormatter)
        } else {
            None
        }
    }

    /// Retain the first authored formatter span for ordered named-fill routing.
    pub(super) fn record_ordered_directive(
        &mut self,
        restriction: OrderedConstructionRestriction,
        span: SourceSpan,
    ) {
        if self.ordered_directive_site.is_none() {
            self.ordered_directive_site = Some((restriction, span));
        }
    }

    /// Restrictions on this template's own directives.
    pub(crate) fn ordered_directive_restriction(
        &self,
    ) -> Option<(OrderedConstructionRestriction, Option<SourceSpan>)> {
        self.ordered_directive_site
            .map(|(restriction, span)| (restriction, Some(span)))
            .or_else(|| {
                self.ordered_output_restriction()
                    .map(|restriction| (restriction, None))
            })
    }
}

// -------------------------
//  Template AST Node
// -------------------------

/// The central template representation in the AST.
///
/// A `Template` is a narrow durable handle carrying its TIR identity and source
/// span. Effective style and kind are owned by the `TemplateIr`
/// entry resolved through `tir_reference`. The `Template` is the durable value
/// passed between parsing, composition, formatting, folding and AST finalization.
#[derive(Clone, Debug)]
pub struct Template {
    /// Authoritative TIR reference.
    ///
    /// WHAT: holds the module-local root, pipeline phase, and value context.
    /// WHY: this long-lived reference carries the exact view and overlay identity
    ///      needed by consumers of the shared module store.
    pub(crate) tir_reference: TemplateTirReference,

    /// Exact authored source range for this template, when available.
    pub span: Option<SourceSpan>,

    /// Authored `if from` or `from` site. Expression, fragment and statement checks use
    /// the template kind to reject a misplaced guard, then report this site rather than
    /// the opening bracket. A plain slot read also records a site, so the span alone
    /// doesn't identify a guard.
    pub(crate) body_only_directive_span: Option<SourceSpanCover>,
}

impl Template {
    /// Promotes this handle to the finalized view identity once it is composed.
    ///
    /// WHAT: a `Composed` or `Formatted` reference becomes `Finalized`; a `Parsed` reference keeps
    ///       its phase because it may still receive normalized overlays.
    /// WHY: runtime templates are promoted by HIR normalization, while const bodies never reach
    ///      the runtime-template materialization pass and are promoted by the expression-store
    ///      sweep. Both paths must apply the same gate, so the rule lives on the durable handle.
    pub(crate) fn mark_reference_finalized(&mut self) {
        if self
            .tir_reference
            .phase
            .is_at_least(TemplateTirPhase::Composed)
        {
            self.tir_reference.phase = TemplateTirPhase::Finalized;
        }
    }

    /// Returns the diagnostic site for a rejected standalone `in` helper.
    ///
    /// WHAT: the authored `in` token when the store retains it, otherwise the template opener.
    /// WHY: a rebuilt or imported helper may have no authored site in this store, so the opener
    ///      keeps the diagnostic local instead of dropping its location.
    pub(crate) fn slot_insert_diagnostic_span(
        &self,
        template_ir_store: &TemplateIrStore,
    ) -> Option<SourceSpan> {
        template_ir_store
            .slot_insert_directive_span(self.tir_reference.root)
            .or(self.span)
    }
}
