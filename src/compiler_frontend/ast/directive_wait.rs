//! Retained declaration parsing when required callees are not yet executable.
//!
//! Mandatory directive operands and local constant initializers can suspend while an enclosing
//! declaration is parsed. Children push frames first; callers resume from their own cursors
//! and consume the innermost typed operand last.

use super::ScopeContext;
use super::expressions::{
    call_arguments::ArgumentFrame, expression_store::OwnedExpr, parse_expression::ExpressionFrame,
};
use super::module_ast::scope_context::RequiredFact;
use super::templates::{
    create_template_node::TemplateFrame, template_body_parser::BodyFrame,
    template_head_parser::HeadFrame,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::headers::RequiredDependency;
use std::{cell::RefCell, rc::Rc};

pub(crate) enum DirectiveFrame {
    Operand(OwnedExpr, usize),
    LoopScope(Box<ScopeContext<()>>),
    LoopPrefix(Box<super::statements::loop_headers::LoopPrefix>),
    Predicate(Box<super::statements::if_headers::PredicateWait>),
    Guard(Box<super::statements::match_headers::GuardWait>),
    Decision(Box<super::statements::branching::DecisionWait>),
    ValueDecision(Box<super::statements::value_production::receiver::ValueDecisionWait>),
    InlineBranches(Box<super::statements::value_production::receiver::InlineBranchWait>),
    Expression(Box<ExpressionFrame>),
    Postfix {
        position: usize,
        receiver: super::expressions::expression_store::ExprId,
        span: Option<crate::compiler_frontend::source::SourceSpan>,
        access: super::field_access::PostfixChainAccess,
        usage: super::field_access::StoredTemplateUse,
    },
    RetainedPostfix(Box<super::field_access::RetainedPostfixFrame>),
    CopyPlace {
        receiver: super::expressions::expression_store::ExprId,
        receiver_span: Option<crate::compiler_frontend::source::SourceSpan>,
    },
    Arguments(Box<ArgumentFrame>),
    Collection(usize, Box<super::statements::collections::CollectionBuild>),
    Map(usize, Box<super::statements::collections::MapBuild>),
    InitializerTemplate(Box<ScopeContext<()>>),
    Template(Box<TemplateFrame>),
    TemplateReplay(Box<super::templates::create_template_node::TemplateReplayFrame>),
    TemplateTypedReplay(Box<super::templates::create_template_node::TemplateTypedReplayFrame>),
    TemplateFinish(Box<super::templates::create_template_node::TemplateFinishFrame>),
    NumericCollection(Box<super::statements::collections::NumericCollectionFrame>),
    NumericPostfix(Box<super::field_access::NumericPostfixFrame>),
    NumericReceiver(Box<super::field_access::NumericReceiverFrame>),
    NumericCatch(Box<super::statements::fallible_handling::NumericCatchFrame>),
    ReturnSlots(Box<super::statements::body_return::ReturnSlots>),
    NumericValueBlock(Box<super::statements::value_production::NumericValueBlockFrame>),
    NumericMatch(Box<super::statements::branching::NumericMatchFrame>),
    NumericThen(Box<super::statements::value_production::parse_values::ThenProgress>),
    NumericInitializer(Box<ScopeContext<()>>, usize),
    Numeric(Box<super::statements::numeric_body_completion::NumericFrame>),
    BodyCompletion(Box<ScopeContext<()>>, usize),
    Head(Box<HeadFrame>),
    Body(Box<BodyFrame>),
    StatementBody(Box<super::statements::body_dispatch::StatementBodyFrame>),
    CatchHandler(Box<super::statements::fallible_handling::CatchHandlerFrame>),
    InlineCatchHandler(Box<super::statements::fallible_handling::InlineCatchHandlerFrame>),
    CatchExpression(Box<super::statements::fallible_handling::CatchExpressionFrame>),
    RetainedCatchExpression(
        Box<super::expressions::parse_expression::RetainedCatchExpressionFrame>,
    ),
    StatementLoop(Box<super::statements::loops::StatementLoopFrame>),
    ProducedValues(Box<super::statements::value_production::parse_values::ProducedValuesFrame>),
    LocalConstant(OwnedExpr, usize),
    LocalDeclaration(Box<super::statements::declarations::LocalDeclarationFrame>),
    SourceDirectiveOperand(OwnedExpr),
    SourceDirectiveRun(Box<crate::compiler_frontend::style_directives::SourceDirectiveRunFrame>),
}

/// One exact fact a suspended consumer needs before it can resume.
///
/// WHAT: carries the required fact and its authored use site. Existing callers that retain a
///       dependency path name a declaration, parameter or field dependency through that path.
/// WHY: a selected receiver contract must request only its own signature, not demand the whole
///      declaration or unrelated defaults.
#[derive(Clone, Copy)]
pub(crate) struct WaitRequirement {
    pub(crate) fact: RequiredFact,
    pub(crate) site: Option<crate::compiler_frontend::source::SourceSpan>,
}

impl WaitRequirement {
    pub(crate) fn dependency(dependency: RequiredDependency) -> Self {
        Self {
            fact: RequiredFact::Declaration(dependency.path),
            site: dependency.site,
        }
    }
}

pub(crate) struct DirectiveWait {
    pub(super) scope: Option<super::ScopeContext<()>>,
    pub(super) requirements: Vec<WaitRequirement>,
    pub(super) frames: Vec<DirectiveFrame>,
}

impl DirectiveWait {
    pub(in crate::compiler_frontend) fn for_operand(
        callees: Vec<RequiredDependency>,
        operand: DirectiveFrame,
    ) -> super::expressions::error::ExpressionParseError {
        super::expressions::error::ExpressionParseError::DirectiveOperand(Box::new(Self {
            scope: None,
            requirements: callees
                .into_iter()
                .map(WaitRequirement::dependency)
                .collect(),
            frames: vec![operand],
        }))
    }

    pub(in crate::compiler_frontend) fn for_fact(
        fact: RequiredFact,
        site: Option<crate::compiler_frontend::source::SourceSpan>,
    ) -> super::expressions::error::ExpressionParseError {
        super::expressions::error::ExpressionParseError::DirectiveOperand(Box::new(Self {
            scope: None,
            requirements: vec![WaitRequirement { fact, site }],
            frames: Vec::new(),
        }))
    }

    pub(in crate::compiler_frontend) fn retain_source_run(
        &mut self,
        run: crate::compiler_frontend::style_directives::SourceDirectiveRunFrame,
    ) {
        self.frames
            .push(DirectiveFrame::SourceDirectiveRun(Box::new(run)));
    }
}

impl DirectiveFrame {
    /// Add the caller's state only when a nested declaration parse has suspended.
    pub(super) fn retain<T>(
        result: Result<T, super::expressions::error::ExpressionParseError>,
        frame: impl FnOnce() -> Self,
    ) -> Result<T, super::expressions::error::ExpressionParseError> {
        use super::expressions::error::ExpressionParseError;
        match result {
            Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                wait.frames.push(frame());
                Err(ExpressionParseError::DirectiveOperand(wait))
            }
            result => result,
        }
    }

    pub(super) fn wrong_owner() -> InfrastructureFailure {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "Directive operand resumed outside its suspended parser frame.",
        )
    }
}

