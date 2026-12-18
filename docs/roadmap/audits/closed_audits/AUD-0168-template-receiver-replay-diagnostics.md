# AUD-0168: Template receiver and replay diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `frontend.ast.template_receiver_replay` - Phase 6 changes from bracket and decorator intake through pending and applied receivers, immediate insert routing, slot layout and projection, formatting, TIR preparation, overlay normalisation and owned runtime handoff. Includes changed scheduling, capacity, diagnostics, tests and immediate HIR consumers. Excludes portable publication, folded maps, borrow convergence and independent splice aliasing.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `267827cb9a..a20017b1e8`. `just validate` passed on the audited tree with both accepted fixes (10,361 Rust tests and 4,351 project outcomes), as did formatting, Clippy, all 553 template outcomes, the documentation check and build and `just test-honesty-audit`. Serial debug checks, not release qualification.

## What was inspected

The cumulative packet `267827cb9a..a20017b1e8` in full: parser, TIR, checks, examples and specification changes. Current owners were read at each changed site, including `create_template_node.rs`, `template_body_parser.rs`, `template_head_parser/{child_decorators,head_expressions,head_parser}.rs`, `tir/{construction_context,handoff_materialization,slot_layout,store,wrapper_sets}.rs`, `tir/slot_composition/` and `template_slots/runtime_plan/sites.rs`. Unchanged coverage from the previous report was reused.

## Authorities read

Audit guide, the kind checklist and audit README. Syntax plan Phase 6 including 6.5. Compiler overview opening text, invariants and Stage 4 templates and TIR. Child wrappers, template slots and B11 in the unified bracket design. Style guide, cheatsheet, testing and validation routes.

## Existing findings and active plans checked

Phase 6 of the syntax plan, the bug queue, open findings and the coverage log. [AUD-0161](./AUD-0161-template-receiver-replay-diagnostics.md) supplies unchanged coverage from `e58c867264` to `267827cb9a`. This review covers the later corrections and the approved rule that a loose fill inside a selected child does not receive the parent's decorator a second time.

## Findings

None.

## Checked and clean

The AUD-0161-F01 fix is the only source diagnostic change. `install_receiver` reports the caller as expected and the wrapper output as found, keeping MOTH-RULE-0052, its reason, primary range, declaration label and the earlier ordered-wrapper restriction. The inspected decorator edge keeps its real parse end, so trailing tokens are reported at their own span. Removing provisional wrappers, stored-member flags and cached routed roles leaves routed mismatches built from the same child span and receiving-slot label. New `compiler_bug!` sites are locally proven and former internal `expect` and `unreachable!` states now return infrastructure failures. No source-reachable failure moved lanes.

## Limitations

Read-only review. Supplied validation was reused, not rerun by the auditor. Changed fixtures run on HTML only and HTML-Wasm prefix coverage is limited to the stored insert case. No release qualification.
