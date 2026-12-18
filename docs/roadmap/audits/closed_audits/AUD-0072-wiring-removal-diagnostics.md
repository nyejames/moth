# AUD-0072: Wiring removal diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `feature.wiring_retirement_cutover` - Authored source diagnostics and retired reason/schema surfaces, including public privacy, ABI and generated Wasm attribution.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Phase 1 candidate over `7bb33810514b1955115ecf17962012e3d71c72a2`; the earlier reviewed controls remain in [pre-removal evidence](../../evidence/wiring-removal-baseline.md).

## What was inspected

The declaration and type parser, ordinary call-shape and borrow rejection, public export privacy, generated Wasm source attribution, host ABI refusal and the retired `compiler_messages` schema, reason keys and renderers.

Authorities: [diagnostic data layout](../../../compiler-data-layout-design.md), [Diagnostics checklist](../../audit-kinds/diagnostics.md) and the [removal checkpoint](../../evidence/wiring-removal-baseline.md#phase-1-removal-checkpoint). Compared the Phase 0 report [AUD-0065](./AUD-0065-wiring-baseline-diagnostics.md).

## Checked and clean

Retired `MOTH-SYNTAX-0038`, `MOTH-TYPE-0006` and their compact facts and renderers. The old call-shape words 7–12, trait-conformance word 14, backend-feature word 1 and reserved-owner word 5 are not reused. Ordinary reason encodings, including missing argument, mutable marker, generic target, Dec and linked call diagnostics, survived.

The former heads reach ordinary unknown-type and inner-arrow diagnostics. A genuine duplicate labels the first declaration. Missing choice fields remain a call-shape failure, a correctly marked overlapping shared argument remains a borrow failure and a private signature type reports at the export. Reached generated Dec reports `unsupported_backend_feature.number_values` at `input/helper/@mod.moth:3:5`, not `linked_function_targets` at the caller. Legal Moth `Point` parameters and results still give a slot-specific build error only upon host ABI selection.

Confirmed by the scoped CLI cases, marker and host tests and the diagnostic codec suite. No findings. Did not replay every renderer or execute a physical native ABI.
