//! `$before` and `$after` operand intake and validation.
//!
//! WHAT:
//! - Parses the single bare operand, validates compile-time values and rejects
//!   default or positional slot occurrences inside that value.
//! - Normalizes each operand into a durable wrapper reference and
//!   composes both edges into one direct-child wrapper per owning template.
//!
//! WHY:
//! - The two decorators share one wrapper shape: prefix content, the implicit
//!   direct-child slot, then suffix content. Keeping their syntax and
//!   validation here leaves generic style-handler parsing and the TIR wrapper
//!   machinery unchanged.

use super::core_directives::RetainedTemplateOperand;
use super::directive_args::{reject_attached_call_parenthesis, reject_extra_directive_operand};
use super::head_parser::{
    PrescannedHeadRole, TemplateHeadLookup, complete_head_operand, complete_receiver_operand,
    parse_decorator_operand,
};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::resolver::classify_template_from_effective_tir;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringValue, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::{ExpressionParseError, NumericDeferral};
use crate::compiler_frontend::ast::expressions::eval_expression::evaluate_expression;
use crate::compiler_frontend::ast::expressions::expression_rpn::ExpressionRpnItem;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionView, OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::expressions::parse_expression_input::{
    ExpressionParseResources, OrderedLiteralReceiver,
};
use crate::compiler_frontend::ast::field_access::{
    constant_reference_expression_from_declaration, materialize_constant_template_expression,
    project_explicit_const_record_field,
};
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredExpressionServices, DeferredExpressionSuffix, item_is_literal_recipe_shape,
};
use crate::compiler_frontend::ast::templates::create_template_node::take_structural_operand;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, Style, Template, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_body_parser::{
    PendingChild, nested_child_receiving, raw_text_in_ordered_body,
};
use crate::compiler_frontend::ast::templates::template_build_state::TemplateBuildState;
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionOutput, ContributionPosition, TemplateConstructionContext, TemplateIrId,
    TemplateIrNodeId, TemplateIrNodeKind, TemplateIrStore, TemplateTirPhase,
    TemplateWrapperReference, classify_tir_contribution_node, compose_child_decorator_wrapper,
    head_opens_own_receiver, wrapper_reference_for_template,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, InvalidTemplateDirectiveReason, InvalidTemplateSlotReason, TypeMismatchContext,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::type_coercion::parse_context::{
    CastTargetContext, ExpectedType, cast_target_context_for_type_id,
};
use crate::compiler_frontend::utilities::token_scan::{NestingDepth, classify_ast_bracket_at};
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashSet;
use std::cell::{OnceCell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

/// One optional direct-child decorator edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ChildDecoratorEdge {
    Before,
    After,
}

/// A checked const operand retained until the enclosing construction settles.
#[derive(Debug)]
pub(crate) struct ChildDecoratorOperand {
    name: StringId,
    value: ChildDecoratorIntake,
    span: Option<SourceSpan>,
}

#[derive(Debug)]
enum ChildDecoratorIntake {
    Ready {
        value: ChildDecoratorValue,
        type_id: TypeId,
    },
    Numeric(Box<NumericDeferral>),
    Pending(Rc<OnceCell<ChildDecoratorOperand>>),
}

#[derive(Clone, Copy, Debug)]
enum ChildDecoratorValue {
    Template(TemplateWrapperReference),
    Expression {
        id: ExprId,
        string: Option<Option<StringId>>,
    },
}

/// Typed result for the connected child-decorator directive family.
type ChildDecoratorResult<T> = Result<T, TemplateError>;

/// Parses `$before <compile-time value>` or `$after <compile-time value>`.
///
/// The caller leaves the cursor on the directive token. A successful return
/// leaves it after the operand expression so the head parser continues with
/// the separator or body boundary, like a slot declaration.
pub(super) fn parse_child_decorator_directive(
    directive_name: StringId,
    edge: ChildDecoratorEdge,
    token_stream: &mut AstCursor<'_>,
    build_state: &mut TemplateBuildState,
    construction: &mut TemplateConstructionContext,
    services: DeferredExpressionServices<'_, '_>,
) -> ChildDecoratorResult<()> {
    let output = construction
        .output()
        .filter(|_| !construction.is_slot_insert_head);
    let ordered = output.is_some_and(ConstructionOutput::is_ordered);
    // The directive owns its token: the head parser only advances after a
    // directive that did not consume trailing tokens itself.
    token_stream.advance();

    // A decorator never owns a call-argument list; an attached `(` is the removed `$name(...)`
    // shape, while a whitespace-separated parenthesised value stays an ordinary operand.
    reject_attached_call_parenthesis(directive_name, token_stream)?;

    // The assignment spelling was removed with no compatibility mode: `$before` and `$after` take
    // one bare operand on the directive's line.
    if token_stream.current_tag() == TokenTag::ASSIGN {
        return Err(invalid_child_decorator_value(
            directive_name,
            Some(token_stream.current_span()),
            ordered,
        ));
    }

    if child_decorator_value_ends_at(token_stream.current_tag()) {
        return Err(invalid_child_decorator_value(
            directive_name,
            Some(token_stream.current_span()),
            ordered,
        ));
    }

    let start = token_stream.position();
    let operand = complete_head_operand(token_stream, start);
    let bracket_operand = operand
        .as_ref()
        .map(|(operand, end)| (*operand.start(), *end))
        .filter(|&(opening, _)| {
            token_stream
                .token_ref_at(opening)
                .is_some_and(|token| token.tag() == TokenTag::TEMPLATE_HEAD)
        });
    // A later receiver can type a bracket or cast. Once one edge waits for
    // it, the other must join the same authored-order queue: parsing a bare
    // call immediately would run it before the earlier declaration.
    let queued = construction.head_declarations.is_some()
        || construction
            .pending_declarations
            .as_ref()
            .is_some_and(PendingDeclarations::has_pending);
    let opening = bracket_operand.map(|(opening, _)| opening);
    if (queued || output.is_none())
        && let Some(separator) = bracket_operand
            .map(|(_, end)| token_stream.after_newlines(end + 1))
            .or_else(|| operand_separator(token_stream, start, queued))
    {
        // Only an open reference or a structural bracket can add names.
        // In particular, a bracketed cast is not a wrapper interface.
        let inspect_interface = if construction.head_declarations.is_none() {
            false
        } else if let Some(opening) = opening {
            classify_ast_bracket_at(token_stream, opening).is_structural()
        } else if let Some((reference, _)) = operand {
            let lookup = TemplateHeadLookup {
                context: services.context,
                expression_builder: services.expression_builder,
                const_values: services.const_values,
                path_fork: services.path_fork,
                environment: services.type_interner.environment(),
            };
            matches!(
                lookup.reference_role(
                    token_stream,
                    *reference.start(),
                    *reference.end(),
                    services.string_table,
                    false
                )?,
                PrescannedHeadRole::Receiver { .. }
            )
        } else {
            false
        };
        let span = Some(token_stream.current_span());
        let source = RetainedTemplateOperand::capture(token_stream, separator, services.context)?;
        token_stream.set_position(separator)?;
        let result = Rc::new(OnceCell::new());
        construction
            .pending_declarations
            .get_or_insert_with(PendingDeclarations::default)
            .0
            .borrow_mut()
            .push_back(PendingDeclaration::Decorator(Box::new(PendingEdge {
                name: directive_name,
                opening_offset: opening.map(|index| index - start),
                source,
                input: if inspect_interface {
                    EdgeInput::Inspect
                } else {
                    EdgeInput::Syntax
                },
                result: Rc::clone(&result),
            })));
        install_edge(
            build_state,
            edge,
            ChildDecoratorOperand {
                name: directive_name,
                value: ChildDecoratorIntake::Pending(result),
                span,
            },
        );
        return Ok(());
    }
    let operand = parse_child_decorator_operand(
        directive_name,
        token_stream,
        output,
        opening,
        None,
        services,
    )?;
    install_edge(build_state, edge, operand);
    Ok(())
}

