//! Postfix/member chain parsing implementation.
//!
//! WHAT: drives chained postfix parsing and dispatches each member step to focused handlers.
//! WHY: field access, receiver methods, and compiler-owned builtin members evolve independently,
//! so the chain driver should stay thin while policy lives in dedicated modules.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::{AstNode, Declaration, NodeKind};
use crate::compiler_frontend::ast::const_values::store::{
    ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::eval_expression::complete_required_const_calls;
use crate::compiler_frontend::ast::expressions::expression_rpn::ExpressionRpnItem;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::parse_expression::{
    complete_pending_expression, validate_completed_typed_errors,
};
use crate::compiler_frontend::ast::place_access::{
    ReceiverSourceState, classify_expression_source_state,
};
use crate::compiler_frontend::ast::statements::fallible_handling::resume_catch_expression;
use crate::compiler_frontend::ast::templates::tir::public_const_rebuild::rebuild_const_template_reference;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    InvalidAssignmentTargetReason, InvalidFieldAccessReason, InvalidReceiverCallReason,
    InvalidTemplateStructureReason, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::value_mode::ValueMode;

use super::collection_builtin::parse_collection_builtin_member_typed;
use super::field_member::{parse_field_member_access_typed, parse_member_name_typed};
use super::map_builtin::parse_map_builtin_member_typed;
use super::receiver_calls::{
    ParsedReceiverMethodCall, parse_receiver_method_call_typed, replays_bound_method,
};
use super::{
    MemberStepContext, ParsedBuiltinMemberCall, PostfixChainAccess, ReceiverAccessMode,
    private_field_error, resume_retained_operand_member_access,
};

/// One parsed postfix/member chain in an operand or place position.
///
/// WHAT: either the completed value, or the single pending receiver call the chain ended in.
/// WHY: a receiver call whose numeric-dependent argument was retained has no value or type yet, so
///      the chain hands its authored operand position the construction-only item instead of a
///      fabricated value; the enclosing expression boundary then decides whether its own fragment
///      completes at the site or defers to the body root with the item in place.
pub(crate) enum ParsedPostfixExpression {
    Value(OwnedExpr),
    /// A terminal receiver method whose contract is `-> !`; valid only as a statement.
    Terminating(Box<crate::compiler_frontend::ast::statements::never_call::NeverCall>),
    RetainedOperand(ExpressionRpnItem),
}

/// Internal chain result before a position converts it into an expression payload.
enum ParsedPostfixChain {
    Node(AstNode),
    Terminating(Box<crate::compiler_frontend::ast::statements::never_call::NeverCall>),
    RetainedOperand(ExpressionRpnItem),
}

/// Read-only previous-token span through the AST cursor.
///
/// WHAT: reports the span of the token immediately before the stream position.
/// WHY: missing-member and receiver base-span diagnostics need the owning dot or
/// base token without retaining a borrowed view.
pub(super) fn previous_token_span(token_stream: &AstCursor<'_>) -> Option<SourceSpan> {
    token_stream.previous_span().or_else(|| {
        token_stream.position().checked_sub(1).and_then(|previous| {
            token_stream
                .token_ref_at(previous)
                .map(|token| token.source_span())
        })
    })
}

fn next_token_tag(token_stream: &AstCursor<'_>) -> Option<TokenTag> {
    token_stream.token_ref_at_offset(1).map(|token| token.tag())
}

fn payload_member(
    receiver_type_id: TypeId,
    member_name: StringId,
    context: &ScopeContext,
    environment: &TypeEnvironment,
    path_fork: &PathInternerFork,
) -> Option<(PathId, Option<SourceSpan>)> {
    if environment.custom_members_published(receiver_type_id) {
        environment
            .variants_for(receiver_type_id)
            .and_then(|variants| {
                variants
                    .iter()
                    .flat_map(|variant| variant.payload.iter())
                    .find(|field| path_fork.component(field.name) == Some(member_name))
                    .map(|field| (field.name, field.span))
            })
    } else {
        environment
            .nominal_path(receiver_type_id)
            .and_then(|path| context.choice_variant_shells_by_path.as_ref()?.get(path))
            .and_then(|variants| {
                variants
                    .iter()
                    .flat_map(|variant| variant.fields())
                    .find(|field| path_fork.component(field.id) == Some(member_name))
                    .map(|field| (field.id, field.binding_span))
            })
    }
}

/// Report a rejected member consistently for immediate and retained chains.
pub(super) fn unknown_member_diagnostic(
    receiver_type_id: TypeId,
    member_name: StringId,
    member_span: Option<SourceSpan>,
    next_token: Option<TokenTag>,
    context: &ScopeContext,
    type_interner: &AstTypeInterner<'_>,
    path_fork: &PathInternerFork,
) -> ExpressionParseError {
    let environment = type_interner.environment();
    let payload = payload_member(
        receiver_type_id,
        member_name,
        context,
        environment,
        path_fork,
    );
    // Only suggest capturing a payload when the author can actually do so.
    if let Some((field, declaration)) = payload
        && !context.can_access_field(environment, field)
    {
        return private_field_error(
            environment,
            field,
            declaration,
            member_span,
            InvalidFieldAccessReason::PrivateField,
        )
        .into();
    }
    if let Some(&receiver) = environment.nominal_path(receiver_type_id)
        && let Some((span, owner)) = context.unselected_method_site(receiver, member_name)
    {
        let diagnostic = calls_data::invalid_field_access(
            InvalidFieldAccessReason::UnselectedMethod,
            Some(member_name),
            None,
            Vec::new(),
            member_span,
        )
        .with_label(Some(span), None);
        return match owner {
            Some(owner) => diagnostic.with_label_frozen_identity_handle(0, owner),
            None => diagnostic,
        }
        .into();
    }
    let reason = if payload.is_some() && next_token != Some(TokenTag::OPEN_PARENTHESIS) {
        if next_token.is_some_and(TokenTag::is_assignment_operator) {
            InvalidFieldAccessReason::ChoicePayloadMutation
        } else {
            InvalidFieldAccessReason::ChoicePayloadProjection
        }
    } else if type_id_is_external(receiver_type_id, type_interner) {
        InvalidFieldAccessReason::UnknownExternalMember
    } else {
        InvalidFieldAccessReason::UnknownMember
    };
    let known_fields = environment
        .fields_for(receiver_type_id)
        .unwrap_or_default()
        .iter()
        .filter(|field| context.can_access_field(environment, field.name))
        .filter_map(|field| path_fork.component(field.name))
        .collect();
    calls_data::invalid_field_access(
        reason,
        Some(member_name),
        Some(receiver_type_id),
        known_fields,
        member_span,
    )
    .into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StoredTemplateRole {
    Ordinary,
    ProjectionBase,
    TemplateHead,
    BodyInterpolation,
    ConstantComposition,
    AnnotatedConstantInitializer,
    Spread,
}

/// A structural consumption site and the transparent groups between it and its operand.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct StoredTemplateUse {
    role: StoredTemplateRole,
    groups: usize,
}

impl StoredTemplateUse {
    pub(crate) const ORDINARY: Self = Self::new(StoredTemplateRole::Ordinary);
    pub(crate) const PROJECTION_BASE: Self = Self::new(StoredTemplateRole::ProjectionBase);
    pub(crate) const TEMPLATE_HEAD: Self = Self::new(StoredTemplateRole::TemplateHead);
    pub(crate) const BODY_INTERPOLATION: Self = Self::new(StoredTemplateRole::BodyInterpolation);
    pub(crate) const CONSTANT_COMPOSITION: Self =
        Self::new(StoredTemplateRole::ConstantComposition);
    pub(crate) const ANNOTATED_CONSTANT_INITIALIZER: Self =
        Self::new(StoredTemplateRole::AnnotatedConstantInitializer);
    pub(crate) const SPREAD: Self = Self::new(StoredTemplateRole::Spread);

    const fn new(role: StoredTemplateRole) -> Self {
        Self { role, groups: 0 }
    }

    pub(crate) fn inside_group(self) -> Self {
        Self {
            groups: self.groups + 1,
            ..self
        }
    }

    /// A complete head item can end at the first non-newline token after the read.
    ///
    /// Ordinary expression completion consumes trailing newlines at the same boundary. Looking
    /// through them here still requires a head separator, so a continued operator or postfix
    /// cannot turn its left operand into an insert contribution.
    pub(crate) fn head_item_terminator(
        token_stream: &AstCursor<'_>,
        position: usize,
    ) -> Option<TokenTag> {
        Self::head_terminator_from(token_stream, position + 1)
    }

    fn head_terminator_from(token_stream: &AstCursor<'_>, position: usize) -> Option<TokenTag> {
        let tag = token_stream
            .token_ref_at(token_stream.after_newlines(position))?
            .tag();
        matches!(
            tag,
            TokenTag::TEMPLATE_CLOSE | TokenTag::START_TEMPLATE_BODY | TokenTag::COMMA
        )
        .then_some(tag)
    }

    pub(crate) fn at_reference(token_stream: &AstCursor<'_>, use_site: Self) -> Self {
        use_site.at_operand_boundary(token_stream, token_stream.position() + 1)
    }

    pub(crate) fn at_completed_operand(self, token_stream: &AstCursor<'_>) -> Self {
        self.at_operand_boundary(token_stream, token_stream.position())
    }

    /// Annotation evidence belongs only to a freshly parsed whole operand.
    /// Reference and field lookup normalise this role to ordinary constant composition.
    pub(crate) fn is_annotated_initializer_operand(
        self,
        token_stream: &AstCursor<'_>,
        end: usize,
    ) -> bool {
        self.role == StoredTemplateRole::AnnotatedConstantInitializer
            && self.at_operand_boundary(token_stream, end) == Self::CONSTANT_COMPOSITION
    }

    pub(crate) fn at_operand_boundary(self, token_stream: &AstCursor<'_>, position: usize) -> Self {
        let (boundary, complete) = token_stream.after_transparent_groups(position, self.groups);
        let tag_at = |position| token_stream.token_ref_at(position).map(|token| token.tag());
        let next = tag_at(boundary);
        if next == Some(TokenTag::DOT) {
            return Self::PROJECTION_BASE;
        }
        if !complete {
            return Self::ORDINARY;
        }
        match self.role {
            StoredTemplateRole::TemplateHead | StoredTemplateRole::Spread
                if Self::head_terminator_from(token_stream, boundary).is_some() =>
            {
                Self::new(self.role)
            }
            StoredTemplateRole::BodyInterpolation
                if tag_at(token_stream.after_newlines(boundary))
                    == Some(TokenTag::TEMPLATE_CLOSE) =>
            {
                Self::BODY_INTERPOLATION
            }
            StoredTemplateRole::ConstantComposition
            | StoredTemplateRole::AnnotatedConstantInitializer
                if match next {
                    None | Some(TokenTag::EOF | TokenTag::COMMA | TokenTag::CLOSE_PARENTHESIS) => {
                        true
                    }
                    Some(TokenTag::NEWLINE) => !tag_at(token_stream.after_newlines(boundary))
                        .is_some_and(TokenTag::continues_expression),
                    _ => false,
                } =>
            {
                Self::CONSTANT_COMPOSITION
            }
            _ => Self::ORDINARY,
        }
    }

    pub(crate) fn validate(
        self,
        reason: Option<InvalidTemplateStructureReason>,
        span: Option<SourceSpan>,
        classify_direct: impl FnOnce() -> Result<
            Option<InvalidTemplateStructureReason>,
            ExpressionParseError,
        >,
    ) -> Result<(), ExpressionParseError> {
        if let Some(reason) = reason {
            let reason = match (self, reason) {
                (Self::SPREAD, InvalidTemplateStructureReason::OpenHeadWrapperNotApplied) => {
                    InvalidTemplateStructureReason::SpreadRequiresCompletedValue
                }
                (Self::ORDINARY | Self::PROJECTION_BASE | Self::SPREAD, reason) => reason,
                (
                    Self::BODY_INTERPOLATION,
                    InvalidTemplateStructureReason::HelperOutsideWrapperSlot,
                ) if classify_direct()? == Some(reason) => {
                    return Ok(());
                }
                (Self::BODY_INTERPOLATION, reason) => reason,
                _ => return Ok(()),
            };
            return Err(templates::invalid_template_structure(reason, span).into());
        }
        Ok(())
    }

    pub(crate) fn validate_expression(
        self,
        expression: ExprId,
        context: &ScopeContext,
        expression_builder: &AstExpressionBuilder,
        const_values: &ConstValueStore,
        span: Option<SourceSpan>,
    ) -> Result<(), ExpressionParseError> {
        if matches!(
            self,
            Self::ORDINARY | Self::SPREAD | Self::BODY_INTERPOLATION | Self::PROJECTION_BASE
        ) {
            let reason = expression_template_escape(
                expression,
                context,
                expression_builder,
                const_values,
                self != Self::PROJECTION_BASE,
            )?;
            let span = if reason == Some(InvalidTemplateStructureReason::HelperOutsideWrapperSlot)
                && let ExpressionOperationView::Template(template) =
                    expression_builder.view(expression)?.operation()
            {
                template
                    .slot_insert_diagnostic_span(&context.template_ir_store.borrow())
                    .or(span)
            } else {
                span
            };
            self.validate(reason, span, || {
                expression_template_escape(
                    expression,
                    context,
                    expression_builder,
                    const_values,
                    false,
                )
            })?;
        }
        Ok(())
    }

    pub(super) fn reports_record_escape(self) -> bool {
        matches!(self, Self::ORDINARY | Self::BODY_INTERPOLATION)
    }
}

/// Classify the effective expression, not the spelling of its reference or its output type.
pub(super) fn expression_template_escape(
    expression: ExprId,
    context: &ScopeContext,
    expression_builder: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    include_record_members: bool,
) -> Result<Option<InvalidTemplateStructureReason>, ExpressionParseError> {
    match expression_builder.view(expression)?.operation() {
        ExpressionOperationView::Constant(id) => {
            Ok(const_values.stored_template_escape(id, include_record_members))
        }
        ExpressionOperationView::Coerce { value, .. } => expression_template_escape(
            value.id(),
            context,
            expression_builder,
            const_values,
            include_record_members,
        ),
        ExpressionOperationView::Template(template) => Ok(context
            .template_ir_store
            .borrow()
            .stored_template_kind(template.tir_reference)
            .map(|kind| kind.escape_reason())),
        _ => Ok(None),
    }
}

/// Retain the original declaration as a related site when a direct stored insert escapes.
pub(super) fn with_stored_insert_declaration(
    error: ExpressionParseError,
    reason: Option<InvalidTemplateStructureReason>,
    mut value: Option<ConstValueId>,
    const_values: &ConstValueStore,
    use_span: Option<SourceSpan>,
) -> ExpressionParseError {
    if reason != Some(InvalidTemplateStructureReason::HelperOutsideWrapperSlot) {
        return error;
    }
    while let Some(ConstValuePayload::Coerced(inner)) =
        value.and_then(|id| const_values.payload(id))
    {
        value = Some(*inner);
    }
    let sites = value
        .and_then(|id| const_values.payload(id))
        .and_then(|payload| match payload {
            ConstValuePayload::Template { template, .. } => template.sites(),
            _ => None,
        });
    match (error, sites) {
        (ExpressionParseError::Diagnostic(mut diagnostic), Some(sites)) => {
            if let Some(span) = sites.declaration
                && (sites.owner.is_some() || Some(span) != use_span)
            {
                let label = diagnostic.label_count();
                diagnostic =
                    diagnostic.with_label(Some(span), Some(LabelDraftMessage::PreviousDeclaration));
                if let Some(owner) = &sites.owner {
                    diagnostic = diagnostic.with_label_frozen_identity_handle(label, owner.clone());
                }
            }
            ExpressionParseError::Diagnostic(diagnostic)
        }
        (error, _) => error,
    }
}

/// Rebuilds a folded `Constant` template payload into a `Template` expression.
///
/// WHAT: a constant occurrence that carries the stable public template projection instead of an
///       authored template expression keeps wrapper identity. This includes a same-module alias
///       of a constant and a projected record field. Rebuild that projection exactly like an
///       imported template so wrapper composition sees template semantics.
/// WHY: composition consumers need the template root to route insert contributions and apply
///      wrappers. A folded constant alone carries neither TIR identity.
#[allow(
    clippy::too_many_arguments,
    reason = "the constant and the AST owners its rebuild borrows are independent inputs."
)]
pub(crate) fn materialize_constant_template_expression(
    expression: OwnedExpr,
    context: &ScopeContext,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    type_environment: &TypeEnvironment,
    base_span: Option<SourceSpan>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let expression_id = expression.id();
    let ExpressionOperationView::Constant(original) =
        expression_builder.view(expression_id)?.operation()
    else {
        return Ok(expression);
    };
    let mut value = original;
    while let Some(ConstValuePayload::Coerced(inner)) = const_values.payload(value) {
        value = *inner;
    }
    if !matches!(
        const_values.payload(value),
        Some(ConstValuePayload::Template { .. })
    ) {
        return Ok(expression);
    }

    let rebuilt = {
        let mut store = context.template_ir_store.borrow_mut();
        rebuild_const_template_reference(
            value,
            &mut store,
            expression_builder,
            const_values,
            string_table,
            path_fork,
            type_environment,
            base_span,
        )?
    };
    let Some(template) = rebuilt else {
        return Ok(expression);
    };
    // Rebuilding the transparent inner payload must preserve the original value's provenance.
    let provenance = const_values
        .metadata(original)
        .map(|metadata| metadata.synthetic_interface_provenance.clone())
        .unwrap_or_default();
    let type_id = expression_builder.view(expression_id)?.value_type_id()?;
    let template =
        expression_builder.typed_template(template, type_id, ValueMode::ImmutableOwned)?;
    Ok(expression_builder.with_synthetic_interface_provenance(template, provenance)?)
}

