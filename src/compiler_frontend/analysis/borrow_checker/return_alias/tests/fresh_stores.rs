//! Real HIR fresh-store eligibility, observed fallback and per-owner work.

use super::{ResultFixture, facts, for_each_post, named_function};
use crate::compiler_frontend::analysis::borrow_checker::types::{
    BorrowCheckReport, OptionalTransferStatus, SiteValueFacts,
};
use crate::compiler_frontend::analysis::borrow_checker::{
    BorrowChecker,
    state::{
        BorrowState, Coverage as StateCoverage, ReceiverDependency, ValueKind,
        allocation_layer::identity::{AllocId, CellId, FieldKey},
        layout::OrderKey,
    },
    transfer::{
        OperationView,
        call_publication::{CallPublicationPhase, with_call_observation_probe},
        facts::{Carrier, CarrierValue},
        observations::{ObservationBoundary, ValueObservations},
    },
};
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::{
    ids::{BlockId, LocalId},
    statements::HirStatementKind,
};
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, ExportPort, ObjectRef, ScalarSource, TypedCallAllocationFacts, ValueSource,
    guard::Predicate,
    lane::{Lane, OrderedDescriptor},
};
use crate::compiler_frontend::public_call_summary::{CallAllocationAdmission, allocation_outcomes};
use std::{cell::RefCell, collections::BTreeMap, fmt::Write as _, rc::Rc};

fn descriptor(row: &TypedCallAllocationFacts) -> Option<&OrderedDescriptor> {
    row.success
        .factors()
        .iter()
        .find_map(|factor| match factor {
            Lane::Ordered(factor) => Some(factor.descriptor.as_ref()),
            _ => None,
        })
}

fn assert_semantic_report_parity(before: &BorrowCheckReport, after: &BorrowCheckReport) {
    let [old, new] = [before, after].map(|report| &report.analysis.statement_facts);
    assert_eq!(old.len(), new.len());
    for (site, before) in old {
        let after = &new[site];
        assert_eq!(before.shared_roots, after.shared_roots, "{site:?}");
        assert_eq!(before.mutable_roots, after.mutable_roots, "{site:?}");
        assert_eq!(before.written_roots, after.written_roots, "{site:?}");
        assert_eq!(before.values, after.values, "{site:?}");
        assert!(
            after.conflicts_checked <= before.conflicts_checked,
            "{site:?}"
        );
    }
    let [old, new] = [before, after].map(|report| &report.analysis.terminator_facts);
    assert_eq!(old.len(), new.len());
    for (block, before) in old {
        let after = &new[block];
        assert_eq!(before.shared_roots, after.shared_roots, "{block:?}");
        assert_eq!(before.mutable_roots, after.mutable_roots, "{block:?}");
        assert_eq!(before.values, after.values, "{block:?}");
        assert!(
            after.conflicts_checked <= before.conflicts_checked,
            "{block:?}"
        );
    }
}

/// Accept transfers that only the expanded check declines, and count them.
///
/// The expanded check also enters a function with two parameters sharing a part, which the pruned
/// check leaves out. A caller that shares a part keeps both arguments, so neither answer hands
/// over a value that something else can read. Only the arguments that `caller` forwards to
/// `callee`, after the first `skipped`, can differ.
fn settle_pruned_transfers(
    fixture: &ResultFixture,
    expanded: &mut BorrowCheckReport,
    pruned: &BorrowCheckReport,
    [caller, callee]: [&str; 2],
    skipped: usize,
) -> usize {
    let checker = fixture.checker();
    let caller = named_function(&checker, caller);
    let callee = named_function(&checker, callee).id;
    let (site, args) = checker
        .collect_reachable_blocks(caller)
        .unwrap()
        .into_iter()
        .find_map(|id| {
            let block = checker.block_by_id_or_error(id, caller.id).unwrap();
            block
                .statements
                .iter()
                .find_map(|statement| match &statement.kind {
                    HirStatementKind::Call {
                        target: CallTarget::Local(target),
                        args,
                        ..
                    } if *target == callee => Some((statement.id, *args)),
                    _ => None,
                })
        })
        .expect("the caller forwards its arguments");
    let forwarded = &checker.module.expressions.values(args)[skipped..];
    let pruned = &pruned.analysis.statement_facts[&site].values;
    let fact = expanded
        .analysis
        .statement_facts
        .get_mut(&site)
        .expect("both checks reach the call");
    let mut settled = 0;
    let rows = fact.values.iter().map(|(id, value)| {
        let mut value = value.clone();
        if forwarded.contains(&id)
            && value.optional_transfer == OptionalTransferStatus::Borrow
            && pruned
                .get(id)
                .is_some_and(|row| row.optional_transfer == OptionalTransferStatus::Transfer)
        {
            value.optional_transfer = OptionalTransferStatus::Transfer;
            settled += 1;
        }
        (id, value)
    });
    let rows = rows.collect();
    fact.values = SiteValueFacts::from_unsorted(rows);
    settled
}

#[derive(Clone, Copy)]
struct PublicationSite(BlockId, OrderKey);

impl PublicationSite {
    fn matches(self, view: OperationView<'_>, order: OrderKey) -> bool {
        self.1 == order && view.block_successors.contains_key(&self.0)
    }
}

fn publication_site<const N: usize>(
    checker: &BorrowChecker<'_>,
    caller: &str,
    target: impl Fn(&CallTarget) -> bool,
    names: [&str; N],
) -> (PublicationSite, [LocalId; N]) {
    let function = named_function(checker, caller);
    let blocks = checker.collect_reachable_blocks(function).unwrap();
    let layout = checker.build_function_layout(function, &blocks).unwrap();
    let target = &target;
    let layout_ref = &layout;
    let mut sites = blocks.iter().flat_map(|&id| {
        let block = checker.module.block(id).unwrap();
        block.statements.iter().filter_map(move |statement| {
            let HirStatementKind::Call { target: callee, .. } = &statement.kind else {
                return None;
            };
            target(callee).then(|| {
                PublicationSite(
                    block.id,
                    layout_ref.statement_order_or_unknown(statement.id),
                )
            })
        })
    });
    let site = sites.next().expect("the authored call is present");
    assert!(
        sites.next().is_none(),
        "one call to the observed target in {caller}"
    );
    let locals = names.map(|name| {
        *layout
            .local_ids
            .iter()
            .find(|&&id| {
                checker.module.side_table.resolve_local_name(
                    id,
                    checker.path_fork,
                    checker.string_table,
                ) == Some(name)
            })
            .unwrap_or_else(|| panic!("missing {name} in {caller}"))
    });
    (site, locals)
}

fn phase_index(phase: CallPublicationPhase) -> usize {
    match phase {
        CallPublicationPhase::Sparse => 0,
        CallPublicationPhase::Mandatory => 1,
    }
}

fn field_keys<const N: usize>(
    checker: &BorrowChecker<'_>,
    name: &str,
    ordinals: [usize; N],
) -> [FieldKey; N] {
    let layout = checker
        .module
        .structs
        .iter()
        .find(|layout| {
            checker.module.side_table.resolve_struct_name(
                layout.id,
                checker.path_fork,
                checker.string_table,
            ) == Some(name)
        })
        .unwrap_or_else(|| panic!("missing HIR layout for {name}"));
    ordinals.map(|ordinal| FieldKey::Field(layout.fields[ordinal].id.0))
}

