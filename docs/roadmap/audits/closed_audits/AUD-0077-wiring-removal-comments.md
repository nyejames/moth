# AUD-0077: Wiring removal comments

- State: `complete`
- Kind: `Comments`
- Area: `feature.wiring_retirement_cutover` - Surviving invariants in call routing, type visibility, reachability and ABI comments.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Phase 1 candidate over `7bb33810514b1955115ecf17962012e3d71c72a2`; the earlier reviewed controls remain in [pre-removal evidence](../../evidence/wiring-removal-baseline.md).

## What was inspected

Local intent in changed declaration and generic argument parsing, import type projection, HIR choice layout, reachable target validation and host ABI. Used the [Comments checklist](../../audit-kinds/comments.md), [style guide](../../../developer-docs/style-guide/style-guide.mtf), the [removal checkpoint](../../evidence/wiring-removal-baseline.md#phase-1-removal-checkpoint) and [AUD-0070](./AUD-0070-wiring-baseline-comments.md).

## Findings

### AUD-0077-F01: Name both owners of the type-start predicate

- State: `closed`
- Evidence and resolution: the replacement comment omitted declaration dispatch, which treats `~` and `#` as binding markers before types. The revised comment distinguishes those markers and both consumers. An independent reviewer traced the grammar and statement dispatch calls.

### AUD-0077-F02: Explain the signature-only nominal walk

- State: `closed`
- Evidence and resolution: removing the Route explanation left no reason for projecting ordinary nominal parameters of uncalled imports. The collector now explains why it must intern these identities without adding source visibility. Verified against nominal-first import projection and the independent `accept` witness.

### AUD-0077-F03: Explain dense choice identity

- State: `closed`
- Evidence and resolution: after deleting `HirChoice.id`, “stable” hid the index invariant. The row now documents that `ChoiceId` is its position and `frontend_type_id` belongs to the paired environment. Verified against HIR producers, validation and JS consumers.

## Checked and clean

Ordinary argument-order, call-access and numeric completion comments still describe surviving ownership. Generated diagnostic attribution and the ordinary host failure-lane split remain documented. No broader comment cleanup.
