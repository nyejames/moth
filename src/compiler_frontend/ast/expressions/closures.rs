//! Closure literals and forwarded callbacks at a direct callback argument.
//!
//! WHAT: parses `{names: body}` against the callback contract of the receiving parameter, and
//!       forwards a callback named there.
//! WHY: a callback only exists as a direct argument, so both forms belong to the argument
//!      parser rather than to general expressions. The finished body becomes an ordinary
//!      function node, and the expression only names it.

use std::rc::Rc;
use std::sync::Arc;

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::{AstFunctionIdentity, AstNode, NodeKind};
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOp, OwnedExpr,
};
use crate::compiler_frontend::ast::function_body_to_ast;
use crate::compiler_frontend::ast::generic_functions::GenericRequestBody;
use crate::compiler_frontend::ast::module_ast::emission::emitter::enclosing_callable_contract;
use crate::compiler_frontend::ast::module_ast::scope_context::EnclosingCallableOwner;
use crate::compiler_frontend::ast::statements::functions::{
    CallbackContract, CallbackMismatchKind, FunctionParameter, FunctionSignature,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostic_bag::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, DiagnosticToken, InvalidSignatureMemberReason,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    misplaced_head_constraint, parse_head_constraints,
};
use crate::compiler_frontend::execution_constraints::{
    ConstraintObligations, ExecutionConstraint, RequiredConstraints,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, ensure_bindable_name, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::{TokenRange, TokenRef, TokenTag};
use crate::compiler_frontend::utilities::token_scan::NestingDepth;
use crate::compiler_frontend::value_mode::ValueMode;

/// A closure argument's head and the extent of its body.
struct ClosureSyntax {
    opening: SourceSpan,
    constraints: RequiredConstraints,
    binders: Vec<(StringId, SourceSpan)>,
    body: TokenRange,
}

/// Read a closure's head and find its closing brace, leaving the cursor after it.
///
/// WHY: the body is bounded before it is parsed, so an unclosed brace is reported here and a
///      body can never read past its own closure.
fn parse_closure_syntax(
    cursor: &mut AstCursor,
    context: &ScopeContext,
    strings: &mut StringTable,
) -> Result<ClosureSyntax, ExpressionParseError> {
    let opening = cursor.current_span();
    cursor.advance();
    let mut head = cursor.declaration_cursor();
    let constraints = parse_head_constraints(&mut head, strings)?;
    let binders_start = head.position();
    cursor.set_position(binders_start)?;
    let mut binders = Vec::new();
    while cursor.current_tag() == TokenTag::SYMBOL {
        let span = cursor.current_span();
        let Some(name) = cursor.current_string_id_in(strings)? else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "closure parameter has no symbol",
            )
            .into());
        };
        ensure_bindable_name(name, Some(span), strings)?;
        let earlier = match context.get_reference(&name) {
            Some(previous) => Some(previous.binding_span()),
            None => binders
                .iter()
                .find(|(id, _)| *id == name)
                .map(|(_, earlier)| Some(*earlier)),
        };
        if let Some(earlier) = earlier {
            return Err(context
                .duplicate_declaration(name, Some(span), earlier)
                .into());
        }
        if let Some(error) = context.check_body_binding_visibility(name, Some(span), strings) {
            return Err(error.into());
        }
        validate_identifier_naming(name, Some(span), IdentifierNamingKind::ValueLike, strings)?;
        binders.push((name, span));
        cursor.advance();
        cursor.skip_newlines();
        if cursor.current_tag() != TokenTag::COMMA {
            break;
        }
        cursor.advance();
        cursor.skip_newlines();
    }
    if cursor.current_tag() == TokenTag::MUST {
        return Err(misplaced_head_constraint(&mut cursor.declaration_cursor(), strings).into());
    }
    if cursor.current_tag() != TokenTag::COLON {
        return Err(token_lexical::expected_token_from_projections(
            DiagnosticToken::from_static_tag(TokenTag::COLON),
            cursor.current_diagnostic_token(strings).map_err(|error| {
                InfrastructureFailure::malformed_token_projection(
                    "closure parameter boundary",
                    error,
                )
            })?,
            Some(cursor.current_span()),
        )
        .into());
    }
    cursor.advance();
    let body_start = cursor.current().map(TokenRef::index);
    let mut depth = NestingDepth::default();
    while !cursor.is_at_end() && cursor.current_tag() != TokenTag::EOF {
        let tag = cursor.current_tag();
        if depth.is_top_level() && tag == TokenTag::CLOSE_CURLY {
            let end = cursor.current().map(TokenRef::index);
            let body = body_start
                .zip(end)
                .and_then(|(start, end)| TokenRange::new(cursor.source_id(), start, end))
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "closure body has no source range",
                    )
                })?;
            cursor.advance();
            return Ok(ClosureSyntax {
                opening,
                constraints,
                binders,
                body,
            });
        }
        if depth.is_top_level()
            && matches!(tag, TokenTag::CLOSE_PARENTHESIS | TokenTag::TEMPLATE_CLOSE)
        {
            break;
        }
        if tag == TokenTag::TEMPLATE_HEAD && cursor.skip_current_bracket()? {
            continue;
        }
        depth.step_tag(tag);
        cursor.advance();
    }
    Err(
        token_lexical::missing_closing_delimiter(strings.intern("}"), Some(cursor.current_span()))
            .with_label(
                Some(opening),
                Some(LabelDraftMessage::UnclosedDelimiterStartsHere),
            )
            .into(),
    )
}