fn allocation_at(
    state: &BorrowState,
    view: OperationView<'_>,
    local: LocalId,
    fields: impl IntoIterator<Item = FieldKey>,
) -> AllocId {
    let allocation = state.resolve_alloc_path(
        view.index_of(local)
            .expect("the publication support includes the observed local"),
        view.local_mutable,
        fields,
    );
    let [id] = allocation.ids.as_slice() else {
        panic!(
            "the concrete receiver route must resolve to one allocation: {:?}",
            allocation.ids
        );
    };
    *id
}

fn net_kills(observations: &ValueObservations) -> impl Iterator<Item = &Carrier> {
    std::iter::once(&observations.tail)
        .chain(observations.splits.iter().map(|(segment, _)| segment))
        .flat_map(|segment| &segment.definite_kills)
}

#[test]
fn fresh_store_boracle_refuses_the_store_and_preserves_scalar_result_provenance() {
    use crate::compiler_frontend::analysis::borrow_checker::problem::{
        CallResultProvenance, EventKind, OriginKind, from_hir,
    };

    let fixture = ResultFixture::new(
        r#"Box = (tag I32)
Holder = (f Box)
with_result {priya ~Holder, rob ~Holder  -> I32:
    ~priya.f = Box(1)
    ~rob.f = Box(2)
    return 7
}
without_result {priya ~Holder, rob ~Holder :
    ~priya.f = Box(3)
    ~rob.f = Box(4)
}
probe {priya ~Holder, rob ~Holder  -> I32:
    value = with_result(~priya, ~rob)
    without_result(~priya, ~rob)
    return value
}
"#,
    );
    fixture.with_results(|function, checker| {
        for provider in ["with_result", "without_result"] {
            assert!(descriptor(facts(checker, function(provider))).is_some());
        }
        let problem = from_hir(
            checker.module,
            named_function(checker, "probe"),
            Some(&checker.public_call_summaries),
            Some(checker.external_package_registry),
            Some(checker.type_environment),
        )
        .unwrap();
        let effects: Vec<_> = problem
            .events()
            .iter()
            .filter_map(|event| {
                let EventKind::CallEffect(effect) = &event.kind else {
                    return None;
                };
                Some(effect)
            })
            .collect();
        let [with_result, without_result] = effects.as_slice() else {
            panic!("one observed scalar call and one void call");
        };
        for call in problem.calls() {
            assert!(
                call.opaque_stores,
                "projected stores remain outside Boracle's model"
            );
        }
        assert_eq!(problem.calls().len(), 2);
        let [result] = with_result.results.as_ref() else {
            panic!("the scalar result has its own origin");
        };
        assert_eq!(
            problem.origins()[result.origin.index()].kind,
            OriginKind::CallResult {
                call: with_result.call,
                provenance: CallResultProvenance::Fresh,
            }
        );
        assert!(without_result.results.is_empty());
    });
}

#[test]
fn fresh_store_qualification_and_refused_receivers() {
    use crate::compiler_frontend::analysis::borrow_checker::metadata::BorrowMetadataCache;

    let mut source = String::from(
        r#"Box = (tag I32)
Holder = (f Box)
Pair = (left Holder, right Holder)
PrefixView = (before Box, after Box)
Disjoint = (f Box, g Box)
Other = (f Box)
Both = (left Holder, right Holder, spare Other)
make {  -> Box:
    return Box(19)
}
none_written {pair ~Pair  -> I32:
    return 1
}
one_written {pair ~Pair :
    ~pair.left.f = Box(11)
}
disjoint_fields {holder ~Disjoint :
    ~holder.f = Box(11)
    ~holder.g = Box(21)
}
disjoint_types {holder ~Holder, other ~Other :
    ~holder.f = Box(11)
    ~other.f = Box(21)
}
singleton_cohort {both ~Both :
    ~both.right.f = Box(17)
    ~both.left.f = Box(23)
    ~both.spare.f = Box(29)
}
ordered {pair ~Pair  -> I32:
    ~pair.right.f = Box(17)
    ~pair.left.f = Box(23)
    return 1
}
retarget {pair ~Pair :
    ~pair.right.f = Box(17)
    ~pair.left.f.tag = 21
    ~pair.left.f = Box(23)
}
reverse_retarget {pair ~Pair :
    ~pair.left.f.tag = 21
    ~pair.right.f = Box(17)
    ~pair.left.f = Box(23)
}
constructor_call {pair ~Pair :
    ~pair.right.f = make()
    ~pair.left.f = Box(23)
}
observed {pair ~Pair  -> I32:
    ~pair.right.f = Box(17)
    tag = pair.left.f.tag
    ~pair.left.f = Box(23)
    return tag
}
effect {pair ~Pair, value I32 :
    ~pair.left.f.tag = value
}
interposed {pair ~Pair, value I32 :
    ~pair.left.f = Box(17)
    effect(~pair, value)
    ~pair.right.f = Box(23)
}
observe_effect {pair ~Pair, value I32  -> I32:
    interposed(~pair, value)
    return pair.left.f.tag
}
"#,
    );
    // The only dependent tag is on the entry Box under pair.left.f.
    // Only the forward/equal call writes through the replacement instead.
    let cases = [
        ("forward_equal", "retarget", "left", true),
        ("forward_apart", "retarget", "right", false),
        ("reverse_equal", "reverse_retarget", "left", false),
        ("reverse_apart", "reverse_retarget", "right", false),
    ];
    for (observer, callee, second, _) in cases {
        writeln!(
            source,
            r#"{observer} {{  -> PrefixView:
    markers = [11]
    mark = markers.get(0) catch {{
        return PrefixView(Box(0), Box(0))
    }}
    left ~= Holder(Box(mark))
    right ~= Holder(Box(12))
    pair ~= Pair(left, {second})
    {callee}(~pair)
    return PrefixView(pair.left.f, pair.right.f)
}}"#
        )
        .unwrap();
    }
    let fixture = ResultFixture::new(&source);
    let (checker, indices) = fixture.indexed();
    for (name, stage) in [
        ("none_written", false),
        ("one_written", false),
        ("disjoint_fields", false),
        ("disjoint_types", false),
        ("singleton_cohort", false),
        ("ordered", true),
    ] {
        let id = named_function(&checker, name).id;
        let mut metadata = BorrowMetadataCache::from_cold_indices(checker.module, indices.clone());
        metadata.invalidate_bodies(checker.module, [id], |_| true);
        assert_eq!(
            metadata.needs_ordered_stage(checker.module, &[id].into_iter().collect()),
            stage,
            "{name} staging decision"
        );
    }
    let [tag] = field_keys(&checker, "Box", [0]);
    let sites = cases.map(|(observer, callee, _, expected)| {
        let target = CallTarget::Local(named_function(&checker, callee).id);
        let (site, []) = publication_site(&checker, observer, |callee| *callee == target, []);
        (observer, site, expected)
    });
    let observed = Rc::new(RefCell::new([[false; 2]; 4]));
    let visits = Rc::clone(&observed);
    with_call_observation_probe(
        move |phase, view, order, _, observations| {
            for (index, (name, site, writes_fresh)) in sites.into_iter().enumerate() {
                if site.matches(view, order) {
                    let edited_entry_tags = net_kills(observations).filter(|carrier| {
                        matches!(
                            carrier,
                            Carrier::Cell(CellId::Projected(_, field), CarrierValue::Scalar, deps)
                                if *field == tag && !deps.is_empty()
                        )
                    }).count();
                    assert_eq!(
                        edited_entry_tags,
                        usize::from(!writes_fresh),
                        "{name}: receipt distinguishes the entry graph from the replacement"
                    );
                    visits.borrow_mut()[index][phase_index(phase)] = true;
                }
            }
        },
        || fixture.checker().run_cold().unwrap(),
    );
    assert_eq!(*observed.borrow(), [[true; 2]; 4]);
    fixture.with_results(|function, checker| {
        let row = facts(checker, function("ordered"));
        let ordered = descriptor(row).expect("two fresh writes qualify");
        let [stream] = ordered.streams.as_ref() else {
            panic!("the two holders can alias");
        };
        let [
            Some((first, Some(recipe))),
            Some((second, Some(later_recipe))),
        ] = [stream.operation(0), stream.operation(1)]
        else {
            panic!("both stores construct fresh named allocations");
        };
        assert_eq!(stream.len(), 2);
        assert!(first > second);
        assert!(std::sync::Arc::ptr_eq(recipe, later_recipe));
        assert_eq!(recipe.fields.len(), 1);
        for name in [
            "none_written",
            "one_written",
            "disjoint_fields",
            "disjoint_types",
            "singleton_cohort",
            "retarget",
            "reverse_retarget",
            "constructor_call",
            "observed",
            "interposed",
        ] {
            assert!(
                descriptor(facts(checker, function(name))).is_none(),
                "{name} stays joint"
            );
        }
        let observes_entry = |name, equal| {
            let observed = facts(checker, function(name));
            observed
                .success
                .for_presentation(|guard| matches!(guard, Predicate::Equal(..)) && equal)
                .unwrap()
                .components()
                .iter()
                .flat_map(|component| &component.alternatives)
                .flat_map(|post| &post.results)
                .any(|(_, result)| {
                    matches!(
                        result.source,
                        ValueSource::Scalar(ScalarSource::EntryValue(_))
                    )
                })
        };
        assert!(
            observes_entry("observed", false),
            "apart observes the old left scalar"
        );
        assert!(
            !observes_entry("observed", true),
            "equal observes the earlier new scalar"
        );
        assert!(
            observes_entry("observe_effect", false),
            "apart can still see the interposed call's input"
        );
        assert!(
            !observes_entry("observe_effect", true),
            "equal overwrites the interposed effect"
        );
    });
}

