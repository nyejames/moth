# AUD-0098: Syntax Phase 1 comments

- State: `complete`
- Kind: `Comments`
- Area: `feature.syntax_structural_boundaries`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `7e587aea79fa0bfc8bf75e1f81f02a0a24dfa2fd` plus the Phase 1 checkpoint diff on `feature/wiring-official-handoff`. [Focused validation](../../evidence/syntax-phase-1-structural-boundaries.md#focused-checks) passed; no grammar activated.

## What was inspected

Edited comments in `file_parser.rs`, `parse_expression_dispatch.rs`, `match_arm_boundaries.rs`, and adjacent lexical, directive, body and closer contracts. Authorities: compiler stage ownership and style guide.

## Findings

### AUD-0098-F01: Explain the non-colon `must` exception

- State: `closed`
- The first comment explained conformance reuse but not why incompatibility and malformed forms must bypass duplicate-name routing. Repeated `A must not B` reaches the incompatibility owner; repeated bare `A must` must report the missing trait, not a duplicate.
- Corrected the comment in `headers/file_parser.rs` without changing behavior. Independent verification rejected an intermediate wording that could imply a second definition was permitted, then accepted the exact final wording. The paired malformed witness rejects with one `MOTH-RULE-0043` at `3:7` and no warnings.

## Checked and clean

Early continuation, the cheap tag gate, guard newline, `->` recovery and the stricter post-closer check are described by their actual callers. No reference to the removed candidate coordinates or column survives.

## Limitations

Non-local intent in the revised paths and immediate consumers, not a broader prose audit.