/// A closure whose body waits for the body that forms it to complete.
///
/// WHY: an unannotated number around the closure gets its type from every use in its own body.
///      The closure only reads that type, so it can't be parsed until the type is settled.
pub(crate) struct UnparsedClosure {
    /// The forming scope's visible bindings, in the closure's own frame.
    scope: ScopeContext<()>,
    /// What the slot declares. A generic call replaces it once its type arguments are known.
    slot: Arc<CallbackContract>,
    binders: Vec<(StringId, SourceSpan)>,
    required: ConstraintObligations,
    opening: SourceSpan,
    body: TokenRange,
}

impl UnparsedClosure {
    /// Parse the body and leave it beside the callable that forms it.
    #[allow(
        clippy::too_many_arguments,
        reason = "a closure body needs the same separate parser borrows as any function body"
    )]
    pub(in crate::compiler_frontend::ast) fn parse(
        self,
        cursor: &AstCursor,
        forming_body: &ScopeContext,
        type_interner: &mut AstTypeInterner<'_>,
        expression_builder: &mut AstExpressionBuilder,
        const_values: &mut ConstValueStore,
        warnings: &mut DiagnosticBag,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
    ) -> Result<(), ExpressionParseError> {
        let path = self.scope.scope;
        let slot = &self.slot.signature;
        let mut parameters = Vec::with_capacity(self.binders.len());
        for (input, (name, span)) in slot.parameters.iter().zip(self.binders) {
            parameters.push(FunctionParameter {
                id: path_fork
                    .try_intern_child(path, name)
                    .ok_or_else(token_lexical::logical_path_capacity)?,
                type_id: input.type_id,
                value_mode: input.value_mode,
                default: None,
                binding_span: Some(span),
                callback: input.callback.clone(),
            });
        }
        let signature = FunctionSignature {
            parameters,
            return_contract: slot.return_contract.clone(),
        };
        let mut scope = self.scope.resume(forming_body);
        Rc::make_mut(&mut scope.shared).unparsed_closures = Rc::default();
        scope.enclosing_callable = Some(enclosing_callable_contract(
            &signature,
            EnclosingCallableOwner::Function,
        ));
        scope.install_parameters(&signature.parameters, path_fork, string_table)?;
        let scope = scope.with_callable_constraints(
            AstFunctionIdentity::Authored(path),
            false,
            self.required,
        );
        let mut body_cursor = cursor.revisit(self.body).map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("closure body is outside its source: {error:?}"),
            )
        })?;
        let request_start = forming_body.generic_request_checkpoint();
        let body = function_body_to_ast(
            &mut body_cursor,
            scope,
            None,
            type_interner,
            expression_builder,
            const_values,
            warnings,
            string_table,
            path_fork,
        )?
        .expect_complete_nodes("a closure body")?;
        GenericRequestBody::Closure(path).record(
            &mut forming_body
                .shared
                .generic_function_instantiation_requests
                .borrow_mut(),
            request_start,
        );
        forming_body.closures.borrow_mut().push(AstNode {
            kind: NodeKind::Function(path, signature, body),
            span: Some(self.opening),
            scope: path,
        });
        Ok(())
    }
}

/// Give a generic call's closure the slot that the call's type arguments produce.
///
/// WHY: a closure supplies no evidence for a type argument, so it is read before the slot's types
///      are known. Its body waits for them.
pub(in crate::compiler_frontend::ast) fn instantiate_closure_slot(
    context: &ScopeContext,
    closure: PathId,
    slot: &Arc<CallbackContract>,
) {
    if let Some(unparsed) = context
        .unparsed_closures
        .borrow_mut()
        .iter_mut()
        .rfind(|unparsed| unparsed.scope.scope == closure)
    {
        unparsed.slot = Arc::clone(slot);
    }
}

