# AUD-0083: Wiring Phase 2 style

- State: `complete`
- Kind: `Style`
- Area: `feature.wiring_retirement_cutover` - Ordinary call routing and canonical signature/public projection handoffs.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `b34c4107072f6d1eb2cd1fec83d2df57bef05122` on `feature/wiring-official-handoff`. The no-pruning handoff gate passed. The [Phase 2 checkpoint](../../evidence/wiring-removal-baseline.md#phase-2-official-worktree-verification) records the post-correction gate separately.

## What was inspected

Ordinary slot routing, missing choice fields, direct and retained generic receiver calls, canonical parameter projection and generated private type installation. Used the [Style checklist](../../audit-kinds/style.md), [codebase style guide](../../../developer-docs/style-guide/style-guide.mtf) and [Phase 1 style audit](./AUD-0076-wiring-removal-style.md).

## Findings

### AUD-0083-F01: Require declared slots at the ready generic receiver boundary

- State: `closed`
- Evidence: removal replaced the typed ready entry with an optional expectation slice. A generic receiver without expectations cannot retain the slots inference requires. Current callers passed them, but the API allowed invalid use.
- Resolution: both generic receiver callers use `parse_source_receiver_arguments_ready` with a required slice and method name. The optional entry is local to expressions for anonymous const records and parser tests. The shared parser still owns syntax, routing and deferral.
- Independent verification: direct and retained paths exclude `this`, preserve method names and author order, and use the same private propagation policy. An empty signature remains distinct from untyped parsing. Named generic receiver and anonymous record replay passed.

## Limitations

Sampled the cutover API and direct consumers, not general Rust style or syntax activation.
