//! Tests frame reservation, folded-result decoding and publication accounting.

use super::*;
use crate::compiler_frontend::ast::const_values::const_execution::tests::{
    empty_module_scope, inline_span, returning,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionRow, OccurrenceFacts,
};
use crate::compiler_frontend::ast::statements::value_production::expression_build::commit_constant_result_block;
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::{
    SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity,
};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

#[test]
fn const_range_reads_a_frame_bound_without_publishing_an_expression() {
    use crate::compiler_frontend::ast::ast_nodes::{LoopBindings, RangeEndKind, RangeLoopSpec};
    use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;

    let mut builder = AstExpressionBuilder::new().expect("builder");
    let mut constants = ConstValueStore::default();
    let scalar = FixedScalar::I32;
    let ty = builtin_type_ids::fixed_scalar(scalar);
    let [start, end] = [0, 2].map(|value| {
        builder
            .fixed_scalar(
                &mut constants,
                FixedScalarValue::signed(scalar, value).expect("I32 literal"),
                None,
                ValueMode::ImmutableOwned,
            )
            .expect("range bound literal")
            .id()
    });
    let path = PathId::try_from_index(1).expect("bound path");
    let end_ref = builder
        .reference_with_type_id(path, ty, None, ValueMode::ImmutableOwned)
        .expect("range bound reference")
        .id();
    let return_value = |value| ConstInstruction {
        kind: ConstInstructionKind::Return(vec![value]),
        span: None,
    };
    let executable = returning(
        Rc::from([
            ConstInstruction {
                kind: ConstInstructionKind::Bind {
                    path,
                    expression: end,
                    value_mode: ValueMode::ImmutableOwned,
                },
                span: None,
            },
            ConstInstruction {
                kind: ConstInstructionKind::Range {
                    bindings: Box::new(LoopBindings {
                        item: None,
                        index: None,
                    }),
                    range: Box::new(RangeLoopSpec {
                        start,
                        end: end_ref,
                        end_kind: RangeEndKind::Exclusive,
                        step: None,
                        domain: NumericScalar::Fixed(scalar),
                        fast_math: false,
                    }),
                    body: Rc::from([return_value(end)]),
                    span: None,
                },
                span: None,
            },
            return_value(start),
        ]),
        &[ty],
    );
    let before_rows = builder.len();
    let mut budget = ExecutionBudget::new(constants.execution_meter());
    let returned = ConstExecutionServices {
        builder: &mut builder,
        constants: &mut constants,
        executables: &FxHashMap::default(),
        scope: &empty_module_scope(),
        string_table: &mut StringTable::new(),
        types: &TypeEnvironment::default(),
        path_fork: &PathInternerFork::empty(),
    }
    .interpreter(&mut budget, &mut ExecutionState::default())
    .execute_body(None, &executable, FrameBindings::default())
    .expect("execute range over a local bound");
    assert!(matches!(
        constants.payload(returned[0].shape),
        Some(ConstValuePayload::FixedScalar(value)) if value.as_i64() == Some(2)
    ));
    assert_eq!(builder.len(), before_rows);
}

#[test]
fn ordinary_program_const_call_reserves_its_argument_schedule_before_reading_operands() {
    use crate::compiler_frontend::ast::expressions::call_argument::{CallAccessMode, CallArgument};

    let mut builder = AstExpressionBuilder::new().expect("builder");
    let mut constants = ConstValueStore::default();
    let value = builder
        .bool(&mut constants, true, None, ValueMode::ImmutableOwned)
        .expect("operand");
    let argument = CallArgument::positional(value, CallAccessMode::Shared, None);
    let call = builder
        .function_call_with_evaluation_and_typed_arguments(
            PathId::ROOT,
            CallableEvaluation::Const,
            vec![argument; 256],
            vec![builtin_type_ids::BOOL],
            None,
        )
        .expect("wide call")
        .id();
    let meter = constants.execution_meter();
    meter.borrow_mut().limits.max_attempt_memory_bytes = 1024;
    meter.borrow_mut().limits.max_total_steps = 0;
    let result = super::super::rewrite_required_const_calls(
        ConstExecutionServices {
            builder: &mut builder,
            constants: &mut constants,
            executables: &FxHashMap::default(),
            scope: &empty_module_scope(),
            string_table: &mut StringTable::new(),
            types: &TypeEnvironment::default(),
            path_fork: &PathInternerFork::empty(),
        },
        call,
        &[],
    );
    assert!(
        matches!(result, Err(ConstantFoldError::Budget(failure)) if failure.category == ConstBudgetCategory::Memory)
    );
    assert_eq!(meter.borrow().steps, 0);
    assert_eq!(meter.borrow().retained_memory_bytes, 0);
}