fn operand_separator(cursor: &AstCursor<'_>, start: usize, queued: bool) -> Option<usize> {
    if !queued {
        let mut position = start;
        while cursor.token_ref_at(position)?.tag() == TokenTag::OPEN_PARENTHESIS {
            position = cursor.after_newlines(position + 1);
        }
        if cursor.token_ref_at(position)?.tag() != TokenTag::CAST {
            return None;
        }
    }
    let mut depth = NestingDepth::default();
    for index in start.. {
        let tag = cursor.token_ref_at(index)?.tag();
        if depth.is_top_level() && child_decorator_value_ends_at(tag) {
            return Some(index);
        }
        depth.step_tag(tag);
    }
    None
}

enum EdgeParse<'a> {
    Interface(&'a TemplateConstructionContext),
    Declaration(Option<InspectedEdge>),
}

/// Both entry points use the same receiving contract. Interface intake only
/// parses; the declaration queue owns call scheduling and validation.
fn parse_edge_expression(
    directive_name: StringId,
    token_stream: &mut AstCursor<'_>,
    output: Option<ConstructionOutput>,
    opening: Option<usize>,
    mode: EdgeParse<'_>,
    services: &mut DeferredExpressionServices<'_, '_>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let DeferredExpressionServices {
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = services;
    let context = *context;
    let ordered = output.is_some_and(ConstructionOutput::is_ordered);
    let bracket = opening.map(|opening| classify_ast_bracket_at(token_stream, opening));
    let structural = bracket.as_ref().is_some_and(|head| head.is_structural());
    let owns_receiver = if ordered
        && structural
        && let Some(opening) = opening
        && let Some(body_start) = bracket.as_ref().and_then(|head| head.body_start)
    {
        head_opens_own_receiver(
            token_stream,
            opening,
            body_start - 1,
            string_table,
            TemplateHeadLookup {
                context,
                expression_builder,
                const_values,
                path_fork,
                environment: type_interner.environment(),
            },
        )?
    } else {
        false
    };
    let receiver =
        if !owns_receiver && let Some(output @ ConstructionOutput::Ordered { .. }) = output {
            let output = output.unbounded(type_interner.environment_mut_for_derived_types());
            let ConstructionOutput::Ordered {
                collection_type,
                element_type,
            } = output
            else {
                crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "unbounding an ordered construction preserves its lane"
                );
            };
            Some(OrderedLiteralReceiver {
                store: element_type,
                splice: collection_type,
                named_slot: false,
            })
        } else {
            None
        };
    let mut expected = if owns_receiver {
        ExpectedType::Infer
    } else if ordered && structural {
        let receiving = nested_child_receiving(
            output,
            bracket
                .as_ref()
                .is_some_and(|head| head.control_body.is_some()),
            false,
            None,
            type_interner.environment_mut_for_derived_types(),
        );
        if receiving.text_receiver {
            ExpectedType::Known(type_interner.environment().builtins().string)
        } else {
            receiving.expected
        }
    } else if let Some(output @ ConstructionOutput::Ordered { .. }) = output {
        output.interpolation_expected_type(type_interner.environment())
    } else if structural
        || bracket.as_ref().is_some_and(|head| head.is_empty)
        || token_stream.current_tag() == TokenTag::TEMPLATE_HEAD
            && (output.is_some()
                // A bare text bracket can give a cast its Char target without
                // contributing any evidence to the surrounding construction.
                || token_stream
                    .token_ref_at(token_stream.after_newlines(token_stream.position() + 1))
                    .is_some_and(|token| token.tag() == TokenTag::CAST))
    {
        ExpectedType::Known(type_interner.environment().builtins().string)
    } else {
        ExpectedType::Infer
    };
    let mut cast_target = receiver.map_or(CastTargetContext::None, |receiver| {
        cast_target_context_for_type_id(
            receiver.store,
            type_interner.environment(),
            string_table,
            path_fork,
        )
    });
    let inline_authored_constants = ordered
        || (output.is_none() && opening.is_some() && matches!(expected, ExpectedType::Infer));
    context.with_inlined_authored_constants(inline_authored_constants, || {
        let resources = ExpressionParseResources {
            token_stream,
            scope_context: context,
            type_interner,
            expression_builder,
            const_values,
            value_mode: &ValueMode::ImmutableOwned,
            expected_type: &mut expected,
            cast_target_context: &mut cast_target,
            string_table,
            path_fork,
        };
        match mode {
            EdgeParse::Interface(owner) => {
                let scope = context.directive_operand_scope();
                parse_decorator_operand(
                    ExpressionParseResources {
                        scope_context: scope.as_ref().unwrap_or(context),
                        ..resources
                    },
                    receiver,
                    false,
                    Some(owner),
                )
            }
            EdgeParse::Declaration(parsed) => {
                super::directive_args::declaration_operand(directive_name, resources, |resources| {
                    if let Some(edge) = parsed {
                        // Restore the actual parse boundary, just like a suspended
                        // declaration. The queue still owns trailing-token errors.
                        resources.token_stream.set_position(edge.end)?;
                        Ok(edge.expression)
                    } else {
                        parse_decorator_operand(resources, receiver, output.is_none(), None)
                    }
                })
            }
        }
    })
}

