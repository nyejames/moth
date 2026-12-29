//! Input bundle for the AST expression parser.
//!
//! Parsing explicitly reborrows the phase expression and constant owners alongside lexical,
//! canonical type and source services. Recursive entries share that domain; scopes never retain
//! a builder handle. Receiving hints and cast targets remain separate from trailing-token policy.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::field_access::StoredTemplateUse;
use crate::compiler_frontend::ast::generic_functions::GenericCallExpectedContext;
use crate::compiler_frontend::ast::numeric_known_shape::{KnownShape, KnownShapeId};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_messages::TypeMismatchContext;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::type_coercion::parse_context::{
    CastTargetContext, ExpectedType, is_numeric_literal_destination_type_id,
};
use crate::compiler_frontend::value_mode::ValueMode;

/// Policy that controls how the expression parser handles trailing tokens
/// such as closing delimiters and recovery boundaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExpressionTrailingPolicy {
    pub(crate) consume_closing_parenthesis: bool,
    pub(crate) skip_trailing_newlines: bool,
    /// `catch` is boundary-only. Nested expression parsers use this flag to keep
    /// function arguments, collection items, and parenthesized subexpressions
    /// from silently becoming recovery boundaries.
    pub(crate) allow_boundary_catch: bool,
    /// Whether the expression root can use the scope's receiving result types.
    /// A more immediate receiver can replace this policy with its own evidence.
    pub(crate) allow_expected_result_evidence: bool,
}

/// References shared by every expression parse mode.
///
/// Each entry borrows construction owners for its parsing interval. Nested parses reborrow these
/// resources and complete any expression escaping into TIR before installing its retained ID.
pub(crate) struct ExpressionParseResources<'a, 'env, 'tokens> {
    pub(crate) token_stream: &'a mut AstCursor<'tokens>,
    pub(crate) scope_context: &'a ScopeContext,
    pub(crate) type_interner: &'a mut AstTypeInterner<'env>,
    pub(crate) expression_builder: &'a mut AstExpressionBuilder,
    pub(crate) const_values: &'a mut ConstValueStore,
    pub(crate) expected_type: &'a mut ExpectedType,
    pub(crate) cast_target_context: &'a mut CastTargetContext,
    pub(crate) value_mode: &'a ValueMode,
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) path_fork: &'a mut PathInternerFork,
}

/// Unified input for the central expression parser.
///
/// WHAT: carries every piece of state the expression parser needs so the
///      implementation can operate on one named value instead of a long
///      argument list.
/// WHY: `ExpectedType` and `CastTargetContext` intentionally stay separate:
///      - `ExpectedType` is for context-sensitive literals (`none`, `[]`, `[->]`)
///        so the parser can resolve types that would otherwise be ambiguous.
///      - `CastTargetContext` is for explicit `cast` target boundaries
///        supplied by typed receivers; it does not affect ordinary literal
///        resolution and is intentionally independent of expected-type hints.
pub(crate) struct ExpressionParseInput<'a, 'env, 'tokens> {
    pub(crate) token_stream: &'a mut AstCursor<'tokens>,
    pub(crate) scope_context: &'a ScopeContext,
    pub(crate) type_interner: &'a mut AstTypeInterner<'env>,
    pub(crate) expression_builder: &'a mut AstExpressionBuilder,
    pub(crate) const_values: &'a mut ConstValueStore,
    pub(crate) expected_type: &'a mut ExpectedType,
    pub(crate) cast_target_context: &'a mut CastTargetContext,
    /// Construction shape for a concrete argument, field or structural insert.
    /// It does not supply numeric expression context or a cast target.
    pub(crate) construction_receiver: Option<crate::compiler_frontend::datatypes::ids::TypeId>,
    pub(crate) ordered_literal_receiver: Option<OrderedLiteralContext>,
    /// Only an entire open operand can exchange output evidence with the head.
    pub(crate) head_construction:
        Option<&'a crate::compiler_frontend::ast::templates::tir::TemplateConstructionContext>,
    pub(crate) structural_insert: Option<(
        crate::compiler_frontend::ast::templates::tir::StructuralInsertOperand,
        Option<&'a crate::compiler_frontend::ast::templates::tir::SlotIntakeCursor>,
    )>,
    pub(crate) value_mode: &'a ValueMode,
    pub(crate) trailing_policy: ExpressionTrailingPolicy,
    /// An explicit receiving decision, including `Some(None)` for a position that must not
    /// inherit result evidence from its enclosing scope.
    pub(super) generic_call_receiver: Option<GenericCallExpectedContext<'a>>,
    /// Stop a named-only value before an adjacent `name = value` entry so the shared list owner
    /// can report its missing comma.
    pub(crate) stop_at_named_entry: bool,
    /// Stop before a second adjacent operand so the directive boundary can name the malformed
    /// directive instead of reporting a missing operator.
    ///
    /// WHAT: only a directive operand sets this. The parse ends at the first token that would start
    ///       another operand while an operand already exists.
    /// WHY: juxtaposition inside an ordinary expression is an operator mistake, but juxtaposition
    ///      after a directive name is an extra directive operand, and only the directive parser
    ///      can report it with the directive's name and span.
    pub(crate) stop_at_adjacent_operand: bool,
    /// Whether this entry owns a numeric deferral for its complete fragment.
    ///
    /// WHAT: true when the caller can retain the position's whole ordered syntax (statement
    ///       positions, declaration initializers, assignment RHSs, return slots, conditions,
    ///       loop headers and arguments of a retaining source-call list).
    /// WHY: a nested entry that swallowed enclosing structure must raise a non-owning deferral,
    ///      so no consumer can mistake a sub-fragment for a whole statement.
    pub(crate) numeric_deferral_owner: bool,
    pub(crate) numeric_retention: NumericFragmentRetention,
    /// Only a whole structural contribution or constant initializer can retain an open helper.
    pub(crate) stored_template_use: StoredTemplateUse,
    /// The receiving boundary this expression position reports for its own result.
    ///
    /// WHAT: a semantic mismatch context used only when the evaluator compares this expression's
    ///       final result with its expected type.
    /// WHY: the boundary already knows whether the value feeds a declaration, assignment, return or
    ///      `catch` recovery. Nested operands keep their own contexts, so this never labels an
    ///      operator or argument error as a receiving-boundary error.
    pub(crate) mismatch_context: TypeMismatchContext,
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) path_fork: &'a mut PathInternerFork,
}

