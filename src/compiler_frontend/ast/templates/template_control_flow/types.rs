//! Data shapes for structured template control flow.
//!
//! These shared types are used by the parser, TIR, folding, validation and
//! runtime handoff paths. Control-flow structure itself is owned by TIR
//! `Conditional` and `Loop` nodes; these types carry only the selector, header,
//! parser inputs and validation modes that multiple stages genuinely share.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::{Declaration, LoopBindings, RangeLoopSpec};
use crate::compiler_frontend::ast::const_values::store::{
    ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_kind::Operator;
use crate::compiler_frontend::ast::expressions::expression_rpn::{
    ResolvedComparisonOperation, ResolvedOperation, ResolvedOperationKind,
};
use crate::compiler_frontend::ast::expressions::expression_store::ExprId;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionConstructionFailure, ExpressionOperationView, ExpressionView,
    OwnedExpr,
};
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredArmPattern, DeferredNumericExpression, DeferredRangeHeader, NumericBindingId,
    NumericConstructionDomainId, StatementExpression,
};
use crate::compiler_frontend::ast::statements::match_patterns::MatchPattern;
use crate::compiler_frontend::ast::templates::template::SlotKey;
use crate::compiler_frontend::ast::templates::tir::TirSlotLoopSource;
use crate::compiler_frontend::ast::templates::tir::{ConstructionOutput, TemplateIrNodeId};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::numeric_operators::comparison_domain;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::folded_template::{
    BindingRead, LocalBindingField, LocalLeaves, SlotValue,
};
use crate::compiler_frontend::folded_value::resolve_const_value;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use std::num::NonZeroI64;
/// Supported template branch selectors.
#[derive(Clone, Debug)]
pub(crate) enum TemplateBranchSelector {
    Bool(ExprId),
    Pattern {
        scrutinee: ExprId,
        pattern: Box<MatchPattern>,
    },
}

impl TemplateBranchSelector {
    /// Returns the expression used to determine whether this selector matches.
    pub(crate) fn condition_expression(&self) -> ExprId {
        match self {
            Self::Bool(expression) => *expression,
            Self::Pattern { scrutinee, .. } => *scrutinee,
        }
    }
}

/// Supported template loop headers.
#[derive(Clone, Debug)]
pub(crate) enum TemplateLoopHeader {
    Conditional {
        condition: ExprId,
    },
    Range {
        bindings: Box<LoopBindings>,
        range: Box<RangeLoopSpec>,
    },
    Collection {
        bindings: Box<LoopBindings>,
        iterable: ExprId,
        /// The optional independent signed step, evaluated once after the source and its length.
        step: Option<ExprId>,
    },
    /// A slot-driven loop whose ordered source is a TIR child construction.
    ///
    /// The shared header keeps only the ordinary bindings. TIR owns the source child and
    /// resolved collection type, and runtime handoff converts this into an owned loop source.
    SlotCollection {
        bindings: Box<LoopBindings>,
    },
}

/// Loop header handoff from the suffix parser to body construction.
///
/// WHAT: a concrete header, or a boolean condition whose numeric fragment is still retained.
/// WHY: a template `loop` suffix parses its body before the loop node exists, and a condition
///      that still references a pending numeric origin has no selected type yet, so the loop node
///      cannot be built at parse time. The retained case carries the fragment and the owning
///      numeric body domain, and body construction records a payload-free position that
///      body-root completion installs the completed `Loop` node into.
#[derive(Clone, Debug)]
pub(crate) enum TemplateLoopHeaderDraft {
    /// Condition built, range, or collection header.
    Concrete(TemplateLoopHeader),

    /// Boolean condition retained until body-root numeric completion selects its origin's type.
    RetainedCondition {
        /// Numeric body domain the fragment was raised in; its body root owns completion.
        domain: NumericConstructionDomainId,
        /// Retained fragment and its receiving metadata.
        deferred: Box<DeferredNumericExpression>,
    },

