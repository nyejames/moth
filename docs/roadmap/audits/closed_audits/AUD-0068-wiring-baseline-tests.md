# AUD-0068: Wiring baseline tests

- State: `complete`
- Kind: `Tests`
- Area: `feature.wiring_retirement_baseline` - all 97 live Wiring cases, typed target inventory and neighbouring fixture assertions.
- Coverage: `partial`
- Reviewed: 2026-12
- Baseline: `8733287c0cdcce49cdb9fbe12489db56bcac1426`; 102/102 Wiring target expectations on the live pre-removal compiler.

## What was inspected

Reconciled all 97 grouped fixture IDs with manifest, directories, saved `tests --list` and typed audit; confirmed all 102 target modes. Inspected representative bodies from every group and exact assertions for the signature-only, missing-field, generated and dormant target, optional and same-call alias controls.

## Authorities and current work

[Tests checklist](../../audit-kinds/tests.md), [testing guide](../../../developer-docs/style-guide/testing.mtf), [removal plan](../../plans/remove-wiring.md) and [baseline](../../evidence/wiring-removal-baseline.md).

## Findings

### AUD-0068-F01: Distinguish the positive signature-only projection

- State: `closed`
- Evidence: private-export negatives catch exposure, not loss of an unused legal signature dependency. An exact render from a helper that never uses the private trait does not prove the sidecar contains the ordinary signature type.
- Owner and correction: preserve the four cases separately. Import only uncalled `accept` and assert its provider-owned canonical nominal parameter without selecting or constructing that type. Independently assert that the generated consumer installs the provider-private `HANDLER.handle` signature with its ordinary `Request` parameter identity. Four ordinary-parameter scratch inputs passed but do not replace those direct assertions.

### AUD-0068-F02: Keep stage and attribution for ordinary negatives

- State: `closed`
- Evidence: the missing-field code and reason did not pin the location. Ordinary generic *types* do not exercise selected generated callable bodies.
- Owner and correction: use the verified ordinary constructor-site assertion and reached/dormant imported generated controls in [AUD-0065](./AUD-0065-wiring-baseline-diagnostics.md). No duplicate tracked fixture in this phase.

### AUD-0068-F03: Distinguish optional conversion and conflicting access

- State: `closed`
- Evidence: implicit `some` is intentionally legal in the optional access-order fixture. It is unrelated to Wire's identity restriction. Immutable child access also differs from `MOTH-BORROW-0003` for a live same-slot argument conflict.
- Owner and correction: retire Wire's wrapping and mutable-parameter bans. Keep the ordinary mutable marker and parameter reassignment cases. Retain the same whole-place **shared-first** argument order in Phase 1, as the mutable-first scalar case does not catch losing that earlier hold. The ordinary `mixed(source, ~source)` scratch control passed with one `MOTH-BORROW-0003` at `input/@entry.moth:7`.

## Checked and clean

The candidate now assigns 21 carry, 22 move and 54 retire dispositions. The grouping changes no fixture expectations or target accounting.

Independent verification reconciled the final 97 IDs. The second review required both canonical signature assertions and the shared-first whole-place case; the Slice verifier confirmed the assertions are explicit Phase 1 acceptance and reran the scratch shared-first case (1/1). The independent diagnostic replay passed 7/7.

## Limitations

All fixture IDs/modes were compared; fixture bodies beyond the representative assertions were not exhaustively reviewed. Phase 1 must still add or strengthen the named ordinary controls.
