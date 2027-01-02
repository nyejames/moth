//! Optional-transfer advice at each place that uses a value.
//!
//! WHAT: pairs each use that must stay borrowed with the smallest twin that can transfer.
//! WHY: a false transfer hands cleanup to an operation while something else still observes the
//!      value. A checker that always borrowed would be safe but would never release early.

use super::borrow_checker_fact_tests::{fact_at, find_local_by_name};
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckReport;
use crate::compiler_frontend::analysis::borrow_checker::OptionalTransferStatus::{
    self, Borrow, NotAttempted, Transfer,
};
use crate::compiler_frontend::analysis::borrow_checker::types::ValueBorrowFact;
use crate::compiler_frontend::compiler_messages::InvalidMutableAccessReason;
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::ids::{HirValueId, LocalId};
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::public_call_summary::PublicCallMutationEffect;
use crate::compiler_frontend::tests::borrow_fixture_support::{
    assert_invalid_mutable_access_reason, run_prepared_borrow_checker,
};
use crate::compiler_frontend::tests::hir_fixture_support::{
    ImportedCallFixture, PreparedHirFixture,
};

/// Every transfer attempt that `select` accepts, in block and statement order.
fn attempts_where(
    fixture: &PreparedHirFixture,
    report: &BorrowCheckReport,
    select: impl Fn(HirValueId, &ValueBorrowFact) -> bool,
) -> Vec<OptionalTransferStatus> {
    let analysis = &report.analysis;
    let mut attempts = Vec::new();
    for block in &fixture.hir.blocks {
        let statements = block
            .statements
            .iter()
            .filter_map(|statement| analysis.statement_fact(statement.id))
            .map(|fact| &fact.values);
        let terminator = analysis.terminator_fact(block.id).map(|fact| &fact.values);
        for (row, fact) in statements
            .chain(terminator)
            .flat_map(|values| values.iter())
        {
            if fact.optional_transfer != NotAttempted && select(row, fact) {
                attempts.push(fact.optional_transfer);
            }
        }
    }
    attempts
}

fn named_local(fixture: &PreparedHirFixture, name: &str) -> LocalId {
    find_local_by_name(&fixture.hir, &fixture.paths, &fixture.strings, name)
        .expect("the fixture declares the value")
}

/// Attempts at the rows that load `name` itself. A fact's roots can include what its siblings
/// read, so they don't identify the value.
fn attempts_in(
    fixture: &PreparedHirFixture,
    report: &BorrowCheckReport,
    name: &str,
) -> Vec<OptionalTransferStatus> {
    let local = named_local(fixture, name);
    attempts_where(fixture, report, |row, _| {
        matches!(&fixture.hir.expressions.expression(row).kind,
            HirExpressionKind::Load(place) if place.root == local)
    })
}

fn checked(source: &str) -> (PreparedHirFixture, BorrowCheckReport) {
    let fixture = PreparedHirFixture::new(source);
    let report = run_prepared_borrow_checker(&fixture)
        .unwrap_or_else(|error| panic!("fixture should pass: {error:?}\n{source}"));
    (fixture, report)
}

fn attempts(source: &str, name: &str) -> Vec<OptionalTransferStatus> {
    let (fixture, report) = checked(source);
    attempts_in(&fixture, &report, name)
}

/// Attempts on a value that came from `name`, under any binding. Lowering can hold a captured
/// argument or a chosen value in a temporary.
fn attempts_from(source: &str, name: &str) -> Vec<OptionalTransferStatus> {
    let (fixture, report) = checked(source);
    let local = named_local(&fixture, name);
    attempts_where(&fixture, &report, |_, fact| fact.roots.contains(&local))
}

#[track_caller]
fn assert_attempts(source: &str, name: &str, expected: &[OptionalTransferStatus]) {
    assert_eq!(attempts(source, name), expected, "{name} in\n{source}");
}

#[test]
fn a_literal_child_borrows_while_an_alias_can_still_read_it() {
    for literal in ["[text]", "[\"k\" -> text]", "[[text]]"] {
        assert_attempts(
            &format!("text ~= \"hello\"\nother = text\nitems = {literal}\nlabel = other\n"),
            "text",
            &[Borrow],
        );
        assert_attempts(
            &format!("text ~= \"hello\"\nitems = {literal}\nsentinel = 0\n"),
            "text",
            &[Transfer],
        );
    }
}