    /// Range header whose operands complete at the owning body root.
    ///
    /// WHY: the header's exact domain is a forward result of its bounds' selected types, so a
    ///      header with a retained bound keeps its authored form until the owning body root owns
    ///      every permitted use. The producer's own deferred shapes travel verbatim:
    ///      `Unbound` completes its own operand slots through template intake records, while
    ///      `Bound` belongs to a retained counter row that resolves before the loop construct, so
    ///      the counter's finished spec and declaration install the header instead.
    RetainedRange {
        /// Numeric body domain whose root owns completion.
        domain: NumericConstructionDomainId,
        /// Producer-owned deferred range header (retained counter, or the authored operand slots).
        header: Box<DeferredRangeHeader>,
    },

    /// Slot loop whose key, type and bindings parsed and whose source child is in the TIR store.
    SlotCollection {
        bindings: Box<LoopBindings>,
        step: NonZeroI64,
        step_provenance: SyntheticInterfaceProvenance,
        key: SlotKey,
        source: TemplateIrNodeId,
        output: ConstructionOutput,
    },

    /// Collection header whose iterable or step still reaches a pending numeric origin.
    ///
    /// WHY: the callee's returned collection type is known, so the loop bindings are final at parse
    ///      time, but the iterable or step expression cannot be built until the body root selects
    ///      its origin's single static type. The bindings and both authored slots travel with the
    ///      position instead of being re-derived from the fragment later.
    ///      A pending numeric collection item is declared by the body root from the source's
    ///      completed element type, before this header completes.
    RetainedCollection {
        /// Numeric body domain whose root owns completion.
        domain: NumericConstructionDomainId,
        /// Concrete loop bindings from the callee's known return metadata.
        bindings: Box<LoopBindings>,
        /// Pending numeric item; the body root declares it before this header completes.
        pending_item: Option<NumericBindingId>,
        /// The source, built or retained.
        iterable: StatementExpression,
        /// The optional step, built or retained.
        step: Option<StatementExpression>,
        /// The authored `by` marker span, present exactly when the header parsed a step.
        ///
        /// WHY: a completed `Bool` source is the conditional loop whose step diagnostic belongs
        ///      at the marker, and only the header parse knows that position.
        step_marker_span: Option<SourceSpan>,
    },
}

/// Branch selector handoff from the suffic parser to body construction.
///
/// WHAT: a concrete selector, or a selector whose retaining expression is a retained numeric
///       fragment.
/// WHY: a branch's selector type is selected at the body root, so a template `if` suffix whose
///      condition or pattern subject still references a pending numeric origin cannot build the
///      conditional node at parse time even though the body must still parse under its binding
///      scope.
// `Concrete` is the common conditional path, moved once into `TemplateIfBodyParseInput`, which is
// already boxed in `TemplateBodyParseMode::If`. Boxing `Concrete` would add a second heap
// allocation to every built conditional head; the retained variants already box their payloads.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum TemplateBranchSelectorDraft {
    /// Condition or subject built, pattern (if any) final.
    Concrete(TemplateBranchSelector),

    /// Boolean condition retained until body-root numeric completion selects its origin's type.
    RetainedBool {
        /// Numeric body domain the fragment was raised in; its body root owns completion.
        domain: NumericConstructionDomainId,
        /// Retained fragment and its receiving metadata.
        deferred: Box<DeferredNumericExpression>,
    },

    /// Pattern subject retained until body-root numeric completion; the deferred
    /// pattern travels with the position and finishes against the completed subject there.
    RetainedPattern {
        /// Numeric body domain the fragment was raised in; its body root owns completion.
        domain: NumericConstructionDomainId,
        /// Retained fragment and its receiving metadata.
        deferred: Box<DeferredNumericExpression>,
        /// The body root resolves the pattern against the completed subject.
        pattern: Box<DeferredArmPattern>,
    },
}