fn parse_child_decorator_operand(
    directive_name: StringId,
    token_stream: &mut AstCursor<'_>,
    output: Option<ConstructionOutput>,
    opening: Option<usize>,
    prepared: Option<InspectedEdge>,
    mut services: DeferredExpressionServices<'_, '_>,
) -> ChildDecoratorResult<ChildDecoratorOperand> {
    let assignment_span = Some(token_stream.current_span());
    let parsed = parse_edge_expression(
        directive_name,
        token_stream,
        output,
        opening,
        EdgeParse::Declaration(prepared),
        &mut services,
    );
    let DeferredExpressionServices {
        context,
        expression_builder,
        const_values,
        string_table,
        path_fork,
        ..
    } = services;
    let ordered = output.is_some_and(ConstructionOutput::is_ordered);
    let expression = match parsed {
        Ok(expression) => expression.id(),
        Err(ExpressionParseError::NumericDeferral(deferral)) => {
            let span = deferral.span.or(assignment_span);
            let literal_recipe = output.is_none()
                && matches!(deferral.suffix, DeferredExpressionSuffix::None)
                && deferral.items.iter().all(item_is_literal_recipe_shape)
                && deferral
                    .items
                    .iter()
                    .any(|item| matches!(item, ExpressionRpnItem::PendingNumericLiteral { .. }));
            if !literal_recipe {
                return Err(invalid_child_decorator_value(directive_name, span, ordered));
            }
            reject_extra_directive_operand(directive_name, token_stream)?;
            return Ok(ChildDecoratorOperand {
                name: directive_name,
                value: ChildDecoratorIntake::Numeric(deferral),
                span,
            });
        }
        Err(error) => return Err(error.into()),
    };

    let expression_view = expression_builder.view(expression)?;
    let value_span = expression_view.span().or(assignment_span);
    // A stored constant reaches this position as an ordinary runtime `Reference`, a folded
    // `Constant`, or an explicit const-record field projection. Resolve each through its
    // canonical constant owner before constness classification so a wrapper's template and
    // slot identity survives instead of being rejected as `NonConst`.
    let expression = resolve_stored_constant_value(
        expression,
        expression_builder,
        context,
        const_values,
        string_table,
        path_fork,
        value_span,
    )?;
    let expression_view = expression_builder.view(expression)?;
    let value_kind = expression_view.const_value_kind_with_template_classifier(
        const_values,
        &mut |template| {
            classify_template_from_effective_tir(
                template,
                &context.template_ir_store,
                expression_builder,
                const_values,
                Some(context.external_package_registry.as_ref()),
            )
        },
    )?;

    let value = match decorator_value(expression_view, value_kind, const_values) {
        Some(DecoratorValue::Template(template)) => {
            let store = context.template_ir_store.borrow();
            validate_named_only_slots(&store, template.tir_reference.root)?;
            ChildDecoratorValue::Template(wrapper_reference_for_template(template, &store)?)
        }
        string
            if matches!(
                value_kind,
                ConstValueKind::Literal
                    | ConstValueKind::Composite
                    | ConstValueKind::RenderableTemplate
            ) =>
        {
            ChildDecoratorValue::Expression {
                id: expression,
                string: match string {
                    Some(DecoratorValue::String { plain_text }) => Some(plain_text),
                    _ => None,
                },
            }
        }
        _ => {
            return Err(invalid_child_decorator_value(
                directive_name,
                value_span,
                ordered,
            ));
        }
    };
    Ok(ChildDecoratorOperand {
        name: directive_name,
        value: ChildDecoratorIntake::Ready {
            value,
            type_id: expression_view.value_type_id()?,
        },
        span: value_span,
    })
}

fn install_edge(
    build_state: &mut TemplateBuildState,
    edge: ChildDecoratorEdge,
    operand: ChildDecoratorOperand,
) {
    match edge {
        ChildDecoratorEdge::Before => build_state.child_wrapper_before = Some(operand),
        ChildDecoratorEdge::After => build_state.child_wrapper_after = Some(operand),
    }
}

/// One authored order for declarations that need the same receiver. Edges
/// start in the head, but a default can also precede a later child's edges.
#[derive(Clone, Debug, Default)]
pub(crate) struct PendingDeclarations(Rc<RefCell<VecDeque<PendingDeclaration>>>);

#[derive(Debug)]
enum PendingDeclaration {
    Decorator(Box<PendingEdge>),
    // A later interpolation may fail before an earlier operand has a
    // target. Keep that source error in order, never an operational failure.
    Diagnostic(Option<Box<TemplateError>>),
    RawText(SourceSpan),
    Operand {
        node: TemplateIrNodeId,
        position: ContributionPosition,
        witness: Option<SourceSpan>,
        source: Box<RetainedTemplateOperand>,
    },
    Child(TemplateIrNodeId, Box<PendingChild>),
    Default {
        slot: TemplateIrNodeId,
        target: Option<ConstructionOutput>,
        source: Box<RetainedTemplateOperand>,
    },
}

impl PendingDeclaration {
    fn complete(
        &mut self,
        output: Option<ConstructionOutput>,
        services: &mut DeferredExpressionServices<'_, '_>,
    ) -> ChildDecoratorResult<()> {
        match self {
            Self::Child(_, child) => child.prepare(services)?,
            Self::RawText(span) => {
                if output.is_some_and(ConstructionOutput::is_ordered) {
                    return Err(raw_text_in_ordered_body(Some(*span)));
                }
            }
            Self::Diagnostic(error) => {
                let Some(error) = error.take() else {
                    crate::compiler_bug!(
                        CompilerStage::AstConstruction,
                        "a retained source diagnostic completed twice"
                    )
                };
                return Err(*error);
            }
            Self::Operand {
                node,
                position,
                witness,
                source,
            } => {
                complete_receiver_operand(
                    *node,
                    *position,
                    *witness,
                    source,
                    output.ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "An ordinary operand lost its projected receiver.",
                        )
                    })?,
                    services,
                )?;
            }
            Self::Decorator(edge) => {
                let operand = edge.resolve(output, services)?;
                if edge.result.set(operand).is_err() {
                    crate::compiler_bug!(
                        CompilerStage::AstConstruction,
                        "one result per authored edge"
                    );
                }
            }
            Self::Default {
                slot,
                target,
                source,
            } => {
                if let Some(value) = source.complete_slot_default(target.or(output), services)? {
                    services
                        .context
                        .template_ir_store
                        .borrow_mut()
                        .install_slot_default(*slot, value)?;
                }
            }
        }
        Ok(())
    }
}

