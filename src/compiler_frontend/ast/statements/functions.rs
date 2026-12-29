//! Resolve retained function signatures and defaults into AST callable contracts.
//!
//! The declaration parser owns the head's structure; this stage resolves its types and
//! evaluates defaults in the declaring scope.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::{Declaration, DeclarationValue};
use crate::compiler_frontend::ast::const_eval::{
    ConstantFoldError, ConstantFoldOutcome, FoldServices, fold_constant_content,
};
use crate::compiler_frontend::ast::const_values::binding::resolve_const_expression_content;
use crate::compiler_frontend::ast::const_values::store::{
    ConstValueId, ConstValueStore, ConstValueStoreError,
};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionConstructionFailure, ExpressionOperationView, ExpressionView,
    OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::parse_expression::create_expression_with_trailing_newline_policy;
use crate::compiler_frontend::ast::expressions::parse_expression_input::{
    ExpressionParseInput, ExpressionParseResources, ExpressionTrailingPolicy,
};
use crate::compiler_frontend::ast::field_access::StoredTemplateUse;
use crate::compiler_frontend::ast::statements::numeric_body_completion::parse_independent_operand;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::type_resolution::{
    ResolvedTypeAnnotation, TypeResolutionContext, TypeResolutionContextInputs,
    TypeResolutionFailureKind, resolve_parsed_type_annotation_with_failure_kind,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, names_declarations,
};
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, DeferredFeatureReason, TypeMismatchContext,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::FunctionReturnContract;
use crate::compiler_frontend::datatypes::generic_parameters::GenericParameterScope;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::datatypes::parsed::ParsedTypeRef;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    FunctionReturnContractSyntax, FunctionSignatureSyntax, ReturnChannelSyntax, ReturnSlotSyntax,
    SignatureMemberKind, SignatureMemberSyntax,
};
use crate::compiler_frontend::execution_constraints::{
    ConstraintSet, ExecutionConstraint, RequiredConstraints,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::type_coercion::contextual::coerce_expression_to_explicit_type_boundary;
use crate::compiler_frontend::type_coercion::parse_context::{
    cast_target_context_for_type_id, parse_expectation_for_type_id,
};
use crate::compiler_frontend::value_mode::ValueMode;
use std::sync::Arc;

/// Signature parsing shares the AST error lane because default values nest an explicit
/// cursor over the frozen file-owned source owner.
type SignatureResult<T> = Result<T, ExpressionParseError>;

type SignatureTypeResolutionResult =
    Result<(ResolvedTypeAnnotation, TypeResolutionFailureKind), SignatureTypeResolutionFailure>;

struct SignatureTypeResolutionFailure {
    diagnostic: DiagnosticDraft,
    failure_kind: TypeResolutionFailureKind,
}

/// One signature return before its authored type annotation is resolved.
pub(crate) struct UnresolvedReturnSlot {
    pub(crate) type_id: Option<TypeId>,
    /// Authored syntax is needed only while the containing signature is resolved.
    pub(crate) type_syntax: Option<ParsedTypeRef>,
    pub(crate) channel: ReturnChannelSyntax,
}

/// What a callback slot requires of the closures and callbacks it receives.
///
/// WHAT: the slot's own parameter names, access and defaults, its return contract and the
///       guarantees its head declares.
/// WHY: the function type carries types only, so two slots of one type can still name or
///      default their inputs differently.
#[derive(Clone, Debug)]
pub struct CallbackContract {
    pub signature: FunctionSignature,
    pub(crate) constraints: ConstraintSet,
    /// The parameter's own `must` spans, empty when another module declares it.
    pub(crate) constraint_sites: RequiredConstraints,
}

/// Why a callback can't fill a slot whose function type it shares.
pub(crate) struct CallbackMismatch {
    pub(crate) kind: CallbackMismatchKind,
    /// The slot's own site for the rule, or `None` when another module declares the slot.
    pub(crate) site: Option<SourceSpan>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallbackMismatchKind {
    Access,
    Guarantee(ExecutionConstraint),
}

impl CallbackContract {
    /// What stops a callback with this contract from filling `slot`, if anything does.
    ///
    /// WHY: an implementation must accept every argument its caller was promised it could pass,
    ///      so the comparison reverses for each callback input. The function type they share says
    ///      nothing about access, so a slot that lends an input could otherwise reach a callback
    ///      that edits it.
    pub(crate) fn mismatch_with(&self, slot: &Self) -> Option<CallbackMismatch> {
        let inputs = || {
            self.signature
                .parameters
                .iter()
                .zip(&slot.signature.parameters)
        };
        if let Some((_, given)) = inputs()
            .find(|(input, given)| input.value_mode.is_mutable() != given.value_mode.is_mutable())
        {
            return Some(CallbackMismatch {
                kind: CallbackMismatchKind::Access,
                site: given.binding_span,
            });
        }
        let missing = slot
            .constraints
            .iter()
            .find(|constraint| {
                // No callback may suspend, whatever its own head says.
                *constraint != ExecutionConstraint::NotSuspend
                    && !self.constraints.contains(*constraint)
            })
            .map(|constraint| CallbackMismatch {
                kind: CallbackMismatchKind::Guarantee(constraint),
                site: slot.constraint_sites.span(constraint),
            });
        missing.or_else(|| {
            inputs().find_map(|(input, promised)| {
                promised
                    .callback
                    .as_ref()?
                    .mismatch_with(input.callback.as_ref()?)
            })
        })
    }
}

pub(crate) struct UnresolvedCallbackContract {
    pub(crate) signature: UnresolvedFunctionSignature,
    pub(crate) constraints: RequiredConstraints,
}

/// Callable parameter facts retained only until its authored annotation is resolved.
pub(crate) struct UnresolvedFunctionParameter {
    pub(crate) id: PathId,
    pub(crate) type_id: TypeId,
    /// Authored syntax is needed only while the containing signature is resolved.
    pub(crate) type_syntax: Option<ParsedTypeRef>,
    pub(crate) value_mode: ValueMode,
    pub(crate) default: Option<ConstValueId>,
    pub(crate) binding_span: Option<SourceSpan>,
    pub(crate) callback: Option<Box<UnresolvedCallbackContract>>,
}

/// Canonical callable parameter contract. Defaults retain content, not executable roots.
#[derive(Clone, Debug)]
pub struct FunctionParameter {
    pub id: PathId,
    pub type_id: TypeId,
    pub value_mode: ValueMode,
    pub default: Option<ConstValueId>,
    pub binding_span: Option<SourceSpan>,
    /// Present exactly when this parameter receives a callback.
    pub callback: Option<Arc<CallbackContract>>,
}

/// Short-lived return contract shell that owns parsed annotations until type resolution finishes.
///
/// WHAT: mirrors the authored `Returns | Never` split while the ordinary slots still carry
///       unresolved annotations.
/// WHY: resolution must decide Never before attempting to resolve any return type, so the
///      intermediate layer cannot be a bare slot vector.
pub(crate) enum UnresolvedFunctionReturnContract {
    Returns(Vec<UnresolvedReturnSlot>),
    Never,
}

/// Short-lived signature shell that owns parsed annotations until type resolution finishes.
pub(crate) struct UnresolvedFunctionSignature {
    pub(crate) parameters: Vec<UnresolvedFunctionParameter>,
    pub(crate) return_contract: UnresolvedFunctionReturnContract,
    pub(crate) evaluation: CallableEvaluation,
}

/// Resolved callable contract containing canonical types but no authored type syntax.
#[derive(Clone, Debug, Default)]
pub struct FunctionSignature {
    pub parameters: Vec<FunctionParameter>,
    pub return_contract: FunctionReturnContract,
}

impl FunctionParameter {
    /// Body-scope binding row for this parameter.
    ///
    /// WHAT: rebuilds the `Declaration` that a function or entry body frame stores for the parameter.
    /// WHY: the callable contract keeps the folded default as a `ConstValueId`; body frames use the
    ///      same `DeclarationValue::Default` / `Absent` shape that `signature_member_to_declaration`
    ///      produces.
    pub(crate) fn to_local_declaration(&self) -> Declaration {
        Declaration {
            id: self.id,
            type_id: self.type_id,
            type_syntax: None,
            value_mode: self.value_mode,
            value: match self.default {
                Some(default) => DeclarationValue::Default(default),
                None => DeclarationValue::Absent,
            },
            binding_span: self.binding_span,
            config_contract: None,
        }
    }
}

/// Transient consumer-local signature facts, with the shared ordinary return contract.
pub(crate) struct MaterialisedFunctionSignature {
    pub(crate) signature: FunctionSignature,
    pub(crate) function_type_id: TypeId,
}

#[derive(Clone, Copy)]
pub(crate) enum SignatureTypeFallbackPolicy {
    StrictCapacity,
    AllowUnresolvedCapacity,
}

/// Whether a member default stays as authored expression content or folds to canonical content now.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignatureDefaultMode {
    /// Keep the authored default unfolded as `DeclarationValue::Initializer`. Used for struct
    /// shells, whose defaults can name module constants that are not published yet; the strict
    /// struct pass folds them.
    KeepAuthored,
    /// Publish only a const callable's parameter types. Its retained default range is parsed
    /// once in declaration order, with the other local callable contracts available.
    DeferParameterDefaults,
    /// Parse and fold the default now to `DeclarationValue::Default`.
    FoldNow,
}

/// Build a signature from retained syntax under the caller's type-resolution policy.
///
/// Declaration shells defer names or capacities only when their policy permits later resolution.
#[allow(
    clippy::too_many_arguments,
    reason = "signature lowering keeps the syntax, owner, scope, fallback policy and mutable state separate"
)]
pub(crate) fn function_signature_from_syntax_with_unresolved_types(
    syntax: &FunctionSignatureSyntax,
    generic_parameters: Option<&GenericParameterScope>,
    source_owner: &AstCursor,
    expression_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    fallback_policy: SignatureTypeFallbackPolicy,
    default_mode: SignatureDefaultMode,
    path_fork: &mut PathInternerFork,
) -> SignatureResult<UnresolvedFunctionSignature> {
    signature_slots_from_syntax(
        &syntax.parameters,
        &syntax.return_contract,
        syntax.evaluation,
        generic_parameters,
        source_owner,
        expression_context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        fallback_policy,
        default_mode,
        path_fork,
    )
}

