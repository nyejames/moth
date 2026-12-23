//! Source-prefix attachment syntax and operand folding.
//!
//! WHAT: captures the `$` directives and `must NAME` constraints of one prefix run and folds a
//!       required compile-time `String` operand through the ordinary expression/template parser.
//! WHY: header and statement attachment run at different parse stages but must share one operand
//!      contract, one depth rule and one constant-folding lane. Keeping both here prevents a
//!      second directive scanner or a documentation-specific formatter.

use crate::compiler_frontend::ast::AstDocFragment;
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::binding::resolve_const_expression_content;
use crate::compiler_frontend::ast::const_values::required_calls::{
    has_deferred_required_call, required_const_dependencies,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::directive_wait::{DirectiveFrame, DirectiveWait};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::eval_expression::complete_required_const_calls;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::expressions::parse_expression::create_expression_with_trailing_newline_policy;
use crate::compiler_frontend::ast::expressions::parse_expression_input::{
    ExpressionParseInput, ExpressionParseResources,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::constraints::invalid_constraint_use;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, InvalidConstraintUseReason, InvalidTemplateDirectiveReason,
};
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::execution_constraints::{
    AuthoredConstraint, ExecutionConstraint, RequiredConstraints,
};
use crate::compiler_frontend::paths::path_syntax::{PathSyntaxId, PathSyntaxTable};
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::style_directives::{
    SourceDirectiveKind, SourceModifierOperand, StatementRole, StatementSourceAttachment,
    StyleDirectiveKind, StyleDirectiveSpec,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringIdRemap, StringTable};
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TokenCursor, TokenIndex, TokenRange, TokenRef, TokenTag,
};
use crate::compiler_frontend::type_coercion::parse_context::{CastTargetContext, ExpectedType};
use crate::compiler_frontend::utilities::token_scan::{
    NestingDepth, innermost_unclosed_delimiter, unclosed_delimiter_eof_diagnostic,
};
use crate::compiler_frontend::value_mode::ValueMode;
use std::rc::Rc;
use std::sync::Arc;

/// Resolve the source-modifier contract declared by one directive spec.
///
/// WHAT: returns the directive kind and operand contract only when the spec is a source modifier
///       admitted at a source position.
/// WHY: header attachment and the structural-discovery operand scan read the same spec fact; a
///      template-only or wrong-context name keeps its existing later owner instead of gaining a
///      second header diagnostic.
pub(crate) fn source_modifier_contract(
    spec: &StyleDirectiveSpec,
) -> Option<(SourceDirectiveKind, SourceModifierOperand)> {
    match spec.kind {
        StyleDirectiveKind::SourceModifier { kind, operand } => Some((kind, operand)),
        _ => None,
    }
}

/// Whether one token is the operand token an optional public-route capture takes.
///
/// WHAT: an `$export` operand is the single `PATH` token immediately after its name.
/// WHY: structural discovery consumes exactly the row that operand grammar owns, so the capture
///      helper and the consumption scan share this adjacency rule instead of re-deriving it.
pub(crate) fn is_optional_public_route_operand(token: TokenRef<'_>) -> bool {
    token.tag() == TokenTag::PATH
}

/// One optional `$export` public route operand.
///
/// WHAT: the facade-relative public suffix path, its exact authored span and the authored path
///       row that produced it.
/// WHY: a route names a public namespace under the declaring facade, never a dependency or
///      source-file path. Retaining the path row lets preparation exclude the operand from
///      structural file references without rescanning the file's path table by span. This is the
///      authored boundary-local operand; the stable cross-module route value is
///      [`PublicExportRoute`](crate::compiler_frontend::semantic_identity::PublicExportRoute).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PublicExportRouteOperand {
    pub(crate) path: PathId,
    pub(crate) span: SourceSpan,
    pub(crate) path_syntax: PathSyntaxId,
}

/// Typed operand retained by one source directive annotation.
///
/// WHAT: no operand, one expression token range, a declaration label or a public route.
/// WHY: `$doc` and `$todo` fold an expression with the ordinary constant pipeline while `$export`
///      retains a path identity. One typed enum keeps every reader from reinterpreting an
///      optional range by directive name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SourceDirectiveOperand {
    None,
    Expression(TokenRange),
    PublicRoute(PublicExportRouteOperand),
    RegionLabel { name: StringId, span: SourceSpan },
}

impl SourceDirectiveOperand {
    /// The authored expression range retained for a folded operand.
    ///
    /// Routes are namespace identities rather than expressions, so they deliberately return
    /// `None` here and never enter expression, ordering or file-value lanes.
    pub(crate) fn expression_range(&self) -> Option<TokenRange> {
        match self {
            Self::Expression(range) => Some(*range),
            Self::None | Self::PublicRoute(_) | Self::RegionLabel { .. } => None,
        }
    }

    /// Move this operand's authored spans into a finalised source identity.
    pub(crate) fn rebind_source_identity(&mut self, file_id: SourceId) {
        match self {
            Self::Expression(range) => *range = range.rebind_source(file_id),
            Self::RegionLabel { span, .. } => *span = SourceSpan::new(file_id, span.local()),
            Self::None | Self::PublicRoute(_) => {}
        }
    }
}

/// Capture-local failure lane for source-directive operands.
///
/// WHAT: separates authored operand diagnostics from malformed retained path handles.
/// WHY: the header and statement attachment owners convert this lane into their own failure
///      types, so a stale path-table handle is never reported as a user syntax error.
#[derive(Debug)]
pub(crate) enum SourceOperandCaptureError {
    Diagnostic(DiagnosticDraft),
    Infrastructure(InfrastructureFailure),
}