/// The pending declarations outside a possible open operand. A closed child
/// contributes a value, not evidence that its parent is open. Only a surviving
/// slot releases this prefix. Keep each known receiver across row boundaries.
#[derive(Clone, Debug)]
pub(crate) struct HeadDeclarations {
    entries: Rc<[(PendingDeclarations, Option<ConstructionOutput>)]>,
    pub(in crate::compiler_frontend::ast::templates) carries_slots: bool,
}

impl HeadDeclarations {
    /// A head consumes its own receiver. Delay that receiver's declarations
    /// without lending it an ancestor's target or releasing that queue.
    pub(crate) fn for_head(head: &TemplateConstructionContext) -> Option<Self> {
        if let Some(prefix) = &head.head_declarations {
            return Some(Self {
                entries: prefix.entries.clone(),
                carries_slots: false,
            });
        }
        let pending = head.pending_declarations.as_ref()?;
        pending.has_pending().then(|| Self {
            entries: Rc::new([(pending.clone(), None)]),
            carries_slots: head.slot_intake().is_none(),
        })
    }

    pub(in crate::compiler_frontend::ast::templates) fn through_body(
        &self,
        parent: &TemplateConstructionContext,
    ) -> Self {
        let output = parent.output();
        let local = parent
            .pending_declarations
            .as_ref()
            .filter(|queue| queue.has_pending());
        if local.is_none()
            && (output.is_none()
                || self
                    .entries
                    .last()
                    .is_some_and(|(_, target)| target.is_some()))
        {
            return self.clone();
        }
        let inherited = self
            .entries
            .iter()
            .map(|(queue, target)| (queue.clone(), target.or(output)));
        Self {
            entries: inherited
                .chain(local.map(|queue| (queue.clone(), output)))
                .collect(),
            carries_slots: self.carries_slots,
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn complete(
        &self,
        output: Option<ConstructionOutput>,
        services: &mut DeferredExpressionServices<'_, '_>,
    ) -> ChildDecoratorResult<()> {
        for (queue, target) in self.entries.iter() {
            queue.complete(target.or(output), services)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
struct InspectedEdge {
    expression: OwnedExpr,
    end: usize,
}

#[derive(Debug)]
enum EdgeInput {
    Syntax,
    Inspect,
    Child {
        child: Box<PendingChild>,
        end: usize,
    },
    Parsed(InspectedEdge),
}

#[derive(Debug)]
struct PendingEdge {
    name: StringId,
    opening_offset: Option<usize>,
    input: EdgeInput,
    source: RetainedTemplateOperand,
    result: Rc<OnceCell<ChildDecoratorOperand>>,
}

impl PendingEdge {
    /// An applicable edge can be the sole source of a named receiver. Retain
    /// the parsed value or its structural continuation, never a second parse.
    fn inspect(
        &mut self,
        owner: &mut TemplateConstructionContext,
        output: ConstructionOutput,
        services: &mut DeferredExpressionServices<'_, '_>,
    ) -> ChildDecoratorResult<()> {
        let (mut cursor, scope) = self.source.resume(services.context)?;
        let opening = self.opening_offset.map(|offset| cursor.position() + offset);
        let parsed = parse_edge_expression(
            self.name,
            &mut cursor,
            Some(output),
            opening,
            EdgeParse::Interface(owner),
            &mut DeferredExpressionServices {
                context: &scope,
                type_interner: services.type_interner,
                expression_builder: services.expression_builder,
                const_values: services.const_values,
                string_table: services.string_table,
                path_fork: services.path_fork,
            },
        );
        let end = cursor.position();
        self.input = match parsed {
            Err(ExpressionParseError::NumericDeferral(deferral)) => {
                let Some(mut child) = take_structural_operand(&deferral.items) else {
                    return Err(invalid_child_decorator_value(
                        self.name,
                        deferral.span,
                        output.is_ordered(),
                    ));
                };
                child.expose_edge_slots(owner)?;
                EdgeInput::Child { child, end }
            }
            Err(error) => return Err(error.into()),
            Ok(expression) => {
                let span = services.expression_builder.view_owned(expression)?.span();
                let id = resolve_stored_constant_value(
                    expression.id(),
                    services.expression_builder,
                    &scope,
                    services.const_values,
                    services.string_table,
                    services.path_fork,
                    span,
                )?;
                let mut value = services.expression_builder.view(id)?;
                while let ExpressionOperationView::Coerce { value: inner, .. } = value.operation() {
                    value = inner;
                }
                if let ExpressionOperationView::Template(template) = value.operation() {
                    owner.expose_edge_reference(template.tir_reference)?;
                }
                EdgeInput::Parsed(InspectedEdge {
                    expression: services.expression_builder.own(id),
                    end,
                })
            }
        };
        Ok(())
    }

    fn resolve(
        &mut self,
        output: Option<ConstructionOutput>,
        services: &mut DeferredExpressionServices<'_, '_>,
    ) -> ChildDecoratorResult<ChildDecoratorOperand> {
        if let EdgeInput::Child { child, .. } = &mut self.input {
            // A suspended nested default resumes on this same child.
            child.prepare(services)?;
            let EdgeInput::Child { child, end } =
                std::mem::replace(&mut self.input, EdgeInput::Syntax)
            else {
                crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "preparing the nested child changed its owning edge"
                )
            };
            self.input = EdgeInput::Parsed(InspectedEdge {
                expression: child.finish_value(services)?,
                end,
            });
        }
        let (mut cursor, scope) = self.source.resume(services.context)?;
        let separator = cursor.length() - 1;
        let (opening, prepared) = match self.input {
            EdgeInput::Parsed(value) => (None, Some(value)),
            _ => (
                self.opening_offset.map(|offset| cursor.position() + offset),
                None,
            ),
        };
        let resolved = parse_child_decorator_operand(
            self.name,
            &mut cursor,
            output,
            opening,
            prepared,
            DeferredExpressionServices {
                context: &scope,
                type_interner: services.type_interner,
                expression_builder: services.expression_builder,
                const_values: services.const_values,
                string_table: services.string_table,
                path_fork: services.path_fork,
            },
        )?;
        // A retained numeric recipe can stop on a newline. The outer head
        // has already advanced past this window, so it cannot reject a
        // second operand for us.
        cursor.skip_newlines();
        if cursor.position() != separator {
            return Err(templates::invalid_template_directive(
                Some(self.name),
                InvalidTemplateDirectiveReason::UnexpectedArguments,
                Some(cursor.current_span()),
            )
            .into());
        }
        Ok(resolved)
    }
}

impl PendingDeclarations {
    pub(in crate::compiler_frontend::ast::templates) fn retain_raw_text(&self, span: SourceSpan) {
        self.0
            .borrow_mut()
            .push_back(PendingDeclaration::RawText(span));
    }

    pub(in crate::compiler_frontend::ast::templates) fn retain_diagnostic(
        &self,
        error: TemplateError,
    ) {
        self.0
            .borrow_mut()
            .push_back(PendingDeclaration::Diagnostic(Some(Box::new(error))));
    }

    pub(in crate::compiler_frontend::ast::templates) fn retain_operand(
        &self,
        node: TemplateIrNodeId,
        position: ContributionPosition,
        witness: Option<SourceSpan>,
        source: RetainedTemplateOperand,
    ) {
        self.0.borrow_mut().push_back(PendingDeclaration::Operand {
            node,
            position,
            witness,
            source: Box::new(source),
        });
    }

    pub(in crate::compiler_frontend::ast::templates) fn retain_child(
        &self,
        node: TemplateIrNodeId,
        child: Box<PendingChild>,
    ) {
        self.0
            .borrow_mut()
            .push_back(PendingDeclaration::Child(node, child));
    }

    pub(in crate::compiler_frontend::ast::templates) fn retain_default(
        &self,
        slot: TemplateIrNodeId,
        target: Option<ConstructionOutput>,
        source: Box<RetainedTemplateOperand>,
    ) {
        self.0.borrow_mut().push_back(PendingDeclaration::Default {
            slot,
            target,
            source,
        });
    }

    pub(in crate::compiler_frontend::ast::templates) fn has_pending(&self) -> bool {
        !self.0.borrow().is_empty()
    }

    pub(in crate::compiler_frontend::ast::templates) fn inspect_edges(
        &self,
        owner: &mut TemplateConstructionContext,
        output: ConstructionOutput,
        services: &mut DeferredExpressionServices<'_, '_>,
    ) -> ChildDecoratorResult<()> {
        let queue = self.0.borrow();
        if !queue.iter().any(|item| matches!(item, PendingDeclaration::Decorator(edge) if matches!(edge.input, EdgeInput::Inspect))) {
            return Ok(());
        }
        let pending = |id| {
            queue.iter().find_map(|entry| match entry {
                PendingDeclaration::Child(node, child) if *node == id => Some(child),
                _ => None,
            })
        };
        let applies = if let Some(receiver) = &owner.head_receiver {
            if let Some(child) = pending(receiver.node) {
                !child.skips_parent_wrappers()
            } else {
                !classify_tir_contribution_node(&owner.store(), receiver.node)?
                    .skips_parent_child_wrappers()
            }
        } else {
            owner.applies_child_edges(|id| {
                pending(id).is_some_and(|child| child.takes_parent_edges())
            })?
        };
        drop(queue);
        if !applies {
            return Ok(());
        }
        // Nested parsing must not retain a borrow over a possible suspension.
        let mut entries = self.0.take();
        let result = entries.iter_mut().try_for_each(|item| {
            if let PendingDeclaration::Decorator(edge) = item
                && matches!(edge.input, EdgeInput::Inspect)
            {
                edge.inspect(owner, output, services)?;
            }
            Ok(())
        });
        self.0.replace(entries);
        result
    }

    pub(in crate::compiler_frontend::ast::templates) fn complete(
        &self,
        output: Option<ConstructionOutput>,
        services: &mut DeferredExpressionServices<'_, '_>,
    ) -> ChildDecoratorResult<()> {
        // Never borrow the queue while an operand can suspend the parser.
        while let Some(mut declaration) = {
            let mut queue = self.0.borrow_mut();
            queue.pop_front()
        } {
            if let Err(error) = declaration.complete(output, services) {
                if matches!(error, TemplateError::DirectiveOperand(_)) {
                    self.0.borrow_mut().push_front(declaration);
                }
                return Err(error);
            }
            if let PendingDeclaration::Child(node, child) = declaration {
                child.finish(node, services)?;
            }
        }
        Ok(())
    }
}

/// Attach one stable wrapper identity before the body lends it to its slots.
/// No typed consumer can observe a pending edge until its output is selected.
pub(crate) fn prepare_child_decorators(
    build: &mut TemplateBuildState,
    construction: &mut TemplateConstructionContext,
    services: &mut DeferredExpressionServices<'_, '_>,
) -> ChildDecoratorResult<()> {
    let output = construction
        .output()
        .filter(|_| construction.head_declarations.is_none());
    if let Some(pending) = &construction.pending_declarations
        && (output.is_some() || build.unbound_named_insert)
    {
        pending.complete(
            output.filter(|_| !construction.is_slot_insert_head),
            services,
        )?;
    }
    if !build.has_child_decorators() {
        return Ok(());
    }
    if build.unbound_named_insert
        || construction.is_ordered() && build.ordered_insert_has_restricted_directive()
    {
        return Ok(());
    }
    if let Some(output) = output {
        finish_child_decorators(build, output, services)
    } else {
        prepare_inferred_child_decorators(build, services)
    }
}

/// Wire the receiving decorator into slots before they forward or compose. The
/// provisional reference belongs to this construction, not to its type evidence.
fn prepare_inferred_child_decorators(
    build_state: &mut TemplateBuildState,
    services: &mut DeferredExpressionServices<'_, '_>,
) -> ChildDecoratorResult<()> {
    let output = ConstructionOutput::Text;
    let mut ready = true;
    let mut bind = |operand: &ChildDecoratorOperand| -> ChildDecoratorResult<_> {
        let bound = bind_text_edge(operand, services)?;
        ready &= bound.is_some();
        Ok(bound)
    };
    let before = build_state
        .child_wrapper_before
        .as_ref()
        .map(&mut bind)
        .transpose()?
        .flatten();
    let after = build_state
        .child_wrapper_after
        .as_ref()
        .map(bind)
        .transpose()?
        .flatten();
    build_state.provisional_text_decorators = ready;
    let mut store = services.context.template_ir_store.borrow_mut();
    let reference = compose_child_decorator_wrapper(&mut store, before, after, output, None)?;
    store.register_provisional_wrapper(reference.root);
    build_state.child_wrappers.push(reference);
    Ok(())
}

type BoundChildDecorator = (TemplateWrapperReference, Option<OrderedContributionRole>);

fn bind_text_edge(
    operand: &ChildDecoratorOperand,
    services: &mut DeferredExpressionServices<'_, '_>,
) -> ChildDecoratorResult<Option<BoundChildDecorator>> {
    let ChildDecoratorIntake::Ready { value, .. } = operand.value else {
        return Ok(None);
    };
    let reference = match value {
        ChildDecoratorValue::Template(reference) => reference,
        ChildDecoratorValue::Expression {
            id,
            string: Some(text),
        } => decorator_expression_wrapper(
            id,
            text,
            operand.span,
            ConstructionOutput::Text,
            None,
            services.context,
            services.string_table,
        )?,
        ChildDecoratorValue::Expression { string: None, .. } => return Ok(None),
    };
    Ok(Some((reference, None)))
}

/// Binds both edge roles to the settled receiving body, never the other way round.
pub(crate) fn finish_child_decorators(
    build_state: &mut TemplateBuildState,
    output: ConstructionOutput,
    services: &mut DeferredExpressionServices<'_, '_>,
) -> ChildDecoratorResult<()> {
    let resolved = |edge: ChildDecoratorOperand| -> ChildDecoratorResult<_> {
        if let ChildDecoratorIntake::Pending(result) = edge.value {
            return Rc::into_inner(result)
                .and_then(OnceCell::into_inner)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Child decorator reached composition without its declaration result.",
                    )
                    .into()
                });
        }
        Ok(edge)
    };
    let before = build_state
        .child_wrapper_before
        .take()
        .map(resolved)
        .transpose()?;
    let after = build_state
        .child_wrapper_after
        .take()
        .map(resolved)
        .transpose()?;
    if before.is_none() && after.is_none() {
        return Ok(());
    }

    if output.is_text() && build_state.provisional_text_decorators {
        services
            .context
            .template_ir_store
            .borrow_mut()
            .settle_provisional_wrapper(build_state.child_wrappers[0].root, output);
        return Ok(());
    }
    let provisional = build_state
        .child_wrappers
        .first()
        .map(|wrapper| wrapper.root);
    let reference = bind_edges(before, after, output, provisional, services)?;
    if provisional.is_none() {
        build_state.child_wrappers.push(reference);
    }
    Ok(())
}

fn bind_edges(
    before: Option<ChildDecoratorOperand>,
    after: Option<ChildDecoratorOperand>,
    output: ConstructionOutput,
    provisional: Option<TemplateIrId>,
    services: &mut DeferredExpressionServices<'_, '_>,
) -> ChildDecoratorResult<TemplateWrapperReference> {
    let output = output.unbounded(services.type_interner.environment_mut_for_derived_types());
    let mut bind = |operand: ChildDecoratorOperand| {
        if output.is_text() {
            return bind_text_edge(&operand, services)?
                .ok_or_else(|| invalid_child_decorator_value(operand.name, operand.span, false));
        }
        let ChildDecoratorOperand { value, span, .. } = operand;
        let (value, type_id) = match value {
            ChildDecoratorIntake::Ready { value, type_id } => (value, type_id),
            ChildDecoratorIntake::Pending(_) => crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "decorator binding follows operand resolution"
            ),
            ChildDecoratorIntake::Numeric(deferral) => {
                let mut expected =
                    output.interpolation_expected_type(services.type_interner.environment());
                let expression = evaluate_expression(
                    services.context,
                    deferral.items,
                    services.type_interner,
                    services.expression_builder,
                    services.const_values,
                    &mut expected,
                    TypeMismatchContext::General,
                    &deferral.value_mode,
                    services.string_table,
                    services.path_fork,
                )
                .map_err(ExpressionParseError::from)?;
                let type_id = services
                    .expression_builder
                    .view_owned(expression)?
                    .value_type_id()?;
                (
                    ChildDecoratorValue::Expression {
                        id: expression.id(),
                        string: None,
                    },
                    type_id,
                )
            }
        };
        let role = output.contribution_role(
            type_id,
            ContributionPosition::Body,
            services.type_interner.environment(),
            services.context,
            span,
        )?;
        match value {
            ChildDecoratorValue::Template(reference) => Ok((reference, Some(role))),
            ChildDecoratorValue::Expression { id, .. } => Ok((
                decorator_expression_wrapper(
                    id,
                    None,
                    span,
                    output,
                    Some(role),
                    services.context,
                    services.string_table,
                )?,
                Some(OrderedContributionRole::SpliceElements),
            )),
        }
    };
    let before = before.map(&mut bind).transpose()?;
    let after = after.map(bind).transpose()?;
    Ok(compose_child_decorator_wrapper(
        &mut services.context.template_ir_store.borrow_mut(),
        before,
        after,
        output,
        provisional,
    )?)
}

