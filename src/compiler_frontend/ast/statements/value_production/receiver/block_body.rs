//! Concrete and retained bodies carried by value-producing controls.

use crate::compiler_frontend::ast::ast_nodes::AstNode;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::generic_functions::IfGenericRequestRanges;
use crate::compiler_frontend::ast::numeric_construction::DeferredBody;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::symbols::path_interner::PathId;

pub(in crate::compiler_frontend::ast::statements::value_production) struct ParsedValueBlockBodies {
    pub then_body: ValueBlockBranchBody,
    pub else_body: ValueBlockBranchBody,
    pub generic_request_ranges: IfGenericRequestRanges,
}

impl ParsedValueBlockBodies {
    /// True when either branch body retained numeric continuations for the enclosing body root.
    pub(in crate::compiler_frontend::ast::statements::value_production) fn has_pending(
        &self,
    ) -> bool {
        self.then_body.has_pending() || self.else_body.has_pending()
    }
}

/// One value-block branch body before the enclosing body root resolves it.
///
/// WHAT: kept as authored statement nodes when the branch completed where it was parsed, or as
///       the numbered draft the branch parse returned when any statement still holds a numeric
///       continuation.
/// WHY: a concrete branch must not be re-wrapped or turned into a continuation, while a branch
///      that retained statements must keep them, with its scope, for body-root
///      resumption instead of being materialised early.
#[derive(Debug, Clone)]
pub(crate) enum ValueBlockBranchBody {
    /// The branch completed at its parse position; it publishes these nodes as authored.
    Nodes { nodes: Vec<AstNode>, scope: PathId },
    /// The branch retained numeric continuations for the enclosing body root.
    Draft(DeferredBody),
}

impl ValueBlockBranchBody {
    pub(super) fn from_deferred(body: DeferredBody) -> Result<Self, ExpressionParseError> {
        if body.draft.has_pending() {
            Ok(Self::Draft(body))
        } else {
            Ok(Self::Nodes {
                nodes: body.draft.into_nodes_for_host("a value-producing branch")?,
                scope: body.scope,
            })
        }
    }

    /// True when this branch retained at least one numeric continuation.
    pub(in crate::compiler_frontend::ast::statements::value_production) fn has_pending(
        &self,
    ) -> bool {
        matches!(self, Self::Draft(_))
    }

    /// Consume a completed branch as its authored statement nodes.
    ///
    /// WHAT: returns the branch nodes and a precise failure naming the position when the branch
    ///       still holds a retained statement.
    /// WHY: only a body that retained nothing may be published before the enclosing body root
    ///      completes; a retained statement must never be dropped or replaced by a placeholder.
    pub(in crate::compiler_frontend::ast::statements::value_production) fn into_nodes(
        self,
        position: &str,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        match self {
            Self::Nodes { nodes, .. } => Ok(nodes),
            Self::Draft(_) => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "a numeric-dependent statement was retained inside {position} and cannot be \
                 published before the enclosing body root completes"
                ),
            )
            .into()),
        }
    }

    /// The authored branch scope this body belongs to.
    pub(in crate::compiler_frontend::ast::statements::value_production) fn scope(&self) -> PathId {
        match self {
            Self::Nodes { scope, .. } => *scope,
            Self::Draft(body) => body.scope,
        }
    }
}
