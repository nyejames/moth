use super::{ResultFixture, compare_snapshot_reports, guarded_generated_gate, named_function};
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::{
    foreign::SiteRef, test_support::compact_bag_for_test,
};
use crate::compiler_frontend::public_call_summary::FunctionReturnAliasSummary;
use crate::compiler_frontend::public_call_summary::typed::{
    PortId,
    guard::{Guard, IdentityKind, Predicate},
    lane::{Lane, Product, with_reference_snapshot_fold},
};

#[test]
fn snapshot_invoke_preserves_first_borrow_diagnostic() {
    const MODULE: &str = r#"Tag = (tag I32)
Pair = (left I32, right I32)
separate {a Tag, b Tag :
    return
}
together {a Tag, b Tag :
    return
}
choose {a Tag, b Tag, flag Bool  -> I32, Error!:
    if flag {
        separate(a, b)
        return 7
    }
    together(a, b)
    return! Error("same tag")
}
update {first ~I32, second ~I32 :
    ~first = 3
    ~second = 4
}
update_and_read {target ~I32, observed I32 :
    ~target = copy observed
}
probe {first Bool, flag Bool  -> I32:
    one = Tag(1)
    two = Tag(2)
    pair ~= Pair(1, 2)
    if first {
        result = choose(one, two, flag) catch then 0
        update(~pair.left, ~pair.left)
        return result
    }
    result = choose(one, one, flag) catch {
        update_and_read(~pair.left, pair.left)
        return pair.left
    }
    return result
}
"#;
    const FIRST: &str = "update(~pair.left, ~pair.left)";
    const SECOND: &str = "update_and_read(~pair.left, pair.left)";
    let accepted_first = "update(~pair.left, ~pair.right)";
    let accepted_second = "update_and_read(~pair.left, pair.right)";

    // The two branch-local Invokes see different feasible presentations.
    // Fixing the first failing branch exposes the distinct second diagnostic.

    for (source, expected) in [
        (MODULE.to_owned(), Some((FIRST, "MOTH-BORROW-0002"))),
        (
            MODULE.replace(FIRST, accepted_first),
            Some((SECOND, "MOTH-BORROW-0003")),
        ),
        (
            MODULE
                .replace(FIRST, accepted_first)
                .replace(SECOND, accepted_second),
            None,
        ),
    ] {
        let mut fixture = ResultFixture::new(&source);
        guarded_generated_gate(&mut fixture, "separate", &[], true);
        let separate = fixture
            .0
            .hir
            .generated_call_summaries
            .values_mut()
            .next()
            .unwrap();
        let FunctionReturnAliasSummary::Known(facts) = &mut separate.return_alias else {
            unreachable!()
        };
        facts.success = Lane::guarded(
            Guard::new([(
                Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1)),
                false,
            )])
            .unwrap(),
            Product::default(),
        );
        guarded_generated_gate(&mut fixture, "together", &[], true);

        if let Some((statement, code)) = expected {
            let run = || {
                let draft = fixture
                    .checker()
                    .run_cold()
                    .expect_err("the reached overlapping operands must fail")
                    .into_draft_or_infrastructure()
                    .expect("a real borrow diagnostic, not an infrastructure error");
                let bag = compact_bag_for_test(DiagnosticBag::from(draft), None);
                let diagnostic = bag.first().unwrap();
                let SiteRef::Local(span) = diagnostic.primary_site() else {
                    panic!("expected the caller operand's source span");
                };
                (
                    diagnostic.descriptor().code,
                    span.local().inline_range().unwrap(),
                )
            };
            let reference = with_reference_snapshot_fold(run);
            let actual = run();
            let start = source.find(statement).unwrap() as u32;
            assert_eq!(reference.0, code);
            assert!((start..start + statement.len() as u32).contains(&reference.1.start()));
            assert_eq!(
                actual, reference,
                "exact first diagnostic code and source span"
            );
        } else {
            let report = compare_snapshot_reports(&fixture);
            let checker = fixture.checker();
            let choose = named_function(&checker, "choose");
            let summary = report.analysis.public_call_summaries[&choose.id]
                .return_alias
                .facts()
                .unwrap();
            for same in [false, true] {
                let holds = |predicate| match predicate {
                    Predicate::Equal(IdentityKind::Allocation, _, _) => same,
                    _ => false,
                };
                assert_eq!(summary.success.for_presentation(holds).is_some(), !same);
                assert_eq!(summary.error.for_presentation(holds).is_some(), same);
            }
        }
    }
}