#[test]
fn refused_frame_growth_does_not_allocate_a_writable_binding() {
    use super::super::storage::LiveStorage;

    let mut constants = ConstValueStore::default();
    let shape = constants
        .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
        .expect("scalar");
    let value = LiveValue::leaf(shape, Permission::Writable);
    let mut cell_budget = ExecutionBudget::new(ConstValueStore::default().execution_meter());
    LiveStorage::default()
        .bind_slot(
            value,
            Permission::Writable,
            Default::default(),
            &mut cell_budget,
        )
        .expect("size a writable slot without a frame");
    let meter = constants.execution_meter();
    meter.borrow_mut().limits.max_attempt_memory_bytes = cell_budget.retained_memory_bytes();
    let mut budget = ExecutionBudget::new(meter.clone());
    let mut builder = AstExpressionBuilder::new().expect("builder");
    let mut state = ExecutionState::default();
    let mut bindings = FrameBindings::default();
    let mut services = ConstExecutionServices {
        builder: &mut builder,
        constants: &mut constants,
        executables: &FxHashMap::default(),
        scope: &empty_module_scope(),
        string_table: &mut StringTable::new(),
        types: &TypeEnvironment::default(),
        path_fork: &PathInternerFork::empty(),
    };
    let refusal = services
        .interpreter(&mut budget, &mut state)
        .install_binding(&mut bindings, PathId::ROOT, value, Permission::Writable);
    assert!(matches!(
        refusal,
        Err(ConstantFoldError::Budget(exhaustion))
            if exhaustion.category == ConstBudgetCategory::Memory
    ));
    assert!(bindings.get(&PathId::ROOT).is_none());
    assert_eq!(budget.retained_values, 0);
    assert_eq!(budget.retained_memory_bytes(), 0);
    assert_eq!(meter.borrow().retained_values, 0);
    assert_eq!(meter.borrow().retained_memory_bytes, 0);
}

#[test]
fn template_pattern_capture_budget_is_retained_and_refused_at_limit() {
    let constants = ConstValueStore::default();
    let meter = constants.execution_meter();
    let mut budget = ExecutionBudget::new(meter.clone());
    let provenance = SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "source-config",
        "enabled",
    ));
    let charge = reserve_live_binding_charge(&mut budget, 2, &provenance, None)
        .expect("capture budget")
        .expect("nonempty capture charge");
    let charged = budget.retained_memory_bytes();
    assert!(charged > 2 * provenance.owned_allocation_bytes());
    let retained = Rc::clone(&charge);
    drop(charge);
    assert_eq!(budget.retained_memory_bytes(), charged);
    meter.borrow_mut().limits.max_attempt_memory_bytes = charged;
    assert!(reserve_live_binding_charge(&mut budget, 1, &provenance, None).is_err());
    assert_eq!(budget.retained_memory_bytes(), charged);
    drop(retained);
    assert_eq!(budget.retained_memory_bytes(), 0);
}

#[test]
fn restored_template_bindings_retain_their_backing_charge_until_fold_exit() {
    use crate::compiler_frontend::ast::templates::template_folding::TirFoldContext;
    let mut constants = ConstValueStore::default();
    let meter = constants.execution_meter();
    let budget = ExecutionBudget::new(meter.clone());
    let mut strings = StringTable::new();
    let mut expressions = AstExpressionBuilder::new().expect("builder");
    let mut fold = TirFoldContext::new(&mut strings, &mut expressions, &mut constants, None, 8);
    fold.template_work = Some(budget.template_work(None));
    let binding = TemplateFoldBinding {
        path: PathId::ROOT,
        value: TemplateBindingValue::LoopItem { level: 0 },
    };
    let outer = fold
        .push_bindings(vec![binding.clone(); 8])
        .expect("initial charge");
    fold.restore_bindings(outer);
    let held = fold.bindings.capacity() * size_of::<TemplateFoldBinding>();
    assert_eq!(budget.retained_memory_bytes(), held);
    meter.borrow_mut().limits.max_attempt_memory_bytes = held;
    fold.push_bindings(vec![binding.clone(); 8])
        .expect("reuse charged capacity");
    assert!(fold.push_bindings(vec![binding]).is_err());
    assert_eq!(fold.bindings.len(), 8);
    drop(fold);
    assert_eq!(budget.retained_memory_bytes(), 0);
}

