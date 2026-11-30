//! Differential tests against the literal-replay normaliser.

use super::{Component, Decision, Guard, GuardFacts, IdentityKind, Lane, Literal, ObjectRef};
use super::{
    PortId, Post, Predicate, Product, ProjectionCongruence, Role, SupportId, intern_decision,
};
use crate::compiler_frontend::analysis::borrow_checker::check_borrows_with_projection_for_test;
use crate::compiler_frontend::public_call_summary::typed::{
    BindingPost, CellPort, Coverage, EntryPort, OpaqueClause, OpaqueDestination, OpaqueSource,
    OpaqueSources, OutputPort, PathAccess, Permission, RetainedRoute, ScalarSource,
    TypedCallAllocationFacts, ValueRef, ValueSource,
};
use crate::compiler_frontend::public_call_summary::{
    CallField, FunctionReturnAliasSummary, PublicCallMutationEffect, PublicCallParameterAccess,
    PublicCallParameterSummary, PublicCallSummary, PublicCallSummaryTransition,
    validate_call_allocation_transition,
};
use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::Arc;

#[derive(Debug, Default)]
struct WalkWork {
    visits: usize,
    replayed_literals: usize,
    arm_choices: Vec<(Predicate, bool, bool)>,
}

thread_local! {
    static WALK: RefCell<Option<(bool, WalkWork)>> = const { RefCell::new(None) };
}

fn measure_walk<T>(legacy: bool, run: impl FnOnce() -> T) -> (T, WalkWork) {
    assert!(WALK.replace(Some((legacy, WalkWork::default()))).is_none());
    let result = run();
    (result, WALK.take().unwrap().1)
}

pub(super) fn use_legacy_walk() -> bool {
    WALK.with_borrow(|walk| matches!(walk, Some((true, _))))
}

pub(super) fn visit() {
    WALK.with_borrow_mut(|walk| {
        if let Some((_, work)) = walk {
            work.visits += 1;
        }
    });
}

pub(super) fn arm_choice(predicate: Predicate, use_no: bool, use_yes: bool) {
    WALK.with_borrow_mut(|walk| {
        if let Some((_, work)) = walk {
            work.arm_choices.push((predicate, use_no, use_yes));
        }
    });
}

pub(super) fn legacy_union(left: &Lane, right: &Lane) -> Lane {
    legacy_join(left, right, &mut Vec::new(), &mut BTreeSet::new())
}

fn legacy_join(
    left: &Lane,
    right: &Lane,
    path: &mut Vec<Literal>,
    shared: &mut BTreeSet<Arc<Decision>>,
) -> Lane {
    visit();
    let Some(predicate) = left.head().into_iter().chain(right.head()).min() else {
        return match (left, right) {
            (Lane::Returning(a), Lane::Returning(b)) if a != b => Lane::Returning(a.union(b)),
            (Lane::Bottom, _) => right.clone(),
            _ => left.clone(),
        };
    };
    if let Predicate::Role(port, _) = predicate {
        let arm = |role| (left.role_arm(port, role), right.role_arm(port, role));
        let same = |(a, b): (&Lane, &Lane), (c, d): (&Lane, &Lane)| {
            std::ptr::eq(a, c) && std::ptr::eq(b, d)
        };
        let slot_input = arm(Role::Slot);
        let whole_input = arm(Role::WholeAlias);
        let projected_input = arm(Role::ProjectedAlias);
        let slot = legacy_join(slot_input.0, slot_input.1, path, shared);
        let whole = if same(whole_input, slot_input) {
            slot.clone()
        } else {
            legacy_join(whole_input.0, whole_input.1, path, shared)
        };
        let projected = if same(projected_input, slot_input) {
            slot.clone()
        } else if same(projected_input, whole_input) {
            whole.clone()
        } else {
            legacy_join(projected_input.0, projected_input.1, path, shared)
        };
        let aliases = intern_decision(
            Predicate::Role(port, Role::WholeAlias),
            projected,
            whole,
            shared,
        );
        return intern_decision(Predicate::Role(port, Role::Slot), aliases, slot, shared);
    }
    replay(path);
    if let Some(yes) = GuardFacts::under(path).meaning(predicate) {
        return legacy_join(
            left.branch(predicate, yes),
            right.branch(predicate, yes),
            path,
            shared,
        );
    }
    let mut branch = |yes| {
        path.push((predicate, yes));
        let lane = legacy_join(
            left.branch(predicate, yes),
            right.branch(predicate, yes),
            path,
            shared,
        );
        path.pop();
        lane
    };
    let no = branch(false);
    let yes = branch(true);
    if matches!(predicate, Predicate::Equal(..)) && no != yes {
        let mut agrees = |truth| {
            path.push((predicate, truth));
            let equivalent = legacy_contains(&no, &yes, path) && legacy_contains(&yes, &no, path);
            path.pop();
            equivalent
        };
        let use_no = agrees(true);
        let use_yes = agrees(false);
        arm_choice(predicate, use_no, use_yes);
        match (use_no, use_yes) {
            (true, true) => return no.min(yes),
            (true, false) => return no,
            (false, true) => return yes,
            (false, false) => {}
        }
    }
    intern_decision(predicate, no, yes, shared)
}

