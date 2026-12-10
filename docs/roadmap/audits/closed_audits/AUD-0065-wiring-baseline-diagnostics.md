# AUD-0065: Wiring baseline diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `feature.wiring_retirement_baseline` - missing-constructor-field and reachable target diagnostic evidence, stable codes/reasons and failure owners.
- Coverage: `partial`
- Reviewed: 2026-12
- Baseline: `8733287c0cdcce49cdb9fbe12489db56bcac1426`; 102/102 live Wiring target expectations. This report audits preservation evidence, not the later removals.

## What was inspected

Ordinary and former Route payload-constructor negatives, authored and generated Wasm failures, dormant helpers, route-capture borrow rejection and host export refusal. Traced `choice_constructor.rs`, `call_validation.rs`, the target/diagnostic families, HTML generated-body validation, and `host_requirements.rs` and its Rust integration harness.

## Authorities and current work

[Diagnostics checklist](../../audit-kinds/diagnostics.md), [data-layout design](../../../compiler-data-layout-design.md), [removal plan](../../plans/remove-wiring.md) and [baseline](../../evidence/wiring-removal-baseline.md).

## Findings

### AUD-0065-F01: Protect generated provider source attribution

- State: `closed`
- Evidence: the original reachable Wasm replacements instantiate types or use ordinary functions, so they cannot prove linked generated-callable validation. A code-only match could also accept the later `linked_function_targets` call-site diagnostic with the same code.
- Owner and correction: preserve the HTML builder's reachable generated HIR handoff. The baseline now records the existing generated numeric case and an imported-generic scratch pair. The reached provider case pins `unsupported_backend_feature.number_values` at `input/helper/@mod.moth:3:5`. The dormant provider case validates emitted Wasm without that demand.
- Verification: an independent reviewer reran all seven diagnostic-proof target executions. The reached provider pinned the feature reason and provider location, and the dormant case validated its Wasm output.

### AUD-0065-F02: Protect the ordinary missing-field location

- State: `closed`
- Evidence: the shared `invalid_call_shape.missing_argument` reason rules out accidental parse rejection but not a report attached to the declaration or the wrong token.
- Owner and correction: keep one ordinary constructor case and plan adding its path, line and single-report assertion during Phase 1. Scratch proof: `choice_payload_constructor_missing_field_rejected`, `input/@entry.moth:3`, 1/1.
- Verification: the independent diagnostic replay confirmed one report at the constructor line. The Slice review approved the evidence handoff.

## Checked and clean

The host ABI harness requires compiled source before builder refusal. The old capture conflict reaches borrow analysis with `MOTH-BORROW-0003` at `input/@entry.moth:10`. Neither obligation can be covered by an early syntax failure.

## Limitations

Only the baseline diagnostic boundary and named comparison inputs. No diagnostic implementation or tracked fixture changes.
