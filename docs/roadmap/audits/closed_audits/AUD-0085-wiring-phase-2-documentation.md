# AUD-0085: Wiring Phase 2 documentation

- State: `complete`
- Kind: `Documentation`
- Area: `feature.wiring_retirement_cutover` - Active support claims, durable historical evidence and plan retirement links.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `b34c4107072f6d1eb2cd1fec83d2df57bef05122` on `feature/wiring-official-handoff`. The no-pruning handoff gate passed. The [Phase 2 checkpoint](../../evidence/wiring-removal-baseline.md#phase-2-official-worktree-verification) records the post-correction gate separately.

## What was inspected

The [progress matrix](../../../docs/progress/@entry.moth), roadmap sequence, [retirement evidence](../../evidence/wiring-removal-baseline.md) and [activation handoff](../../evidence/frontend-preparation-findings.md#syntax-activation-and-cutover-checks). Compared the current status to ordinary declaration/call semantics, independent target and ABI rejection, and the [Phase 1 review](./AUD-0078-wiring-removal-documentation.md). Used the [Documentation checklist](../../audit-kinds/documentation.md).

## Findings

### AUD-0085-F01: Preserve navigation when retiring the plan

- State: `closed`
- Evidence: the roadmap and 14 archived audit reports linked to the plan. Their links would break on deletion.
- Resolution: remove the roadmap bullet with the plan. The Phase 0 reports keep their existing durable baseline links. The Phase 1 reports point to the surviving removal checkpoint. Quoted historical evidence remains intact.

### AUD-0085-F02: Distinguish the old handoff from the completed verification

- State: `closed`
- Evidence: historical evidence still instructed readers to resume or stop at earlier phases; the active G1 preparation handoff linked no successor.
- Resolution: relabel the historical runs, link the official verification and keep verification on the actual syntax activation tree separate.

## Checked and clean

The release docs build presents the progress row: Wire and Route contracts removed on all targets, both spellings ordinary, syntax migration still pending, no target implements closures. No change to language examples or support status.

## Limitations

Only the retirement trail and generated progress slice were checked, not every docs route, example or editor grammar.
