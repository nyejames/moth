//! AST-stage template construction, composition, folding and handoff.
//!
//! One module build owns one `TemplateIrStore`. Parser and composition code emit
//! structural TIR into that store, then consume exact `TirView` values through
//! the AST template stages. TIR IDs and references stay module-local and are
//! dropped before the completed AST leaves the frontend.
//!
//! ## Template pipeline
//!
//! ```text
//! tokens
//!   -> head and body intake in `TemplateConstructionContext`
//!   -> receiving context and authored evidence select the output
//!   -> complete operands and install roles, replaying retained recipes as needed
//!   -> compose and format render units, then publish the template reference
//!   -> semantic preparation reads the exact `TirView`
//!      -> `fold_prepared_template` for constants
//!      -> `tir/handoff_materialization.rs` for prepared runtime values
//!   -> folded strings, folded ordered values or owned runtime payloads
//!   -> HIR
//! ```
//!
//! `TemplateTirReference` and `TemplateTirChildReference` are thin durable
//! root/phase/context values. `TirViewIdentity` carries the root, phase, and
//! value-carried `TemplateViewContext` (`expression_overlay` and
//! `slot_resolution`) that determine every effective read. `TirView` owns
//! the structural-child, resolved-source, helper, and nested-value
//! transition rules.
//!
//! Preparation validates reachable structure and classifies foldable values,
//! runtime values and helpers. `fold_prepared_template` is the sole prepared
//! constant-fold entry. Runtime values leave AST as neutral `runtime_handoff.rs`
//! payloads. TIR itself never reaches HIR.
//!
//! ## Module map
//!
//! | Module | Responsibility |
//! |---|---|
//! | `create_template_node.rs` | Coordinate intake, retained completion and TIR publication |
//! | `template_head_parser/` | Parse directives, head expressions, slots and control-flow suffixes |
//! | `template_body_parser.rs` | Parse body contributions and complete their receiving roles |
//! | `template_build_state.rs` | Hold parser-local template construction state |
//! | `template.rs` | Define the thin `Template` handle and shared template vocabulary |
//! | `template_control_flow/` | Define template `if`/`loop` metadata, validation, and const helpers |
//! | `template_slots/` | Define slot schema and runtime slot plans |
//! | `template_render_units.rs` | Build composed and formatted TIR render-unit roots |
//! | `styles/` | Implement directive-owned formatters |
//! | `formatter_contract.rs` | Define formatter input/output and anchor boundaries |
//! | `template_folding.rs` | Own AST folding context and final value-boundary policy |
//! | `top_level_templates.rs` | Collect top-level constant fragments |
//! | `template_renderability.rs` | Builtin formatting for text bodies and slots |
//! | `runtime_handoff.rs` | Define neutral owned runtime-template and slot payloads for HIR |
//! | `tir/` | Own module-local TIR storage, views, preparation, folding, formatting, and materialization |
//! | `error.rs` | Define the local template diagnostic/infrastructure boundary |

// -------------------------
//  Public Modules
// -------------------------

pub(crate) mod create_template_node;
pub(crate) mod formatter_contract;
pub(crate) mod pending_declarations;
pub(crate) mod runtime_handoff;
pub(crate) mod styles;
pub(crate) mod template;
pub(crate) mod template_body_parser;
mod template_build_state;
pub(crate) mod template_control_flow;
pub(crate) mod template_folding;
pub(crate) mod template_head_parser;
pub(crate) mod template_render_units;
pub(crate) mod template_renderability;
pub(crate) mod template_slots;
pub(crate) mod top_level_templates;

// -------------------------
//  Template IR (TIR)
// -------------------------

pub(crate) mod tir;

// -------------------------
//  AST/HIR Runtime Handoff
// -------------------------

pub(crate) use runtime_handoff::{
    OwnedRuntimeSlotApplicationHandoff, OwnedRuntimeSlotContributionSource,
    OwnedRuntimeSlotLoopSource, OwnedRuntimeSlotSite, OwnedRuntimeTemplateBody,
    OwnedRuntimeTemplateHandoff, OwnedRuntimeTemplateNode,
};

// -------------------------
//  Private Modules
// -------------------------

pub(crate) mod error;

#[cfg(test)]
#[path = "tests/template_folding_tests.rs"]
mod template_folding_tests;
