//! Postfix/member parsing coordinator.
//!
//! WHAT: drives chained postfix parsing and dispatches each member step to focused handlers.
//! WHY: field access, receiver methods, and compiler-owned builtin members evolve independently,
//! so the chain driver should stay thin while policy lives in dedicated modules.

mod builtin_call_args;
mod collection_builtin;
mod field_member;
mod map_builtin;
mod parse_chain;
mod receiver_access;
mod receiver_calls;
mod retained_postfix;

#[cfg(test)]
#[path = "tests/postfix_owner_tests.rs"]
mod postfix_owner_tests;

pub(crate) use builtin_call_args::concrete_shape_type;
pub(crate) use field_member::project_explicit_const_record_field;
pub use parse_chain::parse_field_access;
pub(crate) use parse_chain::{
    ParsedPostfixExpression, StoredTemplateUse, materialize_constant_template_expression,
    parse_field_access_expression_with_receiver_access, parse_postfix_chain_expression,
    reference_expression_from_declaration,
};
pub(crate) use receiver_calls::{
    DeferredCallReceiver, DeferredReceiverCall, NumericReceiverFrame,
    complete_deferred_receiver_call, resume_deferred_receiver_call,
};
pub(crate) use retained_postfix::{
    GenericSuccessSlots, NumericPostfixFrame, PendingCaptureMember, RetainedBuiltinStep,
    RetainedMemberTarget, RetainedOperandContinuation, RetainedOperandInput, RetainedOperandResult,
    RetainedPostfixFrame, RetainedPostfixResultReceiver, RetainedPostfixStep, RetainedTerminalCall,
    complete_retained_operand_continuation, grouped_evaluation_expected, prepare_capture_member,
    resume_retained_operand_continuation, resume_retained_operand_member_access,
    retain_operand_call_propagation, retain_operand_handling_suffix,
    retain_pending_operand_member_access, retained_member_is_mutable_place, retained_member_target,
    retained_operand_numeric_origin_shape, retained_operand_result, retained_operand_result_shape,
    retained_terminal_call,
};

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::AstNode;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::expression_rpn::ExpressionRpnItem;
use crate::compiler_frontend::ast::expressions::parse_expression_dispatch::generic_call_receiver_boundary;
use crate::compiler_frontend::ast::generic_functions::GenericCallExpectedContext;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::compiler_messages::{DiagnosticDraft, InvalidFieldAccessReason};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringId;

/// Keep the declaration label in the provider's domain across imports and re-exports.
pub(super) fn private_field_error(
    types: &TypeEnvironment,
    field: PathId,
    declaration: Option<SourceSpan>,
    site: Option<SourceSpan>,
    reason: InvalidFieldAccessReason,
) -> DiagnosticDraft {
    let diagnostic = calls_data::invalid_field_access(reason, None, None, Vec::new(), site);
    if let Some((span, owner)) = types.imported_field_site(field) {
        return diagnostic
            .with_label(Some(*span), None)
            .with_label_frozen_identity_handle(0, owner.clone());
    }
    diagnostic.with_label(declaration, None)
}

// --------------------------
//  Types
// --------------------------

