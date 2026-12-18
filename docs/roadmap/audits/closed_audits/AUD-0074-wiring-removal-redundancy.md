# AUD-0074: Wiring removal redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `feature.wiring_retirement_cutover` - Retired parameter metadata, executable operations, lookup rules and shared compiler handoffs.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Phase 1 candidate over `7bb33810514b1955115ecf17962012e3d71c72a2`; the earlier reviewed controls remain in [pre-removal evidence](../../evidence/wiring-removal-baseline.md).

## What was inspected

Declaration and name ownership, AST call and constructor parsing, ordinary signature facts through public and generated interfaces and the executable AST/HIR/target path. Used the [Redundancy checklist](../../audit-kinds/redundancy.md), [compiler stage handoffs](../../../compiler-design-overview.md), the [removal checkpoint](../../evidence/wiring-removal-baseline.md#phase-1-removal-checkpoint) and [AUD-0067](./AUD-0067-wiring-baseline-redundancy.md).

## Findings

### AUD-0074-F01: Keep one retained choice payload view

- State: `closed`
- Evidence: the deferred generic choice held the full variant beside field views copied from its payload. The shared finisher needed only the field names and their order. Route's removed captured-prefix decision was the reason to retain both representations.
- Resolution: retained the selected variant's name, index and span with the existing field views. The ordinary finisher iterates names from either those views or concrete fields without another list. Independent review verified that completion still uses the same slot, authored ordinal, type, access and const-validation facts. The generic numeric choice success and conflict cases passed.

### AUD-0074-F02: Keep retention private to the shared parser

- State: `closed`
- Evidence: the ready entry point accepted a context that could request an impossible retained result. The router read only its syntax and ordinary callers always chose propagation.
- Resolution: the ready entry point and router take `CallArgumentSyntax`. Shared parsing still owns the real retention policy. Independently verified ordinary, host, builtin and anonymous-record routing. See [AUD-0076](./AUD-0076-wiring-removal-style.md).

## Checked and clean

The retired metadata, AST/HIR operation, scope logic and target scan have no production consumer. Public signature dependencies and private blueprints still serve separate visibility domains. This inspection does not cover unrelated route mechanisms or all AST and HIR algorithms.
