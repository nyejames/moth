# AUD-0078: Wiring removal documentation

- State: `complete`
- Kind: `Documentation`
- Area: `feature.wiring_retirement_cutover` - Active support matrix and phase handoff, historical evidence and deferred syntax/closure scope.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Phase 1 candidate over `7bb33810514b1955115ecf17962012e3d71c72a2`; the earlier reviewed controls remain in [pre-removal evidence](../../evidence/wiring-removal-baseline.md).

## What was inspected

The [progress matrix](../../../docs/progress/@entry.moth), [removal checkpoint](../../evidence/wiring-removal-baseline.md#phase-1-removal-checkpoint) and durable [baseline](../../evidence/wiring-removal-baseline.md). Used the [Documentation checklist](../../audit-kinds/documentation.md) and the earlier [AUD-0071](./AUD-0071-wiring-baseline-documentation.md), comparing status to declaration parsing, ordinary choice lowering, Wasm reachability and host rejection.

## Checked and clean

Both former spellings are ordinary names on the current compiler. No target implements closures. The historic live results remain attributed to the pre-removal revision. The Phase 1 handoff preserves the ordinary controls and future closure evidence without claiming Phase 2, syntax or release readiness.

The current compiler's `String` handling is unchanged. Future treatment of `String` as a readable alias of `[Char]` is part of the separate design and is not implemented or qualified by this checkpoint. The docs release build and generated progress row were checked by the coordinator without UI or other worktree access. No general documentation or editor audit.
