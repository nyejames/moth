# AUD-0097: Syntax Phase 1 style

- State: `complete`
- Kind: `Style`
- Area: `feature.syntax_structural_boundaries`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `7e587aea79fa0bfc8bf75e1f81f02a0a24dfa2fd` plus the Phase 1 checkpoint diff on `feature/wiring-official-handoff`. [Focused validation](../../evidence/syntax-phase-1-structural-boundaries.md#focused-checks) passed; no grammar activated.

## What was inspected

Changed Stage 2 classification plus header registration and trait owner calls; Stage 4 continuation predicates, arm/body calls and diagnostic producer boundaries. Authorities: style guide and stage ownership.

## Findings

None.

## Checked and clean

The classifier returns one reused value only when the known name or runtime binding requires it. The copied follower tag remains available after declaration parsing advances the cursor. Early implicit/grouped continuation is preserved; a next token that cannot continue does not justify the bounded scan, while plausible operators still reach it. Dropping the unused arm candidate data leaves actual authored separator location with the parser, not with routing. The alternative of a new message from generic body parsing would add permanent state to avoid a temporary syntax query.

## Limitations

Changed current-grammar functions and immediate consumers only; no unrelated parser cleanup.
