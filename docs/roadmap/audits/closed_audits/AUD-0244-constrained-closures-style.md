# AUD-0244: Constrained closures — Style

- State: `closed`
- Kind: `Style`
- Area: `contract.constrained_closures` - call-bounded callback parameters and closure literals across parsing, numeric completion, generic and imported calls, traits, HIR formation and contracts, constraint and borrow analysis, public summaries, JavaScript and HTML-Wasm lowering, with their fixtures and references.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `56a493d28` against `6ba6bbbca`. The library tests passed 9,020 outcomes and the project suite 4,640.

## What was inspected

AUD-0244 · Style · `contract.constrained_closures` · `6ba6bbbca..56a493d28`. Reviewed the non-test Rust in the frontend, backends, build system and HTML project.

## Authorities read

Root rules, audit guide, the Style checklist, style guide, [closure reference](../../../docs/closures/closures.mtf), compiler design overview and the constrained closures plan.

## Existing findings and active plans checked

Checked the earlier phase reviews on this branch, open findings and the bug queue. Retained callback storage was excluded, because the memory safety foundations own it.

## Findings

### AUD-0244-F01: `callbacks.rs` owns two jobs

- State: `closed`
- Kind: `Style`

- **Priority:** P2.
- **Evidence:** opaque contracts and closure formation shared one file, with the types for the second between them.

### AUD-0244-F02: Errors become defaults

- State: `closed`
- Kind: `Style`

- **Priority:** P3.
- **Evidence:** `lends(...).unwrap_or(true)` and an unpaired `resume_function` hid broken invariants.

### AUD-0244-F03: Names mislead or shadow

- State: `closed`
- Kind: `Style`

- **Priority:** P3.
- **Evidence:** `closure_effects`, `scan_statement_for_traps`, `local`, `names`, `summary`, `kept` and `conflicts_with_operand` each had two meanings or hid one.

### AUD-0244-F04: Small avoidable work and layout

- State: `closed`
- Kind: `Style`

- **Priority:** P3.
- **Evidence:** a double lookup, two temporary vectors, an unneeded lint exemption and long inline paths.

## Checked and clean

Trait and interface projection became simpler, and diagnostics follow the existing pattern.

## Limitations

Static inspection. One reviewer covered this kind together with Comments, so it was a combined review with separate findings. The suggested split of `receiver_loans` was declined, because both cases share one loop and almost every step.

## Resolution and verification

Corrected at `dec929355`. Closure formation has its own module, invariant failures are reported and the misleading names are gone.

Independent reviews checked the corrections at `dec929355`. They found no unresolved item of this kind. The Slice review, the reviews of its fixes and the remaining Correctness coverage led to further corrections at `61fcaa9d3`, `ed490426e`, `bd7877a06` and `9544f297d`. The final tree passed `just validate-full`.