#[test]
fn template_pattern_mutable_capture_writes_through_and_restores_frame_scope() {
    use crate::compiler_frontend::ast::const_values::const_execution::storage::AccessSite;

    let mut builder = AstExpressionBuilder::new().expect("builder");
    let mut constants = ConstValueStore::default();
    let false_value = constants
        .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(false), None)
        .expect("false");
    let true_value = constants
        .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
        .expect("true");
    let option = constants
        .insert_resolved(
            builtin_type_ids::BOOL,
            ConstValuePayload::OptionSome(false_value),
            None,
        )
        .expect("option shape");
    let mut strings = StringTable::new();
    let scope = empty_module_scope();
    let types = TypeEnvironment::default();
    let paths = PathInternerFork::empty();
    let executables = FxHashMap::default();
    let mut state = ExecutionState::default();
    let mut bindings = FrameBindings::default();
    let mut budget = ExecutionBudget::new(constants.execution_meter());
    let site = AccessSite::default();
    let root_path = PathId::try_from_index(1).expect("root path");
    let capture_path = PathId::try_from_index(2).expect("capture path");
    let root_value = state
        .storage
        .allocate(
            option,
            [LiveValue::leaf(false_value, Permission::Writable)].into_iter(),
            &mut budget,
        )
        .expect("option storage");
    let root = state
        .storage
        .bind_slot(root_value, Permission::Writable, site, &mut budget)
        .expect("root binding");
    bindings
        .prepare(root_path, &mut budget)
        .expect("root entry")
        .install(root);
    let original = state
        .storage
        .bind_slot(
            LiveValue::leaf(false_value, Permission::ReadOnly),
            Permission::ReadOnly,
            site,
            &mut budget,
        )
        .expect("existing binding");
    bindings
        .prepare(capture_path, &mut budget)
        .expect("capture entry")
        .install(original);
    let expression = builder
        .reference_with_type_id(
            root_path,
            builtin_type_ids::BOOL,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("subject reference")
        .id();
    let pattern = MatchPattern::OptionPresentCapture {
        binding_path: capture_path,
        inner_type_id: builtin_type_ids::BOOL,
        mutable: true,
        span: None,
        binding_span: None,
    };
    let mut rewriter = ExecutorSiteRewriter {
        executables: &executables,
        types: &types,
        path_fork: &paths,
        budget: &mut budget,
        state: &mut state,
        live_bindings: &mut bindings,
    };
    let (selected, _) = rewriter
        .capture_pattern(
            expression,
            &pattern,
            &SyntheticInterfaceProvenance::default(),
            TirSiteInputs {
                expression_builder: &mut builder,
                const_values: &mut constants,
                string_table: &mut strings,
                source_scope: Some(&scope),
                bindings: &[],
            },
        )
        .expect("pattern selection")
        .expect("no transfer");
    let selected = selected.expect("matching option");
    // Selection must not install its temporary readonly view in the frame.
    assert!(
        rewriter
            .live_bindings
            .get(&capture_path)
            .expect("prior binding")
            .place()
            == original.place()
    );
    rewriter
        .with_bindings(
            TirSiteInputs {
                expression_builder: &mut builder,
                const_values: &mut constants,
                string_table: &mut strings,
                source_scope: Some(&scope),
                bindings: &selected,
            },
            |interpreter, frame| {
                let capture = frame.get(&capture_path).expect("selected capture").place();
                assert!(matches!(
                    interpreter.state.storage.replace(
                        capture,
                        LiveValue::leaf(true_value, Permission::Writable),
                        site,
                        interpreter.budget,
                    ),
                    Ok(true)
                ));
                Ok(())
            },
        )
        .expect("selected body");
    assert!(
        rewriter
            .live_bindings
            .get(&capture_path)
            .expect("restored binding")
            .place()
            == original.place()
    );
    let value = rewriter
        .state
        .storage
        .read(root.place(), site, rewriter.budget)
        .ok()
        .expect("root value");
    let field = rewriter
        .state
        .storage
        .project(value, 0)
        .expect("projection")
        .expect("field");
    let field = rewriter
        .state
        .storage
        .read(field, site, rewriter.budget)
        .ok()
        .expect("field value");
    assert_eq!(field.shape, true_value);
}