impl ScopeContext {
    /// A plain scope has no parsed header to retain besides the body's lexical identity.
    pub(super) fn suspended_statement_scope(&self) -> Option<ScopeContext> {
        let frames = self.directive_resume.as_ref()?.borrow();
        match frames.last()? {
            DirectiveFrame::StatementBody(frame) => Some(frame.scope.resume(self)),
            _ => None,
        }
    }

    /// Only the interrupted declaration and its lexical children see the stack.
    /// Detaching their tables before yielding also drops this handle.
    pub(super) fn resume_directive(
        &mut self,
        wait: DirectiveWait,
    ) -> Result<(), InfrastructureFailure> {
        let scope = wait.scope.ok_or_else(DirectiveFrame::wrong_owner)?;
        *self = scope.resume(self);
        Rc::make_mut(&mut self.shared).directive_resume = Some(Rc::new(RefCell::new(wait.frames)));
        Ok(())
    }

    pub(super) fn directive_frame(&self) -> Option<DirectiveFrame> {
        self.directive_resume.as_ref()?.borrow_mut().pop()
    }

    pub(in crate::compiler_frontend) fn directive_frame_if(
        &self,
        accepts: impl FnOnce(&DirectiveFrame) -> bool,
    ) -> Option<DirectiveFrame> {
        let mut frames = self.directive_resume.as_ref()?.borrow_mut();
        if accepts(frames.last()?) {
            frames.pop()
        } else {
            None
        }
    }
}

impl std::fmt::Debug for DirectiveWait {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DirectiveWait")
            .field("requirements", &self.requirements.len())
            .field("depth", &self.frames.len())
            .finish()
    }
}
