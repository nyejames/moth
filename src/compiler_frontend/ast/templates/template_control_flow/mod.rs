//! Structured template control-flow metadata and AST-stage helpers.
//!
//! Template control flow is parsed in the template head/body pipeline and
//! emitted directly as TIR `Conditional` and `Loop` nodes. The sibling modules
//! separate shared control-flow data from validation and const-loop mechanics.

mod const_eval;
mod const_folding;
mod types;
mod validation;

pub(super) use validation::find_in_expression_templates;

pub(crate) use const_eval::{
    collect_pattern_capture_binding_paths, inline_source_consts_for_const_required_expression,
    inline_source_consts_for_const_required_if_condition, loop_body_const_evaluation_bindings,
};
pub(crate) use const_folding::{
    ConstCollectionCursor, ConstRangeCursor, ConstRangeOperands, TemplateBindingValue,
    TemplateFoldBinding, build_collection_iteration_bindings, build_range_iteration_bindings,
    const_collection_items, const_collection_step, const_collection_step_value,
    const_iteration_index, const_range_operand_value, constant_range_count,
};
pub(crate) use types::{
    AuthoredBindingTest, BindingTest, LocalBindingTest, SlotPredicate, TemplateBodyParseMode,
    TemplateBranchSelector, TemplateBranchSelectorDraft, TemplateControlFlowValidationMode,
    TemplateIfBodyParseInput, TemplateLoopBodyParseInput, TemplateLoopHeader,
    TemplateLoopHeaderDraft, TestOperand, binding_projection, constant_leaf,
};
pub(crate) use validation::{
    first_escaped_insert_site, validate_runtime_template_control_flow_slot_artifacts,
};