impl From<DiagnosticDraft> for SourceOperandCaptureError {
    fn from(diagnostic: DiagnosticDraft) -> Self {
        Self::Diagnostic(diagnostic)
    }
}

impl From<InfrastructureFailure> for SourceOperandCaptureError {
    fn from(error: InfrastructureFailure) -> Self {
        Self::Infrastructure(error)
    }
}

impl From<SourceOperandCaptureError> for ExpressionParseError {
    fn from(error: SourceOperandCaptureError) -> Self {
        match error {
            SourceOperandCaptureError::Diagnostic(diagnostic) => Self::Diagnostic(diagnostic),
            SourceOperandCaptureError::Infrastructure(error) => Self::Infrastructure(error.into()),
        }
    }
}

/// What one prefix annotation is.
///
/// WHY: directives and constraints share a run and its attachment rules, but only a `$` name
///      comes from the directive registry and each kind reports misuse in its own family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrefixAnnotationKind {
    Directive(SourceDirectiveKind),
    Constraint(ExecutionConstraint),
}

/// One recognised prefix waiting for its target construct.
///
/// WHAT: the prefix kind, authored name and span, plus a directive's typed operand. A constraint
///       spans `must` through its name and has no operand.
/// WHY: attachment must validate each prefix independently after the whole contiguous run is
///      known. Retaining the expression range lets the AST stage fold documentation and `$todo`
///      operands with the same parser and constant store as every other expression, while an
///      export route retains its already-resolved path identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PrefixAnnotation {
    pub(crate) kind: PrefixAnnotationKind,
    pub(crate) name_id: StringId,
    pub(crate) span: SourceSpan,
    pub(crate) operand: SourceDirectiveOperand,
}

/// A source-ordered entry attachment. The range ends just before the target,
/// so a segmented entry cursor can skip the syntax without recapturing operands.
#[derive(Clone, Debug)]
pub struct PreparedEntryRun {
    pub(crate) range: TokenRange,
    pub(crate) annotations: Vec<PrefixAnnotation>,
}

impl PrefixAnnotation {
    pub(crate) fn is_directive(&self, kind: SourceDirectiveKind) -> bool {
        self.kind == PrefixAnnotationKind::Directive(kind)
    }

    /// Whether this prefix carries an operand the declaration owner must fold.
    pub(crate) fn folds_operand(&self) -> bool {
        self.is_directive(SourceDirectiveKind::Doc) || self.is_directive(SourceDirectiveKind::Todo)
    }

    /// The run ended before any target.
    pub(crate) fn dangling(&self) -> DiagnosticDraft {
        self.rejected(
            InvalidTemplateDirectiveReason::DanglingModifier,
            InvalidConstraintUseReason::Dangling,
        )
    }

    /// The following item cannot accept this prefix.
    pub(crate) fn wrong_target(&self) -> DiagnosticDraft {
        self.rejected(
            InvalidTemplateDirectiveReason::WrongTarget,
            InvalidConstraintUseReason::WrongTarget,
        )
    }

    /// The target runs only during compilation.
    pub(crate) fn compile_time_target(&self) -> DiagnosticDraft {
        self.rejected(
            InvalidTemplateDirectiveReason::CompileTimeFunctionTarget,
            InvalidConstraintUseReason::CompileTimeTarget,
        )
    }

    /// The same name appears again at `repeated_span` in one run.
    pub(crate) fn repeated(&self, repeated_span: SourceSpan) -> DiagnosticDraft {
        match self.kind {
            PrefixAnnotationKind::Directive(_) => templates::invalid_template_directive(
                Some(self.name_id),
                InvalidTemplateDirectiveReason::DuplicateModifier,
                Some(repeated_span),
            )
            .with_label(Some(self.span), Some(LabelDraftMessage::EarlierDirective)),
            PrefixAnnotationKind::Constraint(_) => invalid_constraint_use(
                InvalidConstraintUseReason::Duplicate,
                Some(self.name_id),
                Some(repeated_span),
            )
            .with_label(Some(self.span), Some(LabelDraftMessage::EarlierConstraint)),
        }
    }

    fn rejected(
        &self,
        directive_reason: InvalidTemplateDirectiveReason,
        constraint_reason: InvalidConstraintUseReason,
    ) -> DiagnosticDraft {
        match self.kind {
            PrefixAnnotationKind::Directive(_) => templates::invalid_template_directive(
                Some(self.name_id),
                directive_reason,
                Some(self.span),
            ),
            PrefixAnnotationKind::Constraint(_) => {
                invalid_constraint_use(constraint_reason, Some(self.name_id), Some(self.span))
            }
        }
    }

    pub(crate) fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        self.name_id = remap.get(self.name_id);
        if let SourceDirectiveOperand::RegionLabel { name, .. } = &mut self.operand {
            *name = remap.get(*name);
        }
    }

    pub(crate) fn rebind_source_identity(&mut self, file_id: SourceId) {
        self.span = SourceSpan::new(file_id, self.span.local());
        self.operand.rebind_source_identity(file_id);
    }
}