/// Resolves one authored declaration read, retaining constant content only when its use needs it.
#[allow(
    clippy::too_many_arguments,
    reason = "imported slot-loop rebuilds intern fresh binding paths beside the shared read inputs"
)]
pub(crate) fn reference_expression_from_declaration(
    reference_arg: &Declaration,
    receiver: Option<TypeId>,
    context: &ScopeContext,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    type_environment: &TypeEnvironment,
    base_span: Option<SourceSpan>,
    stored_template_use: StoredTemplateUse,
) -> Result<OwnedExpr, ExpressionParseError> {
    let folded = const_values.value_for_path(&reference_arg.id);
    let default = reference_arg.value.default();
    let classify = |include_record_members| {
        if let Some(value) = folded.or(default) {
            Ok(const_values.stored_template_escape(value, include_record_members))
        } else if let Some(initializer) = reference_arg.value.initializer() {
            expression_template_escape(
                initializer,
                context,
                expression_builder,
                const_values,
                include_record_members,
            )
        } else {
            Ok(None)
        }
    };
    let stored_structure = if stored_template_use == StoredTemplateUse::CONSTANT_COMPOSITION {
        None
    } else {
        classify(stored_template_use.reports_record_escape())?
    };
    stored_template_use
        .validate(stored_structure, base_span, || classify(false))
        .map_err(|error| {
            with_stored_insert_declaration(
                error,
                stored_structure,
                folded.or(default),
                const_values,
                base_span,
            )
        })?;
    let initializer = reference_arg.value.initializer();
    // Ordered sites in a const body read the allocation already bound by the interpreter.
    // Structural helpers still need their authored template for composition.
    let live_local = stored_structure.is_none()
        && stored_template_use == StoredTemplateUse::TEMPLATE_HEAD
        && !context.is_local_const_initializer()
        && context.is_const_body()
        && context.is_body_local_declaration(reference_arg);
    let resolve_constant = !live_local
        && (context.kind.is_constant_context()
            || stored_template_use == StoredTemplateUse::CONSTANT_COMPOSITION
            || (stored_template_use == StoredTemplateUse::BODY_INTERPOLATION
                && stored_structure.is_some())
            || (stored_template_use == StoredTemplateUse::TEMPLATE_HEAD
                && (stored_structure.is_some()
                    || context.is_explicit_compile_time_constant(reference_arg))));
    // A settled named String reads its binding, not the syntax that produced it.
    let default = folded
        .filter(|&id| matches!(const_values.payload(id), Some(ConstValuePayload::String(_))))
        .or(default);
    // Keep aggregate bindings as references until a complete field path is known. This
    // permits selecting a supported child without materialising unsupported siblings.
    let aggregate_binding = folded.or(default).is_some_and(|id| {
        matches!(
            const_values.payload(id),
            Some(ConstValuePayload::Record(_) | ConstValuePayload::Choice { .. })
        )
    }) || if let Some(id) = initializer {
        matches!(
            expression_builder.view(id)?.operation(),
            ExpressionOperationView::Struct { .. }
        )
    } else {
        false
    };

    if resolve_constant {
        if context.is_unresolved_constant_placeholder(reference_arg) {
            // Once argument routing has admitted this operand inside an active declaration
            // schedule, demand the referenced constant now rather than failing on a placeholder
            // or eagerly demanding un-admitted operands before routing.
            if context.lookups.is_none() && context.has_active_declaration_schedule() {
                return Err(
                    crate::compiler_frontend::ast::directive_wait::DirectiveWait::for_fact(
                        crate::compiler_frontend::ast::module_ast::scope_context::RequiredFact::Declaration(
                            reference_arg.id,
                        ),
                        base_span,
                    ),
                );
            }
            // A nested constructor argument receives its own slot, not the outer default's type.
            let placeholder_type_id = receiver
                .or_else(|| context.expected_result_type_ids.first().copied())
                .unwrap_or(reference_arg.type_id);
            return Ok(expression_builder.reference_with_type_id(
                reference_arg.id,
                placeholder_type_id,
                base_span,
                ValueMode::ImmutableOwned,
            )?);
        }
        if !aggregate_binding
            && let Some(initializer) = initializer
            && !default.is_some_and(|id| {
                matches!(const_values.payload(id), Some(ConstValuePayload::String(_)))
            })
        {
            let mut input = expression_builder
                .view(initializer)?
                .to_completed_input(expression_builder)?;
            input.span = base_span;
            input.value_mode = ValueMode::ImmutableOwned;
            return Ok(expression_builder.commit_replacement(input)?);
        }
        if !aggregate_binding && let Some(default) = default {
            // WHY: an imported template constant keeps only its stable projection. A constant
            //      reference rebuilds it as a `Template` so head and slot routing see template
            //      semantics. Every other payload stays a plain constant.
            let rebuilt = {
                let mut template_store = context.template_ir_store.borrow_mut();
                rebuild_const_template_reference(
                    default,
                    &mut template_store,
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                    type_environment,
                    base_span,
                )?
            };
            // WHY: a reference occurrence carries its constant's synthetic provenance, as the
            //      baseline clone of the declaration expression did. Template folding reads it
            //      from the occurrence, so the constant's provenance must not be lost here.
            let provenance = const_values
                .metadata(default)
                .map(|metadata| metadata.synthetic_interface_provenance.clone())
                .unwrap_or_default();
            let reference = match rebuilt {
                Some(template) => expression_builder.typed_template(
                    template,
                    reference_arg.type_id,
                    ValueMode::ImmutableOwned,
                )?,
                None => expression_builder.constant(
                    default,
                    reference_arg.type_id,
                    base_span,
                    ValueMode::ImmutableOwned,
                )?,
            };
            return Ok(
                expression_builder.with_synthetic_interface_provenance(reference, provenance)?
            );
        }
    }

    Ok(expression_builder.reference_with_type_id(
        reference_arg.id,
        reference_arg.type_id,
        base_span,
        if resolve_constant {
            ValueMode::ImmutableOwned
        } else {
            reference_arg.value_mode
        },
    )?)
}