#[test]
fn a_literal_child_borrows_while_another_literal_keeps_it() {
    for (later, expected) in [
        ("count = kept.length()", Borrow),
        ("sentinel = 0", Transfer),
    ] {
        assert_attempts(
            &format!("text ~= \"hello\"\nkept = [text]\nitems = [text]\n{later}\n"),
            "text",
            &[Borrow, expected],
        );
    }
}

#[test]
fn a_returned_literal_borrows_what_another_result_also_returns() {
    let source = |results: &str, values: &str| {
        format!(
            "probe {{ -> {results}:\n    text ~= \"hello\"\n    other ~= \"other\"\n    return {values}\n}}\n"
        )
    };
    assert_attempts(
        &source("[String], String", "[text], text"),
        "text",
        &[Borrow],
    );
    assert_attempts(
        &source("[String], String", "[text], other"),
        "text",
        &[Transfer],
    );
}

#[test]
fn a_literal_child_borrows_what_a_sibling_field_or_element_also_reads() {
    let pair =
        "Pair = (\nlabel String,\nitems [String],\n)\ntext ~= \"hello\"\nother ~= \"other\"\n";
    for (value, expected) in [
        ("[text, text]", &[Borrow, Borrow][..]),
        ("[text, other]", &[Transfer]),
        ("[other, text]", &[Transfer]),
        ("Pair(text, [text])", &[Borrow]),
        ("Pair(other, [text])", &[Transfer]),
    ] {
        assert_attempts(
            &format!("{pair}built = {value}\nsentinel = 0\n"),
            "text",
            expected,
        );
    }
}

#[test]
fn one_row_used_for_two_literal_children_borrows() {
    let mut fixture =
        PreparedHirFixture::new("text ~= \"hello\"\nitems = [text, text]\nsentinel = 0\n");
    let hir = &mut fixture.hir.hir_module;
    let (site, literal, children) = hir
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .find_map(|statement| {
            let HirStatementKind::Write { value, .. } = &statement.kind else {
                return None;
            };
            match &hir.expressions.expression(*value).kind {
                // The entry function also starts with an empty collection of its own.
                HirExpressionKind::Collection(children)
                    if hir.expressions.values(*children).len() == 2 =>
                {
                    Some((statement.id, *value, *children))
                }
                _ => None,
            }
        })
        .expect("the fixture writes a collection literal");
    let first = hir.expressions.values(children)[0];
    hir.expressions.thaw_for_test();
    let repeated = hir
        .expressions
        .append_values(&[first, first], None)
        .expect("the repeated children should fit the store");
    let mut row = hir.expressions.expression(literal).clone();
    row.kind = HirExpressionKind::Collection(repeated);
    let replacement = hir
        .expressions
        .append_expression(row)
        .expect("the repeated literal should fit the store");
    for block in &mut hir.blocks {
        for statement in &mut block.statements {
            if statement.id == site
                && let HirStatementKind::Write { value, .. } = &mut statement.kind
            {
                *value = replacement;
            }
        }
    }

    let report = run_prepared_borrow_checker(&fixture).expect("reading one value twice is legal");
    assert_eq!(fact_at(&report, site, first).optional_transfer, Borrow);
}

#[test]
fn a_literal_store_borrows_only_what_is_read_again() {
    for (later, expected) in [("label = text", Borrow), ("sentinel = 0", Transfer)] {
        assert_attempts(
            &format!(
                "Box = (\nitems [String],\n)\ntext ~= \"hello\"\nbox ~= Box([\"a\"])\n~box.items = [text]\n{later}\n"
            ),
            "text",
            &[expected],
        );
    }
}

#[test]
fn a_chosen_value_borrows_while_an_alias_can_still_read_it() {
    let source = "probe {flag Bool -> String:\n    text ~= \"hello\"\n    other = text\n    \
                  next ~= if flag then text else \"x\"\n    return other\n}\n";
    // Once into the branch result, then once into `next`.
    assert_eq!(attempts_from(source, "text"), [Borrow, Borrow]);
}