fn replay(path: &[Literal]) {
    WALK.with_borrow_mut(|walk| {
        if let Some((_, work)) = walk {
            work.replayed_literals += path.len();
        }
    });
}

fn legacy_contains(upper: &Lane, lower: &Lane, path: &mut Vec<Literal>) -> bool {
    visit();
    if matches!(lower, Lane::Bottom) || upper == lower {
        return true;
    }
    replay(path);
    let Some(facts) = ProjectionCongruence::empty().close(path) else {
        return true;
    };
    let Some(predicate) = upper.head().into_iter().chain(lower.head()).min() else {
        return match (upper, lower) {
            (Lane::Returning(upper), Lane::Returning(lower)) => upper.contains(lower),
            _ => false,
        };
    };
    if let Some(yes) = facts.meaning(predicate) {
        return legacy_contains(
            upper.branch(predicate, yes),
            lower.branch(predicate, yes),
            path,
        );
    }
    [false, true].into_iter().all(|yes| {
        path.push((predicate, yes));
        let contains = legacy_contains(
            upper.branch(predicate, yes),
            lower.branch(predicate, yes),
            path,
        );
        path.pop();
        contains
    })
}

fn sharing(lane: &Lane) -> Vec<usize> {
    fn walk(lane: &Lane, ids: &mut BTreeMap<*const Decision, usize>, order: &mut Vec<usize>) {
        if let Lane::Decision(decision) = lane {
            let next = ids.len();
            let id = *ids.entry(Arc::as_ptr(decision)).or_insert(next);
            order.push(id);
            if id == next {
                walk(&decision.no, ids, order);
                walk(&decision.yes, ids, order);
            }
        }
    }
    let mut order = Vec::new();
    walk(lane, &mut BTreeMap::new(), &mut order);
    order
}

fn compare_union(left: &Lane, right: &Lane) -> Lane {
    let (legacy, legacy_work) = measure_walk(true, || left.union(right));
    let (current, current_work) = measure_walk(false, || left.union(right));
    assert_eq!(current_work.arm_choices, legacy_work.arm_choices);
    assert_eq!(current, legacy);
    assert_eq!(sharing(&current), sharing(&legacy));
    current
}

fn equality(kind: IdentityKind, left: u32, right: u32) -> Predicate {
    Predicate::Equal(kind, PortId(left), PortId(right))
}

#[test]
fn local_normalisation_matches_legacy_arms_and_sharing() {
    let [ab, ac, bc] =
        [(0, 1), (0, 2), (1, 2)].map(|(a, b)| equality(IdentityKind::Allocation, a, b));
    let role = Role::WholeAlias;
    let role_port = PortId(3);
    let writable = Predicate::Writable(PortId(4));
    let derived = Predicate::DerivedFrom(PortId(4), PortId(5));
    let edits = |port| {
        Product::new(vec![Component {
            support: SupportId(0),
            alternatives: vec![Post {
                bindings: vec![(ObjectRef::Entry(PortId(port)), BindingPost::OwnSlot)],
                ..Post::default()
            }],
        }])
        .unwrap()
    };
    let products = [Product::default(), edits(0), edits(1)];
    for tests in [
        [ab, ac, bc],
        [
            Predicate::Role(role_port, Role::Slot),
            Predicate::Role(role_port, role),
            writable,
        ],
        [ab, ac, derived],
    ] {
        let mut inputs = vec![Lane::Bottom];
        for code in 0..27 {
            let literals = tests
                .into_iter()
                .zip([code % 3, code / 3 % 3, code / 9])
                .filter_map(|(test, digit)| (digit != 0).then_some((test, digit == 2)));
            let Some(guard) = Guard::new(literals) else {
                continue;
            };
            for product in &products {
                inputs.push(compare_union(&raw_guarded(&guard, product), &Lane::Bottom));
            }
        }
        for left in &inputs {
            for right in &inputs {
                compare_union(left, right);
            }
        }
    }

    // Equal projections under the leading equation still share a literal-path
    // suffix when another branch needs that same decision.
    let slot = Predicate::Role(role_port, Role::Slot);
    let guard = |role, equal| Guard::new([(slot, role), (ab, equal), (writable, true)]).unwrap();
    let left = Lane::guarded(guard(true, true), products[0].clone());
    let right = Lane::guarded(guard(false, false), products[0].clone());
    let joined = compare_union(&left, &right);
    let nodes = sharing(&joined);
    assert!(nodes.iter().copied().collect::<BTreeSet<_>>().len() < nodes.len());
}