#[test]
fn fresh_store_and_snapshot_sibling_share_actual_holder() {
    use super::use_generated_call;
    use std::sync::Arc;

    let mut fixture = ResultFixture::new(
        r#"Tag = (tag I32)
Box = (tag I32)
Holder = (f Box, marker I32)
Pair = (left Holder, right Holder, tail Holder)
gate {a Tag, b Tag :
    return
}
mixed {a Tag, b Tag, pair ~Pair :
    gate(a, b)
    ~pair.right.f = Box(17)
    ~pair.left.f = Box(23)
    ~pair.tail.marker = 29
}
observe {a Tag, b Tag, pair ~Pair  -> Box, I32:
    mixed(a, b, ~pair)
    return pair.right.f, pair.right.marker
}
probe {  -> I32:
    priya ~= Holder(Box(1), 1)
    rob ~= Holder(Box(2), 2)
    pair ~= Pair(priya, rob, rob)
    box, mark = observe(Tag(0), Tag(1), ~pair)
    return box.tag + mark
}
"#,
    );
    let (gate, summary) = {
        let mut checker = fixture.checker();
        checker.build_public_call_summaries().unwrap();
        let gate = named_function(&checker, "gate").id;
        (gate, checker.public_call_summaries[&gate].clone())
    };
    let identity = use_generated_call(&mut fixture, gate);
    fixture
        .0
        .hir
        .generated_call_summaries
        .insert(identity.clone(), summary);
    let before = fixture.checker().run_cold().unwrap();
    fixture
        .0
        .hir
        .ordered_void_helpers
        .insert(identity, Arc::new(()));
    let after = fixture.checker().run_cold().unwrap();
    let checker = fixture.checker();
    let row = |name| {
        after.analysis.public_call_summaries[&named_function(&checker, name).id]
            .return_alias
            .facts()
            .unwrap()
    };
    let mixed = descriptor(row("mixed")).expect("the disjoint scalar selector stays snapshot");
    assert_eq!(
        mixed.streams[0]
            .operations()
            .filter(|(_, recipe)| recipe.is_some())
            .count(),
        2
    );
    assert_eq!(mixed.snapshot_cells.len(), 1);
    let ordinary = &before.analysis.public_call_summaries[&named_function(&checker, "observe").id]
        .return_alias
        .facts()
        .unwrap();
    assert!(row("observe").contains_transfer(ordinary));
    assert!(ordinary.contains_transfer(row("observe")));
    assert_eq!(
        before.analysis.statement_facts,
        after.analysis.statement_facts
    );
    assert_eq!(
        before.analysis.terminator_facts,
        after.analysis.terminator_facts
    );
}

