//! Prepared TIR constant folding.
//!
//! The fold entry points and shared reducer state live here as a small local
//! subsystem. `reducer.rs` owns node dispatch and output assembly,
//! `control_flow.rs` owns branch and loop semantics, `wrappers.rs` owns aggregate
//! insertion and child-result appending and `estimate.rs` owns reservation estimates.
//! These consumers deliberately remain TIR-specific rather than becoming a
//! general-purpose TIR visitor.

mod control_flow;
mod estimate;
mod reducer;
mod wrappers;

pub(crate) use reducer::{
    FoldedConstTemplatePiece, TemplateFoldOutcome, fold_prepared_const_template_pattern,
    fold_prepared_live_template, fold_prepared_root_slot, fold_prepared_template,
};
