//! TIR-native slot contribution routing and composition.
//!
//! Slot schema and placeholder occurrence facts come from `tir/slot_layout.rs`.
//! This directory routes fill content, expands and closes occurrences, composes
//! one head receiver and owned child-wrapper trees.
//!
//! ```text
//! slot_composition/
//! ├── mod.rs            Structural map and public re-exports
//! ├── schema.rs         Placeholder expansion, closure and wrapper overlays
//! ├── contributions.rs  Contribution bucket routing
//! ├── head_receiver.rs Single head receiver application
//! ├── child_wrappers.rs Owned child-wrapper trees
//! └── helpers.rs        Shared types and store/diagnostic helpers
//! ```

pub(crate) mod child_wrappers;
pub(crate) mod contributions;
mod head_receiver;
pub(crate) mod helpers;
pub(crate) mod schema;

pub(in crate::compiler_frontend::ast::templates) use head_receiver::{
    HeadReceiver, apply_head_receiver, open_receiver_schema, reject_direct_slot_spread,
};
pub(crate) use head_receiver::{SlotContributionPart, SlotIntakeCursor};
pub(in crate::compiler_frontend::ast::templates) use helpers::WrapperApplicationInputs;

pub(crate) use contributions::TirSlotContributions;
pub(crate) use helpers::stored_insert_contribution_templates;
#[cfg(test)]
pub(crate) use schema::fill_named_slot_placeholders_into;
pub(in crate::compiler_frontend::ast::templates) use schema::rewrite_slot_control;
pub(crate) use schema::{
    apply_slot_wrapper_sets_to_deferred_fill, attach_conditional_wrapper_set,
    fill_direct_child_wrapper_names_into, fill_named_slots_in_wrapper_root,
    fill_named_slots_in_wrapper_template, fill_wrapper_tree_named_contexts,
    resolve_supplied_guards_in_wrapper_tree,
};