#[allow(
    clippy::too_many_arguments,
    reason = "imported slot-loop rebuilds intern fresh binding paths beside the shared read inputs"
)]
fn receiver_reference_node(
    reference_arg: &Declaration,
    context: &ScopeContext,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    type_environment: &TypeEnvironment,
    base_span: Option<SourceSpan>,
    stored_template_use: StoredTemplateUse,
) -> Result<AstNode, ExpressionParseError> {
    Ok(AstNode {
        kind: NodeKind::ExpressionStatement(
            reference_expression_from_declaration(
                reference_arg,
                None,
                context,
                expression_builder,
                const_values,
                string_table,
                path_fork,
                type_environment,
                base_span,
                stored_template_use,
            )?
            .id(),
        ),
        scope: context.scope.to_owned(),
        span: base_span,
    })
}

pub(super) fn type_id_is_external(type_id: TypeId, type_interner: &AstTypeInterner<'_>) -> bool {
    matches!(
        type_interner.environment().get(type_id),
        Some(TypeDefinition::External(..))
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "postfix chain parsing keeps the token stream, receiver expression and span, chain access, boundary catch permission, scope, and mutable interner/string/path state as separate borrows"
)]
pub(crate) fn parse_postfix_chain_expression(
    token_stream: &mut AstCursor<'_>,
    receiver_expression: OwnedExpr,
    receiver_span: Option<SourceSpan>,
    chain_access: PostfixChainAccess,
    allow_boundary_catch: bool,
    stored_template_use: StoredTemplateUse,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ParsedPostfixExpression, ExpressionParseError> {
    if let Some(DirectiveFrame::RetainedPostfix(frame)) =
        context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::RetainedPostfix(_)))
    {
        let mut items = Vec::with_capacity(1);
        resume_retained_operand_member_access(
            token_stream,
            &mut items,
            *frame,
            None,
            context,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        )?;
        let Some(item) = items.pop() else {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "a retained chain resumption produced no operand item"
            );
        };
        return Ok(ParsedPostfixExpression::RetainedOperand(item));
    }
    if let Some(DirectiveFrame::Postfix {
        position,
        receiver,
        span,
        access,
        usage,
    }) = context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::Postfix { .. }))
    {
        token_stream.set_position(position)?;
        let operand = expression_builder.own(receiver);
        let mutable_receiver = access.mode == ReceiverAccessMode::Mutable;
        let postfix = parse_postfix_chain_expression(
            token_stream,
            operand,
            span,
            access,
            allow_boundary_catch,
            usage,
            context,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        )?;
        if mutable_receiver && let ParsedPostfixExpression::Terminating(never_call) = &postfix {
            return Err(never_call.used_as_value_diagnostic().into());
        }
        return Ok(postfix);
    }
    expression_builder.view_owned(receiver_expression)?;
    let receiver_node = AstNode {
        kind: NodeKind::ExpressionStatement(receiver_expression.id()),
        scope: context.scope.to_owned(),
        span: receiver_span,
    };

    let postfix = parse_postfix_chain_typed(
        token_stream,
        receiver_node,
        chain_access,
        allow_boundary_catch,
        stored_template_use,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    )?;

    match postfix {
        ParsedPostfixChain::Node(node) => expression_from_postfix_node(&node)
            .map(|expression| ParsedPostfixExpression::Value(expression_builder.own(expression))),
        ParsedPostfixChain::Terminating(never_call) => {
            Ok(ParsedPostfixExpression::Terminating(never_call))
        }
        ParsedPostfixChain::RetainedOperand(item) => {
            Ok(ParsedPostfixExpression::RetainedOperand(item))
        }
    }
}