/// Which fragments to retain in addition to unfinished producers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NumericFragmentRetention {
    UnresolvedOnly,
    /// An inferred constant can receive numeric evidence from sibling elements,
    /// but no later use can constrain the initializer itself.
    InferredConstant,
    /// The entry itself can contribute a fixed result or wait for its siblings.
    ConstantElement,
    LiteralRecipe,
    AllPending,
}

/// A pending slot supplies the member shape, never a type selected by its entries.
#[derive(Clone, Copy, Debug)]
pub(crate) enum OrderedLiteralContext {
    Ready(OrderedLiteralReceiver),
    PendingMember(KnownShapeId),
    /// An innermost direct use can receive the width, but not another bracket.
    PendingScalar(KnownShapeId),
}

impl OrderedLiteralContext {
    /// A fresh row can store as a member or splice as a sequence of members.
    /// Only a collection member leaves another possible bracket level.
    pub(crate) fn pending_entry(
        scope: &ScopeContext,
        member: KnownShapeId,
    ) -> (KnownShapeId, Self) {
        match scope.numeric_state().shape(member) {
            KnownShape::Collection { element, .. } => (element, Self::PendingMember(element)),
            _ => (member, Self::PendingScalar(member)),
        }
    }

    pub(crate) fn accepts_bracket(&self) -> bool {
        !matches!(self, Self::PendingScalar(_))
    }
}

/// The possible types of a contribution, or of an entry while its collection is ambiguous.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OrderedLiteralReceiver {
    pub(crate) store: TypeId,
    pub(crate) splice: TypeId,
    /// Marks only the literal receiving context selected by named slot intake.
    pub(crate) named_slot: bool,
}

impl OrderedLiteralReceiver {
    /// An empty contribution stores one empty non-text collection member when
    /// possible. Scalar and `String` members splice the empty sequence instead,
    /// so `[]` contributes zero strings while `""` supplies one empty text.
    pub(crate) fn empty_collection_target(self, types: &TypeEnvironment) -> TypeId {
        if self.store != types.builtins().string && types.collection_shape(self.store).is_some() {
            self.store
        } else {
            self.splice
        }
    }
    pub(crate) fn numeric_literal_target(self, types: &TypeEnvironment) -> Option<TypeId> {
        self.unique_literal_target(|type_id| is_numeric_literal_destination_type_id(type_id, types))
    }

    pub(super) fn optional_literal_target(self, types: &TypeEnvironment) -> Option<TypeId> {
        self.unique_literal_target(|type_id| types.is_option(type_id))
    }

    fn unique_literal_target(self, matches: impl Fn(TypeId) -> bool) -> Option<TypeId> {
        match (matches(self.store), matches(self.splice)) {
            (true, false) => Some(self.store),
            (false, true) => Some(self.splice),
            _ => None,
        }
    }
}

impl<'a, 'env, 'tokens> ExpressionParseInput<'a, 'env, 'tokens> {
    /// Build an input with a fully custom trailing policy.
    ///
    /// WHAT: the low-level constructor used by the named helpers below.
    /// WHY: keeps field initialization in one place while the caller provides a
    ///      named resource bundle instead of another long argument list.
    pub(crate) fn new(
        resources: ExpressionParseResources<'a, 'env, 'tokens>,
        trailing_policy: ExpressionTrailingPolicy,
    ) -> Self {
        Self {
            token_stream: resources.token_stream,
            scope_context: resources.scope_context,
            type_interner: resources.type_interner,
            expression_builder: resources.expression_builder,
            const_values: resources.const_values,
            expected_type: resources.expected_type,
            cast_target_context: resources.cast_target_context,
            construction_receiver: None,
            ordered_literal_receiver: None,
            head_construction: None,
            structural_insert: None,
            value_mode: resources.value_mode,
            trailing_policy,
            generic_call_receiver: None,
            stop_at_named_entry: false,
            stop_at_adjacent_operand: false,
            numeric_deferral_owner: false,
            numeric_retention: NumericFragmentRetention::UnresolvedOnly,
            stored_template_use: StoredTemplateUse::ORDINARY,
            mismatch_context: TypeMismatchContext::General,
            string_table: resources.string_table,
            path_fork: resources.path_fork,
        }
    }