/// Resolves one stored compile-time value into the shape decorator classification needs.
///
/// WHAT: replaces a runtime-context `Reference` with the constant resolution a constant context
///       receives, projects an explicit const-record field through the canonical field owner, and
///       rebuilds a folded template-wrapper constant into a `Template` expression.
/// WHY: decorator values are compile-time composition patterns even when the owning template is
///      runtime-capable. Each step delegates to its existing owner, so this path neither evaluates
///      a value a second time nor accepts runtime data absent from the constant store.
fn resolve_stored_constant_value(
    expression: ExprId,
    expression_builder: &mut AstExpressionBuilder,
    context: &ScopeContext,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
    span: Option<SourceSpan>,
) -> ChildDecoratorResult<ExprId> {
    let expression = resolve_stored_constant_reference(
        expression,
        expression_builder,
        context,
        const_values,
        string_table,
        path_fork,
        span,
    )?;
    let expression = project_stored_constant_field(
        expression,
        expression_builder,
        context,
        const_values,
        path_fork,
    )?;
    let materialized = materialize_constant_template_expression(
        expression_builder.own(expression),
        context,
        expression_builder,
        const_values,
        string_table,
        span,
    )?;
    Ok(materialized.id())
}

/// Projects an explicit const-record field into its folded constant value.
///
/// WHAT: delegates to the postfix field owner so a decorator value such as `settings.prefix`
///       reaches classification with the field's stored constant identity.
/// WHY: a runtime-capable receiver keeps the field access as an expression, while a constant
///      receiver inlines the same field as a folded constant. Both forms must resolve through the
///      canonical projection, which applies visibility, authored `#` provenance and const-record
///      checks, so a runtime record keeps its field access and is rejected by the value check.
fn project_stored_constant_field(
    expression: ExprId,
    expression_builder: &mut AstExpressionBuilder,
    context: &ScopeContext,
    const_values: &ConstValueStore,
    path_fork: &PathInternerFork,
) -> ChildDecoratorResult<ExprId> {
    let projected = project_explicit_const_record_field(
        expression_builder.own(expression),
        context,
        path_fork,
        expression_builder,
        const_values,
    )?;
    Ok(projected.map_or(expression, |projected| projected.id()))
}

