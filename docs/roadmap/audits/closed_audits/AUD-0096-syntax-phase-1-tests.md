# AUD-0096: Syntax Phase 1 tests

- State: `complete`
- Kind: `Tests`
- Area: `feature.syntax_structural_boundaries`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `7e587aea79fa0bfc8bf75e1f81f02a0a24dfa2fd` plus the Phase 1 checkpoint diff on `feature/wiring-official-handoff`. [Focused validation](../../evidence/syntax-phase-1-structural-boundaries.md#focused-checks) passed; no grammar activated.

## What was inspected

Existing signed/leading-`is` HTML and neighboring relational arm owners, adapted classifier assertions, duplicate/conformance, directive/source role, entry order, guard, separator and closer controls. Authority: testing admission, appropriate strict oracles and the live migration ledger.

## Findings

None.

## Checked and clean

The extended signed fixture's exact output requires the signed arm and an evaluated newline-leading `is`, and `< 0 =>` must parse as a sibling. Independent counter-check: this input never executes that sibling; the assigning-arm AST test and `match_relational_int` cover it separately, so new cases are not needed. Entry output order and artifact slots, exact closer diagnostics and distinct duplicate/metadata routes stay owned by their existing fixtures. The strengthened fixture passes with both binaries. The actual case list is identical; no test or backend block retired. The paired named controls and honesty results are in the [checkpoint evidence](../../evidence/syntax-phase-1-structural-boundaries.md#focused-checks).

## Limitations

Selected tests cover Alpha on the affected paths, not the entire cross-target or platform matrix.
