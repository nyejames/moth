# AUD-0241: Constrained closures — Performance

- State: `closed`
- Kind: `Performance`
- Area: `contract.constrained_closures` - call-bounded callback parameters and closure literals across parsing, numeric completion, generic and imported calls, traits, HIR formation and contracts, constraint and borrow analysis, public summaries, JavaScript and HTML-Wasm lowering, with their fixtures and references.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `56a493d28` against `6ba6bbbca`. The library tests passed 9,020 outcomes and the project suite 4,640.

## What was inspected

AUD-0241 · Performance · `contract.constrained_closures` · `6ba6bbbca..56a493d28`. Reviewed the changed AST, HIR, borrow, summary and backend paths for work in programs without closures.

## Authorities read

Root rules, audit guide, the Performance checklist, style guide, [closure reference](../../../docs/closures/closures.mtf), compiler design overview and the constrained closures plan.

## Existing findings and active plans checked

Checked the earlier phase reviews on this branch, open findings and the bug queue. Retained callback storage was excluded, because the memory safety foundations own it.

## Findings

### AUD-0241-F01: Every exit scans for returned captures

- State: `closed`
- Kind: `Performance`

- **Priority:** P3.
- **Evidence:** `transfer/access/terminator.rs` walked caller-visible loans at each return whenever a lookup loan existed, although only a closure can create a returned loan.

### AUD-0241-F02: Each exported entry edge scans all entries

- State: `closed`
- Kind: `Performance`

- **Priority:** P3.
- **Evidence:** `return_alias/export.rs` compared representatives even when no entries share an allocation.

### AUD-0241-F03: Naming shared parts rescans every loan

- State: `closed`
- Kind: `Performance`

- **Priority:** P3.
- **Evidence:** `name_shared_parts` tested each untouched part against every loan on every pass.

### AUD-0241-F04: Guard merging clones requirements that cannot merge

- State: `closed`
- Kind: `Performance`

- **Priority:** P3.
- **Evidence:** `merge_permission_guards` cloned the whole set, including requirements without a guard.

### AUD-0241-F05: Closure retention recomputes type sets

- State: `closed`
- Kind: `Performance`

- **Priority:** P3.
- **Evidence:** `check_closure_retention` rebuilt the reachable types for each pair of parameters.

## Checked and clean

Capture hooks, numeric publication, callback contract sharing, nominal sharing work and Wasm table emission are gated or linear.

## Limitations

Static inspection. One reviewer covered this kind together with Redundancy, so it was a combined review with separate findings. The findings were structural and were not timed individually.

## Resolution and verification

Corrected at `dec929355`. An allocation table flag records whether a closure lends captures. The export, merge and retention paths compute their sets once and skip inputs that cannot matter.

Independent reviews checked the corrections at `dec929355`. They found no unresolved item of this kind. The Slice review, the reviews of its fixes and the remaining Correctness coverage led to further corrections at `61fcaa9d3`, `ed490426e`, `bd7877a06` and `9544f297d`. The final tree passed `just validate-full`.