#[test]
fn fresh_store_two_hop_stable_publication_preserves_mapped_operations() {
    use crate::compiler_frontend::public_call_summary::CallField;
    use crate::compiler_frontend::public_call_summary::typed::{Coverage, EntryPort, PortId, Post};
    use crate::compiler_frontend::tests::hir_fixture_support::ImportedCallFixture;

    let source = r#"$export
Box = (tag I32)
$export
FlagBox = (tag Bool)
$export
Holder = (f Box, flag FlagBox, saved Box)
$export
Pair = (left Holder, right Holder)
$export
Spare = (tag I32)
sentinel { :
    return
}
$export
writer {pair ~Pair, other ~Spare :
    ~pair.right.f = Box(17)
    ~pair.left.f = Box(23)
    ~pair.right.flag = FlagBox(true)
    ~pair.left.flag = FlagBox(false)
}
"#;
    let mut relay = String::from(
        r#"@donor Box, FlagBox, Holder, Pair, Spare, writer
ReceiptView = (first Box, second Box, first_flag FlagBox, second_flag FlagBox, saved Box)
outer {other ~Spare, pair ~Pair :
    forward(~other, ~pair)
}
forward {other ~Spare, pair ~Pair :
    writer(~pair, ~other)
}
observe {other ~Spare, pair ~Pair  -> Box, Box, FlagBox, FlagBox:
    outer(~other, ~pair)
    return pair.left.f, pair.right.f, pair.left.flag, pair.right.flag
}
probe {  -> I32:
    lender ~= Holder(Box(0), FlagBox(false), Box(0))
    old = lender.f
    holder ~= Holder(old, FlagBox(false), Box(0))
    same ~= Pair(holder, holder)
    apart ~= Pair(Holder(Box(1), FlagBox(false), Box(0)), Holder(Box(2), FlagBox(true), Box(0)))
    unused ~= Spare(3)
    first, second, first_flag, second_flag = observe(~unused, ~same)
    ~lender.f = Box(91)
    claim = same.left.f.tag
    third, fourth, third_flag, fourth_flag = observe(~unused, ~apart)
    return first.tag + second.tag + third.tag + fourth.tag + claim
}
"#,
    );
    // Use the same concrete preimage on the stable boundary itself and after
    // both forwarders. A borrow-backed Box inhabits two different cells:
    // only f is replaced, while saved keeps the same carrier payload live.
    let sites = [
        ("import_equal", true, true),
        ("import_apart", true, false),
        ("forward_equal", false, true),
        ("forward_apart", false, false),
    ];
    for (name, imported, equal) in sites {
        let call = if imported {
            "writer(~pair, ~spare)"
        } else {
            "outer(~spare, ~pair)"
        };
        let right = if equal { "left" } else { "apart" };
        writeln!(
            relay,
            r#"{name} {{  -> ReceiptView:
    items = [Box(5)]
    prior = items.get(0) catch {{
        return ReceiptView(Box(0), Box(0), FlagBox(false), FlagBox(false), Box(0))
    }}
    left ~= Holder(prior, FlagBox(false), prior)
    apart ~= Holder(Box(2), FlagBox(true), Box(6))
    pair ~= Pair(left, {right})
    spare ~= Spare(3)
    {call}
    return ReceiptView(pair.left.f, pair.right.f, pair.left.flag, pair.right.flag, pair.left.saved)
}}"#
        )
        .unwrap();
    }
    let ordinary_source = source.replace("    ~pair.right.f", "    sentinel()\n    ~pair.right.f");
    let donor = ImportedCallFixture::new(source);
    let ordinary_donor = ImportedCallFixture::new(&ordinary_source);
    let lower = |donor: &ImportedCallFixture, ordered| {
        let mut checker = ResultFixture::checker_for(&donor.donor);
        let provider = named_function(&checker, "writer").id;
        let indices = checker.build_public_call_summaries().unwrap();
        let report = checker.run_validation(|id| indices.get(&id)).unwrap();
        let row = report.analysis.public_call_summaries[&provider].clone();
        let authority = indices[&provider].ordered_descriptor();
        assert_eq!(authority.is_some(), ordered);
        (
            donor.lower_relay_with_ordered(provider, row, &relay, authority),
            authority.cloned(),
        )
    };
    let (before, _) = lower(&ordinary_donor, false);
    let (after, authority) = lower(&donor, true);
    use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;

    let vocabulary = Rc::new(RefCell::new(BTreeMap::new()));
    let receive = |fixture: &PreparedHirFixture| {
        let mut checker = ResultFixture::checker_for(fixture);
        let outer = CallTarget::Local(named_function(&checker, "outer").id);
        let [left_field, right_field] = field_keys(&checker, "Pair", [0, 1]);
        let [box_field, flag_field, saved_field] = field_keys(&checker, "Holder", [0, 1, 2]);
        let sites = sites.map(|(name, imported, equal)| {
            let (site, [pair]) = publication_site(
                &checker,
                name,
                |target| {
                    if imported {
                        matches!(target, CallTarget::CrossModule(origin)
                        if checker.module.imported_call_summaries.contains_key(origin))
                    } else {
                        *target == outer
                    }
                },
                ["pair"],
            );
            (name, site, pair, equal)
        });
        let vocabulary = Rc::clone(&vocabulary);
        let observed = Rc::new(RefCell::new([
            [None, None],
            [None, None],
            [None, None],
            [None, None],
        ]));
        let receipts = Rc::clone(&observed);
        let (report, indices) = with_call_observation_probe(
            move |phase, view, order, state, observations| {
                for (index, (name, site, pair, equal)) in sites.into_iter().enumerate() {
                    if !site.matches(view, order) {
                        continue;
                    }
                    let left = allocation_at(state, view, pair, [left_field]);
                    let saved = state.value_cell(CellId::Projected(left, saved_field));
                    let [saved] = saved else {
                        panic!("{phase:?} {name}: one separate entry carrier survives: {saved:?}");
                    };
                    let ValueKind::Allocation(old) = saved.kind else {
                        panic!("{name}: the retained carrier still contains the old Box");
                    };
                    let [dependency] = saved.deps.as_slice() else {
                        panic!("{name}: the surviving carrier keeps exactly its lookup dependency");
                    };
                    let ReceiverDependency::Lookup { entries, coverage } = dependency else {
                        panic!("{name}: expected a lookup dependency");
                    };
                    assert!(
                        matches!(entries.as_slice(), [_]),
                        "{name}: the surviving lookup names one real receiver"
                    );
                    assert_eq!(
                        *coverage,
                        StateCoverage::Complete,
                        "{name}: the lookup has one exact receiver"
                    );
                    let killed = Carrier::Cell(
                        CellId::Projected(left, box_field),
                        CarrierValue::Allocation(old.id),
                        saved.deps.clone(),
                    );
                    let kills: Vec<_> = net_kills(observations).collect();
                    assert_eq!(
                        kills,
                        [&killed],
                        "{name}: kill exactly the receiver preimage"
                    );
                    assert!(
                        observations.splits.iter().all(|(_, boundary)| !matches!(
                            boundary,
                            ObservationBoundary::Publication(_)
                        )),
                        "{name}: no introduction"
                    );

                    let [first, second, first_flag, second_flag] = [
                        [left_field, box_field],
                        [right_field, box_field],
                        [left_field, flag_field],
                        [right_field, flag_field],
                    ]
                    .map(|fields| allocation_at(state, view, pair, fields));
                    assert_ne!(
                        first, old.id,
                        "{name}: replacement is distinct from the kept Box"
                    );
                    assert_eq!(first == second, equal, "{name}: Box survivor sharing");
                    assert_eq!(
                        first_flag == second_flag,
                        equal,
                        "{name}: FlagBox survivor sharing"
                    );
                    assert_ne!(first, first_flag, "{name}: distinct recipe cohorts");

                    let mut net = ValueObservations::default();
                    net.tail.definite_kills.extend(kills.into_iter().cloned());
                    net.canonicalise_test_carriers(
                        state.canonical_test_allocations(&mut vocabulary.borrow_mut()),
                    );
                    let carrier = net.tail.definite_kills.into_iter().next().unwrap();
                    // Physical IDs are local to the receiving phase. In either
                    // phase the killed value and its lookup receiver are exactly
                    // those carried by the separate, unchanged saved field.
                    let logical = (
                        (pair, [left_field, box_field]),
                        (pair, [left_field, saved_field]),
                        *coverage,
                    );
                    let receipt = (carrier, logical);
                    let mut receipts = receipts.borrow_mut();
                    let seen = &mut receipts[index][phase_index(phase)];
                    if let Some(prior) = seen {
                        assert_eq!(
                            *prior, receipt,
                            "{name}: all receiving visits agree on the kill"
                        );
                    } else {
                        *seen = Some(receipt);
                    }
                }
            },
            || {
                let indices = checker.build_public_call_summaries().unwrap();
                let report = checker.run_validation(|id| indices.get(&id)).unwrap();
                (report, indices)
            },
        );
        let receipts = observed.take().map(|phases| {
            phases.map(|receipt| receipt.expect("each concrete call exercises both real receivers"))
        });
        (report, indices, receipts)
    };
    let (ordinary, _, ordinary_receipts) = receive(&before);
    let (ordered, indices, ordered_receipts) = receive(&after);
    assert_eq!(ordinary_receipts, ordered_receipts);
    for [(_, sparse), (_, mandatory)] in &ordered_receipts {
        assert_eq!(
            sparse, mandatory,
            "the net kill does not depend on the receiver"
        );
    }
    let checker = ResultFixture::checker_for(&after);
    let authority = authority.unwrap();
    let operations = |descriptor: &OrderedDescriptor| {
        descriptor
            .streams
            .iter()
            .flat_map(|stream| stream.operations())
            .map(|(port, recipe)| {
                let EntryPort::Edge(holder, field) = descriptor.ports[port.0 as usize] else {
                    panic!("the store targets an edge");
                };
                let EntryPort::Value { parameter, path } = &descriptor.ports[holder.0 as usize]
                else {
                    panic!("the edge has a formal-relative holder");
                };
                (*parameter, path.to_vec(), field, recipe.cloned())
            })
            .collect::<Vec<_>>()
    };
    let authored = operations(&authority);
    assert_eq!(authored.len(), 4);
    let pair_routes: Vec<_> = authored
        .iter()
        .map(|(parameter, path, field, _)| {
            assert_eq!(*parameter, 0);
            (path.as_slice(), *field)
        })
        .collect();
    assert_eq!(
        pair_routes,
        [
            (&[CallField::Field(1)][..], CallField::Field(0)),
            (&[CallField::Field(0)][..], CallField::Field(0)),
            (&[CallField::Field(1)][..], CallField::Field(1)),
            (&[CallField::Field(0)][..], CallField::Field(1)),
        ]
    );
    for subsequence in authored.as_chunks::<2>().0 {
        assert!(subsequence.iter().all(|(_, _, _, recipe)| recipe.is_some()));
        assert_eq!(subsequence[0].3, subsequence[1].3);
    }
    assert_ne!(
        authored[0].3, authored[2].3,
        "swapping recipes changes the proof"
    );
    let permuted = authored
        .into_iter()
        .map(|(formal, path, field, recipe)| {
            assert_eq!(formal, 0);
            (1, path, field, recipe)
        })
        .collect::<Vec<_>>();
    for name in ["forward", "outer"] {
        let id = named_function(&checker, name).id;
        let descriptor = indices[&id]
            .ordered_descriptor()
            .expect("the actually used hop qualifies");
        assert_eq!(
            operations(descriptor),
            permuted,
            "{name} keeps the typed sequence"
        );
    }
    let observer = named_function(&checker, "observe").id;
    let [old, new] = [&ordinary, &ordered].map(|report| {
        report.analysis.public_call_summaries[&observer]
            .return_alias
            .facts()
            .unwrap()
    });
    // The ordinary stable row opens additional entry support for preserving
    // the input graph. Compare the actual post graph in a shared vocabulary;
    // transfer containment deliberately requires identical entry vocabularies.
    let exact_graph =
        |row: &TypedCallAllocationFacts, equal: bool| {
            assert!(!row.success.contains_ordered());
            let selected = row.success.for_presentation(|guard| {
            let Predicate::Equal(_, left, right) = guard else {
                return false;
            };
            if !equal {
                return false;
            }
            matches!(
                (&row.ports[left.0 as usize], &row.ports[right.0 as usize]),
                (
                    EntryPort::Value { parameter: 1, path: left },
                    EntryPort::Value { parameter: 1, path: right },
                ) if matches!((left.as_ref(), right.as_ref()),
                    ([CallField::Field(0), left @ ..], [CallField::Field(1), right @ ..])
                        | ([CallField::Field(1), left @ ..], [CallField::Field(0), right @ ..])
                        if left == right)
            )
        }).expect("each physical arrangement is feasible");
            let mut graph = Post::default();
            for component in selected.components() {
                let [post] = component.alternatives.as_slice() else {
                    panic!("the exact arrangement has a single graph per component");
                };
                assert_eq!(post.coverage, Coverage::Complete);
                assert!(post.bindings.is_empty() && post.families.is_empty());
                graph
                    .cells
                    .extend(post.cells.iter().cloned().map(|(mut cell, value)| {
                        if let CellPort::Edge(ObjectRef::Entry(port), _) = &mut cell {
                            let EntryPort::Value { parameter: 1, path } =
                                &row.ports[port.0 as usize]
                            else {
                                panic!("only the Pair's holders are edited");
                            };
                            let [CallField::Field(holder @ 0..=1)] = path.as_ref() else {
                                panic!("the target is a named sibling holder");
                            };
                            *port = PortId(*holder);
                        }
                        (cell, value)
                    }));
                graph.results.extend_from_slice(&post.results);
                graph.retained.extend_from_slice(&post.retained);
            }
            graph.cells.sort_unstable();
            graph.results.sort_unstable();
            graph.retained.sort_unstable();
            graph
        };
    for equal in [false, true] {
        let graph = exact_graph(new, equal);
        assert_eq!(exact_graph(old, equal), graph, "equal={equal}");
        let results: Vec<_> = graph
            .results
            .iter()
            .map(|(_, value)| &value.source)
            .collect();
        assert_eq!(results.len(), 4);
        assert_eq!(results[0] == results[1], equal);
        assert_eq!(results[2] == results[3], equal);
        assert_ne!(results[0], results[2]);
    }
    assert_semantic_report_parity(&ordinary, &ordered);
}