/// Capture one `must NAME` prefix that owns its physical line.
///
/// ENTRY INVARIANT: the cursor is positioned immediately after `must`. `name_id` is the current
///                  symbol in the string table's own domain, or `None` for any other token.
/// EXIT INVARIANT: the cursor is positioned immediately after the name.
///
/// WHY: header and statement attachment share the line rule here, so a comma, an operand, a
///      directive or a target on the same line is one mistake in both walks.
pub(crate) fn capture_constraint_prefix(
    cursor: &mut TokenCursor<'_>,
    must: TokenRef<'_>,
    name_id: Option<StringId>,
    string_table: &StringTable,
) -> Result<PrefixAnnotation, DiagnosticDraft> {
    let name = name_id.zip(cursor.current().map(TokenRef::source_span));
    let authored = AuthoredConstraint::classify(must.source_span(), name, string_table)?;
    cursor.advance();

    // A bounded parser view can hide a neighbour on the same line, so read the source owner.
    let tokens = cursor.source_tokens();
    let tag_at = |index: Option<usize>| {
        index
            .and_then(TokenIndex::try_from_index)
            .and_then(|index| tokens.token(index).ok())
            .map(TokenRef::tag)
    };
    let must_index = must.index().index();
    let owns_line = matches!(
        tag_at(must_index.checked_sub(1)),
        None | Some(TokenTag::MODULE_START | TokenTag::NEWLINE)
    ) && matches!(
        tag_at(must_index.checked_add(2)),
        None | Some(TokenTag::NEWLINE | TokenTag::EOF)
    );
    if !owns_line {
        return Err(authored.rejected(InvalidConstraintUseReason::NotOnOwnLine));
    }
    Ok(PrefixAnnotation {
        kind: PrefixAnnotationKind::Constraint(authored.constraint),
        name_id: authored.name_id,
        span: authored.span,
        operand: SourceDirectiveOperand::None,
    })
}

/// Whether a token at outer source depth ends a directive's operand.
///
/// WHY: `must` never continues an operand. Leaving it in place lets the run report a constraint
///      that shares a directive's line instead of an extra directive argument.
fn ends_directive_operand(tag: TokenTag) -> bool {
    matches!(
        tag,
        TokenTag::NEWLINE | TokenTag::STYLE_DIRECTIVE | TokenTag::MUST | TokenTag::EOF
    )
}

/// Captures one source directive's operand from the token after its name.
///
/// WHAT: at outer source depth, the next prefix, newline or EOF ends an expression
///       operand; a newline inside balanced syntax stays part of it. An optional public route is
///       exactly one `PATH` token resolved through the caller's file-owned path table. A real EOF
///       reached with a group still open reports the missing closer through the shared EOF
///       diagnostic, while a bounded statement view that ends mid-group leaves the report to its
///       caller's boundary diagnostic.
/// WHY: `$doc [$md: ...]` must not treat the nested `$md` as the next outer directive, and a
///       multi-line balanced operand must keep all of its tokens. The header stage resolves route
///       rows from its preparing table, while the AST stage resolves them through the immutable
///       table attached to the canonical source owner. The caller owns target-line validation
///       after the complete run is captured.
pub(crate) fn capture_source_directive_operand(
    cursor: &mut TokenCursor<'_>,
    operand_contract: SourceModifierOperand,
    name_id: StringId,
    directive_span: SourceSpan,
    path_syntax: &PathSyntaxTable,
    string_table: &mut StringTable,
) -> Result<SourceDirectiveOperand, SourceOperandCaptureError> {
    match operand_contract {
        SourceModifierOperand::None => {
            let current = cursor.current();
            let has_operand = current.is_some_and(|token| !ends_directive_operand(token.tag()));
            if has_operand {
                return Err(templates::invalid_template_directive(
                    Some(name_id),
                    InvalidTemplateDirectiveReason::UnexpectedArguments,
                    current.map(|token| token.source_span()),
                )
                .into());
            }
            Ok(SourceDirectiveOperand::None)
        }
        SourceModifierOperand::RequiredLabel => {
            let Some(token) = cursor
                .current()
                .filter(|token| !ends_directive_operand(token.tag()))
            else {
                return Err(templates::invalid_template_directive(
                    Some(name_id),
                    InvalidTemplateDirectiveReason::MissingArgument,
                    Some(directive_span),
                )
                .into());
            };
            let Some(name) = token
                .string_id()
                .filter(|_| token.tag() == TokenTag::SYMBOL)
            else {
                return Err(templates::invalid_template_directive(
                    Some(name_id),
                    InvalidTemplateDirectiveReason::InvalidArgument { detail: None },
                    Some(token.source_span()),
                )
                .into());
            };
            let span = token.source_span();
            cursor.advance();
            if let Some(extra) = cursor
                .current()
                .filter(|token| !ends_directive_operand(token.tag()))
            {
                return Err(templates::invalid_template_directive(
                    Some(name_id),
                    InvalidTemplateDirectiveReason::UnexpectedArguments,
                    Some(extra.source_span()),
                )
                .into());
            }
            Ok(SourceDirectiveOperand::RegionLabel { name, span })
        }
        SourceModifierOperand::OptionalPublicRoute => {
            let Some(first) = cursor.current() else {
                return Ok(SourceDirectiveOperand::None);
            };
            if ends_directive_operand(first.tag()) {
                return Ok(SourceDirectiveOperand::None);
            }
            if !is_optional_public_route_operand(first) {
                return Err(templates::invalid_template_directive(
                    Some(name_id),
                    InvalidTemplateDirectiveReason::InvalidExportRouteOperand,
                    Some(first.source_span()),
                )
                .into());
            }

            let Some(path_syntax_id) = first.path_syntax_id() else {
                crate::compiler_bug!(
                    CompilerStage::HeaderParsing,
                    "public export route path token had no path syntax handle",
                );
            };
            let path_row = path_syntax.try_path_for_token(path_syntax_id, first.source_span())?;
            let route = PublicExportRouteOperand {
                path: path_row.root,
                span: first.source_span(),
                path_syntax: path_syntax_id,
            };
            cursor.advance();

            // A route is exactly one path operand. Anything else on the same line is a second
            // operand or trailing syntax, reported at the first offending token.
            if let Some(trailing) = cursor.current()
                && !ends_directive_operand(trailing.tag())
            {
                return Err(templates::invalid_template_directive(
                    Some(name_id),
                    InvalidTemplateDirectiveReason::InvalidExportRouteOperand,
                    Some(trailing.source_span()),
                )
                .into());
            }
            Ok(SourceDirectiveOperand::PublicRoute(route))
        }
        SourceModifierOperand::RequiredSingleString => {
            let start = cursor.position();
            let first = cursor.current();
            if first.is_none_or(|token| ends_directive_operand(token.tag())) {
                return Err(templates::invalid_template_directive(
                    Some(name_id),
                    InvalidTemplateDirectiveReason::MissingArgument,
                    Some(directive_span),
                )
                .into());
            }
            if first.is_some_and(|token| token.shape().open_parenthesis_is_attached()) {
                return Err(templates::invalid_template_directive(
                    Some(name_id),
                    InvalidTemplateDirectiveReason::UnexpectedArguments,
                    first.map(|token| token.source_span()),
                )
                .into());
            }

            let mut depth = NestingDepth::default();
            while let Some(token) = cursor.current() {
                let tag = token.tag();
                // EOF is a stable token: `advance` never moves past it. An operand that is still
                // inside an open group when EOF arrives is unterminated, so stop here instead of
                // spinning on the same token.
                if tag == TokenTag::EOF {
                    break;
                }
                if depth.is_top_level() && ends_directive_operand(tag) {
                    break;
                }
                depth.step_tag(tag);
                cursor.advance();
            }

            // Only a real `EOF` token owns the end-of-file diagnostic. A bounded statement view
            // that exhausts first falls through, leaving its authored dangling-target report to
            // the statement run rather than claiming a spanless end of file.
            if !depth.is_top_level()
                && let Some(eof) = cursor.current()
                && eof.tag() == TokenTag::EOF
            {
                return Err(unclosed_delimiter_eof_diagnostic(
                    innermost_unclosed_delimiter(cursor.source_tokens(), start, cursor.position()),
                    Some(eof.source_span()),
                    None,
                    string_table,
                )
                .into());
            }

            let end = cursor.position();
            TokenRange::try_new_for(cursor.source_tokens(), start, end)
                .map(SourceDirectiveOperand::Expression)
                .map_err(|_| {
                    templates::invalid_template_directive(
                        Some(name_id),
                        InvalidTemplateDirectiveReason::InvalidArgument { detail: None },
                        Some(directive_span),
                    )
                    .into()
                })
        }
    }
}

