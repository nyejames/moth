//! Differential tests against the literal-replay normaliser.

use super::{Component, Decision, Guard, GuardFacts, IdentityKind, Lane, Literal, ObjectRef};
use super::{
    PortId, Post, Predicate, Product, ProductBucket, ProjectionCongruence, Role, SnapshotLane,
    SupportId, intern_decision,
};
#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
use super::{
    SnapshotEvent, SnapshotWork, finish_sharing, measure_snapshot_root_peak,
    with_reference_snapshot_fold,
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

pub(super) fn measuring_walk() -> bool {
    WALK.with_borrow(Option::is_some)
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
        may_suspend: false,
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
        let mut source = String::from("Holder = (n I32)\nrelay {");
        for i in 0..width {
            if i != 0 {
                source.push_str(", ");
            }
            write!(source, "h{i} ~Holder").unwrap();
        }
        // This measures snapshot normalisation, not the ordered literal path.
        source.push_str(", value I32:\n");
        for i in 0..width {
            writeln!(source, "    ~h{i}.n = value").unwrap();
        }
        source.push_str("    return\n}\n");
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

#[cfg(target_pointer_width = "64")]
#[test]
fn snapshot_assembly_keeps_shared_plain_carriers_at_their_previous_sizes() {
    assert_eq!(std::mem::size_of::<Lane>(), 24);
    assert_eq!(std::mem::size_of::<Decision>(), 64);
    assert_eq!(std::mem::size_of::<Product>(), 16);
    assert_eq!(std::mem::size_of::<GuardFacts>(), 96);
}

type SnapshotTerm = (Vec<Literal>, Product);

fn snapshot_edits(ports: impl IntoIterator<Item = u32>) -> Product {
    Product::new(vec![Component {
        support: SupportId(0),
        alternatives: ports
            .into_iter()
            .map(|port| Post {
                bindings: vec![(ObjectRef::Entry(PortId(port)), BindingPost::OwnSlot)],
                ..Post::default()
            })
            .collect(),
    }])
    .unwrap()
}

fn snapshot_edit(port: u32) -> Product {
    snapshot_edits([port])
}

#[test]
fn snapshot_product_bucket_checks_equality_and_does_not_retain_posts() {
    let first = snapshot_edit(1);
    let second = snapshot_edit(2);
    // Force two distinct products into the same fingerprint bucket.
    let mut bucket = ProductBucket::One(first.downgrade());
    bucket.insert(second.downgrade());
    let hit = bucket.lookup(snapshot_edit(2).components()).unwrap();
    assert!(Arc::ptr_eq(
        hit.0.as_ref().unwrap(),
        second.0.as_ref().unwrap()
    ));
    assert!(bucket.lookup(snapshot_edit(3).components()).is_none());
    let expired = first.downgrade();
    drop(first);
    assert!(expired.upgrade().is_none());
    assert!(bucket.lookup(snapshot_edit(1).components()).is_none());
    assert!(bucket.lookup(second.components()).is_some());
}

fn snapshot_fold(terms: &[SnapshotTerm]) -> Lane {
    let mut lane = SnapshotLane::default();
    for (literals, product) in terms {
        lane.push(
            Guard::new(literals.iter().copied()).unwrap(),
            product.clone(),
        );
    }
    lane.finish()
}

fn compare_snapshot_prefixes(terms: &[SnapshotTerm]) -> Vec<Lane> {
    let mut expected = Lane::Bottom;
    let empty = snapshot_fold(&[]);
    assert_eq!(empty, expected);
    let mut prefixes = vec![empty];
    for (index, (literals, product)) in terms.iter().enumerate() {
        let guard = Guard::new(literals.iter().copied()).unwrap();
        expected = expected.union(&Lane::guarded(guard, product.clone()));
        // Rebuild the prefix so finish never changes the input to a later push.
        let length = index + 1;
        let result = snapshot_fold(&terms[..length]);
        assert_eq!(result, expected, "shape after {length} terms");
        assert_eq!(
            sharing(&result),
            sharing(&expected),
            "sharing after {length} terms"
        );
        prefixes.push(result);
    }
    prefixes
}

fn snapshot_decision(lane: &Lane, predicate: Predicate) -> &Arc<Decision> {
    let Lane::Decision(decision) = lane else {
        panic!("expected {predicate:?} decision, got {lane:?}");
    };
    assert_eq!(decision.predicate, predicate);
    decision
}

fn snapshot_posts<'a>(product: &'a Product, preserve: &'a Post) -> &'a [Post] {
    match product.components() {
        [] => std::slice::from_ref(preserve),
        [component] => {
            assert_eq!(component.support, SupportId(0));
            &component.alternatives
        }
        _ => panic!("expected a single support"),
    }
}

fn assert_snapshot_valuation(
    terms: &[SnapshotTerm],
    prefixes: &[Lane],
    holds: impl Fn(Predicate) -> bool,
) {
    // Evaluate the original terms, not their canonical guards. Match leaf
    // products against an independent union of whole posts at this valuation.
    let preserve = Post::default();
    let mut expected = BTreeSet::new();
    for (index, ((literals, product), mut lane)) in terms.iter().zip(&prefixes[1..]).enumerate() {
        if literals
            .iter()
            .all(|&(predicate, yes)| holds(predicate) == yes)
        {
            expected.extend(snapshot_posts(product, &preserve));
        }
        let actual = loop {
            match lane {
                Lane::Bottom => break &[][..],
                Lane::Returning(product) => break snapshot_posts(product, &preserve),
                Lane::Decision(decision) => {
                    lane = if holds(decision.predicate) {
                        &decision.yes
                    } else {
                        &decision.no
                    };
                }
                _ => panic!("snapshot fold produced a non-flat lane"),
            }
        };
        assert_eq!(
            actual.iter().collect::<BTreeSet<_>>(),
            expected,
            "whole posts after {} terms",
            index + 1
        );
    }
}

fn allocation_valuations() -> impl Iterator<Item = [usize; 4]> {
    // Class zero contains port 0. The other three ports can choose any class.
    (0..64).map(|code| [0, code % 4, code / 4 % 4, code / 16])
}

fn assert_snapshot_allocations(terms: &[SnapshotTerm], prefixes: &[Lane]) {
    for classes in allocation_valuations() {
        assert_snapshot_valuation(terms, prefixes, |predicate| {
            let Predicate::Equal(IdentityKind::Allocation, left, right) = predicate else {
                panic!("unexpected allocation test: {predicate:?}");
            };
            classes[left.0 as usize] == classes[right.0 as usize]
        });
    }
}

#[test]
fn snapshot_fold_preserves_the_promoted_equality_arm_and_five_node_witness() {
    let [ab, ac, ad, bd] =
        [(0, 1), (0, 2), (0, 3), (1, 3)].map(|(a, b)| equality(IdentityKind::Allocation, a, b));
    let r = snapshot_edit(0);
    let q = snapshot_edit(1);
    let terms = [
        (vec![(ab, false), (ac, false), (bd, false)], r.clone()),
        (vec![(ab, true), (ac, false), (bd, false)], r.clone()),
        (vec![(ab, true), (ac, true), (bd, false)], q.clone()),
    ];
    assert!(
        Guard::new(terms[1].0.iter().copied())
            .unwrap()
            .literals()
            .contains(&(ad, false))
    );
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let ordered = order.map(|index| terms[index].clone());
        let prefixes = compare_snapshot_prefixes(&ordered);
        assert_snapshot_allocations(&ordered, &prefixes);

        if order == [0, 1, 2] {
            // The reference picks the no arm across ab, weakening the prefix
            // but keeping the bd spelling rather than rebuilding it as ad.
            let promoted = snapshot_decision(&prefixes[2], ac);
            assert_eq!(promoted.yes, Lane::Bottom);
            let suffix = snapshot_decision(&promoted.no, bd);
            assert_eq!(suffix.no, Lane::Returning(r.clone()));
            assert_eq!(suffix.yes, Lane::Bottom);

            let result = &prefixes[3];
            let root = snapshot_decision(result, ab);
            let no = snapshot_decision(&root.no, ac);
            let yes = snapshot_decision(&root.yes, ac);
            let suffix = snapshot_decision(&no.no, bd);
            assert!(Arc::ptr_eq(suffix, snapshot_decision(&yes.no, bd)));
            assert_eq!(suffix.no, Lane::Returning(r.clone()));
            assert_eq!(suffix.yes, Lane::Bottom);
            assert_eq!(no.yes, Lane::Bottom);
            let changed = snapshot_decision(&yes.yes, ad);
            assert_eq!(changed.no, Lane::Returning(q.clone()));
            assert_eq!(changed.yes, Lane::Bottom);
            assert_eq!(
                sharing(result).into_iter().collect::<BTreeSet<_>>().len(),
                5
            );
        }
    }
}

fn unaligned_snapshot_terms() -> [SnapshotTerm; 2] {
    let [ab, ac, ad, bc] =
        [(0, 1), (0, 2), (0, 3), (1, 2)].map(|(a, b)| equality(IdentityKind::Allocation, a, b));
    [
        (vec![(bc, false)], snapshot_edit(0)),
        (vec![(ab, true), (ac, true), (ad, false)], snapshot_edit(1)),
    ]
}

#[test]
fn snapshot_fold_reduces_an_old_front_beneath_a_new_prefix() {
    let mut terms = unaligned_snapshot_terms();
    let prefixes = compare_snapshot_prefixes(&terms);
    assert_snapshot_allocations(&terms, &prefixes);

    // The new row is bottom under ab, ac and ad, but taking the old
    // front unchanged would retain a bc decision that ab and ac imply.
    let [ab, ac, ad] = [1, 2, 3].map(|port| equality(IdentityKind::Allocation, 0, port));
    let root = snapshot_decision(&prefixes[2], ab);
    let ac = snapshot_decision(&root.yes, ac);
    assert_eq!(ac.no, Lane::Returning(terms[0].1.clone()));
    let ad = snapshot_decision(&ac.yes, ad);
    assert_eq!(ad.no, Lane::Returning(terms[1].1.clone()));
    assert_eq!(ad.yes, Lane::Bottom);

    terms.reverse();
    let prefixes = compare_snapshot_prefixes(&terms);
    assert_snapshot_allocations(&terms, &prefixes);
}

fn dirty_and_skipped_snapshot_terms() -> [SnapshotTerm; 3] {
    let [first, second, suffix] = [0, 1, 2].map(|port| Predicate::Writable(PortId(port)));
    let r = snapshot_edit(0);
    [
        (vec![(first, false), (suffix, true)], r.clone()),
        (vec![(first, true), (second, true)], snapshot_edit(1)),
        (vec![(first, true), (second, false), (suffix, true)], r),
    ]
}

#[test]
fn snapshot_fold_interns_coincident_dirty_and_skipped_subtrees_at_finish() {
    let terms = dirty_and_skipped_snapshot_terms();
    let prefixes = compare_snapshot_prefixes(&terms);
    let mut transient = SnapshotLane::default();
    let mut peak = 0;
    for (guard, product) in &terms {
        transient.push(Guard::new(guard.iter().copied()).unwrap(), product.clone());
        peak = peak.max(transient.root.snapshot_size_for_test()[0]);
    }
    assert_eq!(peak, 4, "one transient duplicate decision");
    assert_eq!(transient.finish().snapshot_size_for_test()[0], 3);
    for mask in 0..8 {
        assert_snapshot_valuation(&terms, &prefixes, |predicate| {
            let Predicate::Writable(port) = predicate else {
                panic!("unexpected writable test: {predicate:?}");
            };
            mask & (1 << port.0) != 0
        });
    }

    let root = snapshot_decision(&prefixes[3], Predicate::Writable(PortId(0)));
    let dirty = snapshot_decision(&root.yes, Predicate::Writable(PortId(1)));
    let suffix = Predicate::Writable(PortId(2));
    assert!(Arc::ptr_eq(
        snapshot_decision(&root.no, suffix),
        snapshot_decision(&dirty.no, suffix),
    ));
}

#[test]
fn snapshot_fold_full_join_restores_sharing_before_finish() {
    let [first, second, third] = dirty_and_skipped_snapshot_terms();
    let terms = [first, second, third, (Vec::new(), Product::default())];
    let expected = compare_snapshot_prefixes(&terms).pop().unwrap();
    let mut accumulator = SnapshotLane::default();
    for (guard, product) in &terms[..3] {
        accumulator.push(Guard::new(guard.iter().copied()).unwrap(), product.clone());
    }
    assert!(accumulator.needs_sharing);
    accumulator.push(Guard::default(), Product::default());
    assert!(matches!(accumulator.root, Lane::Decision(_)));
    assert_eq!(sharing(&accumulator.root), sharing(&expected));
    assert!(!accumulator.needs_sharing);

    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    {
        use crate::compiler_frontend::instrumentation::{
            FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
            lock_counter_test,
        };
        let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
        let counter = [FrontendCounter::BorrowSnapshotFinishVisits];
        let before = frontend_counter_test_values(&counter);
        assert_eq!(accumulator.finish(), expected);
        assert_eq!(frontend_counter_test_values(&counter), before);
    }
    #[cfg(not(all(feature = "benchmark_counters", feature = "timers")))]
    assert_eq!(accumulator.finish(), expected);
}

#[test]
fn snapshot_fold_preserves_role_masks_permissions_and_default_products() {
    let wrapper = PortId(3);
    let [slot, whole, projected] = [Role::Slot, Role::WholeAlias, Role::ProjectedAlias]
        .map(|role| Predicate::Role(wrapper, role));
    let writable = Predicate::Writable(wrapper);
    let derived = Predicate::DerivedFrom(wrapper, PortId(4));
    let ab = equality(IdentityKind::Allocation, 0, 1);
    let ac = equality(IdentityKind::Allocation, 0, 2);
    let bc = equality(IdentityKind::Allocation, 1, 2);
    let mut terms = [
        (vec![(writable, true), (derived, false)], snapshot_edit(1)),
        (vec![(slot, true), (writable, true)], snapshot_edit(0)),
        (
            vec![(slot, false), (derived, true), (ac, false), (bc, true)],
            snapshot_edit(1),
        ),
        (vec![(whole, true), (ab, true)], snapshot_edit(0)),
        (
            vec![(slot, false), (whole, false), (writable, false)],
            snapshot_edit(0),
        ),
        (vec![(projected, true)], Product::default()),
    ];
    for _ in 0..3 {
        let prefixes = compare_snapshot_prefixes(&terms);
        for classes in allocation_valuations() {
            for role in [Role::Slot, Role::WholeAlias, Role::ProjectedAlias] {
                for (can_write, derives) in
                    [(false, false), (false, true), (true, false), (true, true)]
                {
                    assert_snapshot_valuation(&terms, &prefixes, |predicate| match predicate {
                        Predicate::Role(port, test) if port == wrapper => role == test,
                        Predicate::Equal(IdentityKind::Allocation, left, right) => {
                            classes[left.0 as usize] == classes[right.0 as usize]
                        }
                        test if test == writable => can_write,
                        test if test == derived => derives,
                        test => panic!("unexpected mixed test: {test:?}"),
                    });
                }
            }
        }
        terms.rotate_left(2);
    }
}

#[test]
fn snapshot_fold_collapses_complementary_arms_without_losing_returning_preserve() {
    let preserve = Product::default();
    let mut terms = Vec::new();
    for port in 0..8 {
        let test = Predicate::Writable(PortId(port));
        let first = port % 2 == 0;
        terms.push((vec![(test, first)], preserve.clone()));
        terms.push((vec![(test, !first)], preserve.clone()));
    }
    let prefixes = compare_snapshot_prefixes(&terms);
    assert_eq!(prefixes[0], Lane::Bottom);
    assert!(matches!(prefixes[1], Lane::Decision(_)));
    for lane in &prefixes[2..] {
        assert_eq!(*lane, Lane::Returning(preserve.clone()));
    }
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
#[test]
fn snapshot_fold_counts_only_certified_subtree_skips() {
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values, lock_counter_test,
    };

    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    let counters = [
        FrontendCounter::BorrowSnapshotRootSkips,
        FrontendCounter::BorrowSnapshotSubtreeSkips,
        FrontendCounter::BorrowSnapshotBlockedSkips,
        FrontendCounter::BorrowSnapshotFinishVisits,
        FrontendCounter::BorrowSnapshotJoinVisits,
    ];
    let count = |terms: &[SnapshotTerm]| -> [usize; 5] {
        let before = frontend_counter_test_values(&counters);
        snapshot_fold(terms);
        let after = frontend_counter_test_values(&counters);
        std::array::from_fn(|index| after[index] - before[index])
    };

    assert_eq!(count(&[]), [0; 5]);
    let [roots, skipped, _, finish_visits, _] = count(&dirty_and_skipped_snapshot_terms());
    assert_eq!(roots, 1);
    assert!(skipped > 0);
    assert_eq!(finish_visits, 4, "visit both coincident input allocations");
    let [roots, skipped, blocked, finish_visits, _] = count(&unaligned_snapshot_terms());
    assert_eq!(roots, 1);
    assert_eq!(
        skipped, 0,
        "the new leading equality refines every old path"
    );
    assert!(blocked > 0);
    assert_eq!(finish_visits, 0, "no skipped decisions to re-intern");
    let row = (
        vec![(Predicate::Writable(PortId(0)), true)],
        Product::default(),
    );
    assert_eq!(
        count(&[row.clone(), row]),
        [1, 0, 0, 0, 9],
        "all three joins enter the guarded root and both terminals"
    );
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
#[test]
fn snapshot_compaction_charges_untouched_arms_against_insertion_work() {
    let writable = |id| Predicate::Writable(PortId(id));
    const WIDE_POSTS: u32 = 256;
    for width in [32, 128] {
        for insertions in [16, 96] {
            let assemble = || {
                let mut accumulator = SnapshotLane::default();
                accumulator.push(
                    Guard::new((0..=width).map(|id| (writable(id), true))).unwrap(),
                    snapshot_edits(1..=WIDE_POSTS),
                );
                accumulator.push(
                    Guard::new([(writable(0), false)]).unwrap(),
                    snapshot_edit(0),
                );
                let before = accumulator.work.counts[SnapshotEvent::FinishVisits as usize];
                for i in 1..=insertions {
                    accumulator.push(
                        Guard::new([(writable(0), false), (writable(width + i), true)]).unwrap(),
                        snapshot_edit(0),
                    );
                    if width == 128 && i == 8 {
                        assert_eq!(
                            accumulator.work.counts[SnapshotEvent::FinishVisits as usize],
                            before,
                            "eight short inserts cannot pay for the long arm"
                        );
                    }
                }
                let sweep_visits =
                    accumulator.work.counts[SnapshotEvent::FinishVisits as usize] - before;
                (accumulator.finish(), sweep_visits)
            };
            let ((reference, _), base) =
                measure_snapshot_root_peak(|| with_reference_snapshot_fold(assemble));
            let ((candidate, sweep_visits), peak) = measure_snapshot_root_peak(assemble);
            assert_eq!(candidate, reference);
            assert_eq!(sharing(&candidate), sharing(&reference));
            assert!(peak.compactions > 0 || insertions == 16);
            // Each short insertion visits five join nodes. The single
            // decision-only walk costs at most two visits per paid visit.
            assert!(sweep_visits <= 10 * insertions as usize);
            assert_eq!(peak.hashed_posts, (WIDE_POSTS + 1 + insertions) as usize);
            assert_eq!(peak.product_duplicates, 0);
            assert_eq!(
                (peak.products, peak.product_bytes),
                (base.products, base.product_bytes)
            );
            assert_eq!(peak.duplicates, 0);
        }
    }
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
#[test]
fn snapshot_finish_counts_only_the_decision_walk_and_scratch() {
    let lane = Lane::guarded(
        Guard::new([(Predicate::Writable(PortId(0)), false)]).unwrap(),
        snapshot_edit(0),
    )
    .union(&Lane::guarded(
        Guard::new([(Predicate::Writable(PortId(0)), true)]).unwrap(),
        snapshot_edit(1),
    ));
    let Lane::Decision(root) = lane else {
        panic!("branches return different products");
    };
    let mut work = SnapshotWork::default();
    assert_eq!(finish_sharing(&root, &mut work).1, 1);
    assert_eq!(work.counts[SnapshotEvent::FinishVisits as usize], 1);
    assert_eq!(work.counts[SnapshotEvent::FinishScratchRows as usize], 2);
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
#[test]
fn snapshot_coalesces_equal_merged_products_before_decision_sweep() {
    let writable = |id| Predicate::Writable(PortId(id));
    let branches = [
        vec![(writable(0), false), (writable(1), true)],
        vec![
            (writable(0), false),
            (writable(1), false),
            (writable(2), true),
        ],
        vec![
            (writable(0), false),
            (writable(1), false),
            (writable(2), false),
        ],
    ];
    let assemble = || {
        let mut lane = SnapshotLane::default();
        lane.push(
            Guard::new(
                std::iter::once((writable(0), true))
                    .chain((100..228).map(|id| (writable(id), true))),
            )
            .unwrap(),
            snapshot_edit(0),
        );
        let guard = |prefix: &[Literal], tail: &[Literal]| {
            Guard::new(prefix.iter().chain(tail).copied()).unwrap()
        };
        for (index, prefix) in branches.iter().enumerate() {
            lane.push(
                guard(prefix, &[(writable(3), false)]),
                snapshot_edit(index as u32 + 1),
            );
            lane.push(
                guard(prefix, &[(writable(3), true), (writable(4), true)]),
                snapshot_edits(100..228),
            );
        }
        // Start the measured updates at a sharing boundary, so the setup
        // does not subsidise a sweep of the untouched long arm.
        if lane.needs_sharing {
            lane.restore_sharing();
        }
        let (_, peak) = measure_snapshot_root_peak(|| {
            for prefix in &branches {
                lane.push(
                    guard(prefix, &[(writable(3), true), (writable(4), true)]),
                    snapshot_edits(228..356),
                );
            }
        });
        (lane.finish(), peak)
    };
    let (reference, base) = with_reference_snapshot_fold(assemble);
    let (candidate, peak) = assemble();
    assert_eq!(candidate, reference);
    assert_eq!(sharing(&candidate), sharing(&reference));
    assert_eq!(
        peak.compactions, 0,
        "the inserts cannot pay to sweep the long arm"
    );
    assert!(
        peak.duplicates >= branches.len() - 1,
        "all equal suffixes are live"
    );
    assert_eq!(peak.hashed_posts, branches.len() * (128 + 256));
    assert_eq!(peak.product_duplicates, 0);
    assert_eq!(
        (peak.products, peak.product_bytes),
        (base.products, base.product_bytes)
    );
}
