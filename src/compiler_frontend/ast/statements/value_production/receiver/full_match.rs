//! Closed value receivers for subject matches, pattern branches and ordered decisions.

use super::block_body::{ParsedValueBlockBodies, ValueBlockBranchBody};
use super::block_if::finish_parsed_block_value_if;
use super::emit_collected_warnings;
use super::result_type::infer_value_match_result_type;
use super::retained::{DeferredValueBlock, DeferredValueBlockForm, RetainedValueBlock};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::{AstNode, MatchExhaustiveness};
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{AstExpressionBuilder, ExprId};
use crate::compiler_frontend::ast::statements::branching::{
    ParsedBinaryDecision, ParsedMatchBlock, build_predicate_match, parse_binary_decision,
    parse_match_block, parse_ordered_decision,
};
use crate::compiler_frontend::ast::statements::if_headers::ParsedPredicateHeader;
use crate::compiler_frontend::ast::statements::match_patterns::MatchArm;
use crate::compiler_frontend::ast::statements::value_production::completeness::validate_value_match_completeness;
use crate::compiler_frontend::ast::statements::value_production::expression_build::build_value_match_expression;
use crate::compiler_frontend::ast::statements::value_production::types::{
    ActiveValueProductionTarget, ParsedReceiverValue, ValueBlock, ValueMatchBlock,
    ValueReceiverKind,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;

/// Full value matches recurse into statement match bodies, so their result retains internal
/// frozen-token-table failures for the expression parser boundary.
type FullMatchResult<T> = Result<T, ExpressionParseError>;

/// Input for `parse_value_match_at_receiver`.
pub(super) struct ValueMatchParseInput<'a, 'b, 'tokens> {
    pub(super) token_stream: &'a mut AstCursor<'tokens>,
    pub(super) context: &'a ScopeContext,
    pub(super) type_interner: &'a mut AstTypeInterner<'b>,
    pub(super) expression_builder: &'a mut AstExpressionBuilder,
    pub(super) const_values: &'a mut ConstValueStore,
    pub(super) target: ActiveValueProductionTarget,
    pub(super) string_table: &'a mut StringTable,
    pub(super) span: Option<SourceSpan>,
    pub(super) path_fork: &'a mut PathInternerFork,
}

pub(super) enum ValueMatchHead {
    Subject,
    Ordered,
    Binary,
}