/// Resources shared by every source-directive operand fold.
pub(crate) struct SourceOperandFoldResources<'a, 'env> {
    pub(crate) type_interner: &'a mut AstTypeInterner<'env>,
    pub(crate) expression_builder: &'a mut AstExpressionBuilder,
    pub(crate) const_values: &'a mut ConstValueStore,
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) path_fork: &'a mut PathInternerFork,
}

/// Folds one required compile-time `String` source-directive operand.
///
/// WHAT: parses the retained operand through the ordinary expression/template pipeline, requires a
///       compile-time value and returns its final text.
/// WHY: `$doc` and `$todo` share one value contract. A runtime interpolation or a non-`String`
///       expression must fail with the directive's authored span instead of silently producing
///       metadata or an empty string.
pub(crate) fn fold_source_directive_operand(
    annotation: &PrefixAnnotation,
    source: &Arc<SourceTokens>,
    origin_cursor: Option<&AstCursor<'_>>,
    context: &ScopeContext,
    resources: SourceOperandFoldResources<'_, '_>,
) -> Result<(StringId, SourceSpan), ExpressionParseError> {
    let Some(operand) = annotation.operand.expression_range() else {
        return Err(templates::invalid_template_directive(
            Some(annotation.name_id),
            InvalidTemplateDirectiveReason::MissingArgument,
            Some(annotation.span),
        )
        .into());
    };
    let operand_span = source
        .token(operand.start())
        .map(|token| token.source_span())
        .unwrap_or(annotation.span);

    // Statement directives are parsed from a cursor that may carry a frozen donor payload
    // origin. Keep that origin for the bounded operand parse so imported generic bodies resolve
    // donor string and path handles against their issuing tables, not the requester's.
    let mut cursor = match origin_cursor {
        Some(parent) => parent.nested_cursor(operand).map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("source directive operand did not form a bounded cursor: {error:?}"),
            )
        })?,
        None => AstCursor::from_source_tokens(source, operand)?,
    };
    // A statement annotation has its own required expression even inside an interpreted branch.
    let operand_context = if context.in_const_initializer_body() || context.is_const_body() {
        context.directive_operand_scope()
    } else {
        None
    };
    let context = operand_context.as_ref().unwrap_or(context);
    let resume = context
        .directive_frame_if(|frame| matches!(frame, DirectiveFrame::SourceDirectiveOperand(_)));
    let expression = if let Some(DirectiveFrame::SourceDirectiveOperand(expression)) = resume {
        complete_required_const_calls(
            context,
            expression,
            resources.type_interner.environment(),
            resources.expression_builder,
            resources.const_values,
            resources.string_table,
            resources.path_fork,
        )?
    } else {
        let mut expected_type = ExpectedType::Known(builtin_type_ids::STRING);
        let mut cast_target_context = CastTargetContext::None;
        let value_mode = ValueMode::ImmutableOwned;
        let mut input = ExpressionParseInput::ordinary(
            ExpressionParseResources {
                token_stream: &mut cursor,
                scope_context: context,
                type_interner: resources.type_interner,
                expression_builder: resources.expression_builder,
                const_values: resources.const_values,
                expected_type: &mut expected_type,
                cast_target_context: &mut cast_target_context,
                value_mode: &value_mode,
                string_table: resources.string_table,
                path_fork: resources.path_fork,
            },
            false,
        );
        input.stop_at_adjacent_operand = true;
        let expression = create_expression_with_trailing_newline_policy(input)?;

        // The captured range is exactly one operand expression. A parser stop before the range end
        // means a second adjacent expression was authored on the same directive line.
        if cursor.position() != cursor.length() {
            let trailing_span = cursor
                .current()
                .map(|token| token.source_span())
                .unwrap_or(operand_span);
            return Err(templates::invalid_template_directive(
                Some(annotation.name_id),
                InvalidTemplateDirectiveReason::UnexpectedArguments,
                Some(trailing_span),
            )
            .into());
        }

        if operand_context.is_some()
            && has_deferred_required_call(expression.id(), resources.expression_builder, context)?
        {
            if context.schedules_required_calls() {
                let callees = required_const_dependencies(
                    expression.id(),
                    resources.expression_builder,
                    context,
                    resources.path_fork,
                )?;
                return Err(DirectiveWait::for_operand(
                    callees,
                    DirectiveFrame::SourceDirectiveOperand(expression),
                ));
            }
            complete_required_const_calls(
                context,
                expression,
                resources.type_interner.environment(),
                resources.expression_builder,
                resources.const_values,
                resources.string_table,
                resources.path_fork,
            )?
        } else {
            expression
        }
    }
    .id();

    let view = resources.expression_builder.view(expression)?;
    let kind = view.const_value_kind_with_template_classifier(resources.const_values, &mut |template| {
        crate::compiler_frontend::ast::const_values::resolver::classify_template_from_effective_tir(
            template,
            &context.template_ir_store,
            resources.expression_builder,
            resources.const_values,
            Some(context.external_package_registry.as_ref()),
        )
    })?;
    if !kind.is_compile_time_value() {
        return Err(templates::invalid_template_directive(
            Some(annotation.name_id),
            InvalidTemplateDirectiveReason::InvalidArgument { detail: None },
            Some(operand_span),
        )
        .into());
    }

    let value = resolve_const_expression_content(
        expression,
        resources.expression_builder,
        resources.const_values,
        resources.type_interner.environment(),
        context,
        resources.string_table,
    )?;
    let text = source_directive_text(
        value,
        resources.const_values,
        resources.string_table,
        annotation.name_id,
        operand_span,
    )?;
    Ok((text, operand_span))
}