/// The outcome of one compiler-owned builtin member step.
///
/// WHAT: either the completed builtin node, or the operand item a retained chain keeps when the
///       member's own arguments still hold numeric origins.
/// WHY: a builtin member's operation, receiver shape and result slots are already resolved when its
///      arguments turn out to need completion, so the step resumes through the same constructor
///      instead of a second member grammar; this mirrors the receiver-method outcome shape.
pub(crate) enum ParsedBuiltinMemberCall {
    Completed(AstNode),
    RetainedOperand(ExpressionRpnItem),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReceiverAccessMode {
    Shared,
    Mutable,
}

/// Access context for entering a postfix chain.
///
/// WHAT: pairs the receiver access mode with the optional authored `~` marker span that opened
///       the chain.
/// WHY: explicit mutable receiver access (`~name.method(...)`) carries the marker span so
///      authored-marker diagnostics can point at `~`; shared entries carry no marker. Grouping the
///      two keeps the chain entry signature small and threads the marker through the postfix-chain
///      context in one value.
#[derive(Clone, Debug)]
pub(crate) struct PostfixChainAccess {
    pub(crate) mode: ReceiverAccessMode,
    pub(crate) authored_marker_span: Option<SourceSpan>,
    pub(super) preserve_place: bool,
    pub(super) result_receiver: Option<PostfixResultReceiver>,
}

/// A whole call argument may wait for a sibling to supply its type. It must not
/// become a numeric origin or take a width from a later use of the outer call.
#[derive(Clone, Copy, Debug)]
pub(super) enum PostfixResult {
    Known(TypeId),
    WaitingArgument,
}
#[derive(Clone, Copy, Debug)]
pub(super) struct PostfixResultReceiver {
    result: PostfixResult,
    enclosing_groups: usize,
}

impl PostfixResultReceiver {
    fn new(context: GenericCallExpectedContext<'_>, enclosing_groups: usize) -> Option<Self> {
        let result = match context {
            GenericCallExpectedContext::ImmediateResult([first, ..]) => {
                PostfixResult::Known(*first)
            }
            GenericCallExpectedContext::ArgumentResult(receiver)
            | GenericCallExpectedContext::PostfixResult(receiver) => PostfixResult::Known(receiver),
            GenericCallExpectedContext::WaitingArgument
            | GenericCallExpectedContext::WaitingField(_) => PostfixResult::WaitingArgument,
            _ => return None,
        };
        Some(Self {
            result,
            enclosing_groups,
        })
    }

    fn at_boundary(self, cursor: &AstCursor<'_>) -> Option<PostfixResult> {
        let (boundary, propagates_option) =
            generic_call_receiver_boundary(cursor, self.enclosing_groups, true)?;
        if propagates_option
            || (matches!(self.result, PostfixResult::WaitingArgument)
                && !GenericCallExpectedContext::WaitingArgument.accepts_waiting_result(boundary))
        {
            return None;
        }
        Some(self.result)
    }
}

impl PostfixChainAccess {
    pub(crate) fn with_result(
        mut self,
        context: GenericCallExpectedContext<'_>,
        groups: usize,
    ) -> Self {
        self.result_receiver = PostfixResultReceiver::new(context, groups);
        self
    }
    /// Shared access with no authored mutable marker.
    pub(crate) fn shared() -> Self {
        PostfixChainAccess {
            mode: ReceiverAccessMode::Shared,
            authored_marker_span: None,
            preserve_place: false,
            result_receiver: None,
        }
    }

    /// `copy` validates an authored place before any constant projection is folded.
    pub(crate) fn copy_place() -> Self {
        Self {
            preserve_place: true,
            ..Self::shared()
        }
    }

    /// Explicit mutable receiver access opened by an authored `~` marker.
    pub(crate) fn mutable_marker(marker_span: Option<SourceSpan>) -> Self {
        PostfixChainAccess {
            mode: ReceiverAccessMode::Mutable,
            authored_marker_span: marker_span,
            preserve_place: true,
            result_receiver: None,
        }
    }
}

/// Shared parse state for one postfix member step.
#[derive(Clone)]
pub(super) struct MemberStepContext<'a> {
    pub receiver_node: &'a AstNode,
    pub receiver_type_id: TypeId,
    pub member_name: StringId,
    pub member_span: Option<SourceSpan>,
    pub receiver_access_mode: ReceiverAccessMode,
    /// The authored `~` marker span when the chain was entered through explicit mutable receiver
    /// access. Authored-marker receiver diagnostics point here instead of the method boundary.
    pub(crate) authored_marker_span: Option<SourceSpan>,
    pub(super) preserve_place: bool,
    pub(super) result_receiver: Option<PostfixResultReceiver>,
    pub scope_context: &'a ScopeContext,
}