#[test]
fn selected_template_scalar_publication_retains_only_ast_rows() {
    let mut builder = AstExpressionBuilder::new().expect("builder");
    let mut constants = ConstValueStore::default();
    let meter = constants.execution_meter();
    let mut strings = StringTable::new();
    let scope = empty_module_scope();
    let types = TypeEnvironment::default();
    let paths = PathInternerFork::empty();
    let mut state = ExecutionState::default();
    let mut bindings = FrameBindings::default();
    let mut budget = ExecutionBudget::new(meter.clone());
    let member = SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "source-config",
        "enabled",
    );
    let provenance = SyntheticInterfaceProvenance::single(member);
    let output = [builtin_type_ids::BOOL];
    let plain = constants
        .insert_resolved(output[0], ConstValuePayload::Bool(true), None)
        .expect("scalar");
    let configured = constants
        .with_synthetic_interface_provenance(plain, &provenance)
        .expect("configured scalar");
    for (shape, has_provenance) in [(plain, false), (configured, true)] {
        let literal = builder
            .constant(shape, output[0], None, ValueMode::ImmutableOwned)
            .expect("returned constant")
            .id();
        let path = PathId::try_from_index(1).expect("function path");
        let executables = FxHashMap::from_iter([(
            path,
            returning(
                Rc::from([ConstInstruction {
                    kind: ConstInstructionKind::Return(vec![literal]),
                    span: None,
                }]),
                &output,
            ),
        )]);
        let call = builder
            .function_call_with_evaluation_and_typed_arguments(
                path,
                CallableEvaluation::Const,
                vec![],
                output.to_vec(),
                None,
            )
            .expect("selected template call")
            .id();
        let retained_bytes = if has_provenance {
            2 * std::mem::size_of::<ExpressionRow>()
                + std::mem::size_of::<OccurrenceFacts>()
                + provenance.clone().owned_allocation_bytes()
        } else {
            std::mem::size_of::<ExpressionRow>()
        };
        for _ in 0..3 {
            let before_bytes = budget.retained_memory_bytes();
            let before_rows = builder.len();
            let before_values = constants.value_count();
            let replacement = ExecutorSiteRewriter {
                executables: &executables,
                types: &types,
                path_fork: &paths,
                budget: &mut budget,
                state: &mut state,
                live_bindings: &mut bindings,
            }
            .rewrite_site(
                call,
                TirSiteInputs {
                    expression_builder: &mut builder,
                    const_values: &mut constants,
                    string_table: &mut strings,
                    source_scope: Some(&scope),
                    bindings: &[],
                },
            )
            .expect("publish selected template scalar")
            .expect("the selected site returns without a transfer");
            assert!(matches!(
                builder.view(replacement).expect("replacement").operation(),
                ExpressionOperationView::Constant(value) if value == shape
            ));
            assert_eq!(builder.len() - before_rows, 1 + usize::from(has_provenance));
            assert_eq!(constants.value_count(), before_values);
            assert_eq!(
                budget.retained_memory_bytes() - before_bytes,
                retained_bytes
            );
            assert_eq!(
                meter.borrow().retained_memory_bytes,
                budget.retained_memory_bytes()
            );
        }
    }
}

