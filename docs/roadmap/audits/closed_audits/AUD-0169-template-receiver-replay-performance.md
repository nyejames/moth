# AUD-0169: Template receiver and replay performance

- State: `complete`
- Kind: `Performance`
- Area: `frontend.ast.template_receiver_replay` - Phase 6 changes from bracket and decorator intake through pending and applied receivers, immediate insert routing, slot layout and projection, formatting, TIR preparation, overlay normalisation and owned runtime handoff. Includes changed scheduling, capacity, diagnostics, tests and immediate HIR consumers. Excludes portable publication, folded maps, borrow convergence and independent splice aliasing.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `267827cb9a..a20017b1e8`. `just validate` passed on the audited tree with both accepted fixes (10,361 Rust tests and 4,351 project outcomes), as did formatting, Clippy, all 553 template outcomes, the documentation check and build and `just test-honesty-audit`. Serial debug checks, not release qualification.

## What was inspected

The cumulative packet `267827cb9a..a20017b1e8` in full: parser, TIR, checks, examples and specification changes. Current owners were read at each changed site, including `create_template_node.rs`, `template_body_parser.rs`, `template_head_parser/{child_decorators,head_expressions,head_parser}.rs`, `tir/{construction_context,handoff_materialization,slot_layout,store,wrapper_sets}.rs`, `tir/slot_composition/` and `template_slots/runtime_plan/sites.rs`. Unchanged coverage from the previous report was reused.

## Authorities read

Audit guide, the kind checklist and audit README. Syntax plan Phase 6 including 6.5. Compiler overview opening text, invariants and Stage 4 templates and TIR. Child wrappers, template slots and B11 in the unified bracket design. Style guide, cheatsheet, testing and validation routes.

## Existing findings and active plans checked

Phase 6 of the syntax plan, the bug queue, open findings and the coverage log. [AUD-0162](./AUD-0162-template-receiver-replay-performance.md) supplies unchanged coverage from `e58c867264` to `267827cb9a`. This review covers the later corrections and the approved rule that a loose fill inside a selected child does not receive the parent's decorator a second time.

## Findings

None.

## Checked and clean

The runtime plan builder now owns resolved wrapper sets for every site, and a new test proves one resolved set across two sites with distinct render roots and attachments. Deleted stored-member filtering, provisional wrapper maps, routed child roles and the text-only settlement flag remove allocations and scans. Replay operands reuse one draft vector. Capture staging runs only for open occurrences, required calls and loop entry. Matched debug controls agree on every counter and peak delta across the six shared cases. Times fell 1.2 to 4.6 ms on corrected controls and peak memory rose by 96 bytes on five.

## Limitations

Read-only review. Supplied validation was reused, not rerun by the auditor. Changed fixtures run on HTML only and HTML-Wasm prefix coverage is limited to the stored insert case. No release qualification.