/// Body parser mode selected by the template head.
///
/// Template heads build this handoff, then body parsing consumes the selected
/// body and constructs the matching TIR control-flow node.
#[derive(Clone)]
pub(crate) enum TemplateBodyParseMode<S = ScopeContext> {
    Normal,
    If(Box<TemplateIfBodyParseInput<S>>),
    Loop(Box<TemplateLoopBodyParseInput<S>>),
}

impl<S> TemplateBodyParseMode<S> {
    pub(in crate::compiler_frontend::ast::templates) fn map_scope<T>(
        self,
        map: impl FnOnce(S) -> T,
    ) -> TemplateBodyParseMode<T> {
        match self {
            Self::Normal => TemplateBodyParseMode::Normal,
            Self::If(input) => TemplateBodyParseMode::If(Box::new(TemplateIfBodyParseInput {
                selector: input.selector,
                then_context: map(input.then_context),
                slot_predicate: input.slot_predicate,
                span: input.span,
            })),
            Self::Loop(input) => {
                TemplateBodyParseMode::Loop(Box::new(TemplateLoopBodyParseInput {
                    header: input.header,
                    body_context: map(input.body_context),
                    span: input.span,
                }))
            }
        }
    }
}

/// Selects the post-parse validation rules for structured template control flow.
///
/// Runtime-capable templates may carry AST-prepared runtime slot application
/// plans, but unresolved helper artifacts that escape routing/composition are
/// invalid before HIR. Const-required templates use stricter foldability
/// validation instead, which lets compile-time helper templates keep slot
/// structure until a parent template composes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TemplateControlFlowValidationMode {
    RuntimeCapable,
    ConstRequired,
}

/// The direct test a value predicate or capture body applies to one lexical slot binding.
///
/// Present captures carry their binding locally and only their payload type once published.
/// Equality tests carry an expression until the constant is completed.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum BindingTest<C, V, T> {
    /// The Boolean binding itself, or its negation.
    Is(bool),
    /// `is` or `is not` against a constant. `true`, `false` and `none` are constants too.
    Equals {
        value: V,
        negated: bool,
    },
    /// A choice pattern with no captures tests only the discriminant.
    ChoiceTag(T),
    Present(C),
}

impl<C, V, T> BindingTest<C, V, T> {
    pub(crate) fn try_map<D, W, U, E>(
        &self,
        capture: impl FnOnce(&C) -> Result<D, E>,
        constant: impl FnOnce(&V) -> Result<W, E>,
        choice_tag: impl FnOnce(&T) -> Result<U, E>,
    ) -> Result<BindingTest<D, W, U>, E> {
        Ok(match self {
            Self::Is(value) => BindingTest::Is(*value),
            Self::Equals { value, negated } => BindingTest::Equals {
                value: constant(value)?,
                negated: *negated,
            },
            Self::ChoiceTag(tag) => BindingTest::ChoiceTag(choice_tag(tag)?),
            Self::Present(present) => BindingTest::Present(capture(present)?),
        })
    }

    /// The constant this test compares with.
    pub(crate) fn constant(&self) -> Option<&V> {
        match self {
            Self::Equals { value, .. } => Some(value),
            Self::Is(_) | Self::ChoiceTag(_) | Self::Present(_) => None,
        }
    }
}

/// A capture's binding and payload type before publication.
pub(crate) type LocalCapture = (PathId, TypeId);

pub(crate) type LocalBindingTest =
    BindingTest<LocalCapture, SlotValue<LocalLeaves>, ChoiceTag<TypeId, usize>>;

/// A test as a selector spells it, before its compared constant is completed.
pub(crate) type AuthoredBindingTest = BindingTest<LocalCapture, ExprId, ChoiceTag<TypeId, usize>>;

/// A variant selected relative to its exact nominal type. Publication replaces the local index
/// with the variant's stable name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ChoiceTag<T, V> {
    pub(crate) type_id: T,
    pub(crate) variant: V,
}