// The early path reaches the return first, so in visiting order the last read of `kept` comes
// before the chosen value. Only the control-flow answer shows that the read can still happen.
#[test]
fn a_chosen_value_borrows_when_a_shallower_merge_reads_its_holder() {
    let source = "probe {flag Bool, deep Bool, pick Bool -> [String]:\n    \
                  text ~= \"hello\"\n    kept = [text]\n    if flag {\n        \
                  if deep {\n            first = 1\n        else:\n            second = 2\n        }\n        \
                  next ~= if pick then text else \"x\"\n    }\n    return kept\n}\n";
    // The literal first, then the two steps of the choice.
    assert_eq!(attempts_from(source, "text"), [Borrow, Borrow, Borrow]);
}

#[test]
fn a_direct_exclusive_binding_still_rejects_a_live_alias() {
    let source = |later: &str| {
        PreparedHirFixture::new(&format!(
            "text ~= \"hello\"\nother = text\nnext ~= text\n{later}\n"
        ))
    };
    assert_invalid_mutable_access_reason(
        run_prepared_borrow_checker(&source("label = other"))
            .expect_err("the live alias observes the exclusive binding"),
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
    run_prepared_borrow_checker(&source("sentinel = 0"))
        .expect("an alias that isn't read again doesn't conflict");
}

const INSPECT: &str = "inspect {input String :\n}\n";

#[test]
fn an_alias_argument_borrows_while_that_alias_is_read_again() {
    for (later, expected) in [("label = other", Borrow), ("sentinel = 0", Transfer)] {
        assert_attempts(
            &format!("{INSPECT}text ~= \"hello\"\nother = text\ninspect(other)\n{later}\n"),
            "other",
            &[expected],
        );
    }
}

#[test]
fn a_mutable_argument_borrows_while_its_source_is_read_again() {
    for (later, expected) in [("label = text", Borrow), ("sentinel = 0", Transfer)] {
        assert_attempts(
            &format!(
                "edit {{input ~String :\n    ~input = \"b\"\n}}\ntext ~= \"hello\"\nedit(~text)\n{later}\n"
            ),
            "text",
            &[expected],
        );
    }
}

// `pair` captures `text` first, then evaluates another call before it runs.
#[test]
fn a_later_argument_cannot_take_over_an_earlier_captured_one() {
    let source = |second: &str| {
        format!(
            "describe {{input String -> I32:\n    return 1\n}}\n\
             edit {{input ~String -> I32:\n    ~input = \"b\"\n    return 1\n}}\n\
             pair {{first String, count I32 :\n}}\n\
             text ~= \"hello\"\nother ~= \"other\"\npair(text, {second})\nsentinel = 0\n"
        )
    };
    for (second, name, expected) in [
        ("describe(text)", "text", &[Borrow, Transfer][..]),
        ("edit(~other)", "text", &[Transfer]),
        ("edit(~other)", "other", &[Transfer]),
    ] {
        assert_eq!(
            attempts_from(&source(second), name),
            expected,
            "{name} with {second}"
        );
    }
}

#[test]
fn a_guarded_capture_borrows_while_its_subject_is_read_again() {
    let source = format!(
        "{INSPECT}probe {{pick Bool -> String?:\n    subject ~String? = \"Priya\"\n    \
         if subject {{\n        case |name| if pick: inspect(name)\n        else: sentinel = 0\n    }}\n    \
         return subject\n}}\n"
    );
    assert_attempts(&source, "name", &[Borrow]);
}

#[test]
fn a_loop_transfers_only_what_no_later_iteration_reads() {
    let source = |before: &str, header: &str, body: &str, after: &str| {
        format!(
            "{INSPECT}probe {{flag Bool:\n    {before}\n    loop {header} {{\n        {body}\n    }}\n    {after}\n}}\n"
        )
    };
    let outside = "text ~= \"hello\"";
    for (source, expected) in [
        // A conditional loop can read it again.
        (
            source(outside, "flag", "inspect(text)", "sentinel = 0"),
            Borrow,
        ),
        // Each iteration binds its own value.
        (
            source(
                "sentinel = 0",
                "flag",
                "text ~= \"hello\"\n        inspect(text)",
                "after = 0",
            ),
            Transfer,
        ),
        // The exit leaves no later iteration.
        (
            source(
                outside,
                "true",
                "inspect(text)\n        break",
                "sentinel = 0",
            ),
            Transfer,
        ),
        // A loop that may not run leaves the value to its real exit.
        (
            source(outside, "flag", "inside = 0", "inspect(text)"),
            Transfer,
        ),
    ] {
        assert_attempts(&source, "text", &[expected]);
    }
}

#[test]
fn a_value_that_leaves_its_scope_borrows_only_when_an_outer_holder_keeps_it() {
    for (stored, expected) in [("text", Borrow), ("copy text", Transfer)] {
        let source = format!(
            "{INSPECT}Box = (\nlabel String,\n)\nprobe {{flag Bool -> String:\n    outer ~= Box(\"a\")\n    \
             if flag {{\n        text ~= \"hello\"\n        ~outer.label = {stored}\n        inspect(text)\n    }}\n    \
             return outer.label\n}}\n"
        );
        assert_attempts(&source, "text", &[expected]);
    }
}

// Inside the function `link` is finished, but the slot it names is still read.
#[test]
fn an_alias_borrows_while_the_slot_it_names_is_read_again() {
    let source = "probe {input String, flag Bool -> String:\n    owner = if flag then input else \"x\"\n    \
                  link = owner\n    items = [link]\n    return owner\n}\n";
    assert_attempts(source, "link", &[Borrow]);
}

// `holder` is replaced, so only `writer` still reaches the first `Inner`. It can't edit the
// immutable leaf stored there, but it can read it.
#[test]
fn a_value_borrows_while_an_exclusive_alias_can_still_read_it() {
    for (name, expected) in [("leaf", Borrow), ("other", Transfer)] {
        for operation in ["items = [VALUE]", "edit(~writer, VALUE)"] {
            let operation = operation.replace("VALUE", name);
            assert_attempts(
                &format!(
                    "Leaf = (\nlabel String,\n)\nInner = (\nleaf Leaf,\n)\nOuter = (\ninner Inner,\n)\n\
                     edit {{target ~Inner, value Leaf :\n}}\n\
                     leaf = Leaf(\"Priya\")\nother = Leaf(\"Emmy\")\n\
                     holder ~= Outer(Inner(leaf))\nwriter ~= holder.inner\n\
                     ~holder = Outer(Inner(Leaf(\"Rob\")))\n{operation}\nlabel = writer.leaf.label\n"
                ),
                name,
                &[expected],
            );
        }
    }
}

// `holder` can't edit the leaf either, but `view` reads it through the storage `holder` owns.
#[test]
fn a_holder_borrows_while_a_view_of_its_immutable_part_is_read() {
    for (later, expected) in [("view.label", Borrow), ("\"done\"", Transfer)] {
        assert_attempts(
            &format!(
                "Leaf = (\nlabel String,\n)\nInner = (\nleaf Leaf,\n)\nleaf = Leaf(\"Priya\")\n\
                 holder ~= Inner(leaf)\nview = holder.leaf\nitems = [holder]\nlabel = {later}\n"
            ),
            "holder",
            &[expected],
        );
    }
}

#[test]
fn a_holder_borrows_while_a_lookup_in_its_immutable_map_is_still_read() {
    for (lookup, expected) in [("box.scores.get(\"k\")!", Borrow), ("7", Transfer)] {
        assert_attempts(
            &format!(
                "Box = (\nscores [String -> I32],\n)\nprobe {{ -> I32, Error!:\n    \
                 scores [String -> I32] = [\"k\" -> 7]\n    box ~= Box(scores)\n    score = {lookup}\n    \
                 held = [box]\n    return score\n}}\n"
            ),
            "box",
            &[expected],
        );
    }
}

// The map temporary keeps `name` as its key until `contains` runs, after the nested call.
#[test]
fn a_holder_borrows_while_a_waiting_map_keeps_its_immutable_text_as_a_key() {
    for (key, expected) in [("name", Borrow), ("\"Rob\"", Transfer)] {
        assert_attempts(
            &format!(
                "Holder = (\nname String,\n)\npick {{item Holder -> String:\n    return \"Rob\"\n}}\n\
                 probe {{ -> Bool:\n    name = \"Priya\"\n    holder ~= Holder(name)\n    \
                 return [{key} -> 1].contains(pick(holder))\n}}\n"
            ),
            "holder",
            &[expected],
        );
    }
}

// A function can't see that two of its parameters share a part, so its caller has to keep both.
#[test]
fn a_caller_keeps_both_arguments_when_they_share_a_part() {
    for (part, expected) in [("shared", Borrow), ("Box(2)", Transfer)] {
        let (fixture, report) = checked(&format!(
            "Box = (\ntag I32,\n)\nHolder = (\nbox Box,\n)\n\
             edit {{first ~Holder, second ~Holder:\n    ~first.box = Box(3)\n    \
             ~second.box = Box(4)\n}}\n\
             shared = Box(1)\nleft ~= Holder(shared)\nright ~= Holder({part})\n\
             edit(~left, ~right)\n"
        ));
        for argument in ["left", "right"] {
            assert_eq!(
                attempts_in(&fixture, &report, argument),
                [expected],
                "`{argument}` with {part}"
            );
        }
    }
}

const PARTS: &str = "Box = (\ntag I32,\n)\nHolder = (\nbox Box,\n)\n\
     Pair = (\nleft Holder,\nright Holder,\n)\nNest = (\nholder Holder,\n)\n\
     take {a Holder, b Holder:\n    tag = a.box.tag + b.box.tag\n}\n\
     store {whole Pair, part Holder:\n    tag = whole.left.box.tag + part.box.tag\n}\n";

// The caller can build a `Pair` whose fields hold one `Box`, and can still hand over the pair.
#[test]
fn parts_of_one_parameter_borrow_because_they_may_share() {
    for (body, name, expected) in [
        ("take(pair.left, pair.right)", "pair", &[Borrow, Borrow][..]),
        ("items = [pair.left, pair.right]", "pair", &[Borrow, Borrow]),
        ("items = [pair]", "pair", &[Transfer]),
        // The pair's cleanup still covers `right`.
        ("items = [pair.left]", "pair", &[Borrow]),
        (
            "kept = Nest(pair.left)\n    items = [kept]",
            "kept",
            &[Borrow],
        ),
        (
            "kept = Nest(Holder(Box(1)))\n    items = [kept]",
            "kept",
            &[Transfer],
        ),
    ] {
        let source = format!("{PARTS}probe {{pair Pair:\n    {body}\n}}\n");
        assert_attempts(&source, name, expected);
    }
}

// On one path the literal holds the whole pair, and on the other only a part of it.
#[test]
fn a_chosen_part_borrows_even_when_another_path_holds_the_whole() {
    for (part, expected) in [("pair.left", Borrow), ("Holder(Box(4))", Transfer)] {
        // A value `if` would keep its result in a temporary that also holds the pair.
        let source = format!(
            "{PARTS}probe {{flag Bool, pair Pair:\n    carrier ~[Pair] = []\n    \
             if flag {{\n        ~carrier = [pair]\n    else:\n        \
             ~carrier = [Pair({part}, Holder(Box(3)))]\n    }}\n    kept = [carrier]\n}}\n"
        );
        assert_attempts(&source, "carrier", &[expected]);
    }
}

// The map waits for `pick`, then returns the value that `pick` received.
#[test]
fn an_argument_borrows_while_a_waiting_map_can_return_it() {
    for (entry, expected) in [
        ("item", &[Borrow, Borrow][..]),
        ("Holder(Box(2))", &[Transfer]),
    ] {
        let source = format!(
            "{PARTS}pick {{chosen Holder -> String:\n    return \"k\"\n}}\n\
             probe {{ -> I32, Error!:\n    item = Holder(Box(1))\n    table = [\"k\" -> {entry}]\n    \
             found = table.get(pick(item))!\n    return found.box.tag\n}}\n"
        );
        assert_attempts(&source, "item", expected);
    }
}

// A callback can return a pair whose fields hold one `Box`, or a value that it still holds itself.
#[test]
fn a_callback_result_borrows_without_proof_of_what_else_holds_it() {
    for (result, taken, expected) in [
        ("make()", "result.left", Borrow),
        ("make()", "result", Borrow),
        ("Pair(Holder(Box(1)), Holder(Box(2)))", "result", Transfer),
    ] {
        let source = format!(
            "{PARTS}probe {{make {{-> Pair}}:\n    result = {result}\n    \
             items = [{taken}]\n}}\n"
        );
        assert_attempts(&source, "result", &[expected]);
    }
}

// A bound call result also has a temporary that can read it. Here that temporary ended with its
// branch, so only the missing proof is left.
#[test]
fn a_stored_callback_result_borrows_after_its_temporary_is_gone() {
    for (value, expected) in [
        ("make()", Borrow),
        ("Pair(Holder(Box(1)), Holder(Box(2)))", Transfer),
    ] {
        let source = format!(
            "{PARTS}probe {{flag Bool, make {{-> Pair}}:\n    carrier ~[Pair] = []\n    \
             if flag {{\n        ~carrier = [{value}]\n    else:\n        \
             ~carrier = [Pair(Holder(Box(4)), Holder(Box(3)))]\n    }}\n    kept = [carrier]\n}}\n"
        );
        assert_attempts(&source, "carrier", &[expected]);
    }
}

#[test]
fn a_scalar_field_borrows_because_its_holder_keeps_it() {
    for (argument, name, expected) in [("~item.tag", "item", Borrow), ("~count", "count", Transfer)]
    {
        let source = format!(
            "{PARTS}bump {{number ~I32:\n    ~number = number + 1\n}}\n\
             item ~= Box(1)\ncount ~= 1\nbump({argument})\n"
        );
        assert_attempts(&source, name, &[expected]);
    }
}

#[test]
fn parts_transfer_when_they_were_built_separately() {
    let source = format!(
        "{PARTS}first = Holder(Box(1))\nsecond = Holder(Box(2))\npair = Pair(first, second)\n\
         take(pair.left, pair.right)\n"
    );
    assert_attempts(&source, "pair", &[Transfer, Transfer]);
}

// `pair.right` can hold the same `Box` as the part that `kept` took out.
#[test]
fn a_whole_borrows_while_a_part_taken_from_it_is_read() {
    for (part, expected) in [("pair.left", Borrow), ("Holder(Box(3))", Transfer)] {
        for use_pair in [
            "items = [pair]\n    tag = kept.holder.box.tag",
            "store(pair, kept.holder)",
        ] {
            let source = format!(
                "{PARTS}probe {{pair ~Pair:\n    kept = Nest({part})\n    \
                 ~pair.left = Holder(Box(1))\n    {use_pair}\n}}\n"
            );
            assert_attempts(&source, "pair", &[expected]);
        }
    }
}

// Removing an element doesn't show that it shares nothing with the elements left behind.
#[test]
fn a_collection_borrows_while_an_element_removed_from_it_is_read() {
    for (parameter, setup, expected) in [
        ("items ~[Holder]", "", Borrow),
        // The only element was built separately, so nothing left behind can share with it.
        (
            "",
            "item = Holder(Box(1))\n    items ~= [item]\n    ",
            Transfer,
        ),
    ] {
        let source = format!(
            "{PARTS}probe {{{parameter} -> I32, Error!:\n    {setup}first = ~items.remove(0)!\n    \
             kept = [items]\n    return first.box.tag\n}}\n"
        );
        assert_attempts(&source, "items", &[expected]);
    }
}

#[test]
fn a_map_borrows_while_an_entry_lookup_is_still_read() {
    let source = |lookup: &str| {
        format!(
            "probe {{ -> I32, Error!:\n    scores ~[String -> I32] = [\"k\" -> 7]\n    score = {lookup}\n    \
             held = [scores]\n    return score\n}}\n"
        )
    };
    assert_attempts(&source("scores.get(\"k\")!"), "scores", &[Borrow]);
    assert_attempts(&source("7"), "scores", &[Transfer]);
}

#[test]
fn a_captured_value_borrows_while_a_callback_result_can_refer_to_it() {
    for (result, expected) in [("kid", Borrow), ("Kid(\"Rob\")", Transfer)] {
        assert_attempts(
            &format!(
                "Kid = (\ntitle String,\n)\npick {{make {{-> Kid}} -> Kid:\n    return make()\n}}\n\
                 probe {{ -> Kid:\n    kid ~= Kid(\"Priya\")\n    found = pick({{: return {result}}})\n    \
                 items = [kid]\n    return copy found\n}}\n"
            ),
            "kid",
            &[expected],
        );
    }
}

// An empty map can't return an entry, so only the error side of this lookup runs.
#[test]
fn an_outcome_this_call_cannot_reach_publishes_no_write() {
    let source = |before: &str| {
        format!(
            "probe {{kept ~[I32], failed ~[I32] -> I32:\n    scores ~[String -> I32] = [\"k\" -> 7]\n    {before}\n    \
             value = scores.get(\"k\") catch {{\n        ~failed.push(1)\n        return 0\n    }}\n    \
             ~kept.push(value)\n    return value\n}}\n"
        )
    };
    for (before, kept) in [
        ("~scores.clear()", PublicCallMutationEffect::NoWrite),
        ("sentinel = 0", PublicCallMutationEffect::Writes),
    ] {
        let (fixture, report) = checked(&source(before));
        assert_eq!(
            report
                .analysis
                .terminator_facts
                .values()
                .any(|fact| fact.ruled_out.success && !fact.ruled_out.error),
            kept == PublicCallMutationEffect::NoWrite,
            "{before}"
        );
        let probe = fixture
            .hir
            .functions
            .iter()
            .find(|function| function.params.len() == 2)
            .expect("the fixture declares probe");
        let parameters = &report.analysis.public_call_summaries[&probe.id].parameters;
        assert_eq!(parameters[0].mutation, kept, "{before}");
        assert_eq!(
            parameters[1].mutation,
            PublicCallMutationEffect::Writes,
            "{before}"
        );
    }
}

#[test]
fn a_forwarded_or_recursive_call_borrows_what_its_live_result_keeps() {
    let forwarded = "same {input String -> String:\n    return RESULT\n}\n\
                     relay {input String, again Bool -> String:\n    return same(input)\n}\n";
    let recursive = "relay {input String, again Bool -> String:\n    if again {\n        \
                     return relay(input, false)\n    }\n    return RESULT\n}\n";
    for callee in [forwarded, recursive] {
        for (result, expected) in [("input", Borrow), ("copy input", Transfer)] {
            assert_attempts(
                &format!(
                    "{}text ~= \"hello\"\nkept = relay(text, true)\nlabel = kept\n",
                    callee.replace("RESULT", result)
                ),
                "text",
                &[expected],
            );
        }
    }
}

// The checker also enters `probe` as if its argument were a field of some caller's value. Only
// that caller can see the rest of the value, so it makes that decision.
#[test]
fn a_forwarded_argument_transfers_unless_this_function_takes_a_part_of_it() {
    let fixture =
        ImportedCallFixture::new("$export\nbump {number ~I32 :\n    ~number = number + 1\n}\n");
    for (parameter, argument, expected) in
        [("I32", "~value", Transfer), ("Box", "~value.tag", Borrow)]
    {
        let caller = lower_caller(
            &fixture,
            &format!(
                "@donor bump\nBox = (\ntag I32,\n)\nprobe {{value ~{parameter} :\n    bump({argument})\n}}\n"
            ),
        );
        let report = run_prepared_borrow_checker(&caller).expect("the caller passes");
        assert_eq!(
            attempts_in(&caller, &report, "value"),
            [expected],
            "{argument}"
        );
    }
}

/// Lower a module that imports the one callable which `fixture` exports.
fn lower_caller(fixture: &ImportedCallFixture, source: &str) -> PreparedHirFixture {
    let donor = fixture
        .donor
        .hir
        .functions
        .iter()
        .find(|function| !function.params.is_empty())
        .expect("the donor declares one callable")
        .id;
    let summary = run_prepared_borrow_checker(&fixture.donor)
        .expect("the donor passes")
        .analysis
        .public_call_summaries[&donor]
        .clone();
    fixture.lower_relay(donor, summary, source)
}

#[test]
fn an_imported_call_borrows_what_its_live_result_keeps() {
    for (result, expected) in [("value", Borrow), ("copy value", Transfer)] {
        let fixture = ImportedCallFixture::new(&format!(
            "$export\npass {{value String  -> String:\n    return {result}\n}}\n"
        ));
        let caller = lower_caller(
            &fixture,
            "@donor pass\nprobe {  -> String:\n    text ~= \"hello\"\n    kept = pass(text)\n    return kept\n}\n",
        );
        let report = run_prepared_borrow_checker(&caller).expect("the caller passes");
        assert_eq!(
            attempts_in(&caller, &report, "text"),
            [expected],
            "{result}"
        );
    }
}
