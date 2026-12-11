# AUD-0093: Syntax Phase 1 diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `feature.syntax_structural_boundaries`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `7e587aea79fa0bfc8bf75e1f81f02a0a24dfa2fd` plus the Phase 1 checkpoint diff on `feature/wiring-official-handoff`. [Focused validation](../../evidence/syntax-phase-1-structural-boundaries.md#focused-checks) passed; no grammar activated.

## What was inspected

`headers/header_dispatch.rs` (capture and `match_body_floor`), `headers/file_parser.rs` (trait/duplicate routing), `ast/statements/{match_arm_boundaries,body_dispatch,branching,match_headers}.rs`, expression newline dispatch and exact fixtures. Authorities: compiler Stages 1–4, compact source-owned token and diagnostic rules, canonical pattern/conformance contracts and the Phase 1 procedure.

## Findings

None.

## Checked and clean

Grouped EOF retains `MOTH-SYNTAX-0017` at `3:2` with opener `2:12`; the stolen closer keeps `MOTH-SYNTAX-0042 / unclosed_source_scope.function_body` at `6:2`, with ordered related locations `2:18` and `6:1`. Inside an arm `Busy:` remains `invalid_match_arm.expected_arm_header` on the name, without widening to region syntax. Wrong `->`, a same-line `=>`, a missing guard operand, and a semicolon after an exhaustive child use their distinct diagnostic paths. At the whole-source cursor, `must:` remains a duplicate definition with the previous site labelled; other `must` forms keep metadata diagnostics and `Box of I32` remains `MOTH-DEFERRED-0001` at `9:1`. The counter-check was whether taking the cheap token-class gate earlier could change precedence; for an absent or non-continuing token the result is already false.

## Limitations

Not all malformed permutations have recorded pairs. Some exact producer sites are traced statically; the grouped/stolen sites and malformed controls are replayed.