/// Build the slots of one callable head, whether a declaration's own or a nested callback's.
#[allow(
    clippy::too_many_arguments,
    reason = "signature lowering keeps the syntax, owner, scope, fallback policy and mutable state separate"
)]
fn signature_slots_from_syntax(
    parameter_syntax: &[SignatureMemberSyntax],
    return_syntax: &FunctionReturnContractSyntax,
    evaluation: CallableEvaluation,
    direct_inputs: Option<&GenericParameterScope>,
    source_owner: &AstCursor,
    expression_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    fallback_policy: SignatureTypeFallbackPolicy,
    default_mode: SignatureDefaultMode,
    path_fork: &mut PathInternerFork,
) -> SignatureResult<UnresolvedFunctionSignature> {
    let mut parameters = Vec::with_capacity(parameter_syntax.len());
    for parameter in parameter_syntax {
        if let SignatureMemberKind::Callback(slot) = &parameter.kind {
            let signature = signature_slots_from_syntax(
                &slot.parameters,
                &slot.return_contract,
                CallableEvaluation::default(),
                None,
                source_owner,
                expression_context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                fallback_policy,
                default_mode,
                path_fork,
            )?;
            parameters.push(UnresolvedFunctionParameter {
                id: parameter.id,
                type_id: builtin_type_ids::NONE,
                type_syntax: None,
                value_mode: parameter.value_mode,
                default: None,
                binding_span: parameter.span,
                callback: Some(Box::new(UnresolvedCallbackContract {
                    signature,
                    constraints: slot.constraints,
                })),
            });
            continue;
        }
        // Header binding authorises direct slots only on required free-function inputs.
        // Look up the exact retained occurrence, never the trait's spelling.
        if let SignatureMemberKind::DeclaredType(
            annotation @ ParsedTypeRef::Named {
                span: Some(span), ..
            },
        ) = &parameter.kind
            && let Some(id) = direct_inputs.and_then(|scope| scope.resolve_direct(*span))
        {
            let type_id = type_interner
                .environment()
                .type_id_for_generic_parameter(id)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Direct trait input has no registered generic parameter type.",
                    )
                })?;
            parameters.push(UnresolvedFunctionParameter {
                id: parameter.id,
                type_id,
                type_syntax: Some(annotation.clone()),
                value_mode: parameter.value_mode,
                default: None,
                binding_span: parameter.span,
                callback: None,
            });
            continue;
        }
        let declaration = signature_member_to_declaration(
            parameter,
            source_owner,
            expression_context,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            fallback_policy,
            default_mode,
            path_fork,
            TypeMismatchContext::Declaration,
        )?;
        parameters.push(UnresolvedFunctionParameter {
            id: declaration.id,
            type_id: declaration.type_id,
            type_syntax: declaration.type_syntax,
            value_mode: declaration.value_mode,
            default: declaration.value.default(),
            binding_span: declaration.binding_span,
            callback: None,
        });
    }

    let return_contract = match return_syntax {
        FunctionReturnContractSyntax::Returns(return_slots) => {
            let mut returns = Vec::with_capacity(return_slots.len());
            for return_slot in return_slots {
                returns.push(return_slot_from_syntax(
                    return_slot,
                    expression_context,
                    type_interner,
                    const_values,
                    string_table,
                    fallback_policy,
                )?);
            }
            UnresolvedFunctionReturnContract::Returns(returns)
        }
        FunctionReturnContractSyntax::Never => UnresolvedFunctionReturnContract::Never,
    };

    Ok(UnresolvedFunctionSignature {
        parameters,
        return_contract,
        evaluation,
    })
}

