use super::super::test_support::{
    ResultFixture, has_entry_cell_write, has_result_entry, named_function, use_generated_call,
    with_results,
};
use super::SparseFunction;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::hir::utils::for_each_terminator_target;
use crate::compiler_frontend::public_call_summary::CallField;
use crate::compiler_frontend::public_call_summary::typed::{EntryPort, PortId};
use rustc_hash::FxHashMap;

#[test]
fn operation_locals_keep_the_load_prefix_and_deduplicate_writes() {
    let locals = super::OperationLocals::record(vec![7, 1, 7], |slots| {
        slots.extend([40, 2, 7, 40, 0, 2, 1]);
    });
    assert_eq!(locals.loads(), [1, 7]);
    assert_eq!(locals.slots.as_ref(), [1, 7, 0, 2, 40]);
}

#[test]
fn sparse_canonical_schema_survives_block_renumbering() {
    let mut fixture = ResultFixture::new(
        "leaf |x I32| -> I32:\n    return x\n;\n\
         other || -> I32:\n    return 0\n;\n",
    );
    let (checker, mut indices) = fixture.indexed();
    let leaf = named_function(&checker, "leaf");
    let id = leaf.id;
    let original_entry = leaf.entry;
    let other_entry = named_function(&checker, "other").entry;
    let old = indices.remove(&id).unwrap();
    assert!(!old.result_supports.is_empty());
    assert!(!old.operations_by_support.is_empty());
    drop(checker);

    fixture
        .0
        .hir
        .blocks
        .swap(original_entry.0 as usize, other_entry.0 as usize);
    let remap = fixture.0.hir.compact_block_ids();
    assert!(old.has_moved_blocks(&remap));
    let (checker, mut indices) = fixture.indexed();
    let entry = named_function(&checker, "leaf").entry;
    assert_eq!(remap.get(original_entry), Some(entry));
    assert_ne!(entry, original_entry);
    let mut new = indices.remove(&id).unwrap();
    assert_ne!(old.operations_by_support, new.operations_by_support);
    assert!(old.same_canonical_schema(&new));

    // A change to the selected operations is not just a change of block IDs.
    new.operations_by_support.clear();
    assert!(!old.same_canonical_schema(&new));
}

#[test]
fn generated_delivery_factoring_does_not_change_the_declared_caller_schema() {
    let mut fixture = ResultFixture::new(
        r#"
LeftHolder = |items {I32}|
RightHolder = |items {Bool}|

independent |left ~LeftHolder, right ~RightHolder, a Bool, b Bool, xs {I32}, ys {Bool}| -> {I32}, {Bool}:
    if a:
        ~left.items = xs
    ;
    if b:
        ~right.items = ys
    ;
    return left.items, right.items
;

coupled |left ~LeftHolder, right ~RightHolder, a Bool, b Bool, xs {I32}, ys {Bool}| -> {I32}, {Bool}:
    if a:
        ~left.items = xs
        ~right.items = ys
    ;
    return left.items, right.items
;

caller |left ~LeftHolder, right ~RightHolder, a Bool, b Bool, xs {I32}, ys {Bool}| -> {I32}, {Bool}:
    return independent(~left, ~right, a, b, xs, ys)
;
"#,
    );
    let (mut checker, indices) = fixture.indexed();
    let independent = named_function(&checker, "independent").id;
    let coupled = named_function(&checker, "coupled").id;
    let result_supports = |id| {
        let index = &indices[&id];
        [
            index.result_supports[&(false, 0)],
            index.result_supports[&(false, 1)],
        ]
    };
    let [left, right] = result_supports(independent);
    assert_ne!(left, right);
    let [left, right] = result_supports(coupled);
    assert_eq!(left, right);
    checker.build_public_call_summaries().unwrap();
    let declaration = checker.public_call_summaries[&independent].clone();
    let variants =
        [independent, coupled].map(|id| checker.public_call_summaries[&id].return_alias.clone());
    assert_ne!(variants[0], variants[1]);
    drop(checker);

    let identity = use_generated_call(&mut fixture, independent);
    let [old, new] = variants.map(|return_alias| {
        let mut input = declaration.clone();
        input.return_alias = return_alias;
        fixture
            .0
            .hir
            .generated_call_summaries
            .insert(identity.clone(), input);
        let (checker, mut indices) = fixture.indexed();
        let caller = named_function(&checker, "caller");
        let position = checker
            .module
            .functions
            .iter()
            .position(|function| function.id == caller.id)
            .unwrap();
        let new = indices.remove(&caller.id).unwrap();
        let mut scoped = FxHashMap::default();
        SparseFunction::build_sparse_for(&checker, [position], &mut scoped).unwrap();
        assert!(new.same_canonical_schema(&scoped[&caller.id]));

        let snapshot = super::Snapshot::collect(&checker, caller).unwrap();
        let [call] = snapshot.calls.as_slice() else {
            panic!("expected one declared generated call");
        };
        assert!(matches!(call.target, CallTarget::Generated(target) if **target == identity));
        let support = new.result_supports[&(false, 0)];
        assert_eq!(new.result_supports[&(false, 1)], support);
        assert_eq!(new.operations[&call.site].as_ref(), [support]);
        assert!(
            new.call_components.is_empty(),
            "no donor support ordinals in the caller"
        );
        let facts = new.evaluate_canonical(&checker, caller).unwrap();
        for (slot, parameter) in [(0, 4), (1, 5)] {
            assert!(has_result_entry(&facts, slot, &[], parameter, &[]));
            let field = CallField::Field(0);
            let holder = new
                .ports
                .iter()
                .position(|port| {
                    matches!(port, EntryPort::Value { parameter, path }
                        if *parameter == slot && path.is_empty())
                })
                .unwrap();
            let edge = new
                .ports
                .iter()
                .position(|port| *port == EntryPort::Edge(PortId(holder as u32), field))
                .unwrap();
            assert_eq!(new.port_supports[edge], support);
            assert!(has_entry_cell_write(
                &facts,
                (slot, &[field]),
                Some((parameter, &[]))
            ));
        }
        new
    });
    assert!(old.same_canonical_schema(&new));
}