    /// Mark this entry as the owner of a numeric deferral for its complete fragment.
    ///
    /// WHAT: only the position that owned the whole expression syntax sets this, so nested
    ///       parses keep raising non-owning deferrals.
    pub(crate) fn with_numeric_deferral_owner(mut self) -> Self {
        self.numeric_deferral_owner = true;
        self
    }

    /// Mark this position as an eligible numeric origin boundary.
    ///
    /// WHAT: retains a fragment that contains any construction-only numeric item, including a
    ///       literal-only recipe with no unresolvable reference.
    /// WHY: retypeable literal arithmetic must reach the body root unresolved when a later exact
    ///      receiver may select its single static type.
    pub(crate) fn with_retained_pending_numeric_fragment(mut self) -> Self {
        self.numeric_retention = NumericFragmentRetention::AllPending;
        self
    }

    /// Mark the receiving boundary this expression position reports for its result.
    ///
    /// WHAT: the semantic context used when the evaluator rejects this expression's final result
    ///       against its expected type.
    /// WHY: nested parses build their own input, so a declaration or `catch` boundary context is
    ///      never inherited by an operand, argument or collection entry that has a more precise
    ///      owner.
    pub(crate) fn with_mismatch_context(mut self, mismatch_context: TypeMismatchContext) -> Self {
        self.mismatch_context = mismatch_context;
        self
    }

    /// Use the position's own receiving contract instead of the enclosing scope's results.
    pub(crate) fn with_generic_call_receiver(
        mut self,
        receiver: GenericCallExpectedContext<'a>,
    ) -> Self {
        self.generic_call_receiver = Some(receiver);
        self
    }

    /// Ordinary expression input: boundary catch and expected-result evidence
    /// are allowed only when the caller is not consuming a closing parenthesis.
    ///
    /// WHAT: normal receiver-boundary expression input for declarations,
    ///      assignments, returns, and other typed sites.
    pub(crate) fn ordinary(
        resources: ExpressionParseResources<'a, 'env, 'tokens>,
        consume_closing_parenthesis: bool,
    ) -> Self {
        Self::new(
            resources,
            ExpressionTrailingPolicy {
                consume_closing_parenthesis,
                skip_trailing_newlines: true,
                allow_boundary_catch: !consume_closing_parenthesis,
                allow_expected_result_evidence: !consume_closing_parenthesis,
            },
        )
    }

    /// Nested expression input: `catch` and expected-result evidence are both
    /// rejected, matching expression positions inside function arguments,
    /// collection items, and loop headers.
    pub(crate) fn without_boundary_catch(
        resources: ExpressionParseResources<'a, 'env, 'tokens>,
        consume_closing_parenthesis: bool,
    ) -> Self {
        Self::new(
            resources,
            ExpressionTrailingPolicy {
                consume_closing_parenthesis,
                skip_trailing_newlines: true,
                allow_boundary_catch: false,
                allow_expected_result_evidence: false,
            },
        )
    }

    /// Call-argument value input.
    ///
    /// WHAT: only the argument's own parameter can supply expected-result evidence;
    ///       `owns_numeric_deferral` marks the argument as the owner of its own complete fragment
    ///       exactly when its receiving list can retain a numeric deferral per argument.
    /// WHY: a retaining source-call argument list resumes each retained argument at the body root;
    ///      a nested parse inside the argument keeps raising a non-owning deferral, so a
    ///      sub-fragment is never mistaken for the whole argument value.
    pub(super) fn call_argument(
        resources: ExpressionParseResources<'a, 'env, 'tokens>,
        owns_numeric_deferral: bool,
        receiver: GenericCallExpectedContext<'a>,
    ) -> Self {
        let input =
            Self::without_boundary_catch(resources, false).with_generic_call_receiver(receiver);
        if owns_numeric_deferral {
            input.with_numeric_deferral_owner()
        } else {
            input
        }
    }

    /// Bounded expression input for stop-token parsing with boundary recovery
    /// allowed.
    ///
    /// WHAT: sets up the policy half of a `create_expression_until` call; the
    ///      stop tokens are supplied separately to the bounded parser.
    pub(crate) fn until(resources: ExpressionParseResources<'a, 'env, 'tokens>) -> Self {
        Self::new(
            resources,
            ExpressionTrailingPolicy {
                consume_closing_parenthesis: false,
                skip_trailing_newlines: true,
                allow_boundary_catch: true,
                allow_expected_result_evidence: true,
            },
        )
    }
}