/// Resolves a direct reference to an explicit compile-time constant.
///
/// WHAT: replaces a runtime-context `Reference` with the same constant resolution a
///       constant context receives: an authored initializer keeps its expression and TIR
///       identity, while an imported constant template rebuilds through the canonical
///       stored public projection.
/// WHY: decorator values are compile-time composition patterns even when the owning template
///      is runtime-capable. A declaration without authored compile-time provenance keeps its
///      `Reference` so the ordinary value check rejects it instead of turning a runtime
///      template into a wrapper.
fn resolve_stored_constant_reference(
    expression: ExprId,
    expression_builder: &mut AstExpressionBuilder,
    context: &ScopeContext,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
    span: Option<SourceSpan>,
) -> ChildDecoratorResult<ExprId> {
    let view = expression_builder.view(expression)?;
    let ExpressionOperationView::Reference(path) = view.operation() else {
        return Ok(expression);
    };

    // Module and imported constants resolve by their canonical path. Body-local constants live
    // in lexical frames, so they fall back to the simple name and must still name this exact
    // declaration: a same-named binding resolved later would be a different value than the
    // expression already carries.
    let declaration = context
        .shared
        .top_level_declarations
        .get_visible_resolved_by_path(&path, context.visible_declaration_ids.as_deref());
    let lexical_reference = if declaration.is_none() {
        let Some(name) = path_fork.component(path) else {
            return Ok(expression);
        };
        context.get_reference(&name)
    } else {
        None
    };
    let declaration = match declaration {
        Some(declaration) => declaration,
        None => {
            let Some(reference) = lexical_reference.as_ref() else {
                return Ok(expression);
            };
            let Some(declaration) = reference.ready_declaration() else {
                return Ok(expression);
            };
            if declaration.id != path {
                return Ok(expression);
            }
            declaration
        }
    };

    // Only authored compile-time constants may become wrapper values; a runtime template or
    // variable keeps its Reference and is rejected by the ordinary value check.
    if !context.is_explicit_compile_time_constant(declaration) {
        return Ok(expression);
    }

    Ok(constant_reference_expression_from_declaration(
        declaration,
        context,
        expression_builder,
        const_values,
        string_table,
        span,
    )?
    .id())
}

