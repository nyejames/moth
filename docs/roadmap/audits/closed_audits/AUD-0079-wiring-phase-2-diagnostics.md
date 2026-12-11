# AUD-0079: Wiring Phase 2 diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `feature.wiring_retirement_cutover` - Former spellings, exact const parameter reason and generated-target attribution.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `b34c4107072f6d1eb2cd1fec83d2df57bef05122` on `feature/wiring-official-handoff`. The no-pruning handoff gate passed. The [Phase 2 checkpoint](../../evidence/wiring-removal-baseline.md#phase-2-official-worktree-verification) records the post-correction gate separately.

## What was inspected

Traced the former-name controls from declaration syntax and type lookup to the typed draft and renderer. Reviewed the real duplicate declaration and previous site, missing choice field at the authored constructor, mutable const parameter at `input/@entry.moth:1:15` and the reached generated Wasm diagnostic at `input/helper/@mod.moth:3:5`.

## Authorities and earlier evidence

[Diagnostics checklist](../../audit-kinds/diagnostics.md), [data-layout design](../../../compiler-data-layout-design.md) and [Phase 1 diagnostics](./AUD-0072-wiring-removal-diagnostics.md).

## Checked and clean

The former `Wire` name uses ordinary type lookup and the former `Route` head fails in ordinary generic argument syntax. The const rejection retains `MOTH-RULE-0043`, `invalid_declaration.const_function_unsupported_parameter` and the authored parameter site. The generated Decimal case retains `unsupported_backend_feature.number_values` and the provider source owner, not the caller. No retired code or reason is emitted. The [focused replay](../../evidence/wiring-removal-baseline.md#phase-2-official-worktree-verification) exercised the selected rejections and dormant counterpart.

## Limitations

Did not replay every renderer or exercise physical native ABI lowering.
