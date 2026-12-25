# AUD-0243: Constrained closures — Tests

- State: `closed`
- Kind: `Tests`
- Area: `contract.constrained_closures` - call-bounded callback parameters and closure literals across parsing, numeric completion, generic and imported calls, traits, HIR formation and contracts, constraint and borrow analysis, public summaries, JavaScript and HTML-Wasm lowering, with their fixtures and references.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `56a493d28` against `6ba6bbbca`. The library tests passed 9,020 outcomes and the project suite 4,640.

## What was inspected

AUD-0243 · Tests · `contract.constrained_closures` · `6ba6bbbca..56a493d28`. Reviewed every new or changed fixture, the manifest, the Rust closure tests and the acceptance table.

## Authorities read

Root rules, audit guide, the Tests checklist, style guide, [closure reference](../../../docs/closures/closures.mtf), compiler design overview and the constrained closures plan.

## Existing findings and active plans checked

Checked the earlier phase reviews on this branch, open findings and the bug queue. Retained callback storage was excluded, because the memory safety foundations own it.

## Findings

### AUD-0243-F01: No case covers a closure that may wait

- State: `closed`
- Kind: `Tests`

- **Priority:** P2.
- **Evidence:** removing the implied `NOT_SUSPEND` from closures would have left the suite green.

### AUD-0243-F02: Fast arithmetic and callback guarantees have no semantic case

- State: `closed`
- Kind: `Tests`

- **Priority:** P2.
- **Evidence:** no closure fixture used `$fast_math` or `NOT_USE_FAST_MATH`, and none rejected a guaranteed function that calls a weaker callback.

### AUD-0243-F03: A concrete callback forwarded to a generic receiver is untested

- State: `closed`
- Kind: `Tests`

- **Priority:** P2.
- **Evidence:** no fixture used a forwarded callback as inference evidence or returned a generic choice.

### AUD-0243-F04: Exported failure and custom errors have no rejection

- State: `closed`
- Kind: `Tests`

- **Priority:** P2.
- **Evidence:** callbacks take their own branch in the exported failure check.

### AUD-0243-F05: Broad codes omit their reason

- State: `closed`
- Kind: `Tests`

- **Priority:** P2.
- **Evidence:** 22 assertions could have passed for a different cause at the same place.

### AUD-0243-F06: Smaller acceptance rows are missing

- State: `closed`
- Kind: `Tests`

- **Priority:** P3.
- **Evidence:** several results with an error, extra return values, Never bodies, `continue`, `then`, `?` and `catch` had no closure case.

### AUD-0243-F07: No case asserts a related label

- State: `closed`
- Kind: `Tests`

- **Priority:** P3.
- **Evidence:** the declaration and imposed guarantee labels could disappear unnoticed.

### AUD-0243-F08: Manifest tags and names are inconsistent

- State: `closed`
- Kind: `Tests`

- **Priority:** P3.
- **Evidence:** 19 cases had wrong or missing tags and seven had an unscoped or stale contract name.

## Checked and clean

Runtime cases use exact output, rejections pin lines and columns, and no duplicate was worth removing.

## Limitations

Static inspection. One reviewer covered this kind together with Documentation, so it was a combined review with separate findings.

## Resolution and verification

Corrected at `dec929355`. New cases cover waiting, fast arithmetic, missing guarantees, exported failures, generic receivers, Never bodies and control flow. The named rejections assert their reason.

Independent reviews checked the corrections at `dec929355`. They found no unresolved item of this kind. The Slice review, the reviews of its fixes and the remaining Correctness coverage led to further corrections at `61fcaa9d3`, `ed490426e`, `bd7877a06` and `9544f297d`. The final tree passed `just validate-full`.
