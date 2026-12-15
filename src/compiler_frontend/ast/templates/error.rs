//! Template diagnostics, evaluation limits and retained construction signals.
//!
//! Only expression intake consumes a deferred construction. Folding, storage
//! and handoff expect completed values and report an internal failure if intake
//! leaks into their boundary.

use crate::compiler_frontend::ast::const_eval::{ConstBudgetExhaustion, ConstantFoldError};
use crate::compiler_frontend::ast::const_values::store::ConstValueStoreError;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::ExpressionConstructionFailure;
use crate::compiler_frontend::compiler_errors::{InfrastructureErrors, InfrastructureFailure};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;

#[derive(Debug)]
pub(crate) enum TemplateError {
    Diagnostic(DiagnosticDraft),
    Diagnostics(DiagnosticBag),
    NonConstantReferenceInConstant(DiagnosticDraft),
    Budget(ConstBudgetExhaustion),
    DirectiveOperand(Box<crate::compiler_frontend::ast::directive_wait::DirectiveWait>),
    Infrastructure(Box<InfrastructureErrors>),
    DeferredConstruction(std::rc::Rc<crate::compiler_frontend::ast::templates::create_template_node::DeferredTemplateConstruction>),
}

impl TemplateError {
    pub(crate) fn unlowered_construction() -> InfrastructureFailure {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "unresolved template reached a completed-value consumer",
        )
    }

    pub(crate) fn unlowered_statement_diagnostics() -> InfrastructureFailure {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "source statement diagnostics reached a prepared-template consumer",
        )
    }

    /// Rewrite a source diagnostic at a directive-specific boundary without collapsing an
    /// infrastructure failure into the user-facing lane.
    pub(crate) fn map_diagnostic(
        self,
        map: impl FnOnce(DiagnosticDraft) -> DiagnosticDraft,
    ) -> Self {
        match self {
            Self::Diagnostic(diagnostic) => Self::Diagnostic(map(diagnostic)),
            Self::Diagnostics(diagnostics) => Self::Diagnostics(diagnostics),
            Self::NonConstantReferenceInConstant(diagnostic) => {
                Self::NonConstantReferenceInConstant(map(diagnostic))
            }
            Self::Budget(exhaustion) => Self::Budget(exhaustion),
            Self::DirectiveOperand(wait) => Self::DirectiveOperand(wait),
            Self::Infrastructure(error) => Self::Infrastructure(error),
            Self::DeferredConstruction(draft) => Self::DeferredConstruction(draft),
        }
    }
}

impl From<DiagnosticDraft> for TemplateError {
    fn from(diagnostic: DiagnosticDraft) -> Self {
        TemplateError::Diagnostic(diagnostic)
    }
}

impl From<InfrastructureFailure> for TemplateError {
    fn from(error: InfrastructureFailure) -> Self {
        TemplateError::Infrastructure(error.into())
    }
}

impl From<Box<InfrastructureErrors>> for TemplateError {
    fn from(errors: Box<InfrastructureErrors>) -> Self {
        Self::Infrastructure(errors)
    }
}

/// Template control-flow headers reuse ordinary expression and loop-header parsing. Preserve the
/// original lane when that shared parser reports an internal retained-data lifecycle failure.
impl From<ExpressionParseError> for TemplateError {
    fn from(error: ExpressionParseError) -> Self {
        match error {
            ExpressionParseError::Diagnostic(diagnostic) => TemplateError::Diagnostic(diagnostic),
            ExpressionParseError::DirectiveOperand(wait) => TemplateError::DirectiveOperand(wait),
            ExpressionParseError::Diagnostics(diagnostics) => {
                TemplateError::Diagnostics(diagnostics)
            }
            ExpressionParseError::NonConstantReferenceInConstant(diagnostic) => {
                TemplateError::NonConstantReferenceInConstant(diagnostic)
            }
            ExpressionParseError::Infrastructure(error) => TemplateError::Infrastructure(error),
            // A numeric-dependent fragment is retained only by the boundary that owns the whole
            // authored position: template head positions retain through the head expression
            // funnel, and control-flow suffix headers retain through the template body parser's
            // nested-construct producers. A deferral escaping to this conversion therefore means
            // the position was never handed to an owning boundary, so it must surface as an
            // internal failure instead of becoming a fabricated value.
            ExpressionParseError::NumericDeferral(_) => TemplateError::Infrastructure(
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "numeric-dependent expression reached a template boundary that does not \
                     retain it; template head positions and control-flow suffix headers must \
                     consume deferrals through their owning boundary",
                )
                .into(),
            ),
        }
    }
}

impl From<ExpressionConstructionFailure> for TemplateError {
    fn from(error: ExpressionConstructionFailure) -> Self {
        match error {
            ExpressionConstructionFailure::Diagnostic(diagnostic) => Self::Diagnostic(diagnostic),
            ExpressionConstructionFailure::Invariant(error) => error.into(),
        }
    }
}

impl From<ConstValueStoreError> for TemplateError {
    fn from(error: ConstValueStoreError) -> Self {
        match error {
            ConstValueStoreError::Diagnostic(diagnostic) => Self::Diagnostic(diagnostic),
            ConstValueStoreError::Infrastructure(error) => Self::Infrastructure(error),
        }
    }
}

impl From<ConstantFoldError> for TemplateError {
    fn from(error: ConstantFoldError) -> Self {
        match error {
            ConstantFoldError::Diagnostic(diagnostic)
            | ConstantFoldError::NumericFailure(diagnostic) => Self::Diagnostic(diagnostic),
            ConstantFoldError::Budget(exhaustion) => Self::Budget(exhaustion),
            ConstantFoldError::Infrastructure(error) => Self::Infrastructure(error),
        }
    }
}