#[test]
fn folded_result_decoder_memory_refusal_uses_producer_span_instead_of_stale_span() {
    let producer_span = Some(inline_span(24, 3));
    let mut builder = AstExpressionBuilder::new().expect("builder");
    let mut constants = ConstValueStore::default();
    let slots = [true, false].map(|value| {
        constants
            .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(value), None)
            .expect("scalar result")
    });
    let call = builder
        .function_call_with_typed_arguments(
            PathId::ROOT,
            Vec::new(),
            vec![builtin_type_ids::BOOL; slots.len()],
            producer_span,
        )
        .expect("typed producer")
        .id();
    let carrier = commit_constant_result_block(&mut builder, call, &slots, PathId::ROOT, None)
        .expect("marked result carrier")
        .id();
    let meter = constants.execution_meter();
    let ceiling = slots.len() * std::mem::size_of::<ConstValueId>() - 1;
    meter.borrow_mut().limits.max_attempt_memory_bytes = ceiling;
    let mut budget = ExecutionBudget::new(meter);
    budget.span = Some(inline_span(80, 4));
    let mut state = ExecutionState::default();
    let mut services = ConstExecutionServices {
        builder: &mut builder,
        constants: &mut constants,
        executables: &FxHashMap::default(),
        scope: &empty_module_scope(),
        string_table: &mut StringTable::new(),
        types: &TypeEnvironment::default(),
        path_fork: &PathInternerFork::empty(),
    };
    // Enter the decoder directly: no frame allocation or earlier charge can refuse first.
    let error = services
        .interpreter(&mut budget, &mut state)
        .evaluate_result_block(carrier, &mut FrameBindings::default())
        .expect_err("the decoder ID vector exceeds the attempt ceiling by one byte");
    let ConstantFoldError::Budget(exhaustion) = error else {
        panic!("expected a decoder memory refusal, got {error:?}");
    };
    assert_eq!(exhaustion.category, ConstBudgetCategory::Memory);
    assert_eq!(exhaustion.span, producer_span);
    assert_eq!(budget.retained_memory_bytes(), 0);
}

#[test]
fn folded_result_decoder_meters_the_live_wrapper_union() {
    use crate::compiler_frontend::ast::expressions::expression_types::FallibleHandling;
    use crate::compiler_frontend::ast::statements::value_production::types::ValueCatchBlock;

    let [outer, inner, common] = ["outer", "inner", "common"].map(|member| {
        SyntheticInterfaceMemberIdentity::new(
            SyntheticInterfaceClass::ProjectContext,
            "source-config",
            member,
        )
    });
    let outer = SyntheticInterfaceProvenance::from_members(vec![outer, common.clone()]);
    let inner = SyntheticInterfaceProvenance::from_members(vec![inner, common]);
    let union = outer.union(&inner);
    assert!(
        union
            .source_config_member_names()
            .eq(["common", "inner", "outer"])
    );
    let mut builder = AstExpressionBuilder::new().expect("builder");
    let mut constants = ConstValueStore::default();
    let slots = [true, false].map(|value| {
        let row = constants
            .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(value), None)
            .expect("scalar result");
        constants
            .with_synthetic_interface_provenance(row, &union)
            .expect("result already carries all facts")
    });
    let result_types = vec![builtin_type_ids::BOOL; slots.len()];
    let call = builder
        .function_call_with_typed_arguments(PathId::ROOT, Vec::new(), result_types.clone(), None)
        .expect("typed producer")
        .id();
    let carrier = commit_constant_result_block(&mut builder, call, &slots, PathId::ROOT, None)
        .expect("marked carrier");
    let carrier = builder
        .with_synthetic_interface_provenance(carrier, inner)
        .expect("carrier facts")
        .id();
    let success = builder
        .view(carrier)
        .expect("carrier contract")
        .success_shape();
    let wrapper = builder
        .value_block(
            ValueBlock::Catch(ValueCatchBlock {
                handled_value: carrier,
                handler: FallibleHandling::Handler {
                    scope: None,
                    error: None,
                    body: Vec::new(),
                },
                result_type_ids: result_types,
            }),
            None,
            success,
            ValueMode::ImmutableOwned,
        )
        .expect("successful wrapper");
    let wrapped = builder
        .with_synthetic_interface_provenance(wrapper, outer)
        .expect("wrapper facts")
        .id();
    let before = constants.value_count();
    let meter = constants.execution_meter();
    let mut budget = ExecutionBudget::new(meter.clone());
    let mut state = ExecutionState::default();
    let mut services = ConstExecutionServices {
        builder: &mut builder,
        constants: &mut constants,
        executables: &FxHashMap::default(),
        scope: &empty_module_scope(),
        string_table: &mut StringTable::new(),
        types: &TypeEnvironment::default(),
        path_fork: &PathInternerFork::empty(),
    };
    let peak = slots.len()
        * (std::mem::size_of::<ConstValueId>() + std::mem::size_of::<LiveValue>())
        + union.owned_allocation_bytes();
    for limit in [peak - 1, peak] {
        meter.borrow_mut().limits.max_attempt_memory_bytes = limit;
        let result = services
            .interpreter(&mut budget, &mut state)
            .evaluate_result_block(wrapped, &mut FrameBindings::default());
        if limit < peak {
            assert!(matches!(
                result,
                Err(ConstantFoldError::Budget(exhaustion))
                    if exhaustion.category == ConstBudgetCategory::Memory
            ));
        } else {
            let decoded = result
                .expect("wrapper union fits exactly")
                .expect("success");
            assert!(decoded.iter().map(|slot| slot.shape).eq(slots));
        }
        assert_eq!(services.constants.value_count(), before);
        assert_eq!(budget.retained_memory_bytes(), 0);
        assert_eq!(meter.borrow().retained_memory_bytes, 0);
    }
}

