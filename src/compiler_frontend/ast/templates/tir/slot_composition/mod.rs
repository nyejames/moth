//! TIR-native slot contribution routing and composition.
//!
//! Slot schema and placeholder occurrence facts come from `tir/slot_layout.rs`.
//! This directory routes fill content, expands and closes occurrences, and
//! composes one head receiver.
//!
//! ```text
//! slot_composition/
//! ├── mod.rs            Structural map and public re-exports
//! ├── schema.rs         Placeholder expansion, guard resolution and closure
//! ├── contributions.rs  Contribution bucket routing
//! ├── head_receiver.rs Single head receiver application
//! └── helpers.rs        Shared types and store/diagnostic helpers
//! ```

pub(crate) mod contributions;
mod head_receiver;
pub(crate) mod helpers;
pub(crate) mod schema;

pub(in crate::compiler_frontend::ast::templates) use head_receiver::{
    HeadReceiver, apply_head_receiver, open_receiver_schema, reject_direct_slot_spread,
};
pub(crate) use head_receiver::{SlotContributionPart, SlotIntakeCursor};
pub(in crate::compiler_frontend::ast::templates) use helpers::{
    WrapperApplicationInputs, unknown_slot_target_error,
};

pub(crate) use contributions::TirSlotContributions;
pub(super) use contributions::route_root_insert;
pub(crate) use helpers::stored_insert_contribution_templates;
pub(crate) use schema::{
    resolve_supplied_guards_in_wrapper_tree, route_control_insert_as_one_contribution,
};