/// Build an unresolved return slot from parsed syntax.
fn return_slot_from_syntax(
    return_slot: &ReturnSlotSyntax,
    expression_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    const_values: &ConstValueStore,
    string_table: &mut StringTable,
    fallback_policy: SignatureTypeFallbackPolicy,
) -> SignatureResult<UnresolvedReturnSlot> {
    let resolved = resolve_signature_type_annotation(
        &return_slot.value.type_annotation,
        return_slot.value.span,
        expression_context,
        type_interner,
        const_values,
        string_table,
    );

    let type_id = match resolved {
        Ok((_, failure_kind)) if should_fallback_signature_type(failure_kind, fallback_policy) => {
            // Generic return types may be resolved later once the function's
            // declaration-site generic parameter scope is active.
            None
        }
        Ok((annotation, _)) => annotation.type_id,
        Err(failure) if should_fallback_signature_type(failure.failure_kind, fallback_policy) => {
            // Generic return types may be resolved later once the function's
            // declaration-site generic parameter scope is active.
            None
        }
        Err(failure) => return Err(failure.diagnostic.into()),
    };

    Ok(UnresolvedReturnSlot {
        type_id,
        type_syntax: Some(return_slot.value.type_annotation.clone()),
        channel: return_slot.channel,
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "signature lowering keeps the member, source cursor, scope, mutable interner/string/path state, fallback policy and diagnostic context as separate borrows"
)]
pub(crate) fn signature_member_to_declaration(
    member: &SignatureMemberSyntax,
    source_owner: &AstCursor,
    expression_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    fallback_policy: SignatureTypeFallbackPolicy,
    default_mode: SignatureDefaultMode,
    path_fork: &mut PathInternerFork,
    mismatch_context: TypeMismatchContext,
) -> SignatureResult<Declaration> {
    let type_annotation = match &member.kind {
        SignatureMemberKind::DeclaredType(annotation) => annotation,
        SignatureMemberKind::Callback(_) => return Err(deferred_callback_slot(member.span).into()),
        SignatureMemberKind::Inline(_) => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "inline field reached callable parameter resolution",
            )
            .into());
        }
    };
    let resolved = resolve_signature_type_annotation(
        type_annotation,
        member.span,
        expression_context,
        type_interner,
        const_values,
        string_table,
    );

    // `builtin_type_ids::NONE` is the seeded `None` type, the same id as
    // `builtins().none`. It is not an unresolved sentinel. `Option::None` means
    // the annotation did not resolve; `Some(NONE)` means it resolved to `None`.
    // The fallback arm maps an unresolved spelling onto that same id, so the id
    // alone cannot separate a resolved `None` from a deferred destination.
    // Coerce only when the annotation resolved to some other type. Treating every
    // `Some` as a resolved destination would normalise a default against `None`.
    // Generic names and unresolved capacities stay on the later resolution path.
    let (type_id, destination_resolved) = match resolved {
        Ok((_, failure_kind)) if should_fallback_signature_type(failure_kind, fallback_policy) => {
            // Keep a useful semantic shape for constructor parsing while retaining the authored
            // annotation for the later pass that can resolve its generic name or capacity.
            let type_id = resolve_signature_type_fallback(
                type_annotation,
                member.span,
                expression_context,
                type_interner,
                const_values,
                string_table,
                fallback_policy,
            )?
            .unwrap_or(builtin_type_ids::NONE);
            (type_id, false)
        }
        Ok((annotation, _)) => {
            let type_id = annotation.type_id.unwrap_or(builtin_type_ids::NONE);
            let destination_resolved =
                annotation.type_id.is_some() && type_id != builtin_type_ids::NONE;
            (type_id, destination_resolved)
        }
        Err(failure) if should_fallback_signature_type(failure.failure_kind, fallback_policy) => {
            // Keep a useful semantic shape for constructor parsing while retaining the authored
            // annotation for the later pass that can resolve its generic name or capacity.
            let type_id = resolve_signature_type_fallback(
                type_annotation,
                member.span,
                expression_context,
                type_interner,
                const_values,
                string_table,
                fallback_policy,
            )?
            .unwrap_or(builtin_type_ids::NONE);
            (type_id, false)
        }
        Err(failure) => {
            return Err(signature_member_error_with_span(
                failure.diagnostic.into(),
                member,
            ));
        }
    };

    let member_span = member.span;
    let value = if member.default.is_none()
        || default_mode == SignatureDefaultMode::DeferParameterDefaults
    {
        DeclarationValue::Absent
    } else {
        let mut authored_context;
        let default_scope = if default_mode == SignatureDefaultMode::KeepAuthored {
            authored_context = expression_context.to_owned();
            authored_context.retain_declaration_calls();
            &authored_context
        } else {
            expression_context
        };
        let default = parse_signature_default_expression(
            member,
            source_owner,
            type_id,
            destination_resolved.then_some(mismatch_context),
            default_scope,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        )?;
        if default_mode == SignatureDefaultMode::KeepAuthored {
            DeclarationValue::Initializer(default.id())
        } else {
            let default = fold_signature_default(
                default,
                expression_context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
            )
            .map_err(|error| signature_member_error_with_span(error, member))?;
            DeclarationValue::Default(default)
        }
    };

    Ok(Declaration {
        id: member.id,
        type_id,
        type_syntax: Some(type_annotation.clone()),
        value_mode: member.value_mode,
        value,
        binding_span: member_span,
        config_contract: None,
    })
}

