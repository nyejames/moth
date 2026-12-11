# AUD-0100: Syntax Phase 2 diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `frontend.ast.literal-template-construction`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `4d95c9090c58dfbda1654fc7d0ae3064ff3417b6` plus the Phase 2 candidate on `feature/wiring-official-handoff`. [Phase 2 evidence](../../evidence/syntax-phase-2-construction.md) records scoped validation and limitations.

## What was inspected

Curly-literal entry/closer and finishers through deferred numeric completion and diagnostic rendering; contextual slot routing through `head_chain.rs`, `contributions.rs` and static/runtime consumers.

## Authorities read

Diagnostics checklist, compiler stage and data-layout contracts, canonical collection/map/numeric and template/slot contracts, Alpha progress.

## Existing findings and active plans checked

Syntax Phase 2 and its Phase 0 owner traces, relevant audit-log coverage, open findings and bug reports. No existing formal finding covers this candidate boundary; Phase 3/4 work remains separately ordered.

## Findings

None.

## Checked and clean

Terse diagnostics preserve the reason and primary start for explicit and late exact U64 duplicates (both point to the second key); neither version had a first-key label. Shorthand emptiness and capacity remain distinct after checking the closer. A named insert for a nonexistent guard key and a runtime expression in an inactive const body still reject at their own sites. Meaningful text after positional exhaustion still reaches the existing no-default diagnostic; formatting-only whitespace does not advance the cursor.

## Limitations

Does not claim all span ends, related-label rendering, recovery modes, later grammar or target-policy diagnoses. Checked receipts and traced the producer; correction replay confirms the required opening span.