/// Body grammar is independent of the result receiver. Keep all authored bodies on the
/// receiver's value target, even if a predicate can later be specialised at compile time.
pub(super) fn parse_value_match_at_receiver(
    input: ValueMatchParseInput<'_, '_, '_>,
    head: ValueMatchHead,
) -> FullMatchResult<ParsedReceiverValue> {
    let ValueMatchParseInput {
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        target,
        string_table,
        span,
        path_fork,
    } = input;

    let mut warnings = DiagnosticBag::new();
    let parsed_match = match head {
        ValueMatchHead::Subject => parse_match_block(
            token_stream,
            context,
            type_interner,
            expression_builder,
            const_values,
            &mut warnings,
            Some(target.clone()),
            string_table,
            path_fork,
        )?,
        ValueMatchHead::Binary => {
            let ParsedBinaryDecision {
                predicate,
                then_body,
                else_body,
                requests,
            } = parse_binary_decision(
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                &mut warnings,
                Some(target.clone()),
                string_table,
                path_fork,
            )?;
            let else_body = else_body.ok_or_else(|| {
                crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                    crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                    "a binary value decision completed without its required fallback",
                )
            })?;
            match predicate {
                ParsedPredicateHeader::Bool(condition) => {
                    emit_collected_warnings(context, warnings);
                    return finish_parsed_block_value_if(
                        condition,
                        ParsedValueBlockBodies {
                            then_body: ValueBlockBranchBody::from_deferred(then_body)?,
                            else_body: ValueBlockBranchBody::from_deferred(else_body)?,
                            generic_request_ranges: requests.ranges(),
                        },
                        target,
                        span,
                        expression_builder,
                        const_values,
                    );
                }
                ParsedPredicateHeader::Pattern(predicate) => build_predicate_match(
                    predicate.scrutinee,
                    predicate.pattern,
                    predicate.guard,
                    then_body,
                    else_body,
                    context.scope,
                )?,
            }
        }
        ValueMatchHead::Ordered => {
            let decision = parse_ordered_decision(
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                &mut warnings,
                Some(target.clone()),
                string_table,
                path_fork,
            )?;
            let (first, remaining, request_end) = decision.into_first(context)?;
            let ranges = first.request_ranges(request_end);
            match first.predicate {
                ParsedPredicateHeader::Bool(condition) => {
                    emit_collected_warnings(context, warnings);
                    return finish_parsed_block_value_if(
                        condition,
                        ParsedValueBlockBodies {
                            then_body: ValueBlockBranchBody::from_deferred(first.body)?,
                            else_body: ValueBlockBranchBody::from_deferred(remaining)?,
                            generic_request_ranges: ranges,
                        },
                        target,
                        span,
                        expression_builder,
                        const_values,
                    );
                }
                ParsedPredicateHeader::Pattern(predicate) => build_predicate_match(
                    predicate.scrutinee,
                    predicate.pattern,
                    predicate.guard,
                    first.body,
                    remaining,
                    context.scope,
                )?,
            }
        }
    };
    emit_collected_warnings(context, warnings);

    let ready = match parsed_match {
        ParsedMatchBlock::Ready(ready) => ready,
        // A pending subject, pattern, guard or arm body keeps the whole match until the body root
        // has selected every numeric origin's type; the value finish then runs once with the
        // resolved inputs.
        ParsedMatchBlock::Retained(match_block) => {
            return Ok(ParsedReceiverValue::Retained(Box::new(
                RetainedValueBlock::value_block(
                    DeferredValueBlock {
                        form: DeferredValueBlockForm::FullMatch {
                            match_block: *match_block,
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

    finish_full_value_match(ValueMatchFinishInput {
        scrutinee: ready.scrutinee,
        arms: ready.arms,
        default: ready.default,
        exhaustiveness: ready.exhaustiveness,
        span,
        expected_result_type_ids: target.result_type_ids.clone(),
        receiver_kind: target.receiver_kind,
        needs_slot_inference: target.needs_slot_inference(),
        expression_builder,
        const_values,
    })
}

/// Input for finishing a full value match whose arm and default bodies are already parsed.
///
/// WHAT: the parsed scrutinee, every authored arm body, the optional default, the match
///       exhaustiveness contract and the receiving routing needed for slot inference.
/// WHY: exhaustiveness, result slots and expression construction must run in one place, whether
///      the bodies came from this parse or from retained bodies resolved later at the enclosing
///      body root.
pub(super) struct ValueMatchFinishInput<'a> {
    pub(super) scrutinee: ExprId,
    pub(super) arms: Vec<MatchArm>,
    pub(super) default: Option<Vec<AstNode>>,
    pub(super) exhaustiveness: MatchExhaustiveness,
    pub(super) span: Option<SourceSpan>,
    pub(super) expected_result_type_ids: Vec<TypeId>,
    pub(super) receiver_kind: ValueReceiverKind,
    pub(super) needs_slot_inference: bool,
    pub(super) expression_builder: &'a mut AstExpressionBuilder,
    pub(super) const_values: &'a mut ConstValueStore,
}

/// Finishes a full value match from parsed arm and default bodies.
///
/// WHAT: validates match completeness, infers the result slots, and builds the value-block
///       expression.
/// WHY: the parse path and a resumed retained body must share one construction owner, so no
///      second inference or validation path can disagree with the authored parse.
pub(super) fn finish_full_value_match(
    input: ValueMatchFinishInput<'_>,
) -> FullMatchResult<ParsedReceiverValue> {
    let ValueMatchFinishInput {
        scrutinee,
        arms,
        default,
        exhaustiveness,
        span,
        expected_result_type_ids,
        receiver_kind,
        needs_slot_inference,
        expression_builder,
        const_values,
    } = input;

    validate_value_match_completeness(
        &arms,
        default.as_deref(),
        span,
        &*expression_builder,
        &*const_values,
    )?;

    if needs_slot_inference {
        return Ok(ParsedReceiverValue::NeedsSlotInference {
            block: ValueBlock::Match(ValueMatchBlock {
                scrutinee,
                arms,
                default,
                exhaustiveness,
                span,
                result_type_ids: Vec::new(),
            }),
            span,
        });
    }

    let result_type_ids = infer_value_match_result_type(
        &arms,
        default.as_deref(),
        &expected_result_type_ids,
        span,
        receiver_kind,
        expression_builder,
        const_values,
    )?;

    Ok(ParsedReceiverValue::Complete(build_value_match_expression(
        ValueMatchBlock {
            scrutinee,
            arms,
            default,
            exhaustiveness,
            span,
            result_type_ids,
        },
        span,
        expression_builder,
    )?))
}