/// Reads the constant leaf of a completed constant operand.
pub(crate) fn constant_leaf(
    view: ExpressionView<'_>,
    value: ConstValueId,
    const_values: &ConstValueStore,
) -> Result<SlotValue<LocalLeaves>, InfrastructureFailure> {
    let (_, _, mut provenance) = resolve_const_value(const_values, value)?;
    if let Some(facts) = view.occurrence_facts() {
        provenance.merge(&facts.provenance);
    }
    Ok(SlotValue {
        type_id: view.value_type_id()?,
        value,
        provenance,
    })
}

impl TemplateBranchSelector {
    /// Builds the selection which applies `test` to the binding `subject`.
    pub(crate) fn for_binding_test(
        test: LocalBindingTest,
        subject: OwnedExpr,
        subject_type: TypeId,
        span: Option<SourceSpan>,
        expressions: &mut AstExpressionBuilder,
        const_values: &mut ConstValueStore,
    ) -> Result<Self, ExpressionConstructionFailure> {
        let (constant, constant_type, operator) = match test {
            BindingTest::ChoiceTag(ChoiceTag { type_id, variant }) => {
                if subject_type != type_id {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "A slot choice test was rebuilt for a different nominal type.",
                    )
                    .into());
                }
                return Ok(Self::Pattern {
                    scrutinee: subject.id(),
                    pattern: Box::new(MatchPattern::Custom {
                        tag: Some(variant),
                        captures: Vec::new(),
                        span,
                    }),
                });
            }
            BindingTest::Present((binding_path, inner_type_id)) => {
                return Ok(Self::Pattern {
                    scrutinee: subject.id(),
                    pattern: Box::new(MatchPattern::OptionPresentCapture {
                        binding_path,
                        inner_type_id,
                        mutable: false,
                        span,
                        binding_span: span,
                    }),
                });
            }
            // Keep the authored shape, so a rebuilt selection reads back as the same test.
            // An optional subject still compares with its payload below.
            BindingTest::Is(true) if subject_type == builtin_type_ids::BOOL => {
                return Ok(Self::Bool(subject.id()));
            }
            BindingTest::Is(false) if subject_type == builtin_type_ids::BOOL => {
                let negation = ResolvedOperation {
                    operator: Operator::Not,
                    span,
                    result_type: builtin_type_ids::BOOL,
                    left_type: subject_type,
                    right_type: None,
                    kind: ResolvedOperationKind::NonNumeric,
                    failure: None,
                };
                let condition = expressions.resolved_operation(
                    subject,
                    None,
                    negation,
                    ValueMode::ImmutableOwned,
                )?;
                return Ok(Self::Bool(condition.id()));
            }
            BindingTest::Is(value) => (
                expressions.bool(const_values, value, span, ValueMode::ImmutableOwned)?,
                builtin_type_ids::BOOL,
                Operator::Equality,
            ),
            BindingTest::Equals { value, negated } => {
                // `none` takes the type of whatever binding it is compared with.
                let constant_type = if matches!(
                    const_values.payload(value.value),
                    Some(ConstValuePayload::OptionNone)
                ) {
                    subject_type
                } else {
                    value.type_id
                };
                (
                    expressions.constant(
                        value.value,
                        constant_type,
                        span,
                        ValueMode::ImmutableOwned,
                    )?,
                    constant_type,
                    if negated {
                        Operator::NotEqual
                    } else {
                        Operator::Equality
                    },
                )
            }
        };
        let equality = ResolvedOperation {
            operator,
            span,
            result_type: builtin_type_ids::BOOL,
            left_type: subject_type,
            right_type: Some(constant_type),
            kind: equality_kind(
                subject_type,
                constant_type,
                constant.id(),
                expressions,
                const_values,
            )?,
            failure: None,
        };
        let condition = expressions.resolved_operation(
            subject,
            Some(constant),
            equality,
            ValueMode::ImmutableOwned,
        )?;
        Ok(Self::Bool(condition.id()))
    }

    /// Reads a selection which tests one binding directly: a Boolean, a constant comparison,
    /// a choice tag or a present capture.
    ///
    /// `condition` is this selector's effective condition or scrutinee.
    pub(crate) fn binding_test(
        &self,
        condition: ExprId,
        expressions: &AstExpressionBuilder,
        const_values: &ConstValueStore,
    ) -> Result<Option<(BindingProjection, AuthoredBindingTest)>, InfrastructureFailure> {
        fn uncoerced(mut view: ExpressionView<'_>) -> ExpressionView<'_> {
            while let ExpressionOperationView::Coerce { value, .. } = view.operation() {
                view = value;
            }
            view
        }
        let authored = expressions.view(condition)?;
        let mut condition = uncoerced(authored);
        if let Self::Pattern { pattern, .. } = self {
            let test = match pattern.as_ref() {
                MatchPattern::OptionPresentCapture {
                    binding_path,
                    inner_type_id,
                    ..
                } => BindingTest::Present((*binding_path, *inner_type_id)),
                MatchPattern::Custom {
                    tag: Some(tag),
                    captures,
                    ..
                } if captures.is_empty() => BindingTest::ChoiceTag(ChoiceTag {
                    type_id: authored.value_type_id()?,
                    variant: *tag,
                }),
                _ => return Ok(None),
            };
            return Ok(binding_projection(authored)?.map(|read| (read, test)));
        }
        let mut negated = false;
        while let ExpressionOperationView::LogicalNot { operand } = condition.operation() {
            negated = !negated;
            condition = uncoerced(operand);
        }
        let (left, right, operator) = match condition.operation() {
            ExpressionOperationView::Reference(_) | ExpressionOperationView::FieldAccess { .. } => {
                return Ok(
                    binding_projection(condition)?.map(|read| (read, BindingTest::Is(!negated)))
                );
            }
            ExpressionOperationView::Compare { left, right, facts }
                if matches!(facts.operator, Operator::Equality | Operator::NotEqual) =>
            {
                (left, right, &facts.operator)
            }
            _ => return Ok(None),
        };
        let is_constant = |view| is_constant_operand(view, const_values);
        let (subject_view, constant_view) = match (is_constant(left), is_constant(right)) {
            (false, true) => (left, right),
            (true, false) => (right, left),
            _ => return Ok(None),
        };
        let Some(read) = binding_projection(subject_view)? else {
            return Ok(None);
        };
        let constant_view = uncoerced(constant_view);
        // A rebuilt test compares values of one type, or an option with its payload.
        let constant = match constant_view.operation() {
            ExpressionOperationView::Constant(value) => Some(value),
            ExpressionOperationView::Reference(path) => const_values.value_for_path(&path),
            _ => None,
        };
        let comparable = constant_view.value_type_id()? == subject_view.value_type_id()?
            || matches!(
                constant.and_then(|value| const_values.payload(value)),
                Some(ConstValuePayload::Bool(_) | ConstValuePayload::OptionNone)
            );
        if !comparable {
            return Ok(None);
        }
        Ok(Some((
            read,
            BindingTest::Equals {
                value: constant_view.id(),
                negated: negated != (*operator == Operator::NotEqual),
            },
        )))
    }
}