pub(crate) fn expression_from_postfix_node(
    postfix_node: &AstNode,
) -> Result<ExprId, ExpressionParseError> {
    match &postfix_node.kind {
        NodeKind::ExpressionStatement(expression) => Ok(*expression),

        unexpected_kind => crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "Expected postfix expression node, found {unexpected_kind:?}",
        ),
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "postfix chain parsing keeps the token stream, receiver node, chain access, boundary catch permission, scope, and mutable interner/string/path state as separate borrows"
)]
fn parse_postfix_chain_typed(
    token_stream: &mut AstCursor<'_>,
    mut receiver_node: AstNode,
    chain_access: PostfixChainAccess,
    allow_boundary_catch: bool,
    stored_template_use: StoredTemplateUse,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ParsedPostfixChain, ExpressionParseError> {
    let receiver_access_mode = chain_access.mode;
    let authored_marker_span = chain_access.authored_marker_span;
    let mut encountered_receiver_call = false;

    // ----------------------------
    //  Walk postfix member-access chain
    // ----------------------------
    while token_stream.position() < token_stream.length()
        && token_stream.current_tag() == TokenTag::DOT
    {
        let position = token_stream.position();
        token_stream.advance();

        // An access that ends immediately after the authored dot has no member name. The dot
        // we just consumed is the owning boundary: point at it directly so EOF (or a stream
        // with no trailing Eof token) never falls back to the receiver start or a default span.
        // Non-EOF missing-member boundaries keep their offending-token span through
        // `parse_member_name_typed` below.
        if token_stream.position() >= token_stream.length()
            || token_stream.current_tag() == TokenTag::EOF
        {
            let dot_span = previous_token_span(token_stream);
            return Err(calls_data::invalid_field_access(
                InvalidFieldAccessReason::ExpectedNameAfterDot,
                None,
                None,
                Vec::new(),
                dot_span,
            )
            .into());
        }

        let member_name = parse_member_name_typed(token_stream, &mut *string_table)?;
        let receiver = expression_from_postfix_node(&receiver_node)?;
        let receiver_type_id = expression_builder
            .view(receiver)?
            .require_single(ValueReceiverContext::ReceiverBase)?;
        let member_span = Some(token_stream.current_span());
        let member_context = MemberStepContext {
            receiver_node: &receiver_node,
            receiver_type_id,
            member_name,
            member_span,
            receiver_access_mode,
            authored_marker_span,
            preserve_place: chain_access.preserve_place,
            result_receiver: chain_access.result_receiver,
            scope_context: context,
        };

        let replayed_bound = replays_bound_method(context, member_span);
        if !replayed_bound
            && let Some(field_access) = parse_field_member_access_typed(
                token_stream,
                member_context.to_owned(),
                StoredTemplateUse::at_reference(token_stream, stored_template_use),
                type_interner,
                expression_builder,
                const_values,
                path_fork,
            )?
        {
            receiver_node = field_access;
            continue;
        }

        // The receiver can itself have consumed calls or constructors. Only
        // the interrupted member can be re-entered with the saved arguments.
        let save_receiver = |mut error: ExpressionParseError| {
            if let ExpressionParseError::DirectiveOperand(wait) = &mut error {
                wait.frames.push(DirectiveFrame::Postfix {
                    position,
                    receiver,
                    span: receiver_node.span,
                    access: chain_access.clone(),
                    usage: stored_template_use,
                });
            }
            error
        };
        if let Some(collection_builtin_call) = parse_collection_builtin_member_typed(
            token_stream,
            member_context.to_owned(),
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        )
        .map_err(save_receiver)?
        {
            match collection_builtin_call {
                ParsedBuiltinMemberCall::Completed(node) => {
                    receiver_node = node;
                    encountered_receiver_call = true;
                    continue;
                }
                // The operation and its result slots are already resolved, so every authored step
                // that follows resolves against known receiver structure and travels with the
                // operand, exactly as a retained receiver method does.
                ParsedBuiltinMemberCall::RetainedOperand(item) => {
                    let item = continue_retained_operand(
                        item,
                        token_stream,
                        context,
                        chain_access,
                        type_interner,
                        expression_builder,
                        const_values,
                        string_table,
                        path_fork,
                    )?;
                    return Ok(ParsedPostfixChain::RetainedOperand(item));
                }
            }
        }

        if let Some(map_builtin_call) = parse_map_builtin_member_typed(
            token_stream,
            member_context.to_owned(),
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        )
        .map_err(save_receiver)?
        {
            match map_builtin_call {
                ParsedBuiltinMemberCall::Completed(node) => {
                    receiver_node = node;
                    encountered_receiver_call = true;
                    continue;
                }
                ParsedBuiltinMemberCall::RetainedOperand(item) => {
                    let item = continue_retained_operand(
                        item,
                        token_stream,
                        context,
                        chain_access,
                        type_interner,
                        expression_builder,
                        const_values,
                        string_table,
                        path_fork,
                    )?;
                    return Ok(ParsedPostfixChain::RetainedOperand(item));
                }
            }
        }

        if let Some(receiver_method_call) = parse_receiver_method_call_typed(
            token_stream,
            member_context,
            allow_boundary_catch,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        )
        .map_err(save_receiver)?
        {
            match receiver_method_call {
                ParsedReceiverMethodCall::Value(node) => {
                    receiver_node = node;
                    encountered_receiver_call = true;
                    continue;
                }
                // A Never method ends the chain. The call construction already rejected every
                // following member, suffix and catch, so no further step can consume its value.
                ParsedReceiverMethodCall::Terminating(never_call) => {
                    return Ok(ParsedPostfixChain::Terminating(never_call));
                }
                // The call's declared success slots are already concrete, so every authored step
                // that follows resolves against known receiver structure and travels with the
                // operand; only a receiver with no known result shape keeps the ordinary member
                // diagnostic at its authored dot.
                ParsedReceiverMethodCall::RetainedOperand(item) => {
                    let item = continue_retained_operand(
                        item,
                        token_stream,
                        context,
                        chain_access,
                        type_interner,
                        expression_builder,
                        const_values,
                        string_table,
                        path_fork,
                    )?;
                    return Ok(ParsedPostfixChain::RetainedOperand(item));
                }
            }
        }

        // Distinguish declared payloads from misspelled or unknown members.
        let next_token = next_token_tag(token_stream);
        return Err(unknown_member_diagnostic(
            receiver_type_id,
            member_name,
            member_span,
            next_token,
            context,
            type_interner,
            path_fork,
        ));
    }

    // ----------------------------
    //  Validate assignment receiver is a place
    // ----------------------------
    if token_stream.current_tag().is_assignment_operator() {
        let receiver_expression = expression_from_postfix_node(&receiver_node)?;
        if matches!(
            classify_expression_source_state(
                expression_builder.view(receiver_expression)?,
                path_fork
            ),
            ReceiverSourceState::Temporary
        ) {
            expression_builder
                .view(receiver_expression)?
                .require_single(ValueReceiverContext::ReceiverBase)?;
            let diagnostic = names_declarations::invalid_assignment_target(
                InvalidAssignmentTargetReason::TemporaryNotAssignable,
                None,
                None,
                None,
                receiver_node.span,
            );
            return Err(diagnostic.into());
        }
    }

    if receiver_access_mode == ReceiverAccessMode::Mutable && !encountered_receiver_call {
        // The authored `~` marker is the source the author must change when no receiver call
        // followed it. Fall back to the receiver boundary only when the marker was not threaded
        // through this chain entry.
        let marker_span = authored_marker_span.or(receiver_node.span);
        return Err(calls_data::invalid_receiver_call(
            InvalidReceiverCallReason::MutableMarkerOnNonReceiverCall,
            None,
            None,
            None,
            None,
            marker_span,
        )
        .into());
    }

    Ok(ParsedPostfixChain::Node(receiver_node))
}

/// Continue a retained operand with the authored member steps that follow it.
///
/// WHAT: when the cursor sits on a dot, collects the authored steps through the retained-operand
///       collector and returns the wrapper for that extended operand.
/// WHY: every retained call — receiver method or compiler-owned builtin — keeps the same
///      continuation policy at the chain boundary, so the operand's authored steps stay attached to
///      the position whose value they resolve against.
#[allow(
    clippy::too_many_arguments,
    reason = "retained operand continuation keeps the item, token stream, scope, chain access, type interner, expression builder, const store, string table, and path fork as separate borrows"
)]
fn continue_retained_operand(
    item: ExpressionRpnItem,
    token_stream: &mut AstCursor<'_>,
    context: &ScopeContext,
    chain_access: PostfixChainAccess,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ExpressionRpnItem, ExpressionParseError> {
    if token_stream.position() >= token_stream.length()
        || token_stream.current_tag() != TokenTag::DOT
    {
        return Ok(item);
    }

    let mut expression = vec![item];
    super::retained_postfix::retain_pending_operand_member_access(
        token_stream,
        &mut expression,
        super::retained_postfix::RetainedOperandInput {
            chain_access,
            value_mode: &ValueMode::ImmutableOwned,
            result_receiver: None,
        },
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    )?;
    Ok(expression
        .pop()
        .expect("a retained operand keeps its authored position"))
}

/// Parses a postfix/member chain rooted at one resolved declaration.
///
/// WHAT: returns the completed expression, or the pending receiver-call item the chain ended in.
/// WHY: a call whose numeric-dependent argument was retained has no value yet; the statement and
///      mutation owners decide from the exclusive outcome whether they have a value, a mutation
///      target, or one deferred expression-statement position to record.
#[allow(
    clippy::too_many_arguments,
    reason = "field-access parsing keeps the token stream, base declaration, scope, type interner, expression builder, const store, string table, and path fork as separate borrows at the shared postfix entry point"
)]
pub fn parse_field_access(
    token_stream: &mut AstCursor<'_>,
    base_arg: &Declaration,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ParsedPostfixExpression, ExpressionParseError> {
    // A statement entered through a local's dot does not pass through the ordinary expression
    // entry point. Its suspended catch already owns the completed member call.
    if let Some(expression) = resume_catch_expression(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    )? {
        if !context.defer_typed_error_validation {
            validate_completed_typed_errors(expression_builder.view_owned(expression)?)?;
        }
        return Ok(ParsedPostfixExpression::Value(expression));
    }

    if let Some(DirectiveFrame::RetainedPostfix(frame)) =
        context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::RetainedPostfix(_)))
    {
        let mut expression = Vec::new();
        super::retained_postfix::resume_retained_operand_member_access(
            token_stream,
            &mut expression,
            *frame,
            None,
            context,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        )?;
        let Some(item) = expression.pop() else {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "a resumed retained postfix chain produced no operand",
            );
        };
        if !expression.is_empty() {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "a resumed retained postfix chain produced extra operands",
            );
        }
        return Ok(ParsedPostfixExpression::RetainedOperand(item));
    }

    // Operand errors stay pending until the receiving chain has completed. Assignment targets
    // still leave their operator for the mutation owner instead of entering expression completion.
    let deferred_context = (!context.defer_typed_error_validation)
        .then(|| context.new_pending_typed_error_expression_context());
    let parse_context = deferred_context.as_ref().unwrap_or(context);

    let postfix = parse_field_access_with_receiver_access(
        token_stream,
        base_arg,
        parse_context,
        PostfixChainAccess::shared(),
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    )?;

    let postfix_node = match postfix {
        ParsedPostfixChain::Node(node) => node,
        ParsedPostfixChain::Terminating(mut never_call) => {
            // The chain parsed under a pending typed-error context; this early outcome has no
            // enclosing expression to close it, so the authored receiver and arguments are
            // validated here unless an outer protected parse owns that boundary.
            if !context.defer_typed_error_validation {
                never_call.complete_operand_calls(
                    context,
                    type_interner.environment(),
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                )?;
                never_call.validate_typed_errors(expression_builder)?;
            }
            return Ok(ParsedPostfixExpression::Terminating(never_call));
        }
        ParsedPostfixChain::RetainedOperand(item) => {
            return Ok(ParsedPostfixExpression::RetainedOperand(item));
        }
    };

    let mut expression = expression_builder.own(expression_from_postfix_node(&postfix_node)?);
    if deferred_context.is_some()
        && context.completes_calls_eagerly()
        && !context.stages_expression_calls()
    {
        expression = complete_required_const_calls(
            context,
            expression,
            type_interner.environment(),
            expression_builder,
            const_values,
            string_table,
            path_fork,
        )?;
    }
    if token_stream.current_tag().is_assignment_operator() {
        return Ok(ParsedPostfixExpression::Value(expression));
    }
    complete_pending_expression(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        expression,
        true,
        string_table,
        path_fork,
    )
    .map(ParsedPostfixExpression::Value)
}

