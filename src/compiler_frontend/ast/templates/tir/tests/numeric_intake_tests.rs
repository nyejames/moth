//! Retained numeric template intake lifecycle tests.
//! WHAT: drives store-side retention APIs using real body domains, preparing retained conditions
//!       and range positions through the shared render-unit owner before header completion.
//!       Inputs use real retained literal, range-counter and comparison recipes.
//! WHY: body-root completion pins domain-scoped intake and counter-header lookup, one-time
//!      installation at each position, recordless bound-range copy ownership, and the rule that
//!      range operand records name their exact slot and never install independently. Authored
//!      parses and end-to-end behavior are covered by template source tests and statement lanes.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use super::builder::TemplateIrBuilder;
use crate::compiler_frontend::ast::ast_nodes::{
    Declaration, DeclarationValue, LoopBindings, RangeEndKind, RangeLoopSpec,
};
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression::CollectionExpressionType;
use crate::compiler_frontend::ast::expressions::expression_kind::Operator;
use crate::compiler_frontend::ast::expressions::expression_rpn::ExpressionRpnItem;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, OwnedExpr,
};
use crate::compiler_frontend::ast::module_ast::scope_context::AuthoredBindingFacts;
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredExpressionSuffix, DeferredNumericExpression, DeferredRangeHeader, DeferredRangeSpec,
    NumericBindingId, NumericConstructionDomainId, NumericConstructionState, NumericFamily,
    NumericRecipe, RetainedRangeCounter, StatementExpression,
};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::styles::markdown::markdown_formatter;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, Style, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_control_flow::TemplateLoopHeader;
use crate::compiler_frontend::ast::templates::template_render_units::{
    ControlFlowRenderUnitRequest, prepare_control_flow_render_units,
};
use crate::compiler_frontend::ast::templates::tir::{
    NumericTemplateIntakePosition, RetainedNumericIntakeRole, TemplateConstructionContext,
    TemplateIrNode, TemplateIrNodeId, TemplateIrNodeKind, TemplateIrStore, TemplateIrSummary,
    TemplateTirPhase, TemplateViewContext, TirCopyState, copy_tir_subtree_with_active_slot_plan,
    format_tir_template, summarize_existing_root,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::{ContextKind, ScopeContext, TopLevelDeclarationTable};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::numeric_text::token::NumericLiteralToken;
use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::style_directives::{SourceConstraintSet, SourceDirectiveKind};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::type_coercion::compatibility::TypeCompatibilityCache;
use crate::compiler_frontend::type_coercion::parse_context::ExpectedType;
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

/// One test body domain and its module-shared TIR store. The string table and path fork stay alive
/// with the context so interned names, paths and captured literal tokens remain valid for the test.
struct IntakeBody {
    store: Rc<RefCell<TemplateIrStore>>,
    context: ScopeContext,
    string_table: StringTable,
    path_fork: PathInternerFork,
    expressions: AstExpressionBuilder,
    constants: ConstValueStore,
}

impl IntakeBody {
    fn new() -> Self {
        Self::with_store(Rc::new(RefCell::new(TemplateIrStore::new())))
    }

    fn with_store(store: Rc<RefCell<TemplateIrStore>>) -> Self {
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();

        let scope = path_fork
            .try_intern_portable_path("numeric_intake_tests.moth", &mut string_table)
            .expect("test path fits");

        // A runtime body owns its numeric domain; a constant context never does.
        let context = ScopeContext::new_for_tests(
            ContextKind::Function,
            scope,
            Rc::new(TopLevelDeclarationTable::new(vec![], &path_fork)),
            Arc::new(ExternalPackageRegistry::default()),
            0,
        )
        .with_template_ir_store(Rc::clone(&store));

        Self {
            store,
            context,
            string_table,
            path_fork,
            expressions: AstExpressionBuilder::new().unwrap(),
            constants: ConstValueStore::default(),
        }
    }

    fn construction(&self) -> TemplateConstructionContext {
        let mut construction = TemplateConstructionContext::new(Rc::clone(&self.store), None)
            .with_numeric_policy(self.context.numeric_policy.get());
        construction.set_output(super::super::ConstructionOutput::Text);
        construction
    }

    fn domain(&self) -> NumericConstructionDomainId {
        self.context.numeric_domain_id()
    }

    /// Declares one pending numeric binding in this body's live domain.
    ///
    /// WHAT: the binding's recipe is the real retained literal spelling of `3`, captured as a
    ///       pending numeric literal item exactly as the numeric capture path produces it.
    fn declare_pending_binding(&mut self, name: &str, literal: &str) -> NumericBindingId {
        let name = self.string_table.intern(name);
        let binding_path = self
            .path_fork
            .try_intern_components(&[name])
            .expect("test path fits")
            .to_owned();
        let literal_item = self.pending_literal_item(literal);

        self.context
            .declare_pending_numeric_binding(
                AuthoredBindingFacts {
                    name,
                    path: binding_path,
                    span: None,
                    binding_span: None,
                    value_mode: ValueMode::ImmutableOwned,
                    mutable: false,
                },
                NumericRecipe::Raw {
                    items: vec![literal_item],
                    family: NumericFamily::Whole,
                },
            )
            .expect("test pending binding allocation fits")
    }

    /// Declares one real pending range-counter binding in this body's live domain.
    fn declare_pending_range_counter(
        &mut self,
        name: &str,
        end_binding: NumericBindingId,
    ) -> NumericBindingId {
        let name = self.string_table.intern(name);
        let binding_path = self
            .path_fork
            .try_intern_components(&[name])
            .expect("test path fits")
            .to_owned();
        let range = DeferredRangeSpec {
            start: None,
            end: StatementExpression::Retained(self.pending_numeric_fragment(end_binding)),
            end_kind: RangeEndKind::Exclusive,
            step: None,
            span: None,
        };

        self.context
            .declare_pending_numeric_binding(
                AuthoredBindingFacts {
                    name,
                    path: binding_path,
                    span: None,
                    binding_span: None,
                    value_mode: ValueMode::ImmutableOwned,
                    mutable: false,
                },
                NumericRecipe::RangeCounter {
                    range: Box::new(range),
                },
            )
            .expect("test range-counter allocation fits")
    }

    /// The retained literal spelling of one authored numeral.
    fn pending_literal_item(&mut self, literal: &str) -> ExpressionRpnItem {
        ExpressionRpnItem::PendingNumericLiteral {
            token: NumericLiteralToken::test_new(literal, &mut self.string_table),
            span: None,
            value_mode: ValueMode::ImmutableOwned,
        }
    }

    /// The boolean comparison fragment `pending_value < 3`.
    fn pending_comparison_fragment(
        &mut self,
        binding: NumericBindingId,
    ) -> DeferredNumericExpression {
        let literal = self.pending_literal_item("3");

        DeferredNumericExpression {
            items: vec![
                ExpressionRpnItem::PendingNumericBinding {
                    binding,
                    span: None,
                    value_mode: ValueMode::ImmutableOwned,
                    is_copy: false,
                },
                literal,
                ExpressionRpnItem::Operator {
                    operator: Operator::LessThan,
                    span: None,
                    preceded_by_operand: true,
                },
            ],
            expected: ExpectedType::Infer,
            value_mode: ValueMode::ImmutableOwned,
            span: None,
            suffix: DeferredExpressionSuffix::None,
        }
    }

    /// The numeric fragment `pending_value`: a lone retained reference, which is the authored
    /// shape of a range operand that still awaits its selected type.
    fn pending_numeric_fragment(&self, binding: NumericBindingId) -> DeferredNumericExpression {
        DeferredNumericExpression {
            items: vec![ExpressionRpnItem::PendingNumericBinding {
                binding,
                span: None,
                value_mode: ValueMode::ImmutableOwned,
                is_copy: false,
            }],
            expected: ExpectedType::Infer,
            value_mode: ValueMode::ImmutableOwned,
            span: None,
            suffix: DeferredExpressionSuffix::None,
        }
    }

    fn empty_body_node(&self) -> TemplateIrNodeId {
        self.store.borrow_mut().push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence {
                children: Vec::new(),
            },
            None,
        ))
    }
}

