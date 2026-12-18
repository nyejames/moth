# AUD-0075: Wiring removal tests

- State: `complete`
- Kind: `Tests`
- Area: `feature.wiring_retirement_cutover` - Retired fixture ledger, ordinary replacements and direct identity and visibility observers.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Phase 1 candidate over `7bb33810514b1955115ecf17962012e3d71c72a2`; the earlier reviewed controls remain in [pre-removal evidence](../../evidence/wiring-removal-baseline.md).

## What was inspected

All retired manifest IDs and dispositions, the new and changed expectations and the Rust observers for signature identity and visibility, HIR, borrow and ABI. Used the [Tests checklist](../../audit-kinds/tests.md), [testing standards](../../../developer-docs/style-guide/testing.mtf), the [removal checkpoint](../../evidence/wiring-removal-baseline.md#phase-1-removal-checkpoint) and prior [AUD-0068](./AUD-0068-wiring-baseline-tests.md).

## Findings

### AUD-0075-F01: Observe the actual declaration-order hint

- State: `closed`
- Evidence: the runtime `Route` with a later `Wire` can work after AST pre-registers all local nominal identities, even if the `Route → Wire` ordering hint is absent.
- Resolution: the existing field-hint test now requires a `SourceOwned` edge to the exact later `Wire`. The runtime case still verifies ordinary construction. Another reviewer traced the hint as consumed rather than reconstructed in Stage 3. The exact header test passed.

### AUD-0075-F02: Check the generated declaration visibility gate

- State: `closed`
- Evidence: a provider-private `Request` could become visible through declaration fallback even if both direct name maps stayed clean.
- Resolution: the generated sidecar test now requires the actual source visibility row and the installed declaration paths for the exact provider `Request` type, then excludes those paths from the fallback gate. The reviewer confirmed the same-spelled requester type is distinct. The exact sidecar test passed.

### AUD-0075-F03: Reject one missing payload field in HIR

- State: `closed`
- Evidence: zero supplied fields did not rule out the former allowance for one trailing field.
- Resolution: the HIR test injects the valid leading `id` only and asserts the specific error for one supplied field versus two declared. The independent reviewer confirmed reintroducing that allowance would pass the per-field checks. The exact HIR and separate source call-shape tests passed.

## Checked and clean

All 97 baseline dispositions reconcile. The uncalled import observes canonical identity and rejects source name exposure independently of the sidecar. Reached/dormant generated targets, ABI, shared-first conflict, normal name and generic paths have distinct observers. The scoped run executed 52 target expectations in 43 cases and 156 filtered Rust tests. No general fixture-body or full-suite audit.
