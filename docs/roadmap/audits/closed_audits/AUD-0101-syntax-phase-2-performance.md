# AUD-0101: Syntax Phase 2 performance

- State: `complete`
- Kind: `Performance`
- Area: `frontend.ast.literal-template-construction`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `4d95c9090c58dfbda1654fc7d0ae3064ff3417b6` plus the Phase 2 candidate on `feature/wiring-official-handoff`. [Phase 2 evidence](../../evidence/syntax-phase-2-construction.md) records scoped validation and limitations.

## What was inspected

Literal assembly, both positional-vector consumers, and the static/runtime template boundaries. Compared five same-input cohorts, allocation and preparation counters, identical release HTML and alternating collection timings.

## Authorities read

Performance checklist, compiler AST/TIR-to-HIR and validation standards.

## Existing findings and active plans checked

Syntax Phase 2 and its Phase 0 owner traces, relevant audit-log coverage, open findings and bug reports. No existing formal finding covers this candidate boundary; Phase 3/4 work remains separately ordered.

## Findings

None.

## Checked and clean

The flat aggregate witness stays outside template construction and planning. Template stress and the positional witness each lose two allocator calls: both reuse the schema's existing sorted set rather than collecting a temporary vector. No retained-byte or peak-byte change was measured. The repeated-slot control still has one runtime slot handoff. The initial collection batching difference was largely in borrow convergence; alternating runs test time-order drift. Do not infer a latency win from a smaller allocation count.

## Limitations

One Darwin arm64 host, detailed-timer/probe feature build and small fixed workloads, not scaling or merge qualification. The allocator counters are process deltas; the TIR creation counters are copy-pass counters, not an enumeration of original parser allocations.