/// Extracts final text from a folded source-directive value.
///
/// WHAT: unwraps coercions, accepts a literal `String` or a fully folded template, and flattens
///       authored site-root spelling while rejecting structural resource text.
/// WHY: the operand is compile-time metadata, not builder output, so every accepted value must
///       already be final text.
fn source_directive_text(
    mut value: ConstValueId,
    const_values: &ConstValueStore,
    string_table: &mut StringTable,
    name_id: StringId,
    span: SourceSpan,
) -> Result<StringId, ExpressionParseError> {
    loop {
        match const_values.payload(value) {
            Some(ConstValuePayload::Coerced(inner)) => value = *inner,
            Some(ConstValuePayload::String(text)) => {
                return flatten_source_string(text, string_table, span);
            }
            Some(ConstValuePayload::Template {
                folded: Some(text), ..
            }) => return flatten_source_string(text, string_table, span),
            Some(ConstValuePayload::Template { folded: None, .. }) | Some(_) | None => {
                return Err(templates::invalid_template_directive(
                    Some(name_id),
                    InvalidTemplateDirectiveReason::InvalidArgument { detail: None },
                    Some(span),
                )
                .into());
            }
        }
    }
}

/// A producing inline `if` has no statement body to receive the label. Use the
/// ordinary control boundary so nested braces cannot masquerade as its body.
fn is_region_statement_target(cursor: &AstCursor<'_>) -> Result<bool, ExpressionParseError> {
    use crate::compiler_frontend::ast::statements::if_headers::{
        classify_braced_if, decision_header_boundary,
    };
    use crate::compiler_frontend::utilities::token_scan::scan_control_header_boundary;
    let tag = cursor.current_tag();
    if !matches!(tag, TokenTag::IF | TokenTag::LOOP) {
        return Ok(tag == TokenTag::OPEN_CURLY);
    }
    let header = cursor.subcursor_window(cursor.position() + 1, cursor.length())?;
    let stops = &[
        TokenTag::OPEN_CURLY,
        TokenTag::THEN,
        TokenTag::CATCH,
        TokenTag::NEWLINE,
        TokenTag::COLON,
        TokenTag::EOF,
    ];
    if tag == TokenTag::LOOP {
        return Ok(matches!(
            scan_control_header_boundary(&header, stops)?,
            Some((_, TokenTag::OPEN_CURLY))
        ));
    }
    let Some((opening, TokenTag::OPEN_CURLY)) = decision_header_boundary(&header, stops)? else {
        return Ok(false);
    };
    classify_braced_if(&header, opening)?;
    Ok(true)
}