#[test]
fn catch_recovery_requires_and_releases_its_frame_backing() {
    use crate::compiler_frontend::ast::expressions::expression_types::FallibleHandling;
    use crate::compiler_frontend::ast::statements::value_production::types::ValueCatchBlock;
    use crate::compiler_frontend::builtins::error_codes::BuiltinErrorCode;

    let mut builder = AstExpressionBuilder::new().expect("builder");
    let mut constants = ConstValueStore::default();
    let handled_value = builder
        .bool(&mut constants, true, None, ValueMode::ImmutableOwned)
        .expect("protected expression")
        .id();
    let catch = builder
        .value_block(
            ValueBlock::Catch(ValueCatchBlock {
                handled_value,
                handler: FallibleHandling::Handler {
                    scope: None,
                    error: None,
                    body: Vec::new(),
                },
                result_type_ids: Vec::new(),
            }),
            None,
            SuccessShape::Zero,
            ValueMode::ImmutableOwned,
        )
        .expect("catch receiver")
        .id();
    let handler: Rc<[ConstInstruction]> = Rc::from([ConstInstruction {
        kind: ConstInstructionKind::Recover(Vec::new()),
        span: None,
    }]);
    let mut state = ExecutionState {
        handler_bodies: Some(Rc::new(FxHashMap::from_iter([(catch, handler)]))),
        ..ExecutionState::default()
    };
    let meter = constants.execution_meter();
    let mut budget = ExecutionBudget::new(meter.clone());
    let mut services = ConstExecutionServices {
        builder: &mut builder,
        constants: &mut constants,
        executables: &FxHashMap::default(),
        scope: &empty_module_scope(),
        string_table: &mut StringTable::new(),
        types: &TypeEnvironment::default(),
        path_fork: &PathInternerFork::empty(),
    };
    let mut interpreter = services.interpreter(&mut budget, &mut state);
    let mut bindings = FrameBindings::default();
    let frame_bytes = std::mem::size_of::<ExecFrame>();
    for ceiling in [frame_bytes - 1, frame_bytes] {
        meter.borrow_mut().limits.max_attempt_memory_bytes = ceiling;
        let result = interpreter.with_expression_handler(catch, |interpreter| {
            interpreter.execute_builtin_handler(
                BuiltinErrorCode::CollectionIndexOutOfBounds,
                None,
                None,
                &mut bindings,
            )
        });
        if ceiling < frame_bytes {
            assert!(matches!(result, Err(ConstantFoldError::Budget(_))));
            assert!(interpreter.state.outcome.is_none());
        } else {
            result.expect("one recovery frame fits exactly");
            let slots = interpreter
                .take_recovery(catch)
                .expect("read the authored catch outcome")
                .expect("the recovery reaches its catch receiver");
            assert!(slots.is_empty());
        }
        assert_eq!(interpreter.budget.retained_memory_bytes(), 0);
        assert_eq!(meter.borrow().retained_memory_bytes, 0);
    }
}