/// Form a closure passed directly to a callback parameter.
///
/// WHAT: the slot supplies input types, access and results. The literal supplies its own input
///       names, extra guarantees and an ordinary function body.
pub(super) fn parse_closure_argument(
    cursor: &mut AstCursor,
    context: &ScopeContext,
    slot: Option<(TypeId, &Arc<CallbackContract>)>,
    expression_builder: &mut AstExpressionBuilder,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<OwnedExpr, ExpressionParseError> {
    let ClosureSyntax {
        opening,
        constraints: required,
        binders,
        body,
    } = parse_closure_syntax(cursor, context, string_table)?;
    let Some((type_id, slot)) = slot else {
        return Err(names_declarations::invalid_signature_member(
            InvalidSignatureMemberReason::ClosureWithoutCallbackSlot,
            Some(opening),
        )
        .into());
    };
    let inputs = &slot.signature.parameters;
    if binders.len() != inputs.len() {
        let extra = binders.get(inputs.len()).map(|(_, span)| *span);
        let unnamed = inputs
            .get(binders.len())
            .and_then(|input| input.binding_span);
        let mut diagnostic = names_declarations::invalid_signature_member(
            InvalidSignatureMemberReason::ClosureBinderCount,
            Some(extra.unwrap_or(opening)),
        );
        if unnamed.is_some() {
            diagnostic =
                diagnostic.with_label(unnamed, Some(LabelDraftMessage::UnnamedCallbackInput));
        }
        return Err(diagnostic.into());
    }

    let scope = context.new_closure_body(string_table, path_fork)?;
    let path = scope.scope;
    context
        .unparsed_closures
        .borrow_mut()
        .push(UnparsedClosure {
            required: ConstraintObligations::for_closure(
                required,
                slot.constraints,
                &slot.constraint_sites,
                opening,
            ),
            scope: scope.suspend(),
            slot: Arc::clone(slot),
            binders,
            opening,
            body,
        });
    Ok(expression_builder.append_expression(
        ExpressionOp::Closure(path),
        Some(opening),
        type_id,
        ValueMode::ImmutableOwned,
    )?)
}

/// Forward a callback that is named directly as a callback argument.
///
/// WHY: a callback is not a storable value. This is the only place its bare name is one.
pub(super) fn parse_forwarded_callback(
    cursor: &mut AstCursor,
    context: &ScopeContext,
    slot: &CallbackContract,
    expression_builder: &mut AstExpressionBuilder,
    string_table: &mut StringTable,
) -> Result<Option<OwnedExpr>, ExpressionParseError> {
    if cursor.current_tag() != TokenTag::SYMBOL
        || cursor.peek_next_tag() == Some(TokenTag::OPEN_PARENTHESIS)
    {
        return Ok(None);
    }
    let Some(binding) = cursor
        .current_string_id_in(string_table)?
        .and_then(|name| context.get_reference(&name))
    else {
        return Ok(None);
    };
    let Some(binding) = binding.ready_declaration() else {
        return Ok(None);
    };
    let Some((type_id, contract)) = context.callback(&binding.id) else {
        return Ok(None);
    };
    let span = Some(cursor.current_span());
    if let Some(mismatch) = contract.mismatch_with(slot) {
        let (reason, label) = match mismatch.kind {
            CallbackMismatchKind::Access => {
                (InvalidSignatureMemberReason::ForwardedCallbackAccess, None)
            }
            CallbackMismatchKind::Guarantee(missing) => (
                match missing {
                    ExecutionConstraint::NotUseFastMath => {
                        InvalidSignatureMemberReason::ForwardedCallbackFastMath
                    }
                    // Two callbacks never disagree about suspension.
                    ExecutionConstraint::NotFail | ExecutionConstraint::NotSuspend => {
                        InvalidSignatureMemberReason::ForwardedCallbackFailure
                    }
                },
                Some(LabelDraftMessage::CallbackConstraint),
            ),
        };
        let mut diagnostic = names_declarations::invalid_signature_member(reason, span);
        if mismatch.site.is_some() {
            diagnostic = diagnostic.with_label(mismatch.site, label);
        }
        return Err(diagnostic.into());
    }
    cursor.advance();
    cursor.skip_newlines();
    Ok(Some(expression_builder.reference_with_type_id(
        binding.id,
        type_id,
        span,
        binding.value_mode,
    )?))
}