/// Whether `view` is a constant, or a record or choice built only from constants.
fn is_constant_operand(view: ExpressionView<'_>, const_values: &ConstValueStore) -> bool {
    match view.operation() {
        ExpressionOperationView::Constant(_) => true,
        ExpressionOperationView::Reference(path) => const_values.value_for_path(&path).is_some(),
        ExpressionOperationView::Coerce { value, .. } => is_constant_operand(value, const_values),
        ExpressionOperationView::Struct { fields }
        | ExpressionOperationView::Choice { fields, .. } => fields
            .iter()
            .all(|field| is_constant_operand(field.value(), const_values)),
        _ => false,
    }
}

/// A read of one binding, whole or through common fields, before its level is known.
pub(crate) struct BindingProjection {
    pub(crate) subject: PathId,
    /// Outermost owner first. A promised field has no slot until specialisation,
    /// but validation still needs the binding root for read and predicate checks.
    pub(crate) fields: Box<[LocalBindingField]>,
    /// The type the read is coerced to, when it isn't the value's own.
    pub(crate) coerced: Option<TypeId>,
}

impl BindingProjection {
    pub(crate) fn at(self, level: u32) -> BindingRead<LocalLeaves> {
        BindingRead {
            level,
            fields: self.fields,
            coerced: self.coerced,
        }
    }
}

