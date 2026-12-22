# AUD-0149: Template boundaries - style

- State: `complete`
- Kind: `Style`
- Area: `frontend.ast.required_template_calls` - structural capacity, call publication and loop capture and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `d7d3b8b9d7..aa633530c6` on `feature/wiring-official-handoff`. Gate 5: 2,538 scoped Rust tests passed, 1,101 distinct CLI controls (488 successes, 613 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## What was inspected

Changed Rust paths under `src/compiler_frontend/ast/`: `templates/tir/capacity_proof.rs`, `templates/tir/mod.rs`, `numeric_construction.rs`, `templates/create_template_node.rs`, `statements/numeric_body_completion.rs`, `const_values/binding.rs`, `const_values/const_execution/rewrite.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/template_body_parser.rs`, `templates/template_control_flow/mod.rs`, `templates/template_control_flow/validation.rs`, `templates/tir/expression_overlays.rs`, `templates/tir/fold/control_flow.rs`, `templates/tir/preparation.rs`.

Both `tests/cases/template_loop_head_source_capture/{input/@entry.moth,expect.toml}` files and all 11 changed documentation paths inspected through the patch and relevant owning sections. Additional AST context: `mod.rs`, `fixed_capacity.rs`, `expressions/eval_expression/evaluator.rs`, `templates/mod.rs`, `templates/tir/construction_context.rs`.

## Authorities read

`AGENTS.md`, audit guide, Style checklist and recording instructions. `AGENTS.md`, code-review skill, audit guide, kind index/Style checklist, report instructions, audit log, open findings, bug queue, roadmap, AUD-0135 and AUD-0142, linked AUD-0140/0144 dispositions, syntax Phase 5/exit and post-syntax Tasks 1–2; style, testing, validation, compiler and data-layout authorities, B11/B19–26, S10, progress, cheatsheet, language overview, canonical slot/control-flow, fixed collection, constant, call and loop references. Reviewed `audit-packet.md`, `ledger.md`, `verification-{Root58,Replay58}.md` and relevant retained numeric receipt entries.

## Existing findings and active plans checked

[Prior AUD-0142](../closed_audits/AUD-0142-template-corrections-style.md), open findings, audit log and bug queue. Phase 5.8 of the syntax plan and its exit rules. Reuse earlier coverage outside the delta. Leave general readiness with post-syntax preparation.

## Findings

None.

## Checked and clean

**AUD-0142-F01 verified.** `const_values/const_execution/rewrite.rs:1182–1190,1472–1489` separates root ownership from `has_rewritten_runtime_operand`. The helper retains positional old/new ID comparison, numeric binary and comparison matching, and the Dec-power exclusion. For `n + one() + n + n`, the newly constant child permits folding, the changed dynamic prefix avoids a redundant attempt and the root remains with `complete_required_const_calls` after provenance attachment. Required-content refusal and authored error ordering remain separate.

- `CapacityProofMode` and the named proof result distinguish retained, complete and unevaluated work from root-bound availability. Structural children inherit their completed parent’s proof; independently replayed expressions retain their own obligation.
- Application-source capture, visible replay and presence-only validation have distinguishable owners. The existing expression and header visitors preserve typed failure propagation without another scanner.
- Loop entry is deliberately independent of optional captured content and emission. Combining these states would obscure zero-trip versus entered-but-non-emitting behaviour. The named structural-child flag similarly represents a different fact from independent numeric-body completion.
- Unchanged expression reuse does not bypass required argument publication. The tests retain identifiable capacity reasons, authored spans, execution counts and exact positional guard/consumer output.

## Limitations

Read-only delta review with saved gate evidence. No integrated qualification, throughput claim, Phase 6 system-wide review, map or typed-helper publication. Dec powers and comparison eligibility checked by trace.
