# AUD-0246: Constrained closures — Documentation

- State: `closed`
- Kind: `Documentation`
- Area: `contract.constrained_closures` - call-bounded callback parameters and closure literals across parsing, numeric completion, generic and imported calls, traits, HIR formation and contracts, constraint and borrow analysis, public summaries, JavaScript and HTML-Wasm lowering, with their fixtures and references.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `56a493d28` against `6ba6bbbca`. The library tests passed 9,020 outcomes and the project suite 4,640.

## What was inspected

AUD-0246 · Documentation · `contract.constrained_closures` · `6ba6bbbca..56a493d28`. Reviewed the documentation diff, closure pages, progress matrix, constraint and compiler designs, memory plan, roadmap and index.

## Authorities read

Root rules, audit guide, the Documentation checklist, style guide, [closure reference](../../../docs/closures/closures.mtf), compiler design overview and the constrained closures plan.

## Existing findings and active plans checked

Checked the earlier phase reviews on this branch, open findings and the bug queue. Retained callback storage was excluded, because the memory safety foundations own it.

## Findings

### AUD-0246-F01: The progress matrix calls callback constraints deferred

- State: `closed`
- Kind: `Documentation`

- **Priority:** P2.
- **Evidence:** closures and forwarded callbacks already verify them.

### AUD-0246-F02: The constraint design describes delivered work as pending

- State: `closed`
- Kind: `Documentation`

- **Priority:** P2.
- **Evidence:** its status, suspension and closure sections kept the old gates.

### AUD-0246-F03: Retiring the plan would lose an acceptance row

- State: `closed`
- Kind: `Documentation`

- **Priority:** P2.
- **Evidence:** the copy and absence row for callback fields existed only in the closure plan.

### AUD-0246-F04: The memory plan section splits a checklist

- State: `closed`
- Kind: `Documentation`

- **Priority:** P3.
- **Evidence:** the foundation evidence gate appeared below the callback table.

### AUD-0246-F05: The closure page overstates the escape rule

- State: `closed`
- Kind: `Documentation`

- **Priority:** P3.
- **Evidence:** a result may stay in another local.

### AUD-0246-F06: Design and owners are recorded only in the plan

- State: `closed`
- Kind: `Documentation`

- **Priority:** P3.
- **Evidence:** the overview omitted closure effect calls and `index.md` omitted the new modules.

## Checked and clean

The matrix row, trait text and package edits match the fixtures. Retained forms are accepted design.

## Limitations

Static inspection. One reviewer covered this kind together with Tests, so it was a combined review with separate findings.

## Resolution and verification

Corrected at `dec929355`. Status text matches the delivered support. The memory plan owns the remaining acceptance rows and the overview owns the contract design.

Independent reviews checked the corrections at `dec929355`. They found no unresolved item of this kind. The Slice review, the reviews of its fixes and the remaining Correctness coverage led to further corrections at `61fcaa9d3`, `ed490426e`, `bd7877a06` and `9544f297d`. The final tree passed `just validate-full`.