/// Diagnose receiving slots only: nested signatures cannot reach lowering independently.
pub(crate) fn deferred_callback_slots(
    members: &[SignatureMemberSyntax],
    diagnostics: &mut crate::compiler_frontend::compiler_messages::DiagnosticBag,
) {
    for member in members {
        match &member.kind {
            SignatureMemberKind::Callback(_) => {
                diagnostics.push(deferred_callback_slot(member.span))
            }
            SignatureMemberKind::DeclaredType(_) => {}
            SignatureMemberKind::Inline(child) => {
                deferred_callback_slots(&child.fields, diagnostics);
                for variant in &child.variants {
                    deferred_callback_slots(&variant.fields, diagnostics);
                }
            }
        }
    }
}

/// Report callback parameters that a function or trait requirement can't declare.
///
/// A retained callback could outlive its captures, and nothing checks that yet.
pub(crate) fn unsupported_callback_parameters(
    members: &[SignatureMemberSyntax],
    diagnostics: &mut crate::compiler_frontend::compiler_messages::DiagnosticBag,
) {
    for member in members {
        let SignatureMemberKind::Callback(slot) = &member.kind else {
            deferred_callback_slots(std::slice::from_ref(member), diagnostics);
            continue;
        };
        if slot.retention.is_some() {
            diagnostics.push(deferred_callback_slot(member.span));
        } else {
            unsupported_callback_parameters(&slot.parameters, diagnostics);
        }
    }
}