#[allow(
    clippy::too_many_arguments,
    reason = "receiver access chain parsing keeps the token stream, base declaration, scope, chain access, type interner, expression builder, const store, string table, and path fork as separate borrows"
)]
fn parse_field_access_with_receiver_access(
    token_stream: &mut AstCursor<'_>,
    base_arg: &Declaration,
    context: &ScopeContext,
    chain_access: PostfixChainAccess,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ParsedPostfixChain, ExpressionParseError> {
    if let Some(DirectiveFrame::Postfix {
        position,
        receiver,
        span,
        access,
        usage,
    }) = context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::Postfix { .. }))
    {
        token_stream.set_position(position)?;
        return parse_postfix_chain_typed(
            token_stream,
            AstNode {
                kind: NodeKind::ExpressionStatement(receiver),
                scope: context.scope,
                span,
            },
            access,
            true,
            usage,
            context,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        );
    }

    let base_span = previous_token_span(token_stream).or_else(|| Some(token_stream.current_span()));

    // `parse_field_access` completes the chain at the expression-statement boundary, which allows
    // an authored boundary catch there.
    parse_postfix_chain_typed(
        token_stream,
        receiver_reference_node(
            base_arg,
            context,
            expression_builder,
            const_values,
            string_table,
            path_fork,
            type_interner.environment(),
            base_span,
            StoredTemplateUse::PROJECTION_BASE,
        )?,
        chain_access,
        true,
        StoredTemplateUse::ORDINARY,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "entry keeps the token stream, base declaration, scope, chain access, boundary catch permission, and mutable interner/string/path state as separate borrows"
)]
pub(crate) fn parse_field_access_expression_with_receiver_access(
    token_stream: &mut AstCursor<'_>,
    base_arg: &Declaration,
    context: &ScopeContext,
    chain_access: PostfixChainAccess,
    allow_boundary_catch: bool,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ParsedPostfixExpression, ExpressionParseError> {
    let base_span = previous_token_span(token_stream).or_else(|| Some(token_stream.current_span()));

    let receiver_expression = reference_expression_from_declaration(
        base_arg,
        None,
        context,
        expression_builder,
        const_values,
        string_table,
        path_fork,
        type_interner.environment(),
        base_span,
        StoredTemplateUse::PROJECTION_BASE,
    )?;

    parse_postfix_chain_expression(
        token_stream,
        receiver_expression,
        base_span,
        chain_access,
        allow_boundary_catch,
        StoredTemplateUse::ORDINARY,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    )
}

/// Report the ordinary member diagnostic for a pending numeric receiver.
///
/// WHAT: consumes the authored member name after the dot and returns the ordinary
///       unknown-member diagnostic with no receiver type.
/// WHY: a pending numeric binding's selected type is always a scalar, so no member can exist on
///      it, and member resolution must never search fields, methods or trait surfaces against a
///      type that does not exist yet. The chain driver owns member-name parsing and the ordinary
///      member diagnostic, so both stay here instead of becoming a second member-name convention
///      in the expression files.
///
/// PRECONDITION: the cursor is positioned on the authored dot.
pub(crate) fn pending_numeric_member_access_error(
    token_stream: &mut AstCursor<'_>,
    string_table: &mut StringTable,
) -> ExpressionParseError {
    if token_stream.position() < token_stream.length()
        && token_stream.current_tag() == TokenTag::DOT
    {
        token_stream.advance();

        // An access that ends immediately after the authored dot has no member name. The dot is
        // the owning boundary, exactly like the concrete-receiver path above.
        if token_stream.position() >= token_stream.length()
            || token_stream.current_tag() == TokenTag::EOF
        {
            let dot_span = previous_token_span(token_stream);
            return calls_data::invalid_field_access(
                InvalidFieldAccessReason::ExpectedNameAfterDot,
                None,
                None,
                Vec::new(),
                dot_span,
            )
            .into();
        }

        let member_span = Some(token_stream.current_span());
        return match parse_member_name_typed(token_stream, string_table) {
            Ok(member_name) => calls_data::invalid_field_access(
                InvalidFieldAccessReason::UnknownMember,
                Some(member_name),
                None,
                Vec::new(),
                member_span,
            )
            .into(),
            Err(error) => error,
        };
    }

    crate::compiler_bug!(
        CompilerStage::AstConstruction,
        "a pending numeric receiver entered member parsing without an authored dot",
    )
}
