# AUD-0073: Wiring removal performance

- State: `complete`
- Kind: `Performance`
- Area: `feature.wiring_retirement_cutover` - Ordinary call and choice argument work, retained generic evidence and reachable Wasm frontend costs.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Phase 1 candidate over `7bb33810514b1955115ecf17962012e3d71c72a2`; the earlier reviewed controls remain in [pre-removal evidence](../../evidence/wiring-removal-baseline.md).

## What was inspected

Ordinary call-argument routing and name lookup, callable signature projection, retained numeric and generic choice completion and the removal of the Wasm-only route scan. Used the [Performance checklist](../../audit-kinds/performance.md), [compiler stage handoffs](../../../compiler-design-overview.md), the [removal checkpoint](../../evidence/wiring-removal-baseline.md#phase-1-removal-checkpoint) and the matching [Phase 0 probe](./AUD-0066-wiring-baseline-performance.md).

## Checked and clean

The common path no longer scans parameter-contract tags, projects future input types or validates them after substitution. The independent verification of [AUD-0074](./AUD-0074-wiring-removal-redundancy.md) confirmed that the slot router no longer carries numeric policy and generic choice resumption no longer retains a second payload list.

Both Phase 1 rounds used the documented locked, instrumented dev probe with `RAYON_NUM_THREADS=4`, one warm-up and five fresh-process measurements per unchanged input. The reviewer independently recalculated the raw medians and allocator peaks for both rounds.

| Input | Phase 0 median ms | First Phase 1 median ms | Final median ms (range) | Phase 0 → final peak live-byte delta |
|---|---:|---:|---:|---:|
| `ordinary_calls_release_runtime_success` | 26.277 | 26.562 | 23.716 (23.565–24.798) | 640862 → 640750 |
| `choice_payload_constructor_named_success` | 25.883 | 26.432 | 23.359 (23.126–25.016) | 655129 → 654849 |
| `html_wasm_reachable_generic_runtime_value_unsupported` | 24.240 | 24.825 | 22.416 (22.280–22.565) | 652442 → 652386 |

No sampled regression or attributable speedup. Final peaks and allocation counts match the first Phase 1 measurements. The final wall-time batch also moved on the generic-struct comparator and bootstrap. The probe does not measure target validation, emission, generated callable performance or process RSS.
