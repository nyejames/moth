//! Parser-local template metadata retained through completion.
//!
//! The head and body share kind, style and wrapper metadata. Retained
//! constructions keep these facts until they can prepare render units and
//! publish a durable `Template` handle.

use super::template_head_parser::ChildDecoratorOperand;
use super::template_head_parser::core_directives::RetainedDirectiveOperand;
use crate::compiler_frontend::ast::templates::template::{Style, TemplateType};
use crate::compiler_frontend::ast::templates::tir::{
    TemplatePreparationFacts, TemplateWrapperReference, refresh_kind_from_preparation,
};
use crate::compiler_frontend::source::SourceSpan;

/// Parser-local mutable state accumulated during template head and body parsing.
///
/// WHAT: carries `kind`, mutable `style`, and direct-child wrapper refs that
///       head and body parsing need to share without threading `&mut Template`.
/// WHY: the durable `Template` is constructed once after authoritative TIR
///      identity exists; this build state is the single mutable owner during
///      parsing and render-unit preparation.
#[derive(Debug)]
pub(crate) struct TemplateBuildState {
    pub(crate) kind: TemplateType,
    pub(super) retained_slot_default: Option<Box<RetainedDirectiveOperand>>,
    pub(crate) style: Style,
    /// Authored `$before` wrapper value, awaiting composition with `$after`.
    pub(crate) child_wrapper_before: Option<ChildDecoratorOperand>,
    /// Authored `$after` wrapper value, awaiting composition with `$before`.
    pub(crate) child_wrapper_after: Option<ChildDecoratorOperand>,
    /// The single direct-child wrapper composed from `$before` and `$after`.
    ///
    /// At most one entry: both edges are one composite wrapper so downstream
    /// wrapper sets, folding and runtime handoff see the same nesting.
    pub(crate) child_wrappers: Vec<TemplateWrapperReference>,
    /// The early wrapper already represents both edges if this owner settles to text.
    pub(crate) provisional_text_decorators: bool,
    /// Authored `$note` or `$supplied` token span when this template carries one.
    ///
    /// WHAT: parser-local copy of the directive location; `Template` keeps it durable.
    /// WHY: the durable template span starts at the opener, while the diagnostics that reject a
    ///      body-only directive outside a template body report at the directive token.
    pub(crate) body_only_directive_span: Option<SourceSpan>,
    /// Authored `$in` token span when the head declares a slot insert helper.
    ///
    /// WHAT: transient parser-local copy of the helper directive location; the TIR side table
    ///       keeps it durable.
    /// WHY: finalization rejects an escaped helper at the authored `$in`, not at the template
    ///      opener, so a multiline helper reports its placement line. The head parser runs before
    ///      `TemplateConstructionContext::finish` allocates the TIR root, so the span has no store
    ///      id yet and waits here.
    pub(crate) slot_insert_directive_span: Option<SourceSpan>,
    /// This inline insert has an immediate receiver, but its key has no contract.
    pub(super) unbound_named_insert: bool,
}

impl TemplateBuildState {
    /// Creates a fresh build state with default kind, style, and no wrappers.
    pub(crate) fn new() -> Self {
        Self {
            kind: TemplateType::StringFunction,
            retained_slot_default: None,
            style: Style::default(),
            provisional_text_decorators: false,
            child_wrapper_before: None,
            child_wrapper_after: None,
            child_wrappers: vec![],
            body_only_directive_span: None,
            slot_insert_directive_span: None,
            unbound_named_insert: false,
        }
    }

    pub(super) fn has_child_decorators(&self) -> bool {
        self.child_wrapper_before.is_some()
            || self.child_wrapper_after.is_some()
            || !self.child_wrappers.is_empty()
    }

    /// A known ordered insert must reach routing with its directive intact.
    /// Do not apply its decorators or impose a conflicting payload type first.
    pub(super) fn ordered_insert_has_restricted_directive(&self) -> bool {
        matches!(self.kind, TemplateType::SlotInsert(_))
            && self.style.ordered_directive_restriction().is_some()
    }

    /// Applies generic String/StringFunction classification from complete
    /// preparation facts for the effective TIR view.
    pub(crate) fn refresh_kind_from_preparation(&mut self, facts: &TemplatePreparationFacts) {
        refresh_kind_from_preparation(&mut self.kind, facts);
    }
}
