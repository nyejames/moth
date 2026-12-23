//! Match-pattern parsing and validation.
//!
//! WHAT: parses literal, relational, option-presence, and choice-variant match patterns.
//! WHY: pattern syntax and type validation evolve separately from match arm/body parsing.

mod choice;
mod diagnostics;
mod literal;
mod option;
mod relational;
mod types;

// --------------------------
//  Re-exports
// --------------------------
//
// Public types consumed by AST statement parsing, HIR lowering, and tests.
pub use types::{
    CaptureSelector, CustomCapture, MatchArm, MatchPattern, PatternValue, PatternValueKind,
    RelationalPatternOp,
};

// pub(super) surface re-exported to the `statements` parent module.
pub(super) use types::ParsedCustomPattern;

pub(super) use choice::{
    finish_pending_choice_pattern, parse_custom_pattern, visible_qualifier_nominal_id,
};
pub(super) use literal::{
    ensure_pattern_compatible_with_subject, finish_retained_pattern, parse_non_choice_pattern,
};
pub(crate) use option::{OptionCaptureBinding, parse_option_capture_binding};
pub(super) use option::{
    finish_pending_option_pattern, parse_option_value_pattern, wrap_option_present_value,
};
pub(crate) use types::MatchSubject;
