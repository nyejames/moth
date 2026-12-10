# AUD-0070: Wiring baseline comments

- State: `complete`
- Kind: `Comments`
- Area: `feature.wiring_retirement_baseline` - non-local invariants identified for removal versus retention at the parser, HIR, target and host boundaries.
- Coverage: `partial`
- Reviewed: 2026-12
- Baseline: `8733287c0cdcce49cdb9fbe12489db56bcac1426`; 102/102 Wiring target expectations on the live pre-removal compiler.

## What was inspected

Comments and their callers for contextual name/type recognition, choice and call lowering, HIR validation, Wasm target and lowering guards, and host requirements and SDK registration. Generated callable selection was traced in the HTML builder.

## Authorities and current work

[Comments checklist](../../audit-kinds/comments.md), [compiler architecture](../../../compiler-design-overview.md), [removal plan](../../plans/remove-wiring.md) and [baseline](../../evidence/wiring-removal-baseline.md).

## Findings

### AUD-0070-F01: Separate contract-only rationales from surviving invariants

- State: `closed`
- Evidence: ordinary signature/generic comma handling and declaration dispatch use `token_can_start_type_specification`, whose WHY describes only the retired diagnostics. The host tests alone did not document the distinct build-export and infrastructure-import failure lanes. Existing source/generic-type examples were also not generated-body target checks.
- Owner and correction: keep the shared predicate and change only its misleading contract-only explanation when deleting the old branches. Map the builder ABI split explicitly. Preserve old span, origin and capture comments only where their ordinary invariant survives. See [AUD-0065](./AUD-0065-wiring-baseline-diagnostics.md) for generated source attribution.

## Checked and clean

Authored evaluation order differs from definition-order fields; source-order HIR traversal and attribution are still needed after the old Route-only scans and validation comments disappear.

An independent reviewer traced both surviving type-start predicate uses and the host ABI failure split, and confirmed that the corrected map preserves the shared target walk and ordinary call/choice invariants.

## Limitations

Scoped to preservation of these invariants in the baseline. No broad comment audit or implementation changes.