/// One accepted child-decorator value after compile-time validation.
enum DecoratorValue<'a> {
    /// A constant template value; its wrapper identity is preserved.
    Template(&'a Template),
    /// A compile-time `String`. `plain_text` is present only when the value can
    /// keep the plain-text fast path; structural pieces stay a dynamic expression.
    String { plain_text: Option<StringId> },
}

/// Selects the accepted value shape without evaluating anything a second time.
fn decorator_value<'a>(
    expression: ExpressionView<'a>,
    value_kind: ConstValueKind,
    const_values: &ConstValueStore,
) -> Option<DecoratorValue<'a>> {
    match expression.operation() {
        ExpressionOperationView::Template(template)
            if matches!(
                value_kind,
                ConstValueKind::RenderableTemplate | ConstValueKind::TemplateWrapper
            ) =>
        {
            Some(DecoratorValue::Template(template))
        }

        ExpressionOperationView::Coerce { value, .. } => {
            decorator_value(value, value_kind, const_values)
        }

        ExpressionOperationView::Constant(_) if value_kind.is_compile_time_value() => {
            let plain_text = match constant_string_payload(expression, const_values)? {
                ConstantStringPayload::Text {
                    text,
                    carries_provenance: false,
                } if expression
                    .occurrence_facts()
                    .is_none_or(|facts| facts.provenance.is_empty()) =>
                {
                    Some(text)
                }
                ConstantStringPayload::Text { .. } | ConstantStringPayload::Pieces => None,
            };
            Some(DecoratorValue::String { plain_text })
        }

        _ => None,
    }
}

/// The compile-time `String` payload behind an accepted constant expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConstantStringPayload {
    Text {
        text: StringId,
        /// Whether the spelling carries synthetic interface provenance that the
        /// plain-text fast path would drop.
        carries_provenance: bool,
    },
    Pieces,
}

/// Resolves the constant `String` behind an accepted constant expression.
///
/// Coercion payloads are transparent: the decorator value is the string the
/// expression produced, not the coercion step. Non-String payloads are
/// rejected by returning `None`. The payload, not the value-kind label, owns
/// this decision: a folded template-derived String is classified
/// `RenderableTemplate` but is still an ordinary compile-time `String`.
fn constant_string_payload(
    expression: ExpressionView<'_>,
    const_values: &ConstValueStore,
) -> Option<ConstantStringPayload> {
    match expression.operation() {
        ExpressionOperationView::Constant(value) => {
            let mut resolved = value;
            let mut carries_provenance = false;
            loop {
                carries_provenance |= const_values
                    .metadata(resolved)
                    .is_some_and(|metadata| !metadata.synthetic_interface_provenance.is_empty());
                match const_values.payload(resolved)? {
                    ConstValuePayload::String(ConstStringValue::Text(text)) => {
                        return Some(ConstantStringPayload::Text {
                            text: *text,
                            carries_provenance,
                        });
                    }
                    ConstValuePayload::String(ConstStringValue::Pieces(_)) => {
                        return Some(ConstantStringPayload::Pieces);
                    }
                    ConstValuePayload::Coerced(inner) => resolved = *inner,
                    _ => return None,
                }
            }
        }
        ExpressionOperationView::Coerce { value, .. } => {
            constant_string_payload(value, const_values)
        }
        _ => None,
    }
}

