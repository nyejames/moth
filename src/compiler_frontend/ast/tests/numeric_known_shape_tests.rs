//! Known-shape identity matching and shared-DAG traversal complexity invariants.

#![cfg(feature = "benchmark_counters")]

use crate::compiler_frontend::ast::generic_functions::numeric_origins::set_forward_destinations;
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredExpressionSuffix, ForwardProducerId, NumericClassId, NumericConstructionState,
    NumericFamily, NumericPin, NumericPolicy, deferred_numeric_expression, merged_receiver_type,
};
use crate::compiler_frontend::ast::numeric_known_shape::{
    KnownShape, KnownShapeBinding, KnownShapeBindingRange, KnownShapeId, pin_numeric_shape,
    shapes_join_refused, union_shape_classes, union_signature_shape_classes,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{GenericParameterId, TypeId};
use crate::compiler_frontend::type_coercion::parse_context::ExpectedType;
use crate::compiler_frontend::value_mode::ValueMode;

fn declared_range(state: &NumericConstructionState, shape: KnownShapeId) -> KnownShapeBindingRange {
    let KnownShape::DeclaredSubstitution { bindings, .. } = state.shape(shape) else {
        panic!("test shape must be a declared substitution");
    };
    bindings
}

#[test]
#[cfg(feature = "benchmark_counters")]
fn declared_binding_matching_scales_with_parameter_count() {
    use crate::compiler_frontend::instrumentation::{
        AstCounter, lock_counter_test, reset_ast_counters, test_read_ast_counter,
    };

    let _guard = lock_counter_test();
    let environment = TypeEnvironment::new();
    let mut measurements = Vec::new();
    for count in [64usize, 128] {
        let mut state = NumericConstructionState::new();
        let mut left_edges = Vec::new();
        let mut right_edges = Vec::new();
        for index in 0..count {
            let parameter = GenericParameterId(index as u32);
            for edges in [&mut left_edges, &mut right_edges] {
                let class = state.create_class().expect("numeric parameter class");
                state.note_class_family(class, NumericFamily::Whole);
                let shape = state
                    .intern_shape(KnownShape::Numeric(class))
                    .expect("parameter shape");
                edges.push(KnownShapeBinding { parameter, shape });
            }
        }
        // The source edge order is deliberately different on both sides. Identity, not
        // declaration position, must own matching after canonicalisation.
        left_edges.reverse();
        right_edges.rotate_left(count / 3);
        let left = state
            .intern_declared_substitution(TypeId(0), &left_edges)
            .expect("left envelope");
        let right = state
            .intern_declared_substitution(TypeId(0), &right_edges)
            .expect("right envelope");
        let right_range = declared_range(&state, right);

        reset_ast_counters();
        for edge in &right_edges {
            assert_eq!(
                state.declared_binding_shape(right_range, edge.parameter),
                Some(edge.shape)
            );
        }
        assert!(
            state
                .declared_binding_shape(right_range, GenericParameterId(count as u32))
                .is_none()
        );
        let lookup = test_read_ast_counter(AstCounter::NumericDeclaredBindingComparisons);
        let lookup_bound = (count + 1) * (count.ilog2() as usize + 2);

        reset_ast_counters();
        assert!(!shapes_join_refused(&mut state, &environment, left, right));
        let refusal = test_read_ast_counter(AstCounter::NumericDeclaredBindingComparisons);

        reset_ast_counters();
        assert!(union_shape_classes(&mut state, &environment, left, right));
        let union = test_read_ast_counter(AstCounter::NumericDeclaredBindingComparisons);
        eprintln!(
            "declared bindings: parameters={count}, lookup={lookup}, lookup_bound={lookup_bound}, refusal={refusal}, union={union}, merge_bound={count}"
        );
        measurements.push((count, lookup, lookup_bound, refusal, union));
    }
    // Collect both sizes before asserting so a failing baseline still reports growth.
    for (count, lookup, lookup_bound, refusal, union) in measurements {
        assert!(
            lookup <= lookup_bound,
            "{count} individual lookups compared {lookup} bindings, bound {lookup_bound}"
        );
        assert!(
            refusal <= count,
            "{count} refusal edges compared {refusal} bindings"
        );
        assert!(
            union <= count,
            "{count} union edges compared {union} bindings"
        );
    }
}

#[test]
fn repeated_symbolic_siblings_stage_one_witness_per_leaf() {
    use crate::compiler_frontend::datatypes::generic_parameters::{
        GenericLimit, NumericFamily as NumericLimit, TypeParameterId,
    };
    use crate::compiler_frontend::symbols::string_interning::StringTable;
    use rustc_hash::FxHashMap;

    let mut environment = TypeEnvironment::new();
    let mut strings = StringTable::new();
    let whole_name = strings.intern("Whole");
    let local = TypeParameterId(0);
    let limits = FxHashMap::from_iter([(local, GenericLimit::Numeric(NumericLimit::Integer))]);
    let registered =
        environment.register_generic_parameter_list([(local, whole_name)].into_iter(), &limits);
    let whole =
        environment.intern_generic_parameter(registered.canonical_by_local[&local], whole_name);

    for width in [16, 32] {
        let mut state = NumericConstructionState::new();
        let symbolic = state
            .intern_shape(KnownShape::Concrete {
                type_id: whole,
                span: None,
            })
            .expect("symbolic peer");
        let shared_open = state.create_class().expect("open trailing leaf");
        let shared_open = state
            .intern_shape(KnownShape::Numeric(shared_open))
            .expect("open shape");
        let mut raw_edges = Vec::new();
        let mut symbolic_edges = Vec::new();
        let mut raw_classes = Vec::new();
        for index in 0..width {
            let parameter = GenericParameterId(index);
            let class = state.create_class().expect("raw leaf");
            state.note_class_family(class, NumericFamily::Whole);
            let shape = state
                .intern_shape(KnownShape::Numeric(class))
                .expect("raw shape");
            raw_classes.push(class);
            raw_edges.push(KnownShapeBinding { parameter, shape });
            symbolic_edges.push(KnownShapeBinding {
                parameter,
                shape: symbolic,
            });
        }
        let open_edge = KnownShapeBinding {
            parameter: GenericParameterId(width),
            shape: shared_open,
        };
        raw_edges.push(open_edge);
        symbolic_edges.push(open_edge);
        let raw = state
            .intern_declared_substitution(TypeId(0), &raw_edges)
            .expect("raw envelope");
        let sibling = state
            .intern_declared_substitution(TypeId(0), &symbolic_edges)
            .expect("sibling envelope");

        let mut staged = FxHashMap::default();
        for _ in 0..width {
            union_signature_shape_classes(&mut state, &environment, raw, sibling, &mut staged);
        }
        assert_eq!(
            staged.len(),
            width as usize,
            "repeated sibling references must not retain quadratic witness records"
        );
        for (class, witness) in staged {
            state.register_symbolic_peer_receiver(class, witness);
        }
        for class in raw_classes {
            assert_eq!(
                merged_receiver_type(&mut state, class).expect("unique symbolic receiver"),
                Some(whole)
            );
        }

        // The witnessed leaves can meet another retained aggregate after this signature
        // finishes. Neither ordering may transfer their receiver into a protected leaf.
        let first = raw_edges[0].shape;
        for forward in [false, true] {
            let protected = state.create_class().expect("independent leaf");
            if forward {
                state.mark_forward(protected);
            } else {
                state.note_class_family(protected, NumericFamily::Whole);
                state.pin_numeric_origin(protected, NumericPin::Bound);
            }
            let protected_shape = state
                .intern_shape(KnownShape::Numeric(protected))
                .expect("protected shape");
            for (left, right) in [(first, protected_shape), (protected_shape, first)] {
                assert!(!union_shape_classes(&mut state, &environment, left, right));
                assert_eq!(
                    merged_receiver_type(&mut state, protected).expect("protected receiver"),
                    None
                );
            }
        }
    }
}

#[test]
#[cfg(feature = "benchmark_counters")]
fn numeric_shape_pinning_visits_shared_nodes_once_per_traversal() {
    use crate::compiler_frontend::instrumentation::{
        AstCounter, lock_counter_test, reset_ast_counters, test_read_ast_counter,
    };

    let _guard = lock_counter_test();
    let mut measurements = Vec::new();
    for depth in [8usize, 12, 16] {
        let mut state = NumericConstructionState::new();
        let class = state.create_class().expect("numeric leaf class");
        state.note_class_family(class, NumericFamily::Whole);
        let mut shape = state
            .intern_shape(KnownShape::Numeric(class))
            .expect("numeric leaf shape");
        for _ in 0..depth {
            let edges = [
                KnownShapeBinding {
                    parameter: GenericParameterId(0),
                    shape,
                },
                KnownShapeBinding {
                    parameter: GenericParameterId(1),
                    shape,
                },
            ];
            shape = state
                .intern_declared_substitution(TypeId(0), &edges)
                .expect("shared predecessor envelope");
        }
        for traversal in 0..2 {
            reset_ast_counters();
            pin_numeric_shape(&mut state, shape, NumericPin::Bound);
            let visits = test_read_ast_counter(AstCounter::NumericShapePinNodesVisited);
            eprintln!(
                "shared shape pinning: depth={depth}, traversal={traversal}, visits={visits}, bound={}",
                depth + 1
            );
            measurements.push((depth, traversal, visits));
        }
    }
    for (depth, traversal, visits) in measurements {
        assert_eq!(
            visits,
            depth + 1,
            "depth {depth}, traversal {traversal} must visit each shared node once"
        );
    }
}

fn shared_unary_declared_map(
    environment: &mut TypeEnvironment,
) -> (TypeId, [GenericParameterId; 2]) {
    use crate::compiler_frontend::symbols::string_interning::StringTable;

    let mut strings = StringTable::new();
    let key = environment.register_synthetic_generic_parameter(strings.intern("Key"));
    let value = environment.register_synthetic_generic_parameter(strings.intern("Value"));
    let parameters = [
        environment
            .bare_generic_parameter(key)
            .expect("declared key parameter"),
        environment
            .bare_generic_parameter(value)
            .expect("declared value parameter"),
    ];
    (environment.intern_map(key, value), parameters)
}

fn shared_unary_dag(
    state: &mut NumericConstructionState,
    declared_type: TypeId,
    parameters: [GenericParameterId; 2],
    leaf: KnownShapeId,
    depth: usize,
) -> KnownShapeId {
    let mut shape = leaf;
    for level in 0..depth {
        shape = if level % 2 == 0 {
            state
                .intern_shape(KnownShape::Map {
                    key: shape,
                    value: shape,
                })
                .expect("shared map envelope")
        } else {
            let edges = parameters.map(|parameter| KnownShapeBinding { parameter, shape });
            state
                .intern_declared_substitution(declared_type, &edges)
                .expect("shared declared envelope")
        };
    }
    shape
}

#[test]
fn shared_unary_materialisation_uses_current_receivers_and_canonical_types() {
    use crate::compiler_frontend::ast::numeric_known_shape::materialise_known_shape;
    use crate::compiler_frontend::datatypes::builtin_type_ids;
    use moth_lexical::numeric::fixed_scalar::FixedScalar;

    let mut environment = TypeEnvironment::new();
    let (declared_type, parameters) = shared_unary_declared_map(&mut environment);
    let mut state = NumericConstructionState::new();
    let class = state.create_class().expect("numeric leaf class");
    state.note_class_family(class, NumericFamily::Whole);
    let leaf = state
        .intern_shape(KnownShape::Numeric(class))
        .expect("numeric leaf");
    let depth = 10;
    let root = shared_unary_dag(&mut state, declared_type, parameters, leaf, depth);
    let mut expected = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    for _ in 0..depth {
        expected = environment.intern_map(expected, expected);
    }
    assert_eq!(
        materialise_known_shape(&mut state, &mut environment, root)
            .expect("default materialisation"),
        expected
    );

    let receiver = builtin_type_ids::fixed_scalar(FixedScalar::U64);
    let order = state.take_authored_order();
    state.add_ordered_receiver_witness(class, receiver, None, order, &environment);
    expected = receiver;
    for _ in 0..depth {
        expected = environment.intern_map(expected, expected);
    }
    assert_eq!(
        materialise_known_shape(&mut state, &mut environment, root)
            .expect("received materialisation"),
        expected,
        "a new invocation must not reuse the earlier family default"
    );
}

#[test]
fn shared_unary_projection_preserves_child_identity_and_linear_output_size() {
    use crate::compiler_frontend::ast::numeric_known_shape::{
        exact_shape_type, project_exact_shape,
    };
    use crate::compiler_frontend::datatypes::builtin_type_ids;
    use moth_lexical::numeric::fixed_scalar::FixedScalar;
    use std::collections::HashSet;

    for depth in [8usize, 12, 16] {
        let mut environment = TypeEnvironment::new();
        let (declared_type, parameters) = shared_unary_declared_map(&mut environment);
        let mut state = NumericConstructionState::new();
        let class = state.create_class().expect("numeric leaf class");
        let leaf = state
            .intern_shape(KnownShape::Numeric(class))
            .expect("numeric leaf");
        let root = shared_unary_dag(&mut state, declared_type, parameters, leaf, depth);
        assert_eq!(
            project_exact_shape(&mut state, root).expect("unresolved projection"),
            root,
            "an unchanged shared DAG must reuse its original root"
        );
        assert_eq!(
            exact_shape_type(&mut state, &mut environment, root).expect("open shape query"),
            None
        );

        let receiver = builtin_type_ids::fixed_scalar(FixedScalar::U64);
        let order = state.take_authored_order();
        state.add_ordered_receiver_witness(class, receiver, None, order, &environment);
        let projected = project_exact_shape(&mut state, root)
            .expect("exact projection after receiver mutation");
        assert_ne!(projected, root);
        let mut distinct = HashSet::new();
        let mut pending = vec![projected];
        while let Some(shape) = pending.pop() {
            if !distinct.insert(shape) {
                continue;
            }
            match state.shape(shape) {
                KnownShape::Map { key, value } => {
                    assert_eq!(key, value, "projected map children must retain sharing");
                    pending.extend([key, value]);
                }
                KnownShape::DeclaredSubstitution { bindings, .. } => {
                    let children: Vec<_> = bindings
                        .indices()
                        .map(|index| state.declared_binding(index).shape)
                        .collect();
                    assert_eq!(children.len(), 2);
                    assert_eq!(
                        children[0], children[1],
                        "declared edges must retain sharing"
                    );
                    pending.extend(children);
                }
                KnownShape::Concrete { type_id, .. } => assert_eq!(type_id, receiver),
                _ => panic!(
                    "exact projected DAG must contain only map envelopes and concrete leaves"
                ),
            }
        }
        assert_eq!(
            distinct.len(),
            depth + 1,
            "projection output must grow with distinct input nodes, not expanded paths"
        );
        let mut expected = receiver;
        for _ in 0..depth {
            expected = environment.intern_map(expected, expected);
        }
        assert_eq!(
            exact_shape_type(&mut state, &mut environment, root).expect("closed shape query"),
            Some(expected)
        );
    }
}

#[test]
fn shared_unary_forward_predicate_finds_nested_forward_numeric_leaf() {
    use crate::compiler_frontend::ast::numeric_known_shape::shape_has_forward_leaf;
    use crate::compiler_frontend::datatypes::builtin_type_ids;
    use moth_lexical::numeric::fixed_scalar::FixedScalar;

    let mut environment = TypeEnvironment::new();
    let (declared_type, parameters) = shared_unary_declared_map(&mut environment);
    let mut state = NumericConstructionState::new();
    let concrete = state
        .intern_shape(KnownShape::Concrete {
            type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            span: None,
        })
        .expect("concrete leaf");
    let concrete_root = shared_unary_dag(&mut state, declared_type, parameters, concrete, 16);
    assert!(!shape_has_forward_leaf(&state, concrete_root));

    let class = state.create_class().expect("forward numeric class");
    let numeric = state
        .intern_shape(KnownShape::Numeric(class))
        .expect("numeric leaf");
    let numeric_root = shared_unary_dag(&mut state, declared_type, parameters, numeric, 16);
    assert!(!shape_has_forward_leaf(&state, numeric_root));
    state.mark_forward(class);
    assert!(
        shape_has_forward_leaf(&state, numeric_root),
        "the next invocation must observe a nested leaf's new forward flag"
    );
}

#[test]
fn shared_unary_leaf_pinning_processes_shared_numeric_node_once() {
    use crate::compiler_frontend::ast::numeric_construction::merged_receiver_type;
    use crate::compiler_frontend::ast::numeric_known_shape::pin_numeric_leaves;
    use crate::compiler_frontend::datatypes::builtin_type_ids;
    use crate::compiler_frontend::instrumentation::{
        AstCounter, lock_counter_test, reset_ast_counters, test_read_ast_counter,
    };
    use moth_lexical::numeric::fixed_scalar::FixedScalar;

    let _guard = lock_counter_test();
    let mut environment = TypeEnvironment::new();
    let (declared_type, parameters) = shared_unary_declared_map(&mut environment);
    let mut state = NumericConstructionState::new();
    let class = state.create_class().expect("numeric leaf class");
    state.note_class_family(class, NumericFamily::Whole);
    let leaf = state
        .intern_shape(KnownShape::Numeric(class))
        .expect("numeric leaf");
    let root = shared_unary_dag(&mut state, declared_type, parameters, leaf, 12);
    let expected = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let order = state.take_authored_order();
    state.add_ordered_receiver_witness(class, expected, None, order, &environment);
    for invocation in 1..=2 {
        reset_ast_counters();
        pin_numeric_leaves(&mut state, &environment, root, None, invocation as u64)
            .expect("pin shared numeric leaf");
        // One summary read chooses the pinned type, then one insertion compares its witness.
        // Repeated incoming edges must not repeat either operation.
        assert_eq!(
            test_read_ast_counter(AstCounter::NumericReceiverWitnessesInspected),
            2,
            "one pin invocation must read and register the shared leaf exactly once"
        );
        assert_eq!(
            merged_receiver_type(&mut state, class).expect("pinned receiver"),
            Some(expected)
        );
    }
}

#[test]
fn shared_unary_shape_pinning_applies_later_stronger_pin() {
    use crate::compiler_frontend::ast::numeric_construction::merged_receiver_type;
    use crate::compiler_frontend::datatypes::builtin_type_ids;
    use moth_lexical::numeric::fixed_scalar::FixedScalar;

    let mut environment = TypeEnvironment::new();
    let (declared_type, parameters) = shared_unary_declared_map(&mut environment);
    let mut state = NumericConstructionState::new();
    let class = state.create_class().expect("numeric leaf class");
    state.note_class_family(class, NumericFamily::Whole);
    let leaf = state
        .intern_shape(KnownShape::Numeric(class))
        .expect("numeric leaf");
    let root = shared_unary_dag(&mut state, declared_type, parameters, leaf, 12);
    let receiver = builtin_type_ids::fixed_scalar(FixedScalar::F64);
    let order = state.take_authored_order();
    state.add_ordered_receiver_witness(class, receiver, None, order, &environment);
    pin_numeric_shape(&mut state, root, NumericPin::Bound);
    assert_eq!(state.class_pinned_family(class), Some(NumericFamily::Whole));
    assert_eq!(
        merged_receiver_type(&mut state, class).expect("bound receiver"),
        Some(receiver)
    );
    pin_numeric_shape(&mut state, root, NumericPin::LoopItem);
    assert!(
        merged_receiver_type(&mut state, class).is_err(),
        "a stronger loop-item pin must revisit the shared leaf and reject its float receiver"
    );
}

#[test]
fn shared_unary_pending_producer_query_finishes_without_expanding_paths() {
    use crate::compiler_frontend::datatypes::builtin_type_ids;
    use moth_lexical::numeric::fixed_scalar::FixedScalar;

    let mut environment = TypeEnvironment::new();
    let (declared_type, parameters) = shared_unary_declared_map(&mut environment);
    let mut state = NumericConstructionState::new();
    let leaf = state
        .intern_shape(KnownShape::Concrete {
            type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            span: None,
        })
        .expect("concrete leaf");
    // Forty shared levels encode over a trillion paths but only forty-one nodes.
    let root = shared_unary_dag(&mut state, declared_type, parameters, leaf, 40);
    for _ in 0..2 {
        assert_eq!(
            state
                .next_pending_forward_producer(root)
                .expect("pending producer query"),
            None
        );
    }
}

fn register_test_forward_producer(
    state: &mut NumericConstructionState,
    class: NumericClassId,
    shape: KnownShapeId,
) -> ForwardProducerId {
    state.mark_forward(class);
    state
        .register_forward_producer(
            class,
            shape,
            deferred_numeric_expression(
                Vec::new(),
                ExpectedType::Infer,
                ValueMode::ImmutableOwned,
                None,
                DeferredExpressionSuffix::None,
            ),
            NumericPolicy::default(),
        )
        .expect("register forward producer")
}

#[test]
fn aggregate_forward_destinations_scale_with_owned_producers_and_shared_shape_pairs() {
    use crate::compiler_frontend::datatypes::builtin_type_ids;
    use crate::compiler_frontend::instrumentation::{
        AstCounter, lock_counter_test, reset_ast_counters, test_read_ast_counter,
    };
    use moth_lexical::numeric::fixed_scalar::FixedScalar;

    let _guard = lock_counter_test();
    for producer_count in [16, 32] {
        let mut environment = TypeEnvironment::new();
        let (declared_type, parameters) = shared_unary_declared_map(&mut environment);
        let mut state = NumericConstructionState::new();
        let receivers = [FixedScalar::I32, FixedScalar::I64].map(builtin_type_ids::fixed_scalar);
        let mut producers = Vec::new();
        let mut level = Vec::new();
        for index in 0..producer_count {
            let receiver = receivers[index % receivers.len()];
            let class = state.create_class().expect("independent numeric class");
            let leaf = state
                .intern_shape(KnownShape::Numeric(class))
                .expect("numeric leaf");
            producers.push((
                register_test_forward_producer(&mut state, class, leaf),
                receiver,
            ));
            level.push((leaf, receiver));
        }

        while level.len() > 1 {
            let (pairs, remainder) = level.as_chunks::<2>();
            assert!(remainder.is_empty());
            level = pairs
                .iter()
                .map(|&[(key, key_type), (value, value_type)]| {
                    let shape = state
                        .intern_shape(KnownShape::Map { key, value })
                        .expect("independent branches");
                    (shape, environment.intern_map(key_type, value_type))
                })
                .collect();
        }

        let shared_depth = 8;
        let (tree, mut expected) = level[0];
        let shape = shared_unary_dag(&mut state, declared_type, parameters, tree, shared_depth);
        for _ in 0..shared_depth {
            expected = environment.intern_map(expected, expected);
        }

        let owned = 0..state.forward_producer_checkpoint();
        reset_ast_counters();
        set_forward_destinations(&mut state, &environment, shape, expected, &owned);
        assert_eq!(
            test_read_ast_counter(AstCounter::NumericForwardDestinationProducersInspected),
            producer_count,
            "independent leaves must not rescan the argument's producer range"
        );
        assert!(
            test_read_ast_counter(AstCounter::NumericForwardDestinationShapePairsVisited)
                <= 2 * producer_count - 1 + shared_depth,
            "shared shape paths must not expand into independent visits"
        );
        for (producer, receiver) in producers {
            let (_, fragment) = state
                .claim_pending_forward_producer(producer)
                .expect("claim owned producer")
                .expect("producer still pending");
            assert_eq!(fragment.expected, ExpectedType::NumericLiteral(receiver));
        }
    }
}

#[test]
fn aggregate_forward_destinations_respect_joined_roots_range_and_structural_order() {
    use crate::compiler_frontend::ast::numeric_construction::merged_receiver_type;
    use crate::compiler_frontend::datatypes::builtin_type_ids;
    use moth_lexical::numeric::fixed_scalar::FixedScalar;

    let mut environment = TypeEnvironment::new();
    let mut state = NumericConstructionState::new();
    let leaf_class = state.create_class().expect("leaf class");
    let producer_class = state.create_class().expect("producer class");
    let unrelated_class = state.create_class().expect("unrelated class");
    let leaf = state
        .intern_shape(KnownShape::Numeric(leaf_class))
        .expect("shared numeric leaf");
    let producer_shape = state
        .intern_shape(KnownShape::Numeric(producer_class))
        .expect("producer shape before the join");
    let unrelated_shape = state
        .intern_shape(KnownShape::Numeric(unrelated_class))
        .expect("unrelated shape");

    let earlier = register_test_forward_producer(&mut state, producer_class, producer_shape);
    let first = state.forward_producer_checkpoint();
    let owned = register_test_forward_producer(&mut state, producer_class, producer_shape);
    let unrelated = register_test_forward_producer(&mut state, unrelated_class, unrelated_shape);
    let end = state.forward_producer_checkpoint();
    let later = register_test_forward_producer(&mut state, producer_class, producer_shape);
    let earlier_receiver = builtin_type_ids::fixed_scalar(FixedScalar::I16);
    let order = state.take_authored_order();
    state.add_ordered_receiver_witness(producer_class, earlier_receiver, None, order, &environment);
    state.union_classes(leaf_class, producer_class);

    let first_and_last = builtin_type_ids::fixed_scalar(FixedScalar::I64);
    let middle = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let tail = state
        .intern_shape(KnownShape::Map {
            key: leaf,
            value: leaf,
        })
        .expect("shared tail");
    let shape = state
        .intern_shape(KnownShape::Map {
            key: leaf,
            value: tail,
        })
        .expect("shared aggregate");
    let tail_receiver = environment.intern_map(middle, first_and_last);
    let repeated = environment.intern_map(first_and_last, tail_receiver);
    let expected = environment.intern_map(earlier_receiver, repeated);
    let shape = state
        .intern_shape(KnownShape::Map {
            key: leaf,
            value: shape,
        })
        .expect("distinct first path");

    // The paths contribute I16, I64, I32, I64. First-root wins would yield I16;
    // deduplicating the repeated pair on a forward walk would yield I32.
    set_forward_destinations(&mut state, &environment, shape, expected, &(first..end));
    assert_eq!(
        merged_receiver_type(&mut state, leaf_class)
            .expect("earlier class witness is not a conflict"),
        Some(earlier_receiver),
        "routing literal destinations must not add a class receiver witness"
    );
    for (producer, destination) in [
        (earlier, ExpectedType::Infer),
        (owned, ExpectedType::NumericLiteral(first_and_last)),
        (unrelated, ExpectedType::Infer),
        (later, ExpectedType::Infer),
    ] {
        let (_, fragment) = state
            .claim_pending_forward_producer(producer)
            .expect("claim producer")
            .expect("producer still pending");
        assert_eq!(fragment.expected, destination, "producer {producer:?}");
    }
}

#[test]
fn shared_unary_map_leaf_preserves_distinct_receiver_witnesses() {
    use crate::compiler_frontend::ast::numeric_construction::merged_receiver_type;
    use crate::compiler_frontend::ast::numeric_known_shape::register_shape_witness;
    use crate::compiler_frontend::datatypes::builtin_type_ids;
    use moth_lexical::numeric::fixed_scalar::FixedScalar;

    let mut environment = TypeEnvironment::new();
    let mut state = NumericConstructionState::new();
    let class = state.create_class().expect("numeric leaf class");
    let leaf = state
        .intern_shape(KnownShape::Numeric(class))
        .expect("numeric leaf");
    let root = state
        .intern_shape(KnownShape::Map {
            key: leaf,
            value: leaf,
        })
        .expect("shared numeric map");
    let key_type = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let value_type = builtin_type_ids::fixed_scalar(FixedScalar::I64);
    let receiver = environment.intern_map(key_type, value_type);
    register_shape_witness(&mut state, &environment, root, receiver, None);
    assert!(
        merged_receiver_type(&mut state, class).is_err(),
        "sharing a shape does not collapse different receiver types into one witness"
    );
}

#[test]
fn paired_union_revisits_concrete_peers_after_merging_a_bound_origin() {
    use crate::compiler_frontend::ast::numeric_construction::merged_receiver_type;
    use crate::compiler_frontend::datatypes::builtin_type_ids;
    use moth_lexical::numeric::fixed_scalar::FixedScalar;

    let environment = TypeEnvironment::new();
    let mut state = NumericConstructionState::new();
    let origin = state.create_class().expect("unbound whole class");
    state.note_class_family(origin, NumericFamily::Whole);
    let origin_shape = state
        .intern_shape(KnownShape::Numeric(origin))
        .expect("origin shape");
    let bound = state.create_class().expect("bound whole class");
    state.note_class_family(bound, NumericFamily::Whole);
    state.pin_numeric_origin(bound, NumericPin::Bound);
    let bound_shape = state
        .intern_shape(KnownShape::Numeric(bound))
        .expect("bound shape");
    let accepted_type = builtin_type_ids::fixed_scalar(FixedScalar::F32);
    let accepted = state
        .intern_shape(KnownShape::Concrete {
            type_id: accepted_type,
            span: None,
        })
        .expect("early concrete peer");
    let refused = state
        .intern_shape(KnownShape::Concrete {
            type_id: builtin_type_ids::fixed_scalar(FixedScalar::F64),
            span: None,
        })
        .expect("later concrete peer");
    // Parameter order makes the same concrete peer appear before and after a class merge.
    // The final peer has its own provenance and must follow the newly inherited pin policy.
    let left_edges = (0..4)
        .map(|parameter| KnownShapeBinding {
            parameter: GenericParameterId(parameter),
            shape: origin_shape,
        })
        .collect::<Vec<_>>();
    let right_edges = [accepted, bound_shape, accepted, refused]
        .into_iter()
        .enumerate()
        .map(|(parameter, shape)| KnownShapeBinding {
            parameter: GenericParameterId(parameter as u32),
            shape,
        })
        .collect::<Vec<_>>();
    let left = state
        .intern_declared_substitution(TypeId(0), &left_edges)
        .expect("left repeated origin envelope");
    let right = state
        .intern_declared_substitution(TypeId(0), &right_edges)
        .expect("right ordered peer envelope");

    assert!(union_shape_classes(&mut state, &environment, left, right));
    assert!(state.classes_share_root(origin, bound));
    assert_eq!(
        state.class_pinned_family(origin),
        Some(NumericFamily::Whole)
    );
    assert_eq!(
        merged_receiver_type(&mut state, origin).expect("receiver admitted before pin merge"),
        Some(accepted_type),
        "the earlier admitted witness survives while the later distinct float peer is refused"
    );
    // A subsequent traversal must observe the stronger pin rather than reuse earlier results.
    pin_numeric_shape(&mut state, origin_shape, NumericPin::LoopItem);
    assert!(union_shape_classes(&mut state, &environment, left, right));
    assert!(
        merged_receiver_type(&mut state, origin).is_err(),
        "a loop-item pin must retain the ineligible float evidence across repeated unions"
    );
}

#[test]
fn paired_refusal_observes_numeric_family_changes_between_operations() {
    let environment = TypeEnvironment::new();
    let mut state = NumericConstructionState::new();
    let pinned = state.create_class().expect("pinned whole class");
    state.note_class_family(pinned, NumericFamily::Whole);
    state.pin_numeric_origin(pinned, NumericPin::Bound);
    let pinned_shape = state
        .intern_shape(KnownShape::Numeric(pinned))
        .expect("pinned shape");
    let open = state.create_class().expect("open whole class");
    state.note_class_family(open, NumericFamily::Whole);
    let open_shape = state
        .intern_shape(KnownShape::Numeric(open))
        .expect("open shape");
    let decimal = state.create_class().expect("decimal class");
    state.note_class_family(decimal, NumericFamily::Decimal);
    let decimal_shape = state
        .intern_shape(KnownShape::Numeric(decimal))
        .expect("decimal shape");
    let pinned_map = state
        .intern_shape(KnownShape::Map {
            key: pinned_shape,
            value: pinned_shape,
        })
        .expect("shared pinned map");
    let open_map = state
        .intern_shape(KnownShape::Map {
            key: open_shape,
            value: open_shape,
        })
        .expect("shared open map");
    let decimal_map = state
        .intern_shape(KnownShape::Map {
            key: decimal_shape,
            value: decimal_shape,
        })
        .expect("shared decimal map");

    assert!(!shapes_join_refused(
        &mut state,
        &environment,
        pinned_map,
        open_map
    ));
    assert!(union_shape_classes(
        &mut state,
        &environment,
        open_map,
        decimal_map
    ));
    assert_eq!(state.class_family(open), NumericFamily::Decimal);
    for _ in 0..2 {
        assert!(
            shapes_join_refused(&mut state, &environment, pinned_map, open_map),
            "a fresh refusal traversal must see the formerly whole peer's merged decimal family"
        );
        assert!(!union_shape_classes(
            &mut state,
            &environment,
            pinned_map,
            open_map
        ));
        assert!(!state.classes_share_root(pinned, open));
    }
}