/// Parses one contiguous prefix run at an executable statement boundary.
///
/// WHAT: consumes every directive and constraint in the run, requires the target construct to
///       start on a later line, validates `$doc`'s declaration target, folds `$doc`/`$todo`
///       operands and returns the statement's role, fast mode and required constraints. Entry
///       runs already carry captured operands.
/// WHY: attachment leaves the cursor on the target. The caller consumes runtime output
///      immediately and re-enters ordinary dispatch for other executable statements.
pub(crate) fn parse_statement_source_directive_run(
    cursor: &mut AstCursor<'_>,
    context: &mut ScopeContext,
    resources: SourceOperandFoldResources<'_, '_>,
) -> Result<StatementSourceAttachment, ExpressionParseError> {
    let SourceOperandFoldResources {
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = resources;
    let source = cursor.canonical_owner().cloned().ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "source directive operand has no canonical source owner",
        )
    })?;
    let mut run = if let Some(DirectiveFrame::SourceDirectiveRun(saved)) =
        context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::SourceDirectiveRun(_)))
    {
        cursor.set_position(saved.target_position)?;
        *saved
    } else {
        let (annotations, saw_line_break) = match cursor.take_entry_annotations()? {
            // Preparation already required a following-line target.
            Some(annotations) => (annotations, true),
            None => capture_statement_source_directives(cursor, context, &source, string_table)?,
        };
        if matches!(
            cursor.current_tag(),
            TokenTag::EOF
                | TokenTag::END
                | TokenTag::ELSE
                | TokenTag::CLOSE_CURLY
                | TokenTag::CLOSE_PARENTHESIS
                | TokenTag::TEMPLATE_CLOSE
        ) || (matches!(
            cursor.current_tag(),
            TokenTag::CATCH | TokenTag::CASE | TokenTag::WHEN
        ) && !annotations
            .iter()
            .any(|annotation| annotation.is_directive(SourceDirectiveKind::Region)))
        {
            return Err(dangling_statement_run(&annotations));
        }
        if !saw_line_break {
            let annotation = annotations
                .first()
                .expect("a parsed source-directive run is never empty");
            return Err(annotation.wrong_target().into());
        }
        let declaration_target =
            statement_declaration_target(cursor, context, string_table, path_fork)?;
        SourceDirectiveRunFrame {
            target_position: cursor.position(),
            role: StatementRole::Ordinary,
            declaration_target,
            compile_time_declaration_target: statement_target_is_compile_time_declaration(cursor),
            pending: None,
            annotations: annotations.into_iter(),
            fast_math: false,
            required: RequiredConstraints::default(),
        }
    };
    let doc_sink = context
        .publish_source_docs
        .then(|| Rc::clone(&context.source_docs));
    while let Some(annotation) = run.pending.take().or_else(|| run.annotations.next()) {
        let directive = match annotation.kind {
            PrefixAnnotationKind::Constraint(constraint) => {
                reject_compile_time_statement(&annotation, context, &run)?;
                if constraint == ExecutionConstraint::NotSuspend {
                    return Err(invalid_constraint_use(
                        InvalidConstraintUseReason::SuspensionOnStatement,
                        Some(annotation.name_id),
                        Some(annotation.span),
                    )
                    .into());
                }
                if run.required.require(constraint, annotation.span).is_err() {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "a captured prefix run repeats one constraint",
                    )
                    .into());
                }
                continue;
            }
            PrefixAnnotationKind::Directive(directive) => directive,
        };
        match directive {
            SourceDirectiveKind::Doc | SourceDirectiveKind::Todo => {
                let doc_target = if directive == SourceDirectiveKind::Doc {
                    Some(
                        run.declaration_target
                            .ok_or_else(|| annotation.wrong_target())?,
                    )
                } else {
                    None
                };
                let folded = fold_source_directive_operand(
                    &annotation,
                    &source,
                    Some(cursor),
                    context,
                    SourceOperandFoldResources {
                        type_interner: &mut *type_interner,
                        expression_builder: &mut *expression_builder,
                        const_values: &mut *const_values,
                        string_table: &mut *string_table,
                        path_fork: &mut *path_fork,
                    },
                );
                let (value, span) = match folded {
                    Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                        run.pending = Some(annotation);
                        wait.retain_source_run(run);
                        return Err(ExpressionParseError::DirectiveOperand(wait));
                    }
                    result => result?,
                };
                if let (Some(doc_sink), Some(target)) = (&doc_sink, doc_target) {
                    doc_sink.borrow_mut().push(AstDocFragment {
                        target,
                        value,
                        span: Some(span),
                    });
                }
            }
            SourceDirectiveKind::FastMath => {
                reject_compile_time_statement(&annotation, context, &run)?;
                run.fast_math = true;
            }
            SourceDirectiveKind::Region => {
                let SourceDirectiveOperand::RegionLabel { name, span } = annotation.operand else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "region annotation lost its required label",
                    )
                    .into());
                };
                use crate::compiler_frontend::symbols::identifier_policy::{
                    IdentifierNamingKind, ensure_bindable_name, validate_identifier_naming,
                };
                ensure_bindable_name(name, Some(span), string_table)?;
                validate_identifier_naming(
                    name,
                    Some(span),
                    IdentifierNamingKind::ValueLike,
                    string_table,
                )?;
                if context.is_const_body()
                    || context.kind.is_constant_context()
                    || context.in_const_initializer_body()
                    || context.is_local_const_initializer()
                    || !is_region_statement_target(cursor)?
                {
                    return Err(annotation.wrong_target().into());
                }
                run.role = StatementRole::Region { name, span };
            }
            SourceDirectiveKind::Runtime
                if context.kind == crate::compiler_frontend::ast::ContextKind::Module
                    && cursor.current_tag() == TokenTag::TEMPLATE_HEAD =>
            {
                run.role = StatementRole::RuntimeFragment;
            }
            SourceDirectiveKind::Config
            | SourceDirectiveKind::Export
            | SourceDirectiveKind::Runtime => {
                return Err(annotation.wrong_target().into());
            }
        }
    }

    Ok(StatementSourceAttachment {
        role: run.role,
        fast_math: run.fast_math,
        required: run.required,
        target_span: cursor.current_span(),
    })
}