fn deferred_callback_slot(span: Option<SourceSpan>) -> DiagnosticDraft {
    names_declarations::deferred_feature_reason(DeferredFeatureReason::CallbackSlot, span)
}

/// Coerce a default at its declared boundary; access belongs to the parameter contract.
fn normalise_resolved_signature_default(
    expression: OwnedExpr,
    declared_type_id: TypeId,
    expression_builder: &mut AstExpressionBuilder,
    type_interner: &AstTypeInterner<'_>,
    member: &SignatureMemberSyntax,
    mismatch_context: TypeMismatchContext,
) -> SignatureResult<OwnedExpr> {
    let value = coerce_expression_to_explicit_type_boundary(
        expression,
        declared_type_id,
        type_interner.environment(),
        mismatch_context,
        expression_builder,
    )
    .map_err(|error| {
        let error = match error {
            ExpressionConstructionFailure::Diagnostic(diagnostic) => diagnostic.into(),
            ExpressionConstructionFailure::Invariant(error) => error.into(),
        };
        signature_member_error_with_span(error, member)
    })?;
    Ok(value)
}

/// Complete compile-time defaults before a callable or constructor contract retains them.
pub(crate) fn fold_signature_default(
    expression: OwnedExpr,
    scope: &ScopeContext,
    type_interner: &AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
) -> SignatureResult<ConstValueId> {
    let folded = fold_constant_content(
        expression.id(),
        expression_builder,
        const_values,
        FoldServices::new(
            string_table,
            Some(scope),
            Some(scope.external_package_registry.as_ref()),
        ),
        type_interner.environment(),
    )
    .map_err(|error| match error {
        ConstantFoldError::Diagnostic(diagnostic)
        | ConstantFoldError::NumericFailure(diagnostic) => {
            ExpressionParseError::Diagnostic(diagnostic)
        }
        ConstantFoldError::Budget(exhaustion) => {
            ExpressionParseError::Diagnostic(exhaustion.into_diagnostic())
        }
        ConstantFoldError::Infrastructure(error) => ExpressionParseError::Infrastructure(error),
    })?;
    let expression = match folded {
        ConstantFoldOutcome::Folded(root) | ConstantFoldOutcome::NotConstant(root) => root,
        ConstantFoldOutcome::Refused { reason, .. } => {
            return Err(reason.into_draft().into());
        }
    };
    fn validate_default(
        expression: ExpressionView<'_>,
        scope: &ScopeContext,
        expressions: &AstExpressionBuilder,
        constants: &ConstValueStore,
    ) -> SignatureResult<()> {
        StoredTemplateUse::ORDINARY.validate_expression(
            expression.id(),
            scope,
            expressions,
            constants,
            expression.span(),
        )?;
        if let ExpressionOperationView::Reference(path) = expression.operation() {
            if constants.value_for_path(&path).is_none() {
                return Err(choices_control_flow::compile_time_evaluation_error(
                    CompileTimeEvaluationErrorReason::ConstantInitializerNotFoldable,
                    None,
                    expression.span(),
                )
                .into());
            }
        } else {
            match expression.operation() {
                ExpressionOperationView::Template(_)
                | ExpressionOperationView::Constant(_)
                | ExpressionOperationView::Collection(_)
                | ExpressionOperationView::Struct { .. }
                | ExpressionOperationView::Choice { .. }
                | ExpressionOperationView::Range { .. }
                | ExpressionOperationView::Coerce { .. } => {}
                _ => {
                    return Err(choices_control_flow::compile_time_evaluation_error(
                        CompileTimeEvaluationErrorReason::ConstantInitializerNotFoldable,
                        None,
                        expression.span(),
                    )
                    .into());
                }
            }
        }
        let mut result = Ok(());
        expression.visit_children(|child| {
            if result.is_ok() {
                result = validate_default(child, scope, expressions, constants);
            }
        });
        result
    }
    validate_default(
        expression_builder.view(expression)?,
        scope,
        expression_builder,
        const_values,
    )?;
    resolve_const_expression_content(
        expression,
        expression_builder,
        const_values,
        type_interner.environment(),
        scope,
        string_table,
    )
    .map_err(|error| match error {
        ConstValueStoreError::Diagnostic(diagnostic) => {
            ExpressionParseError::Diagnostic(diagnostic)
        }
        ConstValueStoreError::Infrastructure(error) => ExpressionParseError::Infrastructure(error),
    })
}