#[test]
fn local_normalisation_matches_legacy_on_error_posts() {
    let test = equality(IdentityKind::Allocation, 3, 4);
    let guard = |truth| Guard::new([(test, truth)]).unwrap();
    let field = CallField::Field(0);
    let support = SupportId(0);
    let value_port = |parameter| EntryPort::Value {
        parameter,
        path: Box::new([]),
    };
    let row = |error| PublicCallSummary {
        parameters: (0..5)
            .map(|parameter| PublicCallParameterSummary {
                access: if parameter == 0 {
                    PublicCallParameterAccess::Mutable
                } else {
                    PublicCallParameterAccess::Shared
                },
                mutation: PublicCallMutationEffect::NoWrite,
            })
            .collect(),
        return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            ports: vec![
                EntryPort::Wrapper(0),
                value_port(1),
                EntryPort::Edge(PortId(1), field),
                value_port(2),
                value_port(3),
                value_port(4),
            ],
            support_count: 1,
            error,
            ..TypedCallAllocationFacts::default()
        })),
        escapes_builtin_failure: false,
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: true,
    };
    let opaque_result = |source| Post {
        coverage: Coverage::Unresolved(vec![OpaqueClause {
            destination: OpaqueDestination::Location(OutputPort::Result(0)),
            access: PathAccess::default(),
            sources: OpaqueSources {
                values: vec![OpaqueSource::Value(PortId(source))],
                ..OpaqueSources::default()
            },
        }]),
        ..Post::default()
    };
    let error_result = || Post {
        results: vec![(
            0,
            ValueRef {
                source: ValueSource::Scalar(ScalarSource::Independent),
                access: PathAccess::default(),
                dependencies: vec![],
            },
        )],
        ..Post::default()
    };
    let retained_route = |permission| Post {
        bindings: vec![(
            ObjectRef::Entry(PortId(0)),
            BindingPost::Projected(
                CellPort::Edge(ObjectRef::Entry(PortId(1)), field),
                RetainedRoute {
                    access: PathAccess {
                        restriction: Some(permission),
                        derived_from: None,
                    },
                    dependencies: vec![],
                },
            ),
        )],
        ..error_result()
    };
    let product = |post: &Post| {
        Product::new(vec![Component {
            support,
            alternatives: vec![post.clone()],
        }])
        .unwrap()
    };
    let admit = |previous: Option<&PublicCallSummary>, next: &PublicCallSummary| {
        validate_call_allocation_transition(previous, next, Some((None, true)))
    };
    let bottom = row(Lane::Bottom);
    assert_eq!(
        admit(None, &bottom).unwrap(),
        PublicCallSummaryTransition::Widened
    );

    for (case, posts) in [
        // The tested equality does not identify the two certificate sources.
        (
            "opaque source certificate",
            [Some(opaque_result(1)), Some(opaque_result(5))],
        ),
        (
            "retained route permission",
            [
                Some(retained_route(Permission::ReadOnly)),
                Some(retained_route(Permission::Writable)),
            ],
        ),
        ("return versus bottom", [Some(error_result()), None]),
    ] {
        let normalise_and_admit = || {
            let [no, yes] = std::array::from_fn(|index| {
                posts[index].as_ref().map_or(Lane::Bottom, |post| {
                    Lane::guarded(guard(index == 1), product(post))
                })
            });
            let error = no.union(&yes);
            assert_eq!(error.head(), Some(test), "{case}");
            for (truth, post) in [false, true].into_iter().zip(&posts) {
                assert_eq!(
                    error.for_presentation(|_| truth),
                    post.as_ref().map(product),
                    "{case}, equality is {truth}"
                );
            }
            let summary = row(error.clone());
            assert_eq!(
                admit(None, &summary).unwrap(),
                PublicCallSummaryTransition::Widened,
                "{case}"
            );
            // Widen reach without replacing the post on an already-returning arm.
            let previous = if yes == Lane::Bottom {
                bottom.clone()
            } else {
                row(no)
            };
            assert_eq!(
                admit(None, &previous).unwrap(),
                PublicCallSummaryTransition::Widened,
                "{case}"
            );
            assert_eq!(
                admit(Some(&previous), &summary).unwrap(),
                PublicCallSummaryTransition::Widened,
                "{case}"
            );
            let narrowing = admit(Some(&summary), &previous).unwrap_err();
            assert!(
                narrowing
                    .message
                    .contains("typed call postconditions narrowed"),
                "{case}: {narrowing:?}"
            );
            error
        };
        let (legacy, legacy_work) = measure_walk(true, normalise_and_admit);
        let (current, current_work) = measure_walk(false, normalise_and_admit);
        assert_eq!(
            legacy_work.arm_choices.last(),
            Some(&(test, false, false)),
            "{case}"
        );
        assert_eq!(current_work.arm_choices, legacy_work.arm_choices, "{case}");
        assert_eq!(current, legacy, "{case}");
        assert_eq!(sharing(&current), sharing(&legacy), "{case}");
    }
}