/// Recognises an optionally coerced chain of common-field reads rooted at a reference.
pub(crate) fn binding_projection(
    mut view: ExpressionView<'_>,
) -> Result<Option<BindingProjection>, InfrastructureFailure> {
    let mut coerced = None;
    while let ExpressionOperationView::Coerce { value, .. } = view.operation() {
        if coerced.is_none() {
            coerced = Some(view.value_type_id()?);
        }
        view = value;
    }
    let mut fields = Vec::new();
    while let ExpressionOperationView::FieldAccess {
        base,
        field,
        common_index,
    } = view.operation()
    {
        fields.push(match common_index {
            Some(index) => LocalBindingField::Common(index),
            None => LocalBindingField::Promised {
                name: field,
                type_id: view.value_type_id()?,
            },
        });
        view = base;
    }
    let ExpressionOperationView::Reference(subject) = view.operation() else {
        return Ok(None);
    };
    fields.reverse();
    Ok(Some(BindingProjection {
        subject,
        fields: fields.into_boxed_slice(),
        coerced,
    }))
}

/// The comparison facts equality needs: numbers of one type compare in their own domain.
fn equality_kind(
    subject_type: TypeId,
    constant_type: TypeId,
    constant: ExprId,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
) -> Result<ResolvedOperationKind, InfrastructureFailure> {
    let ExpressionOperationView::Constant(value) = expressions.view(constant)?.operation() else {
        return Ok(ResolvedOperationKind::NonNumeric);
    };
    let scalar = match const_values.payload(value) {
        Some(ConstValuePayload::FixedScalar(value)) if value.scalar() != FixedScalar::Byte => {
            NumericScalar::Fixed(value.scalar())
        }
        Some(ConstValuePayload::Number(value)) => NumericScalar::Number(value.scale()),
        _ => return Ok(ResolvedOperationKind::NonNumeric),
    };
    Ok(match comparison_domain(scalar, scalar) {
        Some(domain) if subject_type == constant_type => {
            ResolvedOperationKind::Comparison(ResolvedComparisonOperation {
                left_domain: scalar,
                right_domain: scalar,
                domain,
                left_conversion: None,
                right_conversion: None,
            })
        }
        _ => ResolvedOperationKind::NonNumeric,
    })
}

/// Parsed `if` suffix state needed by the body parser.
#[derive(Clone)]
pub(crate) struct TemplateIfBodyParseInput<S = ScopeContext> {
    pub(crate) selector: TemplateBranchSelectorDraft,
    pub(crate) then_context: S,
    pub(crate) span: Option<SourceSpan>,
    /// Set when the selection is a value predicate over one slot's lane.
    pub(crate) slot_predicate: Option<Box<SlotPredicate>>,
}

/// The hidden slot loop which gives a value predicate its item.
#[derive(Clone)]
pub(crate) struct SlotPredicate {
    pub(crate) item: Declaration,
    pub(crate) source: TirSlotLoopSource,
}

/// Parsed `loop` suffix state needed by the body parser.
#[derive(Clone)]
pub(crate) struct TemplateLoopBodyParseInput<S = ScopeContext> {
    pub(crate) header: TemplateLoopHeaderDraft,
    pub(crate) body_context: S,
    pub(crate) span: Option<SourceSpan>,
}
