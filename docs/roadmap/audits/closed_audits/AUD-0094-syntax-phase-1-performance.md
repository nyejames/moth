# AUD-0094: Syntax Phase 1 performance

- State: `complete`
- Kind: `Performance`
- Area: `feature.syntax_structural_boundaries`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `7e587aea79fa0bfc8bf75e1f81f02a0a24dfa2fd` plus the Phase 1 checkpoint diff on `feature/wiring-official-handoff`. [Focused validation](../../evidence/syntax-phase-1-structural-boundaries.md#focused-checks) passed; no grammar activated.

## What was inspected

`file_parser.rs` and `top_level_classifier.rs`, expression newline dispatch and the arm-body boundary scanner. Compared actual binaries, source paths, raw scans, diagnostics and emitted release artifacts against the [matched receipts](../../evidence/syntax-phase-1-structural-boundaries.md#matched-scan-and-recovery-evidence). Authority: Phase 1, performance checklist and benchmark safety.

## Findings

None.

## Checked and clean

Independent recount found arm scans/visits `193/907 → 129/744` and `769/5515 → 513/4872`. Specialized calls/visits were `4/6 → 1/3`. Individual normalized diagnostics and release HTML bytes matched. Neither reordering nor shallow-result reuse introduces allocations or token copies. The failed shared-target artifact was discarded; the accepted counter binary was built in an isolated Cargo target and independently distinguished from both uninstrumented and baseline binaries. The uninstrumented frontend probe's live/peak allocator deltas matched.

## Limitations

A visit is a loop iteration and no claim is made about whole-frontend cost or speed. The successful corpora vary two dimensions at once; no scaling law or cross-host claim.