fn raw_guarded(guard: &Guard, product: &Product) -> Lane {
    guard.literals().iter().rev().fold(
        Lane::Returning(product.clone()),
        |lane, &(predicate, truth)| {
            let (no, yes) = if truth {
                (Lane::Bottom, lane)
            } else {
                (lane, Lane::Bottom)
            };
            Lane::Decision(Arc::new(Decision { predicate, no, yes }))
        },
    )
}

#[test]
fn local_normalisation_rolls_back_all_prefix_facts() {
    fn walk(remaining: &[Predicate], facts: &mut GuardFacts, path: &mut Vec<Literal>) {
        let rebuilt = GuardFacts::under(path);
        assert_eq!(*facts, rebuilt);
        let Some((&test, rest)) = remaining.split_first() else {
            return;
        };
        if let Some(truth) = rebuilt.meaning(test) {
            assert_eq!(facts.meaning(test), Some(truth));
            walk(rest, facts, path);
        } else {
            for truth in [false, true] {
                path.push((test, truth));
                facts.with_undecided((test, truth), |facts| walk(rest, facts, path));
                path.pop();
                assert_eq!(*facts, rebuilt);
            }
        }
    }
    let wrapper = PortId(4);
    let tests = [
        Predicate::Role(wrapper, Role::Slot),
        equality(IdentityKind::Allocation, 0, 2),
        equality(IdentityKind::Allocation, 1, 3),
        equality(IdentityKind::Allocation, 2, 3),
        equality(IdentityKind::Allocation, 0, 1),
        equality(IdentityKind::Cell, 0, 1),
        equality(IdentityKind::Wrapper, 4, 5),
        Predicate::Role(wrapper, Role::ProjectedAlias),
        Predicate::Writable(PortId(0)),
        Predicate::DerivedFrom(PortId(0), PortId(1)),
    ];
    walk(&tests, &mut GuardFacts::default(), &mut Vec::new());
}

#[test]
fn local_normalisation_visits_less_of_width_shaped_transfers() {
    for width in [2, 4] {
        let mut source = String::from("Holder = |n I32|\nrelay |");
        for i in 0..width {
            if i != 0 {
                source.push_str(", ");
            }
            write!(source, "h{i} ~Holder").unwrap();
        }
        source.push_str("|:\n");
        for i in 0..width {
            writeln!(source, "    ~h{i}.n = {i}").unwrap();
        }
        source.push_str("    return\n;\n");
        let fixture = PreparedHirFixture::new(&source);
        let run = || {
            check_borrows_with_projection_for_test(
                &fixture.hir,
                &fixture.hir.type_environment,
                &fixture.packages,
                &fixture.paths,
                &fixture.strings,
                &fixture.type_projection(),
            )
            .unwrap()
            .analysis
            .public_call_summaries
        };
        let (legacy, legacy_work) = measure_walk(true, run);
        let (current, current_work) = measure_walk(false, run);
        assert_eq!(legacy, current);
        assert_eq!(legacy_work.arm_choices, current_work.arm_choices);
        assert!(current_work.visits < legacy_work.visits, "width {width}");
        assert!(legacy_work.replayed_literals > 0, "width {width}");
        assert_eq!(current_work.replayed_literals, 0);
        eprintln!(
            "width {width}: visits {} -> {}, replayed literals {} -> {}",
            legacy_work.visits,
            current_work.visits,
            legacy_work.replayed_literals,
            current_work.replayed_literals
        );
    }
}
