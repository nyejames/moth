# AUD-0091: Syntax activation Phase 0 comments

- State: `complete`
- Kind: `Comments`
- Area: `feature.syntax_activation_baseline` - source ownership, ordering and non-local intent across retained handoffs.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `c62a51bbd71ae63bf8848949d01a93bb9cc2b57c`; official Darwin arm64, Rust 1.99.0, Node 24.21.0. The confirmed Wire/Route handoff is accepted. Phase 0 focused tests and matched baselines ran before inspection. No grammar or capability was enabled.

## Checked and clean for the activation handoff

The half-open body excludes the function closer, the portable wrapper rebuild retains semantic routing and provenance, and runtime borrow consumes stabilized call metadata. Remove comments about the old pipe/colon/semicolon and implicit chain machinery with those owners. Carry forward opener ownership, ordinary newline-leading `is` and exact-view, one-evaluation routing.

## Unrelated lead

`freeze_live_values` conflates live-access validation before staging with result-type validation during staging. The existing mistyped-slot test checks the actual transaction, and the [bug queue](../../../bug-reports.md#const-freeze-comment-conflates-access-and-result-type-validation) tracks the comment wording. It predates retirement and changes no proof; production source was not edited in Phase 0. The [activation trace](../../evidence/syntax-activation-baseline.md#four-source-to-consumer-traces) describes both validation points.
