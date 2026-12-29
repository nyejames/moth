//! Receiver-call dispatch orchestration.
//!
//! Symbolic or replayed bound calls use their selected requirement before ordinary source method
//! lookup. Both ready receivers and retained postfix chains use the same dispatch order.

use super::{MemberStepContext, ReceiverAccessMode};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::AstNode;
use crate::compiler_frontend::ast::const_values::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_rpn::ExpressionRpnItem;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

mod generic_bound_methods;
mod shared;
mod source_methods;

pub(super) use generic_bound_methods::{
    replayed_bound_method_parameters, replayed_bound_receiver_type, replays_bound_method,
};
pub(super) use shared::{finish_pending_receiver_call_expression, recover_pending_producer};
pub(crate) use source_methods::{
    DeferredCallReceiver, DeferredReceiverCall, NumericReceiverFrame,
    complete_deferred_receiver_call, resume_deferred_receiver_call,
};
pub(in crate::compiler_frontend::ast::field_access) use source_methods::{
    SelectedReceiverMethod, lookup_receiver_method, pending_selected_receiver,
};

pub(super) fn lookup_source_receiver_method_target<'a>(
    context: &'a ScopeContext,
    receiver_type_id: TypeId,
    member_name: StringId,
    member_span: Option<SourceSpan>,
    type_interner: &mut AstTypeInterner<'_>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<Option<source_methods::SourceReceiverMethodTarget<'a>>, ExpressionParseError> {
    if let Some(method) = generic_bound_methods::lookup_generic_bound_receiver_method(
        context,
        receiver_type_id,
        member_name,
        member_span,
        type_interner.environment_mut_for_derived_types(),
        string_table,
        path_fork,
    )? {
        return Ok(Some(
            source_methods::SourceReceiverMethodTarget::TraitSurface(method),
        ));
    }
    match source_methods::lookup_receiver_method(
        context,
        receiver_type_id,
        member_name,
        member_span,
        type_interner.environment(),
        path_fork,
    )? {
        Some(source_methods::SelectedReceiverMethod::Ready(method_entry)) => Ok(Some(
            source_methods::SourceReceiverMethodTarget::Declared(method_entry),
        )),
        Some(source_methods::SelectedReceiverMethod::Pending { contract, site }) => {
            Err(source_methods::pending_selected_receiver(contract, site))
        }
        None => Ok(None),
    }
}

/// One dispatched receiver method call: built, or retained for body-root numeric completion.
///
/// WHAT: separates the completed call node from the pending operand item a retained call occupies.
/// WHY: the chain driver needs the exact operand shape; a retained call has no value or type yet
///      and must never be represented by a fabricated node.
pub(super) enum ParsedReceiverMethodCall {
    Value(AstNode),
    /// A receiver method whose contract is `-> !`; valid only as a standalone statement.
    Terminating(Box<crate::compiler_frontend::ast::statements::never_call::NeverCall>),
    RetainedOperand(ExpressionRpnItem),
}

/// Dispatches one receiver method call through the ordered lookup sequence.
///
/// `allow_boundary_catch` is the chain entry's boundary permission, carried to a retained call so
/// its authored `catch` is decided at the site that still owns the token stream.
#[allow(
    clippy::too_many_arguments,
    reason = "receiver method call parsing keeps the token stream, member step, catch policy, type interner, expression builder, const store, string table, and path fork as separate borrows"
)]
pub(super) fn parse_receiver_method_call_typed(
    token_stream: &mut AstCursor<'_>,
    member_step_context: MemberStepContext<'_>,
    allow_boundary_catch: bool,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<Option<ParsedReceiverMethodCall>, ExpressionParseError> {
    let MemberStepContext {
        receiver_node,
        receiver_type_id,
        member_name,
        member_span,
        receiver_access_mode,
        authored_marker_span,
        scope_context,
        ..
    } = member_step_context;

    let Some(source_method) = lookup_source_receiver_method_target(
        scope_context,
        receiver_type_id,
        member_name,
        member_span,
        type_interner,
        string_table,
        path_fork,
    )?
    else {
        return Ok(None);
    };

    source_methods::parse_source_receiver_method_target_call_typed(
        source_methods::SourceReceiverMethodCallInput {
            token_stream,
            receiver_node,
            receiver_type_id,
            member_name,
            member_span,
            receiver_access_mode,
            authored_marker_span,
            allow_boundary_catch,
            scope_context,
            source_method,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        },
    )
    .map(Some)
}
