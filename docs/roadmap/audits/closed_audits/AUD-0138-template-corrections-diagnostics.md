# AUD-0138: Template corrections - diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `frontend.ast.required_template_calls` - ordinary staging corrections and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `bf0e29db3f..9561ad5789` on `feature/wiring-official-handoff`. Gate 2: 2,532 scoped Rust tests passed, 559 CLI checks (254 successes, including six with naming warnings, 305 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## What was inspected

All 20 changed Rust paths under `src/compiler_frontend/ast/`: `const_values/const_execution/rewrite.rs`, `expressions/function_calls.rs`, `expressions/parse_expression_templates.rs`, `expressions/tests/function_call_tests.rs`, `field_access/parse_chain.rs`, `statements/body_dispatch.rs`, `statements/collections.rs`, `statements/loop_headers.rs`, `statements/never_call.rs`, `statements/numeric_body_completion.rs`, `statements/tests/declaration_tests.rs`, `statements/tests/loop_parsing_tests.rs`, `templates/create_template_node.rs`, `templates/tests/create_template_node/mod.rs`, `templates/tests/create_template_node/parser_tir_tests.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/tir/expression_overlays.rs`, `templates/tir/preparation.rs`, `templates/tir/public_const_rebuild.rs`, `numeric_construction.rs`.

`tests/cases/const_function_does_not_fold_runtime_templates_success/{input/@entry.moth,expect.toml}`. `ast/{const_eval/mod,const_values/const_execution/execute,expressions/eval_expression/evaluator,field_access/receiver_calls/source_methods,module_ast/scope_context,statements/declarations,templates/{template_head_parser/directive_args,tir/{capacity_proof,construction_output,expression_constness,refs}}}.rs`; `compiler_messages/{diagnostics/{reason_keys,reasons,families/{calls_data,choices_control_flow}},render/{mod,syntax,templates}}.rs`; AUD-0124, `result2.tsv`, `extra2.tsv` and representative catch, step, directive, capacity and queue witness inputs.

## Authorities read

`AGENTS.md`, audit guide, Diagnostics checklist and recording instructions. Style, testing and validation routes, compiler overview (Stage 4), data layout, B11 and B19–26, S10, progress, cheatsheet and applicable canonical templates, calls, constants and loops. Build and diagnostic ownership routes.

## Existing findings and active plans checked

[Prior AUD-0131](../closed_audits/AUD-0131-template-staging-diagnostics.md), open findings, audit log and bug queue. Syntax Phase 5 and exit criteria; post-syntax preparation stays separate. Phase 5 ordinary staging corrections and direct consumers. The coverage through `bf0e29db3f` stands outside this delta.

## Findings

None.

## Checked and clean

- **AUD-0131-F01 corrected.** Mandatory directive precedence now selects reason 30 over local reason 28. All explicit and ordinary `$slot`, `$before` and `$after` free/method witnesses identify `label` once. Guidance recommends literal or completed operands, not removing `#`. Direct local refusals, interpreted calls and completed operands retain their separate behaviour.
- **Invalid placement:** Only expression consumers initiate typed replay. All catch witnesses report MOTH-SYNTAX-0025 at the opening bracket, including three former infrastructure failures. Root `$note` and `$supplied` retain specific placement precedence.
- **Widened zero:** AST coercions and coerced constant content are unwrapped for classification without replacing the diagnostic span. Both signs of zero report MOTH-SYNTAX-0029 at 2:53/4:53; nonzero and dynamic controls succeed, retaining unrelated naming warnings.
- **Capacity:** Effective proof retires the exact intake identity after success. The membership index filters the registration-order vector rather than determining traversal order. Reversed independent witnesses select one MOTH-SYNTAX-0016: unknown at 5:33/7:33 or 12 > 1 at 5:18/7:18. Fitting/skipped children pass; selected 3 > 2 remains receiver-local. AUD-0124-F01 remains corrected.
- Required-content folding, ordinary root folding, inherited selector overrides, discarded eligibility, mandatory precedence, receiver-first and named-order failures, loop capture, runtime casts and staged duplicate-key diagnostics remain distinct. No new cascade or lane defect found.

## Limitations

Read-only delta inspection and retained validation evidence. No new execution, timing claim, global Phase 6 simplification, map or typed-helper publication or integrated qualification.
