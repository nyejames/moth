# AUD-0082: Wiring Phase 2 tests

- State: `complete`
- Kind: `Tests`
- Area: `feature.wiring_retirement_cutover` - Frozen 97-case ledger, moved controls and precise regression contracts.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `b34c4107072f6d1eb2cd1fec83d2df57bef05122` on `feature/wiring-official-handoff`. The no-pruning handoff gate passed. The [Phase 2 checkpoint](../../evidence/wiring-removal-baseline.md#phase-2-official-worktree-verification) records the post-correction gate separately.

## What was inspected

Reconciled the tracked Phase 0 manifest, directories and backend blocks with the [fixture ledger](../../evidence/wiring-removal-baseline.md#fixture-dispositions), the current inventory and moved witnesses. Used the [Tests checklist](../../audit-kinds/tests.md), [testing standards](../../../developer-docs/style-guide/testing.mtf) and [Phase 1 tests audit](./AUD-0075-wiring-removal-tests.md).

## Findings

### AUD-0082-F01: Exercise the former names as value parameters

- State: `closed`
- Evidence: the ordinary-name fixtures covered nominal types, aliases and generic binders but would not catch the old reservation in body parameter installation.
- Resolution: extend `identifier_naming_warnings_mixed`. Its function binds `Wire` and `Route` as ordinary parameters and observes both in exact output. It now requires seven `MOTH-RULE-0021` warnings, two more than before. Renewed reservation, missing scope bindings or wrong runtime values fail the case. This is the current Alpha warning contract, not the later hard naming rule.

### AUD-0082-F02: Moved borrow test retains its obsolete project identity

- State: `closed`
- Resolution: same cause and fix as [AUD-0081-F01](./AUD-0081-wiring-phase-2-redundancy.md#aud-0081-f01-remove-the-retired-identity-from-the-moved-borrow-case).

### AUD-0082-F03: Dormant generated Wasm validity is also checked by the backend baseline

- State: `rejected`
- Rationale: retain the authored valid-artifact contract independent of the runner's universal baseline. No test or assertion pruning in this checkpoint.

## Checked and clean

All 97 former IDs reconcile once: 21 carry, 22 move, 54 retire. The 102 original backend expectations are historical. No former case registration, directory or tag survives. The direct ordering edge, source and malformed-HIR payload omissions, canonical import/sidecar identity and privacy, reached/dormant target outcomes and shared-first borrow assertions catch distinct regressions.

## Limitations

Retirement and related tests only, not a general fixture or feature-matrix audit. No future closure contract is under test.