fn bool_expression(
    expressions: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    value: bool,
) -> ExprId {
    expressions
        .bool(constants, value, None, ValueMode::ImmutableOwned)
        .expect("test bool fits expression owner")
        .id()
}

fn i32_expression(
    expressions: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    value: i64,
) -> ExprId {
    expressions
        .fixed_scalar(
            constants,
            FixedScalarValue::signed(FixedScalar::I32, value).expect("test value fits I32"),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("test i32 fits expression owner")
        .id()
}

fn empty_i32_collection(
    expressions: &mut AstExpressionBuilder,
    environment: &mut TypeEnvironment,
) -> ExprId {
    expressions
        .collection_with_type_id(
            Vec::<OwnedExpr>::new(),
            CollectionExpressionType {
                element_type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
                fixed_capacity: None,
                collection_type_id: None,
            },
            environment,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("empty I32 collection source fits")
        .id()
}

fn float_expression(
    expressions: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    scalar: FixedScalar,
    value: f64,
) -> ExprId {
    expressions
        .fixed_scalar(
            constants,
            FixedScalarValue::binary_float(scalar, value).expect("test value fits the float"),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("test float fits expression owner")
        .id()
}

#[test]
fn retained_condition_intake_is_domain_scoped_and_installs_once_at_its_position() {
    let mut body = IntakeBody::new();
    let binding = body.declare_pending_binding("pending_value", "3");
    let domain = body.domain();
    let other_domain = NumericConstructionState::new().domain_id();
    let guard_body = body.empty_body_node();
    let loop_body = {
        let mut store = body.store.borrow_mut();
        let mut builder = TemplateIrBuilder::new(&mut store);
        let guard = builder.finish_template(
            guard_body,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::empty(),
            None,
        );
        let child = builder.push_child_template_node(guard, None);
        let guard = builder.push_supplied_guard_node(SlotKey::Default, child, None);
        let slot = builder.push_slot_node(SlotKey::Default, None);
        builder.push_sequence_node(vec![slot, guard], None)
    };
    let fragment = body.pending_comparison_fragment(binding);

    let mut construction = body.construction();
    let position = construction
        .record_retained_loop_condition(domain, fragment, loop_body, None)
        .expect("retained condition registers");

    let style = Style::default();
    prepare_control_flow_render_units(
        &construction,
        ControlFlowRenderUnitRequest {
            allow_runtime_plans: true,
            environment: &mut TypeEnvironment::new(),
            style: &style,
            context: &body.context,
            string_table: &mut body.string_table,
            expression_builder: &mut body.expressions,
            const_values: &mut body.constants,
        },
    )
    .expect("retained control-flow render unit is prepared before header completion");

    let retained = construction
        .finish(style, TemplateType::String, TemplateTirPhase::Parsed)
        .expect("retained loop publishes");
    let published_summary = body
        .store
        .borrow()
        .get_template(retained.root)
        .expect("retained loop")
        .summary
        .clone();
    assert!(published_summary.has_control_flow());
    assert_eq!(published_summary.slot_count, 1);
    assert_eq!(published_summary.closed_slot_count, 0);
    assert!(published_summary.has_nested_slots_or_guards);
    assert!(published_summary.has_open_slots_or_guards());

    assert!(
        body.store
            .borrow_mut()
            .take_pending_numeric_intakes(other_domain)
            .is_empty(),
        "an independent body domain must not take this body's retained intake"
    );

    let taken = body.store.borrow_mut().take_pending_numeric_intakes(domain);
    let intake = taken
        .first()
        .expect("the retained position owns one intake record");
    assert_eq!(
        intake.position.node_id(),
        position,
        "the record must name the position node it completes into"
    );

    assert!(
        body.store
            .borrow_mut()
            .take_pending_numeric_intakes(domain)
            .is_empty(),
        "taking a retained intake is once per position"
    );

    body.store
        .borrow_mut()
        .install_completed_numeric_intake(
            intake.site,
            bool_expression(&mut body.expressions, &mut body.constants, true),
            None,
        )
        .expect("the completed condition installs at its position");

    assert!(
        matches!(
            body.store
                .borrow()
                .get_node(position)
                .expect("position node exists")
                .kind,
            TemplateIrNodeKind::Loop { .. }
        ),
        "the position itself must become the concrete loop node"
    );

    let installed_summary = {
        let store = body.store.borrow();
        summarize_existing_root(&store, position)
            .expect("the installed loop position summarizes its retained body")
    };
    assert_eq!(
        installed_summary, published_summary,
        "installing the condition must preserve the published retained body facts"
    );

    assert!(
        body.store
            .borrow_mut()
            .install_completed_numeric_intake(
                intake.site,
                bool_expression(&mut body.expressions, &mut body.constants, false),
                None,
            )
            .is_err(),
        "installing one retained intake twice is a broken invariant"
    );
}

#[test]
fn copied_condition_can_complete_first_and_install_independently() {
    let mut body = IntakeBody::new();
    let binding = body.declare_pending_binding("pending_value", "3");
    let domain = body.domain();
    let loop_body = body.empty_body_node();
    let fragment = body.pending_comparison_fragment(binding);

    let mut construction = body.construction();
    let source_position = construction
        .record_retained_loop_condition(domain, fragment, loop_body, None)
        .expect("retained condition registers");

    let style = Style::default();
    prepare_control_flow_render_units(
        &construction,
        ControlFlowRenderUnitRequest {
            allow_runtime_plans: true,
            environment: &mut TypeEnvironment::new(),
            style: &style,
            context: &body.context,
            string_table: &mut body.string_table,
            expression_builder: &mut body.expressions,
            const_values: &mut body.constants,
        },
    )
    .expect("retained control-flow render unit is prepared before the copy");

    let copied_body = body.empty_body_node();
    let copied_position = {
        let mut store = body.store.borrow_mut();
        let mut copied_node = store
            .get_node(source_position)
            .cloned()
            .expect("retained condition position exists");
        let TemplateIrNodeKind::RetainedNumericIntake(
            RetainedNumericIntakeRole::ConditionalLoopCondition { body, .. },
        ) = &mut copied_node.kind
        else {
            panic!("expected a retained loop condition")
        };
        *body = copied_body;
        store.push_node(copied_node)
    };
    body.store
        .borrow_mut()
        .replicate_pending_numeric_intakes_for_copied_node(source_position, copied_position)
        .expect("a copied retained condition registers its own intake");

    let mut store = body.store.borrow_mut();
    store
        .transfer_template_intakes_to_replay(domain, &[source_position])
        .unwrap();
    let taken = store.take_pending_numeric_intakes(domain);
    let [copy] = taken.as_slice() else {
        panic!("only the copy belongs to the body queue")
    };
    assert_eq!(copy.position.node_id(), copied_position);
    let rejected = bool_expression(&mut body.expressions, &mut body.constants, false);
    assert!(
        store
            .complete_numeric_template_operand(copy.source, rejected)
            .is_err(),
        "an unclaimed operand must keep its recipe"
    );
    assert!(matches!(
        store.claim_numeric_template_operand(copy.source).unwrap(),
        StatementExpression::Retained(_)
    ));
    assert!(
        store.claim_numeric_template_operand(copy.source).is_err(),
        "a reentrant demand must not take the same recipe"
    );
    let value = bool_expression(&mut body.expressions, &mut body.constants, true);
    store
        .complete_numeric_template_operand(copy.source, value)
        .unwrap();
    assert!(
        store
            .complete_numeric_template_operand(copy.source, rejected)
            .is_err(),
        "a second completion must not replace the original result"
    );
    store
        .install_completed_numeric_intake(copy.site, value, None)
        .unwrap();
    assert!(
        matches!(
            store.get_node(source_position).unwrap().kind,
            TemplateIrNodeKind::RetainedNumericIntake(_)
        ),
        "materialising the operand must not install a suspended position"
    );
    let taken = store.take_pending_template_node_intakes(&[source_position]);
    let [source] = taken.as_slice() else {
        panic!("the original installation belongs to replay")
    };
    let StatementExpression::Built(shared) =
        store.claim_numeric_template_operand(source.source).unwrap()
    else {
        panic!("the authored operand must not be evaluated twice");
    };
    assert_eq!(shared, value);
    store
        .install_completed_numeric_intake(source.site, shared, None)
        .unwrap();
    for (position, expected_body) in [(source_position, loop_body), (copied_position, copied_body)]
    {
        let TemplateIrNodeKind::Loop {
            body,
            header: TemplateLoopHeader::Conditional { condition },
            ..
        } = &store.get_node(position).unwrap().kind
        else {
            panic!("expected completed conditional loop at {position}");
        };
        assert_eq!(
            *body, expected_body,
            "each position keeps its own loop body"
        );
        assert_eq!(
            *condition, value,
            "both loops use the single completed condition"
        );
    }

    assert!(
        store.take_pending_numeric_intakes(domain).is_empty(),
        "each source and copy intake is taken and installed once"
    );
}

#[test]
fn bound_range_headers_are_isolated_by_body_domain_and_copies_keep_their_row() {
    let store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let mut outer = IntakeBody::with_store(Rc::clone(&store));
    let mut local = IntakeBody::with_store(Rc::clone(&store));

    let outer_limit = outer.declare_pending_binding("outer_limit", "2");
    let outer_counter = outer.declare_pending_range_counter("outer_item", outer_limit);
    let local_limit = local.declare_pending_binding("local_limit", "3");
    let local_counter = local.declare_pending_range_counter("local_item", local_limit);
    let outer_domain = outer.domain();
    let local_domain = local.domain();

    assert_ne!(
        outer_domain, local_domain,
        "each body owns its numeric domain"
    );
    assert_eq!(
        outer_counter.as_usize(),
        local_counter.as_usize(),
        "independent allocators produce colliding dense counter IDs"
    );

    let outer_body = outer.empty_body_node();
    let local_body = local.empty_body_node();
    let mut outer_construction = outer.construction();
    let outer_position = outer_construction
        .record_retained_loop_range(
            outer_domain,
            DeferredRangeHeader::Bound(Box::new(RetainedRangeCounter {
                counter: outer_counter,
                index: None,
            })),
            outer_body,
            None,
        )
        .expect("outer range registers");
    let mut local_construction = local.construction();
    let local_position = local_construction
        .record_retained_loop_range(
            local_domain,
            DeferredRangeHeader::Bound(Box::new(RetainedRangeCounter {
                counter: local_counter,
                index: None,
            })),
            local_body,
            None,
        )
        .expect("local range registers");

    let style = Style::default();
    prepare_control_flow_render_units(
        &outer_construction,
        ControlFlowRenderUnitRequest {
            allow_runtime_plans: true,
            environment: &mut TypeEnvironment::new(),
            style: &style,
            context: &outer.context,
            string_table: &mut outer.string_table,
            expression_builder: &mut outer.expressions,
            const_values: &mut outer.constants,
        },
    )
    .expect("outer retained range render unit is prepared");
    prepare_control_flow_render_units(
        &local_construction,
        ControlFlowRenderUnitRequest {
            allow_runtime_plans: true,
            environment: &mut TypeEnvironment::new(),
            style: &style,
            context: &local.context,
            string_table: &mut local.string_table,
            expression_builder: &mut local.expressions,
            const_values: &mut local.constants,
        },
    )
    .expect("body-local retained range render unit is prepared");

    let copied_outer_position = {
        let copied_node = store
            .borrow()
            .get_node(outer_position)
            .cloned()
            .expect("outer retained position exists");
        store.borrow_mut().push_node(copied_node)
    };
    store
        .borrow_mut()
        .replicate_pending_numeric_intakes_for_copied_node(outer_position, copied_outer_position)
        .expect("a recordless retained-counter range copy keeps its registered header");

    let outer_counter_name = outer.string_table.intern("outer_item");
    let outer_counter_path = outer
        .path_fork
        .try_intern_components(&[outer_counter_name])
        .expect("test counter path fits")
        .to_owned();

    let selected_outer = store
        .borrow()
        .pending_range_header_node_for_counter(outer_domain, outer_counter)
        .expect("outer body selects its own pending counter header");
    assert_eq!(selected_outer, outer_position);
    store
        .borrow_mut()
        .install_completed_numeric_range_header_with_counter(
            selected_outer,
            RangeLoopSpec {
                start: i32_expression(&mut outer.expressions, &mut outer.constants, 0),
                end: i32_expression(&mut outer.expressions, &mut outer.constants, 2),
                end_kind: RangeEndKind::Exclusive,
                step: None,
                domain: NumericScalar::Fixed(FixedScalar::I32),
                fast_math: false,
            },
            {
                let value = i32_expression(&mut outer.expressions, &mut outer.constants, 0);
                Declaration {
                    id: outer_counter_path,
                    type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
                    type_syntax: None,
                    value_mode: ValueMode::ImmutableOwned,
                    value: DeclarationValue::Initializer(value),
                    binding_span: None,
                    config_contract: None,
                }
            },
        )
        .expect("the selected outer header installs");

    assert_eq!(
        store
            .borrow()
            .pending_range_header_node_for_counter(outer_domain, outer_counter),
        Some(copied_outer_position),
        "installing one outer header leaves its copied sibling pending in that domain"
    );
    assert_eq!(
        store
            .borrow()
            .pending_range_header_node_for_counter(local_domain, local_counter),
        Some(local_position),
        "the colliding local counter still selects only its own pending header"
    );

    // Keep the retained role intact while deliberately omitting its header registration.
    let unregistered_source = {
        let retained_node = store
            .borrow()
            .get_node(copied_outer_position)
            .cloned()
            .expect("copied retained position exists");
        store.borrow_mut().push_node(retained_node)
    };
    let unregistered_copy = {
        let copied_node = store
            .borrow()
            .get_node(unregistered_source)
            .cloned()
            .expect("unregistered retained source exists");
        store.borrow_mut().push_node(copied_node)
    };
    assert!(
        store
            .borrow_mut()
            .replicate_pending_numeric_intakes_for_copied_node(
                unregistered_source,
                unregistered_copy,
            )
            .is_err(),
        "a recordless source without a retained-counter header is unregistered"
    );
}

#[test]
fn retained_range_operand_takes_one_slot_record_and_never_installs_singly() {
    let mut body = IntakeBody::new();
    let binding = body.declare_pending_binding("pending_value", "1");
    let domain = body.domain();
    let loop_body = body.empty_body_node();
    let end_fragment = body.pending_numeric_fragment(binding);

    let header = DeferredRangeHeader::Unbound(Box::new(DeferredRangeSpec {
        start: None,
        end: StatementExpression::Retained(end_fragment),
        end_kind: RangeEndKind::Exclusive,
        step: None,
        span: None,
    }));

    let mut construction = body.construction();
    let position = construction
        .record_retained_loop_range(domain, header, loop_body, None)
        .expect("retained range registers");

    let taken = body.store.borrow_mut().take_pending_numeric_intakes(domain);
    let intake = taken
        .first()
        .expect("the retained end operand owns one intake record");
    assert_eq!(
        taken.len(),
        1,
        "an omitted start and step must not register operand records"
    );
    assert_eq!(intake.position.node_id(), position);
    assert!(
        intake.position.range_operand_slot().is_some(),
        "the record must name its operand slot so completion can group by position"
    );

    assert!(
        body.store
            .borrow_mut()
            .install_completed_numeric_intake(
                intake.site,
                bool_expression(&mut body.expressions, &mut body.constants, true),
                None,
            )
            .is_err(),
        "a range operand never installs on its own; the header installs once as a set"
    );
}

#[test]
fn retained_range_step_keeps_built_bounds_and_installs_at_counter_precision() {
    let mut body = IntakeBody::new();
    let domain = body.domain();
    let loop_body = body.empty_body_node();
    let start = float_expression(
        &mut body.expressions,
        &mut body.constants,
        FixedScalar::F32,
        0.0,
    );
    let end = float_expression(
        &mut body.expressions,
        &mut body.constants,
        FixedScalar::F32,
        1.0,
    );
    let step = float_expression(
        &mut body.expressions,
        &mut body.constants,
        FixedScalar::F16,
        0.5,
    );
    let step_fragment = DeferredNumericExpression {
        items: vec![body.pending_literal_item("0.5")],
        expected: ExpectedType::Infer,
        value_mode: ValueMode::ImmutableOwned,
        span: None,
        suffix: DeferredExpressionSuffix::None,
    };
    let header = DeferredRangeHeader::Unbound(Box::new(DeferredRangeSpec {
        start: Some(StatementExpression::Built(start)),
        end: StatementExpression::Built(end),
        end_kind: RangeEndKind::Exclusive,
        step: Some(StatementExpression::Retained(step_fragment)),
        span: None,
    }));

    let mut construction = body.construction();
    let position = construction
        .record_retained_loop_range(domain, header, loop_body, None)
        .expect("retained range registers");

    let style = Style::default();
    prepare_control_flow_render_units(
        &construction,
        ControlFlowRenderUnitRequest {
            allow_runtime_plans: true,
            environment: &mut TypeEnvironment::new(),
            style: &style,
            context: &body.context,
            string_table: &mut body.string_table,
            expression_builder: &mut body.expressions,
            const_values: &mut body.constants,
        },
    )
    .expect("range render unit is prepared");

    let taken = body.store.borrow_mut().take_pending_numeric_intakes(domain);
    assert_eq!(
        taken.len(),
        1,
        "only the retained step owns an intake record"
    );
    assert_eq!(
        taken[0].position,
        NumericTemplateIntakePosition::LoopRangeStep(position)
    );
    let (header_id, _) = taken[0]
        .range_header
        .expect("the retained step names its containing header");
    let built = body
        .store
        .borrow()
        .retained_range_header_built_operands(header_id)
        .expect("an operand-slot header keeps its parse-time built bounds");
    assert_eq!(built, [Some(start), Some(end), None]);

    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    body.store
        .borrow_mut()
        .install_completed_numeric_range_header(
            header_id,
            [None, None, Some(step)],
            false,
            &mut type_interner,
            &mut body.expressions,
            &mut body.constants,
        )
        .expect("completed range header installs");

    let store = body.store.borrow();
    let node = store.get_node(position).expect("range position exists");
    let TemplateIrNodeKind::Loop {
        header: TemplateLoopHeader::Range { range, .. },
        ..
    } = &node.kind
    else {
        panic!("expected an installed range loop node");
    };
    assert_eq!(range.domain, NumericScalar::Fixed(FixedScalar::F32));
    let installed_step = range.step.expect("the explicit step stays present");
    assert_eq!(
        body.expressions
            .view(installed_step)
            .expect("installed step is stored")
            .value_type_id()
            .expect("installed step produces one value"),
        builtin_type_ids::fixed_scalar(FixedScalar::F32),
        "a narrower float step converts to the bounds-selected counter precision"
    );
}

#[test]
#[cfg(feature = "benchmark_counters")]
fn bound_range_completion_inspects_each_pending_header_once() {
    use crate::compiler_frontend::instrumentation::{
        AstCounter, lock_counter_test, reset_ast_counters, test_read_ast_counter,
    };
    let _guard = lock_counter_test();
    for count in [32, 128] {
        reset_ast_counters();
        let mut body = IntakeBody::new();
        let mut sibling = IntakeBody::with_store(Rc::clone(&body.store));
        let domain = body.domain();
        let limit = body.declare_pending_binding("limit", "2");
        let sibling_limit = sibling.declare_pending_binding("limit", "2");
        let loop_body = body.empty_body_node();
        let mut sibling_construction = sibling.construction();
        let mut counters = Vec::new();
        let style = Style::default();
        for index in 0..count {
            let mut construction = body.construction();
            let counter = body.declare_pending_range_counter(&format!("counter_{index}"), limit);
            let sibling_counter =
                sibling.declare_pending_range_counter(&format!("counter_{index}"), sibling_limit);
            let source = construction
                .record_retained_loop_range(
                    domain,
                    DeferredRangeHeader::Bound(Box::new(RetainedRangeCounter {
                        counter,
                        index: None,
                    })),
                    loop_body,
                    None,
                )
                .expect("range registers");
            prepare_control_flow_render_units(
                &construction,
                ControlFlowRenderUnitRequest {
                    allow_runtime_plans: true,
                    environment: &mut TypeEnvironment::new(),
                    style: &style,
                    context: &body.context,
                    string_table: &mut body.string_table,
                    expression_builder: &mut body.expressions,
                    const_values: &mut body.constants,
                },
            )
            .expect("range render unit is prepared");
            sibling_construction
                .record_retained_loop_range(
                    sibling.domain(),
                    DeferredRangeHeader::Bound(Box::new(RetainedRangeCounter {
                        counter: sibling_counter,
                        index: None,
                    })),
                    loop_body,
                    None,
                )
                .expect("sibling range registers");
            counters.push((counter, source));
        }
        let name = body.string_table.intern("completed_counter");
        let path = body
            .path_fork
            .try_intern_components(&[name])
            .expect("test path fits")
            .to_owned();
        for (counter, source) in counters {
            let copy = {
                let mut store = body.store.borrow_mut();
                let node = store.get_node(source).expect("source exists").clone();
                let copy = store.push_node(node);
                store
                    .replicate_pending_numeric_intakes_for_copied_node(source, copy)
                    .expect("bound copy registers its pending header");
                copy
            };
            for expected in [source, copy] {
                let mut store = body.store.borrow_mut();
                assert_eq!(
                    store.pending_range_header_node_for_counter(domain, counter),
                    Some(expected)
                );
                store
                    .install_completed_numeric_range_header_with_counter(
                        expected,
                        RangeLoopSpec {
                            start: i32_expression(&mut body.expressions, &mut body.constants, 0),
                            end: i32_expression(&mut body.expressions, &mut body.constants, 2),
                            end_kind: RangeEndKind::Exclusive,
                            step: None,
                            domain: NumericScalar::Fixed(FixedScalar::I32),
                            fast_math: false,
                        },
                        {
                            let value =
                                i32_expression(&mut body.expressions, &mut body.constants, 0);
                            Declaration {
                                id: path,
                                type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
                                type_syntax: None,
                                value_mode: ValueMode::ImmutableOwned,
                                value: DeclarationValue::Initializer(value),
                                binding_span: None,
                                config_contract: None,
                            }
                        },
                    )
                    .expect("pending header installs");
            }
            assert_eq!(
                body.store
                    .borrow()
                    .pending_range_header_node_for_counter(domain, counter),
                None
            );
        }
        assert_eq!(
            test_read_ast_counter(AstCounter::TirNumericCounterHeadersInspected),
            2 * count,
            "completed rows and sibling domains must never be inspected",
        );
    }
}

#[test]
#[cfg(feature = "benchmark_counters")]
fn copied_positions_inspect_only_their_registered_numeric_rows() {
    use crate::compiler_frontend::instrumentation::{
        AstCounter, lock_counter_test, reset_ast_counters, test_read_ast_counter,
    };
    let _guard = lock_counter_test();
    for count in [32, 128] {
        reset_ast_counters();
        let mut body = IntakeBody::new();
        let binding = body.declare_pending_binding("limit", "2");
        let domain = body.domain();
        let loop_body = body.empty_body_node();
        let mut construction = body.construction();
        let mut sources = Vec::new();
        for _ in 0..count {
            let range = DeferredRangeHeader::Unbound(Box::new(DeferredRangeSpec {
                start: Some(StatementExpression::Retained(
                    body.pending_numeric_fragment(binding),
                )),
                end: StatementExpression::Retained(body.pending_numeric_fragment(binding)),
                end_kind: RangeEndKind::Exclusive,
                step: Some(StatementExpression::Retained(
                    body.pending_numeric_fragment(binding),
                )),
                span: None,
            }));
            sources.push(
                construction
                    .record_retained_loop_range(domain, range, loop_body, None)
                    .expect("retained range registers"),
            );
        }
        let mut copies = Vec::new();
        for source in sources {
            let copy = {
                let mut store = body.store.borrow_mut();
                let node = store.get_node(source).expect("source exists").clone();
                let copy = store.push_node(node);
                store
                    .replicate_pending_numeric_intakes_for_copied_node(source, copy)
                    .expect("copy registers three operands and one header");
                copy
            };
            copies.push(copy);
        }
        let mut store = body.store.borrow_mut();
        assert_eq!(
            test_read_ast_counter(AstCounter::TirNumericCopyRowsInspected),
            4 * count
        );
        let taken = store.take_pending_numeric_intakes(domain);
        assert_eq!(
            taken.len(),
            6 * count,
            "source and copied operands complete independently"
        );
        for copy in copies {
            assert_eq!(
                taken
                    .iter()
                    .filter(|row| row.position.node_id() == copy)
                    .count(),
                3
            );
        }
    }
}

#[test]
fn retained_template_intake_captures_the_authored_constraint_set() {
    let mut body = IntakeBody::new();
    let binding = body.declare_pending_binding("limit", "2");
    let constraints = SourceConstraintSet::default()
        .with_directive(SourceDirectiveKind::FastMath)
        .with_directive(SourceDirectiveKind::Infallible);
    body.context.set_source_constraints(constraints);
    let domain = body.domain();
    let fragment = body.pending_numeric_fragment(binding);
    let mut construction = body.construction();
    construction
        .record_numeric_expression_intake(domain, fragment, TemplateSegmentOrigin::Head, None, None)
        .expect("a pending head intake should register");
    drop(construction);

    let pending = body.store.borrow_mut().take_pending_numeric_intakes(domain);
    assert_eq!(pending.len(), 1);
    assert_eq!(
        pending[0].policy.constraints, constraints,
        "the intake must keep the statement mode that authored it"
    );
}

#[test]
fn duplicate_numeric_intake_registration_preserves_the_original_record() {
    use super::super::numeric_intake::NumericTemplateIntakePosition;

    let mut body = IntakeBody::new();
    let binding = body.declare_pending_binding("limit", "2");
    let domain = body.domain();
    let position = NumericTemplateIntakePosition::Expression(body.empty_body_node());
    let fragment = body.pending_numeric_fragment(binding);
    let mut store = body.store.borrow_mut();
    let first = store
        .register_pending_numeric_template_intake(
            domain,
            position,
            fragment.clone(),
            Default::default(),
        )
        .expect("first registration succeeds");
    let error = store
        .register_pending_numeric_template_intake(domain, position, fragment, Default::default())
        .expect_err("the same position cannot own a second intake");
    assert!(error.message.contains("registered twice"));
    assert_eq!(store.numeric_template_intakes.len(), 1);
    let pending = store.take_pending_numeric_intakes(domain);
    assert_eq!(
        pending.len(),
        1,
        "failed registration must not append to the domain queue"
    );
    assert_eq!(pending[0].site, first);
    assert_eq!(pending[0].position, position);
}

#[test]
fn retained_collection_step_that_resolves_unsigned_is_rejected_at_its_span() {
    let mut body = IntakeBody::new();
    let domain = body.domain();
    let loop_body = body.empty_body_node();
    let mut type_environment = TypeEnvironment::new();
    let iterable = empty_i32_collection(&mut body.expressions, &mut type_environment);
    let step_binding = body.declare_pending_binding("pending_step", "2");
    let step_fragment = body.pending_numeric_fragment(step_binding);
    let step_span = Some(SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::source_start(),
    ));
    let unsigned_step = body
        .expressions
        .fixed_scalar(
            &mut body.constants,
            FixedScalarValue::unsigned(FixedScalar::U32, 2).expect("U32 step fits"),
            step_span,
            ValueMode::ImmutableOwned,
        )
        .expect("unsigned step expression fits")
        .id();

    let mut construction = body.construction();
    let position = construction
        .record_retained_loop_collection(
            domain,
            Box::new(LoopBindings {
                item: None,
                index: None,
            }),
            None,
            StatementExpression::Built(iterable),
            Some(StatementExpression::Retained(step_fragment)),
            None,
            loop_body,
            None,
        )
        .expect("retained collection header registers");
    let style = Style::default();
    prepare_control_flow_render_units(
        &construction,
        ControlFlowRenderUnitRequest {
            allow_runtime_plans: true,
            environment: &mut TypeEnvironment::new(),
            style: &style,
            context: &body.context,
            string_table: &mut body.string_table,
            expression_builder: &mut body.expressions,
            const_values: &mut body.constants,
        },
    )
    .expect("collection render unit is prepared");

    let error = body
        .store
        .borrow_mut()
        .install_completed_collection_header(
            position,
            None,
            Some(unsigned_step),
            &body.expressions,
            &type_environment,
            &body.constants,
        )
        .expect_err("an unsigned collection step is rejected at install");
    let TemplateError::Diagnostic(diagnostic) = error else {
        panic!("expected the shared step diagnostic, not an infrastructure failure");
    };
    assert_eq!(diagnostic.code(), "MOTH-RULE-0059");
    assert_eq!(
        diagnostic.primary_span(),
        step_span,
        "the rejection keeps the step's authored span"
    );
}

#[test]
fn copied_collection_step_keeps_built_operands_and_installs_independently() {
    let mut body = IntakeBody::new();
    let domain = body.domain();
    let loop_body = body.empty_body_node();
    let mut type_environment = TypeEnvironment::new();
    let iterable = empty_i32_collection(&mut body.expressions, &mut type_environment);
    let step_binding = body.declare_pending_binding("pending_step", "2");
    let step_fragment = body.pending_numeric_fragment(step_binding);

    let mut construction = body.construction();
    let source = construction
        .record_retained_loop_collection(
            domain,
            Box::new(LoopBindings {
                item: None,
                index: None,
            }),
            None,
            StatementExpression::Built(iterable),
            Some(StatementExpression::Retained(step_fragment)),
            None,
            loop_body,
            None,
        )
        .expect("retained collection header registers");
    let style = Style::default();
    prepare_control_flow_render_units(
        &construction,
        ControlFlowRenderUnitRequest {
            allow_runtime_plans: true,
            environment: &mut TypeEnvironment::new(),
            style: &style,
            context: &body.context,
            string_table: &mut body.string_table,
            expression_builder: &mut body.expressions,
            const_values: &mut body.constants,
        },
    )
    .expect("collection render unit is prepared");
    let copy = {
        let copied = body
            .store
            .borrow()
            .get_node(source)
            .cloned()
            .expect("retained collection source exists");
        body.store.borrow_mut().push_node(copied)
    };
    body.store
        .borrow_mut()
        .replicate_pending_numeric_intakes_for_copied_node(source, copy)
        .expect("a collection header with a retained step copies its rows");

    let taken = body.store.borrow_mut().take_pending_numeric_intakes(domain);
    assert_eq!(
        taken.len(),
        2,
        "the source and its copy each register the retained step slot"
    );
    for row in &taken {
        let expected = match row.position {
            NumericTemplateIntakePosition::LoopCollectionStep(node) => node,
            ref other => panic!("expected a collection step registration, got {other:?}"),
        };
        assert!(
            expected == source || expected == copy,
            "the step slot belongs to the source or its copy"
        );
        assert!(
            row.collection_header.is_some(),
            "the step slot groups into its containing header"
        );
    }

    let step = i32_expression(&mut body.expressions, &mut body.constants, 2);
    for node in [source, copy] {
        body.store
            .borrow_mut()
            .install_completed_collection_header(
                node,
                None,
                Some(step),
                &body.expressions,
                &type_environment,
                &body.constants,
            )
            .expect("the built iterable and completed step install together");
        let store = body.store.borrow();
        let TemplateIrNodeKind::Loop {
            header:
                TemplateLoopHeader::Collection {
                    bindings,
                    iterable: installed_iterable,
                    step: installed_step,
                },
            ..
        } = &store
            .get_node(node)
            .expect("installed collection loop exists")
            .kind
        else {
            panic!("expected an installed collection loop node");
        };
        assert!(bindings.item.is_none());
        assert_eq!(*installed_iterable, iterable);
        assert_eq!(*installed_step, Some(step));
    }
}

#[test]
fn copied_collection_header_keeps_its_built_step() {
    let mut body = IntakeBody::new();
    let domain = body.domain();
    let loop_body = body.empty_body_node();
    let mut type_environment = TypeEnvironment::new();
    let pending_iterable = body.declare_pending_binding("pending_items", "1");
    let iterable_fragment = body.pending_numeric_fragment(pending_iterable);
    let built_step = i32_expression(&mut body.expressions, &mut body.constants, 2);

    let mut construction = body.construction();
    let source = construction
        .record_retained_loop_collection(
            domain,
            Box::new(LoopBindings {
                item: None,
                index: None,
            }),
            None,
            StatementExpression::Retained(iterable_fragment),
            Some(StatementExpression::Built(built_step)),
            None,
            loop_body,
            None,
        )
        .expect("retained collection header registers");
    let style = Style::default();
    prepare_control_flow_render_units(
        &construction,
        ControlFlowRenderUnitRequest {
            allow_runtime_plans: true,
            environment: &mut TypeEnvironment::new(),
            style: &style,
            context: &body.context,
            string_table: &mut body.string_table,
            expression_builder: &mut body.expressions,
            const_values: &mut body.constants,
        },
    )
    .expect("collection render unit is prepared");
    let copy = {
        let copied = body
            .store
            .borrow()
            .get_node(source)
            .cloned()
            .expect("retained collection source exists");
        body.store.borrow_mut().push_node(copied)
    };
    body.store
        .borrow_mut()
        .replicate_pending_numeric_intakes_for_copied_node(source, copy)
        .expect("a collection header with a built step copies its rows");

    let taken = body.store.borrow_mut().take_pending_numeric_intakes(domain);
    assert_eq!(
        taken.len(),
        2,
        "the source and its copy each register the retained iterable slot"
    );
    for row in &taken {
        let expected = match row.position {
            NumericTemplateIntakePosition::LoopCollectionIterable(node) => node,
            ref other => panic!("expected a collection iterable registration, got {other:?}"),
        };
        assert!(
            expected == source || expected == copy,
            "the iterable slot belongs to the source or its copy"
        );
    }

    let completed_iterable = empty_i32_collection(&mut body.expressions, &mut type_environment);
    for node in [source, copy] {
        body.store
            .borrow_mut()
            .install_completed_collection_header(
                node,
                Some(completed_iterable),
                None,
                &body.expressions,
                &type_environment,
                &body.constants,
            )
            .expect("the retained iterable installs against the copied built step");
        let store = body.store.borrow();
        let TemplateIrNodeKind::Loop {
            header:
                TemplateLoopHeader::Collection {
                    iterable,
                    step: installed_step,
                    ..
                },
            ..
        } = &store
            .get_node(node)
            .expect("installed collection loop exists")
            .kind
        else {
            panic!("expected an installed collection loop node");
        };
        assert_eq!(*iterable, completed_iterable);
        assert_eq!(
            *installed_step,
            Some(built_step),
            "the copy keeps the source header's built step"
        );
    }
}

#[test]
fn copied_pending_text_operand_keeps_markdown_inline_code_boundaries() {
    let mut body = IntakeBody::new();
    let binding = body.declare_pending_binding("pending", "3");
    let mut construction = body.construction();
    let operand = construction
        .record_numeric_expression_intake(
            body.domain(),
            body.pending_numeric_fragment(binding),
            TemplateSegmentOrigin::Head,
            None,
            None,
        )
        .expect("pending head operand");
    // Simulate a head already classified from the declared text result.
    // Formatting cannot use the eventual numeric argument to decide this.
    construction
        .mark_head_text_operand(operand)
        .expect("text splice");
    let child = construction
        .finish(
            Style::default(),
            TemplateType::String,
            TemplateTirPhase::Parsed,
        )
        .expect("pending child")
        .root;
    let style = Style {
        formatter: Some(markdown_formatter()),
        ..Style::default()
    };
    let mut store = body.store.borrow_mut();
    let root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let before = "before `";
        let after = "` after";
        let start = builder.push_text_node(
            body.string_table.intern(before),
            before.len(),
            TemplateSegmentOrigin::Body,
            None,
        );
        let anchor = builder.push_child_template_node(child, None);
        let end = builder.push_text_node(
            body.string_table.intern(after),
            after.len(),
            TemplateSegmentOrigin::Body,
            None,
        );
        builder.push_sequence_node(vec![start, anchor, end], None)
    };
    let copy =
        copy_tir_subtree_with_active_slot_plan(root, None, &mut store, &mut TirCopyState::new())
            .expect("copy the parent and its pending child");
    let summary = summarize_existing_root(&store, copy).expect("copied summary");
    let parent = TemplateIrBuilder::new(&mut store).finish_template(
        copy,
        style.clone(),
        TemplateType::String,
        summary,
        None,
    );
    let formatted = format_tir_template(
        &mut store,
        &mut body.expressions,
        &mut body.constants,
        parent,
        TemplateTirPhase::Parsed,
        TemplateViewContext::default(),
        &style,
        &mut body.string_table,
    )
    .expect("format before numeric completion");
    let TemplateIrNodeKind::Sequence { children } =
        &store.get_node(formatted.root).expect("paragraph").kind
    else {
        panic!("expected a paragraph around the copied operand")
    };
    let mut html = String::new();
    for id in children {
        match &store.get_node(*id).expect("paragraph child").kind {
            TemplateIrNodeKind::Text { text, .. } => {
                html.push_str(body.string_table.resolve(*text))
            }
            TemplateIrNodeKind::ChildTemplate { reference, .. } => {
                assert_ne!(
                    reference.root, child,
                    "the anchor must be an independent copy"
                );
                html.push_str("{operand}");
            }
            other => panic!("unexpected formatted content: {other:?}"),
        }
    }
    assert_eq!(html, "<p>before <code>{operand}</code> after</p>");
}