/// Attach the authored member-name anchor to an AST diagnostic while its declaring source
/// identity is still available through the active scope.
///
/// Source-authored spans are retained directly; nested consumers can refine the exact range.
pub(crate) fn signature_member_error_with_span(
    error: ExpressionParseError,
    member: &SignatureMemberSyntax,
) -> ExpressionParseError {
    let member_span = member.span;
    let attach_member_span = |mut diagnostic: DiagnosticDraft| {
        if diagnostic.primary_span().is_none() {
            diagnostic.set_primary_span(member_span);
        } else if !diagnostic.has_label_at(member_span) {
            diagnostic = diagnostic.with_label(member_span, None);
        }
        diagnostic
    };

    match error {
        ExpressionParseError::Diagnostic(diagnostic) => {
            ExpressionParseError::Diagnostic(attach_member_span(diagnostic))
        }
        ExpressionParseError::NonConstantReferenceInConstant(diagnostic) => {
            ExpressionParseError::NonConstantReferenceInConstant(attach_member_span(diagnostic))
        }
        error => error,
    }
}

/// Resolve a parsed type annotation inside a function-style signature.
///
/// WHAT: builds the AST type-resolution context from the active `ScopeContext`.
/// WHY: parameters, struct/choice member shells, and explicit return slots all share
///      the same fixed-capacity folding rules and alias visibility model.
fn resolve_signature_type_annotation(
    type_annotation: &ParsedTypeRef,
    span: Option<SourceSpan>,
    expression_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    const_values: &ConstValueStore,
    string_table: &mut StringTable,
) -> SignatureTypeResolutionResult {
    let mut type_resolution_context =
        TypeResolutionContext::from_inputs(TypeResolutionContextInputs {
            declaration_table: &expression_context.top_level_declarations,
            visible_declaration_ids: expression_context.visible_declaration_ids.as_ref(),
            visible_external_symbols: expression_context
                .file_visibility
                .as_ref()
                .map(|fv| &fv.visible_external_symbols),
            visible_source_bindings: expression_context
                .file_visibility
                .as_ref()
                .map(|fv| &fv.visible_source_names),
            visible_type_aliases: expression_context
                .file_visibility
                .as_ref()
                .map(|fv| &fv.visible_type_alias_names),
            resolved_type_aliases: expression_context.resolved_type_aliases.as_deref(),
            generic_declarations_by_path: expression_context
                .generic_declarations_by_path
                .as_deref(),
            type_environment: type_interner.environment_mut_for_derived_types(),
            const_values,
            visible_namespace_records: expression_context
                .file_visibility
                .as_ref()
                .map(|fv| &fv.visible_namespace_records),
            trait_environment: expression_context.trait_environment_override.as_deref(),
            trait_evidence_environment: None,
            visible_trait_names: expression_context
                .file_visibility
                .as_ref()
                .map(|fv| &fv.visible_trait_names),
        })
        .with_active_generic_type_context(expression_context.active_generic_type_context())
        .skip_unknown_type_name_candidates();
    let mut failure_kind = TypeResolutionFailureKind::Other;

    match resolve_parsed_type_annotation_with_failure_kind(
        type_annotation,
        span,
        &mut type_resolution_context,
        string_table,
        Some(expression_context),
        &mut failure_kind,
    ) {
        Ok(annotation) => Ok((annotation, failure_kind)),
        Err(diagnostic) => Err(SignatureTypeResolutionFailure {
            diagnostic,
            failure_kind,
        }),
    }
}

