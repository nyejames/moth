# AUD-0095: Syntax Phase 1 redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `feature.syntax_structural_boundaries`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `7e587aea79fa0bfc8bf75e1f81f02a0a24dfa2fd` plus the Phase 1 checkpoint diff on `feature/wiring-official-handoff`. [Focused validation](../../evidence/syntax-phase-1-structural-boundaries.md#focused-checks) passed; no grammar activated.

## What was inspected

Stage 1 sign and physical-line probes, Stage 2 shell/signature/range and duplicate or directive routes, Stage 4 arm, closer, body and expression queries. Authorities: compiler and retained token range contract, Phase 1 and ordered Phase 4 cutovers.

## Findings

None.

## Checked and clean

Deleted the duplicate, trait-after-`must` and specialized-conformance candidate wrappers, the arm payload/column/coordinate API and the current-position forwarder. Directive preflight and known-name routing can still classify the same follower; declaration parsers still consume syntax for their owned ranges and diagnostics. Body stop and parent arm dispatch can check the same position; a generic body-result protocol just for Alpha would outlive its purpose. The [retained owner map](../../evidence/syntax-phase-1-structural-boundaries.md#current-owners-and-cutover-deletions) separates those overlaps from the lexical sign, physical `::` disambiguation, malformed-arrow, `=>`-only, same-line span and grouped-EOF queries.

## Limitations

Only current producers and consumers were assessed. Keep the remaining source-dependent replacements with their immediate Phase 4A/4C owners.
