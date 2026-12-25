# AUD-0245: Constrained closures — Comments

- State: `closed`
- Kind: `Comments`
- Area: `contract.constrained_closures` - call-bounded callback parameters and closure literals across parsing, numeric completion, generic and imported calls, traits, HIR formation and contracts, constraint and borrow analysis, public summaries, JavaScript and HTML-Wasm lowering, with their fixtures and references.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `56a493d28` against `6ba6bbbca`. The library tests passed 9,020 outcomes and the project suite 4,640.

## What was inspected

AUD-0245 · Comments · `contract.constrained_closures` · `6ba6bbbca..56a493d28`. Reviewed added and affected comments in the same Rust files.

## Authorities read

Root rules, audit guide, the Comments checklist, style guide, [closure reference](../../../docs/closures/closures.mtf), compiler design overview and the constrained closures plan.

## Existing findings and active plans checked

Checked the earlier phase reviews on this branch, open findings and the bug queue. Retained callback storage was excluded, because the memory safety foundations own it.

## Findings

### AUD-0245-F01: File and contract comments describe only callback parameters

- State: `closed`
- Kind: `Comments`

- **Priority:** P2.
- **Evidence:** five places said that every callback contract comes from its parameter, although closure effects come from the lowered body.

### AUD-0245-F02: `without_test` describes the opposite relationship

- State: `closed`
- Kind: `Comments`

- **Priority:** P2.
- **Evidence:** the text read as a conjunction, but an entry satisfies one of the other outcomes.

### AUD-0245-F03: Several documents are stale, narrow or hard to read

- State: `closed`
- Kind: `Comments`

- **Priority:** P3.
- **Evidence:** constraint sites, trait roots, provenance, test headers and plan wording no longer matched the code.

### AUD-0245-F04: Checks hide a remote reason

- State: `closed`
- Kind: `Comments`

- **Priority:** P3.
- **Evidence:** five checks depend on a rule that another file owns.

### AUD-0245-F05: A pending closure summary is skipped

- State: `closed`
- Kind: `Comments`

- **Priority:** P3.
- **Evidence:** `check_closure_retention` ignored a state that finalisation excludes.

## Checked and clean

The calling convention, Wasm closure, replay limit and suspension comments match the code.

## Limitations

Static inspection. One reviewer covered this kind together with Style, so it was a combined review with separate findings.

## Resolution and verification

Corrected at `dec929355`. The comments state the current contracts and their reasons. A pending summary is an internal error.

Independent reviews checked the corrections at `dec929355`. They found no unresolved item of this kind. The Slice review, the reviews of its fixes and the remaining Correctness coverage led to further corrections at `61fcaa9d3`, `ed490426e`, `bd7877a06` and `9544f297d`. The final tree passed `just validate-full`.
