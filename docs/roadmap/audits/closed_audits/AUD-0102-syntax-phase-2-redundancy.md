# AUD-0102: Syntax Phase 2 redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.ast.literal-template-construction`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `4d95c9090c58dfbda1654fc7d0ae3064ff3417b6` plus the Phase 2 candidate on `feature/wiring-official-handoff`. [Phase 2 evidence](../../evidence/syntax-phase-2-construction.md) records scoped validation and limitations.

## What was inspected

Alpha dispatch, typed and inferred parser exits, numeric completion, ordered AST operand ranges; sorted slot schema through contribution routing, placeholder expansion and runtime source planning.

## Authorities read

Redundancy checklist, Stage 4 compiler contracts, final bracket/surface design, canonical collections/maps and template slots, and Alpha progress.

## Existing findings and active plans checked

Syntax Phase 2 and its Phase 0 owner traces, relevant audit-log coverage, open findings and bug reports. No existing formal finding covers this candidate boundary; Phase 3/4 work remains separately ordered.

## Findings

None.

## Checked and clean

One finisher per literal shape shares the existing typed builders. The deferred path still owns exact numeric settlement; neither path reparses entries or introduces a new lowering owner. The removed positional-vector API and manual index have no production callers. Capacity shorthand and implicit receiver layers still have live Alpha users; Phase 3 retains its planned partition-copy work, and Phase 4 owns grammar deletion. ConstRequired and Value still have distinct authority and cannot substitute for one another.

## Limitations

Direct consumers of the three production files only; broader grammar, publication and target ownership are not reviewed.
