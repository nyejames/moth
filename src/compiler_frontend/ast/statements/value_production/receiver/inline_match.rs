//! Inline single-predicate value-match body parsing and assembly.
//!
//! WHAT: consumes a committed single-predicate header and parses
//! `then ... else ...` into a `ValueMatchBlock`.
//! WHY: header classification, scrutinee parsing and pattern eligibility live
//! in the shared single-predicate owner so this file does not rescan `if`.

use super::block_body::ValueBlockBranchBody;
use super::inline_then_else::{InlineThenElseInput, InlineThenElseOutcome, parse_inline_then_else};
use super::retain_inline_predicate;
use super::retained::{DeferredValueBlock, DeferredValueBlockForm, RetainedValueBlock};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::MatchExhaustiveness;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::generic_functions::GenericRequestBody;
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredArmPattern, StatementExpression,
};
use crate::compiler_frontend::ast::statements::if_headers::{
    ParsedPatternPredicate, ParsedPredicateHeader,
};
use crate::compiler_frontend::ast::statements::match_patterns::MatchArm;
use crate::compiler_frontend::ast::statements::value_production::expression_build::{
    build_value_match_expression, then_value_node,
};
use crate::compiler_frontend::ast::statements::value_production::types::{
    ActiveValueProductionTarget, ParsedReceiverValue, ValueBlock, ValueMatchBlock,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;

pub(super) struct InlineValueMatchParseInput<'a, 'b, 'tokens> {
    pub(super) token_stream: &'a mut AstCursor<'tokens>,
    pub(super) context: &'a ScopeContext,
    pub(super) type_interner: &'a mut AstTypeInterner<'b>,
    pub(super) expression_builder: &'a mut AstExpressionBuilder,
    pub(super) const_values: &'a mut ConstValueStore,
    pub(super) target: ActiveValueProductionTarget,
    pub(super) string_table: &'a mut StringTable,
    pub(super) predicate: ParsedPatternPredicate,
    pub(super) span: Option<SourceSpan>,
    pub(super) path_fork: &'a mut PathInternerFork,
}

pub(super) fn parse_inline_value_match(
    input: InlineValueMatchParseInput<'_, '_, '_>,
    position: usize,
) -> Result<ParsedReceiverValue, ExpressionParseError> {
    let InlineValueMatchParseInput {
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        target,
        string_table,
        predicate,
        span,
        path_fork,
    } = input;
    let parsed = parse_inline_then_else(InlineThenElseInput {
        token_stream,
        then_context: &predicate.arm_scope,
        else_context: context,
        type_interner,
        expression_builder,
        const_values,
        // The target still rides on the retained form when the subject or pattern has to resolve,
        // so the authored inline bodies parse against a copy of the same receiving context.
        target: target.clone(),
        string_table,
        path_fork,
    });
    let output = match parsed {
        Ok(output) => output,
        Err(error) => {
            return retain_inline_predicate(
                error,
                position,
                ParsedPredicateHeader::Pattern(Box::new(predicate)),
            );
        }
    };
    let ParsedPatternPredicate {
        scrutinee,
        pattern,
        guard,
        arm_scope,
    } = predicate;
    let then_context = &arm_scope;
    let output = match output {
        InlineThenElseOutcome::Complete(output) => {
            if guard.is_some() {
                GenericRequestBody::Conditional(arm_scope.scope).record_range(
                    &mut context
                        .shared
                        .generic_function_instantiation_requests
                        .borrow_mut(),
                    output.generic_request_ranges.then_branch,
                );
            }
            output
        }
        InlineThenElseOutcome::Retained {
            then_body,
            else_body,
            then_range: _,
            else_range: _,
            generic_request_ranges,
        } => {
            if guard.is_some() {
                GenericRequestBody::Conditional(arm_scope.scope).record_range(
                    &mut context
                        .shared
                        .generic_function_instantiation_requests
                        .borrow_mut(),
                    generic_request_ranges.then_branch,
                );
            }
            // A branch still depends on an unresolved numeric origin, so the committed header and
            // the authored inline bodies travel together to the enclosing body root.
            return Ok(ParsedReceiverValue::Retained(Box::new(
                RetainedValueBlock::value_block(
                    DeferredValueBlock {
                        form: DeferredValueBlockForm::SinglePredicate {
                            scrutinee,
                            pattern,
                            guard,
                            then_body: then_body.into_value_block_body(),
                            else_body: else_body.into_value_block_body(),
                        },
                        span,
                        target,
                        resolved_slot_types: None,
                    },
                    span,
                ),
            )));
        }
    };

    let then_body = vec![then_value_node(
        output.then_values,
        output.then_span,
        then_context.scope,
    )];
    let else_body = vec![then_value_node(
        output.else_values,
        output.else_span,
        context.scope,
    )];

    // A subject or pattern that still holds numeric continuations cannot build the match here:
    // the committed header, the authored inline bodies and the match's own form travel to the
    // enclosing body root, where the block's constructor runs once with the resolved inputs.
    let (scrutinee, pattern, guard) = match (scrutinee, pattern, guard) {
        (StatementExpression::Built(scrutinee), DeferredArmPattern::Ready(pattern), None) => {
            (scrutinee, pattern, None)
        }
        (
            StatementExpression::Built(scrutinee),
            DeferredArmPattern::Ready(pattern),
            Some(StatementExpression::Built(guard)),
        ) => (scrutinee, pattern, Some(guard)),
        (scrutinee, pattern, guard) => {
            return Ok(ParsedReceiverValue::Retained(Box::new(
                RetainedValueBlock::value_block(
                    DeferredValueBlock {
                        form: DeferredValueBlockForm::SinglePredicate {
                            scrutinee,
                            pattern,
                            guard,
                            then_body: ValueBlockBranchBody::Nodes {
                                nodes: then_body,
                                scope: then_context.scope,
                            },
                            else_body: ValueBlockBranchBody::Nodes {
                                nodes: else_body,
                                scope: context.scope,
                            },
                        },
                        span,
                        target,
                        resolved_slot_types: None,
                    },
                    span,
                ),
            )));
        }
    };

    let value_match = ValueMatchBlock {
        scrutinee,
        arms: vec![MatchArm {
            pattern,
            guard,
            body: then_body,
            request_body_scope: guard.map(|_| arm_scope.scope),
        }],
        default: Some(else_body),
        exhaustiveness: MatchExhaustiveness::HasDefault,
        span,
        result_type_ids: output.result_type_ids,
    };

    Ok(match output.needs_slot_inference {
        false => ParsedReceiverValue::Complete(build_value_match_expression(
            value_match,
            span,
            expression_builder,
        )?),
        true => ParsedReceiverValue::NeedsSlotInference {
            block: ValueBlock::Match(value_match),
            span,
        },
    })
}
