# AUD-0084: Wiring Phase 2 comments

- State: `complete`
- Kind: `Comments`
- Area: `feature.wiring_retirement_cutover` - Intent landmarks across declaration and argument routing, signatures and target validation.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `b34c4107072f6d1eb2cd1fec83d2df57bef05122` on `feature/wiring-official-handoff`. The no-pruning handoff gate passed. The [Phase 2 checkpoint](../../evidence/wiring-removal-baseline.md#phase-2-official-worktree-verification) records the post-correction gate separately.

## What was inspected

Type-start lookahead and declaration dispatch, shared argument slots and numeric witnesses, nominal-first import and generated signature publication, HIR choice layout, target reachability and host ABI selection. Used the [Comments checklist](../../audit-kinds/comments.md), [compiler design](../../../compiler-design-overview.md) and [Phase 1 comments audit](./AUD-0077-wiring-removal-comments.md).

## Checked and clean

The inspected comments explain current owners and invariants: named slots and deferred expression fragments are distinct, imported signature-only types need not become source-visible, HIR choice IDs index their layout owner and unsupported exports differ from invalid host registrations. No live comment retains a former parameter rule. The typed receiver entry names its slot dependency without duplicating parser policy.

## Limitations

Production comments along the sampled boundaries only. Historical evidence, unrelated routing and future closure design were not audited as live comments.