/// Fast mode and constraints describe runtime behaviour, so neither applies to a statement or
/// binding that runs only during compilation.
fn reject_compile_time_statement(
    annotation: &PrefixAnnotation,
    context: &ScopeContext,
    run: &SourceDirectiveRunFrame,
) -> Result<(), DiagnosticDraft> {
    if context.is_const_body() {
        return Err(annotation.compile_time_target());
    }
    if run.compile_time_declaration_target {
        return Err(annotation.wrong_target());
    }
    Ok(())
}

/// Resume an annotation run at its mandatory operand without refolding preceding annotations.
pub(crate) struct SourceDirectiveRunFrame {
    role: StatementRole,
    target_position: usize,
    declaration_target: Option<PathId>,
    compile_time_declaration_target: bool,
    pending: Option<PrefixAnnotation>,
    annotations: std::vec::IntoIter<PrefixAnnotation>,
    fast_math: bool,
    required: RequiredConstraints,
}

fn capture_statement_source_directives(
    cursor: &mut AstCursor<'_>,
    context: &ScopeContext,
    source: &SourceTokens,
    string_table: &mut StringTable,
) -> Result<(Vec<PrefixAnnotation>, bool), ExpressionParseError> {
    let mut annotations: Vec<PrefixAnnotation> = Vec::new();

    loop {
        let annotation = if cursor.current_tag() == TokenTag::MUST {
            let annotation = capture_statement_constraint(cursor, string_table)?;
            if let Some(earlier) = annotations
                .iter()
                .find(|earlier| earlier.name_id == annotation.name_id)
            {
                return Err(earlier.repeated(annotation.span).into());
            }
            annotation
        } else {
            capture_statement_directive(cursor, context, source, &annotations, string_table)?
        };
        annotations.push(annotation);

        // Directives may share a line, and a line break also continues the run when the next
        // token is another prefix. The target must start on a later line.
        let mut saw_line_break = false;
        while cursor.current_tag() == TokenTag::NEWLINE {
            if cursor
                .current()
                .is_some_and(|token| token.shape().newline_has_blank_line())
            {
                return Err(dangling_statement_run(&annotations));
            }
            saw_line_break = true;
            cursor.advance();
        }
        if cursor.current_tag() == TokenTag::MUST {
            continue;
        }
        if cursor.current_tag() == TokenTag::STYLE_DIRECTIVE {
            if !saw_line_break
                && cursor
                    .current()
                    .is_some_and(|token| token.shape().style_directive_is_attached())
            {
                let Some(incoming_name_id) = cursor.current_string_id_in(string_table)? else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "adjacent statement directive token had no string payload",
                    )
                    .into());
                };
                return Err(missing_source_directive_separator(
                    incoming_name_id,
                    cursor.current_span(),
                ));
            }
            continue;
        }
        return Ok((annotations, saw_line_break));
    }
}

/// Capture one `must NAME` line from the statement cursor's own string domain.
fn capture_statement_constraint(
    cursor: &mut AstCursor<'_>,
    string_table: &mut StringTable,
) -> Result<PrefixAnnotation, ExpressionParseError> {
    let Some(must) = cursor.current() else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "statement constraint has no `must` token",
        )
        .into());
    };
    cursor.advance();
    let name_id = if cursor.current_tag() == TokenTag::SYMBOL {
        cursor.current_string_id_in(string_table)?
    } else {
        None
    };
    Ok(capture_constraint_prefix(
        cursor.token_cursor_mut(),
        must,
        name_id,
        string_table,
    )?)
}

/// Capture one `$` directive and its operand after rejecting a name `annotations` already holds.
fn capture_statement_directive(
    cursor: &mut AstCursor<'_>,
    context: &ScopeContext,
    source: &SourceTokens,
    annotations: &[PrefixAnnotation],
    string_table: &mut StringTable,
) -> Result<PrefixAnnotation, ExpressionParseError> {
    let Some(name_id) = cursor.current_string_id_in(string_table)? else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "statement directive token had no string payload",
        )
        .into());
    };
    let directive_span = cursor.current_span();
    let directive_name = string_table.resolve(name_id);
    let Some(spec) = context.style_directives.find(directive_name) else {
        return Err(templates::invalid_template_directive(
            Some(name_id),
            InvalidTemplateDirectiveReason::UnknownDirective,
            Some(directive_span),
        )
        .into());
    };
    let Some((kind, operand_contract)) = source_modifier_contract(spec) else {
        return Err(templates::invalid_template_directive(
            Some(name_id),
            InvalidTemplateDirectiveReason::WrongContext,
            Some(directive_span),
        )
        .into());
    };

    if let Some(earlier) = annotations
        .iter()
        .find(|earlier| earlier.name_id == name_id)
    {
        return Err(earlier.repeated(directive_span).into());
    }

    // The capture helper reads from the token after the directive name.
    cursor.advance();
    let operand_start = cursor.position();
    let path_syntax = source.path_syntax_table()?;
    let mut operand = capture_source_directive_operand(
        cursor.token_cursor_mut(),
        operand_contract,
        name_id,
        directive_span,
        path_syntax,
        &mut *string_table,
    )?;
    if let SourceDirectiveOperand::RegionLabel { name, .. } = &mut operand
        && cursor.payload_strings().is_some()
    {
        *name = cursor
            .token_string_id_at_in(operand_start, string_table)?
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "frozen region label has no symbol",
                )
            })?;
    }
    Ok(PrefixAnnotation {
        kind: PrefixAnnotationKind::Directive(kind),
        name_id,
        span: directive_span,
        operand,
    })
}

