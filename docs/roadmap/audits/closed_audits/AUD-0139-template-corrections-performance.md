# AUD-0139: Template corrections - performance

- State: `complete`
- Kind: `Performance`
- Area: `frontend.ast.required_template_calls` - ordinary staging corrections and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `bf0e29db3f..9561ad5789` on `feature/wiring-official-handoff`. Gate 2: 2,532 scoped Rust tests passed, 559 CLI checks (254 successes, including six with naming warnings, 305 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## What was inspected

All 20 changed Rust paths under `src/compiler_frontend/ast/`: `const_values/const_execution/rewrite.rs`, `expressions/function_calls.rs`, `expressions/parse_expression_templates.rs`, `expressions/tests/function_call_tests.rs`, `field_access/parse_chain.rs`, `statements/body_dispatch.rs`, `statements/collections.rs`, `statements/loop_headers.rs`, `statements/never_call.rs`, `statements/numeric_body_completion.rs`, `statements/tests/declaration_tests.rs`, `statements/tests/loop_parsing_tests.rs`, `templates/create_template_node.rs`, `templates/tests/create_template_node/mod.rs`, `templates/tests/create_template_node/parser_tir_tests.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/tir/expression_overlays.rs`, `templates/tir/preparation.rs`, `templates/tir/public_const_rebuild.rs`, `numeric_construction.rs`.

`tests/cases/const_function_does_not_fold_runtime_templates_success/{input/@entry.moth,expect.toml}`. `const_eval/mod.rs`, `expressions/eval_expression/evaluator.rs`, `module_ast/scope_context.rs`, `templates/tir/{refs,store,store/overlays,overlays,view,capacity_proof,expression_constness,handoff_materialization}.rs`; queue inputs `mixed_4_plain`, `mixed_48_method`, `all_4_method`, `all_48_plain`, `first_unknown_plain`, `first_wide_method`.

## Authorities read

`AGENTS.md`, audit guide, Performance checklist and recording instructions. Style, testing and validation routes, compiler overview (Stage 4), data layout, B11 and B19–26, S10, progress, cheatsheet and applicable canonical templates, calls, constants and loops.

## Existing findings and active plans checked

[Prior AUD-0132](../closed_audits/AUD-0132-template-staging-performance.md), open findings, audit log and bug queue. Syntax Phase 5 and exit criteria; post-syntax preparation stays separate. Phase 5 ordinary staging corrections and direct consumers. The coverage through `bf0e29db3f` stands outside this delta.

## Findings

None.

## Checked and clean

**Pending proofs.** Traced `create_template_node.rs:1546–1551` → `numeric_construction.rs:1901–1925` → `rewrite.rs:702–731` → `numeric_body_completion.rs:397–430`. Retirement uses the original root, phase and complete overlay context, only after successful effective-tree proof. It works even when the growable root stores no bound. Later registrations update membership; the consuming iterator moves both containers, filters in registration order and releases them on completion or failure. No per-retirement queue scan survives.

Static counts per schedule, N = 1/4/16/48:

| Probe | Previous retain comparisons | Current logical set operations |
|---|---:|---:|
| Mixed, M=N | 1/16/256/2304 | 3/12/48/144 |
| All retired | 1/10/136/1176 | 3/12/48/144 |

Current counts comprise N insertions, N removals (misses for mixed), N membership queries. Mixed drains N independent proofs; all-retired drains none. These are not equivalent-cost operations or measured timings.

**Trade-off:** One optional set field per numeric state, lazily populated with copied pending references. Mixed unrelated retirements also trigger indexing; all-retired retains the original order vector until drain. This adds temporary storage and hashing, potentially adverse for small queues, but preserves exact identity and deterministic diagnostics without indexing empty or retirement-free queues. No demonstrated regression warrants another specialization.

**Prior dispositions:** AUD-0132-F01 arithmetic witness 22→10 visits; F02 fresh four-site publication 4→1 entries, 10→4 lookup comparisons. Repeated sites share filtering; inherited overlays retain authority. Immediate `Value` preparation is reused; required and post-overlay preparation remain distinct. Nested ordinary calls remain separately tracked, unmeasured. Saved witness0/1/2 controls confirm catch placement, widened signed zero, selected capacity, overlapping directive guidance and authored first-error reversal in both schedules.

## Limitations

Read-only delta inspection and retained validation evidence. No new execution, timing claim, global Phase 6 simplification, map or typed-helper publication or integrated qualification.