/// Builds a wrapper template around a completed compile-time operand.
fn decorator_expression_wrapper(
    expression: ExprId,
    plain_text: Option<StringId>,
    span: Option<SourceSpan>,
    output: ConstructionOutput,
    role: Option<OrderedContributionRole>,
    context: &ScopeContext,
    string_table: &StringTable,
) -> ChildDecoratorResult<TemplateWrapperReference> {
    let mut construction_context =
        TemplateConstructionContext::new(context.template_ir_store.clone(), span)
            .with_numeric_policy(context.numeric_policy.get());
    construction_context.set_output(output);
    match plain_text {
        Some(text) => {
            construction_context.record_text(text, string_table.resolve(text).len(), span);
        }
        None if role.is_some() => {
            construction_context.record_dynamic_expression(
                expression,
                TemplateSegmentOrigin::Head,
                role,
                span,
                false,
            );
        }
        None => {
            construction_context.record_head_dynamic_expression(expression, span);
        }
    }

    // The wrapper root is complete once the literal or dynamic expression is
    // recorded: it owns no child contributions or slot routing awaiting
    // composition. Wrapper sets consume wrapper references as preparation and
    // projection roots, which require `Composed`-or-later identity; `Parsed`
    // would understate the finished root and block const-template projection.
    let reference = construction_context.finish(
        Style::default(),
        TemplateType::String,
        TemplateTirPhase::Composed,
    )?;

    Ok(TemplateWrapperReference::new(
        reference.root,
        reference.phase,
        reference.context,
    ))
}

/// Rejects default or positional `$slot` occurrences and unnamed or positional
/// `$supplied` guards anywhere in a decorator value.
///
/// Named keys are the value's only addressable interface: the composite wrapper
/// owns the single implicit default insertion point for the direct child, so a
/// default or positional guard would test that insertion point instead of a key
/// the enclosing application can address. Nested template values are part of the
/// same authored wrapper, so the walk follows child-template references, insert
/// contributions and control-flow bodies.
fn validate_named_only_slots(
    store: &TemplateIrStore,
    template_id: TemplateIrId,
) -> ChildDecoratorResult<()> {
    let mut visited_templates = FxHashSet::default();
    let mut visited_nodes = FxHashSet::default();
    visited_templates.insert(template_id);
    validate_named_only_slots_in_template(
        store,
        template_id,
        &mut visited_templates,
        &mut visited_nodes,
    )
}

fn validate_named_only_slots_in_template(
    store: &TemplateIrStore,
    template_id: TemplateIrId,
    visited_templates: &mut FxHashSet<TemplateIrId>,
    visited_nodes: &mut FxHashSet<TemplateIrNodeId>,
) -> ChildDecoratorResult<()> {
    let root = store
        .get_template(template_id)
        .map(|template| template.root)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "child decorator validation referenced a missing template.",
            )
        })?;
    validate_named_only_slots_in_node(store, root, visited_templates, visited_nodes)
}

fn validate_named_only_slots_in_node(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
    visited_templates: &mut FxHashSet<TemplateIrId>,
    visited_nodes: &mut FxHashSet<TemplateIrNodeId>,
) -> ChildDecoratorResult<()> {
    if !visited_nodes.insert(node_id) {
        return Ok(());
    }
    let node = store.get_node(node_id).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "child decorator validation referenced a missing node.",
        )
    })?;

    match &node.kind {
        TemplateIrNodeKind::Sequence { children } => {
            for child_id in children {
                validate_named_only_slots_in_node(
                    store,
                    *child_id,
                    visited_templates,
                    visited_nodes,
                )?;
            }
        }

        TemplateIrNodeKind::SuppliedGuard { key, body } => {
            if !matches!(key, SlotKey::Named(_)) {
                return Err(templates::invalid_template_slot(
                    InvalidTemplateSlotReason::UnnamedSuppliedInChildDecorator,
                    None,
                    None,
                    node.span,
                )
                .into());
            }
            validate_named_only_slots_in_node(store, *body, visited_templates, visited_nodes)?;
        }

        TemplateIrNodeKind::Slot { placeholder } => match &placeholder.key {
            SlotKey::Default => {
                return Err(templates::invalid_template_slot(
                    InvalidTemplateSlotReason::DefaultSlotInChildDecorator,
                    None,
                    None,
                    node.span,
                )
                .into());
            }
            SlotKey::Positional(_) => {
                return Err(templates::invalid_template_slot(
                    InvalidTemplateSlotReason::PositionalSlotInChildDecorator,
                    None,
                    None,
                    node.span,
                )
                .into());
            }
            SlotKey::Named(_) => {}
        },

        TemplateIrNodeKind::ChildTemplate { reference, .. } => {
            if visited_templates.insert(reference.root) {
                validate_named_only_slots_in_template(
                    store,
                    reference.root,
                    visited_templates,
                    visited_nodes,
                )?;
            }
        }

        TemplateIrNodeKind::InsertContribution { template } => {
            if visited_templates.insert(*template) {
                validate_named_only_slots_in_template(
                    store,
                    *template,
                    visited_templates,
                    visited_nodes,
                )?;
            }
        }

        TemplateIrNodeKind::Conditional { .. }
        | TemplateIrNodeKind::Loop { .. }
        | TemplateIrNodeKind::RetainedNumericIntake(_) => {
            if let Some((body, wrapper)) = node.kind.control_roots() {
                for child in std::iter::once(body).chain(wrapper) {
                    validate_named_only_slots_in_node(
                        store,
                        child,
                        visited_templates,
                        visited_nodes,
                    )?;
                }
            }
        }

        TemplateIrNodeKind::Text { .. }
        | TemplateIrNodeKind::DynamicExpression { .. }
        | TemplateIrNodeKind::AggregateOutput
        | TemplateIrNodeKind::RuntimeSlotSite { .. }
        | TemplateIrNodeKind::RuntimeSlotContributionSource { .. }
        | TemplateIrNodeKind::Provenance(_) => {}
    }

    Ok(())
}

/// Builds the directive-owned diagnostic for an unusable decorator value.
fn invalid_child_decorator_value(
    directive_name: StringId,
    span: Option<SourceSpan>,
    ordered: bool,
) -> TemplateError {
    templates::invalid_template_directive(
        Some(directive_name),
        if ordered {
            InvalidTemplateDirectiveReason::InvalidOrderedChildDecoratorValue
        } else {
            InvalidTemplateDirectiveReason::InvalidChildDecoratorValue
        },
        span,
    )
    .into()
}

/// Tokens that cannot begin an assigned decorator value.
fn child_decorator_value_ends_at(tag: TokenTag) -> bool {
    matches!(
        tag,
        TokenTag::TEMPLATE_CLOSE
            | TokenTag::START_TEMPLATE_BODY
            | TokenTag::COMMA
            | TokenTag::EOF
            | TokenTag::ELSE
            | TokenTag::END
            | TokenTag::CLOSE_CURLY
    )
}