fn missing_source_directive_separator(name_id: StringId, span: SourceSpan) -> ExpressionParseError {
    templates::invalid_template_directive(
        Some(name_id),
        InvalidTemplateDirectiveReason::MissingSeparator,
        Some(span),
    )
    .into()
}

/// The first prefix decides which family reports a run without a target.
fn dangling_statement_run(annotations: &[PrefixAnnotation]) -> ExpressionParseError {
    annotations
        .first()
        .expect("a parsed source-directive run is never empty")
        .dangling()
        .into()
}

/// Returns the local declaration path when the next statement starts a new declaration.
///
/// WHAT: checks only the syntactic declaration shape and existing-name facts the declaration
///       parser already uses.
/// WHY: `$doc` must reject an assignment or call target before parsing it as a declaration. The
///      declaration parser remains the sole semantic owner of the resulting binding.
fn statement_declaration_target(
    cursor: &AstCursor<'_>,
    context: &ScopeContext,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<Option<PathId>, ExpressionParseError> {
    let (symbol_offset, symbol_token) = match cursor.current_tag() {
        TokenTag::SYMBOL => (0usize, cursor.current()),
        TokenTag::MUTABLE if cursor.peek_next_tag() == Some(TokenTag::SYMBOL) => {
            (1usize, cursor.token_ref_at_offset(1))
        }
        _ => return Ok(None),
    };
    if symbol_token.is_none() {
        return Ok(None);
    }
    let symbol_index = cursor.position().saturating_add(symbol_offset);
    let symbol_id = cursor
        .token_string_id_at_in(symbol_index, string_table)?
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "local declaration target symbol had no string payload",
            )
        })?;
    let follower_offset = symbol_offset + 1;
    let Some(follower) = cursor.token_ref_at_offset(follower_offset) else {
        return Ok(None);
    };
    let follower_tag = follower.tag();
    let declaration_shape = follower_tag.is_assignment_operator()
        || matches!(
            follower_tag,
            TokenTag::TYPE_PARAMETER_BRACKET | TokenTag::TYPE | TokenTag::HASH | TokenTag::SYMBOL
        );
    if !declaration_shape
        || matches!(follower_tag, TokenTag::OPEN_PARENTHESIS | TokenTag::DOT)
        || context.get_reference(&symbol_id).is_some()
        || context
            .lookup_visible_external_function(symbol_id)
            .is_some()
        || context
            .lookup_visible_receiver_method_by_name(symbol_id)
            .is_some()
    {
        return Ok(None);
    }
    Ok(path_fork.try_intern_child(context.scope, symbol_id))
}

/// Whether the next statement starts a compile-time-only binding or constant template.
///
/// WHAT: reads only the declaration marker after the binding name: the `#` compile-time constant
///       marker (`name #= ...`, `name #Type = ...`) and the `::` constant-template shape.
/// WHY: fast mode and execution constraints describe runtime behaviour, so a compile-time
///      declaration is not a valid target even though `$doc` may still document it.
fn statement_target_is_compile_time_declaration(cursor: &AstCursor<'_>) -> bool {
    let symbol_offset = match cursor.current_tag() {
        TokenTag::SYMBOL => 0usize,
        TokenTag::MUTABLE if cursor.peek_next_tag() == Some(TokenTag::SYMBOL) => 1usize,
        _ => return false,
    };
    cursor
        .token_ref_at_offset(symbol_offset + 1)
        .is_some_and(|follower| matches!(follower.tag(), TokenTag::HASH | TokenTag::DOUBLE_COLON))
}

/// Flatten an already-folded source-directive operand into final text.
///
/// WHAT: returns a plain value's existing `StringId` or joins structural pieces in authored order,
///       spelling the site root and rejecting resource pieces that need builder URL context.
/// WHY: the const-value store is read-only here and the string table is independently mutable, so
///      borrowing the payload avoids copying every text run before flattening.
fn flatten_source_string(
    text: &ConstStringValue,
    string_table: &mut StringTable,
    span: SourceSpan,
) -> Result<StringId, ExpressionParseError> {
    match text {
        ConstStringValue::Text(value) => Ok(*value),
        ConstStringValue::Pieces(pieces) => {
            let mut output = String::new();
            for piece in pieces {
                match piece {
                    ConstStringPiece::Text(value) => output.push_str(string_table.resolve(*value)),
                    ConstStringPiece::SiteRoot => output.push_str("@/"),
                    ConstStringPiece::Resource(_) => {
                        let operation = string_table.intern("source directive");
                        return Err(
                            crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow::compile_time_evaluation_error(
                                CompileTimeEvaluationErrorReason::StructuralStringRequiresFinalText,
                                Some(operation),
                                Some(span),
                            )
                            .into(),
                        );
                    }
                }
            }
            Ok(string_table.get_or_intern(output))
        }
    }
}
