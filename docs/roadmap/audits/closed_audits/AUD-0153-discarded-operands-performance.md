# AUD-0153: Discarded operands - performance

- State: `complete`
- Kind: `Performance`
- Area: `frontend.ast.required_template_calls` - discarded validation, static non-entry proof and expression depth and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `a1b06e7d99..57dda1eb78` on `feature/wiring-official-handoff`. 865 focused Rust tests, 12 HTML/HTML-Wasm outcomes across eight primaries, 278 CLI checks (108 accepted, 170 expected refusals including two malformed positional-arity controls), `just fmt-check`, `just clippy`, `target/debug/moth check docs --terse` and `target/debug/moth build docs --release` (95 files). All passed serially. No integrated qualification.

## What was inspected

Changed owners under `src/compiler_frontend/ast/`: `templates/template_control_flow/validation.rs`, `templates/tir/preparation.rs`, `templates/template_folding.rs`, `templates/tir/capacity_proof.rs`, `templates/tir/store.rs`, `templates/tir/expression_overlays.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/tir/expression_constness.rs`. All 18 changed paths through the diff. Adjacent AST owners: `templates/{create_template_node,template_slots/runtime_plan/sources,tir/{view,fold/{control_flow,reducer}}}.rs`, `expressions/expression_store.rs`, `const_values/{binding,const_execution/execute}.rs`, `module_ast/emission/emitter.rs`. Reviewed predecessor audit reports and `review59/{commands.log,rust3.log,pairs3.tsv,depth3.tsv,headers3.tsv,scale/*.tsv,verification-*.md}`.

## Authorities read

`AGENTS.md`, audit guide, kind index, Performance checklist, recording rules. AGENTS, audit and Performance routes, syntax plan Phase 5/exit, compiler storage and Stage 4, B11/B19–26, S10, routed language references, style/testing/validation, progress, audit log, open findings and bug queue.

## Existing findings and active plans checked

[Prior AUD-0146](../closed_audits/AUD-0146-template-boundaries-performance.md), open findings, audit log and bug queue. Phase 5.9 and the exit controls in the syntax migration plan. Retain existing coverage outside the affected delta.

## Findings

None.

## Checked and clean

- **F01 — Repeated inactive proof:** All four non-entry dispatches reach the initializer-local set after selection. Its key includes exact root, phase, overlay context, body and optional aggregate head. Repeated identical skips perform membership checks without reconstructing the proof or visiting its subtree. Storage grows with distinct skipped keys, not iteration count, and ends with the initializer context. Failure aborts the fold. Selected bindings, emissions, calls and iteration charging remain independent.
- **F02 — Expression depth:** Discovery and classification use heap worklists with authored sibling order and early error propagation. Ordinary discarded headers bypass constant-path collection; independent intake and required classification use iterative traversal. Constant-path collection reverses sibling visitation, but only membership is consumed. Structural numeric intake and independent receiver proofs remain necessary.

Five warm debug CLI trials per case, one job and all thread limits one, compared inactive bodies with 48 fixed applications at 1, 4, 16 and 160 outer iterations. The isolated index change separated the 160-iteration runs from baseline for false, absent and empty-loop controls. Tiny controls overlapped. A subsequent header-change batch was noisy even on the tiny control. No allocation or overall compiler speed claim.

## Limitations

Affected handoffs only. Read-only inspection and saved evidence. No integrated qualification or Phase 6 system-wide review. No visited-node, native stack or allocation measurements.