fn should_fallback_signature_type(
    failure_kind: TypeResolutionFailureKind,
    fallback_policy: SignatureTypeFallbackPolicy,
) -> bool {
    match failure_kind {
        TypeResolutionFailureKind::UnknownTypeName => true,
        TypeResolutionFailureKind::CapacityNotConstant => matches!(
            fallback_policy,
            SignatureTypeFallbackPolicy::AllowUnresolvedCapacity
        ),
        TypeResolutionFailureKind::Other => false,
    }
}

/// Resolve any useful partial semantic shape after the authored annotation failed with a
/// deferrable diagnostic, while its syntax stays retained for the later strict pass.
///
/// Unknown nominal names have no TypeId yet. A collection with an unresolved capacity still has
/// a useful element type, so use its growable shape for shell/default parsing and let the later
/// strict pass resolve the authored capacity. The caller has already resolved `type_annotation`
/// in this context, so only its collection element is worth resolving again.
fn resolve_signature_type_fallback(
    type_annotation: &ParsedTypeRef,
    span: Option<SourceSpan>,
    expression_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    const_values: &ConstValueStore,
    string_table: &mut StringTable,
    fallback_policy: SignatureTypeFallbackPolicy,
) -> SignatureResult<Option<TypeId>> {
    let ParsedTypeRef::Collection { element, .. } = type_annotation else {
        return Ok(None);
    };
    let element_type_id = match resolve_signature_type_annotation(
        element,
        span,
        expression_context,
        type_interner,
        const_values,
        string_table,
    ) {
        Ok((_, failure_kind)) if should_fallback_signature_type(failure_kind, fallback_policy) => {
            resolve_signature_type_fallback(
                element,
                span,
                expression_context,
                type_interner,
                const_values,
                string_table,
                fallback_policy,
            )?
        }
        Ok((annotation, _)) => annotation.type_id,
        Err(failure) if should_fallback_signature_type(failure.failure_kind, fallback_policy) => {
            resolve_signature_type_fallback(
                element,
                span,
                expression_context,
                type_interner,
                const_values,
                string_table,
                fallback_policy,
            )?
        }
        Err(failure) => return Err(failure.diagnostic.into()),
    };
    let Some(element_type_id) = element_type_id else {
        return Ok(None);
    };
    Ok(Some(
        type_interner
            .environment_mut_for_derived_types()
            .intern_collection(element_type_id, None),
    ))
}

