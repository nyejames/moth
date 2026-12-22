# AUD-0076: Wiring removal style

- State: `complete`
- Kind: `Style`
- Area: `feature.wiring_retirement_cutover` - Simplified signature, call, type-projection and lowering data flow across the cut.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Phase 1 candidate over `7bb33810514b1955115ecf17962012e3d71c72a2`; the earlier reviewed controls remain in [pre-removal evidence](../../evidence/wiring-removal-baseline.md).

## What was inspected

Changed Rust call, signature, type-projection and generated paths against the [Style checklist](../../audit-kinds/style.md), [style guide](../../../developer-docs/style-guide/style-guide.mtf), the [removal checkpoint](../../evidence/wiring-removal-baseline.md#phase-1-removal-checkpoint) and [AUD-0069](./AUD-0069-wiring-baseline-style.md).

## Findings

### AUD-0076-F01: Pass only syntax to the slot router

- State: `closed`
- Evidence: the router took the whole receiving context but never used its numeric policy. The ready-only argument API let every caller select the same required policy again.
- Resolution: narrowed both boundaries to argument syntax. The independent verification traced the different ordinary, host, builtin and anonymous-record modes and the private shared-parser retention decision. Linked to [AUD-0074-F02](./AUD-0074-wiring-removal-redundancy.md#aud-0074-f02-keep-retention-private-to-the-shared-parser).

## Checked and clean

Access, defaults and ordinary return/failure facts still travel through their existing signature projections. No separate callback representation or forwarding API was added. Scoped formatting, Clippy and call-argument tests passed. No unrelated Rust style review.
