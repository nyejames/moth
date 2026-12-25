# AUD-0242: Constrained closures — Redundancy

- State: `closed`
- Kind: `Redundancy`
- Area: `contract.constrained_closures` - call-bounded callback parameters and closure literals across parsing, numeric completion, generic and imported calls, traits, HIR formation and contracts, constraint and borrow analysis, public summaries, JavaScript and HTML-Wasm lowering, with their fixtures and references.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `56a493d28` against `6ba6bbbca`. The library tests passed 9,020 outcomes and the project suite 4,640.

## What was inspected

AUD-0242 · Redundancy · `contract.constrained_closures` · `6ba6bbbca..56a493d28`. Reviewed the changed owners for copied facts, repeated checks and displaced paths.

## Authorities read

Root rules, audit guide, the Redundancy checklist, style guide, [closure reference](../../../docs/closures/closures.mtf), compiler design overview and the constrained closures plan.

## Existing findings and active plans checked

Checked the earlier phase reviews on this branch, open findings and the bug queue. Retained callback storage was excluded, because the memory safety foundations own it.

## Findings

### AUD-0242-F01: Trait root facts copy the resolved requirement

- State: `closed`
- Kind: `Redundancy`

- **Priority:** P3.
- **Evidence:** `resolved_public_trait_roots.rs` restated every field of `ResolvedTraitRequirement`.

### AUD-0242-F02: Retained callback parameters are refused twice

- State: `closed`
- Kind: `Redundancy`

- **Priority:** P3.
- **Evidence:** the signature builder repeated a check that `unsupported_callback_parameters` had already reported.

### AUD-0242-F03: Three callback type tests repeat `HirTypeClass::Function`

- State: `closed`
- Kind: `Redundancy`

- **Priority:** P3.
- **Evidence:** `callbacks.rs` and `engine.rs` matched the type definition by hand beside the shared classifier.

## Checked and clean

No leftover capability path or unused production function. The similar signature rebuilders differ in input, `This` handling, defaults and constraint sites.

## Limitations

Static inspection. One reviewer covered this kind together with Performance, so it was a combined review with separate findings.

## Resolution and verification

Corrected at `dec929355`. Trait roots store the resolved requirement, retained parameters have one owner and the callback tests use the shared classifier.

Independent reviews checked the corrections at `dec929355`. They found no unresolved item of this kind. The Slice review, the reviews of its fixes and the remaining Correctness coverage led to further corrections at `61fcaa9d3`, `ed490426e`, `bd7877a06` and `9544f297d`. The final tree passed `just validate-full`.