/// Parse the default-value expression for a single signature parameter.
#[allow(
    clippy::too_many_arguments,
    reason = "default parsing keeps the member, owner, type, scope and mutable state as separate inputs"
)]
pub(crate) fn parse_signature_default_expression(
    member: &SignatureMemberSyntax,
    source_owner: &AstCursor,
    type_id: TypeId,
    receiving_boundary: Option<TypeMismatchContext>,
    expression_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> SignatureResult<OwnedExpr> {
    let mut parameter_context = expression_context.to_owned();
    parameter_context.expected_result_type_ids = vec![type_id];
    let complete_here =
        parameter_context.has_const_functions() && !parameter_context.retains_required_calls();
    if complete_here {
        parameter_context.retain_declaration_calls();
    }

    let mut expected_type = parse_expectation_for_type_id(type_id, type_interner.environment());
    let mut cast_target_context = cast_target_context_for_type_id(
        type_id,
        type_interner.environment(),
        string_table,
        &*path_fork,
    );
    let default = member.default.ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "signature default expression range was unexpectedly empty",
        )
    })?;
    let mut expression_stream = source_owner.signature_default_cursor(default)?;

    let resources = ExpressionParseResources {
        token_stream: &mut expression_stream,
        scope_context: &parameter_context,
        type_interner,
        expression_builder,
        const_values,
        expected_type: &mut expected_type,
        cast_target_context: &mut cast_target_context,
        value_mode: &member.value_mode,
        string_table,
        path_fork,
    };
    // A default is complete at its declaration, so no caller can type its numbers later.
    let parsed = parse_independent_operand(resources, |resources| {
        create_expression_with_trailing_newline_policy(
            ExpressionParseInput::new(
                resources,
                ExpressionTrailingPolicy {
                    consume_closing_parenthesis: false,
                    skip_trailing_newlines: true,
                    allow_boundary_catch: true,
                    allow_expected_result_evidence: true,
                },
            )
            .with_numeric_deferral_owner(),
        )
    })
    .map_err(|error| signature_member_error_with_span(error, member))?;
    let parsed = if complete_here
        && crate::compiler_frontend::ast::const_values::required_calls::has_deferred_required_call(
            parsed.id(),
            expression_builder,
            &parameter_context,
        )? {
        crate::compiler_frontend::ast::expressions::eval_expression::complete_required_const_calls(
            &parameter_context,
            parsed,
            type_interner.environment(),
            expression_builder,
            const_values,
            string_table,
            path_fork,
        )
        .map_err(|error| signature_member_error_with_span(error.into(), member))?
    } else {
        parsed
    };
    if let Some(context) = receiving_boundary {
        normalise_resolved_signature_default(
            parsed,
            type_id,
            expression_builder,
            type_interner,
            member,
            context,
        )
    } else {
        Ok(parsed)
    }
}

#[cfg(test)]
#[path = "tests/function_parsing_tests.rs"]
mod function_parsing_tests;
