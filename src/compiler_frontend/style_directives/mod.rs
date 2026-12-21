//! Frontend style-directive registry used by tokenization and template parsing.
//!
//! WHAT:
//! - `specs` defines the directive contract shared by core language directives and
//!   handler-based formatter directives.
//! - `compatibility` keeps template-head compatibility tags and policies out of parser
//!   branches.
//! - `builtins` owns frontend-provided directive data in stable diagnostic order.
//! - `registry` exposes the frontend-owned directive set for tokenizer/AST lookup.
//!
//! WHY:
//! - The frontend must know the directive set before backend lowering.
//! - A single frontend-owned registry avoids tokenizer/AST drift and keeps diagnostics
//!   consistent.
//!
//! Directive ownership policy:
//! - The frontend owns every `$name` template directive, including `$note`, `$raw` and the
//!   `$md`, `$html`, `$css`, `$escape_html` and `$code` formatter directives.
//! - Structural slot forms use template-head keywords (`from`, `in` and `if from`) rather than
//!   the `$name` registry, so builders cannot extend them.
//! - Every builder sees the same directive set.

mod builtins;
mod compatibility;
mod registry;
mod source;
mod specs;

pub(crate) use crate::compiler_frontend::compiler_messages::TemplateHeadConflictReason;
pub use compatibility::{TemplateHeadCompatibility, TemplateHeadTag};
pub use registry::StyleDirectiveRegistry;
pub(crate) use source::{
    PreparedEntryRun, PublicExportRouteOperand, SourceDirectiveAnnotation, SourceDirectiveOperand,
    SourceDirectiveRunFrame, SourceOperandCaptureError, SourceOperandFoldResources,
    capture_source_directive_operand, constraint_directive_spans, fold_source_directive_operand,
    is_optional_public_route_operand, parse_statement_source_directive_run,
    source_constraints_from_annotations, source_modifier_contract,
};
pub(crate) use specs::DirectiveOccurrence;
pub(crate) use specs::{
    ConstraintDirectiveSpans, SourceConstraintSet, StatementRole, StatementSourceAttachment,
};
pub use specs::{
    CoreStyleDirectiveKind, SourceDirectiveKind, SourceModifierOperand, StyleDirectiveArgumentType,
    StyleDirectiveArgumentValue, StyleDirectiveHandlerSpec, StyleDirectiveKind, StyleDirectiveSpec,
    TemplateOutputRequirement,
};

#[cfg(test)]
#[path = "tests/style_directives_tests.rs"]
mod style_directives_tests;
