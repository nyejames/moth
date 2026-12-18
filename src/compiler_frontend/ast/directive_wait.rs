//! A slot default or child decorator may need an executable during declaration.
//! Only these waits own parser frames. Children push first; the caller resumes
//! from its own cursor and consumes the innermost typed operand last.

use super::ScopeContext;
use super::expressions::{
    call_arguments::ArgumentFrame, expression_store::OwnedExpr, parse_expression::ExpressionFrame,
};
use super::templates::{
    create_template_node::TemplateFrame, template_body_parser::BodyFrame,
    template_head_parser::HeadFrame,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::symbols::path_interner::PathId;
use std::{cell::RefCell, rc::Rc};

pub(crate) enum DirectiveFrame {
    Operand(OwnedExpr, usize),
    Parameter(usize, Vec<PathId>),
    LoopScope(Box<ScopeContext<()>>),
    LoopPrefix(Box<super::statements::loop_headers::LoopPrefix>),
    Expression(Box<ExpressionFrame>),
    Postfix {
        position: usize,
        receiver: super::expressions::expression_store::ExprId,
        span: Option<crate::compiler_frontend::source::SourceSpan>,
        usage: super::field_access::StoredTemplateUse,
    },
    Arguments(Box<ArgumentFrame>),
    Collection(usize, Box<super::statements::collections::CollectionBuild>),
    Map(usize, Box<super::statements::collections::MapBuild>),
    Template(Box<TemplateFrame>),
    Head(Box<HeadFrame>),
    Body(Box<BodyFrame>),
}

pub(crate) struct DirectiveWait {
    pub(super) scope: Option<super::ScopeContext<()>>,
    pub(super) callees: Vec<PathId>,
    pub(super) frames: Vec<DirectiveFrame>,
}

impl DirectiveFrame {
    pub(super) fn wrong_owner() -> InfrastructureFailure {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "Directive operand resumed outside its suspended parser frame.",
        )
    }
}

impl ScopeContext {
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

    pub(super) fn directive_frame_if(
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
            .field("callees", &self.callees)
            .field("depth", &self.frames.len())
            .finish()
    }
}
