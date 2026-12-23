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
//! - The frontend owns every `$name` template directive, including `$raw` and the `$md`,
//!   `$html`, `$css`, `$escape_html` and `$code` formatter directives.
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
    DocumentationFoldResources, PrefixAnnotation, PrefixAnnotationKind, PreparedEntryRun,
    PublicExportRouteOperand, SourceDirectiveOperand, SourceDirectiveRunFrame,
    SourceOperandCaptureError, capture_constraint_prefix, capture_documentation,
    capture_source_directive_operand, fold_documentation, is_optional_public_route_operand,
    parse_statement_source_directive_run, reject_prefixed_arm, source_modifier_contract,
};
pub(crate) use specs::DirectiveOccurrence;
pub use specs::{
    SourceDirectiveKind, SourceModifierOperand, StyleDirectiveArgumentType,
    StyleDirectiveArgumentValue, StyleDirectiveHandlerSpec, StyleDirectiveKind, StyleDirectiveSpec,
};
pub(crate) use specs::{StatementRole, StatementSourceAttachment};

#[cfg(test)]
#[path = "tests/style_directives_tests.rs"]
mod style_directives_tests;