#[test]
fn sparse_supports_do_not_assume_an_ordinary_call_reconverges() {
    let source = r#"
LeftHolder = |items {I32}|
RightHolder = |items {I32}|

pending || -> I32:
    return pending()
;

choose |left ~LeftHolder, right ~RightHolder, take_left Bool, take_right Bool|:
    if take_left:
        ~left.items = {1}
        result = pending()
    ;
    if take_right:
        ~right.items = {2}
    ;
;
"#;
    let fixture = ResultFixture::new(source);
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "choose");
    let snapshot = super::Snapshot::collect(&checker, function).unwrap();
    assert!(
        snapshot
            .calls
            .iter()
            .any(|call| matches!(call.continuation, super::CallContinuation::Statement))
    );
    let index = &indexes[&function.id];
    let edits: std::collections::BTreeSet<_> = index
        .ports
        .iter()
        .zip(index.port_supports.iter())
        .filter_map(|(port, &support)| matches!(port, EntryPort::Edge(..)).then_some(support))
        .collect();
    assert_eq!(edits, index.conditional_supports);
    assert_eq!(edits.len(), 1);
}

#[test]
fn sparse_recursive_revisits_count_snapshot_rows_only_once() {
    let source = r#"
recur |take Bool, value I32| -> I32:
    if take:
        return value
    ;
    return recur(true, value)
;
"#;
    let fixture = ResultFixture::new(source);
    let (checker, indices) = fixture.indexed();
    let function = named_function(&checker, "recur");
    let snapshot = super::Snapshot::collect(&checker, function).unwrap();
    let work = indices[&function.id].counts;
    assert!(work.index_builds > 1);
    assert_eq!(work.blocks, snapshot.counts.blocks);
    assert_eq!(work.statements, snapshot.counts.statements);
    assert_eq!(work.arguments, snapshot.counts.arguments);
}

#[test]
fn cold_dependency_index_includes_statement_invoke_and_never_edges() {
    with_results(
        r#"
ordinary |value I32| -> I32:
    return value
;

fallible |take Bool| -> I32, Error!:
    if take:
        return 1
    ;
    return! Error("no result")
;

stop || -> !:
    assert(false, "stop")
;

forward |take Bool| -> !:
    first = ordinary(0)
    value = fallible(take) catch then first
    stop()
;
"#,
        |function, checker| {
            let caller = function("forward");
            let caller_position = checker
                .module
                .functions
                .iter()
                .position(|function| function.id == caller)
                .unwrap();
            let indices = SparseFunction::build_sparse(checker).unwrap();
            let callees = indices[&caller].callees();
            assert_eq!(callees.len(), 3);
            for callee in ["ordinary", "fallible", "stop"] {
                assert!(callees.contains(&function(callee)), "{callee}");
            }
            let function = &checker.module.functions[caller_position];
            let blocks = checker.collect_reachable_blocks(function).unwrap();
            let terminal = blocks
                .iter()
                .map(|&id| checker.block_by_id_or_error(id, caller).unwrap())
                .find(|block| matches!(block.terminator, HirTerminator::NeverCall { .. }))
                .expect("forward ends with a terminal call");
            let mut successors = Vec::new();
            for_each_terminator_target(&terminal.terminator, |target| successors.push(target));
            assert!(successors.is_empty());
            let snapshot = super::Snapshot::collect(checker, function).unwrap();
            let cfg = super::SparseCfg::new(checker, &snapshot, |_| false, false, |_| ());
            for call in &snapshot.calls {
                let index = snapshot
                    .blocks
                    .iter()
                    .position(|id| id.0 == call.site.0)
                    .unwrap();
                let successors = &cfg.successors[index];
                assert!(successors.contains(&cfg.exit));
                match call.continuation {
                    super::CallContinuation::Invoke => assert_eq!(successors.len(), 3),
                    super::CallContinuation::Never => assert_eq!(successors, &[cfg.exit]),
                    super::CallContinuation::Statement => assert!(cfg.unproved_continuation[index]),
                }
            }
        },
    );
}
