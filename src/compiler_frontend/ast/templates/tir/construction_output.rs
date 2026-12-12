//! Construction-output contract for one TIR template.
//!
//! Resolve text or ordered output before interpolation typing so intake and folding
//! use the same contract. Derived templates carry that contract without rescanning.

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::parse_expression_input::OrderedLiteralReceiver;
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeContext;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, templates, types_borrows_targets,
};
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, InvalidTemplateStructureReason, TypeMismatchContext,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::style_directives::{
    CoreStyleDirectiveKind, StyleDirectiveKind, StyleDirectiveRegistry, StyleDirectiveSpec,
    TemplateHeadTag,
};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::type_coercion::parse_context::{
    CastTargetContext, ExpectedType, is_numeric_literal_destination_type_id,
};
use crate::compiler_frontend::utilities::token_scan::NestingDepth;

/// TIR-local result of one structural construction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ConstructionOutput {
    /// Character construction. Existing text owners keep this default.
    #[default]
    Text,
    /// Growable ordered construction of `element_type`.
    Ordered {
        collection_type: TypeId,
        element_type: TypeId,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContributionPosition {
    Head,
    Body,
    Spread,
}

impl ConstructionOutput {
    pub(crate) fn is_ordered(self) -> bool {
        matches!(self, Self::Ordered { .. })
    }

    /// Literal hint for interpolations. Numeric leaves use the element identity; other
    /// interpolations stay inferred so `[T]` children can splice.
    pub(crate) fn interpolation_expected_type(self, environment: &TypeEnvironment) -> ExpectedType {
        match self {
            Self::Ordered { element_type, .. }
                if is_numeric_literal_destination_type_id(element_type, environment) =>
            {
                ExpectedType::NumericLiteral(element_type)
            }
            _ => ExpectedType::Infer,
        }
    }

    pub(crate) fn contribution_role(
        self,
        contributed: TypeId,
        position: ContributionPosition,
        environment: &TypeEnvironment,
        context: &ScopeContext,
        span: Option<SourceSpan>,
    ) -> Result<OrderedContributionRole, TemplateError> {
        let Self::Ordered {
            collection_type,
            element_type,
        } = self
        else {
            unreachable!("only ordered construction intake assigns contribution roles")
        };
        let construction_facts = context.generic_construction.as_ref();
        let retained_role = construction_facts.and_then(|facts| facts.retained_role(span));
        let authored_spread = position == ContributionPosition::Spread;
        let can_store = !authored_spread && contributed == element_type;
        let splice_element = || environment.collection_element_type(contributed);
        let role = if can_store && retained_role != Some(OrderedContributionRole::SpliceElements) {
            OrderedContributionRole::StoreOne
        } else if position != ContributionPosition::Head
            && (authored_spread || retained_role != Some(OrderedContributionRole::StoreOne))
            && (contributed == collection_type || splice_element() == Some(element_type))
        {
            OrderedContributionRole::SpliceElements
        } else {
            if authored_spread {
                let Some(found_element) = splice_element() else {
                    return Err(spread_operand_error(contributed, false, span));
                };
                return Err(types_borrows_targets::type_mismatch(
                    element_type,
                    found_element,
                    TypeMismatchContext::CollectionElement,
                    span,
                )
                .into());
            }
            return Err(types_borrows_targets::type_mismatch(
                if retained_role == Some(OrderedContributionRole::SpliceElements) {
                    collection_type
                } else {
                    element_type
                },
                contributed,
                TypeMismatchContext::General,
                span,
            )
            .into());
        };
        // The const interpreter cannot fold maps; runtime values use ordinary storage.
        if (context.kind.is_constant_context() || context.is_const_body())
            && environment.is_map_type(contributed)
        {
            return Err(choices_control_flow::compile_time_evaluation_error(
                CompileTimeEvaluationErrorReason::ConstantInitializerNotFoldable,
                None,
                span,
            )
            .into());
        }
        if let Some(facts) = construction_facts {
            facts.record_role(span, role);
        }
        Ok(role)
    }
}

pub(crate) fn spread_operand_error(
    type_id: TypeId,
    string_required: bool,
    span: Option<SourceSpan>,
) -> TemplateError {
    templates::invalid_template_structure(
        if string_required {
            InvalidTemplateStructureReason::SpreadRequiresString { type_id }
        } else {
            InvalidTemplateStructureReason::SpreadRequiresCollection { type_id }
        },
        span,
    )
    .into()
}

/// Receiving evidence carried through `parse_template_expression` and `Template::new_*`.
#[derive(Clone, Copy)]
pub(crate) struct TemplateReceivingEvidence {
    pub(crate) expected: ExpectedType,
    pub(crate) text_receiver: bool,
    pub(crate) classified_head_spread: Option<bool>,
    pub(crate) ordered_spread_receiver: Option<OrderedLiteralReceiver>,
    pub(crate) complete_spread_source_wrapper: bool,
}

impl TemplateReceivingEvidence {
    pub(crate) fn infer() -> Self {
        Self {
            expected: ExpectedType::Infer,
            text_receiver: false,
            classified_head_spread: None,
            ordered_spread_receiver: None,
            complete_spread_source_wrapper: false,
        }
    }

    pub(crate) fn from_parse_hints(
        expected: ExpectedType,
        cast_target: CastTargetContext,
        environment: &TypeEnvironment,
    ) -> Self {
        Self {
            expected,
            text_receiver: is_string_cast_target(cast_target, environment),
            ..Self::infer()
        }
    }

    pub(crate) fn known(type_id: TypeId) -> Self {
        Self {
            expected: ExpectedType::Known(type_id),
            text_receiver: false,
            ..Self::infer()
        }
    }

    pub(crate) fn text() -> Self {
        Self {
            expected: ExpectedType::Infer,
            text_receiver: true,
            ..Self::infer()
        }
    }
}

/// A fixed destination is unsupported; token payload failures retain their original cause.
#[derive(Debug)]
pub(crate) enum OrderedReceiverRejection {
    FixedDestination,
    RetainedPayload(InfrastructureFailure),
}

/// Decide the contract from receiving evidence, formatters and own-depth raw text.
///
/// An established `[T]` wins even over raw text. Without a receiver or text evidence,
/// intake uses the Text default but can still report conflicting collection witnesses.
pub(crate) fn resolve_construction_output(
    evidence: TemplateReceivingEvidence,
    environment: &TypeEnvironment,
    token_stream: &AstCursor<'_>,
    string_table: &mut StringTable,
    style_directives: &StyleDirectiveRegistry,
) -> Result<Option<ConstructionOutput>, OrderedReceiverRejection> {
    if let Some(output) = ordered_receiver_output(evidence.expected, environment)? {
        return Ok(Some(output));
    }
    if evidence.text_receiver
        || evidence.expected.known_type_id().is_some_and(|type_id| {
            unwrap_option_layers(type_id, environment) == environment.builtins().string
        })
        || construction_establishes_text(token_stream, string_table, style_directives)
            .map_err(OrderedReceiverRejection::RetainedPayload)?
    {
        return Ok(Some(ConstructionOutput::Text));
    }
    Ok(None)
}

fn ordered_receiver_output(
    expected: ExpectedType,
    environment: &TypeEnvironment,
) -> Result<Option<ConstructionOutput>, OrderedReceiverRejection> {
    let Some(type_id) = expected.known_type_id() else {
        return Ok(None);
    };
    let type_id = unwrap_option_layers(type_id, environment);
    if type_id == environment.builtins().string {
        return Ok(None);
    }
    let Some(shape) = environment.collection_shape(type_id) else {
        return Ok(None);
    };
    if shape.fixed_capacity.is_some() {
        return Err(OrderedReceiverRejection::FixedDestination);
    }
    Ok(Some(ConstructionOutput::Ordered {
        collection_type: type_id,
        element_type: shape.element_type,
    }))
}

/// Check the construction's own head and body for text evidence. Use retained
/// closers to leave nested values to their own analysis, and read payload strings
/// through the cursor so donor-local IDs never reach the consumer's table.
pub(crate) fn construction_establishes_text(
    token_stream: &AstCursor<'_>,
    string_table: &mut StringTable,
    style_directives: &StyleDirectiveRegistry,
) -> Result<bool, InfrastructureFailure> {
    let source = token_stream.source_tokens();
    let Some(opening) = token_stream.current() else {
        return Ok(false);
    };
    let closing = source.bracket_closer(opening.index());
    let mut index = token_stream.position() + 1;
    let mut depth = NestingDepth::default();
    let mut in_body = false;
    while let Some(token) = token_stream.token_ref_at(index) {
        if closing.is_some_and(|close| token.index() >= close) {
            break;
        }
        let tag = token.tag();
        if tag == TokenTag::EOF {
            break;
        }
        if tag == TokenTag::TEMPLATE_HEAD
            && let Some(close) = token_stream.bracket_closer_position(index)
        {
            index = close + 1;
            continue;
        }
        if !in_body {
            if depth.is_top_level() && tag == TokenTag::START_TEMPLATE_BODY {
                in_body = true;
                index += 1;
                continue;
            }
            if depth.is_top_level()
                && tag == TokenTag::STYLE_DIRECTIVE
                && let Some(name_id) = token_stream.token_string_id_at_in(index, string_table)?
                && style_directives
                    .find(string_table.resolve(name_id))
                    .is_some_and(directive_establishes_text)
            {
                return Ok(true);
            }
            depth.step_tag(tag);
            index += 1;
            continue;
        }
        match tag {
            TokenTag::TEMPLATE_CLOSE | TokenTag::CLOSE_CURLY => break,
            TokenTag::RAW_STRING_LITERAL | TokenTag::STRING_SLICE_LITERAL => {
                if let Some(text_id) = token_stream.token_string_id_at_in(index, string_table)? {
                    let text = string_table.resolve(text_id);
                    if !is_layout_text(text) {
                        return Ok(true);
                    }
                }
            }
            _ => {}
        }
        index += 1;
    }
    Ok(false)
}

pub(crate) fn is_layout_text(text: &str) -> bool {
    text.chars()
        .all(|character| matches!(character, ' ' | '\t' | '\n' | '\r'))
}

fn directive_establishes_text(spec: &StyleDirectiveSpec) -> bool {
    spec.head_compatibility
        .presence_tags
        .intersects(TemplateHeadTag::FORMATTER_DIRECTIVE)
        || matches!(
            spec.kind,
            StyleDirectiveKind::Handler(_) | StyleDirectiveKind::Core(CoreStyleDirectiveKind::Raw)
        )
}

fn is_string_cast_target(cast_target: CastTargetContext, environment: &TypeEnvironment) -> bool {
    let type_id = match cast_target {
        CastTargetContext::ExplicitBoundary { target_type_id, .. }
        | CastTargetContext::TargetNotBuiltin { target_type_id }
        | CastTargetContext::TargetIsGenericParameter { target_type_id } => target_type_id,
        CastTargetContext::None => return false,
    };
    unwrap_option_layers(type_id, environment) == environment.builtins().string
}

fn unwrap_option_layers(mut type_id: TypeId, environment: &TypeEnvironment) -> TypeId {
    while let Some(inner) = environment.option_inner_type(type_id) {
        type_id = inner;
    }
    type_id
}
