//! Template head parsing split into focused modules.
//!
//! WHAT:
//! - Exposes the stable template-head parsing entrypoints.
//! - Routes directive parsing and head expression handling to focused submodules.
//!
//! WHY:
//! - Keeps each piece of head parsing responsible for one concern.
//! - Makes parser control-flow and directive ownership boundaries easier to maintain.

// -------------------------
//  Submodules
// -------------------------

mod child_decorators;
mod control_flow_suffix;
pub(crate) mod core_directives;
pub(crate) mod directive_args;
mod handler_directives;
mod head_expressions;
mod head_parser;

// -------------------------
//  Public API
// -------------------------

pub(crate) use child_decorators::{
    ChildDecoratorOperand, HeadDeclarations, PendingDeclarations, finish_child_decorators,
    prepare_child_decorators,
};
pub(super) use head_expressions::install_receiver;
pub(crate) use head_expressions::{
    validate_head_spread, validate_text_head_element, with_spread_witness,
};
pub(crate) use head_parser::{
    HeadFrame, ParsedTemplateHead, PrescannedHeadRole, TemplateHeadLookup,
    TemplateHeadParseRequest, complete_head_operand, parse_template_head,
    resolve_eager_ordered_constant_reference,
};
