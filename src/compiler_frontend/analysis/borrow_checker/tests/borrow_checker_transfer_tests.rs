use super::super::BorrowCheckError;
use super::super::state::allocation_layer::identity::FieldKey;
use super::super::state::allocation_layer::places::AddressSet;
use super::super::state::store::TypedStore;
use super::super::state::{
    BorrowState, CapturedValue, Coverage, ReceiverDependency, SmallSet, ValueAlt, ValueKind,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::InvalidMutableAccessView;
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, InvalidMutableAccessReason};
use crate::compiler_frontend::hir::validate_hir_module;
use crate::compiler_frontend::tests::borrow_fixture_support::{
    run_borrow_checker_with_types, run_prepared_borrow_checker,
};
use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;
use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;
use crate::compiler_frontend::tests::type_id_fixture_support::lower_ast;

pub(in crate::compiler_frontend::analysis::borrow_checker) fn check_source(
    source: &str,
) -> Result<(), BorrowCheckError> {
    let fixture = PreparedHirFixture::new(source);
    validate_hir_module(
        &fixture.hir,
        &fixture.hir.type_environment,
        &fixture.packages,
    )
    .expect("fixture HIR should validate");
    run_prepared_borrow_checker(&fixture).map(|_| ())
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn check_rejection(
    source: &str,
    access: &str,
    reason: InvalidMutableAccessReason,
) {
    check_rejection_at(check_source(source), source, access, reason);
}

pub(super) fn check_rejection_at(
    decision: Result<(), BorrowCheckError>,
    source: &str,
    access: &str,
    reason: InvalidMutableAccessReason,
) {
    let draft = decision
        .expect_err("the final mutation must be rejected")
        .into_draft_or_infrastructure()
        .expect("typed borrow diagnostic");
    let bag = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = bag.first().expect("borrow diagnostic");
    let view = diagnostic
        .family_view::<InvalidMutableAccessView>()
        .expect("invalid mutable access");
    assert_eq!(view.reason, reason);
    // Projected receivers may point inside the receiver rather than at its first token.
    let access_start = source.find(access).expect("authored access");
    let line_start = source[..access_start].rfind('\n').expect("mutation line") + 1;
    let line_end = access_start + source[access_start..].find('\n').expect("next line");
    assert!(matches!(
        diagnostic.primary_site(),
        SiteRef::Local(span)
            if span.local().inline_range().is_some_and(|range| {
                (line_start..line_end).contains(&(range.start() as usize))
            })
    ));
}

#[test]
fn call_wide_lookup_conflicts_require_the_carried_receiver() {
    for (source, lookup, access) in [
        (
            r#"T = {}
Wrap of T = (value T)
wrap {value I32  -> Wrap of I32:
    return Wrap(value)
}
peek {target ~[String -> I32], boxed Wrap of I32  -> I32:
    ~target.clear()
    return boxed.value
}
probe {  -> I32, Error!:
    scores ~= ["k" -> 1]
    other = ["k" -> 1]
    return peek(~scores, wrap(scores.get("k")!))
}
"#,
            "scores.get",
            "peek(~scores",
        ),
        (
            r#"Bucket = (scores [String -> I32])
change {scores ~[String -> I32]  -> I32:
    ~scores.clear()
    return 0
}
probe {flag Bool  -> I32, Error!:
    bucket ~= Bucket(["k" -> 1])
    other = ["k" -> 1]
    score = bucket.scores.get("k")!
    first, second = if flag {
        then score, change(~bucket.scores)
    else:
        then 0, 0
    }
    return first + second
}
"#,
            "bucket.scores.get",
            "change(~bucket.scores",
        ),
    ] {
        check_rejection(
            source,
            access,
            InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
        );
        check_source(&source.replace(lookup, "other.get"))
            .expect("carrying a lookup on an independent receiver is legal");
    }
}

#[test]
fn readonly_scalar_projection_can_supply_a_value_but_not_a_writable_link() {
    let acquire = "\
Pair = (left I32, right I32)\n\
probe {  -> I32:\n\
    pair = Pair(1, 2)\n\
    code ~= 0\n\
    ~code = pair.left\n\
    return code\n\
}\n";
    check_rejection(
        acquire,
        "~code = pair.left",
        InvalidMutableAccessReason::ImmutablePlace,
    );

    let write_through = "\
Pair = (left I32, right I32)\n\
probe {  -> I32:\n\
    pair = Pair(1, 2)\n\
    slot ~= 0\n\
    writer ~= slot\n\
    ~writer = pair.left\n\
    return writer\n\
}\n";
    check_source(write_through).expect("a write through an existing alias only reads its RHS");
}

#[test]
fn scalar_map_lookup_stability_ends_at_last_use() {
    let lookup = "\
scores ~[String -> I32] = [\"Priya\" -> 10]
score = scores.get(\"Priya\") catch {
    then 0
}
";
    let edit = "~scores.set(\"Rob\", 7) catch {\n}\n";
    let observation = "$runtime\n[:[score]]\n";
    check_source(&format!("{lookup}{observation}{edit}"))
        .expect("the last lookup use precedes the map edit");
    check_rejection(
        &format!("{lookup}{edit}{observation}"),
        "scores.set",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
}

#[test]
fn scalar_map_lookup_stability_survives_a_call_write_through() {
    check_rejection(
        "\
replace {slot ~I32 :
    ~slot = 9
}
scores ~[String -> I32] = [\"k\" -> 1]
score ~= scores.get(\"k\")!
replace(~score)
~scores.clear()
$runtime
[:[score]]
",
        "scores.clear",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
}

#[test]
fn scalar_map_lookup_stability_ends_after_a_call_replaces_a_fresh_field() {
    check_source(
        "\
Saved = (item I32)
replace {saved ~Saved :
    ~saved.item = 0
}
scores ~[String -> I32] = [\"k\" -> 1]
value = scores.get(\"k\")!
saved ~= Saved(value)
replace(~saved)
~scores.clear()
$runtime
[:[saved.item]]
",
    )
    .expect("replacing the fresh aggregate's field ends its old payload's lookup loan");
}

#[test]
fn nested_lookup_stability_ends_at_last_use() {
    let lookup = "\
Bucket = (rows [[I32]])
bucket ~= Bucket([[1, 2]])
row = bucket.rows.get(0)!
item = row.get(0)!
";
    let edit = "~bucket.rows.push([3])\n";
    let observation = "observed = item + 0\n";
    let result = "$runtime\n[:[observed]]\n";
    check_source(&format!("{lookup}{observation}{edit}{result}"))
        .expect("a computed result doesn't extend the nested lookup loan");
    check_rejection(
        &format!("{lookup}{edit}{observation}{result}"),
        "bucket.rows.push",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
}

#[test]
fn retained_rhs_before_whole_binding_replacement() {
    for (alias, replacement) in [
        ("", "~holder = Holder(holder.items)"),
        ("writer ~= holder", "~writer = Holder(writer.items)"),
    ] {
        let source = format!(
            "Holder = (items [I32])\n\
             probe {{  -> I32:\n\
                 shared ~= [1]\n\
                 holder ~= Holder(shared)\n\
                 {alias}\n\
                 {replacement}\n\
                 ~shared.push(2)\n\
                 return holder.items.length()\n\
             }}"
        );
        check_rejection(
            &source,
            "shared.push",
            InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
        );
    }
}

#[test]
fn retained_rhs_rebases_a_lazy_child_of_the_retired_slot() {
    let prefix = "\
Holder = (items [I32])\n\
probe {  -> I32:\n\
    holder ~= Holder([1])\n\
    observer = Holder(holder.items)\n";
    let suffix = "\
    ~holder.items.push(2)\n\
    return observer.items.length()\n\
}";
    check_rejection(
        &format!("{prefix}~holder = Holder(holder.items)\n{suffix}"),
        "holder.items.push",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
    check_source(&format!("{prefix}~holder = Holder([3])\n{suffix}"))
        .expect("a replacement with a new child does not share the retired child");
}

#[test]
fn retained_rhs_before_projected_cell_replacement() {
    let source = "\
Holder = (items [I32])\n\
Outer = (holder Holder)\n\
probe {  -> I32:\n\
    shared ~= [1]\n\
    outer ~= Outer(Holder(shared))\n\
    writer ~= outer.holder\n\
    ~writer = Holder(writer.items)\n\
    ~shared.push(2)\n\
    return outer.holder.items.length()\n\
}";
    check_rejection(
        source,
        "shared.push",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
}

#[test]
fn retained_rhs_does_not_launder_an_immutable_allocation() {
    let prefix = "\
Holder = (items [I32])\n\
identity {value [I32]  -> [I32]:\n\
    return value\n\
}\n\
probe {input [I32]  -> I32:\n\
    slot ~= identity(input)\n\
    holder ~= Holder(slot)\n";
    let suffix = "\
    ~holder.items.push(4)\n\
    return holder.items.length()\n\
}";
    check_rejection(
        &format!("{prefix}{suffix}"),
        "holder.items.push",
        InvalidMutableAccessReason::ImmutablePlace,
    );
    check_source(&format!("{prefix}~holder.items = [3]\n{suffix}"))
        .expect("replacing the writable wrapper's field does not mutate its old referent");
}

#[test]
fn retained_rhs_keeps_a_retired_writable_allocation_writable() {
    let source = "\
Holder = (items [I32])\n\
probe {  -> I32:\n\
    shared ~= [1]\n\
    holder ~= Holder(shared)\n\
    ~shared = [2]\n\
    ~holder.items.push(3)\n\
    return holder.items.length()\n\
}";
    check_source(source).expect("retiring a writable allocation does not revoke permission");
}

#[test]
fn retained_projection_write_conflicts_with_a_live_reborrow() {
    let source = r"Pair = (first I32, second I32)
holder ~= Pair(1, 0)
writer ~= holder.first
~holder = Pair(2, 3)
view = writer
~writer = 4
$runtime
[:[view]]
";
    check_rejection(
        source,
        "~writer = 4",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
}

#[test]
fn retained_projection_derivation_lets_child_use_parent_but_not_the_reverse() {
    let source = r"Pair = (first I32, second I32)
probe {  -> I32:
    holder ~= Pair(1, 0)
    writer ~= holder.first
    ~holder = Pair(2, 3)
    child ~= writer
    ~child = 4
    result = child + 1
    return writer + result
}
";
    check_source(source).expect("a writable reborrow can exercise its parent loan");
    let reverse = source.replace(
        "~child = 4\n    result = child + 1\n    return writer + result",
        "~writer = 4\n    return child + 1",
    );
    check_rejection(
        &reverse,
        "~writer = 4",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
}

#[test]
fn retained_slot_write_conflicts_with_a_live_reborrow_after_join() {
    let source = r"probe {flag Bool  -> I32:
    writer ~= 0
    if flag {
        left ~= 1
        ~writer = left
    else:
        right ~= 2
        ~writer = right
    }
    view = writer
    ~writer = 9
    return view
}
$runtime
[:[probe(true)]]
";
    check_rejection(
        source,
        "~writer = 9",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
}

#[test]
fn partial_slot_write_does_not_pollute_an_unrelated_field() {
    let source = r"Box = (items [Bool])
identity {value [I32]  -> [I32]:
    return value
}
probe {flag Bool, input [I32]  -> I32:
    raw ~= [true]
    unrelated ~= Box(raw)
    a ~= [1]
    b ~= [2]
    if flag {
        ~a = b
    else:
        ~b = a
    }
    ~a = identity(input)
    ~unrelated.items.push(false)
    return unrelated.items.length()
}
$runtime
[:[probe(true, [3])]]
";
    check_source(source).expect("a partial slot write cannot reach the unrelated field");
}

const DISJOINT_SELECT: &str = "\
Pair = (left [I32], right [I32])\n\
select {flag Bool, a [I32], b [I32]  -> Pair:\n\
    if flag {\n\
        return Pair(a, [2])\n\
    }\n\
    return Pair([3], b)\n\
}\n";

#[test]
fn a_repeated_call_does_not_export_same_iteration_disjointness() {
    let source = format!(
        "{DISJOINT_SELECT}\
         Box = (items [I32])\n\
         probe {{  -> I32:\n\
             items = [1]\n\
             saved_left ~= Box([0])\n\
             saved_right ~= Box([0])\n\
             loop 0 to 2 |index| {{\n\
                 both = select(index is 0, items, items)\n\
                 if index is 0 {{\n\
                     ~saved_left.items = both.left\n\
                 else:\n\
                     ~saved_right.items = both.right\n\
                 }}\n\
             }}\n\
             together = Pair(saved_left.items, saved_right.items)\n\
             owned ~= copy together\n\
             observed = owned.right\n\
             ~owned.left.push(4)\n\
             return observed.length()\n\
         }}"
    );
    check_rejection(
        &source,
        "owned.left.push",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
}

#[test]
fn fresh_call_wrappers_keep_inherited_disjoint_child_occurrences() {
    let source = format!(
        "{DISJOINT_SELECT}\
         Box = (items [I32])\n\
         Both = (left Box, right Box)\n\
         wrap {{items [I32]  -> Box:\n\
             return Box(items)\n\
         }}\n\
         probe {{flag Bool  -> I32:\n\
             items = [1]\n\
             selected = select(flag, items, items)\n\
             left = wrap(selected.left)\n\
             right = wrap(selected.right)\n\
             both = Both(left, right)\n\
             owned ~= copy both\n\
             observed = owned.right.items\n\
             ~owned.left.items.push(4)\n\
             return observed.length()\n\
         }}"
    );
    check_source(&source).expect("call wrappers must preserve the captured child occurrences");
}

#[test]
fn projected_return_retains_the_writer_exemption_without_adding_a_coarse_root() {
    let source = "\
Box = (items [I32])\n\
extract {box Box  -> [I32]:\n\
    return box.items\n\
}\n\
probe {  -> I32:\n\
    owner ~= Box([1])\n\
    writer ~= owner\n\
    view = extract(writer)\n\
    result = view.length()\n\
    ~writer.items.push(2)\n\
    return result\n\
}";
    check_source(source).expect("a projected return is derived from its exclusive writer");
}

#[test]
fn collection_set_error_outlives_a_later_receiver_mutation() {
    let source = "\
probe {  -> String:\n\
    items ~= [1]\n\
    ~items.set(6, 2) catch |err| {\n\
        ~items.push(3)\n\
        return err.message\n\
    }\n\
    return \"unexpected success\"\n\
}";
    check_source(source).expect("a builtin error must not retain its receiver");
}

#[test]
fn only_direct_sharing_pairs_conflict_with_a_live_observer_after_copy() {
    let prefix = "\
Triple = (a [I32], b [I32], c [I32])\n\
select {flag Bool, left [I32], right [I32]  -> Triple:\n\
    if flag {\n\
        return Triple(left, left, [2])\n\
    }\n\
    return Triple([3], right, right)\n\
}\n\
probe {flag Bool  -> I32:\n\
    items = [1]\n\
    selected = select(flag, items, items)\n\
    owned ~= copy selected\n";
    let with_observer = |field| {
        format!(
            "{prefix}    observed = owned.{field}\n\
             ~owned.a.push(4)\n\
             return observed.length()\n\
         }}"
        )
    };
    check_source(&with_observer("c")).expect("A/B and B/C sharing does not imply A/C sharing");
    check_rejection(
        &with_observer("b"),
        "owned.a.push",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
}

#[test]
fn a_projected_call_actual_is_captured_before_replacing_its_holder() {
    let prefix = "\
Box = (items [I32])\n\
wrap {value [I32]  -> Box:\n\
    return Box(value)\n\
}\n\
probe {  -> I32:\n\
    shared ~= [1]\n\
    holder ~= Box(shared)\n";
    let suffix = "\
    ~shared.push(3)\n\
    return holder.items.length()\n\
}";
    check_rejection(
        &format!("{prefix}    ~holder = wrap(holder.items)\n{suffix}"),
        "shared.push",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
    check_source(&format!(
        "{prefix}    ~holder = wrap(copy holder.items)\n{suffix}"
    ))
    .expect("passing a copied projection must not retain the previous child");
}

#[test]
fn escaping_scalar_link_is_shared_by_whole_actuals_but_not_projected_destinations() {
    let source = |left, right, rhs, extra_local, init| {
        format!(
            r"Cell = (item I32)
mark {{  -> I32:
    return 0
}}
seed {{first ~I32, second ~I32, marker I32 :
    local ~= 2
    {extra_local}
    ~first = local
    ~second = {rhs}
}}
{init}
seed(~{left}, ~{right}, mark())
observed = {right}
~{left} = 9
$runtime
[:[observed]]
"
        )
    };
    let whole = "left ~= 0\nright ~= 1";
    check_rejection(
        &source("left", "right", "first", "", whole),
        "~left = 9",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
    check_source(&source("left", "right", "other", "other ~= 2", whole))
        .expect("the same scalar payload does not make two distinct escapes share a cell");
    check_source(&source(
        "left.item",
        "right.item",
        "first",
        "",
        "left ~= Cell(0)\nright ~= Cell(1)",
    ))
    .expect("the captured projected actuals write through rather than link to the escaped slot");
}

#[test]
fn distinct_mutable_parameters_can_forward_projected_cells() {
    check_source(
        "Cell = (item I32)\n\
         seed {first ~I32, second ~I32, marker I32 :\n\
             local ~= 2\n\
             ~first = local\n\
             ~second = first\n\
         }\n\
         probe {left ~Cell, right ~Cell :\n\
             seed(~left.item, ~right.item, 0)\n\
         }\n\
         left ~= Cell(0)\n\
         right ~= Cell(1)\n\
         probe(~left, ~right)\n\
         $runtime\n[:[left.item]:[right.item]]",
    )
    .expect("distinct mutable input aggregates may forward their projected cells");
}

#[test]
fn nested_mutable_actuals_cannot_reach_the_same_storage() {
    use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::MultipleMutableBorrowsView;

    let source = "\
Cell = (item I32)
Wrap = (one Cell, two Cell)
seed {first ~I32, second ~I32 :
    local ~= 2
    ~first = local
    ~second = first
}
probe {pair ~Wrap :
    seed(~pair.one.item, ~pair.two.item)
}
left ~= Cell(0)
pair ~= Wrap(left, left)
probe(~pair)
$runtime
[:[pair.one.item]:[pair.two.item]]
";
    let draft = check_source(source)
        .expect_err("both arguments can reach the same storage")
        .into_draft_or_infrastructure()
        .expect("typed borrow diagnostic");
    let bag = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = bag.first().expect("borrow diagnostic");
    diagnostic
        .family_view::<MultipleMutableBorrowsView>()
        .expect("a simultaneous mutable access conflict");
    let argument = "~pair.two.item";
    let second = source.find(argument).expect("second argument");
    assert!(matches!(
        diagnostic.primary_site(),
        SiteRef::Local(span)
            if span.local().inline_range().is_some_and(|range| {
                (second..second + argument.len()).contains(&(range.start() as usize))
            })
    ));
}

#[test]
fn escaping_scalar_call_writes_both_projected_cells() {
    use crate::compiler_frontend::analysis::borrow_checker::{
        engine::BorrowChecker,
        transfer::{facts::ValueFactBuffer, transfer_block},
    };

    let fixture = PreparedHirFixture::new(
        "Cell = (item I32)\n\
         seed {first ~I32, second ~I32, marker I32 :\n\
             local ~= 2\n\
             ~first = local\n\
             ~second = first\n\
         }\n\
         probe {left ~Cell, right ~Cell, left_source [I32], right_source [I32] :\n\
             seed(~left.item, ~right.item, 0)\n\
         }",
    );
    let module = &fixture.hir;
    let probe = module
        .functions
        .iter()
        .find(|function| {
            module
                .side_table
                .function_name_path(function.id)
                .and_then(|path| fixture.paths.component(path))
                .is_some_and(|name| fixture.strings.resolve(name) == "probe")
        })
        .expect("authored probe");
    let projection = fixture.type_projection();
    let mut checker = BorrowChecker::new(
        module,
        &module.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
    )
    .with_type_projection(&projection);
    checker.build_public_call_summaries().unwrap();
    let blocks = checker.collect_reachable_blocks(probe).unwrap();
    let layout = checker.build_function_layout(probe, &blocks).unwrap();
    let &[left, right, left_source, right_source] = probe.params.as_slice() else {
        panic!("expected two destinations and two lookup sources");
    };
    let indices =
        [left, right, left_source, right_source].map(|local| layout.index_of(local).unwrap());
    let mut state = BorrowState::new_uninitialized(layout.local_count());
    for &local in &indices {
        state.initialize_parameter(local);
    }
    let left_type = checker.local_types[&left];
    let cell_layout = module
        .structs
        .iter()
        .find(|layout| layout.frontend_type_id == left_type)
        .expect("the Cell layout");
    let field = FieldKey::Field(cell_layout.fields[0].id.0);
    let projected = |state: &BorrowState, local| {
        state
            .resolve_place_path(local, &layout.local_mutable, [field])
            .address
            .definite()
            .expect("an exact projected destination")
    };
    let cells = [projected(&state, indices[0]), projected(&state, indices[1])];
    assert_ne!(cells[0], cells[1]);
    for (cell, source) in cells.into_iter().zip(&indices[2..]) {
        let old = ValueAlt {
            kind: ValueKind::Scalar,
            deps: vec![ReceiverDependency::Lookup {
                entries: SmallSet::One(state.local_alloc_ids(*source).0[0]),
                coverage: Coverage::Complete,
            }],
        };
        state.publish_store(&TypedStore::replace_cells(
            AddressSet::from_cells([cell], Coverage::Complete).with_singleton_proof(),
            CapturedValue {
                alternatives: vec![old.clone()],
                ..Default::default()
            },
        ));
        assert_eq!(state.value_cell(cell), std::slice::from_ref(&old));
    }
    let block = checker.block_by_id_or_error(probe.entry, probe.id).unwrap();
    transfer_block(
        &checker.transfer_context(probe.id),
        &layout,
        block,
        &mut state,
        &mut ValueFactBuffer::new(layout.local_count()),
        true,
    )
    .expect("replay the authored projected-actual call");

    for (cell, local) in cells.into_iter().zip(indices) {
        assert_eq!(projected(&state, local), cell);
        assert_eq!(state.value_cell(cell), [ValueAlt::plain(ValueKind::Scalar)]);
    }
}

#[test]
fn imported_nested_call_sibling_conflicts_only_while_live() {
    use super::super::summarize_call_allocations;
    use crate::compiler_frontend::external_packages::CallTarget;
    use crate::compiler_frontend::hir::statements::HirStatementKind;
    use crate::compiler_frontend::semantic_identity::{
        ModuleRootRole, OriginFunctionId, StableModuleOriginIdentity, StablePackageIdentity,
    };

    for (tail, live) in [
        ("first.inner.items.length()", false),
        ("second.inner.items.length()", true),
    ] {
        let source = format!(
            "\
Inner = (items [I32])\n\
Box = (inner Inner)\n\
pair {{  -> Box, Box:\n\
    shared = [1]\n\
    return Box(Inner(shared)), Box(Inner(shared))\n\
}}\n\
probe {{  -> I32:\n\
    first ~Box, second Box = pair()\n\
    ~first.inner.items.push(2)\n\
    return {tail}\n\
}}"
        );
        let (ast, mut paths, mut strings) = parse_single_file_ast(&source);
        let registry = default_external_package_registry(&mut strings);
        let (mut module, types) = lower_ast(ast, &mut strings, &mut paths, &registry)
            .expect("fixture source should lower");
        validate_hir_module(&module, &types, &registry).expect("fixture HIR should validate");
        let mut provider = summarize_call_allocations(&module, &types, &registry, &paths, &strings)
            .expect("fixture provider should summarize");
        let origin = OriginFunctionId::new_free(
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("nested-result-sibling"),
                "helper".to_owned(),
                ModuleRootRole::Normal,
            ),
            "pair".to_owned(),
        );
        // Move the real provider contract through the imported target adapter, keeping the
        // caller and provider's concrete layout in this test's single type environment.
        let (function, target) = module
            .blocks
            .iter_mut()
            .flat_map(|block| &mut block.statements)
            .find_map(|statement| match &mut statement.kind {
                HirStatementKind::Call {
                    target, results, ..
                } if results.len() == 2 => {
                    let CallTarget::Local(id) = target else {
                        return None;
                    };
                    Some((*id, target))
                }
                _ => None,
            })
            .expect("fixture should have a local multi-result call");
        *target = CallTarget::CrossModule(origin.clone());
        module.imported_call_summaries.insert(
            origin,
            provider
                .analysis
                .public_call_summaries
                .remove(&function)
                .expect("provider contract"),
        );
        let decision =
            run_borrow_checker_with_types(&module, &types, &registry, &paths, &strings).map(|_| ());
        if live {
            check_rejection_at(
                decision,
                &source,
                "first.inner.items.push",
                InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
            );
        } else {
            decision.expect("a dead immutable sibling does not make the shared result read-only");
        }
    }
}

#[test]
fn returned_optional_payload_conflicts_only_while_its_observer_is_live() {
    let prefix = "\
Link = (items [I32])\n\
take_payload {maybe [I32]?, retain Bool  -> [I32]:\n\
    if retain {\n\
        if maybe is |present| {\n\
            return present\n\
        }\n\
    }\n\
    return [2, 3]\n\
}\n\
probe {retain Bool  -> I32:\n\
    child ~= [1]\n\
    observer ~= Link(child)\n\
    source ~[I32]? = child\n\
    items ~= take_payload(source, retain)\n\
    result ~= Link(items)\n\
    ~result.items.push(2)\n";
    let dead = format!("{prefix}return result.items.length()\n}}");
    // Raw transport preserves the actual's authority after the temporary binder ends.
    check_source(&dead).expect("the temporary payload binder does not restrict the mutable actual");
    let live = format!("{prefix}return result.items.length() * 10 + observer.items.length()\n}}");
    check_rejection(
        &live,
        "result.items.push",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
    let shared = r#"
Link = (items [I32])
wrap {maybe [I32]?  -> Link:
    if maybe is |present| {
        return Link(present)
    }
    return Link([2, 3])
}
child ~= [1]
source ~[I32]? = child
result ~= wrap(source)
~result.items.push(2)
"#;
    // A newly installed edge through a shared formal retains its restriction.
    check_rejection(
        shared,
        "result.items.push",
        InvalidMutableAccessReason::ImmutablePlace,
    );
}

#[test]
fn a_call_can_return_owned_storage_from_a_lexically_immutable_local() {
    let source = "\
Box = (items [I32])\n\
make {  -> Box:\n\
    shared = [1]\n\
    return Box(shared)\n\
}\n\
probe {  -> I32:\n\
    holder ~= make()\n\
    ~holder.items.push(2)\n\
    return holder.items.length()\n\
}";
    check_source(source).expect("the local's lexical immutability ends at the call boundary");
}

#[test]
fn copying_a_collapsed_construction_selector_preserves_plain_and_tracked_children() {
    let source = |children, other| {
        format!(
            "{DISJOINT_SELECT}\
         Together = (rows [[I32]], other [I32])\n\
         probe {{flag Bool  -> I32:\n\
             items = [1]\n\
             selected = select(flag, items, items)\n\
             shared ~= [9]\n\
             together = Together([{children}], {other})\n\
             owned ~= copy together\n\
             observed = owned.rows\n\
             ~owned.other.push(4)\n\
             seen = observed.get(1) catch then [0]\n\
             return seen.length()\n\
         }}"
        )
    };
    for children in ["selected.left, shared", "shared, selected.left"] {
        check_rejection(
            &source(children, "shared"),
            "owned.other.push",
            InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
        );
        check_source(&source(children, "[5]"))
            .expect("the independent field does not observe any member of the copied collection");
    }
}

#[test]
fn call_return_and_store_can_share_one_fresh_allocation() {
    let source = |returned| {
        format!(
            "\
Link = (items [I32])\n\
Outer = (link Link)\n\
replace {{outer ~Outer  -> Link:\n\
    fresh ~= Link([1])\n\
    ~outer.link = fresh\n\
    return {returned}\n\
}}\n\
probe {{  -> I32:\n\
    outer ~= Outer(Link([0]))\n\
    returned ~= replace(~outer)\n\
    ~returned.items = [2]\n\
    return outer.link.items.length()\n\
}}"
        )
    };
    check_rejection(
        &source("fresh"),
        "returned.items =",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
    check_source(&source("copy fresh")).expect("the copied return does not share the stored Link");
}

#[test]
fn imported_selector_resolves_without_a_consumer_hir_struct_layout() {
    use super::super::summarize_call_allocations;
    use crate::compiler_frontend::external_packages::CallTarget;
    use crate::compiler_frontend::hir::statements::HirStatementKind;
    use crate::compiler_frontend::semantic_identity::{
        ModuleRootRole, OriginFunctionId, StableModuleOriginIdentity, StablePackageIdentity,
    };

    let source = "\
Box = (items [I32])\n\
make {  -> Box:\n\
    return Box([1])\n\
}\n\
items {box Box  -> [I32]:\n\
    return box.items\n\
}\n\
probe {  -> I32:\n\
    return items(make()).length()\n\
}";
    let (ast, mut paths, mut strings) = parse_single_file_ast(source);
    let packages = default_external_package_registry(&mut strings);
    let (mut module, types) = lower_ast(ast, &mut strings, &mut paths, &packages).unwrap();
    let entry = paths
        .try_intern_portable_path("@entry.moth", &mut strings)
        .unwrap();
    let mut function_id = |name| {
        let path = paths.try_intern_child(entry, strings.intern(name)).unwrap();
        module
            .functions
            .iter()
            .find(|function| module.side_table.function_name_path(function.id) == Some(path))
            .expect("authored fixture function")
            .id
    };
    let make = function_id("make");
    let items = function_id("items");
    let box_type = module
        .functions
        .iter()
        .find(|function| function.id == make)
        .unwrap()
        .return_contract
        .ordinary()
        .unwrap()
        .success()[0];
    let mut summaries = summarize_call_allocations(&module, &types, &packages, &paths, &strings)
        .expect("build provider summaries with the donor layout")
        .analysis
        .public_call_summaries;
    let provider = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("unmaterialised-call-selector"),
        "helper".to_owned(),
        ModuleRootRole::Normal,
    );
    for (id, name) in [(make, "make"), (items, "items")] {
        let origin = OriginFunctionId::new_free(provider.clone(), name.to_owned());
        module
            .imported_call_summaries
            .insert(origin.clone(), summaries.remove(&id).unwrap());
        let mut retargeted = 0;
        for statement in module
            .blocks
            .iter_mut()
            .flat_map(|block| &mut block.statements)
        {
            if let HirStatementKind::Call { target, .. } = &mut statement.kind
                && *target == CallTarget::Local(id)
            {
                *target = CallTarget::CrossModule(origin.clone());
                retargeted += 1;
            }
        }
        assert_eq!(retargeted, 1);
    }
    module
        .functions
        .retain(|function| function.id != make && function.id != items);
    module
        .structs
        .retain(|layout| layout.frontend_type_id != box_type);
    assert!(types.fields_for(box_type).is_some());
    assert!(
        module
            .structs
            .iter()
            .all(|layout| layout.frontend_type_id != box_type)
    );
    run_borrow_checker_with_types(&module, &types, &packages, &paths, &strings)
        .expect("the consumer only transports Box across the calls, using its ordinal selector");
}

#[test]
fn selection_survives_subject_alias_scope_until_last_use() {
    let source = |use_before_replace: bool| {
        let before = if use_before_replace {
            "seen = copy held.saved.n"
        } else {
            ""
        };
        let after = if use_before_replace {
            "return seen"
        } else {
            "return held.saved.n"
        };
        format!(
            r#"
Cell = (n I32)
Box = (saved Cell)
Event = (: Open = (saved Cell), Closed)
probe {{ -> I32:
    event ~= Event::Open(Cell(4))
    held ~= Box(Cell(0))
    {{
        view = event
        ~held = if view {{
            case Open |saved|: then Box(saved)
            case Closed: then Box(Cell(1))
        }}
    }}
    {before}
    ~event = Event::Closed
    {after}
}}
"#
        )
    };
    check_rejection(
        &source(false),
        "~event = Event::Closed",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
    check_source(&source(true))
        .expect("replacement is valid after the retained capture's last use");
}

#[test]
fn selection_of_projected_alias_retains_holder_prefix() {
    let source = |snapshot: bool| {
        let before = if snapshot {
            "seen = copy held.saved.n"
        } else {
            ""
        };
        let after = if snapshot {
            "return seen"
        } else {
            "return held.saved.n"
        };
        format!(
            r#"
Cell = (n I32)
Box = (saved Cell)
Event = (: Open = (saved Cell), Closed)
Holder = (event Event)
probe {{ -> I32:
    holder ~= Holder(Event::Open(Cell(4)))
    held ~= Box(Cell(0))
    {{
        view = holder.event
        ~held = if view {{
            case Open |saved|: then Box(saved)
            case Closed: then Box(Cell(1))
        }}
    }}
    {before}
    ~holder = Holder(Event::Closed)
    {after}
}}
"#
        )
    };
    check_rejection(
        &source(false),
        "~holder = Holder(Event::Closed)",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
    check_source(&source(true)).expect("the copied snapshot ends the capture's use");
}

#[test]
fn selection_dependencies_follow_only_retained_aggregate_fields() {
    let disjoint = r#"
Cell = (n I32)
Pair = (saved Cell, other Cell)
Event = (: Open = (saved Cell), Closed)
probe { -> I32:
    event ~= Event::Open(Cell(4))
    held = if event {
        case Open |saved|: then Pair(saved, Cell(7))
        case Closed: then Pair(Cell(0), Cell(1))
    }
    other = held.other
    ~event = Event::Closed
    return other.n
}
"#;
    check_source(disjoint).expect("an independent sibling must not retain the capture");

    let forwarded = r#"
Cell = (n I32)
Box = (saved Cell)
Event = (: Open = (saved Cell), Closed)
wrap {value Cell -> Box: return Box(value)}
probe { -> I32:
    event ~= Event::Open(Cell(4))
    held = if event {
        case Open |saved|: then wrap(saved)
        case Closed: then Box(Cell(1))
    }
    ~event = Event::Closed
    return held.saved.n
}
"#;
    check_rejection(
        forwarded,
        "~event = Event::Closed",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
}
