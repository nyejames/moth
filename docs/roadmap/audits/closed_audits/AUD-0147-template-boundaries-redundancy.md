# AUD-0147: Template boundaries - redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.ast.required_template_calls` - structural capacity, call publication and loop capture and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `d7d3b8b9d7..aa633530c6` on `feature/wiring-official-handoff`. Gate 5: 2,538 scoped Rust tests passed, 1,101 distinct CLI controls (488 successes, 613 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## What was inspected

Changed Rust paths under `src/compiler_frontend/ast/`: `templates/tir/capacity_proof.rs`, `templates/tir/mod.rs`, `numeric_construction.rs`, `templates/create_template_node.rs`, `statements/numeric_body_completion.rs`, `const_values/binding.rs`, `const_values/const_execution/rewrite.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/template_body_parser.rs`, `templates/template_control_flow/mod.rs`, `templates/template_control_flow/validation.rs`, `templates/tir/expression_overlays.rs`, `templates/tir/fold/control_flow.rs`, `templates/tir/preparation.rs`.

Both `tests/cases/template_loop_head_source_capture/{input/@entry.moth,expect.toml}` files, plus all changed documentation/report/index hunks. Additional AST context: `expressions/{expression_rewrite,eval_expression/evaluator}.rs`, `templates/template_slots/runtime_plan/mod.rs`, `templates/tir/{store,slot_plan,slot_composition/helpers,handoff_materialization}.rs`.

## Authorities read

`AGENTS.md`, audit guide, Redundancy checklist and recording instructions. AGENTS, review skill, audit guide, kind/recording guides, Redundancy checklist, audit log/open findings, AUD-0140 and bug queue; style/testing/validation, compiler overview and data layout, syntax Phase 5 and exit rules, post-syntax Tasks 1–2, B11/B19–26, S10, language overview, cheatsheet, progress, canonical fixed collections, slots, template control flow, const templates, calls and loop references. Reviewed packet, ledger, gate command excerpts, paired receipts and ValidateHead58/ValidateGuard58 reports.

## Existing findings and active plans checked

[Prior AUD-0140](../closed_audits/AUD-0140-template-corrections-redundancy.md), open findings, audit log and bug queue. Phase 5.8 of the syntax plan and its exit rules. Reuse earlier coverage outside the delta. Leave general readiness with post-syntax preparation.

## Findings

None.

## Checked and clean

AUD-0140-F01 corrected. `const_values/const_execution/rewrite.rs:700–760` compares the installed context with intake after selection, proof and retirement. An unchanged, nonfolding ordinary template retains its expression ID, bypassing replacement promotion and the evaluator’s second fold. A required argument still passes through `publish_required_template`. Changed overlays and successful folds retain distinct publication duties. Saved `extraselected5.tsv` confirms skipped versus selected text/ordered and numeric twins under both schedules.

- Structural children no longer independently queue superseded intake proofs. Deferred typed expressions regain independent ownership. Exact-reference retirement and ordered numeric draining preserve unrelated obligations.
- `Retained`, `Complete` and `Unevaluated` serve distinct contracts: postpone unresolved call-dependent evidence, prove completed views, and inspect nested unevaluated operands without executing calls. Initializer selection occurs during folding, unlike ordinary overlay selection. Both reuse the capacity owner.
- Capture bounds validate hidden consumed sources before replay. Runtime contribution roots differ from structural retained sources; the existing general runtime-plan iterator also includes replay sites and cannot replace this narrower traversal.
- Presence-only preparation preserves numeric obligations without contaminating runtime classification. Loop entry cannot be inferred from captured values or emitted output. The shared expression and header walkers replace the need for another scanner.

## Limitations

Read-only delta review with saved gate evidence. No integrated qualification, throughput claim, Phase 6 system-wide review, map or typed-helper publication. Repeated skipped proof under outer loops is a performance question, not competing ownership.