#[test]
fn fresh_store_same_winner_keeps_store_and_loan_alternatives() {
    let source = r#"Box = (tag I32)
Holder = (f Box, items [I32])
Pair = (left Holder, right Holder)
StoreView = (earlier Box, later Box, winner I32)
stores {pair ~Pair  -> I32:
    ~pair.left.f = Box(17)
    ~pair.right.f = Box(23)
    return pair.right.f.tag
}
loans {pair ~Pair, incoming [I32]  -> I32:
    ~pair.left.f = Box(17)
    ~pair.left.items = incoming
    ~pair.right.f = Box(23)
    return pair.right.f.tag
}
observe_stores {pair ~Pair  -> Box, Box:
    winner = stores(~pair)
    return pair.left.f, pair.right.f
}
observe_loans {pair ~Pair, incoming [I32]  -> [I32]:
    winner = loans(~pair, incoming)
    return pair.right.items
}
save_prior {pair ~Pair  -> Box, Box, Box:
    first = Box(17)
    ~pair.left.f = first
    ~pair.right.f = Box(23)
    return first, pair.left.f, pair.right.f
}
probe_stores {  -> StoreView:
    left ~= Holder(Box(1), [1])
    right ~= Holder(Box(2), [2])
    pair ~= Pair(left, right)
    winner = stores(~pair)
    return StoreView(pair.left.f, pair.right.f, winner)
}
probe {  -> I32:
    priya ~= Holder(Box(1), [1])
    rob ~= Holder(Box(2), [2])
    pair ~= Pair(priya, rob)
    incoming ~= [3]
    winner = loans(~pair, incoming)
    held = pair.right.items
    ~incoming.push(4)
    return winner + held.length()
}
"#;
    let apart = ResultFixture::new(source);
    let equal = ResultFixture::new(&source.replace("Pair(priya, rob)", "Pair(priya, priya)"));
    apart
        .checker()
        .run_cold()
        .expect("a disjoint loan survives");
    let failure = equal
        .checker()
        .run_cold()
        .unwrap_err()
        .into_draft_or_infrastructure()
        .expect("the observed loan aliases the edited input");
    let diagnostics = crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test(
        crate::compiler_frontend::compiler_messages::DiagnosticBag::from(failure), None,
    );
    assert_eq!(
        diagnostics.first().unwrap().descriptor().code,
        "MOTH-BORROW-0007"
    );

    for equal in [false, true] {
        use crate::compiler_frontend::public_call_summary::{CallField, CallParameterPath};

        let store_source = if equal {
            source.replace("Pair(left, right)", "Pair(left, left)")
        } else {
            source.to_owned()
        };
        let fixture = ResultFixture::new(&store_source);
        let checker = fixture.checker();
        let anchors = [0, 1].map(|holder| {
            ObjectRef::Exact(ExportPort::Cell(CallParameterPath {
                index: 0,
                path: vec![CallField::Field(holder), CallField::Field(0)],
            }))
        });
        let target = CallTarget::Local(named_function(&checker, "stores").id);
        let (site, [pair]) = publication_site(
            &checker,
            "probe_stores",
            |callee| *callee == target,
            ["pair"],
        );
        let [left_field, right_field] = field_keys(&checker, "Pair", [0, 1]);
        let [box_field] = field_keys(&checker, "Holder", [0]);
        let observed = Rc::new(RefCell::new([[false; 2]; 2]));
        let visits = Rc::clone(&observed);
        with_call_observation_probe(
            move |phase, view, order, state, _| {
                if !site.matches(view, order) {
                    return;
                }
                let phase = phase_index(phase);
                let pair_slot = view.index_of(pair).expect("the call receives pair");
                // This is an ordinary snapshot row. The two independent stores
                // export different exact cell anchors when the holders are apart.
                // Under equality either route can name the single surviving anchor.
                let exact = anchors.each_ref().map(|anchor| {
                    state.call_site_id(
                        order,
                        false,
                        state.call_export_coordinate(anchor),
                        false,
                        site.0,
                        view.block_successors,
                    )
                });
                let boxes = [left_field, right_field].map(|field| {
                    let value =
                        state.resolve_alloc_path(pair_slot, view.local_mutable, [field, box_field]);
                    match value.ids.as_slice() {
                        [] if phase == 0 => None, // a sparse support can omit the other route
                        [id] => Some(*id),
                        other => panic!(
                            "equal={equal} receiver {phase}: expected one Box on {field:?}, found {other:?}"
                        ),
                    }
                });
                for (index, id) in boxes.into_iter().enumerate() {
                    if let Some(id) = id {
                        assert!(
                            if equal {
                                exact.contains(&id)
                            } else {
                                id == exact[index]
                            },
                            "equal={equal} receiver {phase}: store {index} must be fresh at this call"
                        );
                        visits.borrow_mut()[phase][index] = true;
                    }
                }
                if let [Some(left), Some(right)] = boxes {
                    assert_eq!(left == right, equal, "apart keeps the earlier fresh object");
                }
            },
            || checker.run_cold().unwrap(),
        );
        assert_eq!(*observed.borrow(), [[true; 2]; 2]);
    }

    apart.with_results(|function, checker| {
        for name in ["stores", "loans"] {
            let id = function(name);
            let row = facts(checker, id);
            assert!(descriptor(row).is_none(), "the read keeps the component joint");
            let select = |equal| {
                row.success.for_presentation(|guard| matches!(guard, Predicate::Equal(..)) && equal).unwrap()
            };
            for (equal, expected) in [(false, 2), (true, 1)] {
                let selected = select(equal);
                let mut fresh_cells = 0;
                let mut winners = 0;
                for post in selected.components().iter().map(|component| {
                    let [post] = component.alternatives.as_slice() else {
                        panic!("known equality has one whole alternative");
                    };
                    post
                }) {
                    fresh_cells += post.cells.iter().filter(|(cell, value)| {
                        matches!(cell, CellPort::Edge(ObjectRef::Entry(_), _))
                            && matches!(value, crate::compiler_frontend::public_call_summary::typed::CellPost::Replace(values)
                                if values.iter().flatten().any(|value|
                                    matches!(value.source, ValueSource::Allocation(ObjectRef::Exact(ExportPort::Cell(_))))))
                    }).count();
                    for (_, result) in &post.results {
                        assert_eq!(result.source, ValueSource::Scalar(ScalarSource::Independent));
                        winners += 1;
                    }
                }
                assert_eq!(fresh_cells, expected, "{name} equal={equal}");
                assert_eq!(winners, 1);
            }
            let function = named_function(checker, name);
            let previous = &checker.public_call_summaries[&id];
            for keep_equal in [false, true] {
                let mut narrowed = row.clone();
                narrowed.success = Lane::Returning(select(keep_equal));
                let admission = CallAllocationAdmission::new(
                    &previous.parameters,
                    Some(&narrowed),
                    Some(allocation_outcomes(&function.return_contract)),
                ).expect("the narrowed row has the same signature");
                assert!(admission.transition(Some(previous)).is_err(), "{name} lost a whole alternative");
            }
        }
        let returns = |name, equal| {
            let row = facts(checker, function(name));
            row.success
                .for_presentation(|guard| matches!(guard, Predicate::Equal(..)) && equal)
                .unwrap()
                .components()
                .iter()
                .flat_map(|component| &component.alternatives)
                .flat_map(|post| &post.results)
                .map(|(slot, result)| (*slot, result.source.clone()))
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        for equal in [false, true] {
            let stores = returns("observe_stores", equal);
            assert!(stores.values().all(|source| matches!(source, ValueSource::Allocation(ObjectRef::Exact(_)))));
            assert_eq!(stores[&0] == stores[&1], equal);
            let loans = returns("observe_loans", equal);
            let row = facts(checker, function("observe_loans"));
            assert_eq!(matches!(&loans[&0], ValueSource::Allocation(ObjectRef::Entry(port))
                if port.parameter(&row.ports) == 1), equal);
            let saved = returns("save_prior", equal);
            assert_eq!(saved.len(), 3);
            assert!(saved.values().all(|source| matches!(source, ValueSource::Allocation(ObjectRef::Exact(_)))));
            assert_eq!(saved[&0] == saved[&1], !equal, "apart keeps the prior object in both the result and its store");
            assert_eq!(saved[&1] == saved[&2], equal, "equal leaves only the later object in the cell");
            assert_ne!(saved[&0], saved[&2], "escaping the earlier object keeps it alive");
        }
    });
}

#[test]
fn fresh_store_failed_prefix_keeps_graph_and_executed_retention() {
    let fixture = ResultFixture::new(
        r#"Box = (tag I32)
Holder = (f Box)
Pair = (left Holder, right Holder)
Saved = (items [I32])
replace {pair ~Pair :
    ~pair.right.f = Box(17)
    ~pair.left.f = Box(23)
}
stop {  -> !:
    loop true {
    }
}
failed {pair ~Pair, saved ~Saved, incoming [I32], map ~[String -> I32]  -> I32, Error!:
    replace(~pair)
    ~saved.items = incoming
    return ~map.remove("missing")!
}
bottom {pair ~Pair, saved ~Saved, incoming [I32], map ~[String -> I32]  -> !:
    unused = failed(~pair, ~saved, incoming, ~map) catch then 0
    stop()
}
probe {  -> I32:
    pair ~= Pair(Holder(Box(1)), Holder(Box(2)))
    saved ~= Saved([1])
    map ~= ["present" -> 9]
    result = failed(~pair, ~saved, [2], ~map) catch then 0
    return result + pair.left.f.tag + map.length()
}
"#,
    );
    fixture
        .checker()
        .run_cold()
        .expect("actual failed call sees the executed prefix");
    fixture.with_results(|function, checker| {
        let provider = facts(checker, function("replace"));
        assert!(descriptor(provider).is_some());
        assert!(provider.may_retain.is_empty());
        for name in ["failed", "bottom"] {
            let row = facts(checker, function(name));
            assert!(descriptor(row).is_none());
            assert!(row.executed_may_retain(2));
            for parameter in [0, 1] {
                assert!(row.permissions.iter().any(|permission| permission.target.roots().iter()
                    .any(|port| port.parameter(&row.ports) == parameter)));
            }
        }
        let failed = facts(checker, function("failed"));
        let mut fresh = false;
        for_each_post(&failed.error, |post| {
            assert!(post.families.is_empty(), "removal is success only");
            fresh |= post.cells.iter().any(|(cell, post)| {
                matches!(cell, CellPort::Edge(ObjectRef::Entry(holder), _)
                    if holder.parameter(&failed.ports) == 0)
                    && matches!(post, crate::compiler_frontend::public_call_summary::typed::CellPost::Replace(values)
                        if values.iter().flatten().any(|value|
                            matches!(value.source, ValueSource::Allocation(ObjectRef::Exact(ExportPort::Cell(_))))))
            });
        });
        assert!(fresh, "the error edge keeps an actual new object");
        let bottom = facts(checker, function("bottom"));
        assert_eq!(bottom.success, Lane::Bottom);
        assert_eq!(bottom.error, Lane::Bottom);
    });
}

#[test]
fn forwarded_fresh_validation_omits_only_unobserved_readonly_preimages() {
    use crate::compiler_frontend::analysis::borrow_checker::return_alias::{
        index::{EntryObservations, SparseFunction},
        test_support::entry_value_port,
    };
    use crate::compiler_frontend::public_call_summary::CallField;
    use crate::compiler_frontend::public_call_summary::typed::guard::IdentityKind;
    use std::cell::Cell;

    let source = r#"Box = (tag I32)
Holder = (f Box)
writer {first ~Holder, second ~Holder :
    ~first.f = Box(1)
    ~second.f = Box(2)
}
forward {first ~Holder, second ~Holder :
    writer(~first, ~second)
}
unproved {first ~Holder, second ~Holder, unused Box :
    writer(~first, ~second)
}
see {a Box, b Box :
    return
}
concrete {old Box  -> I32:
    first ~= Holder(old)
    second ~= Holder(old)
    see(first.f, second.f)
    forward(~first, ~second)
    return old.tag + first.f.tag + second.f.tag
}
"#;
    let restore = |index: &mut SparseFunction| {
        let [left, right] = [0, 1].map(|formal| {
            entry_value_port(&index.ports, formal, &[CallField::Field(0)])
                .expect("validation leaves the incoming allocation port intact")
        });
        index.validation = Box::new([EntryObservations {
            wrappers: Vec::new(),
            identities: vec![Predicate::Equal(IdentityKind::Allocation, left, right)],
        }]);
    };
    let fixture = ResultFixture::new(source);
    let mut checker = fixture.checker();
    let indices = checker.build_public_call_summaries().unwrap();
    let forward = named_function(&checker, "forward");
    let unproved = named_function(&checker, "unproved");
    let count = |index: &SparseFunction, function| {
        let mut alternatives = 0;
        index
            .visit_validation_entries(function, |entry| {
                assert!(entry.equal_alternative);
                alternatives += 1;
                Ok(())
            })
            .unwrap();
        alternatives
    };
    for function in [forward, unproved] {
        assert!(indices[&function.id].ordered_descriptor().is_some());
    }
    assert_eq!(count(&indices[&forward.id], forward), 0);
    assert_eq!(count(&indices[&unproved.id], unproved), 1);
    let mut reference = indices[&forward.id].clone();
    restore(&mut reference);
    assert_eq!(count(&reference, forward), 1);

    let names = ["first", "second", "old"];
    let see = named_function(&checker, "see").id;
    let (before, _) = publication_site(
        &checker,
        "concrete",
        |t| *t == CallTarget::Local(see),
        names,
    );
    let (after, [first, second, old]) = publication_site(
        &checker,
        "concrete",
        |t| *t == CallTarget::Local(forward.id),
        names,
    );
    let [field] = field_keys(&checker, "Holder", [0]);
    let seen = Rc::new(Cell::new((false, false)));
    let seen_by_probe = Rc::clone(&seen);
    let pruned = with_call_observation_probe(
        move |phase, view, order, state, _| {
            if phase != CallPublicationPhase::Mandatory
                || (!before.matches(view, order) && !after.matches(view, order))
            {
                return;
            }
            let old = allocation_at(state, view, old, []);
            let [left, right] =
                [first, second].map(|local| allocation_at(state, view, local, [field]));
            let (saw_before, saw_after) = seen_by_probe.get();
            if before.matches(view, order) {
                assert_eq!([left, right], [old, old]);
                seen_by_probe.set((true, saw_after));
            } else {
                assert!(left != old && right != old && left != right);
                seen_by_probe.set((saw_before, true));
            }
        },
        || checker.run_validation(|id| indices.get(&id)).unwrap(),
    );
    assert_eq!(seen.get(), (true, true));
    let mut checker = fixture.checker();
    checker.build_public_call_summaries().unwrap();
    let mut expanded = checker
        .run_validation(|id| {
            if id == forward.id {
                Some(&reference)
            } else {
                indices.get(&id)
            }
        })
        .unwrap();

    let settled =
        settle_pruned_transfers(&fixture, &mut expanded, &pruned, ["forward", "writer"], 0);
    assert_eq!(settled, 2);
    assert_semantic_report_parity(&expanded, &pruned);
    assert_eq!(
        expanded.analysis.advisory_drop_sites,
        pruned.analysis.advisory_drop_sites
    );

    let duplicate =
        ResultFixture::new(&source.replace("forward(~first, ~second)", "forward(~first, ~first)"));
    let diagnostic = |expanded| {
        let mut checker = duplicate.checker();
        let mut indices = checker.build_public_call_summaries().unwrap();
        if expanded {
            let owner = named_function(&checker, "forward");
            restore(indices.get_mut(&owner.id).unwrap());
        }
        checker
            .run_validation(|id| indices.get(&id))
            .expect_err("the same mutable holder cannot be acquired twice")
            .into_draft_or_infrastructure()
            .expect("the conflict must be a typed diagnostic")
    };
    let [pruned, expanded] = [false, true].map(diagnostic);
    assert!(pruned.code().starts_with("MOTH-BORROW-"));
    assert_eq!(format!("{pruned:?}"), format!("{expanded:?}"));
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
mod work {
    use super::{
        ResultFixture, assert_semantic_report_parity, descriptor, named_function,
        settle_pruned_transfers,
    };
    use crate::compiler_frontend::analysis::borrow_checker::{
        final_hir_void_helper, return_alias::index::SparseFunction,
        return_alias::test_support::use_generated_call,
    };
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter::*, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };
    use crate::compiler_frontend::public_call_summary::FunctionReturnAliasSummary;
    use std::{fmt::Write, sync::Arc};

    #[test]
    fn fresh_store_work_stays_at_writer_scale_at_both_hops() {
        let _lock = lock_counter_test();
        let _capture = capture_counters_for_test();
        let counters = [
            BorrowSnapshotPresentations,
            BorrowOrderedRetainedExtractionPairs,
            BorrowSnapshotArmVisits,
            BorrowOrderedRemovedExtractionPairs,
            BorrowOrderedExtractionSeeds,
            BorrowOrderedExtractionSteps,
            BorrowOrderedExtractionConstructors,
            BorrowOrderedReceiverConstructors,
            BorrowOrderedCandidateOperations,
        ];
        let owners = ["writer", "forward", "outer"];
        let observers = ["observe_writer", "observe_forward", "observe_outer"];
        for width in [2, 4, 6] {
            let mut source = String::from(
                "Tag = (tag I32)\ngate {a Tag, b Tag :\n    return\n}\nBox = (tag I32)\nHolder = (f Box)\n",
            );
            let mut formals = String::from("a Tag, b Tag");
            let mut actuals = String::from("a, b");
            let mut reversed = String::from("a, b");
            for index in 0..width {
                write!(formals, ", h{index} ~Holder").unwrap();
                write!(actuals, ", ~h{index}").unwrap();
                let reversed_index = width - index - 1;
                write!(reversed, ", ~h{reversed_index}").unwrap();
            }
            writeln!(source, "outer {{{formals} :\n    forward({reversed})\n}}").unwrap();
            writeln!(source, "forward {{{formals} :\n    writer({actuals})\n}}").unwrap();
            writeln!(source, "writer {{{formals} :\n    gate(a, b)").unwrap();
            for index in 0..width {
                writeln!(source, "    ~h{index}.f = Box({index})").unwrap();
            }
            source.push_str("}\n");
            writeln!(source, "gate_only {{{formals} :\n    gate(a, b)\n}}").unwrap();
            for (owner, observer) in owners.into_iter().zip(observers) {
                writeln!(
                    source,
                    "{observer} {{{formals}  -> Box:\n    {owner}({actuals})\n    return h0.f\n}}"
                )
                .unwrap();
            }
            let mut fixture = ResultFixture::new(&source);
            let (gate, summary) = {
                let mut checker = fixture.checker();
                checker.build_public_call_summaries().unwrap();
                let gate = named_function(&checker, "gate").id;
                (gate, checker.public_call_summaries[&gate].clone())
            };
            assert!(matches!(
                summary.return_alias,
                FunctionReturnAliasSummary::Known(_)
            ));
            assert!(final_hir_void_helper(&fixture.0.hir, gate));
            let identity = use_generated_call(&mut fixture, gate);
            let gate_only = named_function(&fixture.checker(), "gate_only").entry;
            let gate_call = fixture
                .0
                .hir
                .blocks
                .iter_mut()
                .find(|block| block.id == gate_only)
                .unwrap()
                .statements
                .iter_mut()
                .find_map(|statement| match &mut statement.kind {
                    super::HirStatementKind::Call { target, .. } => Some(target),
                    _ => None,
                })
                .expect("the independent gate-only control calls the same target");
            *gate_call = super::CallTarget::Generated(Box::new(identity.clone()));
            fixture
                .0
                .hir
                .generated_call_summaries
                .insert(identity.clone(), summary);
            let measure = |fixture: &ResultFixture| {
                let mut checker = fixture.checker();
                let prior = checker.build_public_call_summaries().unwrap();
                let mut indices = rustc_hash::FxHashMap::default();
                let mut measure_owner = |name| {
                    let owner = named_function(&checker, name);
                    let position = checker
                        .module
                        .functions
                        .iter()
                        .position(|function| function.id == owner.id)
                        .unwrap();
                    reset_frontend_counters();
                    SparseFunction::rebuild_sparse_for(&checker, [position], &mut indices, &prior)
                        .unwrap();
                    let facts = indices[&owner.id]
                        .evaluate_canonical(&checker, owner)
                        .unwrap();
                    let work = frontend_counter_test_values(&counters);
                    (facts, work)
                };
                let work_by_owner = owners.map(&mut measure_owner);
                let (_, gate_work) = measure_owner("gate_only");
                let report = checker.run_validation(|id| prior.get(&id)).unwrap();
                (report, work_by_owner, gate_work)
            };
            let (mut ordinary, before, _) = measure(&fixture);
            fixture
                .0
                .hir
                .ordered_void_helpers
                .insert(identity, Arc::new(()));
            let (ordered, after, gate_work) = measure(&fixture);
            // The two leading tags aren't replaced, so their rows still have to match.
            let forwarded = [["outer", "forward"], ["forward", "writer"]].map(|site| (site, 2));
            // Each observer also reads `h0` after its call.
            let observed = observers
                .into_iter()
                .zip(owners)
                .map(|(observer, owner)| ([observer, owner], 3));
            for (site, skipped) in forwarded.into_iter().chain(observed) {
                settle_pruned_transfers(&fixture, &mut ordinary, &ordered, site, skipped);
            }
            assert_semantic_report_parity(&ordinary, &ordered);
            assert_eq!(
                ordinary.analysis.advisory_drop_sites,
                ordered.analysis.advisory_drop_sites
            );
            let checker = fixture.checker();
            for ((name, observer), ((old_row, old), (new_row, new))) in owners
                .into_iter()
                .zip(observers)
                .zip(before.into_iter().zip(after))
            {
                assert!(descriptor(&old_row).is_none());
                let descriptor =
                    descriptor(&new_row).expect("fresh provider or forwarder must qualify");
                assert!(
                    descriptor.snapshot_cells.is_empty(),
                    "only the gate is a non-stream support"
                );
                assert_eq!(
                    descriptor.streams[0]
                        .operations()
                        .filter(|(_, recipe)| recipe.is_some())
                        .count(),
                    width,
                );
                assert!(
                    new[0] < old[0] && new[1] < old[1],
                    "{name}/{width}: {old:?} -> {new:?}"
                );
                assert_eq!(
                    &new[3..6],
                    &[width * (width - 1) / 2, 1, width],
                    "{name}/{width}"
                );
                if name == "writer" {
                    assert!(
                        new[0] <= 1 && new[1] <= 1,
                        "only the independent gate may replay"
                    );
                    assert_eq!(
                        new[2], gate_work[2],
                        "no arm visits beyond the independent gate"
                    );
                    assert_eq!(
                        old[8], width,
                        "the ordinary writer presents the same HIR candidates"
                    );
                    assert_eq!(new[8], width, "count each fresh HIR candidate exactly once");
                    assert_eq!(new[6], width);
                    assert_eq!(new[7], 0);
                } else {
                    assert_eq!(
                        &new[..3],
                        &[0, 0, 0],
                        "forwarded stream does not reopen snapshot arms"
                    );
                    assert_eq!(
                        [old[8], new[8]],
                        [0, 0],
                        "forwarding does not author HIR writes"
                    );
                    assert_eq!(&new[6..8], &[0, width], "one real receiving application");
                }
                let observer = named_function(&checker, observer).id;
                let [old_observed, new_observed] = [&ordinary, &ordered].map(|report| {
                    report.analysis.public_call_summaries[&observer]
                        .return_alias
                        .facts()
                        .unwrap()
                });
                assert!(!new_observed.success.contains_ordered());
                assert!(old_observed.contains_transfer(new_observed));
                assert!(new_observed.contains_transfer(old_observed));
            }
        }
    }

    #[test]
    fn fresh_store_plain_and_scalar_paths_do_no_recipe_work() {
        let _lock = lock_counter_test();
        let _capture = capture_counters_for_test();
        let fixture = ResultFixture::new(
            r#"Holder = (n I32)
Pair = (left Holder, right Holder)
Marker = (tag I32)
Box = (tag I32)
Bucket = (f Box)
Buckets = (left Bucket, right Bucket)
no_candidate {pair ~Buckets  -> I32:
    return pair.left.f.tag
}
one_write {pair ~Buckets :
    ~pair.left.f = Box(1)
}
plain {pair ~Pair, emmy ~Marker  -> I32:
    ~pair.left.n = 1
    ~pair.right.n = 2
    ~emmy.tag = 2
    return pair.right.n
}
scalar {priya ~Holder, rob ~Holder :
    ~priya.n = 3
    ~rob.n = 4
}
probe {pair ~Pair, priya ~Holder, rob ~Holder, emmy ~Marker  -> I32:
    result = plain(~pair, ~emmy)
    scalar(~priya, ~rob)
    return result
}
"#,
        );
        reset_frontend_counters();
        let report = fixture.checker().run_cold().unwrap();
        let checker = fixture.checker();
        let plain = &report.analysis.public_call_summaries[&named_function(&checker, "plain").id];
        let plain_row = plain.return_alias.facts().unwrap();
        assert!(descriptor(plain_row).is_none());
        assert!(plain_row.success.factors().len() > 1);
        let scalar = &report.analysis.public_call_summaries[&named_function(&checker, "scalar").id];
        assert!(descriptor(scalar.return_alias.facts().unwrap()).is_some());
        for name in ["no_candidate", "one_write"] {
            let row = &report.analysis.public_call_summaries[&named_function(&checker, name).id];
            assert!(descriptor(row.return_alias.facts().unwrap()).is_none());
        }
        assert_eq!(
            frontend_counter_test_values(&[
                BorrowOrderedFreshRecipeVisits,
                BorrowOrderedFreshLayoutChecks,
                BorrowOrderedExtractionConstructors,
                BorrowOrderedReceiverConstructors,
                BorrowOrderedReceiverSurvivingObjects,
                BorrowOrderedReceiverDeadObjects,
            ]),
            [0; 6]
        );
    }
}
